use std::path::{Component, Path, PathBuf};

use crate::config::Config;

use super::process::calling_process;

// Infer absolute path to `relative_path`.
pub fn absolute_path(relative_path: &str, config: &Config) -> Option<PathBuf> {
    if let Some(path) = absolute_path_of_delta_diff_input(relative_path, config) {
        return Some(path);
    }
    match (
        &config.cwd_of_delta_process,
        &config.cwd_of_user_shell_process,
        paths_in_input_are_relative_to_cwd(config) || config.relative_paths,
    ) {
        // Note that if we were invoked by git then cwd_of_delta_process == repo_root
        (Some(cwd_of_delta_process), _, false) => Some(cwd_of_delta_process.join(relative_path)),
        (_, Some(cwd_of_user_shell_process), true) => {
            Some(cwd_of_user_shell_process.join(relative_path))
        }
        (Some(cwd_of_delta_process), None, true) => {
            // This might occur when piping from git to delta?
            Some(cwd_of_delta_process.join(relative_path))
        }
        _ => None,
    }
    .map(normalize_path)
}

/// When delta compares two files (`delta file_a file_b`) it runs `git diff --no-index` on them.
/// For an absolute input path, git writes the path into the diff with its root (e.g. the leading
/// `/`) stripped, so the parsed path looks relative (e.g. `etc/a.txt` for `/etc/a.txt`). Resolve
/// it back to the absolute path the user passed instead of joining it onto delta's cwd.
fn absolute_path_of_delta_diff_input(relative_path: &str, config: &Config) -> Option<PathBuf> {
    // Only the two-file diff mode sets both paths; a single file argument is a patch to display.
    let plus_file = config.plus_file.as_deref()?;
    let minus_file = config.minus_file.as_deref()?;
    let diff_components: Vec<&std::ffi::OsStr> =
        normal_components(Path::new(relative_path)).collect();
    IntoIterator::into_iter([minus_file, plus_file]).find_map(|input| {
        (input.is_absolute() && normal_components(input).eq(diff_components.iter().copied()))
            .then(|| normalize_path(input))
    })
}

fn normal_components(path: &Path) -> impl Iterator<Item = &std::ffi::OsStr> {
    path.components().filter_map(|component| match component {
        Component::Normal(name) => Some(name),
        _ => None,
    })
}

#[allow(clippy::needless_borrows_for_generic_args)] // Lint has known problems, &path != path
/// Relativize `path` if delta `config` demands that and paths are not already relativized by git.
pub fn relativize_path_maybe(path: &mut String, config: &Config) {
    let mut inner_relativize = || -> Option<()> {
        let base = config.cwd_relative_to_repo_root.as_deref()?;
        let relative_path = pathdiff::diff_paths(&path, base)?;
        if relative_path.is_relative() {
            #[cfg(target_os = "windows")]
            // '/dev/null' is converted to '\dev\null' and considered relative. Work
            // around that by leaving all paths like that untouched:
            if relative_path.starts_with(Path::new(r"\")) {
                return None;
            }
            *path = relative_path.to_string_lossy().into_owned();
        }
        Some(())
    };
    if config.relative_paths && !paths_in_input_are_relative_to_cwd(config) {
        let _ = inner_relativize();
    }
}

fn paths_in_input_are_relative_to_cwd(config: &Config) -> bool {
    let git_diff_relative = config
        .git_config()
        .and_then(|git_config| git_config.get::<bool>("diff.relative"))
        .unwrap_or(false);
    calling_process().paths_in_input_are_relative_to_cwd(git_diff_relative)
}

/// Return current working directory of the user's shell process. I.e. the directory which they are
/// in when delta exits. This is the directory relative to which the file paths in delta output are
/// constructed if they are using either (a) delta's relative-paths option or (b) git's --relative
/// flag.
pub fn cwd_of_user_shell_process(
    cwd_of_delta_process: Option<&PathBuf>,
    cwd_relative_to_repo_root: Option<&str>,
) -> Option<PathBuf> {
    match (cwd_of_delta_process, cwd_relative_to_repo_root) {
        (Some(cwd), None) => {
            // We are not a child process of git
            Some(PathBuf::from(cwd))
        }
        (Some(repo_root), Some(cwd_relative_to_repo_root)) => {
            // We are a child process of git; git spawned us from repo_root and preserved the user's
            // original cwd in the GIT_PREFIX env var (available as config.cwd_relative_to_repo_root)
            Some(PathBuf::from(repo_root).join(cwd_relative_to_repo_root))
        }
        (None, _) => {
            // Unexpected
            None
        }
    }
}

// Copied from
// https://github.com/rust-lang/cargo/blob/c6745a3d7fcea3a949c3e13e682b8ddcbd213add/crates/cargo-util/src/paths.rs#L73-L106
// as suggested by matklad: https://www.reddit.com/r/rust/comments/hkkquy/comment/fwtw53s/?utm_source=share&utm_medium=web2x&context=3
fn normalize_path<P>(path: P) -> PathBuf
where
    P: AsRef<Path>,
{
    let mut components = path.as_ref().components().peekable();
    let mut ret = if let Some(c @ Component::Prefix(..)) = components.peek().cloned() {
        components.next();
        PathBuf::from(c.as_os_str())
    } else {
        PathBuf::new()
    };

    for component in components {
        match component {
            Component::Prefix(..) => unreachable!(),
            Component::RootDir => {
                ret.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                ret.pop();
            }
            Component::Normal(c) => {
                ret.push(c);
            }
        }
    }
    ret
}

#[cfg(test)]
pub fn fake_delta_cwd_for_tests() -> PathBuf {
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/fake/delta/cwd")
    }
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\fake\delta\cwd")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::integration_test_utils::make_config_from_args;

    #[cfg(not(target_os = "windows"))]
    const ABS_A: &str = "/etc/a.txt";
    #[cfg(not(target_os = "windows"))]
    const ABS_B: &str = "/etc/b.txt";
    #[cfg(target_os = "windows")]
    const ABS_A: &str = r"C:\etc\a.txt";
    #[cfg(target_os = "windows")]
    const ABS_B: &str = r"C:\etc\b.txt";

    fn config_with_minus_file(minus: PathBuf, plus: Option<PathBuf>) -> Config {
        let mut config = make_config_from_args(&[]);
        config.minus_file = Some(minus);
        config.plus_file = plus;
        config
    }

    #[test]
    fn test_absolute_path_maps_absolute_delta_diff_input_paths() {
        // `delta /etc/a.txt /etc/b.txt` runs `git diff --no-index`, which writes the
        // paths into the diff without their root components (`etc/a.txt`, `etc/b.txt`).
        let config = config_with_minus_file(PathBuf::from(ABS_A), Some(PathBuf::from(ABS_B)));
        assert_eq!(
            absolute_path("etc/a.txt", &config),
            Some(PathBuf::from(ABS_A))
        );
        assert_eq!(
            absolute_path("etc/b.txt", &config),
            Some(PathBuf::from(ABS_B))
        );
        // A path unrelated to the two inputs is still resolved relative to delta's cwd.
        assert_eq!(
            absolute_path("etc/c.txt", &config),
            Some(fake_delta_cwd_for_tests().join("etc/c.txt"))
        );
    }

    #[test]
    fn test_absolute_path_keeps_cwd_join_for_relative_delta_diff_inputs() {
        let config =
            config_with_minus_file(PathBuf::from("etc/a.txt"), Some(PathBuf::from("etc/b.txt")));
        assert_eq!(
            absolute_path("etc/a.txt", &config),
            Some(fake_delta_cwd_for_tests().join("etc/a.txt"))
        );
    }

    #[test]
    fn test_absolute_path_does_not_map_single_file_argument_mode() {
        let config = config_with_minus_file(PathBuf::from(ABS_A), None);
        assert_eq!(
            absolute_path("etc/a.txt", &config),
            Some(fake_delta_cwd_for_tests().join("etc/a.txt"))
        );
    }
}
