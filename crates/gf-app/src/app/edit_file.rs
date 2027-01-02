//! Editing a work tree file in the file viewer: starting, saving through
//! the undo history, and never dropping unsaved edits without asking.

use std::sync::Arc;

use gf_core::GfError;
use gf_core::model::{RepoId, StatusEntry};
use gf_git::Repository;
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::focus::KeyInput;
use super::ops::Record;
use super::{App, Message, OpKind, RepoTab, Shortcut};
use crate::features::code_view::{self, EditMessage, Leave};
use crate::features::command_log::NoteKind;
use crate::features::dialog::{Dialog, Opt, Tone};
use crate::features::files;
use crate::nav::Key;
use crate::widgets::format;
use crate::widgets::pointer::Field;

/// A file viewer on screen, or kept behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewer {
    /// The window over everything.
    Window,
    /// A tab of this repository's Files tab, by the request that opened it.
    Files(RepoId, u64),
}

impl Viewer {
    /// Its messages, as the app's.
    pub(super) fn wrap(self) -> impl Fn(code_view::Message) -> Message + Clone + Send + 'static {
        move |m| match self {
            Self::Window => Message::CodeDialog(m),
            Self::Files(id, request) => Message::Files(id, files::Message::Of(request, m)),
        }
    }

    fn repo(self) -> Option<RepoId> {
        match self {
            Self::Window => None,
            Self::Files(id, _) => Some(id),
        }
    }
}

impl App {
    /// The shown file of the repository's Files tab.
    pub(super) fn files_viewer(&self, id: RepoId) -> Option<Viewer> {
        let tab = self.tabs.iter().find(|tab| tab.repo.id() == id)?;
        let request = tab.files.viewer()?.request();
        Some(Viewer::Files(id, request))
    }

    pub(super) fn viewer(&self, at: Viewer) -> Option<&code_view::State> {
        match at {
            Viewer::Window => self.code_dialog.as_ref(),
            Viewer::Files(id, request) => {
                let tab = self.tabs.iter().find(|tab| tab.repo.id() == id)?;
                tab.files.viewer_of(request)
            }
        }
    }

    pub(super) fn viewer_mut(&mut self, at: Viewer) -> Option<&mut code_view::State> {
        match at {
            Viewer::Window => self.code_dialog.as_mut(),
            Viewer::Files(id, request) => self.tab_mut(id)?.files.viewer_of_mut(request),
        }
    }

    pub(super) fn viewer_repo(&self, at: Viewer) -> Option<Repository> {
        let tab = match at.repo() {
            None => self.active_tab(),
            Some(id) => self.tabs.iter().find(|tab| tab.repo.id() == id),
        };
        tab.map(|tab| tab.repo.clone())
    }

    /// The file in this viewer has conflicts, which the resolver is for.
    pub(super) fn viewer_conflicted(&self, at: Viewer) -> bool {
        let tab = match at.repo() {
            None => self.active_tab(),
            Some(id) => self.tabs.iter().find(|tab| tab.repo.id() == id),
        };
        self.viewer(at)
            .zip(tab)
            .is_some_and(|(viewer, tab)| viewer.conflicted(&tab.conflict_files))
    }

    /// The resolver on the viewer's file. The Files tab stays as it is
    /// behind it, edits too; the window closes.
    pub(super) fn resolve_viewed(&mut self, at: Viewer) -> Task<Message> {
        // Resolved meanwhile: the button is about to go.
        if !self.viewer_conflicted(at) {
            return Task::none();
        }
        match at {
            Viewer::Window => self.leave_viewer(at, Leave::Resolve),
            Viewer::Files(..) => self.left_viewer(at, Leave::Resolve),
        }
    }

    /// `asked`: by the user, who is told when it is not possible.
    pub(super) fn start_edit(&mut self, at: Viewer, asked: bool) -> Task<Message> {
        let conflicted = self.viewer_conflicted(at);
        if conflicted && !asked {
            return Task::none();
        }
        if conflicted {
            self.flash(
                NoteKind::Info,
                "this file has conflicts: `resolve` ( r ) opens the resolver",
            );
            return self.replace_unavailable(at);
        }
        let tokens = self.tokens.clone();
        let Some(viewer) = self.viewer_mut(at) else {
            return Task::none();
        };
        match viewer.start_edit(&tokens, asked) {
            Ok(task) => {
                let task = task.map(at.wrap());
                Task::batch([task, self.base_due(at)])
            }
            Err(_) if !asked => Task::none(),
            Err(why) => {
                self.flash(NoteKind::Info, format!("can't edit: {why}"));
                self.replace_unavailable(at)
            }
        }
    }

    /// The editor did not open: a bar that ⌥⌘F opened only finds.
    fn replace_unavailable(&mut self, at: Viewer) -> Task<Message> {
        self.viewer_mut(at).map_or_else(Task::none, |viewer| {
            viewer.replace_unavailable().map(at.wrap())
        })
    }

    /// Reads the committed text of the viewer's file, if the editor needs a
    /// newer one to mark changes against.
    pub(super) fn base_due(&mut self, at: Viewer) -> Task<Message> {
        let tab = match at.repo() {
            None => self.active_tab(),
            Some(id) => self.tabs.iter().find(|tab| tab.repo.id() == id),
        };
        let Some((repo, snapshot)) = tab.and_then(|t| Some((t.repo.clone(), t.snapshot.clone()?)))
        else {
            return Task::none();
        };
        let Some(viewer) = self.viewer_mut(at) else {
            return Task::none();
        };
        let untracked =
            snapshot.status.entries.iter().any(
                |entry| matches!(entry, StatusEntry::Untracked { path } if path == viewer.path()),
            );
        viewer
            .base_due(repo, snapshot.status.head.oid.clone(), untracked)
            .map(at.wrap())
    }

    /// Writes the edit. Its undo step holds the file only: what is staged
    /// stays as it is.
    pub(super) fn save_edit(
        &mut self,
        at: Viewer,
        expected: Arc<str>,
        text: Arc<str>,
    ) -> Task<Message> {
        let Some(viewer) = self.viewer(at) else {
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
            Some(Record::new(scope).unless_ignored()),
            move |r| async move { r.save_file(&path, &expected, &text).await },
        )
    }

    /// The viewer opened by `request` is on screen (or right behind a
    /// dialog), not left for another file or tab.
    pub(super) fn shows_viewer(&self, id: RepoId, request: u64) -> bool {
        let is = |viewer: Option<&code_view::State>| viewer.is_some_and(|v| v.request() == request);
        let files = self
            .active_tab()
            .filter(|tab| tab.repo.id() == id && tab.files_in_front());
        is(self.code_dialog.as_ref()) || is(files.and_then(|tab| tab.files.viewer()))
    }

    /// The write of the viewer opened by `request` ended.
    pub(super) fn edit_saved(
        &mut self,
        id: RepoId,
        request: u64,
        result: Result<(), GfError>,
    ) -> Task<Message> {
        let shown = [Viewer::Window, Viewer::Files(id, request)]
            .into_iter()
            .find(|at| self.viewer(*at).is_some_and(|v| v.request() == request));
        if let Some(at) = shown {
            let next = self.viewer_mut(at).and_then(|viewer| viewer.saved(result));
            if let Some(leave) = next {
                return self.leave_viewer(at, leave);
            }
            // A tab behind the shown one is read again once it is.
            if matches!(at, Viewer::Files(..)) && self.files_viewer(id) != Some(at) {
                return Task::none();
            }
            // The editor was left meanwhile: what is shown is from before.
            let repo = self.viewer_repo(at);
            if let Some(viewer) = self.viewer_mut(at).filter(|viewer| !viewer.editing()) {
                return repo.map_or_else(Task::none, |repo| viewer.read_again(repo).map(at.wrap()));
            }
            // A click on `save` took the keys from the text.
            let typing = at == Viewer::Window || self.file_has_keys(id);
            return self
                .viewer(at)
                .filter(|viewer| typing && !viewer.find_is_open())
                .map_or_else(Task::none, |viewer| viewer.focus_editor().map(at.wrap()));
        }
        // Another tab is shown: it stays open where it is.
        if let Some(tab) = self.tab_mut(id)
            && let Some(viewer) = &mut tab.parked_viewer
            && viewer.request() == request
        {
            let _ = viewer.saved(result);
            if !viewer.unsaved() {
                tab.parked_viewer = None;
            }
        }
        Task::none()
    }

    /// Leaves the editor or the viewer, asking first when edits would be
    /// lost.
    pub(super) fn leave_viewer(&mut self, at: Viewer, leave: Leave) -> Task<Message> {
        let Some(viewer) = self.viewer_mut(at) else {
            return Task::none();
        };
        if !viewer.unsaved() {
            return self.left_viewer(at, leave);
        }
        if viewer.leave_once_saved(&leave) {
            return Task::none();
        }
        let file = format::repo_path(viewer.path());
        let body = vec![format!("Your edits to {file} are not saved.")];
        // To read the file again is to give them up.
        if leave == Leave::Reload {
            return self.confirm(Confirm::delete(
                "Discard edits",
                body,
                "Discard",
                Purpose::DiscardEdits(at, leave),
            ));
        }
        let mut discard = Opt::new("discard").line("Your edits are lost.", Tone::Hint);
        discard.dangerous = true;
        let save = Opt::new("save").key('s').line(
            "Saving writes the file to disk. It does not stage it.",
            Tone::Hint,
        );
        let purpose = Purpose::LeaveEdits {
            at,
            leave,
            save: true,
        };
        self.open_dialog(
            Dialog::confirm("Save changes", body, "save", purpose).actions(vec![save, discard], 0),
        )
    }

    /// The Files tab is closing with several files unsaved, the first one of
    /// which is `at`.
    pub(super) fn ask_close_files(&mut self, at: Viewer) -> Task<Message> {
        let Some(id) = at.repo() else {
            return Task::none();
        };
        let tab = self.tabs.iter().find(|tab| tab.repo.id() == id);
        let files = tab.map(|tab| tab.files.unsaved_files()).unwrap_or_default();
        let body = std::iter::once("Edits to these files are not saved:".to_owned())
            .chain(files)
            .collect();
        let mut discard = Opt::new("discard").line("Your edits are lost.", Tone::Hint);
        discard.dangerous = true;
        let save = Opt::new("save all").key('s').line(
            "Saving writes the files to disk. It does not stage them.",
            Tone::Hint,
        );
        let purpose = Purpose::LeaveEdits {
            at,
            leave: Leave::CloseFiles { save_rest: true },
            save: true,
        };
        self.open_dialog(
            Dialog::confirm("Save changes", body, "save all", purpose)
                .actions(vec![save, discard], 0),
        )
    }

    /// Saves, then leaves; a save that fails stays with the edits.
    pub(super) fn save_and_leave(&mut self, at: Viewer, leave: Leave) -> Task<Message> {
        let Some(viewer) = self.viewer_mut(at) else {
            return Task::none();
        };
        viewer.leave_after_save(leave);
        self.on_code_view(at, code_view::Message::Edit(EditMessage::Save))
    }

    /// [`Self::leave_viewer`], nothing left to ask.
    pub(super) fn left_viewer(&mut self, at: Viewer, leave: Leave) -> Task<Message> {
        let repo = self.viewer_repo(at);
        match leave {
            Leave::View | Leave::Reload => {
                // The Files tab's file may have changed on disk meanwhile.
                let changed = match at {
                    Viewer::Window => false,
                    Viewer::Files(id, _) => self.tab_mut(id).is_some_and(|t| t.files.take_stale()),
                };
                let Some(viewer) = self.viewer_mut(at) else {
                    return Task::none();
                };
                let task = viewer.stop_edit(repo, changed || leave == Leave::Reload);
                Task::batch([
                    task.map(at.wrap()),
                    iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::unfocus(),
                    ),
                ])
            }
            Leave::Close => {
                if let Viewer::Files(id, request) = at {
                    return self.remove_file_tab(id, request);
                }
                self.code_dialog = None;
                self.restore_focus()
            }
            Leave::CloseFiles { save_rest } => {
                let Viewer::Files(id, request) = at else {
                    return Task::none();
                };
                if save_rest {
                    let shown = self.remove_file_tab(id, request);
                    let tab = self.tab_mut(id);
                    let next = tab.and_then(|tab| tab.files.unsaved_tabs().first().copied());
                    if let Some(next) = next {
                        let switched = self.switch_file(id, next);
                        let at = Viewer::Files(id, next);
                        return Task::batch([shown, switched, self.save_and_leave(at, leave)]);
                    }
                    return Task::batch([shown, self.closed_files(id)]);
                }
                self.closed_files(id)
            }
            Leave::Resolve => {
                let Some(path) = self.viewer(at).map(|v| v.path().to_path_buf()) else {
                    return Task::none();
                };
                if at == Viewer::Window {
                    // Both would cover the resolver.
                    self.code_dialog = None;
                    self.find_in_files_open = false;
                }
                self.open_conflict(path)
            }
            Leave::FindInFiles(query) => {
                self.code_dialog = None;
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
        let field = self.pointer.field_at_key();
        let searching = field.is(viewer.place.find_field());
        let replacing = field.is(viewer.place.replace_field());
        if let Some(message) = viewer.find_bar_key(&k, searching, replacing) {
            return self.on_code_view(Viewer::Window, message);
        }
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
                    // In the text it was typed.
                    Some(nav)
                        if nav.key == Key::Enter
                            && viewer.find_is_open()
                            && (searching || field == Field::None) =>
                    {
                        self.on_code_view(Viewer::Window, Code::FindMove { back: nav.shift })
                    }
                    // Those the text has, it used already.
                    Some(nav) if field == Field::None => viewer
                        .scroll_key(nav.key, &self.tokens)
                        .map(Message::CodeDialog),
                    _ => Task::none(),
                };
            }
        };
        self.on_code_view(Viewer::Window, message)
    }

    /// Another tab is about to show: the viewer closes, or waits in its
    /// tab while it holds unsaved edits.
    pub(super) fn park_viewer(&mut self) {
        if let Some(viewer) = self.code_dialog.take()
            && viewer.unsaved()
            && let Some(tab) = self.active_tab_mut()
        {
            tab.parked_viewer = Some(viewer);
        }
    }

    /// The tab now shown gets its waiting viewer back.
    pub(super) fn unpark_viewer(&mut self) {
        if self.code_dialog.is_none()
            && let Some(viewer) = self
                .active_tab_mut()
                .and_then(|tab| tab.parked_viewer.take())
        {
            self.code_dialog = Some(viewer);
        }
    }

    /// The viewer is on screen again (a dialog or another tab was): its
    /// widgets start over, at the top and without the keys.
    pub(super) fn viewer_back(&self, at: Viewer) -> Task<Message> {
        self.viewer(at).map_or_else(Task::none, |viewer| {
            Task::batch([viewer.restore_scroll(), viewer.focus_field()]).map(at.wrap())
        })
    }

    /// The files with unsaved edits in tab `i`, the viewer's window over it
    /// included.
    pub(super) fn unsaved_files_of(&self, i: usize) -> Vec<String> {
        let window = self
            .code_dialog
            .iter()
            .filter(|viewer| i == self.active && viewer.unsaved())
            .map(|viewer| format::repo_path(viewer.path()));
        let tab = self.tabs.get(i).map(RepoTab::unsaved_files);
        window.chain(tab.into_iter().flatten()).collect()
    }

    /// Edits that closing gf would lose, one line each.
    pub(super) fn unsaved_edits(&self) -> Vec<String> {
        let of = |(i, tab): (usize, &RepoTab)| {
            let name = tab.name();
            let files = self.unsaved_files_of(i).into_iter();
            files
                .map(|file| format!("{name}: unsaved edits to {file}"))
                .collect::<Vec<_>>()
        };
        let roles = self.settings_page.roles.unsaved();
        let roles = roles.map(|name| format!("Settings: unsaved edits to the role {name}"));
        let files = self.tabs.iter().enumerate().flat_map(of);
        files.chain(roles).collect()
    }
}
