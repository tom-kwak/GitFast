//! Keyboard focus: which panel the arrow keys drive, and how one key press
//! is routed between an open menu, a dialog, a text field and the panels.
//!
//! - A text field with focus keeps its keys (the prompt also gets ↑/↓
//!   history and ⇥ completion). Esc leaves it.
//! - Otherwise keys go to the active [`Pane`]; what it does not use, the
//!   app uses: ←/→ (and Enter) move between panels, ⇥ cycles them, `/`
//!   goes to the prompt, `?` shows the help.
//! - Clicking a panel makes it active. The shell is one too: clicked (or
//!   opened) last, it has the keys and the accent border, until a press
//!   lands anywhere else.

use iced::widget::{container, mouse_area, operation, space};
use iced::{Element, Task};

use super::edit_file::Viewer;
use super::{App, Message, Shortcut, dialogs::Purpose};
use crate::features::context_menu;
use crate::features::diff_view::Role;
use crate::features::history::{self, search};
use crate::features::prompt::PROMPT_ID;
use crate::features::prompt::parse::PromptCommand;
use crate::features::sidebar::REFS_FILTER_ID;
use crate::features::{
    change_requests, code_view, conflict_view, dialog::Dialog, find_in_files, new_session,
    rebase_editor, repo_picker, tab_list,
};
use crate::nav::{Key, Moved, Nav, Pane};
use crate::repo_tab::RepoTab;
use crate::theme::Tokens;
use crate::widgets::file_search::Toggle;
use crate::widgets::pointer::Field;

/// The frontmost window below the menu layer.
pub(super) enum Modal<'a> {
    Dialog(&'a Dialog<Purpose>),
    Code(&'a code_view::State),
    Settings,
    NewSession(&'a new_session::State),
    Picker(&'a repo_picker::State),
    Switcher(usize),
    FindInFiles(&'a find_in_files::State),
    Rebase(&'a rebase_editor::State),
    Conflict(&'a RepoTab, &'a conflict_view::State),
}

/// One key press, as each possible receiver reads it.
#[derive(Debug, Clone)]
pub struct KeyInput {
    pub shortcut: Option<Shortcut>,
    pub menu: Option<context_menu::Key>,
    pub nav: Option<Nav>,
    /// ⌘ and a key: the movable shortcuts are looked up by it (see
    /// [`crate::keymap`]), and Settings → Keyboard takes it as a new key.
    pub chord: Option<crate::keymap::Chord>,
}

/// Keys a focused text field handles itself (copy, select all).
fn text_edit(s: Shortcut) -> bool {
    matches!(s, Shortcut::Copy | Shortcut::SelectAll)
}

/// Shortcuts that only make sense inside the prompt.
fn prompt_only(s: Shortcut) -> bool {
    matches!(
        s,
        Shortcut::HistoryPrev | Shortcut::HistoryNext | Shortcut::Complete
    )
}

/// Shortcuts not run from a text field: its own editing (⌘Z there is about
/// its text, not the repository) and the prompt's.
fn field_keeps(s: Shortcut) -> bool {
    text_edit(s) || prompt_only(s) || matches!(s, Shortcut::Undo | Shortcut::Redo)
}

impl App {
    /// The keys while the conflicted files are dropped down.
    fn conflict_files_key(&mut self, k: &KeyInput) -> Task<Message> {
        use crate::features::conflict_view::Message as Conflict;
        let Some((tab, conflict)) = self.active_conflict() else {
            return Task::none();
        };
        let files = &tab.conflict_files;
        let shown = files.binary_search(&conflict.path).ok();
        let at = conflict.pointed_file().or(shown);
        let last = files.len().saturating_sub(1);
        let point = |index: usize| Some(Conflict::PointFile(index.min(last)));
        let message = match k.nav.map(|nav| nav.key) {
            _ if k.shortcut == Some(Shortcut::Escape) => Some(Conflict::ShowFiles(false)),
            Some(Key::Char('f')) => Some(Conflict::ShowFiles(false)),
            Some(Key::Down) => point(at.map_or(0, |at| at + 1)),
            Some(Key::Up) => point(at.map_or(last, |at| at.saturating_sub(1))),
            Some(Key::Home) => point(0),
            Some(Key::End) => point(last),
            Some(Key::Enter) => at
                .filter(|at| Some(*at) != shown)
                .map_or(Some(Conflict::ShowFiles(false)), |at| {
                    files.get(at).cloned().map(Conflict::OpenFile)
                }),
            _ => None,
        };
        message.map_or_else(Task::none, |message| self.on_conflict_message(message))
    }

    /// A confirmation sits above the window that asked for it.
    pub(super) fn modal(&self) -> Option<Modal<'_>> {
        if let Some(dialog) = &self.dialog {
            Some(Modal::Dialog(dialog))
        } else if let Some(code) = &self.code_dialog {
            Some(Modal::Code(code))
        } else if self.settings_open {
            Some(Modal::Settings)
        } else if let Some(window) = &self.new_session {
            Some(Modal::NewSession(window))
        } else if let Some(picker) = &self.picker {
            Some(Modal::Picker(picker))
        } else if let Some(selected) = self.switcher {
            Some(Modal::Switcher(selected))
        } else if let Some(tab) = self.active_tab().filter(|_| self.find_in_files_open) {
            Some(Modal::FindInFiles(&tab.find_in_files))
        } else if let Some(rebase) = self.rebase_editor() {
            Some(Modal::Rebase(rebase))
        } else {
            self.active_conflict()
                .map(|(tab, conflict)| Modal::Conflict(tab, conflict))
        }
    }

    fn active_conflict(&self) -> Option<(&RepoTab, &conflict_view::State)> {
        let tab = self
            .active_tab()
            .filter(|tab| tab.git_view() == Some(Role::Local))?;
        Some((tab, tab.conflict.as_ref()?))
    }

    /// Panels on screen, left to right.
    pub(super) fn panes(&self) -> Vec<Pane> {
        let Some(tab) = self.active_tab() else {
            return Vec::new();
        };
        if self.active_conflict().is_some() {
            return vec![Pane::Diff];
        }
        let mut panes = Vec::new();
        if self.state.layout.show_refs {
            panes.push(Pane::Sidebar);
        }
        let Some(role) = tab.git_view() else {
            if tab.files_in_front() {
                panes.extend([Pane::Tree, Pane::File]);
            }
            return panes;
        };
        match role {
            Role::Commit => {
                if !tab.has_history_details() {
                    panes.push(Pane::History);
                    return panes;
                }
                if self.state.layout.show_history {
                    panes.push(Pane::History);
                }
                panes.push(Pane::Files);
            }
            Role::Local => panes.push(Pane::Changes),
            Role::Request => {
                panes.push(Pane::Requests);
                if !tab.requests.in_files() {
                    if tab.requests.has_picked() {
                        panes.push(Pane::Request);
                    }
                    return panes;
                }
                panes.push(Pane::Files);
            }
        }
        panes.push(Pane::Diff);
        panes
    }

    /// The active panel; falls back to the list of the current mode when
    /// the remembered one is not on screen.
    pub(super) fn pane(&self) -> Pane {
        let panes = self.panes();
        if panes.contains(&self.focus) {
            return self.focus;
        }
        if let Some(first) = panes.iter().find(|p| **p != Pane::Sidebar) {
            return *first;
        }
        panes.first().copied().unwrap_or(Pane::History)
    }

    pub(super) fn focus_pane(&mut self, pane: Pane) {
        self.focus = pane;
        self.typing = false;
        self.terminal_focused = false;
    }

    /// Shell input is available only when the window covering it has closed.
    pub(super) fn terminal_accepts_input(&self) -> bool {
        self.modal().is_none()
            && self.menu.is_none()
            && self.tab_list.is_none()
            && self.undo_list.is_none()
            && self.tree_menu.is_none()
    }

    /// The shell has the keyboard: it was clicked (or opened) last, is on
    /// screen and nothing covers it.
    pub(super) fn terminal_has_focus(&self) -> bool {
        self.terminal_focused
            && self.active_tab().is_some_and(|tab| tab.terminal.visible())
            && self.terminal_accepts_input()
    }

    /// History's search is on screen. It stays open behind another view of
    /// the main area, where it must not take keys.
    pub(super) fn history_search_shown(&self) -> bool {
        self.active_tab()
            .is_some_and(|tab| tab.history.search_is_open())
            && self.panes().contains(&Pane::History)
    }

    /// The search is on screen and nothing else has the keyboard: a window
    /// over it, the shell, the prompt or another panel.
    pub(super) fn history_search_can_type(&self) -> bool {
        self.history_search_shown()
            && self.pane() == Pane::History
            && self.terminal_accepts_input()
            && !self.terminal_has_focus()
            && !self.typing
    }

    /// The search field, if it may have the keyboard and lost it. (Focusing
    /// a field that has it would move its cursor to the end.)
    fn keep_history_search_focus(&self) -> Task<Message> {
        if !self.history_search_can_type() {
            return Task::none();
        }
        operation::is_focused(search::INPUT_ID).then(|focused| {
            if focused {
                Task::none()
            } else {
                operation::focus(search::INPUT_ID)
            }
        })
    }

    /// The panel with the accent border: none while the shell has the
    /// keyboard.
    pub(super) fn framed_pane(&self) -> Option<Pane> {
        if self.terminal_has_focus() {
            return None;
        }
        let pane = self.pane();
        self.panes().contains(&pane).then_some(pane)
    }

    /// After a dialog, menu or command: back to the prompt only if the user
    /// was typing there.
    pub(super) fn restore_focus(&self) -> Task<Message> {
        match self.modal() {
            Some(Modal::Settings | Modal::Dialog(_) | Modal::NewSession(_)) => return Task::none(),
            Some(Modal::Code(_)) => return self.viewer_back(Viewer::Window),
            Some(Modal::Picker(_)) => return operation::focus(repo_picker::FILTER_ID),
            Some(Modal::FindInFiles(_)) => return operation::focus(find_in_files::INPUT_ID),
            _ => {}
        }
        if self.terminal_has_focus()
            && let Some(tab) = self.active_tab()
        {
            return tab.terminal.restore_focus();
        }
        if self.tab_list.is_some() {
            return operation::focus(tab_list::FILTER_ID);
        }
        if self.typing {
            return operation::focus(PROMPT_ID);
        }
        if self.history_search_can_type() {
            return operation::focus(search::INPUT_ID);
        }
        Task::none()
    }

    /// The `gf ❯` prompt is visible while typing or alongside the command log.
    pub(super) fn shows_prompt(&self) -> bool {
        self.typing || self.state.layout.show_command_log
    }

    /// Puts the active tab's shell panel away. The keys go back to the
    /// panel that had them before, not to the (hidden) prompt.
    pub(super) fn hide_terminal(&mut self) -> Task<Message> {
        if let Some(tab) = self.active_tab_mut() {
            tab.terminal.hide();
        }
        self.typing = false;
        self.terminal_focused = false;
        self.restore_focus()
    }

    pub(super) fn focus_prompt(&mut self) -> Task<Message> {
        if let Some(tab) = self.active_tab_mut() {
            tab.terminal.hide();
        }
        self.typing = true;
        self.terminal_focused = false;
        operation::focus(PROMPT_ID)
    }

    pub(super) fn on_key_input(&mut self, mut k: KeyInput) -> Task<Message> {
        fn run(app: &mut App, s: Option<Shortcut>) -> Task<Message> {
            s.map_or_else(Task::none, |s| app.on_shortcut(s))
        }
        // A key that does something else: the click in a file right before
        // it must not take the keys from that. A letter still follows it.
        if k.shortcut.is_some() || k.nav.is_some_and(|nav| nav.key == Key::Tab) {
            let files = self
                .active_tab()
                .and_then(|tab| self.files_viewer(tab.repo.id()));
            for at in [Some(Viewer::Window), files].into_iter().flatten() {
                if let Some(viewer) = self.viewer_mut(at) {
                    viewer.cancel_click();
                }
            }
        }
        // ⌘⏎ in a request's box sends what is written there (the box does
        // that itself); it must not commit too.
        if k.shortcut == Some(Shortcut::Commit) {
            let field = self.pointer.field_at_key();
            if change_requests::BOXES.iter().any(|id| field.is(id)) {
                k.shortcut = None;
            }
        }
        if let Some(task) = self.terminal_find_key(&k) {
            return task;
        }
        // The shell's find bar leaves the same shortcuts to gf as the shell:
        // the terminal's own and Find in Files, which works from anywhere.
        if let Field::Named(id) = self.pointer.field_at_key()
            && self.active_tab().is_some_and(|tab| {
                tab.terminal.shows_widget(&id) || tab.terminal.find_field(&id).is_some()
            })
            && self.terminal_accepts_input()
        {
            return run(
                self,
                k.shortcut.filter(|s| {
                    matches!(
                        s,
                        Shortcut::ToggleTerminal
                            | Shortcut::MoveTerminal
                            | Shortcut::NewTerminal
                            | Shortcut::CycleTerminal { .. }
                            | Shortcut::SplitTerminal
                            | Shortcut::PaneTerminal { .. }
                            | Shortcut::FindInFiles
                    )
                }),
            );
        }
        if let Some(open) = self.menu.as_ref().and_then(context_menu::State::bar)
            && let Some(back) = k.nav.and_then(|nav| match nav.key {
                Key::Left => Some(true),
                Key::Right => Some(false),
                _ => None,
            })
        {
            return self.step_bar_menu(open, back);
        }
        if let Some(menu) = self.menu.as_mut() {
            return match k.menu {
                Some(key) => {
                    let outcome = menu.key(key);
                    self.on_menu_outcome(outcome)
                }
                None => run(self, k.shortcut),
            };
        }
        let modal = self.modal();
        if let Some(Modal::Code(viewer)) = modal {
            use crate::features::code_view::{Leave, Message as Code};
            // ⌘⇧F: the selected text (one line of it) in every file.
            if k.shortcut == Some(Shortcut::FindInFiles) {
                let query = viewer.selected_line();
                return self.leave_viewer(Viewer::Window, Leave::FindInFiles(query));
            }
            if viewer.editing() {
                return self.edit_key(k);
            }
            let field = self.pointer.field_at_key();
            let searching = field.is(viewer.place.find_field());
            let replacing = field.is(viewer.place.replace_field());
            if let Some(message) = viewer.find_bar_key(&k, searching, replacing) {
                return self.on_code_view(Viewer::Window, message);
            }
            let action = match k.shortcut {
                Some(Shortcut::FindInFile) => Some(Code::FindOpen),
                Some(Shortcut::BlameInViewer) => Some(Code::ToggleBlame),
                Some(Shortcut::Escape) if viewer.find_is_open() => Some(Code::FindClose),
                Some(Shortcut::Escape) => Some(Code::Close),
                Some(Shortcut::FindMatch { back }) if viewer.find_is_open() => {
                    Some(Code::FindMove { back })
                }
                Some(Shortcut::Copy) => Some(Code::Copy),
                Some(Shortcut::SelectAll) => Some(Code::SelectAll),
                _ => None,
            };
            if let Some(action) = action {
                return self.on_code_view(Viewer::Window, action);
            }
            if let Some(nav) = k.nav
                && nav.key == Key::Enter
                && viewer.find_is_open()
            {
                return self.on_code_view(Viewer::Window, Code::FindMove { back: nav.shift });
            }
            if self.pointer.field_at_key().is(viewer.place.find_field()) {
                return Task::none();
            }
            if k.nav.is_some_and(|nav| nav.key == Key::Char('e')) {
                return self.on_code_view(Viewer::Window, Code::StartEdit);
            }
            if k.nav.is_some_and(|nav| nav.key == Key::Char('r'))
                && self.viewer_conflicted(Viewer::Window)
            {
                return self.on_code_view(Viewer::Window, Code::Resolve);
            }
            if k.nav.is_some_and(|nav| nav.key == Key::Char('s'))
                && let Some(other) = viewer.other_layout()
            {
                return self.on_code_view(Viewer::Window, other);
            }
            return k.nav.map_or_else(Task::none, |nav| {
                viewer
                    .scroll_key(nav.key, &self.tokens)
                    .map(Message::CodeDialog)
            });
        }
        if matches!(modal, Some(Modal::Settings)) {
            use crate::features::settings_view::Section;
            let section = self.settings_page.section;
            if self.settings_page.shows_roles()
                && let Some(task) = self.role_settings_key(&k)
            {
                return task;
            }
            use crate::features::settings_view::search;
            if k.shortcut == Some(Shortcut::FindInFile) {
                return search::focus();
            }
            let query = &self.settings_page.search;
            // ↑/↓ walk the sections listed: those found, while searching.
            let next = |back| search::step(query, section, back);
            return match k.nav.map(|nav| nav.key) {
                Some(Key::Up) => self.show_settings_section(next(true)),
                Some(Key::Down) => self.show_settings_section(next(false)),
                Some(key @ (Key::Left | Key::Right)) if section == Section::Appearance => {
                    self.cycle_theme(key == Key::Left);
                    Task::none()
                }
                _ => run(self, k.shortcut),
            };
        }
        if k.shortcut == Some(Shortcut::Settings) && self.active_conflict().is_none() {
            return self.on_shortcut(Shortcut::Settings);
        }
        if self.switcher.is_some() {
            return self.switcher_key(k);
        }
        if matches!(modal, Some(Modal::NewSession(_))) {
            return self.new_session_key(&k);
        }
        if self.dialog.is_none() && self.picker.is_some() {
            return self.picker_key(k);
        }
        if self.dialog.is_none() && matches!(modal, Some(Modal::FindInFiles(_))) {
            return self.find_in_files_key(k);
        }
        if self.dialog.is_none() && self.tab_list.is_some() {
            return self.tab_list_key(k);
        }
        if self.tree_menu.is_some() {
            return self.tree_menu_key(k);
        }
        if self.dialog.is_none() && self.undo_list.is_some() {
            return self.undo_list_key(k);
        }
        // Letter keys pick a dialog option (a dialog without text to type).
        if let (Some(dialog), Some(context_menu::Key::Char(c))) = (self.dialog.as_mut(), k.menu)
            && dialog.fields.is_empty()
            && dialog.area.is_none()
        {
            if c == 'l' && self.list_switch_blockers() {
                return Task::none();
            }
            if let Some(dialog) = self.dialog.as_mut().filter(|d| d.has_key(c)) {
                return match dialog.key(c) {
                    Some(outcome) => self.on_dialog_outcome(outcome),
                    None => Task::none(),
                };
            }
        }
        if let Some(dialog) = &self.dialog
            && let Some(nav) = k.nav
            && let Some(scroll) = dialog.review_nav(nav.key, &self.tokens)
        {
            return scroll.map(Message::Dialog);
        }
        if self.dialog.is_some() || self.rebase_editor().is_some() {
            // ⌘C / ⌘A belong to the dialog's text, not the diff behind it.
            return run(self, k.shortcut.filter(|s| !text_edit(*s)));
        }
        let field = self.pointer.field_at_key();
        if let Some((tab, conflict)) = self.active_conflict() {
            use crate::features::conflict_view::Message as Conflict;
            if k.shortcut == Some(Shortcut::FindInFiles) {
                return self.on_shortcut(Shortcut::FindInFiles);
            }
            if conflict.lists_files() {
                return self.conflict_files_key(&k);
            }
            let searching = field.is(conflict_view::FIND);
            let toggle = k
                .chord
                .filter(|chord| chord.alt && !chord.shift)
                .and_then(|chord| Toggle::of_key(chord.key));
            if let Some(toggle) = toggle.filter(|_| searching && conflict.find_is_open()) {
                return self.on_conflict_message(Conflict::FindToggle(toggle));
            }
            let find = match k.shortcut {
                Some(Shortcut::FindInFile) => Some(Conflict::FindOpen),
                _ if !conflict.find_is_open() => None,
                Some(Shortcut::Escape) if self.composing => return Task::none(),
                Some(Shortcut::Escape) => Some(Conflict::FindClose),
                Some(Shortcut::FindMatch { back }) => Some(Conflict::FindMove { back }),
                _ => k
                    .nav
                    .filter(|nav| nav.key == Key::Enter && searching)
                    .map(|nav| Conflict::FindMove { back: nav.shift }),
            };
            if let Some(find) = find {
                return self.on_conflict_message(find);
            }
            if searching {
                // ⌘Z there is about what is written there.
                return Task::none();
            }
            if k.shortcut == Some(Shortcut::Escape) {
                // The first one only gives the keyboard back from the result.
                if field.is(conflict_view::EDITOR) {
                    return Task::none();
                }
                return self.on_conflict_message(Conflict::Close);
            }
            // ⏎ goes on with the operation once every conflict is staged.
            if k.shortcut == Some(Shortcut::Enter)
                && conflict.is_resolved()
                && tab.conflict_files.is_empty()
                && Self::finish_label(tab).is_some()
            {
                return self.on_conflict_message(Conflict::Continue);
            }
            // ⌘Z / ⌘⇧Z step through the choices and what was typed. Once the
            // file is staged they are gf's own undo, which takes the staging
            // back. Before that, running out of steps goes on to the file
            // staged before this one, and must not reach past that (into the
            // merge, say).
            if let Some(s @ (Shortcut::Undo | Shortcut::Redo)) = k.shortcut {
                return self.on_conflict_message(if s == Shortcut::Undo {
                    Conflict::UndoLast
                } else {
                    Conflict::Redo
                });
            }
            if field == Field::None
                && let Some(action) = k.nav.and_then(|n| conflict.key(n.key))
            {
                return self.on_conflict_message(action);
            }
            return Task::none();
        }
        if k.shortcut == Some(Shortcut::Escape)
            && let Some(message) = self.escape_request(&field)
        {
            self.typing = false;
            return self.update(Message::Requests(message));
        }
        // The search is a part of the History panel, not a window: it takes
        // the keys that work its list, and only while the keyboard is there.
        let in_search = field.is(search::INPUT_ID);
        if in_search && self.history_search_shown() {
            self.focus_pane(Pane::History);
        }
        if (in_search || field == Field::None) && self.history_search_can_type() {
            if let Some(task) = self.history_search_key(&k) {
                return task;
            }
            let task = run(self, k.shortcut.filter(|s| !field_keeps(*s)));
            // A panel shown or hidden beside it can cost the field its focus.
            return Task::batch([task, self.keep_history_search_focus()]);
        }
        if let Some(task) = self.files_key(&k, &field) {
            return task;
        }
        if field != Field::None {
            let in_prompt = field.is(PROMPT_ID);
            // Esc leaves the field (the field itself drops focus).
            self.typing = in_prompt && k.shortcut != Some(Shortcut::Escape);
            if field.is(REFS_FILTER_ID)
                && let Some(n) = k.nav.filter(|n| {
                    matches!(
                        n.key,
                        Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Enter
                    )
                })
            {
                self.focus = Pane::Sidebar;
                return self.nav_pane(Pane::Sidebar, n).unwrap_or_else(Task::none);
            }
            let s = k
                .shortcut
                .filter(|s| (in_prompt && prompt_only(*s)) || !field_keeps(*s));
            return run(self, s);
        }
        self.typing = false;
        if k.shortcut == Some(Shortcut::Escape)
            && self.focus == Pane::Diff
            && let Some(tab) = self.active_tab()
            && let Some(role) = tab.git_view()
            && tab.diff(role).has_selection()
        {
            return self.on_diff_message(role, super::diff_view::Message::ClearSelection);
        }
        if let Some(task) = k.nav.and_then(|n| self.on_nav(n)) {
            return task;
        }
        run(self, k.shortcut.filter(|s| !prompt_only(*s)))
    }

    /// Keys while the ⌃⇥ switcher is up: ⇥ / ↑↓ move, ⏎ switches, Esc
    /// cancels (letting go of ⌃ switches too, see `Message::Modifiers`).
    fn switcher_key(&mut self, k: KeyInput) -> Task<Message> {
        match (k.shortcut, k.nav.map(|n| n.key)) {
            (Some(Shortcut::CycleTab { back }), _) => self.cycle_tab(back),
            (Some(Shortcut::Escape), _) => {
                self.switcher = None;
                Task::none()
            }
            (_, Some(Key::Up)) => self.cycle_tab(true),
            (_, Some(Key::Down)) => self.cycle_tab(false),
            (Some(Shortcut::Enter), _) | (_, Some(Key::Enter)) => self.finish_switch(),
            _ => Task::none(),
        }
    }

    /// Keys while the undo history is open: ↑/↓ move, ⏎ goes back to the
    /// highlighted step, Esc closes; ⌘Z / ⌘⇧Z still undo / redo one step.
    fn undo_list_key(&mut self, k: KeyInput) -> Task<Message> {
        use crate::features::undo_list;
        let rows = self
            .active_tab()
            .map(|t| undo_list::rows(&t.undo))
            .unwrap_or_default();
        let Some(list) = self.undo_list.as_mut() else {
            return Task::none();
        };
        if let Some(n) = k.nav {
            match n.key {
                Key::Up => list.move_by(&rows, -1),
                Key::Down => list.move_by(&rows, 1),
                Key::PageUp => list.move_by(&rows, -10),
                Key::PageDown => list.move_by(&rows, 10),
                Key::Enter => {
                    let row = list.current(&rows);
                    return self.update(Message::UndoList(undo_list::Message::Pick(row)));
                }
                _ => {}
            }
            return Task::none();
        }
        match k.shortcut {
            Some(Shortcut::Escape) => self.update(Message::UndoList(undo_list::Message::Dismiss)),
            Some(s @ (Shortcut::Undo | Shortcut::Redo)) => {
                self.undo_list = None;
                self.on_shortcut(s)
            }
            Some(
                s @ (Shortcut::Open | Shortcut::TabList | Shortcut::FindInFiles | Shortcut::Quit),
            ) => {
                self.undo_list = None;
                self.on_shortcut(s)
            }
            _ => Task::none(),
        }
    }

    /// Keys while the tab dropdown is open: the filter keeps typing;
    /// ↑/↓/PgUp/PgDn/⏎, ⌘W, ⌘1–9, ⌘P and Esc drive the list.
    fn tab_list_key(&mut self, k: KeyInput) -> Task<Message> {
        let keys = self.tab_keys();
        let Some(list) = self.tab_list.as_mut() else {
            return Task::none();
        };
        if let Some(n) = k.nav {
            let by = match n.key {
                Key::Up => -1,
                Key::Down => 1,
                Key::PageUp => -tab_list::State::page(),
                Key::PageDown => tab_list::State::page(),
                Key::Enter => {
                    return match list.selected() {
                        Some(i) => self.update(Message::TabList(tab_list::Message::Pick(i))),
                        None => Task::none(),
                    };
                }
                // Everything else is typing in the filter.
                _ => return Task::none(),
            };
            list.move_by(by);
            return Task::none();
        }
        match k.shortcut {
            Some(Shortcut::Escape) => {
                if list.escape(&keys) {
                    self.close_tab_list()
                } else {
                    Task::none()
                }
            }
            Some(Shortcut::CloseTab) => match list.selected() {
                Some(i) => self.close_project_from_list(i),
                None => Task::none(),
            },
            Some(Shortcut::SelectTab(i)) => {
                // The position in the tab bar, as the list writes it.
                let close = self.close_tab_list();
                Task::batch([close, self.select_project(i)])
            }
            Some(Shortcut::FindInFiles) => {
                let close = self.close_tab_list();
                Task::batch([close, self.on_shortcut(Shortcut::FindInFiles)])
            }
            Some(s @ (Shortcut::TabList | Shortcut::Open | Shortcut::Quit)) => self.on_shortcut(s),
            _ => Task::none(),
        }
    }

    /// The search's own keys; `None` leaves the rest to gf, so a shortcut
    /// works here without being named.
    fn history_search_key(&mut self, k: &KeyInput) -> Option<Task<Message>> {
        let row_height = search::row_height(&self.tokens);
        let state = self.active_tab_mut()?.history.search_state_mut()?;
        // The input method's own ⏎ / ↑↓ / Esc while composing.
        if state.composing
            && (k
                .nav
                .is_some_and(|nav| matches!(nav.key, Key::Enter | Key::Up | Key::Down))
                || k.shortcut == Some(Shortcut::Escape))
        {
            return Some(Task::none());
        }
        if let Some(nav) = k.nav {
            let moved = match nav.key {
                Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                    state.move_to(nav.key, row_height)
                }
                Key::Tab => state.next_section(),
                Key::Enter => {
                    let row = state.selected();
                    return Some(row.map_or_else(Task::none, |row| {
                        self.update(Message::History(history::Message::Search(
                            search::Message::Activate(row),
                        )))
                    }));
                }
                // Typing.
                _ => false,
            };
            return Some(if moved {
                state.scroll_to_selected(row_height)
            } else {
                Task::none()
            });
        }
        match k.shortcut? {
            Shortcut::FindInFile => Some(operation::focus(search::INPUT_ID)),
            Shortcut::Escape => Some(self.update(Message::History(history::Message::Search(
                search::Message::Dismiss,
            )))),
            _ => None,
        }
    }

    /// Keys while the open-repository window is up: the filter field keeps
    /// typing; ↑/↓/⏎, ⌘1–9, ⌘⌫, ⌘O and Esc drive the list.
    fn picker_key(&mut self, k: KeyInput) -> Task<Message> {
        let Some(picker) = self.picker.as_mut() else {
            return Task::none();
        };
        if let Some(n) = k.nav {
            let by = match n.key {
                Key::Up => -1,
                Key::Down => 1,
                Key::PageUp => -picker.page(),
                Key::PageDown => picker.page(),
                Key::Tab => {
                    return match picker.complete() {
                        Some(out) => self.on_picker_output(out),
                        None => Task::none(),
                    };
                }
                Key::Enter => {
                    return match picker.activate() {
                        Some(out) => self.on_picker_output(out),
                        None => Task::none(),
                    };
                }
                // Everything else is typing in the filter.
                _ => return Task::none(),
            };
            picker.move_by(by);
            return Task::none();
        }
        let out = match k.shortcut {
            Some(Shortcut::Escape) => picker.escape(),
            Some(Shortcut::Forget) => picker.forget_selected(),
            Some(Shortcut::Open) => Some(repo_picker::Output::Browse),
            Some(Shortcut::SelectTab(i)) => {
                return self.update(Message::Picker(repo_picker::Message::Pick(i)));
            }
            Some(Shortcut::Quit) => return self.request_quit(),
            _ => None,
        };
        out.map_or_else(Task::none, |out| self.on_picker_output(out))
    }

    fn on_nav(&mut self, n: Nav) -> Option<Task<Message>> {
        if n.key == Key::Char('/') {
            return Some(self.focus_prompt());
        }
        if n.key == Key::Char('?') {
            return Some(self.run_prompt_command(PromptCommand::Help));
        }
        if self.panes().is_empty() {
            return None;
        }
        if n.key == Key::Tab {
            return Some(self.move_pane(if n.shift { -1 } else { 1 }, true));
        }
        let pane = self.pane();
        self.focus = pane;
        // From the list too: the file picked there is the one shown.
        if n.key == Key::Char('e')
            && matches!(pane, Pane::Changes | Pane::Diff)
            && self.active_tab().is_some_and(|tab| {
                tab.git_view() == Some(Role::Local) && tab.diff(Role::Local).can_show_in_files()
            })
        {
            return Some(self.on_diff_message(Role::Local, super::diff_view::Message::ShowInFiles));
        }
        if matches!(pane, Pane::Changes | Pane::Files | Pane::Diff)
            && let Some((role, message)) = self.active_tab().and_then(|tab| {
                let role = tab.git_view().filter(|role| !tab.diff_covered(*role))?;
                Some((role, tab.diff(role).header_key(n.key)?))
            })
        {
            return Some(self.on_diff_message(role, message));
        }
        if let Some(task) = self.nav_pane(pane, n) {
            return Some(task);
        }
        match n.key {
            Key::Left => Some(self.move_pane(-1, false)),
            Key::Right | Key::Enter => Some(self.move_pane(1, false)),
            _ => None,
        }
    }

    fn move_pane(&mut self, by: isize, wrap: bool) -> Task<Message> {
        let panes = self.panes();
        let Some(i) = panes.iter().position(|p| *p == self.pane()) else {
            return Task::none();
        };
        #[allow(clippy::cast_possible_wrap)]
        let (i, n) = (i as isize, panes.len() as isize);
        let j = if wrap {
            (i + by).rem_euclid(n)
        } else {
            (i + by).clamp(0, n - 1)
        };
        #[allow(clippy::cast_sign_loss)]
        let next = panes[j as usize];
        self.focus = next;
        // A file being edited there takes the typing.
        let file = self.active_tab().filter(|_| next == Pane::File);
        file.and_then(|tab| Some((tab.repo.id(), tab.files.viewer()?)))
            .map_or_else(Task::none, |(id, viewer)| {
                let at = Viewer::Files(id, viewer.request());
                viewer.focus_wanted_editor().map(at.wrap())
            })
    }

    /// Hands a key to `pane`; `None` when the pane has no use for it.
    fn nav_pane(&mut self, pane: Pane, n: Nav) -> Option<Task<Message>> {
        let mode = self.refs_mode();
        let t = &self.tokens;
        let tab = self.tabs.get_mut(self.active)?;
        let snap = tab.snapshot.clone();
        // What the diff of a request has no use for is for the request.
        let on_request = |tab: &RepoTab| {
            let letter = (tab.code_view == Role::Request)
                .then(|| tab.requests.letter(n.key))
                .flatten()?;
            Some(Moved::message(Message::Requests(letter)))
        };
        let moved: Moved<Message> = match pane {
            Pane::Sidebar => match mode {
                crate::features::worktrees::RefsMode::Refs => tab
                    .sidebar
                    .nav(n, snap.as_deref(), t)?
                    .map(Message::Sidebar),
                crate::features::worktrees::RefsMode::Worktrees => {
                    tab.worktrees.nav(n, t)?.map(Message::Worktrees)
                }
            },
            Pane::History => tab
                .history
                .nav(n, snap.as_deref(), t)?
                .map(Message::History),
            Pane::Files => tab
                .diff_mut(tab.code_view)
                .files_nav(n, t, self.state.layout.history_file_dirs)
                .map(|moved| moved.map(super::diff_message(tab.code_view)))
                .or_else(|| on_request(tab))?,
            Pane::Tree => {
                let id = tab.repo.id();
                tab.files.nav(n, t)?.map(move |m| Message::Files(id, m))
            }
            // Its keys are taken before (`files_key`).
            Pane::File => return None,
            Pane::Requests => tab.requests.nav(n, t)?.map(Message::Requests),
            Pane::Request => tab.requests.body_nav(n, t)?.map(Message::Requests),
            Pane::Changes => tab
                .changes
                .nav(n, snap.as_deref()?, t, self.state.layout.working_tree_dirs)?
                .map(Message::Changes),
            Pane::Diff => {
                let role = tab.code_view;
                if tab.diff_covered(role) {
                    return None;
                }
                tab.diff_mut(role)
                    .diff_nav(n, t)
                    .map(|moved| moved.map(super::diff_message(role)))
                    .or_else(|| on_request(tab))?
            }
        };
        // `.` opens the actions menu; from the keyboard it is centered.
        self.menu_by_key = n.key == Key::Char('.');
        let Moved { message, task } = moved;
        let follow = message.map_or_else(Task::none, |m| self.update(m));
        self.menu_by_key = false;
        Some(Task::batch([task, follow]))
    }
}

/// Frames `content` as `pane`: an accent border when it is the active one,
/// and a click anywhere in it makes it active.
pub(super) fn pane_frame<'a>(
    t: &Tokens,
    pane: Pane,
    active: Option<Pane>,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    mouse_area(focus_border(t, active == Some(pane), content))
        .on_press(Message::FocusPane(pane))
        .into()
}

/// An accent border around `content` while it has the keyboard; the same
/// space stays empty otherwise, so nothing moves when focus does. A card
/// wears it on its own edge, so the two never read as a double line.
pub(super) fn focus_border<'a>(
    t: &Tokens,
    focused: bool,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    let color = if focused {
        t.accent()
    } else {
        iced::Color::TRANSPARENT
    };
    let ring = container(space())
        .width(iced::Length::Fill)
        .height(iced::Length::Fill)
        .style(crate::theme::style::focus_ring(t, color));
    iced::widget::stack![container(content).padding(t.focus_room()), ring].into()
}
