use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "delta-git-config-env-test-{}-{}",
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

/// `delta --show-config` run in `dir` with the given environment.
fn run_show_config(dir: &Path, envs: &[(&str, &Path)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_delta"));
    cmd.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_CONFIG_SYSTEM")
        .env_remove("GIT_DIR")
        .env_remove("DELTA_FEATURES")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .args(["--show-config"]);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.output().unwrap()
}

/// The value of `option` in `delta --show-config` run in `dir` with the given environment.
fn show_config(dir: &Path, envs: &[(&str, &Path)], option: &str) -> String {
    let out = run_show_config(dir, envs);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    stdout
        .lines()
        .find_map(|line| {
            let (key, value) = line.trim().split_once(" = ")?;
            (key.trim() == option).then(|| value.trim().to_string())
        })
        .unwrap_or_else(|| panic!("{} not in --show-config output:\n{}", option, stdout))
}

fn write_config(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, "[delta]\n    line-numbers = true\n").unwrap();
    path
}

#[test]
fn reads_git_config_global_in_repository() {
    let dir = TempDir::new();
    git2::Repository::init(dir.path()).unwrap();
    let config = write_config(dir.path(), "global.gitconfig");
    let value = show_config(
        dir.path(),
        &[("GIT_CONFIG_GLOBAL", &config)],
        "line-numbers",
    );
    assert_eq!(value, "true");
}

#[test]
fn reads_git_config_global_outside_repository() {
    let dir = TempDir::new();
    let config = write_config(dir.path(), "global.gitconfig");
    let value = show_config(
        dir.path(),
        &[("GIT_CONFIG_GLOBAL", &config)],
        "line-numbers",
    );
    assert_eq!(value, "true");
}

#[test]
fn reads_git_config_system_in_repository() {
    let dir = TempDir::new();
    git2::Repository::init(dir.path()).unwrap();
    let config = write_config(dir.path(), "system.gitconfig");
    let cmd_env: Vec<(&str, &Path)> = vec![
        ("GIT_CONFIG_SYSTEM", &config),
        ("GIT_CONFIG_NOSYSTEM", Path::new("0")),
    ];
    assert_eq!(show_config(dir.path(), &cmd_env, "line-numbers"), "true");
}

#[test]
fn reads_git_config_system_outside_repository() {
    let dir = TempDir::new();
    let config = write_config(dir.path(), "system.gitconfig");
    let cmd_env: Vec<(&str, &Path)> = vec![
        ("GIT_CONFIG_SYSTEM", &config),
        ("GIT_CONFIG_NOSYSTEM", Path::new("0")),
    ];
    assert_eq!(show_config(dir.path(), &cmd_env, "line-numbers"), "true");
}

#[test]
fn ignores_git_config_system_when_git_config_nosystem_is_set() {
    let dir = TempDir::new();
    let config = write_config(dir.path(), "system.gitconfig");
    let cmd_env: Vec<(&str, &Path)> = vec![("GIT_CONFIG_SYSTEM", &config)];
    assert_eq!(show_config(dir.path(), &cmd_env, "line-numbers"), "false");
}

#[test]
fn exits_with_error_when_git_config_nosystem_is_invalid() {
    let dir = TempDir::new();
    let repo = TempDir::new();
    git2::Repository::init(repo.path()).unwrap();
    for path in [dir.path(), repo.path()] {
        let out = run_show_config(path, &[("GIT_CONFIG_NOSYSTEM", Path::new("maybe"))]);
        assert_eq!(out.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("GIT_CONFIG_NOSYSTEM"), "{}", stderr);
    }
}

#[test]
fn ignores_xdg_config_when_git_config_global_is_set() {
    let xdg = TempDir::new();
    std::fs::create_dir_all(xdg.path().join("git")).unwrap();
    write_config(&xdg.path().join("git"), "config");
    let dir = TempDir::new();
    let repo = TempDir::new();
    git2::Repository::init(repo.path()).unwrap();
    for path in [dir.path(), repo.path()] {
        let cmd_env: Vec<(&str, &Path)> = vec![("XDG_CONFIG_HOME", xdg.path())];
        assert_eq!(show_config(path, &cmd_env, "line-numbers"), "false");
    }
}
