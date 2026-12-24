//! Which project on which server a Git remote points at, and which account
//! speaks for it there.

use std::collections::BTreeMap;

use url::Url;

use crate::Account;

/// The project behind a Git remote URL. Passwords and tokens in the URL are
/// not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteProject {
    pub transport: Transport,
    /// The server's host in lower case. Over HTTP with `:port` when not the
    /// default one. Over SSH without a port (SSH's says nothing about the
    /// website's), unless a host alias names one.
    pub host: String,
    /// `owner/name`, or `group/subgroup/name`; no `.git`.
    ///
    /// A GitLab installed under a path (`https://host/gitlab/…`) cannot be
    /// told from a group: that path stays in front here.
    pub path: String,
    /// The account the URL asks for (`https://me@host/…`). `None` over SSH,
    /// where everyone is `git`.
    pub user: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Https,
    Http,
    Ssh,
}

/// Real hosts of SSH config aliases (`github-work` → `github.com`). The
/// real one may carry the website's port (`git.example.com:8443`).
pub type HostAliases = BTreeMap<String, String>;

impl RemoteProject {
    /// Reads a remote's URL as Git does. `None` when it is a local path, a
    /// transport without a website (`git://`, `file://`), or names no
    /// project of the form `owner/name`.
    pub fn parse(url: &str, aliases: &HostAliases) -> Option<Self> {
        let url = url.trim();
        match url.split_once("://") {
            Some((scheme, _)) => match scheme.to_ascii_lowercase().as_str() {
                "https" => Self::parse_http(url, Transport::Https),
                "http" => Self::parse_http(url, Transport::Http),
                "ssh" | "git+ssh" | "ssh+git" => {
                    let url = Url::parse(url).ok()?;
                    let host = url.host_str()?.to_owned();
                    Self::ssh(&host, &decode(url.path())?, aliases)
                }
                _ => None,
            },
            None => {
                let (host, path) = split_scp(url)?;
                Self::ssh(host, path, aliases)
            }
        }
    }

    fn parse_http(url: &str, transport: Transport) -> Option<Self> {
        let url = Url::parse(url).ok()?;
        let name = url.host_str()?;
        let host = match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name.to_owned(),
        };
        Some(Self {
            transport,
            host,
            path: project_path(&decode(url.path())?)?,
            user: decode(url.username()).filter(|user| names_someone(user)),
        })
    }

    fn ssh(host: &str, path: &str, aliases: &HostAliases) -> Option<Self> {
        let host = host.to_ascii_lowercase();
        let host = aliases
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(&host))
            .map_or(host, |(_, real)| real.to_ascii_lowercase());
        // SSH over the HTTPS port has its own host names.
        let (host, over_443) = match host.as_str() {
            "ssh.github.com" => ("github.com".to_owned(), true),
            "altssh.gitlab.com" => ("gitlab.com".to_owned(), true),
            _ => (host, false),
        };
        // `git@ssh.github.com:443/owner/name`: meant as a port, though in
        // this form Git takes it as part of the path.
        let path = path
            .strip_prefix("443/")
            .filter(|_| over_443)
            .unwrap_or(path);
        Some(Self {
            transport: Transport::Ssh,
            host,
            path: project_path(path)?,
            user: None,
        })
    }

    /// The account to use for this project's API.
    ///
    /// Over HTTP the account must be for the same protocol, host and port.
    /// An SSH remote does not tell the website's protocol and port, so any
    /// account on the host will do and brings them along.
    pub fn choose_account<'a>(&self, accounts: &'a [Account]) -> AccountChoice<'a> {
        let mut fitting: Vec<&Account> = accounts
            .iter()
            .filter(|account| self.is_on(account))
            .filter(|account| {
                self.user
                    .as_ref()
                    .is_none_or(|user| user.eq_ignore_ascii_case(&account.username))
            })
            .collect();
        match fitting.len() {
            0 => AccountChoice::Missing,
            1 => AccountChoice::One(fitting.remove(0)),
            _ => AccountChoice::Several(fitting),
        }
    }

    fn is_on(&self, account: &Account) -> bool {
        let host = account.host.to_ascii_lowercase();
        let (name, port) = split_port(&host);
        let default_port = match account.protocol.as_str() {
            "https" => "443",
            "http" => "80",
            _ => return false,
        };
        let port = port.filter(|port| *port != default_port);
        let (own_name, own_port) = split_port(&self.host);
        let same_server = match self.transport {
            Transport::Https => account.protocol == "https" && port == own_port,
            Transport::Http => account.protocol == "http" && port == own_port,
            Transport::Ssh => own_port.is_none() || port == own_port,
        };
        name == own_name && same_server
    }
}

/// Which account speaks for a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountChoice<'a> {
    One(&'a Account),
    /// None on this server, or none with the name in the URL: log in.
    Missing,
    /// More than one would do: ask which, do not guess.
    Several(Vec<&'a Account>),
}

/// `git@host:owner/name` → host and path. A colon after a slash is part of
/// a local path, a single letter before it a Windows drive.
fn split_scp(url: &str) -> Option<(&str, &str)> {
    let start = url.find('@').map_or(0, |at| at + 1);
    let (host, path) = if url[start..].starts_with('[') {
        let end = start + url[start..].find(']')? + 1;
        (&url[start..end], url[end..].strip_prefix(':')?)
    } else {
        url[start..].split_once(':')?
    };
    let valid = host.chars().count() > 1
        && !url[..start].contains(['/', '\\', ':'])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
        // `ext::command` runs a remote helper.
        && !path.starts_with(':');
    valid.then_some((host, path))
}

/// `/owner/name.git/` → `owner/name`.
fn project_path(path: &str) -> Option<String> {
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut segments = 0;
    for segment in path.split('/') {
        if matches!(segment, "" | "." | "..") || segment.contains(['\\', '\0', '\n', '\r']) {
            return None;
        }
        segments += 1;
    }
    (segments >= 2).then(|| path.to_owned())
}

/// Whether a URL's user part names an account. Tokens are pasted there
/// too, alone or behind a stand-in name.
fn names_someone(user: &str) -> bool {
    const STAND_INS: [&str; 5] = [
        "git",
        "oauth2",
        "x-access-token",
        "x-oauth-basic",
        "gitlab-ci-token",
    ];
    const TOKENS: [&str; 7] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "gl"];
    let is_token = TOKENS.iter().any(|prefix| {
        user.strip_prefix(prefix)
            // GitLab's prefixes are `gl` and a kind: `glpat-`, `gloas-`.
            .is_some_and(|rest| *prefix != "gl" || (rest.contains('-') && rest.len() > 20))
    }) || (user.len() == 40 && user.bytes().all(|b| b.is_ascii_hexdigit()));
    !user.is_empty() && !STAND_INS.contains(&user) && !is_token
}

/// `host:8443` → `("host", Some("8443"))`, IPv6 brackets respected.
fn split_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((name, port)) if !port.contains(']') => (name, Some(port)),
        _ => (host, None),
    }
}

/// Undoes percent-encoding. `None` when the result is not UTF-8.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let escaped = (byte == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(escaped.unwrap_or(byte));
        i += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> Option<RemoteProject> {
        RemoteProject::parse(url, &HostAliases::new())
    }

    fn place(url: &str) -> Option<(Transport, String, String)> {
        parse(url).map(|r| (r.transport, r.host, r.path))
    }

    fn account(protocol: &str, host: &str, username: &str) -> Account {
        Account {
            protocol: protocol.into(),
            host: host.into(),
            username: username.into(),
        }
    }

    #[test]
    fn every_form_of_a_remote_url_names_its_project() {
        use Transport::*;
        for (url, transport, host, path) in [
            ("https://github.com/o/n.git", Https, "github.com", "o/n"),
            ("https://GitHub.com/o/n/", Https, "github.com", "o/n"),
            (
                "https://github.com:443/o/n.git/",
                Https,
                "github.com",
                "o/n",
            ),
            (
                "http://git.lan:8080/a/b/c.git",
                Http,
                "git.lan:8080",
                "a/b/c",
            ),
            ("https://[::1]:8443/o/n", Https, "[::1]:8443", "o/n"),
            ("https://h.com/%ED%95%9C/a%20b", Https, "h.com", "한/a b"),
            ("git@github.com:o/n.git", Ssh, "github.com", "o/n"),
            ("git@GitLab.com:/g/s/n.git", Ssh, "gitlab.com", "g/s/n"),
            ("github.com:o/n", Ssh, "github.com", "o/n"),
            ("git@[::1]:o/n.git", Ssh, "[::1]", "o/n"),
            ("ssh://git@git.lan:2222/g/s/n.git", Ssh, "git.lan", "g/s/n"),
            ("ssh://git@Git.Lan/o/n", Ssh, "git.lan", "o/n"),
            ("ssh://git@[::1]:22/o/n", Ssh, "[::1]", "o/n"),
            ("git+ssh://git@git.lan/o/n", Ssh, "git.lan", "o/n"),
            (
                "ssh://git@ssh.github.com:443/o/n.git",
                Ssh,
                "github.com",
                "o/n",
            ),
            ("git@ssh.github.com:443/o/n.git", Ssh, "github.com", "o/n"),
            ("git@ssh.github.com:o/n.git", Ssh, "github.com", "o/n"),
            (
                "ssh://git@altssh.gitlab.com:443/g/s/n",
                Ssh,
                "gitlab.com",
                "g/s/n",
            ),
        ] {
            assert_eq!(
                place(url),
                Some((transport, host.to_owned(), path.to_owned())),
                "{url}"
            );
        }
    }

    #[test]
    fn what_is_not_on_a_server_is_no_project() {
        for url in [
            "",
            "/srv/git/o/n.git",
            "../o/n.git",
            "./a:b/c",
            r"C:\work\n",
            "C:/work/n",
            r"\\server\share\n",
            "file:///srv/git/o/n.git",
            "git://github.com/o/n.git",
            "ext::ssh host o/n",
            "https://github.com",
            "https://github.com/only",
            "https:///o/n",
            "git@github.com:only.git",
            "git@github.com:o/../n",
            "https://github.com/o//n",
            "https://github.com/%FF/n",
        ] {
            assert_eq!(parse(url), None, "{url}");
        }
    }

    #[test]
    fn a_url_s_user_is_kept_but_never_a_secret() {
        let user = |url: &str| parse(url).expect("a project").user;
        assert_eq!(user("https://me@h.com/o/n").as_deref(), Some("me"));
        assert_eq!(user("https://me:s3cret@h.com/o/n").as_deref(), Some("me"));
        assert_eq!(
            user("https://me%40corp.com@h.com/o/n").as_deref(),
            Some("me@corp.com")
        );
        assert_eq!(
            user("https://glenn-b@h.com/o/n").as_deref(),
            Some("glenn-b")
        );
        for url in [
            "https://ghp_s3cret@github.com/o/n",
            "https://glpat-s3cretS3cretS3cretS3@gitlab.com/o/n",
            "https://0123456789abcdef0123456789abcdef01234567@github.com/o/n",
            "https://x-access-token:s3cret@github.com/o/n",
            "https://oauth2:s3cret@gitlab.com/o/n",
            "git@github.com:o/n",
            "ssh://git:s3cret@h.com/o/n",
        ] {
            let remote = parse(url).expect("a project");
            assert_eq!(remote.user, None, "{url}");
            assert!(!format!("{remote:?}").contains("cret"), "{url}");
        }
    }

    #[test]
    fn an_ssh_alias_stands_for_its_real_host() {
        let aliases = HostAliases::from([
            ("github-work".to_owned(), "github.com".to_owned()),
            ("Lab".to_owned(), "git.lan:8443".to_owned()),
        ]);
        let host = |url| RemoteProject::parse(url, &aliases).map(|r| r.host);
        assert_eq!(host("git@github-work:o/n").as_deref(), Some("github.com"));
        assert_eq!(
            host("ssh://git@lab:2222/o/n").as_deref(),
            Some("git.lan:8443")
        );
        // Only SSH reads the SSH config.
        assert_eq!(host("https://lab/o/n").as_deref(), Some("lab"));
    }

    #[test]
    fn an_http_remote_takes_the_account_of_its_very_server() {
        let accounts = [
            account("https", "git.lan", "a"),
            account("https", "git.lan:8443", "b"),
            account("http", "git.lan", "c"),
        ];
        let chosen = |url| match parse(url).expect("a project").choose_account(&accounts) {
            AccountChoice::One(account) => Some(account.username.as_str()),
            _ => None,
        };
        assert_eq!(chosen("https://git.lan/o/n"), Some("a"));
        assert_eq!(chosen("https://git.lan:8443/o/n"), Some("b"));
        assert_eq!(chosen("http://git.lan/o/n"), Some("c"));
        assert_eq!(chosen("https://other.lan/o/n"), None);
        let spelled_out = [account("https", "Git.lan:443", "a")];
        assert_eq!(
            parse("https://git.lan/o/n")
                .expect("a project")
                .choose_account(&spelled_out),
            AccountChoice::One(&spelled_out[0])
        );
    }

    #[test]
    fn an_ssh_remote_takes_the_host_s_account_on_any_web_port() {
        let accounts = [
            account("http", "git.lan:8080", "a"),
            account("https", "github.com", "b"),
        ];
        let remote = parse("ssh://git@git.lan:2222/o/n").expect("a project");
        assert_eq!(
            remote.choose_account(&accounts),
            AccountChoice::One(&accounts[0])
        );
        let aliases = HostAliases::from([("git.lan".to_owned(), "git.lan:9000".to_owned())]);
        let elsewhere = RemoteProject::parse("git@git.lan:o/n", &aliases).expect("a project");
        assert_eq!(elsewhere.choose_account(&accounts), AccountChoice::Missing);
    }

    #[test]
    fn several_accounts_are_told_apart_only_by_the_url_s_user() {
        let accounts = [
            account("https", "github.com", "home"),
            account("https", "github.com", "Work"),
        ];
        let choose = |url| parse(url).expect("a project").choose_account(&accounts);
        assert_eq!(
            choose("https://github.com/o/n"),
            AccountChoice::Several(accounts.iter().collect())
        );
        assert_eq!(
            choose("git@github.com:o/n"),
            AccountChoice::Several(accounts.iter().collect())
        );
        assert_eq!(
            choose("https://work@github.com/o/n"),
            AccountChoice::One(&accounts[1])
        );
        assert_eq!(
            choose("https://stranger@github.com/o/n"),
            AccountChoice::Missing
        );
    }
}
