//! Repository-specific Jira links and issue key matching.

use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer, Serialize};
use url::Url;

/// The Jira site and projects whose issue keys are linked in a repository.
///
/// A hand-edited entry may be incomplete or invalid. It still loads, so one
/// entry never costs the user the rest of the settings file; [`Self::problem`]
/// says what is wrong with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JiraSettings {
    site: String,
    #[serde(deserialize_with = "uppercase_keys")]
    projects: BTreeSet<String>,
}

const SITE_ERROR: &str =
    "enter an HTTPS Jira site URL, such as https://team.atlassian.net or https://company.com/jira";
const PROJECTS_ERROR: &str = "enter project keys such as PROJ or PROJ, OPS";

impl JiraSettings {
    /// Accepts a site URL and comma- or whitespace-separated project keys.
    pub fn new(site: &str, projects: &str) -> Result<Self, &'static str> {
        let site = site_url(site).ok_or(SITE_ERROR)?;
        let projects: BTreeSet<_> = projects
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|key| !key.is_empty())
            .map(str::to_ascii_uppercase)
            .collect();
        if !are_project_keys(&projects) {
            return Err(PROJECTS_ERROR);
        }
        Ok(Self {
            site: site.as_str().trim_end_matches('/').to_owned(),
            projects,
        })
    }

    /// The configured site URL.
    pub fn site(&self) -> &str {
        &self.site
    }

    /// Keys that the user has associated with this site for the repository.
    pub fn projects(&self) -> impl Iterator<Item = &str> {
        self.projects.iter().map(String::as_str)
    }

    /// What keeps these settings from linking issues, if anything.
    pub fn problem(&self) -> Option<&'static str> {
        if site_url(&self.site).is_none() {
            Some(SITE_ERROR)
        } else if !are_project_keys(&self.projects) {
            Some(PROJECTS_ERROR)
        } else {
            None
        }
    }

    /// Finds distinct issue keys in input order, including across message parts.
    pub fn issue_keys<'a>(&self, texts: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let mut seen = BTreeSet::new();
        let mut keys = Vec::new();
        for text in texts {
            for (dash, _) in text.match_indices('-') {
                let Some(key) = self.key_around(text, dash) else {
                    continue;
                };
                if seen.insert(key) {
                    keys.push(key);
                }
            }
        }
        keys
    }

    /// Builds a browser URL for a recognized issue, including for hand-edited settings.
    pub fn issue_url(&self, key: &str) -> Option<Url> {
        if !self.recognizes(key) {
            return None;
        }
        let mut site = site_url(&self.site)?;
        site.path_segments_mut()
            .ok()?
            .pop_if_empty()
            .push("browse")
            .push(key);
        Some(site)
    }

    /// The configured issue key whose dash is at `dash`.
    ///
    /// Only ASCII letters and digits join a key to its neighbours: branch
    /// names separate words with `_`, and Korean particles follow a key
    /// without a space.
    fn key_around<'a>(&self, text: &'a str, dash: usize) -> Option<&'a str> {
        let head = &text[..dash];
        let run = head
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(0, |i| {
                i + head[i..].chars().next().map_or(1, char::len_utf8)
            });
        // A project key may itself hold `_`, so try the longest one first:
        // the whole run, then whatever follows each `_` in it.
        let start = std::iter::once(run)
            .chain(head[run..].match_indices('_').map(|(i, _)| run + i + 1))
            .find(|&start| self.projects.contains(&head[start..]))?;
        let tail = &text[dash + 1..];
        let digits = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        if tail[digits..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        let key = &text[start..dash + 1 + digits];
        self.recognizes(key).then_some(key)
    }

    fn recognizes(&self, key: &str) -> bool {
        key.split_once('-').is_some_and(|(project, number)| {
            self.projects.contains(project)
                && is_project_key(project)
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
        })
    }
}

fn uppercase_keys<'de, D: Deserializer<'de>>(input: D) -> Result<BTreeSet<String>, D::Error> {
    let keys = BTreeSet::<String>::deserialize(input)?;
    Ok(keys
        .iter()
        .map(|key| key.trim().to_ascii_uppercase())
        .filter(|key| !key.is_empty())
        .collect())
}

fn are_project_keys(keys: &BTreeSet<String>) -> bool {
    !keys.is_empty() && keys.iter().all(|key| is_project_key(key))
}

fn is_project_key(key: &str) -> bool {
    key.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
        && key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn site_url(site: &str) -> Option<Url> {
    let site = site.trim();
    if !site.starts_with("https://")
        || site.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let url = Url::parse(site).ok()?;
    // A self-hosted Jira may live under a context path (`/jira`). Jira Cloud
    // never does, and a pasted issue or board address is not a site.
    let cloud = url
        .host_str()
        .is_some_and(|host| host.ends_with(".atlassian.net"));
    let page = url.path_segments().is_some_and(|mut segments| {
        segments.any(|s| matches!(s, "browse" | "projects" | "secure"))
    });
    (url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.path() == "/" || !(cloud || page))
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_distinct_configured_keys_in_branch_names_and_messages() {
        let jira = JiraSettings::new(" https://team.atlassian.net/ ", "proj, Ops_2 proj")
            .expect("valid Jira settings");
        assert_eq!(
            jira.issue_keys([
                "feature/PROJ-123-login",
                "PROJ-123, [OPS_2-7] and CVE-2026",
                "XPROJ-12 proj-1 PROJ-9x PROJ PROJ- (PROJ-8)",
            ]),
            ["PROJ-123", "OPS_2-7", "PROJ-8"],
        );
        assert_eq!(
            jira.issue_url("PROJ-123").expect("known key").as_str(),
            "https://team.atlassian.net/browse/PROJ-123",
        );
        assert!(jira.issue_url("PROJ-123/extra").is_none());
    }

    #[test]
    fn underscores_and_korean_text_separate_issue_keys() {
        let jira = JiraSettings::new("https://team.atlassian.net", "PROJ, OPS_2, MY, MY_OPS")
            .expect("valid Jira settings");
        for (text, key) in [
            ("feature/PROJ-123_add_login", "PROJ-123"),
            ("fix_PROJ-12", "PROJ-12"),
            ("PROJ-123을 수정", "PROJ-123"),
            ("수정PROJ-4", "PROJ-4"),
            ("fix_OPS_2-7_now", "OPS_2-7"),
            ("MY_OPS-3", "MY_OPS-3"),
            ("__PROJ-5__", "PROJ-5"),
            ("—PROJ-6", "PROJ-6"),
        ] {
            assert_eq!(jira.issue_keys([text]), [key], "{text}");
        }
        for text in ["XPROJ-1", "2PROJ-1", "PROJ-1a", "PROJ_-1", "PROJ-_1"] {
            assert!(jira.issue_keys([text]).is_empty(), "{text}");
        }
    }

    #[test]
    fn links_self_hosted_sites_under_a_context_path() {
        for (site, url) in [
            (
                "https://company.com/jira",
                "https://company.com/jira/browse/PROJ-1",
            ),
            (
                "https://company.com/jira/",
                "https://company.com/jira/browse/PROJ-1",
            ),
            (
                "https://company.com:8443/tools/jira",
                "https://company.com:8443/tools/jira/browse/PROJ-1",
            ),
            (
                "https://jira.company.com",
                "https://jira.company.com/browse/PROJ-1",
            ),
        ] {
            let jira = JiraSettings::new(site, "PROJ").expect(site);
            assert_eq!(jira.issue_url("PROJ-1").expect(site).as_str(), url);
        }
    }

    #[test]
    fn incomplete_or_invalid_entries_load_and_say_what_is_wrong() {
        for (text, problem) in [
            ("", SITE_ERROR),
            ("projects = ['PROJ']", SITE_ERROR),
            (
                "site = 'http://team.atlassian.net'\nprojects = ['PROJ']",
                SITE_ERROR,
            ),
            ("site = 'https://team.atlassian.net'", PROJECTS_ERROR),
            (
                "site = 'https://team.atlassian.net'\nprojects = ['PROJ-1']",
                PROJECTS_ERROR,
            ),
        ] {
            let jira: JiraSettings = toml::from_str(text).expect(text);
            assert_eq!(jira.problem(), Some(problem), "{text}");
            assert!(jira.issue_url("PROJ-1").is_none() || problem == PROJECTS_ERROR);
        }
    }

    #[test]
    fn hand_written_project_keys_are_uppercased() {
        let jira: JiraSettings =
            toml::from_str("site = 'https://team.atlassian.net'\nprojects = [' proj ', '']")
                .expect("entry");
        assert_eq!(jira.problem(), None);
        assert_eq!(jira.issue_keys(["PROJ-1"]), ["PROJ-1"]);
    }

    #[test]
    fn rejects_invalid_site_urls_and_projects() {
        for site in [
            "http://team.atlassian.net",
            "https://",
            "https://user:secret@team.atlassian.net",
            "https://team.atlassian.net/browse/PROJ-1",
            "https://team.atlassian.net/jira/software/projects/PROJ",
            "https://company.com/jira/browse/PROJ-1",
            "https://company.com/jira/secure/Dashboard.jspa",
            "https://team.atlassian.net?site=other",
            "https://team.atlassian.net#other",
            "https://team.atlassian.net\\other",
        ] {
            assert!(JiraSettings::new(site, "PROJ").is_err(), "{site}");
        }
        assert!(JiraSettings::new("https://team.atlassian.net", "").is_err());
        assert!(JiraSettings::new("https://team.atlassian.net", "PROJ-1").is_err());
    }
}
