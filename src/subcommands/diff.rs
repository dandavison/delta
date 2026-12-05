use std::path::Path;

use crate::config::{self};

use crate::utils::git::retrieve_git_version;

use crate::subcommands::{SubCmdKind, SubCommand};
use std::ffi::OsString;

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

    let via_process_substitution =
        |f: &Path| f.starts_with("/proc/self/fd/") || f.starts_with("/dev/fd/");
    let resolve_symlink_to_regular_file = |file: &Path| {
        if via_process_substitution(file) {
            return (file.as_os_str().to_owned(), false);
        }

        let is_symlink_to_regular_file = match std::fs::symlink_metadata(file) {
            Ok(metadata) if metadata.file_type().is_symlink() => std::fs::metadata(file)
                .map(|metadata| metadata.file_type().is_file())
                .unwrap_or(false),
            _ => false,
        };

        if is_symlink_to_regular_file {
            file.canonicalize()
                .map(|path| (path.into_os_string(), true))
                .unwrap_or_else(|_| (file.as_os_str().to_owned(), false))
        } else {
            (file.as_os_str().to_owned(), false)
        }
    };
    let (minus_file_resolved, minus_file_was_resolved) =
        resolve_symlink_to_regular_file(minus_file);
    let (plus_file_resolved, plus_file_was_resolved) = resolve_symlink_to_regular_file(plus_file);
    let symlink_was_resolved = minus_file_was_resolved || plus_file_was_resolved;
    let preserve_labels = symlink_was_resolved
        && !via_process_substitution(minus_file)
        && !via_process_substitution(plus_file);
    // https://stackoverflow.com/questions/22706714/why-does-git-diff-not-work-with-process-substitution
    // git <2.42 does not support process substitution
    let (differ, diff_cmd) = match retrieve_git_version() {
        Some(version)
            if !preserve_labels
                && (version >= (2, 42)
                    || !(via_process_substitution(minus_file)
                        || via_process_substitution(plus_file))) =>
        {
            (
                SubCmdKind::GitDiff,
                vec!["git", "diff", "--no-index", "--color"],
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

    let mut diff_cmd = diff_cmd.iter().map(OsString::from).collect::<Vec<_>>();
    if preserve_labels {
        // `git diff --no-index` has no label override; `diff -L` preserves the
        // original CLI names while comparing the resolved regular files.
        diff_cmd.push(OsString::from("-L"));
        diff_cmd.push(minus_file.as_os_str().to_owned());
        diff_cmd.push(OsString::from("-L"));
        diff_cmd.push(plus_file.as_os_str().to_owned());
    }
    diff_cmd.extend(
        diff_args
            .iter()
            .filter(|s| !s.is_empty())
            .map(OsString::from),
    );
    diff_cmd.push(OsString::from("--"));
    diff_cmd.push(minus_file_resolved);
    diff_cmd.push(plus_file_resolved);
    Ok(SubCommand::new(differ, diff_cmd))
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_FILE_ID: AtomicUsize = AtomicUsize::new(0);

    use super::diff_args_set_unified_context;

    use rstest::rstest;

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

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_diff_same_content_regular_file_and_symlink() {
        let id = TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("delta-diff-symlink-{}-{id}", std::process::id()));
        let mut writer = Cursor::new(vec![]);
        let regular_file = base.with_extension("regular");
        let symlink_file = base.with_extension("symlink");
        std::fs::write(&regular_file, "same content\n").unwrap();
        std::os::unix::fs::symlink(&regular_file, &symlink_file).unwrap();

        let exit_code = crate::run_app(
            vec![
                regular_file.clone().into_os_string(),
                symlink_file.clone().into_os_string(),
            ],
            Some(&mut writer),
        );

        std::fs::remove_file(&symlink_file).unwrap();
        std::fs::remove_file(&regular_file).unwrap();

        assert_eq!(exit_code.unwrap(), 0);
        assert!(writer.get_ref().is_empty());
    }
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_diff_different_content_regular_file_and_symlink() {
        let id = TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "delta-diff-symlink-different-{}-{id}",
            std::process::id()
        ));
        let mut writer = Cursor::new(vec![]);
        let regular_file = base.with_extension("regular");
        let target_file = base.with_extension("target");
        let symlink_file = base.with_extension("symlink");
        std::fs::write(&regular_file, "regular content\n").unwrap();
        std::fs::write(&target_file, "different content\n").unwrap();
        std::os::unix::fs::symlink(&target_file, &symlink_file).unwrap();

        let exit_code = crate::run_app(
            vec![
                regular_file.clone().into_os_string(),
                symlink_file.clone().into_os_string(),
            ],
            Some(&mut writer),
        );

        std::fs::remove_file(&symlink_file).unwrap();
        std::fs::remove_file(&target_file).unwrap();
        std::fs::remove_file(&regular_file).unwrap();

        assert_eq!(exit_code.unwrap(), 1);
        assert!(!writer.get_ref().is_empty());
        let output = std::str::from_utf8(writer.get_ref()).unwrap();
        assert!(output.contains(regular_file.to_string_lossy().as_ref()));
        assert!(output.contains(symlink_file.to_string_lossy().as_ref()));
    }
}
