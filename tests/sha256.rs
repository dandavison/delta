use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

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

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn init_repo(dir: &Path, format: git2::ObjectFormat) {
    let mut opts = git2::RepositoryInitOptions::new();
    opts.object_format(format);
    let repo = git2::Repository::init_opts(dir, &opts).unwrap();
    repo.remote("origin", "https://github.com/o/r.git").unwrap();
    let mut cfg = repo.config().unwrap();
    cfg.set_bool("delta.hyperlinks", true).unwrap();
}

fn run_delta(dir: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_delta"))
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_CONFIG_SYSTEM")
        .env_remove("GIT_DIR")
        .env_remove("DELTA_FEATURES")
        .env_remove("GIT_CONFIG_PARAMETERS")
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
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn sha256_repo_links_64_char_hashes_in_commits_and_blame() {
    let dir = TempDir::new();
    init_repo(dir.path(), git2::ObjectFormat::Sha256);

    let sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let too_long = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0";
    let expected_link =
        format!("\x1b]8;;https://github.com/o/r/commit/{sha256}\x1b\\{sha256}\x1b]8;;\x1b\\");

    let subdir = dir.path().join("a/b");
    std::fs::create_dir_all(&subdir).unwrap();
    for workdir in [dir.path(), subdir.as_path()] {
        let log_out = run_delta(
            workdir,
            &[],
            &format!("commit {sha256}\n\n    checksum {too_long}\n"),
        );
        assert!(
            log_out.contains(&expected_link),
            "expected 64-char hash to be linked, got:\n{:?}",
            log_out
        );
        assert!(
            !log_out.contains(&format!("/commit/{too_long}")),
            "expected 65-char hex string not to be linked, got:\n{:?}",
            log_out
        );
    }

    let blame_out = run_delta(
        dir.path(),
        &["--blame-format", "{commit:<64}"],
        &format!("{sha256} (Alice 2026-01-01 00:00:00 +0000 1) hello\n"),
    );
    assert!(
        blame_out.contains(&expected_link),
        "expected 64-char blame hash to stay intact and be linked, got:\n{:?}",
        blame_out
    );
}

#[test]
fn sha1_repo_does_not_link_64_char_checksums() {
    let dir = TempDir::new();
    init_repo(dir.path(), git2::ObjectFormat::Sha1);

    let sha1 = "dc623b084ad2dd14fe5d90189cacad5d49bfbfd3";
    let sha256_checksum = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    let out = run_delta(
        dir.path(),
        &[],
        &format!("commit {sha1}\n\n    sha256 {sha256_checksum}\n"),
    );
    assert!(
        out.contains(&format!(
            "\x1b]8;;https://github.com/o/r/commit/{sha1}\x1b\\{sha1}\x1b]8;;\x1b\\"
        )),
        "expected 40-char hash to be linked, got:\n{:?}",
        out
    );
    assert!(
        !out.contains(&format!("/commit/{sha256_checksum}")),
        "expected 64-char checksum in SHA-1 repo not to be linked, got:\n{:?}",
        out
    );
}

#[test]
fn full_sha256_commits_are_linked_without_a_known_repo() {
    let outside = TempDir::new();
    let repo = TempDir::new();
    init_repo(repo.path(), git2::ObjectFormat::Sha256);

    let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let link = format!("\x1b]8;;HERE:{hash}\x1b\\{hash}\x1b]8;;\x1b\\");
    let args = [
        "--no-gitconfig",
        "--hyperlinks",
        "--hyperlinks-commit-link-format=HERE:{commit}",
        "--blame-format={commit}",
    ];
    for (dir, args) in [(&outside, &args[1..]), (&repo, &args[..])] {
        for input in [
            format!("commit {hash}\n"),
            format!("\x1b[33mcommit {hash}\x1b[m\n"),
            format!("From {hash} Mon Sep 17 00:00:00 2001\n"),
            format!("commit abcdef0\n\n    This reverts commit {hash}.\n"),
            format!("{hash} (Alice 2026-01-01 00:00:00 +0000 1) hello\n"),
        ] {
            let out = run_delta(dir.path(), args, &input);
            assert!(out.contains(&link), "{:?} gave {:?}", input, out);
        }
        let checksum = format!("commit abcdef0\n\n    sha256 {hash}\n");
        let out = run_delta(dir.path(), args, &checksum);
        assert!(!out.contains(&link), "{:?}", out);
    }
}
