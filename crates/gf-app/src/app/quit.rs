//! Quitting: every way out (⌘Q, `:quit`, the window's close button, the
//! system's Quit) comes here, and asks first while something still runs.

use std::path::Path;

use iced::Task;
use iced::futures::{SinkExt, Stream};

use super::dialogs::{Confirm, Purpose};
use super::{App, CheckoutPhase, Message};
use crate::platform;

impl App {
    /// Quits, or asks first while a shell runs a program or git is at work.
    pub(super) fn request_quit(&mut self) -> Task<Message> {
        // Asked again while a cancelled clone cleans up: leave now.
        if self.quitting {
            return iced::exit();
        }
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| matches!(d.purpose, Purpose::Quit))
        {
            return Task::none();
        }
        let mut body = self.running_work();
        if body.is_empty() {
            return iced::exit();
        }
        body.push("Quitting stops them.".to_owned());
        // The question must be in view and have the keys.
        self.menu = None;
        self.switcher = None;
        self.tab_list = None;
        self.undo_list = None;
        self.confirm(Confirm::delete("Quit gf", body, "Quit", Purpose::Quit))
    }

    /// The user agreed to quit. A clone is cancelled first and gf leaves
    /// once what it had written is gone; the rest stops with the app.
    pub(super) fn quit_confirmed(&mut self) -> Task<Message> {
        if self.cancel_clone() {
            self.quitting = true;
            return Task::none();
        }
        iced::exit()
    }

    /// What quitting now would stop, one line each. Reads every shell anew:
    /// the list's status can be stale.
    fn running_work(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for tab in &self.tabs {
            for program in tab.terminal.running() {
                lines.push(format!("{}: {program} in a terminal", tab.name()));
            }
        }
        let shells = lines.len();
        if let Some((sync, _)) = &self.sync {
            lines.push(sync.label.clone());
        }
        if let Some(clone) = &self.cloning {
            lines.push(clone.label.clone());
        }
        for (git_dir, checkout) in &self.checkouts {
            if checkout.phase == CheckoutPhase::Running {
                lines.push(format!("{}: switching branches", self.repo_name(git_dir)));
            }
        }
        for git_dir in &self.deleting_branches {
            lines.push(format!("{}: deleting branches", self.repo_name(git_dir)));
        }
        // Any other git write; the ones above are in the log too.
        if lines.len() == shells {
            lines.extend(self.log.running());
        }
        lines
    }

    fn repo_name(&self, git_dir: &Path) -> String {
        self.tabs
            .iter()
            .find(|t| t.repo.handle().git_dir == git_dir)
            .map_or_else(|| git_dir.display().to_string(), |t| t.name())
    }

    /// Whether the system's Quit should wait for [`Self::request_quit`].
    /// Cheap enough to run after every update: it only reads what is known.
    pub(super) fn quit_at_stake(&self) -> bool {
        self.sync.is_some()
            || self.cloning.is_some()
            || self
                .checkouts
                .values()
                .any(|c| c.phase == CheckoutPhase::Running)
            || !self.deleting_branches.is_empty()
            || self.log.has_running()
            || self.tabs.iter().any(|tab| tab.terminal.occupied())
    }
}

/// The quits the system held back, for the app to ask about.
pub(super) fn system_requests() -> impl Stream<Item = Message> {
    iced::stream::channel(
        1,
        async |mut out: iced::futures::channel::mpsc::Sender<Message>| {
            loop {
                platform::quit::requested().await;
                let _ = out.send(Message::QuitRequested).await;
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use gf_git::CancellationToken;

    use super::super::clone::{CloneDone, Cloning};
    use super::super::ui_sweep::Ui;
    use super::*;

    #[tokio::test]
    async fn quitting_a_clone_waits_for_it_to_clean_up() {
        let mut ui = Ui::welcome().await;
        let token = CancellationToken::new();
        ui.app.cloning = Some(Cloning::new("clone app".to_owned(), token.clone()));
        assert!(ui.app.quit_at_stake());

        let fx = ui.send(Message::QuitRequested).await;
        assert_eq!(fx.window, 0);
        assert!(ui.shows("clone app"));
        let fx = ui.click("[ Quit ]").await;
        assert_eq!(fx.window, 0, "not before the clone ends");
        assert!(token.is_cancelled());

        let done = CloneDone {
            url: String::new(),
            folder: String::new(),
            dest: std::path::PathBuf::new(),
            result: Err(gf_core::GfError::Cancelled),
        };
        let fx = ui.send(Message::CloneDone(Box::new(done))).await;
        assert!(fx.window > 0);
    }

    #[tokio::test]
    async fn an_idle_app_quits_without_asking() {
        let mut ui = Ui::welcome().await;
        assert!(!ui.app.quit_at_stake());
        let fx = ui.send(Message::QuitRequested).await;
        assert!(fx.window > 0);
        assert!(ui.app.dialog.is_none());
    }
}
