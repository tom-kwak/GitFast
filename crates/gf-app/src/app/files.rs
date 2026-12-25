//! The Files tab: opens and closes it, reads its list and the picked file,
//! and routes the keys of that file's viewer. What the viewer does itself
//! is in `edit_file`, shared with the viewer's own window.

use std::path::PathBuf;

use gf_core::model::{ChangeKind, RepoId, StatusEntry};
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::edit_file::Viewer;
use super::find_in_files::disk_version;
use super::focus::KeyInput;
use super::{App, Message, Shortcut};
use crate::feature::Feature;
use crate::features::code_view::{self, EditMessage, Leave, Message as Code, Place, Reveal};
use crate::features::files::{Message as Files, Output};
use crate::nav::{Key, Pane};
use crate::repo_tab::Touched;
use crate::widgets::pointer::Field;

impl App {
    /// Opens the tab (`+` → files), or brings it back to the front.
    pub(super) fn show_files(&mut self) -> Task<Message> {
        if self.files_to_front(Pane::Tree).is_none() {
            return Task::none();
        }
        self.files_shown()
    }

    /// [`Self::show_files`] with `path` picked, at `reveal`. The file gets
    /// the keys.
    pub(super) fn show_in_files(&mut self, path: PathBuf, reveal: Option<Reveal>) -> Task<Message> {
        let Some(id) = self.files_to_front(Pane::File) else {
            return Task::none();
        };
        let list = self.active_tab().map_or_else(Task::none, |tab| {
            tab.files
                .restore_scroll()
                .map(move |m| Message::Files(id, m))
        });
        let file = self.show_file(id, path, reveal);
        let tokens = self.tokens.clone();
        let shown = self.tab_mut(id).map_or_else(Task::none, |tab| {
            let shown = tab.files.reveal_selected(&tokens);
            shown.map(move |m| Message::Files(id, m))
        });
        // The list goes on from where it was to the file.
        Task::batch([list.chain(shown), file, self.files_due(id)])
    }

    fn files_to_front(&mut self, focus: Pane) -> Option<RepoId> {
        let tab = self.active_tab_mut()?;
        if !tab.files.open {
            tab.files.open = true;
            tab.files.touch(&Touched::all());
        }
        tab.files.shown = true;
        tab.terminal.leave_tab();
        let id = tab.repo.id();
        self.focus_pane(focus);
        Some(id)
    }

    /// The active tab's files came to the front: where they were scrolled
    /// to, and what changed meanwhile.
    pub(super) fn files_shown(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab().filter(|tab| tab.files_in_front()) else {
            return Task::none();
        };
        let id = tab.repo.id();
        let scroll = tab.files.restore_scroll();
        Task::batch([
            scroll.map(move |m| Message::Files(id, m)),
            self.files_due(id),
        ])
    }

    /// Reads the list and the shown file again if they may have changed.
    /// Behind another tab they wait until they are on screen.
    pub(super) fn files_due(&mut self, id: RepoId) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let Some(tab) = self
            .tab_mut(id)
            .filter(|tab| active && tab.files_in_front())
        else {
            return Task::none();
        };
        let snapshot = tab.snapshot.clone();
        let list = tab.files.read_due(&tab.repo, || {
            let entries = snapshot.iter().flat_map(|snap| &snap.status.entries);
            entries
                .filter_map(|entry| match entry {
                    StatusEntry::Changed { path, worktree, .. }
                        if *worktree == ChangeKind::Deleted =>
                    {
                        Some(path.clone())
                    }
                    // The status does not say whether it is on the disk.
                    StatusEntry::Conflicted { path, .. } => Some(path.clone()),
                    _ => None,
                })
                .collect()
        });
        let viewing = tab.files.viewer.as_ref().is_some_and(|v| !v.editing());
        let file = if viewing && tab.files.take_stale() {
            let viewer = tab.files.viewer.as_ref();
            viewer.map_or_else(Task::none, |v| v.reload(tab.repo.clone()))
        } else {
            Task::none()
        };
        Task::batch([
            list.map(move |m| Message::Files(id, m)),
            file.map(Viewer::Files(id).wrap()),
        ])
    }

    /// `×`: asks first when edits would be lost.
    pub(super) fn close_files(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let id = tab.repo.id();
        let unsaved = tab.files.unsaved_files();
        if unsaved.is_empty() {
            return self.closed_files(id);
        }
        let body = unsaved
            .into_iter()
            .map(|file| format!("Edits to {file} are not saved and will be lost."))
            .collect();
        self.confirm(Confirm::delete(
            "Close files",
            body,
            "Close",
            Purpose::CloseFiles(id),
        ))
    }

    /// [`Self::close_files`], nothing left to ask. The Git view behind it
    /// comes back.
    pub(super) fn closed_files(&mut self, id: RepoId) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let role = tab.files_in_front().then_some(tab.code_view);
        if active && let Some(role) = role {
            let shown = self.update(Message::CodeView(role));
            if let Some(tab) = self.tab_mut(id) {
                tab.files.close();
            }
            return shown;
        }
        tab.files.close();
        Task::none()
    }

    pub(super) fn on_files(&mut self, id: RepoId, m: Files) -> Task<Message> {
        match m {
            Files::Viewer(m) => {
                // What the pointer or the text did there: it has the keys.
                if matches!(
                    m,
                    Code::Pressed(..)
                        | Code::StartEdit
                        | Code::FindOpen
                        | Code::Edit(EditMessage::Act(_) | EditMessage::Save)
                ) {
                    self.focus_pane(Pane::File);
                }
                return self.on_code_view(Viewer::Files(id), m);
            }
            Files::Select(_) | Files::ToggleFolder(_) | Files::FocusFolder(_) => {
                self.focus_pane(Pane::Tree);
            }
            Files::FileMenu(path) => {
                let show = self.on_files(id, Files::Select(path));
                return Task::batch([show, self.on_files(id, Files::OpenMenu)]);
            }
            _ => {}
        }
        let listed = matches!(m, Files::Listed(_));
        let tokens = self.tokens.clone();
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let update = tab.files.update(m);
        if listed {
            let reveal = tab.files.reveal_listed(&tokens);
            return Task::batch([
                reveal.map(move |m| Message::Files(id, m)),
                // Changed again while it was read.
                self.files_due(id),
            ]);
        }
        match update.output {
            None => Task::none(),
            Some(Output::Show(path)) => self.show_file(id, path, None),
            Some(Output::Find) => self.find_from_files(),
            Some(Output::Menu(menu)) => {
                let menu = menu.map(move |m| Message::Files(id, m));
                let menu = self.name_editor_items(menu);
                self.open_menu(menu)
            }
            Some(Output::Editor(path)) => self.open_worktree_path_in_editor(path),
            Some(Output::History(path)) => self.open_file_history(path, None),
            Some(Output::Reveal(path)) => self.reveal_worktree_path(path),
            Some(Output::CopyPath(path)) => self.copy_path(&path),
        }
    }

    /// Shows `path` on the right, at `reveal`.
    pub(super) fn show_file(
        &mut self,
        id: RepoId,
        path: PathBuf,
        reveal: Option<Reveal>,
    ) -> Task<Message> {
        let request = self.code_dialog_request.wrapping_add(1);
        let tokens = self.tokens.clone();
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let same = tab.files.selected() == Some(path.as_path());
        let at = Viewer::Files(id);
        // Its own edits are kept: shown as they were left.
        let kept = (same && tab.files.viewer.as_ref().is_some_and(|v| v.unsaved()))
            || tab.files.pick(&path);
        let show = if kept {
            let viewer = tab.files.viewer.as_mut();
            viewer.map_or_else(Task::none, |v| {
                let scroll = v.restore_scroll();
                let task = match reveal {
                    Some(reveal) => scroll.chain(v.reveal_in_edit(reveal, &tokens)),
                    None => scroll,
                };
                task.map(at.wrap())
            })
        } else {
            let version = disk_version(&tab.repo);
            let (mut viewer, load) =
                code_view::State::open(request, tab.repo.clone(), path, version, None);
            viewer.place = Place::Tab;
            if let Some(reveal) = reveal {
                viewer.reveal_on_load(reveal);
            }
            tab.files.viewer = Some(viewer);
            load.map(at.wrap())
        };
        self.code_dialog_request = request;
        show
    }

    /// Find in Files, for the text selected in the shown file.
    fn find_from_files(&mut self) -> Task<Message> {
        let query = self
            .active_tab()
            .filter(|_| self.focus == Pane::File)
            .and_then(|tab| tab.files.viewer.as_ref()?.selected_line());
        self.open_find_in_files(query)
    }

    /// Whether the keys are the shown file's in this repository's tab.
    pub(super) fn file_has_keys(&self, id: RepoId) -> bool {
        self.pane() == Pane::File
            && self.modal().is_none()
            && !self.terminal_has_focus()
            && self.active_tab().is_some_and(|tab| tab.repo.id() == id)
    }

    /// Keys of the shown file while the Files tab is in front; `None`: not
    /// for it, the app goes on.
    pub(super) fn files_key(&mut self, k: &KeyInput, field: &Field) -> Option<Task<Message>> {
        let tab = self
            .active_tab()
            .filter(|tab| tab.files_in_front() && !self.terminal_has_focus())?;
        let at = Viewer::Files(tab.repo.id());
        if k.shortcut == Some(Shortcut::FindInFiles) {
            return Some(self.find_from_files());
        }
        let Some(viewer) = tab.files.viewer.as_ref() else {
            // There is no file to search in yet: find one.
            return (k.shortcut == Some(Shortcut::FindInFile)).then(|| self.find_from_files());
        };
        let writing = field.is(viewer.place.editor());
        let searching = field.is(viewer.place.find_field());
        let free = *field == Field::None;
        let ours = writing || searching || (free && self.pane() == Pane::File);
        let (editing, find_open) = (viewer.editing(), viewer.find_is_open());
        let action = match k.shortcut {
            Some(Shortcut::FindInFile) if viewer.has_text() => Code::FindOpen,
            Some(Shortcut::Save) if editing && (ours || free) => Code::Edit(EditMessage::Save),
            _ if !ours => return None,
            // The input method's own Esc.
            Some(Shortcut::Escape) if self.composing => return Some(Task::none()),
            Some(Shortcut::Escape) if find_open => Code::FindClose,
            Some(Shortcut::Escape) if editing => Code::Leave(Leave::View),
            Some(Shortcut::Escape) => {
                self.focus_pane(Pane::Tree);
                return Some(Task::none());
            }
            Some(Shortcut::FindMatch { back }) if find_open => Code::FindMove { back },
            Some(Shortcut::Undo) if editing && !searching => Code::Edit(EditMessage::Undo),
            Some(Shortcut::Redo) if editing && !searching => Code::Edit(EditMessage::Redo),
            // ⌘⏎ is a habit of other editors: it must not commit from here.
            Some(Shortcut::Commit) if writing || searching => return Some(Task::none()),
            Some(Shortcut::Copy) if free && !editing => Code::Copy,
            Some(Shortcut::SelectAll) if free && !editing => Code::SelectAll,
            _ => {
                let nav = k.nav.filter(|_| free || searching)?;
                match nav.key {
                    Key::Enter if find_open => Code::FindMove { back: nav.shift },
                    _ if searching => return None,
                    Key::Enter if editing => {
                        return Some(viewer.focus_editor().map(at.wrap()));
                    }
                    Key::Char('e') if !editing => Code::StartEdit,
                    // ←/→ go to the panels beside, as from a diff.
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                        return Some(viewer.scroll_key(nav.key, &self.tokens).map(at.wrap()));
                    }
                    _ => return None,
                }
            }
        };
        self.typing = false;
        Some(self.update(at.wrap()(action)))
    }
}
