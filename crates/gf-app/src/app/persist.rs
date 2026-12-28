//! Keeping [`AppState`]: read once before the window opens, and written by
//! [`Writer`] after each message that changed something.

use std::time::Duration;

use gf_config::AppPaths;
use gf_store::{Store, StoreError};
use iced::Task;

use super::writer::Written;
use super::{App, Message};
use crate::app_state::{AppState, Change, Layout, OpenTabs};
use crate::features::command_log::NoteKind;
use crate::store::app_state as stored;

/// How long quitting waits for what is left to write.
const FLUSH: Duration = Duration::from_secs(1);

/// What was remembered, as read at the start.
#[derive(Debug, Clone)]
pub struct Saved {
    pub(super) store: Store,
    pub state: AppState,
    pub(super) error: Option<StoreError>,
}

impl Saved {
    /// Reads the database. Blocks, up to 5 s while another gf writes: the
    /// one call for the UI thread, made before there is a window, so that
    /// the first frame is laid out as it was left.
    pub fn load(paths: &AppPaths) -> Self {
        let store = Store::new(paths.store_file());
        let mut read = store.read(stored::load);
        // The damaged file is out of the way: the new one can be read.
        if matches!(read, Err(StoreError::Damaged(_))) {
            read = store.read(stored::load);
        }
        let (state, error) = match read {
            Ok(state) => (state, None),
            Err(error) => (AppState::default(), Some(error)),
        };
        Self {
            store,
            state,
            error,
        }
    }
}

/// How far the layout and the tabs are stored.
#[derive(Debug)]
pub(super) struct Stored {
    pub(super) layout: Layout,
    pub(super) tabs: OpenTabs,
    /// The tabs of the last run are still being opened: the open ones are
    /// not the whole list yet.
    pub(super) restoring: bool,
    /// The stored values could not be read at the start: these two are not
    /// written over in this run.
    pub(super) unread: bool,
}

impl App {
    /// The tabs as they are now are the ones stored.
    pub(super) fn tabs_are_stored(&self) -> bool {
        let stored = &self.stored.tabs;
        stored.active == (!self.tabs.is_empty()).then_some(self.active)
            && self
                .tabs
                .iter()
                .map(|t| t.repo.cwd())
                .eq(stored.open.iter())
    }

    pub(super) fn open_tabs(&self) -> OpenTabs {
        OpenTabs {
            open: self
                .tabs
                .iter()
                .map(|t| t.repo.cwd().to_path_buf())
                .collect(),
            active: (!self.tabs.is_empty()).then_some(self.active),
        }
    }

    /// The changes not yet sent to be written. `quitting`: what would wait
    /// for later goes now.
    fn take_changes(&mut self, quitting: bool) -> Vec<Change> {
        let mut changes = self.state.take_changes();
        if !self.stored.unread {
            // Not while a divider is dragged: it is written once, where
            // it is let go.
            if self.state.layout != self.stored.layout && (quitting || !self.splitters.dragging()) {
                self.stored.layout = self.state.layout;
                changes.push(Change::Layout(self.state.layout));
            }
            if !self.stored.restoring && !self.tabs_are_stored() {
                self.stored.tabs = self.open_tabs();
                changes.push(Change::Tabs(self.stored.tabs.clone()));
            }
        }
        if let Some(sessions) = self.sessions.take_changes(quitting) {
            changes.push(Change::Sessions(sessions));
        }
        changes.extend(self.open_agents_changed());
        changes
    }

    /// After each message: sends what changed to be written.
    pub(super) fn save_state(&mut self) -> Task<Message> {
        self.note_set_aside();
        let changes = self.take_changes(false);
        if changes.is_empty() {
            return Task::none();
        }
        Task::perform(self.writer.write(changes), |written| {
            Message::Written(written.unwrap_or_else(|_| Written::stopped()))
        })
    }

    pub(super) fn on_written(&mut self, written: Written) -> Task<Message> {
        if let Some(error) = written.file {
            self.log.note(
                NoteKind::Error,
                "could not save the order of the worktrees",
                vec![error],
            );
        }
        match written.store {
            Some(error) => self.on_store_failed(&error),
            None => Task::none(),
        }
    }

    /// Writes what is left, waiting at most [`FLUSH`]; twice when the first
    /// time finds the database damaged.
    pub(super) fn flush_state(&mut self) {
        self.note_set_aside();
        let changes = self.take_changes(true);
        self.writer.flush(changes, FLUSH);
        if self.note_set_aside() {
            let changes = self.take_changes(true);
            self.writer.flush(changes, FLUSH);
        }
    }

    /// The database failed. Said once: gf goes on with what it has in
    /// memory, and writes it with the next change.
    pub(super) fn on_store_failed(&mut self, error: &StoreError) -> Task<Message> {
        tracing::warn!(%error, "the local database failed");
        if !std::mem::replace(&mut self.store_failed, true) {
            let kept = if self.stored.unread {
                "Open tabs and panel sizes are not saved until gf starts again. Everything \
                 else gf remembers stays in memory, and is saved if this works again."
            } else {
                "What gf remembers (tabs, panels, recent repositories, agent sessions and \
                 roles) stays in memory, and is saved if this works again."
            };
            self.log.note(
                NoteKind::Error,
                "gf could not use its local data",
                vec![error.to_string(), kept.to_owned()],
            );
        }
        Task::none()
    }

    /// Says where a damaged database went, as gf has started a new one, and
    /// has all that is in memory written there. Whether one went.
    fn note_set_aside(&mut self) -> bool {
        let Some(aside) = self.writer.take_set_aside() else {
            return false;
        };
        // These are written when they differ from what is stored.
        self.stored.layout = Layout::default();
        self.stored.tabs = OpenTabs::default();
        self.open_agents.stored = Vec::new();
        self.state.resave();
        self.sessions.resave();
        self.log.note(
            NoteKind::Error,
            "gf's local data was damaged and started over",
            vec![format!(
                "The damaged file was kept as {}",
                crate::widgets::format::tilde(&aside)
            )],
        );
        true
    }
}
