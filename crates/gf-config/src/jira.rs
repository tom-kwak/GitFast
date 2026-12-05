//! Repository-specific Jira links and issue key matching.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use url::Url;

/// The Jira site and projects whose issue keys are linked in a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraSettings {
    site: String,
    projects: BTreeSet<String>,
}

impl JiraSettings {
    /// Accepts a site URL and comma- or whitespace-separated project keys.
    pub fn new(site: &str, projects: &str) -> Result<Self, &'static str> {
        let site = site_url(site)
            .ok_or("enter an HTTPS Jira site URL, such as https://team.atlassian.net")?;
        let projects: BTreeSet<_> = projects
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|key| !key.is_empty())
            .map(str::to_ascii_uppercase)
            .collect();
        if projects.is_empty() || !projects.iter().all(|key| is_project_key(key)) {
            return Err("enter project keys such as PROJ or PROJ, OPS");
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

    /// Finds distinct issue keys in input order, including across message parts.
    pub fn issue_keys<'a>(&self, texts: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let mut seen = BTreeSet::new();
        let mut keys = Vec::new();
        for text in texts {
            for (dash, _) in text.match_indices('-') {
                let project = text[..dash]
                    .rsplit(|c| !is_word(c))
                    .next()
                    .unwrap_or_default();
                let start = dash - project.len();
                let end = text[dash + 1..]
                    .find(|c| !is_word(c))
                    .map_or(text.len(), |i| dash + 1 + i);
                let key = &text[start..end];
                if self.recognizes(key) && seen.insert(key) {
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

    fn recognizes(&self, key: &str) -> bool {
        key.split_once('-').is_some_and(|(project, number)| {
            self.projects.contains(project)
                && is_project_key(project)
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
        })
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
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
    (url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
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
                "XPROJ-12 proj-1 PROJ-9x PROJ PROJ-9_more 가PROJ-4 (PROJ-8)",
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
    fn rejects_invalid_site_urls_and_projects() {
        for site in [
            "http://team.atlassian.net",
            "https://",
            "https://user:secret@team.atlassian.net",
            "https://team.atlassian.net/browse/PROJ-1",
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
