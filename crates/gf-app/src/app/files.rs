//! The Files tab: opens and closes it, reads its list and the picked file,
//! and routes the keys of that file's viewer. What the viewer does itself
//! is in `edit_file`, shared with the viewer's own window.

use std::path::{Component, Path, PathBuf};

use gf_core::model::{ChangeKind, RepoId, StatusEntry};
use gf_git::FileVersion;
use iced::Task;

use super::edit_file::Viewer;
use super::find_in_files::disk_version;
use super::focus::KeyInput;
use super::ops::Record;
use super::{App, Message, OpKind, Shortcut};
use crate::feature::Feature;
use crate::features::code_view::{self, EditMessage, Leave, Message as Code, Place, Reveal};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::{DiffSource, Role};
use crate::features::files::{Message as Files, NAME_ID, Output};
use crate::nav::{Key, Pane};
use crate::repo_tab::Touched;
use crate::widgets::format;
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
    /// the keys. `version`: as in [`Self::show_file`].
    pub(super) fn show_in_files(
        &mut self,
        path: PathBuf,
        version: Option<FileVersion>,
        reveal: Option<Reveal>,
    ) -> Task<Message> {
        let Some(id) = self.files_to_front(Pane::File) else {
            return Task::none();
        };
        let list = self.active_tab().map_or_else(Task::none, |tab| {
            tab.files
                .restore_scroll()
                .map(move |m| Message::Files(id, m))
        });
        let file = self.show_file(id, path, version, reveal, false);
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
            tab.files.reveal_tab(),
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
        // The editor would show, and save, the marks of a conflict.
        let conflicts = &tab.conflict_files;
        let editor = tab.files.viewer_mut().map_or_else(Task::none, |v| {
            if conflicts.iter().any(|file| file == v.path()) {
                v.close_unedited()
            } else if v.editing() {
                Task::none()
            } else {
                // Its conflict is resolved, say.
                v.edit_soon()
            }
        });
        let follows = tab.files.viewer().is_some_and(|v| v.follows_disk());
        let file = if follows && tab.files.take_stale() {
            let repo = tab.repo.clone();
            let viewer = tab.files.viewer_mut();
            viewer.map_or_else(Task::none, |v| v.reload(repo))
        } else {
            Task::none()
        };
        let list = list.map(move |m| Message::Files(id, m));
        let Some(at) = self.files_viewer(id) else {
            return list;
        };
        Task::batch([list, Task::batch([editor, file]).map(at.wrap())])
    }

    /// `×` of the Files tab: asks first when edits would be lost.
    pub(super) fn close_files(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let id = tab.repo.id();
        let unsaved = tab.files.unsaved_tabs();
        let Some(&first) = unsaved.first() else {
            return self.closed_files(id);
        };
        // The file in question is on screen while it is asked about.
        self.files_to_front(Pane::File);
        let shown = self.switch_file(id, first);
        let at = Viewer::Files(id, first);
        let asked = if unsaved.len() == 1 {
            self.leave_viewer(at, Leave::CloseFiles { save_rest: false })
        } else {
            self.ask_close_files(at)
        };
        Task::batch([shown, asked])
    }

    /// `×` of a file's tab.
    fn close_file_tab(&mut self, id: RepoId, request: u64) -> Task<Message> {
        let at = Viewer::Files(id, request);
        if !self.viewer(at).is_some_and(code_view::State::unsaved) {
            return self.remove_file_tab(id, request);
        }
        let shown = self.switch_file(id, request);
        Task::batch([shown, self.leave_viewer(at, Leave::Close)])
    }

    /// Closes the tabs of the `paths` that an undo or redo took off the
    /// disk. Ones with unsaved edits stay: they are nowhere else.
    pub(super) fn close_gone_files(&mut self, id: RepoId, paths: &[PathBuf]) -> Task<Message> {
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let root = tab.repo.cwd();
        let gone: Vec<u64> = paths
            .iter()
            .filter(|path| root.join(path).symlink_metadata().is_err())
            .filter_map(|path| tab.files.find_tab(path, None))
            .filter(|&request| {
                let viewer = tab.files.viewer_of(request);
                viewer.is_some_and(|v| !v.unsaved())
            })
            .collect();
        let closed: Vec<_> = gone
            .into_iter()
            .map(|request| self.remove_file_tab(id, request))
            .collect();
        Task::batch(closed)
    }

    /// Takes a file's tab away, nothing left to ask.
    pub(super) fn remove_file_tab(&mut self, id: RepoId, request: u64) -> Task<Message> {
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let was_shown = tab.files.viewer().is_some_and(|v| v.request() == request);
        match tab.files.remove(request) {
            // The list has moved on to it already, the screen has not.
            Some(next) => {
                let shown = self.show_open_file(id, next, true);
                Task::batch([shown, self.reveal_file_tab(id)])
            }
            None => {
                let in_front = self
                    .active_tab()
                    .is_some_and(|tab| tab.repo.id() == id && tab.files_in_front());
                if was_shown && in_front {
                    self.focus_pane(Pane::Tree);
                }
                Task::none()
            }
        }
    }

    /// Puts an open file on the right, its tab scrolled into view.
    pub(super) fn switch_file(&mut self, id: RepoId, request: u64) -> Task<Message> {
        let stays = self.files_viewer(id) == Some(Viewer::Files(id, request));
        let shown = self.show_open_file(id, request, !stays);
        Task::batch([shown, self.reveal_file_tab(id)])
    }

    /// Scrolls the strip to the shown file's tab.
    fn reveal_file_tab(&mut self, id: RepoId) -> Task<Message> {
        self.tab_mut(id)
            .map_or_else(Task::none, |tab| tab.files.reveal_tab())
    }

    /// [`Self::switch_file`] with the strip left where it is: its own tab
    /// was picked, and it must not move from under the pointer.
    /// `came`: another file was on screen, so this one is checked anew.
    fn show_open_file(&mut self, id: RepoId, request: u64, came: bool) -> Task<Message> {
        let at = Viewer::Files(id, request);
        let tokens = self.tokens.clone();
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        tab.files.activate(request);
        let repo = tab.repo.clone();
        let Some(viewer) = tab.files.viewer_mut() else {
            return Task::none();
        };
        let (task, blame) = if !came {
            (viewer.restore_scroll(), false)
        } else {
            viewer.come_back(repo)
        };
        let listed = tab.files.reveal_selected(&tokens);
        let blame = blame
            .then(|| self.viewer(at).zip(self.viewer_repo(at)))
            .flatten()
            .map_or_else(Task::none, |(viewer, repo)| viewer.load_blame(repo));
        let base = self.base_due(at);
        let due = self.files_due(id);
        let keys = self
            .viewer(at)
            .filter(|_| self.pane() == Pane::File)
            .map_or_else(Task::none, |viewer| viewer.focus_wanted_editor());
        Task::batch([
            listed.map(move |m| Message::Files(id, m)),
            Task::batch([task, blame, keys]).map(at.wrap()),
            due,
            base,
        ])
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
            Files::Viewer(m) => return self.on_file_viewer(id, m),
            // For a tab that is behind now: read again once it is shown.
            Files::Of(request, m) => {
                // Asked for once only, so it is taken also behind another.
                if matches!(m, Code::BaseLoaded(..)) {
                    return self.on_code_view(Viewer::Files(id, request), m);
                }
                if self.files_viewer(id) != Some(Viewer::Files(id, request)) {
                    return Task::none();
                }
                return self.on_file_viewer(id, m);
            }
            Files::Select(_)
            | Files::Preview(_)
            | Files::ToggleFolder(_)
            | Files::FocusFolder(_) => {
                self.focus_pane(Pane::Tree);
            }
            Files::Show(_) => self.focus_pane(Pane::File),
            Files::FolderMenu(..) | Files::NameCancel => self.focus_pane(Pane::Tree),
            Files::FileMenu(path) => {
                let show = self.on_files(id, Files::Preview(path.clone()));
                let shown = |tab: &crate::repo_tab::RepoTab| tab.files.selected() == Some(&*path);
                if !self.tab_mut(id).is_some_and(|tab| shown(tab)) {
                    return show;
                }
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
            Some(Output::Show { path, preview }) => self.show_file(id, path, None, None, preview),
            Some(Output::Expand) => self.files_due(id),
            Some(Output::SwitchTo(request)) => {
                let stays = self.files_viewer(id) == Some(Viewer::Files(id, request));
                self.show_open_file(id, request, !stays)
            }
            Some(Output::CloseTab(request)) => self.close_file_tab(id, request),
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
            Some(Output::Name { folder, is_folder }) => self.name_new(id, folder, is_folder),
            Some(Output::Create { path, is_folder }) => self.create_named(id, path, is_folder),
        }
    }

    /// The box for a new file's or folder's name, in `folder`.
    fn name_new(&mut self, id: RepoId, folder: PathBuf, is_folder: bool) -> Task<Message> {
        let tokens = self.tokens.clone();
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        if tab.repo.handle().is_bare() {
            self.flash(NoteKind::Info, "a bare repository has no files to edit");
            return Task::none();
        }
        let named = tab.files.name_in(folder, is_folder, &tokens);
        self.focus_pane(Pane::Tree);
        Task::batch([
            named.map(move |m| Message::Files(id, m)),
            self.files_due(id),
        ])
    }

    /// Makes what was named, or says under the box why it cannot be.
    fn create_named(&mut self, id: RepoId, path: PathBuf, is_folder: bool) -> Task<Message> {
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        if let Some(why) = check_new_path(tab.repo.cwd(), &path) {
            if let Some(naming) = tab.files.naming_mut() {
                naming.error = Some(why);
            }
            return iced::widget::operation::focus(crate::features::files::NAME_ID);
        }
        tab.files.stop_naming();
        let shown = format::repo_path(&path);
        if is_folder {
            // Git does not track a folder: there is nothing to undo.
            return self.op_recorded(
                format!("create folder {shown}"),
                OpKind::CreateFolder(path.clone()),
                None,
                move |r| async move { r.create_folder(&path).await },
            );
        }
        let record = Record::new(crate::undo::files(vec![path.clone()])).unless_ignored();
        self.op_recorded(
            format!("create {shown}"),
            OpKind::CreateFile(path.clone()),
            Some(record),
            move |r| async move { r.create_file(&path).await },
        )
    }

    /// The folder asked for is there: listed, with the keys on it.
    pub(super) fn folder_created(&mut self, id: RepoId, path: &Path) -> Task<Message> {
        let Some(tab) = self.tab_mut(id).filter(|tab| tab.files.open) else {
            return Task::none();
        };
        tab.files.created(path);
        tab.files.focus_folder(path);
        self.files_due(id)
    }

    /// The file asked for is there: it is
    /// opened to be written, unless another repository is in front by now.
    pub(super) fn file_created(&mut self, id: RepoId, path: PathBuf) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let Some(tab) = self.tab_mut(id).filter(|tab| tab.files.open) else {
            return Task::none();
        };
        tab.files.created(&path);
        if !active {
            return Task::none();
        }
        let shown = self.show_in_files(path, None, None);
        if let Some(viewer) = self.tab_mut(id).and_then(|tab| tab.files.viewer_mut()) {
            viewer.edit_on_load();
        }
        shown
    }

    /// A message of the shown file.
    fn on_file_viewer(&mut self, id: RepoId, m: Code) -> Task<Message> {
        let Some(at) = self.files_viewer(id) else {
            return Task::none();
        };
        // What the pointer or the text did there: it has the keys, and a
        // preview acted on is kept.
        if matches!(
            m,
            Code::Pressed(..)
                | Code::StartEdit
                | Code::ShowCurrent
                | Code::FindOpen
                | Code::Edit(EditMessage::Act(_) | EditMessage::Mouse(_) | EditMessage::Save)
        ) {
            self.focus_pane(Pane::File);
            let scrolled = matches!(
                m,
                Code::Edit(EditMessage::Act(
                    iced::widget::text_editor::Action::Scroll { .. }
                ))
            );
            if let (Viewer::Files(_, request), false) = (at, scrolled)
                && let Some(tab) = self.tab_mut(id)
            {
                tab.files.pin(request);
            }
        }
        self.on_code_view(at, m)
    }

    /// [`Self::show_in_files`] for the file whose changes are shown, at the
    /// change in view.
    pub(super) fn show_changed_in_files(&mut self, path: PathBuf) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let worktree = tab.snapshot.iter().flat_map(|snap| &snap.status.entries);
        let worktree =
            worktree
                .filter(|entry| *entry.path() == path)
                .find_map(|entry| match entry {
                    StatusEntry::Changed { worktree, .. } => Some(*worktree),
                    _ => None,
                });
        // Its staged changes are still there to look at.
        if worktree == Some(ChangeKind::Deleted) {
            self.flash(NoteKind::Info, "this file is deleted from the disk");
            return Task::none();
        }
        let diff = tab.diff(Role::Local);
        // Lines of the staged file are elsewhere once it is changed again.
        let moved = matches!(diff.source(), Some(DiffSource::Staged(_)))
            && worktree.is_some_and(|kind| kind != ChangeKind::Unmodified);
        let reveal = (!moved)
            .then(|| self.change_in_view(Role::Local, &path))
            .flatten();
        self.show_in_files(path, None, reveal)
    }

    /// Where the diff of `path` is scrolled to, while that is the one shown.
    fn change_in_view(&self, role: Role, path: &Path) -> Option<Reveal> {
        let diff = self.active_tab()?.diff(role);
        let shown = diff.current_path().is_some_and(|shown| shown == path);
        let line = shown.then(|| diff.line_in_view(&self.tokens)).flatten()?;
        Some(Reveal {
            line,
            column: 1,
            find: None,
        })
    }

    /// `view file` in a file's menu: that version of it in the Files tab,
    /// at the change in view.
    pub(super) fn view_in_files(
        &mut self,
        role: Role,
        path: PathBuf,
        version: FileVersion,
    ) -> Task<Message> {
        if version == FileVersion::WorkTree {
            return self.show_changed_in_files(path);
        }
        let reveal = self.change_in_view(role, &path);
        self.show_in_files(path, Some(version), reveal)
    }

    /// From another version of the shown file to the one there is now.
    pub(super) fn show_current(&mut self, id: RepoId) -> Task<Message> {
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let Some(path) = tab.files.viewer().map(|v| v.path().to_path_buf()) else {
            return Task::none();
        };
        if tab.files.lists(&path) == Some(false) {
            self.flash(NoteKind::Info, "this file is not in the working tree now");
            return Task::none();
        }
        self.show_file(id, path, None, None, false)
    }

    /// Shows `path` on the right, at `reveal`: the file as it is now, or
    /// another `version` to read. A file already open goes on in its tab,
    /// with its edits. `preview`: only to look at.
    pub(super) fn show_file(
        &mut self,
        id: RepoId,
        path: PathBuf,
        version: Option<FileVersion>,
        reveal: Option<Reveal>,
        preview: bool,
    ) -> Task<Message> {
        let request = self.code_dialog_request.wrapping_add(1);
        let tokens = self.tokens.clone();
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let open = tab.files.find_tab(&path, version.as_ref());
        if let Some(old) = open {
            if !preview {
                tab.files.pin(old);
            }
            let editing = tab
                .files
                .viewer_of(old)
                .is_some_and(code_view::State::editing);
            // One only read is read again, to go to the line.
            if reveal.is_none() || editing {
                let shown = self.switch_file(id, old);
                let at = Viewer::Files(id, old);
                let Some((reveal, viewer)) = reveal.zip(self.viewer_mut(at)) else {
                    return shown;
                };
                return shown.chain(viewer.reveal_in_edit(reveal, &tokens).map(at.wrap()));
            }
        }
        let other_version = version.is_some();
        let version = version.unwrap_or_else(|| disk_version(&tab.repo));
        let (mut viewer, load) =
            code_view::State::open(request, tab.repo.clone(), path, version, None);
        viewer.place = Place::Tab;
        viewer.other_version = other_version;
        if let Some(reveal) = reveal {
            viewer.reveal_on_load(reveal);
        }
        match open {
            Some(old) => tab.files.replace(old, viewer),
            None => tab.files.add(viewer, preview),
        }
        let revealed = tab.files.reveal_tab();
        self.code_dialog_request = request;
        Task::batch([revealed, load.map(Viewer::Files(id, request).wrap())])
    }

    /// Find in Files, for the text selected in the shown file.
    fn find_from_files(&mut self) -> Task<Message> {
        let query = self
            .active_tab()
            .filter(|_| self.focus == Pane::File)
            .and_then(|tab| tab.files.viewer()?.selected_line());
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
        let id = tab.repo.id();
        // Esc in the box for a new name gives it up; one that ends what the
        // input method composes is its own.
        if field.is(NAME_ID) && k.shortcut == Some(Shortcut::Escape) {
            if self.composing {
                return Some(Task::none());
            }
            return Some(self.on_files(id, Files::NameCancel));
        }
        if k.shortcut == Some(Shortcut::FindInFiles) {
            return Some(self.find_from_files());
        }
        // The keys of the split shells, which do not have the keys here.
        if let Some(Shortcut::PaneTerminal { back }) = k.shortcut {
            let next = tab.files.neighbor(back);
            return Some(next.map_or_else(Task::none, |next| self.switch_file(id, next)));
        }
        let Some(viewer) = tab.files.viewer() else {
            // There is no file to search in yet: find one.
            return (k.shortcut == Some(Shortcut::FindInFile)).then(|| self.find_from_files());
        };
        let at = Viewer::Files(id, viewer.request());
        let writing = field.is(viewer.place.editor());
        let searching = field.is(viewer.place.find_field());
        let replacing = field.is(viewer.place.replace_field());
        let free = *field == Field::None;
        let ours = writing || searching || replacing || (free && self.pane() == Pane::File);
        let (editing, find_open) = (viewer.editing(), viewer.find_is_open());
        if let Some(message) = viewer.find_bar_key(k, searching, replacing) {
            self.typing = false;
            return Some(self.update(at.wrap()(message)));
        }
        let action = match k.shortcut {
            Some(Shortcut::FindInFile) if viewer.has_text() => Code::FindOpen,
            // A picture has no text to search: find another file.
            Some(Shortcut::FindInFile) => return Some(self.find_from_files()),
            Some(Shortcut::Save) if editing && (ours || free) => Code::Edit(EditMessage::Save),
            _ if !ours => return None,
            // The input method's own Esc.
            Some(Shortcut::Escape) if self.composing => return Some(Task::none()),
            Some(Shortcut::Escape) if find_open => Code::FindClose,
            // The edits stay, as they do when another file is picked.
            Some(Shortcut::Escape) => {
                self.focus_pane(Pane::Tree);
                return Some(iced::advanced::widget::operate(
                    iced::advanced::widget::operation::focusable::unfocus(),
                ));
            }
            Some(Shortcut::FindMatch { back }) if find_open => Code::FindMove { back },
            // Outside the text, with nothing to undo in it, they are gf's.
            Some(Shortcut::Undo) if writing || ((free || replacing) && viewer.can_step(false)) => {
                Code::Edit(EditMessage::Undo)
            }
            Some(Shortcut::Redo) if writing || ((free || replacing) && viewer.can_step(true)) => {
                Code::Edit(EditMessage::Redo)
            }
            // ⌘⏎ is a habit of other editors: it must not commit from here.
            Some(Shortcut::Commit) if writing || searching => return Some(Task::none()),
            Some(Shortcut::Copy) if free => Code::Copy,
            Some(Shortcut::SelectAll) if free => Code::SelectAll,
            _ => {
                let nav = k.nav.filter(|_| free || searching)?;
                match nav.key {
                    Key::Enter if find_open => Code::FindMove { back: nav.shift },
                    _ if searching => return None,
                    Key::Enter | Key::Char('e') => Code::StartEdit,
                    Key::Char('r') if self.viewer_conflicted(at) => Code::Resolve,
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

/// What is wrong with a new file's or folder's path under `root`.
fn check_new_path(root: &Path, path: &Path) -> Option<String> {
    let mut parts = path.components();
    if !parts.clone().all(|p| matches!(p, Component::Normal(_))) {
        Some("a name inside the repository is required".into())
    } else if parts.any(|p| p.as_os_str().eq_ignore_ascii_case(".git")) {
        Some("`.git` belongs to Git".into())
    } else if root.join(path).symlink_metadata().is_ok() {
        Some(format!("{} already exists", format::repo_path(path)))
    } else {
        None
    }
}
