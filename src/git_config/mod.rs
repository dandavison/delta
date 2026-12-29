mod remote;

pub use remote::GitRemoteRepo;

use crate::cli;
use crate::env::DeltaEnv;
use regex::Regex;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lazy_static::lazy_static;

pub struct GitConfig {
    config: git2::Config,
    config_from_env_var: HashMap<String, String>,
    pub enabled: bool,
    repo: Option<git2::Repository>,
    remote_url: OnceCell<Option<GitRemoteRepo>>,
    is_sha256: OnceCell<bool>,
    // To make GitConfig cloneable when testing (in turn to make Config cloneable):
    #[cfg(test)]
    path: std::path::PathBuf,
}

#[cfg(test)]
impl Clone for GitConfig {
    fn clone(&self) -> Self {
        assert!(self.repo.is_none());
        GitConfig {
            // Assumes no test modifies the file pointed to by `path`
            config: git2::Config::open(&self.path).unwrap(),
            config_from_env_var: self.config_from_env_var.clone(),
            enabled: self.enabled,
            repo: None,
            remote_url: OnceCell::new(),
            is_sha256: OnceCell::new(),
            path: self.path.clone(),
        }
    }
}

/// Stop libgit2 reading `~/.config/git/config` when `GIT_CONFIG_GLOBAL` is set, as git does. This
/// also stops libgit2 finding the ignore and attributes files in `~/.config/git`, which git still
/// reads, so the TUI, which uses libgit2 for ignore files, does not call this; there, delta still
/// reads `~/.config/git/config` in a repository when `GIT_CONFIG_GLOBAL` is set. Call this before
/// starting any threads.
pub fn init() {
    if std::env::var_os("GIT_CONFIG_GLOBAL").is_some() {
        // SAFETY: no other thread exists yet.
        unsafe { git2::opts::set_search_path(git2::ConfigLevel::XDG, "") }.unwrap_or_else(|err| {
            crate::fatal(format!("Failed to read git config: {}", err.message()));
        });
    }
}

/// The repository at or above `dir`, and the git config delta reads there: the repository's, or
/// outside a repository the user's and the system's. Like git, this honors `GIT_CONFIG_GLOBAL`,
/// `GIT_CONFIG_SYSTEM` and `GIT_CONFIG_NOSYSTEM`.
///
/// libgit2 cannot open a SHA-256 repository, so for one there is no repository, only its config.
pub fn open(dir: Option<&std::path::Path>) -> (Option<git2::Repository>, Option<git2::Config>) {
    let no_system = git_config_nosystem();
    let mut sha256_dir = None;
    let repo = dir.and_then(|dir| {
        // FROM_ENV makes libgit2 read the GIT_CONFIG_* environment variables.
        git2::Repository::open_ext(
            dir,
            git2::RepositoryOpenFlags::FROM_ENV,
            std::iter::empty::<&std::ffi::OsStr>(),
        )
        .map_err(|err| {
            // This is how libgit2 fails on an object format that it does not know.
            if err.code() == git2::ErrorCode::Invalid {
                sha256_dir = Some(dir);
            }
        })
        .ok()
    });
    let config = match &repo {
        Some(repo) => repo.config().ok(),
        None => open_global_and_system(no_system).ok().map(|mut config| {
            if let Some(dir) = sha256_dir {
                add_sha256_repository_config(&mut config, dir);
            }
            config
        }),
    };
    (repo, config)
}

/// Add the config of the SHA-256 repository at or above `dir`, if there is one.
///
/// This asks git for the config's path rather than looking for it, since libgit2 fails on the
/// object format before it checks who owns the repository. git does check (`safe.directory`), and
/// delta must not use the config of a repository that git does not trust: it can name commands.
fn add_sha256_repository_config(config: &mut git2::Config, dir: &Path) {
    let Some((config_path, worktree_config_path)) = sha256_repository_config_paths(dir) else {
        return;
    };
    let _ = config.add_file(&config_path, git2::ConfigLevel::Local, false);
    if config
        .get_bool("extensions.worktreeConfig")
        .unwrap_or(false)
        && worktree_config_path.exists()
    {
        let _ = config.add_file(&worktree_config_path, git2::ConfigLevel::Worktree, false);
    }
}

/// The paths of the `config` and `config.worktree` files of the repository at or above `dir`, if
/// git trusts that repository and it is a SHA-256 one.
fn sha256_repository_config_paths(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let output = std::process::Command::new(grep_cli::resolve_binary("git").ok()?)
        .current_dir(dir)
        .args(["rev-parse", "--show-object-format"])
        .args(["--git-path", "config", "--git-path", "config.worktree"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let mut lines = stdout.lines();
    if lines.next()? != "sha256" {
        return None;
    }
    // git prints paths that are absolute or relative to `dir`.
    Some((dir.join(lines.next()?), dir.join(lines.next()?)))
}

/// The user's and the system's git config. `git2::Config::open_default` ignores the GIT_CONFIG_*
/// environment variables, so when one is set this adds the files that git would read.
fn open_global_and_system(no_system: bool) -> Result<git2::Config, git2::Error> {
    use git2::ConfigLevel;
    use std::env::var_os;

    let global = var_os("GIT_CONFIG_GLOBAL").map(PathBuf::from);
    let system = var_os("GIT_CONFIG_SYSTEM").map(PathBuf::from);
    if global.is_none() && system.is_none() && !no_system {
        return git2::Config::open_default();
    }

    let mut config = git2::Config::new()?;
    if !no_system {
        if let Some(path) = system.or_else(|| git2::Config::find_system().ok()) {
            config.add_file(&path, ConfigLevel::System, false)?;
        }
    }
    match global {
        Some(path) => config.add_file(&path, ConfigLevel::Global, false)?,
        None => {
            if let Ok(path) = git2::Config::find_xdg() {
                config.add_file(&path, ConfigLevel::XDG, false)?;
            }
            if let Ok(path) = git2::Config::find_global() {
                config.add_file(&path, ConfigLevel::Global, false)?;
            }
        }
    }
    Ok(config)
}

/// Whether `GIT_CONFIG_NOSYSTEM` says not to read the system git config. Like git, this exits with
/// an error when the value is not a boolean.
fn git_config_nosystem() -> bool {
    match std::env::var_os("GIT_CONFIG_NOSYSTEM") {
        Some(value) => git2::Config::parse_bool(value.clone()).unwrap_or_else(|_| {
            crate::fatal(format!(
                "GIT_CONFIG_NOSYSTEM='{}' is not valid. Set it to true or false, or unset it.",
                value.to_string_lossy()
            ))
        }),
        None => false,
    }
}

impl GitConfig {
    #[cfg(not(test))]
    pub fn try_create(env: &DeltaEnv) -> Option<Self> {
        use crate::fatal;

        let (repo, config) = open(env.current_dir.as_deref());
        match config {
            Some(mut config) => {
                let config = config.snapshot().unwrap_or_else(|err| {
                    fatal(format!("Failed to read git config: {err}"));
                });
                Some(Self {
                    config,
                    config_from_env_var: parse_config_from_env_var(env),
                    repo,
                    enabled: true,
                    remote_url: OnceCell::new(),
                    is_sha256: OnceCell::new(),
                })
            }
            None => None,
        }
    }

    #[cfg(test)]
    pub fn try_create(_env: &DeltaEnv) -> Option<Self> {
        // Do not read local git configs when testing
        None
    }

    #[cfg(test)]
    pub fn for_testing() -> Option<Self> {
        Some(GitConfig {
            config: git2::Config::new().unwrap(),
            config_from_env_var: HashMap::new(),
            enabled: true,
            repo: None,
            remote_url: OnceCell::new(),
            is_sha256: OnceCell::new(),
            path: std::path::PathBuf::from("/invalid_null.git"),
        })
    }

    pub fn from_path(env: &DeltaEnv, path: &Path, honor_env_var: bool) -> Self {
        use crate::fatal;

        match git2::Config::open(path) {
            Ok(mut config) => {
                let config = config.snapshot().unwrap_or_else(|err| {
                    fatal(format!("Failed to read git config: {err}"));
                });

                Self {
                    config,
                    config_from_env_var: if honor_env_var {
                        parse_config_from_env_var(env)
                    } else {
                        HashMap::new()
                    },
                    repo: None,
                    enabled: true,
                    remote_url: OnceCell::new(),
                    is_sha256: OnceCell::new(),
                    #[cfg(test)]
                    path: path.into(),
                }
            }
            Err(e) => {
                fatal(format!("Failed to read git config: {}", e.message()));
            }
        }
    }

    pub fn get<T>(&self, key: &str) -> Option<T>
    where
        T: GitConfigGet,
    {
        if self.enabled {
            T::git_config_get(key, self)
        } else {
            None
        }
    }

    #[cfg(test)]
    fn get_remote_url_impl(&self) -> Option<GitRemoteRepo> {
        GitRemoteRepo::for_testing()
    }

    #[cfg(not(test))]
    fn get_remote_url_impl(&self) -> Option<GitRemoteRepo> {
        use std::str::FromStr;
        let url = match &self.repo {
            Some(repo) => repo.find_remote("origin").ok()?.url().ok()?.to_string(),
            // libgit2 cannot open a SHA-256 repository; see `open`.
            None if self.is_sha256() => self.config.get_string("remote.origin.url").ok()?,
            None => return None,
        };
        GitRemoteRepo::from_str(&url).ok()
    }

    pub fn get_remote_url(&self) -> &Option<GitRemoteRepo> {
        self.remote_url.get_or_init(|| self.get_remote_url_impl())
    }

    /// Whether this is the config of a repository whose object names are SHA-256 hashes.
    pub fn is_sha256(&self) -> bool {
        *self.is_sha256.get_or_init(|| {
            self.config
                .get_string("extensions.objectFormat")
                .is_ok_and(|format| format == "sha256")
        })
    }

    pub fn has_feature(&self, feature: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let prefix = format!("delta.{feature}.");
        if self
            .config_from_env_var
            .keys()
            .any(|k| k.starts_with(&prefix))
        {
            return true;
        }
        let pattern = format!(r"^delta\.{}\.", regex::escape(feature));
        self.config
            .entries(Some(&pattern))
            .is_ok_and(|mut entries| entries.next().is_some())
    }

    pub fn for_each<F>(&self, regex: &str, mut f: F)
    where
        F: FnMut(&str, Option<&str>),
    {
        let mut entries = self.config.entries(Some(regex)).unwrap();
        while let Some(entry) = entries.next() {
            let entry = entry.unwrap();
            let name = entry.name().unwrap();
            f(name, entry.value().ok());
        }
    }
}

fn parse_config_from_env_var(env: &DeltaEnv) -> HashMap<String, String> {
    if let Some(s) = &env.git_config_parameters {
        parse_config_from_env_var_value(s)
    } else {
        HashMap::new()
    }
}

lazy_static! {
    static ref GIT_CONFIG_PARAMETERS_REGEX: Regex = Regex::new(
        r"(?x)
        (?:                               # Non-capturing group containing union
            '(delta\.[a-z-]+)=([^']+)'    # Git <2.31.0 format
        |
            '(delta\.[a-z-]+)'='([^']+)'  # Git ≥2.31.0 format
        )
        "
    )
    .unwrap();
}

fn parse_config_from_env_var_value(s: &str) -> HashMap<String, String> {
    GIT_CONFIG_PARAMETERS_REGEX
        .captures_iter(s)
        .map(|captures| {
            let (i, j) = match (
                captures.get(1),
                captures.get(2),
                captures.get(3),
                captures.get(4),
            ) {
                (Some(_), Some(_), None, None) => (1, 2),
                (None, None, Some(_), Some(_)) => (3, 4),
                _ => (0, 0),
            };
            if (i, j) == (0, 0) {
                ("".to_string(), "".to_string())
            } else {
                (captures[i].to_string(), captures[j].to_string())
            }
        })
        .collect()
}

pub trait GitConfigGet {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self>
    where
        Self: Sized;
}

impl GitConfigGet for String {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self> {
        match git_config.config_from_env_var.get(key) {
            Some(val) => Some(val.to_string()),
            None => git_config.config.get_string(key).ok(),
        }
    }
}

impl GitConfigGet for Option<String> {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self> {
        match git_config.config_from_env_var.get(key) {
            Some(val) => Some(Some(val.to_string())),
            None => match git_config.config.get_string(key) {
                Ok(val) => Some(Some(val)),
                _ => None,
            },
        }
    }
}

impl GitConfigGet for bool {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self> {
        match git_config.config_from_env_var.get(key).map(|s| s.as_str()) {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => git_config.config.get_bool(key).ok(),
        }
    }
}

impl GitConfigGet for cli::SideBySide {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self> {
        if let Some(Ok(value)) = git_config.config_from_env_var.get(key).map(|s| s.parse()) {
            return Some(value);
        }
        let entry = git_config.config.get_entry(key).ok()?;
        if entry.has_value() {
            entry.value().ok()?.parse().ok()
        } else {
            Some(Self::On(cli::SideBySideScope::All))
        }
    }
}

impl GitConfigGet for usize {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self> {
        if let Some(s) = git_config.config_from_env_var.get(key) {
            if let Ok(n) = s.parse::<usize>() {
                return Some(n);
            }
        }
        match git_config.config.get_i64(key) {
            Ok(value) => Some(value as usize),
            _ => None,
        }
    }
}

impl GitConfigGet for f64 {
    fn git_config_get(key: &str, git_config: &GitConfig) -> Option<Self> {
        if let Some(s) = git_config.config_from_env_var.get(key) {
            if let Ok(n) = s.parse::<f64>() {
                return Some(n);
            }
        }
        match git_config.config.get_string(key) {
            Ok(value) => value.parse::<f64>().ok(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {

    use super::parse_config_from_env_var_value;

    #[test]
    fn test_parse_config_from_env_var_value() {
        // To generate test cases, use git -c ... with
        // [core]
        //     pager = env | grep GIT_CONFIG_PARAMETERS

        // We test multiple formats because the format of the value stored by
        // git in this environment variable has changed in recent versions of
        // Git. See
        // https://github.com/git/git/blob/311531c9de557d25ac087c1637818bd2aad6eb3a/Documentation/RelNotes/2.31.0.txt#L127-L130

        for env_var_value in &["'user.name=xxx'", "'user.name'='xxx'"] {
            let config = parse_config_from_env_var_value(env_var_value);
            assert!(config.is_empty());
        }

        for env_var_value in &["'delta.plus-style=green'", "'delta.plus-style'='green'"] {
            let config = parse_config_from_env_var_value(env_var_value);
            assert_eq!(config["delta.plus-style"], "green");
        }

        for env_var_value in &[
            r##"'user.name=xxx' 'delta.hunk-header-line-number-style=red "#067a00"'"##,
            r##"'user.name'='xxx' 'delta.hunk-header-line-number-style'='red "#067a00"'"##,
        ] {
            let config = parse_config_from_env_var_value(env_var_value);
            assert_eq!(
                config["delta.hunk-header-line-number-style"],
                r##"red "#067a00""##
            );
        }

        for env_var_value in &[
            r##"'user.name=xxx' 'delta.side-by-side=false'"##,
            r##"'user.name'='xxx' 'delta.side-by-side'='false'"##,
        ] {
            let config = parse_config_from_env_var_value(env_var_value);
            assert_eq!(config["delta.side-by-side"], "false");
        }

        for env_var_value in &[
            r##"'delta.plus-style=green' 'delta.side-by-side=false' 'delta.hunk-header-line-number-style=red "#067a00"'"##,
            r##"'delta.plus-style'='green' 'delta.side-by-side'='false' 'delta.hunk-header-line-number-style'='red "#067a00"'"##,
        ] {
            let config = parse_config_from_env_var_value(env_var_value);
            assert_eq!(config["delta.plus-style"], "green");
            assert_eq!(config["delta.side-by-side"], "false");
            assert_eq!(
                config["delta.hunk-header-line-number-style"],
                r##"red "#067a00""##
            );
        }
    }
}
