use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use crate::config::Config;

use super::process::calling_process;

// Infer absolute path to `relative_path`.
pub fn absolute_path(relative_path: &str, config: &Config) -> Option<PathBuf> {
    if let Some((_, toplevel)) = piped_base(config, relative_path) {
        // The input's paths are repo-root-relative. When the display was relativized it is
        // relative to the user's directory; otherwise it is still git's root-relative path.
        let relativized =
            config.relative_paths && !calling_process().paths_in_input_are_relative_to_cwd();
        let base = if relativized {
            config.cwd_of_user_shell_process.as_ref()?
        } else {
            toplevel
        };
        return Some(normalize_path(base.join(relative_path)));
    }
    // git was told to relativize, so even in pager mode the paths are cwd-relative.
    if config.cwd_relative_to_repo_root.is_some() && git_diff_relative(config) == Some(true) {
        if let Some(user_dir) = config.cwd_of_user_shell_process.as_ref() {
            return Some(normalize_path(user_dir.join(relative_path)));
        }
    }
    match (
        &config.cwd_of_delta_process,
        &config.cwd_of_user_shell_process,
        calling_process().paths_in_input_are_relative_to_cwd() || config.relative_paths,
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

#[allow(clippy::needless_borrows_for_generic_args)] // Lint has known problems, &path != path
/// Relativize `path` if delta `config` demands that and paths are not already relativized by git.
pub fn relativize_path_maybe(path: &mut String, config: &Config) {
    if !config.relative_paths || calling_process().paths_in_input_are_relative_to_cwd() {
        // Still resolve the decision, so absolute_path sees the same answer.
        let _ = piped_base(config, path.as_str());
        return;
    }
    // git was told to relativize: the paths are already cwd-relative, so the prefix must not be
    // applied. This is the pager + diff.relative cell.
    if config.cwd_relative_to_repo_root.is_some() && git_diff_relative(config) == Some(true) {
        let _ = piped_base(config, path.as_str());
        return;
    }
    if let Some((prefix, _)) = piped_base(config, path.as_str()) {
        if let Some(new_path) = relativize_to_prefix(path, prefix) {
            *path = new_path;
        }
        return;
    }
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
    let _ = inner_relativize();
}

/// The decision, resolved once at the first path delta sees. `None` means "leave the input as
/// master leaves it"; `Some((prefix, toplevel))` means the input's paths are repo-root-relative.
fn piped_base<'a>(config: &'a Config, first_path: &str) -> Option<&'a (String, PathBuf)> {
    config
        .piped_base
        .get_or_init(|| resolve_piped_base(config, first_path))
        .as_ref()
}

/// git's `diff.relative` setting, read once per run.
fn git_diff_relative(config: &Config) -> Option<bool> {
    *config
        .diff_relative
        .get_or_init(crate::utils::git::diff_relative)
}

fn resolve_piped_base(config: &Config, first_path: &str) -> Option<(String, PathBuf)> {
    // delta ran git itself; the paths are what the user typed.
    if config.minus_file.is_some() || config.plus_file.is_some() {
        return None;
    }
    if !(config.relative_paths || config.hyperlinks) {
        return None;
    }
    // Pager mode: GIT_PREFIX already supplies the base, and master handles it.
    if config.cwd_relative_to_repo_root.is_some() {
        return None;
    }
    // Only git's own diff format can carry repo-root-relative paths.
    let source = *config.source.get()?;
    if source != crate::delta::Source::GitDiff {
        return None;
    }
    // The caller already told us the paths are cwd-relative.
    if calling_process().paths_in_input_are_relative_to_cwd() {
        return None;
    }
    // git was told to relativize.
    if git_diff_relative(config) == Some(true) {
        return None;
    }
    let (prefix, toplevel) = crate::utils::git::prefix_and_toplevel()?;
    if prefix.is_empty() {
        return None;
    }
    // Evidence guard: the first path must start inside the prefix, or we would be guessing.
    let prefix_first = prefix.split('/').next().unwrap_or("");
    let path_first = first_path.split('/').next().unwrap_or("");
    if unescape_component(path_first) != unescape_component(prefix_first) {
        return None;
    }
    Some((prefix, toplevel))
}

/// Undo git's C-style quoting for one path component, for comparison only. Nothing that is
/// displayed or linked is unescaped.
fn unescape_component(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') {
        return Cow::Borrowed(s);
    }
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            let c = b[i + 1];
            if i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
                // Byte arithmetic, never a &str slice: the bytes after the escape may be part of
                // a multi-byte character and slicing there would panic.
                let v = (b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0');
                out.push(v);
                i += 4;
                continue;
            }
            let simple = match c {
                b'"' => Some(b'"'),
                b'\\' => Some(b'\\'),
                b't' => Some(b'\t'),
                b'n' => Some(b'\n'),
                b'r' => Some(b'\r'),
                b'a' => Some(7),
                b'b' => Some(8),
                b'f' => Some(12),
                b'v' => Some(11),
                _ => None,
            };
            if let Some(v) = simple {
                out.push(v);
                i += 2;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    Cow::Owned(String::from_utf8_lossy(&out).into_owned())
}

/// One component-wise relative computation. The result keeps git's escaped form, so nothing
/// displayed changes. In-prefix, out-of-prefix and non-ASCII prefixes all fall out of this.
fn relativize_to_prefix(path: &str, prefix: &str) -> Option<String> {
    if Path::new(path).is_absolute() {
        return None;
    }
    let path_comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    let prefix_comps: Vec<&str> = prefix.split('/').filter(|c| !c.is_empty()).collect();
    let mut i = 0;
    while i < prefix_comps.len()
        && i < path_comps.len()
        && unescape_component(prefix_comps[i]) == unescape_component(path_comps[i])
    {
        i += 1;
    }
    if i == prefix_comps.len() {
        let stripped = path_comps[i..].join("/");
        // A path equal to the prefix itself has nothing left to show; leave it alone.
        if stripped.is_empty() {
            return None;
        }
        Some(stripped)
    } else {
        let mut out = "../".repeat(prefix_comps.len() - i);
        out.push_str(&path_comps[i..].join("/"));
        Some(out)
    }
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
