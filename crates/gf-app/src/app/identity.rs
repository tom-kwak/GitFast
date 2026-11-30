//! Who git commits as. Read when a tab opens (and again when the window
//! comes back while it is missing): without a name and email the commit
//! box says so and asks for them, instead of the first commit failing
//! with git's "Please tell me who you are".

use gf_core::model::RepoId;
use gf_git::ops::identity::{self, Identity};
use iced::Task;

use super::dialogs::Purpose;
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::dialog::Dialog;

impl App {
    /// Reads who git commits as in the tab's repository.
    pub(super) fn check_identity(&self, id: RepoId) -> Task<Message> {
        let Some(tab) = self.tabs.iter().find(|t| t.repo.id() == id) else {
            return Task::none();
        };
        let runner = self.runner.clone();
        let cwd = tab.repo.cwd().to_path_buf();
        Task::future(async move {
            match identity::identity(&runner, &cwd).await {
                Ok(found) => Some(Message::IdentityChecked(id, found)),
                // Not knowing is no reason to block committing.
                Err(e) => {
                    tracing::debug!(error = %e, "could not read git's identity");
                    None
                }
            }
        })
        .and_then(Task::done)
    }

    pub(super) fn identity_checked(&mut self, id: RepoId, found: Identity) {
        if let Some(tab) = self.tab_mut(id) {
            tab.commit.set_identity_missing(!found.known);
            tab.identity = Some(found);
        }
    }

    /// Asks for the name and email git commits as, starting from what
    /// the repository's config already has.
    pub(super) fn identity_dialog(&mut self) -> Task<Message> {
        let known = self.active_tab().and_then(|t| t.identity.clone());
        let (name, email) = known.map_or_else(Default::default, |i| {
            (i.name.unwrap_or_default(), i.email.unwrap_or_default())
        });
        let dialog = Dialog::confirm(
            "Who are you?",
            vec![
                "git records a name and email with every commit.".into(),
                "Saved with `git config --global` for all your repositories, \
                 and used by git in the terminal too."
                    .into(),
            ],
            "Save",
            Purpose::SetIdentity,
        )
        .field("name", name, "Your Name")
        .field("email", email, "you@example.com");
        self.open_dialog(dialog)
    }

    pub(super) fn set_identity(&mut self, name: String, email: String) -> Task<Message> {
        let runner = self.runner.clone();
        Task::perform(
            async move {
                identity::set_global_identity(&runner, &name, &email)
                    .await
                    .map(|()| format!("{} <{}>", name.trim(), email.trim()))
                    .map_err(|e| e.to_string())
            },
            Message::IdentitySet,
        )
    }

    pub(super) fn identity_set(&mut self, result: Result<String, String>) -> Task<Message> {
        match result {
            Ok(who) => {
                self.flash(NoteKind::Info, format!("commits are made as {who} now"));
                // Global: every open repository may know now.
                let ids: Vec<RepoId> = self.tabs.iter().map(|t| t.repo.id()).collect();
                Task::batch(ids.into_iter().map(|id| self.check_identity(id)))
            }
            Err(e) => {
                self.log.note(
                    NoteKind::Error,
                    "could not set git's name and email",
                    vec![e.clone()],
                );
                self.flash(NoteKind::Error, format!("✗ name and email not set: {e}"));
                Task::none()
            }
        }
    }
}

/// What the identity dialog's values (name, email) lack, if anything.
pub(super) fn check_identity(values: &[String]) -> Option<String> {
    let value = |i: usize| values.get(i).map_or("", |v| v.trim());
    if value(0).is_empty() {
        Some("a name is required".into())
    } else if !value(1).contains('@') {
        Some("enter an email address".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_needs_a_name_and_an_email_address() {
        let v = |n: &str, e: &str| vec![n.to_owned(), e.to_owned()];
        assert!(check_identity(&v("", "a@b")).is_some());
        assert!(check_identity(&v("Ada", "ada")).is_some());
        assert_eq!(check_identity(&v("Ada", "ada@example.com")), None);
    }
}
