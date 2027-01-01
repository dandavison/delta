//! Argument errors and `--list-languages` have no escape sequences when they do not go to a terminal.

use std::process::{Command, Output, Stdio};

fn delta(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_delta"))
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("DELTA_FEATURES")
        .env_remove("CLICOLOR_FORCE")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn argument_error_is_plain_when_stderr_is_not_a_terminal() {
    let out = delta(&["--nope"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr);
    assert!(
        stderr.starts_with("error: unexpected argument '--nope' found"),
        "{:?}",
        stderr
    );
    assert!(!stderr.contains('\x1b'), "{:?}", stderr);
}

#[test]
fn list_languages_is_plain_when_stdout_is_not_a_terminal() {
    let out = delta(&["--list-languages"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success());
    let rust = stdout.lines().find(|line| line.starts_with("Rust "));
    assert!(rust.is_some_and(|line| line.ends_with(" rs")), "{:?}", rust);
    assert!(!stdout.contains('\x1b'), "{:?}", stdout);
}
