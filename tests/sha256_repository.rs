//! delta in a repository created with `git init --object-format=sha256`, which libgit2 cannot open.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const HASH: &str = "f9ad8b4278dec2a3aad30f04756fd5417760b79885351564a87ba62768c29477";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "delta-sha256-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn command(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.com")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("DELTA_FEATURES");
    cmd
}

fn git(dir: &Path, args: &[&str]) {
    let out = command("git", dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {:?}: {:?}", args, out);
}

/// A repository with an `origin` remote and `delta.hyperlinks` set in its own config, or `None`
/// when git is missing or too old (< 2.29) to take `--object-format`.
fn repository(object_format: &str) -> Option<TempDir> {
    let dir = TempDir::new();
    let format = format!("--object-format={object_format}");
    let out = command("git", &dir.0)
        .args(["init", "-q", &format])
        .output();
    if !out.is_ok_and(|out| out.status.success()) {
        eprintln!("git cannot create a {object_format} repository, skipping.");
        return None;
    }
    let url = "https://github.com/dandavison/delta.git";
    git(&dir.0, &["remote", "add", "origin", url]);
    git(&dir.0, &["config", "delta.hyperlinks", "true"]);
    Some(dir)
}

fn delta(mut cmd: Command, input: &str) -> String {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

fn delta_in(dir: &Path) -> Command {
    command(env!("CARGO_BIN_EXE_delta"), dir)
}

fn link(hash: &str) -> String {
    format!("\x1b]8;;https://github.com/dandavison/delta/commit/{hash}\x1b\\{hash}\x1b]8;;\x1b\\")
}

#[test]
fn links_commits_using_the_config_of_a_sha256_repository() {
    let Some(repo) = repository("sha256") else {
        return;
    };
    let subdir = repo.0.join("a/b");
    std::fs::create_dir_all(&subdir).unwrap();
    for dir in [&repo.0, &subdir] {
        for hash in [HASH, &HASH[..7]] {
            let out = delta(delta_in(dir), &format!("commit {hash}\n"));
            assert!(out.contains(&link(hash)), "{:?}", out);
        }
    }
}

#[test]
fn does_not_link_sha256_checksums_in_a_sha1_repository() {
    let Some(repo) = repository("sha1") else {
        return;
    };
    let input = format!("commit {}\n\n    {HASH}\n", &HASH[..40]);
    let out = delta(delta_in(&repo.0), &input);
    assert!(out.contains(&link(&HASH[..40])), "{:?}", out);
    assert!(!out.contains(&link(HASH)), "{:?}", out);
}

#[test]
fn reads_the_config_of_a_worktree_of_a_sha256_repository() {
    let Some(repo) = repository("sha256") else {
        return;
    };
    git(&repo.0, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&repo.0, &["worktree", "add", "-q", "wt"]);
    let worktree = repo.0.join("wt");
    let input = format!("commit {HASH}\n");
    let out = delta(delta_in(&worktree), &input);
    assert!(out.contains(&link(HASH)), "{:?}", out);

    git(&repo.0, &["config", "extensions.worktreeConfig", "true"]);
    git(
        &worktree,
        &["config", "--worktree", "delta.hyperlinks", "false"],
    );
    let out = delta(delta_in(&worktree), &input);
    assert!(!out.contains(&link(HASH)), "{:?}", out);
    let out = delta(delta_in(&repo.0), &input);
    assert!(out.contains(&link(HASH)), "{:?}", out);
}

#[test]
fn ignores_the_config_of_a_sha256_repository_that_git_does_not_trust() {
    let Some(repo) = repository("sha256") else {
        return;
    };
    let mut cmd = delta_in(&repo.0);
    // git's own tests use this to make it treat a repository as someone else's.
    cmd.env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1");
    let out = delta(cmd, &format!("commit {HASH}\n"));
    assert!(!out.contains(&link(HASH)), "{:?}", out);
}
