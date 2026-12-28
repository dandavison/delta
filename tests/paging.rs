#![cfg(unix)]

use std::process::{Command, Output};

const DIFF: &str = "\
diff --git a/a.txt b/a.txt
index 0000001..0000002 100644
--- a/a.txt
+++ b/a.txt
@@ -1 +1 @@
-old
+new
";

// A pager that announces itself, so that a test can see whether delta started it.
const PAGER: &str = "sh -c 'echo PAGER-RAN; cat'";

/// Run delta with `args` and DIFF on stdin, with delta's stdout connected to a pipe.
fn run_delta_with_piped_stdout(args: &[&str]) -> Output {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_delta"))
        .args(["--no-gitconfig"])
        .args(args)
        .env("DELTA_PAGER", PAGER)
        .env_remove("DELTA_FEATURES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(DIFF.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success() || out.status.code() == Some(1),
        "delta failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn paging_auto_does_not_start_pager_when_stdout_is_not_a_terminal() {
    let out = run_delta_with_piped_stdout(&["--paging=auto"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("PAGER-RAN"), "pager ran:\n{}", stdout);
    assert!(
        stdout.contains("new"),
        "diff missing from output:\n{}",
        stdout
    );
}

#[test]
fn paging_always_starts_pager_when_stdout_is_not_a_terminal() {
    let out = run_delta_with_piped_stdout(&["--paging=always"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("PAGER-RAN"),
        "pager did not run:\n{}",
        stdout
    );
}
