use std::str::FromStr;

use crate::errors::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteHostType {
    GitHub,
    GitLab,
    SourceHut,
    Codeberg,
}

impl FromStr for RemoteHostType {
    type Err = Error;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "github" => Ok(Self::GitHub),
            "gitlab" => Ok(Self::GitLab),
            "codeberg" | "gitea" | "forgejo" => Ok(Self::Codeberg),
            "sourcehut" => Ok(Self::SourceHut),
            _ => Err(anyhow!(
                "Invalid host type '{s}'. Expected one of: github, gitlab, codeberg, gitea, forgejo, sourcehut."
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HttpScheme {
    Http,
    Https,
}

impl HttpScheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostMatchKey {
    BareHost(String),
    Origin {
        scheme: HttpScheme,
        host: String,
        port: u16,
    },
}

enum RemoteTransport {
    Http { scheme: HttpScheme, port: u16 },
    NonHttp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HostTypeEntry {
    key: HostMatchKey,
    host_type: RemoteHostType,
    base_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteHostTypes {
    entries: Vec<HostTypeEntry>,
}

impl RemoteHostTypes {
    pub fn parse(spec: &str) -> Result<Self> {
        let mut entries = Vec::new();
        for raw_entry in spec.split(',') {
            let entry = raw_entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (host_spec, rest) = entry.split_once("=>").ok_or_else(|| {
                anyhow!("Invalid hyperlinks-host-types entry '{entry}'. Expected 'HOST => TYPE'.")
            })?;
            if rest.contains("=>") {
                return Err(anyhow!(
                    "Invalid hyperlinks-host-types entry '{entry}'. Expected a single 'HOST => TYPE' mapping."
                ));
            }
            let host_spec = host_spec.trim();
            let type_str = rest.trim();
            if host_spec.is_empty() || type_str.is_empty() {
                return Err(anyhow!(
                    "Invalid hyperlinks-host-types entry '{entry}'. Both host and type must be non-empty."
                ));
            }
            let host_type = RemoteHostType::from_str(type_str)?;
            let parsed = parse_host_spec(host_spec, host_type)?;
            if let Some(existing) = entries
                .iter_mut()
                .find(|e: &&mut HostTypeEntry| e.key == parsed.key)
            {
                *existing = parsed;
            } else {
                entries.push(parsed);
            }
        }
        Ok(Self { entries })
    }

    fn resolve(&self, host: &str, transport: RemoteTransport) -> Option<(RemoteHostType, &str)> {
        let host_lower = host.to_ascii_lowercase();
        let mut bare_host_match: Option<&HostTypeEntry> = None;

        match transport {
            RemoteTransport::Http { scheme, port } => {
                for entry in &self.entries {
                    match &entry.key {
                        HostMatchKey::Origin {
                            scheme: s,
                            host: h,
                            port: p,
                        } if *s == scheme && h == &host_lower && *p == port => {
                            return Some((entry.host_type, &entry.base_url));
                        }
                        HostMatchKey::BareHost(h) if h == &host_lower => {
                            bare_host_match = Some(entry);
                        }
                        _ => {}
                    }
                }
                if let Some(entry) = bare_host_match {
                    return Some((entry.host_type, &entry.base_url));
                }
                if port != scheme.default_port() {
                    return None;
                }
            }
            RemoteTransport::NonHttp => {
                let mut single_origin: Option<&HostTypeEntry> = None;
                let mut origin_count = 0usize;
                for entry in &self.entries {
                    match &entry.key {
                        HostMatchKey::BareHost(h) if h == &host_lower => {
                            bare_host_match = Some(entry);
                        }
                        HostMatchKey::Origin { host: h, .. } if h == &host_lower => {
                            if origin_count == 0 {
                                single_origin = Some(entry);
                            }
                            origin_count += 1;
                        }
                        _ => {}
                    }
                }

                if let Some(entry) = bare_host_match {
                    return Some((entry.host_type, &entry.base_url));
                }
                if origin_count == 1 {
                    return single_origin.map(|entry| (entry.host_type, entry.base_url.as_str()));
                }
                if origin_count > 1 {
                    return None;
                }
            }
        }

        match host_lower.as_str() {
            "github.com" => Some((RemoteHostType::GitHub, "https://github.com")),
            "gitlab.com" => Some((RemoteHostType::GitLab, "https://gitlab.com")),
            "git.sr.ht" => Some((RemoteHostType::SourceHut, "https://git.sr.ht")),
            "codeberg.org" => Some((RemoteHostType::Codeberg, "https://codeberg.org")),
            _ => None,
        }
    }
}

fn is_valid_hostname(host: &str) -> bool {
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn parse_port(port_str: &str) -> Result<u16> {
    let port = port_str.parse::<u16>().map_err(|_| {
        anyhow!("Invalid port '{port_str}'. Expected an integer between 1 and 65535.")
    })?;
    if port == 0 {
        return Err(anyhow!(
            "Invalid port '{port_str}'. Expected an integer between 1 and 65535."
        ));
    }
    Ok(port)
}

fn split_host_and_port(host_port: &str) -> Result<(&str, Option<u16>)> {
    match host_port.split_once(':') {
        Some((host, port_str)) => {
            if port_str.contains(':') {
                return Err(anyhow!("Invalid host '{host_port}'."));
            }
            Ok((host, Some(parse_port(port_str)?)))
        }
        None => Ok((host_port, None)),
    }
}

fn has_disallowed_host_char(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@'))
}

fn parse_host_spec(raw: &str, host_type: RemoteHostType) -> Result<HostTypeEntry> {
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    let (explicit_scheme, host_port) = match trimmed.split_once("://") {
        Some((scheme_raw, rest)) => {
            let scheme = match scheme_raw.to_ascii_lowercase().as_str() {
                "http" => HttpScheme::Http,
                "https" => HttpScheme::Https,
                _ => {
                    return Err(anyhow!(
                        "Invalid scheme '{scheme_raw}' in hyperlinks-host-types host '{raw}'. Expected 'http' or 'https'."
                    ));
                }
            };
            (Some(scheme), rest)
        }
        None => (None, trimmed),
    };

    if has_disallowed_host_char(host_port) {
        return Err(anyhow!("Invalid host '{raw}' in hyperlinks-host-types."));
    }

    let (host, raw_port) = split_host_and_port(host_port)?;
    let match_host = host.to_ascii_lowercase();
    if !is_valid_hostname(&match_host) {
        return Err(anyhow!(
            "Invalid hostname '{host}' in hyperlinks-host-types."
        ));
    }

    let (key, base_url) = if explicit_scheme.is_none() && raw_port.is_none() {
        (
            HostMatchKey::BareHost(match_host.clone()),
            format!("https://{match_host}"),
        )
    } else {
        let scheme = explicit_scheme.unwrap_or(HttpScheme::Https);
        let port = raw_port.unwrap_or_else(|| scheme.default_port());
        let base_url = if port == scheme.default_port() {
            format!("{}://{match_host}", scheme.as_str())
        } else {
            format!("{}://{match_host}:{port}", scheme.as_str())
        };
        (
            HostMatchKey::Origin {
                scheme,
                host: match_host,
                port,
            },
            base_url,
        )
    };

    Ok(HostTypeEntry {
        key,
        host_type,
        base_url,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRemoteRepo {
    GitHub { base_url: String, slug: String },
    GitLab { base_url: String, slug: String },
    SourceHut { base_url: String, slug: String },
    Codeberg { base_url: String, slug: String },
}

impl GitRemoteRepo {
    pub fn parse_with_hosts(s: &str, custom_hosts: &RemoteHostTypes) -> Result<Self> {
        if s.chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '?' | '#'))
        {
            return Err(anyhow!("Invalid characters in remote URL."));
        }

        let (host, transport, raw_path) = if let Some((scheme_raw, rest)) = s.split_once("://") {
            let scheme = scheme_raw.to_ascii_lowercase();
            if !matches!(scheme.as_str(), "https" | "http" | "ssh" | "git") {
                return Err(anyhow!("Unsupported remote URL scheme '{scheme_raw}'."));
            }
            let (authority, path) = rest
                .split_once('/')
                .ok_or_else(|| anyhow!("Remote URL is missing a repository path."))?;
            let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
            let (host, raw_port) = split_host_and_port(host_port)?;
            let transport = match scheme.as_str() {
                "http" => RemoteTransport::Http {
                    scheme: HttpScheme::Http,
                    port: raw_port.unwrap_or_else(|| HttpScheme::Http.default_port()),
                },
                "https" => RemoteTransport::Http {
                    scheme: HttpScheme::Https,
                    port: raw_port.unwrap_or_else(|| HttpScheme::Https.default_port()),
                },
                _ => RemoteTransport::NonHttp,
            };
            (host, transport, path)
        } else {
            let (user_host, path) = s
                .split_once(':')
                .ok_or_else(|| anyhow!("Not a recognized Git remote URL."))?;
            if user_host.contains('/') {
                return Err(anyhow!("Not a recognized Git remote URL."));
            }
            let host = user_host.rsplit_once('@').map_or(user_host, |(_, h)| h);
            (host, RemoteTransport::NonHttp, path)
        };

        if !is_valid_hostname(&host.to_ascii_lowercase()) {
            return Err(anyhow!("Invalid hostname in remote URL."));
        }

        let (host_type, base_url) = custom_hosts.resolve(host, transport).ok_or_else(|| {
            anyhow!("Not a GitHub, GitLab, SourceHut, Codeberg, or configured host repo.")
        })?;

        let path = raw_path.trim_start_matches('/').trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let segments: Vec<&str> = path.split('/').collect();
        if segments
            .iter()
            .any(|seg| seg.is_empty() || *seg == "." || *seg == "..")
        {
            return Err(anyhow!("Invalid repository path in remote URL."));
        }

        let base_url = base_url.to_string();
        match host_type {
            RemoteHostType::GitHub => {
                if segments.len() != 2 {
                    return Err(anyhow!("Invalid GitHub repository path."));
                }
                Ok(Self::GitHub {
                    base_url,
                    slug: format!("{}/{}", segments[0], segments[1]),
                })
            }
            RemoteHostType::GitLab => {
                if segments.len() < 2 {
                    return Err(anyhow!("Invalid GitLab repository path."));
                }
                Ok(Self::GitLab {
                    base_url,
                    slug: segments.join("/"),
                })
            }
            RemoteHostType::SourceHut => {
                if segments.len() != 2 || !segments[0].starts_with('~') || segments[0].len() <= 1 {
                    return Err(anyhow!("Invalid SourceHut repository path."));
                }
                Ok(Self::SourceHut {
                    base_url,
                    slug: format!("{}/{}", segments[0], segments[1]),
                })
            }
            RemoteHostType::Codeberg => {
                if segments.len() != 2 {
                    return Err(anyhow!("Invalid Codeberg repository path."));
                }
                Ok(Self::Codeberg {
                    base_url,
                    slug: format!("{}/{}", segments[0], segments[1]),
                })
            }
        }
    }

    pub fn format_commit_url(&self, commit: &str) -> String {
        match self {
            Self::GitHub { base_url, slug } => {
                format!("{base_url}/{slug}/commit/{commit}")
            }
            Self::GitLab { base_url, slug } => {
                format!("{base_url}/{slug}/-/commit/{commit}")
            }
            Self::SourceHut { base_url, slug } => {
                format!("{base_url}/{slug}/commit/{commit}")
            }
            Self::Codeberg { base_url, slug } => {
                format!("{base_url}/{slug}/commit/{commit}")
            }
        }
    }

    pub fn supports_issue_urls(&self) -> bool {
        !matches!(self, Self::SourceHut { .. })
    }

    /// Format an issue/PR URL for this remote (or `repo_slug` for cross-repo references on the
    /// same host). GitHub and Codeberg redirect `/issues/{number}` to pull requests automatically.
    pub fn format_issue_url(&self, repo_slug: Option<&str>, number: &str) -> Option<String> {
        match self {
            Self::GitHub { base_url, slug } => Some(format!(
                "{base_url}/{}/issues/{number}",
                repo_slug.unwrap_or(slug)
            )),
            Self::GitLab { base_url, slug } => Some(format!(
                "{base_url}/{}/-/issues/{number}",
                repo_slug.unwrap_or(slug)
            )),
            Self::Codeberg { base_url, slug } => Some(format!(
                "{base_url}/{}/issues/{number}",
                repo_slug.unwrap_or(slug)
            )),
            Self::SourceHut { .. } => None,
        }
    }

    #[cfg(test)]
    pub fn for_testing() -> Option<GitRemoteRepo> {
        Some(GitRemoteRepo::GitHub {
            base_url: "https://github.com".to_string(),
            slug: "dandavison/delta".to_string(),
        })
    }
}

impl FromStr for GitRemoteRepo {
    type Err = Error;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse_with_hosts(s, &RemoteHostTypes::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_github_urls() {
        let urls = &[
            "https://github.com/dandavison/delta.git",
            "https://github.com/dandavison/delta",
            "git@github.com:dandavison/delta.git",
            "git@github.com:dandavison/delta",
            "github.com:dandavison/delta.git",
            "github.com:dandavison/delta",
            "ssh://git@github.com:22/dandavison/delta.git",
            "https://user:token@github.com/dandavison/delta.git",
            "https://GitHub.COM/dandavison/delta/",
        ];
        for url in urls {
            let parsed = GitRemoteRepo::from_str(url);
            assert!(parsed.is_ok(), "failed to parse {}: {:?}", url, parsed);
            assert_eq!(
                parsed.unwrap(),
                GitRemoteRepo::GitHub {
                    base_url: "https://github.com".to_string(),
                    slug: "dandavison/delta".to_string()
                }
            );
        }
    }

    #[test]
    fn test_format_github_commit_link() {
        let repo = GitRemoteRepo::GitHub {
            base_url: "https://github.com".to_string(),
            slug: "dandavison/delta".to_string(),
        };
        let commit_hash = "d3b07384d113edec49eaa6238ad5ff00";
        assert_eq!(
            repo.format_commit_url(commit_hash),
            format!("https://github.com/dandavison/delta/commit/{commit_hash}")
        )
    }

    #[test]
    fn test_parse_gitlab_urls() {
        let urls = &[
            (
                "https://gitlab.com/proj/grp/subgrp/repo.git",
                "proj/grp/subgrp/repo",
            ),
            ("https://gitlab.com/proj/grp/repo.git", "proj/grp/repo"),
            ("https://gitlab.com/proj/repo.git", "proj/repo"),
            ("https://gitlab.com/proj/repo", "proj/repo"),
            (
                "git@gitlab.com:proj/grp/subgrp/repo.git",
                "proj/grp/subgrp/repo",
            ),
            ("git@gitlab.com:proj/repo.git", "proj/repo"),
            ("git@gitlab.com:proj/repo", "proj/repo"),
            ("gitlab.com:proj/grp/repo.git", "proj/grp/repo"),
            ("gitlab.com:proj/repo.git", "proj/repo"),
            ("gitlab.com:proj/repo", "proj/repo"),
            ("ssh://git@gitlab.com/proj/grp/repo.git", "proj/grp/repo"),
        ];

        for (url, expected) in urls {
            let parsed = GitRemoteRepo::from_str(url);
            assert!(parsed.is_ok(), "failed to parse {}: {:?}", url, parsed);
            assert_eq!(
                parsed.unwrap(),
                GitRemoteRepo::GitLab {
                    base_url: "https://gitlab.com".to_string(),
                    slug: expected.to_string()
                }
            );
        }
    }

    #[test]
    fn test_format_gitlab_commit_link() {
        let repo = GitRemoteRepo::GitLab {
            base_url: "https://gitlab.com".to_string(),
            slug: "proj/grp/repo".to_string(),
        };
        let commit_hash = "d3b07384d113edec49eaa6238ad5ff00";
        assert_eq!(
            repo.format_commit_url(commit_hash),
            format!("https://gitlab.com/proj/grp/repo/-/commit/{commit_hash}")
        )
    }

    #[test]
    fn test_parse_sourcehut_urls() {
        let urls = &[
            "https://git.sr.ht/~someuser/somerepo",
            "git@git.sr.ht:~someuser/somerepo",
            "git.sr.ht:~someuser/somerepo",
            // Remote URLs cloned with a .git suffix produce the same slug
            "https://git.sr.ht/~someuser/somerepo.git",
            "git@git.sr.ht:~someuser/somerepo.git",
        ];
        for url in urls {
            let parsed = GitRemoteRepo::from_str(url);
            assert!(parsed.is_ok(), "failed to parse {}: {:?}", url, parsed);
            assert_eq!(
                parsed.unwrap(),
                GitRemoteRepo::SourceHut {
                    base_url: "https://git.sr.ht".to_string(),
                    slug: "~someuser/somerepo".to_string()
                }
            );
        }
    }

    #[test]
    fn test_format_sourcehut_commit_link() {
        let repo = GitRemoteRepo::SourceHut {
            base_url: "https://git.sr.ht".to_string(),
            slug: "~someuser/somerepo".to_string(),
        };
        let commit_hash = "df41ac86f08a40e64c76062fd67e238522c14990";
        assert_eq!(
            repo.format_commit_url(commit_hash),
            format!("https://git.sr.ht/~someuser/somerepo/commit/{commit_hash}")
        )
    }

    #[test]
    fn test_parse_codeberg_urls() {
        let urls = &[
            "https://codeberg.org/someuser/somerepo.git",
            "https://codeberg.org/someuser/somerepo",
            "git@codeberg.org:someuser/somerepo.git",
            "git@codeberg.org:someuser/somerepo",
            "codeberg.org:someuser/somerepo.git",
            "codeberg.org:someuser/somerepo",
        ];
        for url in urls {
            let parsed = GitRemoteRepo::from_str(url);
            assert!(parsed.is_ok(), "failed to parse {}: {:?}", url, parsed);
            assert_eq!(
                parsed.unwrap(),
                GitRemoteRepo::Codeberg {
                    base_url: "https://codeberg.org".to_string(),
                    slug: "someuser/somerepo".to_string()
                }
            );
        }
    }

    #[test]
    fn test_format_codeberg_commit_link() {
        let repo = GitRemoteRepo::Codeberg {
            base_url: "https://codeberg.org".to_string(),
            slug: "dnkl/foot".to_string(),
        };
        let commit_hash = "1c072856ebf12419378c5098ad543c497197c6da";
        assert_eq!(
            repo.format_commit_url(commit_hash),
            format!("https://codeberg.org/dnkl/foot/commit/{commit_hash}")
        )
    }

    #[test]
    fn test_format_issue_urls() {
        let github = GitRemoteRepo::GitHub {
            base_url: "https://github.com".to_string(),
            slug: "dandavison/delta".to_string(),
        };
        assert_eq!(
            github.format_issue_url(None, "2397").as_deref(),
            Some("https://github.com/dandavison/delta/issues/2397")
        );
        assert_eq!(
            github
                .format_issue_url(Some("rust-lang/rust"), "12345")
                .as_deref(),
            Some("https://github.com/rust-lang/rust/issues/12345")
        );

        let gitlab = GitRemoteRepo::GitLab {
            base_url: "https://gitlab.com".to_string(),
            slug: "proj/grp/repo".to_string(),
        };
        assert_eq!(
            gitlab.format_issue_url(None, "42").as_deref(),
            Some("https://gitlab.com/proj/grp/repo/-/issues/42")
        );
        assert_eq!(
            gitlab.format_issue_url(Some("other/repo"), "7").as_deref(),
            Some("https://gitlab.com/other/repo/-/issues/7")
        );

        let codeberg = GitRemoteRepo::Codeberg {
            base_url: "https://codeberg.org".to_string(),
            slug: "dnkl/foot".to_string(),
        };
        assert_eq!(
            codeberg.format_issue_url(None, "99").as_deref(),
            Some("https://codeberg.org/dnkl/foot/issues/99")
        );

        let sourcehut = GitRemoteRepo::SourceHut {
            base_url: "https://git.sr.ht".to_string(),
            slug: "~someuser/somerepo".to_string(),
        };
        assert!(!sourcehut.supports_issue_urls());
        assert_eq!(sourcehut.format_issue_url(None, "1"), None);
    }

    #[test]
    fn test_custom_github_enterprise_host() {
        let hosts = RemoteHostTypes::parse("github.company.com => github,").unwrap();
        let urls = &[
            "https://github.company.com/acme/service.git",
            "https://user:secret-token@GITHUB.COMPANY.COM/acme/service/",
            "git@github.company.com:acme/service.git",
            "ssh://git@github.company.com:2222/acme/service.git",
            "github.company.com:acme/service",
        ];
        for url in urls {
            let repo = GitRemoteRepo::parse_with_hosts(url, &hosts).unwrap();
            assert_eq!(
                repo.format_commit_url("abcdef1"),
                "https://github.company.com/acme/service/commit/abcdef1"
            );
            assert_eq!(
                repo.format_issue_url(None, "42").as_deref(),
                Some("https://github.company.com/acme/service/issues/42")
            );
            assert_eq!(
                repo.format_issue_url(Some("acme/other"), "7").as_deref(),
                Some("https://github.company.com/acme/other/issues/7")
            );
        }
    }

    #[test]
    fn test_custom_gitlab_subgroups_and_ports() {
        let hosts = RemoteHostTypes::parse(
            "http://gitlab.internal:8080 => gitlab, https://git.corp:8443 => gitlab",
        )
        .unwrap();

        let http_repo = GitRemoteRepo::parse_with_hosts(
            "http://gitlab.internal:8080/team/sub/sub2/app.git",
            &hosts,
        )
        .unwrap();
        assert_eq!(
            http_repo.format_commit_url("1234abc"),
            "http://gitlab.internal:8080/team/sub/sub2/app/-/commit/1234abc"
        );
        assert_eq!(
            http_repo.format_issue_url(None, "19").as_deref(),
            Some("http://gitlab.internal:8080/team/sub/sub2/app/-/issues/19")
        );

        let ssh_repo =
            GitRemoteRepo::parse_with_hosts("ssh://git@git.corp:2222/group/sub/repo.git", &hosts)
                .unwrap();
        assert_eq!(
            ssh_repo.format_commit_url("1234abc"),
            "https://git.corp:8443/group/sub/repo/-/commit/1234abc"
        );
        assert_eq!(
            ssh_repo
                .format_issue_url(Some("other/repo"), "5")
                .as_deref(),
            Some("https://git.corp:8443/other/repo/-/issues/5")
        );
    }

    #[test]
    fn test_custom_gitea_forgejo_and_sourcehut_aliases() {
        let hosts = RemoteHostTypes::parse(
            "http://localhost:3000 => gitea, code.example.org => forgejo, srht.example.org => sourcehut",
        )
        .unwrap();

        let gitea = GitRemoteRepo::parse_with_hosts("http://localhost:3000/alice/tool.git", &hosts)
            .unwrap();
        assert_eq!(
            gitea.format_commit_url("deadbee"),
            "http://localhost:3000/alice/tool/commit/deadbee"
        );
        assert_eq!(
            gitea.format_issue_url(None, "3").as_deref(),
            Some("http://localhost:3000/alice/tool/issues/3")
        );

        let forgejo =
            GitRemoteRepo::parse_with_hosts("git@code.example.org:org/proj.git", &hosts).unwrap();
        assert_eq!(
            forgejo.format_commit_url("deadbee"),
            "https://code.example.org/org/proj/commit/deadbee"
        );

        let srht = GitRemoteRepo::parse_with_hosts("git@srht.example.org:~alice/proj.git", &hosts)
            .unwrap();
        assert_eq!(
            srht.format_commit_url("deadbee"),
            "https://srht.example.org/~alice/proj/commit/deadbee"
        );
        assert!(!srht.supports_issue_urls());
        assert_eq!(srht.format_issue_url(None, "1"), None);
    }

    #[test]
    fn test_duplicate_host_entries_last_wins() {
        let hosts = RemoteHostTypes::parse("git.corp => github, git.corp => gitlab").unwrap();
        let repo = GitRemoteRepo::parse_with_hosts("git@git.corp:org/repo.git", &hosts).unwrap();
        assert_eq!(
            repo.format_commit_url("abcdef0"),
            "https://git.corp/org/repo/-/commit/abcdef0"
        );

        let normalized_dups = RemoteHostTypes::parse(
            "https://git.example.org => github, https://git.example.org:443 => gitlab",
        )
        .unwrap();
        let repo = GitRemoteRepo::parse_with_hosts(
            "https://git.example.org/org/repo.git",
            &normalized_dups,
        )
        .unwrap();
        assert_eq!(
            repo.format_commit_url("abcdef0"),
            "https://git.example.org/org/repo/-/commit/abcdef0"
        );
        assert_eq!(
            repo.format_issue_url(None, "12").as_deref(),
            Some("https://git.example.org/org/repo/-/issues/12")
        );
    }

    #[test]
    fn test_http_and_https_origins_do_not_overwrite_each_other() {
        for spec in [
            "https://git.example.org:443 => gitlab, http://git.example.org:80 => gitea",
            "http://git.example.org:80 => gitea, https://git.example.org:443 => gitlab",
            "https://git.example.org => gitlab, http://git.example.org => gitea",
            "http://git.example.org => gitea, https://git.example.org => gitlab",
        ] {
            let hosts = RemoteHostTypes::parse(spec).unwrap();
            for https_url in [
                "https://git.example.org:443/org/repo.git",
                "https://git.example.org/org/repo.git",
            ] {
                let repo = GitRemoteRepo::parse_with_hosts(https_url, &hosts).unwrap();
                assert_eq!(
                    repo.format_commit_url("2d54add3"),
                    "https://git.example.org/org/repo/-/commit/2d54add3",
                    "spec={} url={}",
                    spec,
                    https_url
                );
                assert_eq!(
                    repo.format_issue_url(None, "1").as_deref(),
                    Some("https://git.example.org/org/repo/-/issues/1"),
                    "spec={} url={}",
                    spec,
                    https_url
                );
            }
            for http_url in [
                "http://git.example.org:80/org/repo.git",
                "http://git.example.org/org/repo.git",
            ] {
                let repo = GitRemoteRepo::parse_with_hosts(http_url, &hosts).unwrap();
                assert_eq!(
                    repo.format_commit_url("2d54add3"),
                    "http://git.example.org/org/repo/commit/2d54add3",
                    "spec={} url={}",
                    spec,
                    http_url
                );
                assert_eq!(
                    repo.format_issue_url(None, "1").as_deref(),
                    Some("http://git.example.org/org/repo/issues/1"),
                    "spec={} url={}",
                    spec,
                    http_url
                );
            }
        }

        // Same non-default port with different schemes stays distinct in both orders.
        for spec in [
            "http://git.example.org:8080 => gitea, https://git.example.org:8080 => gitlab",
            "https://git.example.org:8080 => gitlab, http://git.example.org:8080 => gitea",
        ] {
            let hosts = RemoteHostTypes::parse(spec).unwrap();
            let http_repo =
                GitRemoteRepo::parse_with_hosts("http://git.example.org:8080/org/repo.git", &hosts)
                    .unwrap();
            let https_repo = GitRemoteRepo::parse_with_hosts(
                "https://git.example.org:8080/org/repo.git",
                &hosts,
            )
            .unwrap();
            assert_eq!(
                http_repo.format_commit_url("abcdef1"),
                "http://git.example.org:8080/org/repo/commit/abcdef1",
                "spec={}",
                spec
            );
            assert_eq!(
                https_repo.format_commit_url("abcdef1"),
                "https://git.example.org:8080/org/repo/-/commit/abcdef1",
                "spec={}",
                spec
            );
        }
    }

    #[test]
    fn test_bare_host_fallback_stays_distinct_from_explicit_origins() {
        for spec in [
            "git.example.org => github, http://git.example.org:80 => gitea",
            "http://git.example.org:80 => gitea, git.example.org => github",
        ] {
            let hosts = RemoteHostTypes::parse(spec).unwrap();
            let http_repo =
                GitRemoteRepo::parse_with_hosts("http://git.example.org/org/repo.git", &hosts)
                    .unwrap();
            assert_eq!(
                http_repo.format_commit_url("abcdef1"),
                "http://git.example.org/org/repo/commit/abcdef1",
                "spec={}",
                spec
            );
            let https_repo =
                GitRemoteRepo::parse_with_hosts("https://git.example.org/org/repo.git", &hosts)
                    .unwrap();
            assert_eq!(
                https_repo.format_commit_url("abcdef1"),
                "https://git.example.org/org/repo/commit/abcdef1",
                "spec={}",
                spec
            );
            let ssh_repo =
                GitRemoteRepo::parse_with_hosts("git@git.example.org:org/repo.git", &hosts)
                    .unwrap();
            assert_eq!(
                ssh_repo.format_commit_url("abcdef1"),
                "https://git.example.org/org/repo/commit/abcdef1",
                "spec={}",
                spec
            );
        }
    }

    #[test]
    fn test_ssh_routing_requires_bare_host_or_single_unambiguous_target() {
        // Multiple web origins without a bare-host default are ambiguous for SSH in either order.
        for spec in [
            "http://git.example.org:8080 => gitea, https://git.example.org:8443 => gitlab",
            "https://git.example.org:8443 => gitlab, http://git.example.org:8080 => gitea",
        ] {
            let hosts = RemoteHostTypes::parse(spec).unwrap();
            for ssh_url in [
                "git@git.example.org:org/repo.git",
                "ssh://git@git.example.org:2222/org/repo.git",
            ] {
                assert!(
                    GitRemoteRepo::parse_with_hosts(ssh_url, &hosts).is_err(),
                    "expected ambiguous SSH rejection for spec={} url={}",
                    spec,
                    ssh_url
                );
            }
        }

        // Single configured web target resolves unambiguously regardless of SSH port.
        let single = RemoteHostTypes::parse("https://git.example.org:8443 => gitlab").unwrap();
        for ssh_url in [
            "git@git.example.org:org/repo.git",
            "ssh://git@git.example.org:2222/org/repo.git",
        ] {
            let repo = GitRemoteRepo::parse_with_hosts(ssh_url, &single).unwrap();
            assert_eq!(
                repo.format_commit_url("2d54add3"),
                "https://git.example.org:8443/org/repo/-/commit/2d54add3"
            );
        }

        // Explicit bare-host default resolves SSH regardless of entry ordering.
        for spec in [
            "git.example.org => github, http://git.example.org:8080 => gitea, https://git.example.org:8443 => gitlab",
            "http://git.example.org:8080 => gitea, https://git.example.org:8443 => gitlab, git.example.org => github",
        ] {
            let hosts = RemoteHostTypes::parse(spec).unwrap();
            for ssh_url in [
                "git@git.example.org:org/repo.git",
                "ssh://git@git.example.org:2222/org/repo.git",
            ] {
                let repo = GitRemoteRepo::parse_with_hosts(ssh_url, &hosts).unwrap();
                assert_eq!(
                    repo.format_commit_url("2d54add3"),
                    "https://git.example.org/org/repo/commit/2d54add3",
                    "spec={} url={}",
                    spec,
                    ssh_url
                );
            }
        }
    }

    #[test]
    fn test_invalid_host_type_specs_rejected() {
        for bad in [
            "github.company.com",
            "github.company.com => unknown",
            "github.company.com => ",
            " => github",
            "a => github => gitlab",
            "javascript://github.company.com => github",
            "file://github.company.com => github",
            "github.company.com:0 => github",
            "github.company.com:99999 => github",
            "github.company.com: => github",
            "github.company.com/subpath => github",
            "user@github.company.com => github",
            "github.company.com\x1b => github",
            "bad..host => github",
        ] {
            assert!(
                RemoteHostTypes::parse(bad).is_err(),
                "expected error for spec: {:?}",
                bad
            );
        }
    }

    #[test]
    fn test_invalid_remote_urls_rejected() {
        let hosts = RemoteHostTypes::parse("github.company.com => github").unwrap();
        for bad in [
            "https://unconfigured.company.com/org/repo.git",
            "https://github.com:8443/org/repo.git",
            "https://github.company.com/org/../repo.git",
            "https://github.company.com/org/.git",
            "https://gitlab.com/group/sub/.git",
            "https://github.company.com/org/repo/extra",
            "https://github.company.com/org/repo\x1b]8;;evil",
            "https://github.company.com/org/repo\n",
            "https://github.company.com/org/repo?foo=bar",
            "file:///tmp/org/repo.git",
            "C:\\Users\\test\\repo",
        ] {
            assert!(
                GitRemoteRepo::parse_with_hosts(bad, &hosts).is_err(),
                "expected error for URL: {:?}",
                bad
            );
        }
    }

    #[test]
    fn test_port_matching_distinguishes_http_services_on_same_host() {
        let hosts = RemoteHostTypes::parse(
            "http://git.local:3000 => gitea, https://git.local:8443 => gitlab",
        )
        .unwrap();

        let gitea =
            GitRemoteRepo::parse_with_hosts("http://git.local:3000/a/b.git", &hosts).unwrap();
        assert_eq!(
            gitea.format_commit_url("abcdef1"),
            "http://git.local:3000/a/b/commit/abcdef1"
        );

        let gitlab =
            GitRemoteRepo::parse_with_hosts("https://git.local:8443/a/b.git", &hosts).unwrap();
        assert_eq!(
            gitlab.format_commit_url("abcdef1"),
            "https://git.local:8443/a/b/-/commit/abcdef1"
        );
    }
}
