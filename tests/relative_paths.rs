use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const DIFF: &str = "\
diff --git a/sub/deep/f.txt b/sub/deep/f.txt
index 814f4a4..879de50 100644
--- a/sub/deep/f.txt
+++ b/sub/deep/f.txt
@@ -1,2 +1,2 @@
 one
-two
+TWO
diff --git a/sub/g.txt b/sub/g.txt
index fbbee86..cd964df 100644
--- a/sub/g.txt
+++ b/sub/g.txt
@@ -1,2 +1,2 @@
 alpha
-beta
+BETA
";

/// Create a repository with `sub/deep/f.txt` and `sub/g.txt`, and return its root.
fn temp_root(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "delta-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Create a repository with `sub/deep/f.txt` and `sub/g.txt`, and return its root.
fn repo_with_subdirectory(name: &str) -> PathBuf {
    let root = temp_root(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub/deep")).unwrap();
    std::fs::write(root.join("sub/deep/f.txt"), "one\ntwo\n").unwrap();
    std::fs::write(root.join("sub/g.txt"), "alpha\nbeta\n").unwrap();
    let status = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git init failed");
    root.canonicalize().unwrap()
}

/// Run delta in `cwd` with DIFF on stdin, as when `git diff` is piped to it.
fn run_delta_piped(cwd: &Path, args: &[&str], git_prefix: Option<&str>) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_delta"));
    cmd.args(["--no-gitconfig", "--paging=never"])
        .args(args)
        .current_dir(cwd)
        .env_remove("GIT_PREFIX")
        .env_remove("DELTA_FEATURES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(prefix) = git_prefix {
        cmd.env("GIT_PREFIX", prefix);
    }
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(DIFF.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "delta failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip a CSI sequence up to its final byte, or an OSC sequence up to BEL.
            match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for c in chars.by_ref() {
                        if c == '\x07' {
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn relative_paths_are_relative_to_cwd_when_diff_is_piped_from_subdirectory() {
    let root = repo_with_subdirectory("relative-paths-piped");
    let out = strip_ansi(&run_delta_piped(
        &root.join("sub/deep"),
        &["--relative-paths"],
        None,
    ));
    std::fs::remove_dir_all(&root).unwrap();
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    assert!(lines.contains(&"f.txt"), "{}", out);
    assert!(lines.contains(&"../g.txt"), "{}", out);
    assert!(!lines.contains(&"sub/deep/f.txt"), "{}", out);
}

#[test]
fn hyperlinks_point_at_repository_files_when_diff_is_piped_from_subdirectory() {
    let root = repo_with_subdirectory("hyperlinks-piped");
    let out = run_delta_piped(&root.join("sub/deep"), &["--hyperlinks"], None);
    let expected_f = format!("file://{}/sub/deep/f.txt", root.display());
    let expected_g = format!("file://{}/sub/g.txt", root.display());
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        out.contains(&expected_f),
        "missing {} in {:?}",
        expected_f,
        out
    );
    assert!(
        out.contains(&expected_g),
        "missing {} in {:?}",
        expected_g,
        out
    );
}

#[test]
fn relative_paths_still_use_git_prefix_when_run_as_pager() {
    let root = repo_with_subdirectory("relative-paths-pager");
    // As git's pager, delta runs in the repository root with GIT_PREFIX set.
    let out = strip_ansi(&run_delta_piped(
        &root,
        &["--relative-paths"],
        Some("sub/deep/"),
    ));
    std::fs::remove_dir_all(&root).unwrap();
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    assert!(lines.contains(&"f.txt"), "{}", out);
    assert!(lines.contains(&"../g.txt"), "{}", out);
}

/// Run `delta <args> a.txt b.txt` in `cwd`, as when comparing two files directly.
fn run_delta_on_two_files(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_delta"))
        .args(["--no-gitconfig", "--paging=never"])
        .args(args)
        .args(["a.txt", "b.txt"])
        .current_dir(cwd)
        .env_remove("GIT_PREFIX")
        .env_remove("DELTA_FEATURES")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    // delta exits with 1 when the two files differ, as diff does.
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "delta failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn relative_paths_keep_file_arguments_relative_to_cwd_in_subdirectory() {
    let root = repo_with_subdirectory("relative-paths-two-files");
    let dir = root.join("sub/deep");
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.join("b.txt"), "alpha\nbeta\n").unwrap();
    let out = strip_ansi(&run_delta_on_two_files(&dir, &["--relative-paths"]));
    std::fs::remove_dir_all(&root).unwrap();
    assert!(out.contains("a.txt"), "{}", out);
    assert!(out.contains("b.txt"), "{}", out);
    assert!(!out.contains("../"), "{}", out);
}

#[test]
fn hyperlinks_for_file_arguments_point_into_cwd_in_subdirectory() {
    let root = repo_with_subdirectory("hyperlinks-two-files");
    let dir = root.join("sub/deep");
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.join("b.txt"), "alpha\nbeta\n").unwrap();
    let out = run_delta_on_two_files(&dir, &["--hyperlinks"]);
    let expected_a = format!("file://{}/a.txt", dir.display());
    let expected_b = format!("file://{}/b.txt", dir.display());
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        out.contains(&expected_a),
        "missing {} in {:?}",
        expected_a,
        out
    );
    assert!(
        out.contains(&expected_b),
        "missing {} in {:?}",
        expected_b,
        out
    );
}

/// Run delta with DIFF on stdin in a directory outside any git repository.
fn run_delta_outside_repo(name: &str, args: &[&str]) -> (PathBuf, String) {
    let dir = temp_root(name).canonicalize().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_delta"))
        .args(["--no-gitconfig", "--paging=never"])
        .args(args)
        .current_dir(&dir)
        .env_remove("GIT_PREFIX")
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
        out.status.success(),
        "delta failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    (dir, String::from_utf8(out.stdout).unwrap())
}

#[test]
fn relative_paths_leave_piped_diff_unchanged_outside_repository() {
    let (dir, out) = run_delta_outside_repo("relative-paths-outside-repo", &["--relative-paths"]);
    std::fs::remove_dir_all(&dir).unwrap();
    let out = strip_ansi(&out);
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    assert!(lines.contains(&"sub/deep/f.txt"), "{}", out);
    assert!(lines.contains(&"sub/g.txt"), "{}", out);
}

#[test]
fn hyperlinks_resolve_piped_diff_against_cwd_outside_repository() {
    let (dir, out) = run_delta_outside_repo("hyperlinks-outside-repo", &["--hyperlinks"]);
    let expected_f = format!("file://{}/sub/deep/f.txt", dir.display());
    let expected_g = format!("file://{}/sub/g.txt", dir.display());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        out.contains(&expected_f),
        "missing {} in {:?}",
        expected_f,
        out
    );
    assert!(
        out.contains(&expected_g),
        "missing {} in {:?}",
        expected_g,
        out
    );
}
