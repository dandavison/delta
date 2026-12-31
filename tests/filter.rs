//! `delta filter`, the filter at the end of a delta tui pipeline app's line: it prints the lines
//! of stdin that the pipeline app's filter keeps. What it keeps is tested in delta-tui; these
//! tests check that delta runs it.
#![cfg(feature = "tui")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "delta-filter-test-{}-{}",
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
        .env_remove("OSC1717")
        .env_remove("NO_COLOR");
    cmd
}

/// What `delta <args>` prints given `input` on stdin, in `dir`.
fn run(args: &[&str], input: &str, dir: &Path) -> Output {
    let mut child = delta()
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn filter_prints_the_lines_of_stdin_its_terms_keep() {
    let dir = TempDir::new();
    let out = run(&["filter", "a"], "a\nb\n", dir.path());
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stdout(&out), "a\n");
}

#[test]
fn filter_matches_fuzzily_unless_exact() {
    let dir = TempDir::new();
    let rows = "ab\na_b\n";
    assert_eq!(stdout(&run(&["filter", "ab"], rows, dir.path())), rows);
    assert_eq!(
        stdout(&run(&["filter", "--exact", "ab"], rows, dir.path())),
        "ab\n"
    );
}

#[test]
fn filter_takes_e_for_exact() {
    let dir = TempDir::new();
    let rows = "ab\na_b\n";
    assert_eq!(
        stdout(&run(&["filter", "-e", "ab"], rows, dir.path())),
        "ab\n"
    );
}

#[test]
fn filter_joins_its_words_into_one_filter() {
    let dir = TempDir::new();
    let out = run(&["filter", "a", "b"], "ab\nba\nb\n", dir.path());
    assert_eq!(stdout(&out), "ab\nba\n");
}

/// Nothing kept is a failure, as it is for grep and `fzf --filter`.
#[test]
fn filter_exits_1_when_it_keeps_nothing() {
    let dir = TempDir::new();
    let out = run(&["filter", "zzz"], "a\n", dir.path());
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stdout(&out), "");
}

#[test]
fn filter_follows_deltas_own_options() {
    let dir = TempDir::new();
    let out = run(&["--no-gitconfig", "filter", "a"], "a\nb\n", dir.path());
    assert_eq!(stdout(&out), "a\n");
}

#[test]
fn filter_help_is_its_own() {
    let dir = TempDir::new();
    let out = run(&["filter", "--help"], "", dir.path());
    assert!(stdout(&out).contains("delta filter"), "{}", stdout(&out));
}

#[test]
fn double_dash_skips_filter_subcommand_and_diffs_files() {
    let dir = TempDir::new();
    std::fs::write(dir.path().join("filter"), "old line\n").unwrap();
    std::fs::write(dir.path().join("other"), "new line\n").unwrap();

    let out = run(
        &["--no-gitconfig", "--paging=never", "--", "filter", "other"],
        "",
        dir.path(),
    );
    // Diff of two differing files exits 1.
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = stdout(&out);
    assert!(
        stdout.contains("old") && stdout.contains("new"),
        "{}",
        stdout
    );
}
