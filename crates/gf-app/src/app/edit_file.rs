//! Editing a work tree file in the file viewer: starting, saving through
//! the undo history, and never dropping unsaved edits without asking.

use std::sync::Arc;

use gf_core::GfError;
use gf_core::model::RepoId;
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::focus::KeyInput;
use super::ops::Record;
use super::{App, Message, OpKind, Shortcut};
use crate::features::code_view::{self, EditMessage, Leave};
use crate::features::command_log::NoteKind;
use crate::nav::Key;
use crate::widgets::format;

impl App {
    pub(super) fn start_edit(&mut self) -> Task<Message> {
        let conflicted = self.code_dialog.as_ref().is_some_and(|viewer| {
            self.active_tab().is_some_and(|tab| {
                tab.conflict_files
                    .iter()
                    .any(|file| file.as_path() == viewer.path())
            })
        });
        if conflicted {
            self.flash(
                NoteKind::Info,
                "this file has conflicts: resolve them in the working tree",
            );
            return Task::none();
        }
        let Some(viewer) = self.code_dialog.as_mut() else {
            return Task::none();
        };
        match viewer.start_edit(&self.tokens) {
            Ok(task) => task.map(Message::CodeDialog),
            Err(why) => {
                self.flash(NoteKind::Info, format!("can't edit: {why}"));
                Task::none()
            }
        }
    }

    /// Writes the edit. Its undo step holds the file only: what is staged
    /// stays as it is.
    pub(super) fn save_edit(&mut self, expected: Arc<str>, text: Arc<str>) -> Task<Message> {
        let Some(viewer) = self.code_dialog.as_ref() else {
            return Task::none();
        };
        let path = viewer.path().to_path_buf();
        let scope = gf_git::Scope {
            files: vec![path.clone()],
            ..gf_git::Scope::default()
        };
        self.op_recorded(
            format!("edit {}", format::repo_path(&path)),
            OpKind::SaveFile(viewer.request()),
            Some(Record::new(scope)),
            move |r| async move { r.save_file(&path, &expected, &text).await },
        )
    }

    /// The write of the viewer opened by `request` ended.
    pub(super) fn edit_saved(
        &mut self,
        id: RepoId,
        request: u64,
        result: Result<(), GfError>,
    ) -> Task<Message> {
        if result.is_ok() {
            self.find_stale = true;
        }
        if let Some(viewer) = self
            .code_dialog
            .as_mut()
            .filter(|viewer| viewer.request() == request)
        {
            return match viewer.saved(result) {
                Some(leave) => self.leave_viewer(leave),
                // A click on `save` took the keys from the text.
                None if !viewer.find_is_open() => viewer.focus_editor().map(Message::CodeDialog),
                None => Task::none(),
            };
        }
        // Its tab is not the one shown: it stays open there.
        if let Some((viewer, _)) = self
            .tab_mut(id)
            .and_then(|tab| tab.parked_viewer.as_mut())
            .filter(|(viewer, _)| viewer.request() == request)
        {
            let _ = viewer.saved(result);
        }
        Task::none()
    }

    /// Leaves the editor or the viewer, asking first when edits would be
    /// lost.
    pub(super) fn leave_viewer(&mut self, leave: Leave) -> Task<Message> {
        let Some(viewer) = self.code_dialog.as_mut() else {
            return Task::none();
        };
        if !viewer.unsaved() {
            return self.left_viewer(leave);
        }
        if viewer.leave_once_saved(&leave) {
            return Task::none();
        }
        let file = format::repo_path(viewer.path());
        self.confirm(Confirm::delete(
            "Discard edits",
            vec![format!("Your edits to {file} are not saved.")],
            "Discard",
            Purpose::DiscardEdits(leave),
        ))
    }

    /// [`Self::leave_viewer`], nothing left to ask.
    pub(super) fn left_viewer(&mut self, leave: Leave) -> Task<Message> {
        let repo = self.active_tab().map(|tab| tab.repo.clone());
        match leave {
            Leave::View | Leave::Reload => {
                let Some(viewer) = self.code_dialog.as_mut() else {
                    return Task::none();
                };
                let task = viewer.stop_edit(repo, leave == Leave::Reload);
                Task::batch([
                    task.map(Message::CodeDialog),
                    iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::unfocus(),
                    ),
                ])
            }
            Leave::Close => {
                self.code_dialog = None;
                self.code_view_closed()
            }
            Leave::FindInFiles(query) => {
                self.code_dialog = None;
                self.find_stale = false;
                self.open_find_in_files(query)
            }
        }
    }

    /// Keys while a file is edited; the editor has typed its own already.
    pub(super) fn edit_key(&mut self, k: KeyInput) -> Task<Message> {
        use code_view::Message as Code;
        let Some(viewer) = &self.code_dialog else {
            return Task::none();
        };
        let searching = self.pointer.field_at_key().is(code_view::find::FIELD_ID);
        let message = match k.shortcut {
            // The input method's own Esc.
            Some(Shortcut::Escape) if self.composing => return Task::none(),
            Some(Shortcut::Escape) if viewer.find_is_open() => Code::FindClose,
            Some(Shortcut::Escape) => Code::Leave(Leave::View),
            Some(Shortcut::Save) => Code::Edit(EditMessage::Save),
            Some(Shortcut::Undo) if !searching => Code::Edit(EditMessage::Undo),
            Some(Shortcut::Redo) if !searching => Code::Edit(EditMessage::Redo),
            Some(Shortcut::FindInFile) => Code::FindOpen,
            Some(Shortcut::FindMatch { back }) if viewer.find_is_open() => Code::FindMove { back },
            _ => {
                return match k.nav {
                    Some(nav) if nav.key == Key::Enter && viewer.find_is_open() => {
                        self.on_code_view(Code::FindMove { back: nav.shift })
                    }
                    Some(nav) if !searching => viewer
                        .scroll_key(nav.key, &self.tokens)
                        .map(Message::CodeDialog),
                    _ => Task::none(),
                };
            }
        };
        self.on_code_view(message)
    }

    /// Another tab is about to show: the viewer closes, or waits in its
    /// tab while it holds unsaved edits.
    pub(super) fn park_viewer(&mut self) {
        let back = self.find_return;
        if let Some(viewer) = self.code_dialog.take()
            && viewer.unsaved()
            && let Some(tab) = self.active_tab_mut()
        {
            tab.parked_viewer = Some((viewer, back));
        }
    }

    /// The tab now shown gets its waiting viewer back.
    pub(super) fn unpark_viewer(&mut self) {
        if self.code_dialog.is_none()
            && let Some((viewer, back)) = self
                .active_tab_mut()
                .and_then(|tab| tab.parked_viewer.take())
        {
            self.code_dialog = Some(viewer);
            self.find_return = back;
        }
    }

    /// Edits that closing gf would lose, one line each.
    pub(super) fn unsaved_edits(&self) -> Vec<String> {
        let shown = self
            .code_dialog
            .as_ref()
            .filter(|viewer| viewer.unsaved())
            .and_then(|viewer| {
                let tab = self.active_tab()?;
                Some((tab.name(), format::repo_path(viewer.path())))
            });
        let parked = self
            .tabs
            .iter()
            .filter_map(|tab| Some((tab.name(), tab.unsaved_file()?)));
        shown
            .into_iter()
            .chain(parked)
            .map(|(name, file)| format!("{name}: unsaved edits to {file}"))
            .collect()
    }
}
