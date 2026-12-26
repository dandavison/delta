mod remote;

pub use remote::{GitRemoteRepo, RemoteHostTypes};

use crate::cli;
use crate::env::DeltaEnv;
use regex::Regex;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::Path;

use lazy_static::lazy_static;

pub struct GitConfig {
    config: git2::Config,
    config_from_env_var: HashMap<String, String>,
    pub enabled: bool,
    repo: Option<git2::Repository>,
    remote_url: OnceCell<Option<GitRemoteRepo>>,
    // To make GitConfig cloneable when testing (in turn to make Config cloneable):
    #[cfg(test)]
    path: std::path::PathBuf,
    #[cfg(test)]
    test_remote_url: Option<String>,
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
            path: self.path.clone(),
            test_remote_url: self.test_remote_url.clone(),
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
pub fn open(dir: Option<&std::path::Path>) -> (Option<git2::Repository>, Option<git2::Config>) {
    let no_system = git_config_nosystem();
    let repo = dir.and_then(|dir| {
        // FROM_ENV makes libgit2 read the GIT_CONFIG_* environment variables.
        git2::Repository::open_ext(
            dir,
            git2::RepositoryOpenFlags::FROM_ENV,
            std::iter::empty::<&std::ffi::OsStr>(),
        )
        .ok()
    });
    let config = match &repo {
        Some(repo) => repo.config().ok(),
        None => open_global_and_system(no_system).ok(),
    };
    (repo, config)
}

/// The user's and the system's git config. `git2::Config::open_default` ignores the GIT_CONFIG_*
/// environment variables, so when one is set this adds the files that git would read.
fn open_global_and_system(no_system: bool) -> Result<git2::Config, git2::Error> {
    use git2::ConfigLevel;
    use std::env::var_os;
    use std::path::PathBuf;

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
            path: std::path::PathBuf::from("/invalid_null.git"),
            test_remote_url: None,
        })
    }

    #[cfg(test)]
    pub fn for_testing_with_remote_url(remote_url: &str) -> Option<Self> {
        Some(GitConfig {
            config: git2::Config::new().unwrap(),
            config_from_env_var: HashMap::new(),
            enabled: true,
            repo: None,
            remote_url: OnceCell::new(),
            path: std::path::PathBuf::from("/invalid_null.git"),
            test_remote_url: Some(remote_url.to_string()),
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
                    #[cfg(test)]
                    path: path.into(),
                    #[cfg(test)]
                    test_remote_url: None,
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
    fn get_remote_url_impl(&self, custom_hosts: &RemoteHostTypes) -> Option<GitRemoteRepo> {
        if let Some(url) = &self.test_remote_url {
            GitRemoteRepo::parse_with_hosts(url, custom_hosts).ok()
        } else if let Some(repo) = &self.repo {
            remote_url_from_repo(repo, custom_hosts)
        } else {
            GitRemoteRepo::for_testing()
        }
    }

    #[cfg(not(test))]
    fn get_remote_url_impl(&self, custom_hosts: &RemoteHostTypes) -> Option<GitRemoteRepo> {
        self.repo
            .as_ref()
            .and_then(|repo| remote_url_from_repo(repo, custom_hosts))
    }

    pub fn get_remote_url(&self, custom_hosts: &RemoteHostTypes) -> &Option<GitRemoteRepo> {
        self.remote_url
            .get_or_init(|| self.get_remote_url_impl(custom_hosts))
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
            f(name, entry.value());
        }
    }
}

pub(crate) fn remote_url_from_repo(
    repo: &git2::Repository,
    custom_hosts: &RemoteHostTypes,
) -> Option<GitRemoteRepo> {
    repo.find_remote("origin")
        .ok()?
        .url()
        .and_then(|url| GitRemoteRepo::parse_with_hosts(url, custom_hosts).ok())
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
            entry.value()?.parse().ok()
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

    #[test]
    fn test_remote_url_from_repo_with_custom_host() {
        let dir = std::env::temp_dir().join(format!(
            "delta_test_remote_url_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let repo = git2::Repository::init(&dir).unwrap();
        repo.remote("origin", "git@github.company.com:org/repo.git")
            .unwrap();

        let hosts = super::RemoteHostTypes::parse("github.company.com => github").unwrap();
        let parsed = super::remote_url_from_repo(&repo, &hosts);
        assert_eq!(
            parsed,
            Some(super::GitRemoteRepo::GitHub {
                base_url: "https://github.company.com".to_string(),
                slug: "org/repo".to_string(),
            })
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
