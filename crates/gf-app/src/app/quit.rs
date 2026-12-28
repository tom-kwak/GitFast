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
            return self.exit();
        }
        if self.quit_asked() {
            return Task::none();
        }
        let mut body = self.running_work();
        let running = !body.is_empty();
        if !running && self.unsaved_edits().is_empty() {
            return self.exit();
        }
        let (title, label, stops) = if self.restart_into.is_some() {
            ("Restart gf", "Restart", "Restarting stops them.")
        } else {
            ("Quit gf", "Quit", "Quitting stops them.")
        };
        let unsaved = self.unsaved_edits();
        let losses = !unsaved.is_empty();
        body.extend(unsaved);
        if running {
            body.push(stops.to_owned());
            if self.agents_come_back() {
                body.push("The agents' conversations go on when gf starts again.".to_owned());
            }
        }
        if losses {
            body.push("Edits that are not saved will be lost.".to_owned());
        }
        // The question must be in view and have the keys. A dialog open
        // now waits behind it, with what was typed in it.
        self.menu = None;
        self.switcher = None;
        self.tab_list = None;
        self.undo_list = None;
        self.behind_quit = self.dialog.take();
        self.confirm(Confirm::delete(title, body, label, Purpose::Quit))
    }

    /// Whether the quit question is open.
    pub(super) fn quit_asked(&self) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|d| matches!(d.purpose, Purpose::Quit))
    }

    /// The user agreed to quit. A clone is cancelled first and gf leaves
    /// once what it had written is gone; the rest stops with the app.
    pub(super) fn quit_confirmed(&mut self) -> Task<Message> {
        if self.cancel_clone() {
            self.quitting = true;
            return Task::none();
        }
        self.exit()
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
        // Not git, so never in the log.
        lines.extend(self.update_running());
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
    /// Any open shell holds it: what a shell runs is read anew there, as
    /// the status kept between polls may not have seen a program yet.
    pub(super) fn quit_at_stake(&self) -> bool {
        self.sync.is_some()
            || self.writer.busy()
            || self.cloning.is_some()
            || self
                .checkouts
                .values()
                .any(|c| c.phase == CheckoutPhase::Running)
            || !self.deleting_branches.is_empty()
            || self.update_running().is_some()
            || self.log.has_running()
            || !self.unsaved_edits().is_empty()
            || self.tabs.iter().any(|tab| tab.terminal.has_shells())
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

    /// The quit question covers an open dialog without losing it, and a
    /// dialog opened in the background waits behind the question.
    #[tokio::test]
    async fn the_quit_question_keeps_the_dialog_it_covers() {
        use crate::features::dialog;

        let mut ui = Ui::open().await;
        let _ = ui.app.new_branch_dialog(None, false);
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, "topic".into())))
            .await;
        let token = CancellationToken::new();
        ui.app.cloning = Some(Cloning::new("clone app".to_owned(), token));
        let _ = ui.send(Message::QuitRequested).await;
        assert!(ui.app.quit_asked());

        // A dialog opened in the background does not replace it.
        let _ = ui.app.confirm(Confirm::delete(
            "Close tab",
            vec!["x".to_owned()],
            "Close",
            Purpose::CloseTab(ui.app.tabs[0].repo.id()),
        ));
        assert!(ui.app.quit_asked(), "the question keeps the keys");

        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        let back = ui.app.dialog.as_ref().expect("the covered dialog is back");
        assert_eq!(back.fields[0].value, "topic");
    }
}
