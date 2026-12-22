use std::process::Command;

pub fn retrieve_git_version() -> Option<(usize, usize)> {
    if let Ok(git_path) = grep_cli::resolve_binary("git") {
        let cmd = Command::new(git_path).arg("--version").output().ok()?;
        parse_git_version(&cmd.stdout)
    } else {
        None
    }
}

fn parse_git_version(output: &[u8]) -> Option<(usize, usize)> {
    let mut parts = output.strip_prefix(b"git version ")?.split(|&b| b == b'.');
    let major = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    let minor = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    Some((major, minor))
}

/// Return (prefix, toplevel) for the repository containing delta's cwd, as git itself reports them.
/// `prefix` is git's GIT_PREFIX shape: "" at the repository root, otherwise ending in "/".
pub fn prefix_and_toplevel() -> Option<(String, std::path::PathBuf)> {
    let git_path = grep_cli::resolve_binary("git").ok()?;
    let output = Command::new(git_path)
        .args(["rev-parse", "--show-prefix", "--show-toplevel"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let mut lines = stdout.lines();
    let prefix = lines.next().unwrap_or("").to_string();
    let toplevel = lines.next()?;
    if toplevel.is_empty() {
        return None;
    }
    Some((prefix, std::path::PathBuf::from(toplevel)))
}

/// Value of git's `diff.relative` setting, or None when unset / not in a repository.
pub fn diff_relative() -> Option<bool> {
    let git_path = grep_cli::resolve_binary("git").ok()?;
    let output = Command::new(git_path)
        .args(["config", "--bool", "--get", "diff.relative"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    match String::from_utf8(output.stdout).ok()?.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_git_version;
    use rstest::rstest;

    #[rstest]
    #[case(b"git version 2.46.0", Some((2, 46)))]
    #[case(b"git version 2.39.3 (Apple Git-146)", Some((2, 39)))]
    #[case(b"", None)]
    fn test_parse_git_version(#[case] input: &[u8], #[case] expected: Option<(usize, usize)>) {
        assert_eq!(parse_git_version(input), expected);
    }
}
