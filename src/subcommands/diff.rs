use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::{self};

use crate::utils::git::retrieve_git_version;

use crate::subcommands::{SubCmdKind, SubCommand};

/// Build `git diff` command for the files provided on the command line. Fall back to
/// `diff` if the supplied "files" use process substitution.
pub fn build_diff_cmd(
    minus_file: &Path,
    plus_file: &Path,
    config: &config::Config,
) -> Result<SubCommand, i32> {
    // suppress `dead_code` warning, values are accessed via `get_one::<PathBuf>("plus/minus_file")`
    debug_assert!(config.minus_file.as_ref().unwrap() == minus_file);
    debug_assert!(config.plus_file.as_ref().unwrap() == plus_file);

    let mut diff_args = match shell_words::split(config.diff_args.trim()) {
        Ok(words) => words,
        Err(err) => {
            eprintln!("Failed to parse diff args: {}: {err}", config.diff_args);
            return Err(config.error_exit_code);
        }
    };
    // Permit e.g. -@U1
    if diff_args
        .first()
        .map(|arg| !arg.is_empty() && !arg.starts_with('-'))
        .unwrap_or(false)
    {
        diff_args[0] = format!("-{}", diff_args[0])
    }

    // Resolve both before returning, so that if both are missing then both are reported.
    let resolved_minus = resolve_path(minus_file, config);
    let resolved_plus = resolve_path(plus_file, config);
    let (resolved_minus, resolved_plus) = (resolved_minus?, resolved_plus?);

    // https://stackoverflow.com/questions/22706714/why-does-git-diff-not-work-with-process-substitution
    // git <2.42 does not support process substitution
    let (differ, mut diff_cmd) = match retrieve_git_version() {
        Some(version)
            if version >= (2, 42)
                || !(via_process_substitution(&resolved_minus)
                    || via_process_substitution(&resolved_plus)) =>
        {
            (
                SubCmdKind::GitDiff,
                vec!["git", "diff", "--no-index", "--no-ext-diff", "--color"],
            )
        }
        _ => (
            SubCmdKind::Diff,
            if diff_args_set_unified_context(&diff_args) {
                vec!["diff"]
            } else {
                vec!["diff", "-U3"]
            },
        ),
    };

    diff_cmd.extend(
        diff_args
            .iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str),
    );
    diff_cmd.push("--");
    let mut diff_cmd = diff_cmd.iter().map(OsString::from).collect::<Vec<_>>();
    diff_cmd.push(resolved_minus.into());
    diff_cmd.push(resolved_plus.into());
    Ok(SubCommand::new(differ, diff_cmd))
}

fn via_process_substitution(f: &Path) -> bool {
    f.starts_with("/proc/self/fd/") || f.starts_with("/dev/fd/")
}

/// Paths that `git diff --no-index` handles itself, without looking them up on disk.
fn is_special_to_git(path: &Path) -> bool {
    path == Path::new("-")
        || path == Path::new("/dev/null")
        || (cfg!(windows) && path.as_os_str().eq_ignore_ascii_case("nul"))
}

/// If `path` is a symlink (and not a process-substitution fd), resolve it to its target so
/// `git diff --no-index` diffs the target's contents instead of the symlink path string.
/// If `path` cannot be accessed, report that and return the error exit code: git would exit with
/// 1, which also means "files differ".
fn resolve_path(path: &Path, config: &config::Config) -> Result<PathBuf, i32> {
    if via_process_substitution(path) || is_special_to_git(path) {
        return Ok(path.to_path_buf());
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let resolved = std::fs::canonicalize(path).map_err(|err| {
                eprintln!("delta: {}: {err}", path.display());
                config.error_exit_code
            })?;
            let resolved = strip_verbatim_prefix(resolved);
            if !path.is_absolute() {
                if let Ok(cwd) = std::env::current_dir().and_then(std::fs::canonicalize) {
                    let cwd = strip_verbatim_prefix(cwd);
                    if let Ok(rel) = resolved.strip_prefix(&cwd) {
                        return Ok(rel.to_path_buf());
                    }
                }
            }
            Ok(resolved)
        }
        Ok(_) => Ok(path.to_path_buf()),
        Err(err) => {
            eprintln!("delta: {}: {err}", path.display());
            Err(config.error_exit_code)
        }
    }
}

#[cfg(windows)]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    if let Some(s) = path.to_str() {
        if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

#[cfg(not(windows))]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

/// Do the user-supplied `diff` args set the unified context?
fn diff_args_set_unified_context<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    // This function is applied to `diff` args; not `git diff`.
    for arg in args {
        let arg = arg.as_ref();
        if arg == "-u" || arg == "-U" {
            // diff allows a space after -U (git diff does not)
            return true;
        }
        if (arg.starts_with("-U") || arg.starts_with("-u"))
            && arg.split_at(2).1.parse::<u32>().is_ok()
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod main_tests {
    use std::ffi::OsString;
    use std::io::Cursor;

    use super::diff_args_set_unified_context;
    use std::path::Path;

    use rstest::rstest;

    #[test]
    fn test_diff_cmd_ignores_external_diff_config() {
        let config = crate::tests::integration_test_utils::make_config_from_args(&["/etc/passwd"]);
        let cmd = super::build_diff_cmd(Path::new("/dev/null"), Path::new("/etc/passwd"), &config)
            .unwrap();
        assert!(cmd.args.iter().any(|arg| arg == "--no-ext-diff"));
    }

    #[rstest]
    #[case(&["-u"], true)]
    #[case(&["-u7"], true)]
    #[case(&["-u77"], true)]
    #[case(&["-ux"], false)]
    #[case(&["-U"], true)]
    #[case(&["-U7"], true)]
    #[case(&["-U77"], true)]
    #[case(&["-Ux"], false)]
    fn test_unified_diff_arg_is_detected_in_diff_args(
        #[case] diff_args: &[&str],
        #[case] expected: bool,
    ) {
        assert_eq!(diff_args_set_unified_context(diff_args), expected)
    }

    enum ExpectDiff {
        Yes,
        No,
    }

    #[cfg(not(target_os = "windows"))]
    #[rstest]
    // #[case("/dev/null", "/dev/null", ExpectDiff::No)] https://github.com/dandavison/delta/pull/546#issuecomment-835852373
    #[case("/etc/group", "/etc/passwd", ExpectDiff::Yes)]
    #[case("/dev/null", "/etc/passwd", ExpectDiff::Yes)]
    #[case("/etc/passwd", "/etc/passwd", ExpectDiff::No)]
    fn test_diff_real_files(
        #[case] file_a: &str,
        #[case] file_b: &str,
        #[case] expect_diff: ExpectDiff,
        #[values(vec![], vec!["-@''"], vec!["-@-u"], vec!["-@-U99"], vec!["-@-U0"])] args: Vec<
            &str,
        >,
    ) {
        let mut writer = Cursor::new(vec![]);
        let mut runargs = vec![OsString::from(file_a), OsString::from(file_b)];
        runargs.extend(args.iter().map(OsString::from));
        let exit_code = crate::run_app(runargs, Some(&mut writer));

        assert_eq!(
            exit_code.unwrap(),
            match expect_diff {
                ExpectDiff::Yes => 1,
                ExpectDiff::No => 0,
            }
        );
        assert_eq!(
            std::str::from_utf8(writer.get_ref()).unwrap() != "",
            match expect_diff {
                ExpectDiff::Yes => true,
                ExpectDiff::No => false,
            }
        );
    }

    #[rstest]
    #[case("Cargo.toml", "does-not-exist", 2)]
    #[case("does-not-exist", "Cargo.toml", 2)]
    #[case("does-not-exist", "does-not-exist-either", 2)]
    #[case("src", "does-not-exist", 2)]
    #[case("/dev/null", "does-not-exist", 2)]
    #[case("Cargo.toml", "Cargo.toml/does-not-exist", 2)]
    // Not looked up on disk, so not reported as missing (on Windows it does not exist there).
    #[case("/dev/null", "Cargo.toml", 1)]
    fn test_diff_missing_file_exit_code(
        #[case] file_a: &str,
        #[case] file_b: &str,
        #[case] expected: i32,
    ) {
        let mut writer = Cursor::new(vec![]);
        let runargs = ["--no-gitconfig", file_a, file_b].map(OsString::from);
        let exit_code = crate::run_app(runargs.to_vec(), Some(&mut writer)).unwrap();

        assert_eq!(exit_code, expected);
        assert_eq!(writer.get_ref().is_empty(), expected == 2);
    }

    #[cfg(unix)]
    mod symlink_tests {
        use std::ffi::OsString;
        use std::fs;
        use std::io::Cursor;
        use std::os::unix::fs::symlink;
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::ansi::strip_ansi_codes;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);

        struct TempDir(PathBuf);

        impl TempDir {
            fn new() -> Self {
                let n = COUNTER.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "delta-diff-symlink-test-{}-{n}",
                    std::process::id()
                ));
                let _ = fs::remove_dir_all(&path);
                fs::create_dir_all(&path).unwrap();
                Self(path)
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        fn run_delta_diff(a: &std::path::Path, b: &std::path::Path) -> (i32, String) {
            let mut writer = Cursor::new(vec![]);
            let runargs = vec![
                OsString::from("--no-gitconfig"),
                a.as_os_str().to_os_string(),
                b.as_os_str().to_os_string(),
            ];
            let exit_code = crate::run_app(runargs, Some(&mut writer)).unwrap();
            let output = strip_ansi_codes(std::str::from_utf8(writer.get_ref()).unwrap());
            (exit_code, output)
        }

        #[test]
        fn test_diff_symlink_to_same_file() {
            let dir = TempDir::new();
            let foo = dir.0.join("foo");
            let bar = dir.0.join("bar");
            fs::write(&foo, "hello\n").unwrap();
            symlink(&foo, &bar).unwrap();

            let (exit_code, output) = run_delta_diff(&foo, &bar);
            assert_eq!(exit_code, 0);
            assert_eq!(output, "");
        }

        #[test]
        fn test_diff_symlink_to_different_file() {
            let dir = TempDir::new();
            let foo = dir.0.join("foo");
            let target = dir.0.join("target");
            let bar = dir.0.join("bar");
            fs::write(&foo, "hello\n").unwrap();
            fs::write(&target, "world\n").unwrap();
            symlink(&target, &bar).unwrap();

            let (exit_code, output) = run_delta_diff(&foo, &bar);
            assert_eq!(exit_code, 1);
            assert!(output.contains("hello"), "output: {}", output);
            assert!(output.contains("world"), "output: {}", output);
            assert!(!output.contains("removed:"), "output: {}", output);
            assert!(!output.contains("added:"), "output: {}", output);
        }

        #[test]
        fn test_diff_both_symlinks_and_chained_symlink() {
            let dir = TempDir::new();
            let a = dir.0.join("a.txt");
            let b = dir.0.join("b.txt");
            let link_a = dir.0.join("link_a");
            let link_b1 = dir.0.join("link_b1");
            let link_b2 = dir.0.join("link_b2");
            fs::write(&a, "alpha\n").unwrap();
            fs::write(&b, "beta\n").unwrap();
            symlink(&a, &link_a).unwrap();
            symlink(&b, &link_b1).unwrap();
            symlink(&link_b1, &link_b2).unwrap();

            let (exit_code, output) = run_delta_diff(&link_a, &link_b2);
            assert_eq!(exit_code, 1);
            assert!(output.contains("alpha"), "output: {}", output);
            assert!(output.contains("beta"), "output: {}", output);
        }

        #[test]
        fn test_diff_symlink_to_directory() {
            let dir = TempDir::new();
            let dir1 = dir.0.join("dir1");
            let dir2 = dir.0.join("dir2");
            let link_dir2 = dir.0.join("link_dir2");
            fs::create_dir(&dir1).unwrap();
            fs::create_dir(&dir2).unwrap();
            fs::write(dir1.join("f.txt"), "one\n").unwrap();
            fs::write(dir2.join("f.txt"), "two\n").unwrap();
            symlink(&dir2, &link_dir2).unwrap();

            let (exit_code, output) = run_delta_diff(&dir1, &link_dir2);
            assert_eq!(exit_code, 1);
            assert!(output.contains("one"), "output: {}", output);
            assert!(output.contains("two"), "output: {}", output);
            assert!(!output.contains("removed:"), "output: {}", output);
            assert!(!output.contains("added:"), "output: {}", output);
        }

        #[test]
        fn test_diff_broken_symlink_errors() {
            let dir = TempDir::new();
            let foo = dir.0.join("foo");
            let broken = dir.0.join("broken");
            fs::write(&foo, "hello\n").unwrap();
            symlink(dir.0.join("does-not-exist"), &broken).unwrap();

            let (exit_code, output) = run_delta_diff(&foo, &broken);
            assert_eq!(exit_code, 2);
            assert_eq!(output, "");
        }

        #[test]
        fn test_diff_broken_symlink_does_not_spawn_pager() {
            let dir = TempDir::new();
            let foo = dir.0.join("foo");
            let broken = dir.0.join("broken");
            let marker = dir.0.join("pager-was-spawned");
            fs::write(&foo, "hello\n").unwrap();
            symlink(dir.0.join("does-not-exist"), &broken).unwrap();

            let pager = format!("touch {}", marker.display());
            let runargs = vec![
                OsString::from("--no-gitconfig"),
                OsString::from("--paging=always"),
                OsString::from("--pager"),
                OsString::from(pager),
                foo.into_os_string(),
                broken.into_os_string(),
            ];
            let exit_code = crate::run_app(runargs, None).unwrap();
            assert_eq!(exit_code, 2);
            assert!(!marker.exists(), "pager should not be spawned on error");
        }
    }
}
