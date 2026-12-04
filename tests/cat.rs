use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "delta-cat-test-{}-{}",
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
        .env("COLORTERM", "truecolor")
        .env_remove("DELTA_FEATURES")
        .env_remove("OSC1717");
    cmd
}

#[test]
fn cat_syntax_highlights_file_with_header_and_line_numbers() {
    let dir = TempDir::new();
    let file = dir.path().join("hello.rs");
    std::fs::write(&file, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();

    let out = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--line-numbers",
            "cat",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("hello.rs"), "missing header:\n{}", stdout);
    assert!(stdout.contains("fn"), "missing code:\n{}", stdout);
    assert!(stdout.contains("println!"), "missing line 2:\n{}", stdout);
    assert!(
        !stdout.contains("@@"),
        "cat should not emit synthetic hunk headers:\n{}",
        stdout
    );
    // Verify actual Rust syntax highlighting (more than one ANSI color on `fn main() {`),
    // not plain-text single-color output.
    let fn_line = stdout
        .lines()
        .find(|l| l.contains("main"))
        .expect("missing `fn main` line");
    let code_part = fn_line.split_once('│').map_or(fn_line, |(_, rest)| rest);
    let color_codes: std::collections::HashSet<&str> = code_part
        .split("\x1b[")
        .skip(1)
        .filter_map(|s| s.split('m').next())
        .filter(|c| *c != "0" && !c.is_empty())
        .collect();
    assert!(
        color_codes.len() >= 2,
        "expected Rust syntax highlighting with multiple colors on `fn main()`, got {:?}:\n{}",
        color_codes,
        code_part
    );
}

#[test]
fn cat_lines_selects_ranges_and_preserves_multiline_syntax() {
    let dir = TempDir::new();
    let file = dir.path().join("sample.rs");
    std::fs::write(
        &file,
        "/* start comment\nline 2 in comment\nline 3 end */\nfn after() {}\nlet x = 5;\n",
    )
    .unwrap();

    let out = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--line-numbers",
            "--file-style=omit",
            "cat",
            "--lines",
            "2:3",
            "--lines",
            "5",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("start comment"),
        "line 1 should be omitted:\n{}",
        stdout
    );
    assert!(
        stdout.contains("line 2 in comment"),
        "missing line 2:\n{}",
        stdout
    );
    assert!(stdout.contains("line 3 end"), "missing line 3:\n{}", stdout);
    assert!(
        !stdout.contains("fn after"),
        "line 4 should be omitted:\n{}",
        stdout
    );
    assert!(stdout.contains("let"), "missing line 5:\n{}", stdout);
    assert!(
        stdout.contains('2') && stdout.contains('5'),
        "expected real line numbers:\n{}",
        stdout
    );
}

#[test]
fn cat_highlight_lines_applies_highlight_style() {
    let dir = TempDir::new();
    let file = dir.path().join("nums.txt");
    std::fs::write(&file, "alpha\nbeta\ngamma\n").unwrap();

    let out = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--file-style=omit",
            "--cat-highlight-line-style=syntax #112233",
            "cat",
            "-H",
            "2",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "expected 3 lines:\n{}", stdout);
    // #112233 -> RGB 17, 34, 51 -> ANSI 48;2;17;34;51
    assert!(
        !lines[0].contains("48;2;17;34;51"),
        "line 1 should not be highlighted:\n{}",
        lines[0]
    );
    assert!(
        lines[1].contains("48;2;17;34;51"),
        "line 2 should be highlighted:\n{}",
        lines[1]
    );
    assert!(
        !lines[2].contains("48;2;17;34;51"),
        "line 3 should not be highlighted:\n{}",
        lines[2]
    );
}

#[test]
fn cat_reads_stdin_with_language_and_file_name() {
    let mut child = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "cat",
            "-l",
            "rs",
            "--file-name",
            "virtual.rs",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"fn from_stdin() -> i32 { 42 }\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("virtual.rs"),
        "missing file-name header:\n{}",
        stdout
    );
    assert!(
        stdout.contains("from_stdin"),
        "missing stdin content:\n{}",
        stdout
    );
}

#[cfg(feature = "gitu")]
#[test]
fn cat_renders_markdown_and_respects_hyperlinks() {
    let dir = TempDir::new();
    let file = dir.path().join("doc.md");
    std::fs::write(&file, "# Hello\n\nSee [Example](https://example.com).\n").unwrap();

    // With render-markdown + hyperlinks: rendered markdown with OSC 8 link.
    let with_links = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--features=+render-markdown",
            "--hyperlinks",
            "cat",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        with_links.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&with_links.stderr)
    );
    let with_links_out = String::from_utf8_lossy(&with_links.stdout);
    assert!(
        with_links_out.contains("\x1b]8;;https://example.com"),
        "expected OSC 8 hyperlink when --hyperlinks is enabled:\n{:?}",
        with_links_out
    );
    assert!(
        !with_links_out.contains("# Hello"),
        "expected rendered markdown, not raw `# Hello`:\n{}",
        with_links_out
    );

    // With render-markdown but WITHOUT hyperlinks: no OSC 8 link.
    let no_links = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--features=+render-markdown",
            "cat",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        no_links.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&no_links.stderr)
    );
    let no_links_out = String::from_utf8_lossy(&no_links.stdout);
    assert!(
        !no_links_out.contains("\x1b]8;;"),
        "should not emit OSC 8 hyperlink when --hyperlinks is off:\n{:?}",
        no_links_out
    );

    // Without render-markdown: syntax-highlighted raw markdown source.
    let raw = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--features=-render-markdown",
            "cat",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        raw.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&raw.stderr)
    );
    let raw_out = String::from_utf8_lossy(&raw.stdout);
    assert!(
        raw_out.contains("# Hello"),
        "expected raw markdown when render-markdown is off:\n{}",
        raw_out
    );
}

#[test]
fn cat_emits_osc1717_v1_records_when_requested() {
    let dir = TempDir::new();
    let file = dir.path().join("code.rs");
    std::fs::write(&file, "let a = 1;\nlet b = 2;\n").unwrap();

    let out = delta()
        .current_dir(dir.path())
        .env("OSC1717", "V1")
        .args(["--no-gitconfig", "--paging=never", "cat", "code.rs"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("\x1b]1717;1\x1b\\"),
        "expected OSC 1717 V1 handshake:\n{:?}",
        stdout
    );
    assert!(
        stdout.contains("\x1b]1717;1;f;;;code.rs\x1b\\"),
        "expected file header record:\n{:?}",
        stdout
    );
    assert!(
        stdout.contains("\x1b]1717;1;c;1;;code.rs\x1b\\"),
        "expected line 1 record:\n{:?}",
        stdout
    );
    assert!(
        stdout.contains("\x1b]1717;1;c;2;;code.rs\x1b\\"),
        "expected line 2 record:\n{:?}",
        stdout
    );
    assert!(
        !stdout.contains("\x1b]1717;1;h;"),
        "cat should not emit hunk header records:\n{:?}",
        stdout
    );
}

#[test]
fn double_dash_skips_cat_subcommand_and_diffs_files() {
    let dir = TempDir::new();
    std::fs::write(dir.path().join("cat"), "old line\n").unwrap();
    std::fs::write(dir.path().join("other"), "new line\n").unwrap();

    let out = delta()
        .current_dir(dir.path())
        .args(["--no-gitconfig", "--paging=never", "--", "cat", "other"])
        .output()
        .unwrap();
    // Diff of two differing files exits 1.
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("cat") && stdout.contains("other"),
        "{}",
        stdout
    );
    assert!(
        stdout.contains("old") && stdout.contains("new"),
        "{}",
        stdout
    );
}

#[test]
fn cat_exits_zero_on_broken_pipe() {
    use std::io::Read;

    let dir = TempDir::new();
    let file = dir.path().join("big.txt");
    // Large enough to overflow the OS pipe buffer when the reader closes early.
    let content = "a line of text to overflow the pipe buffer\n".repeat(10_000);
    std::fs::write(&file, content).unwrap();

    let mut child = delta()
        .args([
            "--no-gitconfig",
            "--paging=never",
            "cat",
            file.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Read a single byte, then close stdout to trigger BrokenPipe in delta.
    let mut stdout = child.stdout.take().unwrap();
    let mut buf = [0u8; 1];
    let _ = stdout.read(&mut buf);
    drop(stdout);

    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "expected exit 0 on BrokenPipe, got {:?}, stderr: {}",
        out.status,
        stderr
    );
    assert!(
        stderr.is_empty(),
        "expected no stderr on BrokenPipe, got: {}",
        stderr
    );
}

#[test]
fn cat_activates_cat_feature_from_gitconfig() {
    let dir = TempDir::new();
    let file = dir.path().join("hello.txt");
    std::fs::write(&file, "first line\nsecond line\n").unwrap();

    let gitconfig = dir.path().join("gitconfig");
    std::fs::write(
        &gitconfig,
        r#"[delta]
    features = base
[delta "base"]
    file-style = bold blue
[delta "cat"]
    file-style = omit
    cat-highlight-line-style = "syntax #223344"
"#,
    )
    .unwrap();

    // `[delta "cat"]` overrides `[delta "base"]`: omits header and applies highlight style.
    let out = delta()
        .args([
            "--config",
            gitconfig.to_str().unwrap(),
            "--paging=never",
            "cat",
            "-H",
            "1",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("hello.txt"),
        "expected [delta \"cat\"] file-style = omit to hide header:\n{}",
        stdout
    );
    // #223344 -> RGB 34, 51, 68 -> ANSI 48;2;34;51;68
    assert!(
        stdout.contains("48;2;34;51;68"),
        "expected [delta \"cat\"] cat-highlight-line-style to apply:\n{}",
        stdout
    );

    // Explicit CLI flag still overrides `[delta "cat"]`.
    let with_cli = delta()
        .args([
            "--config",
            gitconfig.to_str().unwrap(),
            "--paging=never",
            "--file-style=bold blue",
            "cat",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        with_cli.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&with_cli.stderr)
    );
    let with_cli_out = String::from_utf8_lossy(&with_cli.stdout);
    assert!(
        with_cli_out.contains("hello.txt"),
        "expected CLI --file-style to override [delta \"cat\"]:\n{}",
        with_cli_out
    );
}

#[test]
fn cat_feature_overrides_top_level_delta_and_builtin_feature_sections() {
    let dir = TempDir::new();
    let file = dir.path().join("hello.txt");
    std::fs::write(&file, "first line\nsecond line\n").unwrap();

    let gitconfig = dir.path().join("gitconfig");
    std::fs::write(
        &gitconfig,
        r#"[delta]
    features = line-numbers
    file-style = bold blue
    line-numbers = true
[delta "line-numbers"]
    line-numbers = true
[delta "cat"]
    file-style = omit
    line-numbers = false
"#,
    )
    .unwrap();

    let out = delta()
        .args([
            "--config",
            gitconfig.to_str().unwrap(),
            "--paging=never",
            "cat",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains("hello.txt"),
        "expected [delta \"cat\"] file-style = omit to override [delta]:\n{}",
        stdout
    );
    assert!(
        !stdout.contains('│'),
        "expected [delta \"cat\"] line-numbers = false to override [delta] and [delta \"line-numbers\"]:\n{}",
        stdout
    );
}
