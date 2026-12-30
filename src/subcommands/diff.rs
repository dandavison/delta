use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::{self};

use crate::utils::git::retrieve_git_version;

use crate::subcommands::{SubCmdKind, SubCommand};

/// Git's xdiff refuses to diff files larger than `MAX_XDIFF_SIZE` (`1024 * 1024 * 1023`, i.e.,
/// 1 GiB - 1 MiB); see `xdiff-interface.h` and `xdi_diff()` in `xdiff-interface.c`.
const MAX_GIT_XDIFF_SIZE: u64 = 1024 * 1024 * 1023;

/// Build `git diff` command for the files provided on the command line. Fall back to
/// `diff` if the supplied "files" use process substitution or exceed git's xdiff size limit.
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

    let resolved_minus = resolve_symlink(minus_file, config)?;
    let resolved_plus = resolve_symlink(plus_file, config)?;

    // https://stackoverflow.com/questions/22706714/why-does-git-diff-not-work-with-process-substitution
    // git <2.42 does not support process substitution.
    // git's xdiff also refuses files larger than MAX_GIT_XDIFF_SIZE (1 GiB - 1 MiB).
    let exceeds_git_xdiff_limit =
        exceeds_git_xdiff_size(&resolved_minus) || exceeds_git_xdiff_size(&resolved_plus);
    let (differ, mut diff_cmd) = match retrieve_git_version() {
        Some(version)
            if !exceeds_git_xdiff_limit
                && (version >= (2, 42)
                    || !(via_process_substitution(&resolved_minus)
                        || via_process_substitution(&resolved_plus))) =>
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

fn exceeds_git_xdiff_size(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.len() > MAX_GIT_XDIFF_SIZE)
        .unwrap_or(false)
}

/// If `path` is a symlink (and not a process-substitution fd), resolve it to its target so
/// `git diff --no-index` diffs the target's contents instead of the symlink path string.
fn resolve_symlink(path: &Path, config: &config::Config) -> Result<PathBuf, i32> {
    if via_process_substitution(path) {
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
        _ => Ok(path.to_path_buf()),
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

    #[cfg(unix)]
    mod large_file_tests {
        use std::ffi::OsString;
        use std::fs::{self, File};
        use std::os::unix::fs::symlink;
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::super::{build_diff_cmd, MAX_GIT_XDIFF_SIZE};
        use crate::subcommands::SubCmdKind;
        use crate::tests::integration_test_utils::make_config_from_args;
        use crate::utils::git::retrieve_git_version;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);

        struct TempDir(PathBuf);

        impl TempDir {
            fn new() -> Self {
                let n = COUNTER.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "delta-diff-large-file-test-{}-{n}",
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

        fn create_sparse_file(path: &Path, size: u64) {
            let file = File::create(path).unwrap();
            file.set_len(size).unwrap();
        }

        fn make_diff_config(
            minus: &Path,
            plus: &Path,
            extra_args: &[&str],
        ) -> crate::config::Config {
            let mut config = make_config_from_args(extra_args);
            config.minus_file = Some(minus.to_path_buf());
            config.plus_file = Some(plus.to_path_buf());
            config
        }

        #[test]
        fn test_build_diff_cmd_uses_diff_when_minus_file_exceeds_git_xdiff_limit() {
            let dir = TempDir::new();
            let large = dir.0.join("large.txt");
            let small = dir.0.join("small.txt");
            create_sparse_file(&large, MAX_GIT_XDIFF_SIZE + 1);
            fs::write(&small, "hello\n").unwrap();

            let config = make_diff_config(&large, &small, &[]);
            let subcmd = build_diff_cmd(&large, &small, &config).unwrap();

            assert_eq!(subcmd.kind, SubCmdKind::Diff);
            assert_eq!(
                subcmd.args,
                vec![
                    OsString::from("diff"),
                    OsString::from("-U3"),
                    OsString::from("--"),
                    large.into_os_string(),
                    small.into_os_string(),
                ]
            );
        }

        #[test]
        fn test_build_diff_cmd_uses_diff_when_plus_file_exceeds_git_xdiff_limit() {
            let dir = TempDir::new();
            let small = dir.0.join("small.txt");
            let large = dir.0.join("large.txt");
            fs::write(&small, "hello\n").unwrap();
            create_sparse_file(&large, MAX_GIT_XDIFF_SIZE + 1);

            let config = make_diff_config(&small, &large, &[]);
            let subcmd = build_diff_cmd(&small, &large, &config).unwrap();

            assert_eq!(subcmd.kind, SubCmdKind::Diff);
            assert_eq!(
                subcmd.args,
                vec![
                    OsString::from("diff"),
                    OsString::from("-U3"),
                    OsString::from("--"),
                    small.into_os_string(),
                    large.into_os_string(),
                ]
            );
        }

        #[test]
        fn test_build_diff_cmd_uses_diff_for_symlink_to_large_file() {
            let dir = TempDir::new();
            let target = dir.0.join("target.txt");
            let link = dir.0.join("link.txt");
            let small = dir.0.join("small.txt");
            create_sparse_file(&target, MAX_GIT_XDIFF_SIZE + 1);
            symlink(&target, &link).unwrap();
            fs::write(&small, "hello\n").unwrap();

            let config = make_diff_config(&link, &small, &[]);
            let subcmd = build_diff_cmd(&link, &small, &config).unwrap();

            assert_eq!(subcmd.kind, SubCmdKind::Diff);
        }

        #[test]
        fn test_build_diff_cmd_large_file_respects_custom_unified_diff_args() {
            let dir = TempDir::new();
            let large = dir.0.join("large.txt");
            let small = dir.0.join("small.txt");
            create_sparse_file(&large, MAX_GIT_XDIFF_SIZE + 1);
            fs::write(&small, "hello\n").unwrap();

            let config = make_diff_config(&large, &small, &["--diff-args=-U5"]);
            let subcmd = build_diff_cmd(&large, &small, &config).unwrap();

            assert_eq!(subcmd.kind, SubCmdKind::Diff);
            assert_eq!(
                subcmd.args,
                vec![
                    OsString::from("diff"),
                    OsString::from("-U5"),
                    OsString::from("--"),
                    large.into_os_string(),
                    small.into_os_string(),
                ]
            );
        }

        #[test]
        fn test_build_diff_cmd_keeps_git_diff_at_git_xdiff_limit() {
            if retrieve_git_version().is_none() {
                return;
            }
            let dir = TempDir::new();
            let at_limit = dir.0.join("at_limit.txt");
            let small = dir.0.join("small.txt");
            create_sparse_file(&at_limit, MAX_GIT_XDIFF_SIZE);
            fs::write(&small, "hello\n").unwrap();

            let config = make_diff_config(&at_limit, &small, &[]);
            let subcmd = build_diff_cmd(&at_limit, &small, &config).unwrap();

            assert_eq!(subcmd.kind, SubCmdKind::GitDiff);
        }
    }
}
