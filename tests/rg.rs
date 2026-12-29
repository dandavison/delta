//! `delta rg`, which runs rg and draws what it prints.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "delta-rg-test-{}-{}",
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

/// `delta rg` runs rg and draws what it prints, so without rg it fails with rg's error.
#[test]
fn delta_rg_without_rg_fails_saying_so() {
    let out = delta()
        .args(["rg", "needle_token"])
        .env("PATH", "")
        .output()
        .unwrap();

    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("\"rg\""),
        "expected an error running rg:\n{}",
        stderr
    );
}

/// `delta rg` draws the matches rg prints.
#[cfg(unix)]
#[test]
fn delta_rg_draws_the_matches_rg_prints() {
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
