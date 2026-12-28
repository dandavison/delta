use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "delta-rgi-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn delta() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_delta"));
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("DELTA_FEATURES")
        .env_remove("OSC1717");
    cmd
}

#[test]
fn rgi_preview_renders_code_file_via_delta_cat() {
    let dir = TempDir::new();
    let file = dir.path().join("sample.rs");
    std::fs::write(&file, "fn main() {\n    let x = 42;\n}\n").unwrap();

    let out = delta()
        .args(["rgi", "_preview", file.to_str().unwrap(), "2"])
        .env("FZF_PREVIEW_LINES", "20")
        .env("FZF_PREVIEW_COLUMNS", "80")
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("let"), "missing code line:\n{}", stdout);
    assert!(stdout.contains("42"), "missing code value:\n{}", stdout);
    assert!(
        stdout.contains("\x1b["),
        "expected ANSI styling from delta cat:\n{}",
        stdout
    );
}

#[test]
fn rgi_preview_renders_markdown_and_respects_raw_env() {
    let dir = TempDir::new();
    let file = dir.path().join("README.md");
    std::fs::write(&file, "# Heading\n\nSome **bold** text.\n").unwrap();

    let rendered = delta()
        .args(["rgi", "_preview", file.to_str().unwrap(), "1"])
        .env("FZF_PREVIEW_LINES", "20")
        .env("FZF_PREVIEW_COLUMNS", "80")
        .env_remove("RGI_PREVIEW_RAW")
        .output()
        .unwrap();
    assert!(
        rendered.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let rendered_stdout = String::from_utf8_lossy(&rendered.stdout);
    assert!(
        rendered_stdout.contains("Heading"),
        "missing heading:\n{}",
        rendered_stdout
    );

    let raw = delta()
        .args(["rgi", "_preview", file.to_str().unwrap(), "1"])
        .env("FZF_PREVIEW_LINES", "20")
        .env("FZF_PREVIEW_COLUMNS", "80")
        .env("RGI_PREVIEW_RAW", "1")
        .output()
        .unwrap();
    assert!(
        raw.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&raw.stderr)
    );
    let raw_stdout = String::from_utf8_lossy(&raw.stdout);
    assert!(
        raw_stdout.contains("**bold**"),
        "expected raw markdown syntax with RGI_PREVIEW_RAW=1:\n{}",
        raw_stdout
    );
}

#[test]
fn rgi_abbrev_home_abbreviates_stdin_paths() {
    let mut child = delta()
        .args(["rgi", "_abbrev-home"])
        .env("HOME", "/Users/tester")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"/Users/tester/src/app.rs:10:match\n")
        .unwrap();

    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "~/src/app.rs:10:match\n"
    );
}

#[test]
fn rg_non_tty_invokes_external_rg_not_rgi() {
    let out = delta()
        .args(["rg", "needle_token"])
        .env("PATH", "")
        .output()
        .unwrap();

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("\"rg\""),
        "expected external rg error, not rgi/fzf:\n{}",
        stderr
    );
    assert!(
        !stderr.contains("fzf"),
        "non-TTY delta rg should not invoke rgi/fzf:\n{}",
        stderr
    );
}

#[cfg(unix)]
#[test]
fn rg_non_tty_falls_back_to_external_rg() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();

    let rg_json = concat!(
        r#"{"type":"begin","data":{"path":{"text":"haystack.txt"}}}"#,
        "\n",
        r#"{"type":"match","data":{"path":{"text":"haystack.txt"},"lines":{"text":"needle_token\n"},"line_number":2,"absolute_offset":6,"submatches":[{"match":{"text":"needle_token"},"start":0,"end":12}]}}"#,
        "\n",
        r#"{"type":"end","data":{"path":{"text":"haystack.txt"},"binary_offset":null,"stats":{"elapsed":{"secs":0,"nanos":1,"human":"0.000001s"},"searches":1,"searches_with_match":1,"bytes_searched":25,"bytes_printed":25,"matched_lines":1,"matches":1}}}"#,
        "\n",
    );

    let fake_rg = bin_dir.join("rg");
    std::fs::write(&fake_rg, format!("#!/bin/sh\ncat <<'EOF'\n{rg_json}EOF\n")).unwrap();
    std::fs::set_permissions(&fake_rg, std::fs::Permissions::from_mode(0o755)).unwrap();

    let path = match std::env::var_os("PATH") {
        Some(existing) => {
            let mut paths = vec![bin_dir];
            paths.extend(std::env::split_paths(&existing));
            std::env::join_paths(paths).unwrap()
        }
        None => bin_dir.into_os_string(),
    };

    let out = delta()
        .args(["rg", "needle_token"])
        .env("PATH", path)
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("haystack.txt"),
        "expected file path in external rg output:\n{}",
        stdout
    );
    assert!(
        stdout.contains("needle_token"),
        "expected match in external rg output:\n{}",
        stdout
    );
}

#[cfg(unix)]
#[test]
fn rgi_reads_delta_rgi_config_section_overriding_delta() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();

    let fake_fzf = bin_dir.join("fzf");
    std::fs::write(
        &fake_fzf,
        "#!/bin/sh\nprintf 'EDITOR=%s\\nRAW=%s\\n' \"$RGI_EDITOR\" \"$RGI_PREVIEW_RAW\"\nfor a in \"$@\"; do printf 'ARG:%s\\n' \"$a\"; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake_fzf, std::fs::Permissions::from_mode(0o755)).unwrap();

    let fake_rg = bin_dir.join("rg");
    std::fs::write(&fake_rg, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake_rg, std::fs::Permissions::from_mode(0o755)).unwrap();

    let gitconfig = dir.path().join(".gitconfig");
    std::fs::write(
        &gitconfig,
        r#"[delta]
    features = base
    rgi-preview-window = down,40%
    rgi-editor = vim
[delta "base"]
    rgi-preview-window = left,30%
[delta "rgi"]
    rgi-preview-window = right,55%,~3
    rgi-editor = zed
    rgi-alt-editor = helix
    rgi-fzf-opts = --border=rounded
    rgi-preview-raw = true
"#,
    )
    .unwrap();

    let path = match std::env::var_os("PATH") {
        Some(existing) => {
            let mut paths = vec![bin_dir];
            paths.extend(std::env::split_paths(&existing));
            std::env::join_paths(paths).unwrap()
        }
        None => bin_dir.into_os_string(),
    };

    let out = delta()
        .args(["rgi"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .env("PATH", path)
        .env_remove("RGI_EDITOR")
        .env_remove("RGI_ALT_EDITOR")
        .env_remove("RGI_PREVIEW_WINDOW")
        .env_remove("RGI_PREVIEW_RAW")
        .env_remove("RGI_FZF_OPTS")
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("ARG:right,55%,~3\n"),
        "expected [delta \"rgi\"] rgi-preview-window to override [delta] and [delta \"base\"]:\n{}",
        stdout
    );
    assert!(
        stdout.contains("EDITOR=zed\n"),
        "expected [delta \"rgi\"] rgi-editor to set RGI_EDITOR:\n{}",
        stdout
    );
    assert!(
        stdout.contains("RAW=1\n"),
        "expected [delta \"rgi\"] rgi-preview-raw to set RGI_PREVIEW_RAW=1:\n{}",
        stdout
    );
    assert!(
        stdout.contains("ARG:--border=rounded\n"),
        "expected [delta \"rgi\"] rgi-fzf-opts to be appended to fzf args:\n{}",
        stdout
    );
    assert!(
        stdout.contains("_open {1} {2} helix"),
        "expected [delta \"rgi\"] rgi-alt-editor in alt-enter binding:\n{}",
        stdout
    );
    assert!(
        stdout.contains("DELTA_FEATURES=+rgi"),
        "expected DELTA_FEATURES=+rgi on delta grep formatter:\n{}",
        stdout
    );
}

#[cfg(unix)]
#[test]
fn rgi_defaults_editor_to_delta_even_when_editor_env_is_set() {
    let dir = TempDir::new();
    let path = path_with_fake_fzf(
        dir.path(),
        "#!/bin/sh\nprintf 'EDITOR=%s\\n' \"$RGI_EDITOR\"\n",
    );

    let out = delta()
        .args(["rgi"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("PATH", path)
        .env("EDITOR", "vim")
        .env_remove("RGI_EDITOR")
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout, "EDITOR=delta\n");
}

/// fzf runs the deltas that render results and previews with their output to pipes, so they
/// cannot ask the terminal its background; `delta rgi` asks before starting fzf and passes on what
/// it found.
#[cfg(unix)]
#[test]
fn rgi_records_the_terminal_color_mode_for_the_deltas_fzf_runs() {
    let dir = TempDir::new();
    let path = path_with_fake_fzf(
        dir.path(),
        "#!/bin/sh\nprintf '%s\\n' \"${DELTA_TERMINAL_COLOR_MODE-unset}\"\n",
    );
    let run = |inherited: Option<&str>| {
        let mut cmd = delta();
        cmd.args(["rgi"])
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("PATH", &path);
        match inherited {
            Some(mode) => cmd.env("DELTA_TERMINAL_COLOR_MODE", mode),
            None => cmd.env_remove("DELTA_TERMINAL_COLOR_MODE"),
        };
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    // Here delta's output is not the terminal, so it does not ask, and records "" (dark).
    assert_eq!(run(None), "\n");
    // Run by `delta tui`, it passes on what `delta tui` found.
    assert_eq!(run(Some("light")), "light\n");
}

#[cfg(unix)]
/// `PATH` with an `fzf` running `fzf_script`, and an `rg` that finds nothing, first.
fn path_with_fake_fzf(dir: &Path, fzf_script: &str) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;

    let bin_dir = dir.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    for (name, script) in [("fzf", fzf_script), ("rg", "#!/bin/sh\nexit 0\n")] {
        let exe = bin_dir.join(name);
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut paths = vec![bin_dir];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap()
}
