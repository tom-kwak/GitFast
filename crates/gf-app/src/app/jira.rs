//! Opt-in Jira links for the active repository.

use std::path::PathBuf;

use gf_config::JiraSettings;
use gf_core::model::RepoId;
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{Entry, Menu};

impl App {
    pub(super) fn active_jira(&self) -> Option<&JiraSettings> {
        self.settings.jira.get(self.active_tab()?.repo.common_dir())
    }

    pub(super) fn edit_jira(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let settings = self.active_jira();
        let site = settings
            .map(JiraSettings::site)
            .unwrap_or_default()
            .to_owned();
        let projects = settings
            .map(|jira| jira.projects().collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        self.confirm(
            Confirm::change(
                "jira-links",
                "Jira links",
                vec![format!(
                    "Link issue keys in branches and commits for {}.",
                    tab.name()
                )],
                "Save Jira links",
                Purpose::SetJira(tab.repo.common_dir().to_path_buf()),
            )
            .always()
            .field("Jira site URL", site, "https://team.atlassian.net")
            .field("Project keys", projects, "PROJ, OPS"),
        )
    }

    pub(super) fn disable_jira(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab().filter(|_| self.active_jira().is_some()) else {
            return Task::none();
        };
        self.confirm(Confirm::delete(
            "Disable Jira links",
            vec![format!("Remove Jira link settings for {}.", tab.name())],
            "Disable Jira links",
            Purpose::DisableJira(tab.repo.common_dir().to_path_buf()),
        ))
    }

    pub(super) fn save_jira(
        &mut self,
        repository: PathBuf,
        jira: Option<JiraSettings>,
    ) -> Task<Message> {
        let enabled = jira.is_some();
        let previous = match jira {
            Some(jira) => self.settings.jira.insert(repository.clone(), jira),
            None => self.settings.jira.remove(&repository),
        };
        if let Err(error) = self.settings.save(&self.paths.settings_file()) {
            match previous {
                Some(previous) => self.settings.jira.insert(repository, previous),
                None => self.settings.jira.remove(&repository),
            };
            self.flash(
                NoteKind::Error,
                format!("could not save Jira links: {error}"),
            );
        } else {
            self.flash(
                NoteKind::Info,
                if enabled {
                    "Jira links saved"
                } else {
                    "Jira links disabled"
                },
            );
        }
        self.restore_focus()
    }

    pub(super) fn add_jira_items<'a>(
        &self,
        menu: &mut Menu<Message>,
        texts: impl IntoIterator<Item = &'a str>,
    ) {
        let Some((tab, jira)) = self.active_tab().zip(self.active_jira()) else {
            return;
        };
        let keys = jira.issue_keys(texts);
        if keys.is_empty() {
            return;
        }
        let repo = tab.repo.id();
        menu.entries.push(Entry::Separator);
        menu.entries
            .extend(keys.into_iter().enumerate().map(|(i, key)| {
                Entry::item(
                    if i == 0 { 'j' } else { ' ' },
                    format!("Open {key} in Jira"),
                    "open the issue in the browser",
                    Message::OpenJiraIssue(repo, key.to_owned()),
                )
            }));
    }

    pub(super) fn open_jira_issue(&mut self, repo: RepoId, key: &str) -> Task<Message> {
        if self.active_tab().is_some_and(|tab| tab.repo.id() == repo)
            && let Some(url) = self.active_jira().and_then(|jira| jira.issue_url(key))
        {
            return self.open_url(url.as_str());
        }
        Task::none()
    }
}
