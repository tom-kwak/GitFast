//! Find in Files (⌘⇧F): opens the window over the active tab, runs its
//! searches with the tab's repository, and opens what was picked in the
//! file viewer — Esc there comes back to the results.

use std::sync::Arc;

use gf_core::model::RepoId;
use gf_git::FileVersion;
use iced::Task;
use iced::widget::operation;

use super::{App, Message, Shortcut, focus::KeyInput, repo_tabs};
use crate::feature::Feature;
use crate::features::code_view;
use crate::features::command_log::NoteKind;
use crate::features::find_in_files::{self, INPUT_ID, MASK_ID, Output, Results, Toggle};
use crate::nav::Key;

impl App {
    /// ⌘⇧F: the window over the active tab, its last search run again
    /// (files may have changed since). `query` replaces the text (the
    /// file viewer's selection).
    pub(super) fn open_find_in_files(&mut self, query: Option<String>) -> Task<Message> {
        let tokens = self.tokens.clone();
        let Some(tab) = self.active_tab_mut() else {
            self.flash(
                NoteKind::Info,
                "open a repository to find text in its files",
            );
            return Task::none();
        };
        let state = &mut tab.find_in_files;
        if let Some(query) = query {
            state.set_query(query);
        }
        let reshown = state.reshown(&tokens);
        let search = state.restart().map(|request| self.run_find(request));
        self.find_in_files_open = true;
        self.find_return = false;
        Task::batch([
            reshown,
            search.unwrap_or_else(Task::none),
            operation::focus(INPUT_ID),
            operation::select_all(INPUT_ID),
        ])
    }

    fn run_find(&self, request: find_in_files::Request) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let id = tab.repo.id();
        find_in_files::search(tab.repo.clone(), request)
            .map(move |(generation, result)| Message::FindInFilesFound(id, generation, result))
    }

    pub(super) fn find_in_files_found(
        &mut self,
        id: RepoId,
        generation: u64,
        result: Result<Arc<Results>, String>,
    ) -> Task<Message> {
        let open = self.find_in_files_open && self.active_tab().is_some_and(|t| t.repo.id() == id);
        let taken = self
            .tab_mut(id)
            .is_some_and(|tab| tab.find_in_files.found(generation, result));
        if taken && open {
            self.active_tab()
                .map_or_else(Task::none, |tab| tab.find_in_files.reshown(&self.tokens))
        } else {
            Task::none()
        }
    }

    pub(super) fn on_find_in_files(&mut self, m: find_in_files::Message) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let update = tab.find_in_files.update(m);
        let task = update.task.map(Message::FindInFiles);
        let Some(out) = update.output else {
            return task;
        };
        let out = match out {
            Output::Search(request) => self.run_find(request),
            Output::Open(target) => self.open_found(target),
            Output::Editor(path) => self.open_found_in_editor(path),
            Output::Reveal(path) => match self.active_tab() {
                Some(tab) => repo_tabs::reveal(tab.repo.cwd().join(path)),
                None => Task::none(),
            },
            Output::Copy(text) => self.copy_text(text, "path"),
            Output::Menu(menu) => {
                let menu = self.name_editor_items(menu.map(Message::FindInFiles));
                self.open_menu(menu)
            }
            Output::Close => self.close_find_in_files(),
        };
        Task::batch([task, out])
    }

    pub(super) fn close_find_in_files(&mut self) -> Task<Message> {
        self.find_in_files_open = false;
        self.find_return = false;
        if let Some(tab) = self.active_tab_mut() {
            tab.find_in_files.pause();
        }
        self.restore_focus()
    }

    /// The picked line (or file) in the file viewer; closing the viewer
    /// comes back.
    fn open_found(&mut self, target: find_in_files::Target) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        // A bare repository has no files on disk: its HEAD was searched.
        let version = if tab.repo.handle().is_bare() {
            FileVersion::Revision("HEAD".into())
        } else {
            FileVersion::WorkTree
        };
        let path = target.path.clone();
        self.find_in_files_open = false;
        let task = self.open_code_view(path, version, None);
        self.find_return = true;
        // A file found by name opens at its top.
        if let (Some(viewer), Some(line)) = (self.code_dialog.as_mut(), target.line) {
            viewer.reveal_on_load(code_view::Reveal {
                line,
                column: target.column,
                find: target.find,
            });
        }
        task
    }

    fn open_found_in_editor(&mut self, path: std::path::PathBuf) -> Task<Message> {
        match self.active_tab() {
            Some(tab) => {
                let path = tab.repo.cwd().join(path);
                self.open_in_editor(path)
            }
            None => Task::none(),
        }
    }

    /// The file viewer closed: back to the results it was opened from.
    pub(super) fn code_view_closed(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.find_return) || self.active_tab().is_none() {
            return self.restore_focus();
        }
        self.find_in_files_open = true;
        // A file was edited: the lines found may be gone.
        let search = if std::mem::take(&mut self.find_stale) {
            self.active_tab_mut()
                .and_then(|tab| tab.find_in_files.refresh())
                .map_or_else(Task::none, |request| self.run_find(request))
        } else {
            Task::none()
        };
        let reveal = self
            .active_tab()
            .map(|tab| tab.find_in_files.reshown(&self.tokens))
            .unwrap_or_else(Task::none);
        Task::batch([reveal, search, operation::focus(INPUT_ID)])
    }

    /// Keys while the window is up: the text fields keep typing; arrows,
    /// ⏎, ⌘⏎, ⇥, ⌥⌘C/W/R and Esc drive the window.
    pub(super) fn find_in_files_key(&mut self, k: KeyInput) -> Task<Message> {
        let composing = self
            .active_tab()
            .is_some_and(|tab| tab.find_in_files.composing);
        // The input method's own ⏎ / ↑↓ / Esc while composing.
        if composing
            && (k
                .nav
                .is_some_and(|nav| matches!(nav.key, Key::Enter | Key::Up | Key::Down))
                || k.shortcut == Some(Shortcut::Escape))
        {
            return Task::none();
        }
        if let Some(chord) = k.chord
            && chord.alt
            && !chord.shift
            && let Some(toggle) = Toggle::of_key(chord.key)
        {
            return self.on_find_in_files(find_in_files::Message::Toggle(toggle));
        }
        if let Some(nav) = k.nav {
            return match nav.key {
                Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                    let tokens = self.tokens.clone();
                    match self.active_tab_mut() {
                        Some(tab) => tab.find_in_files.move_by(nav.key, &tokens),
                        None => Task::none(),
                    }
                }
                Key::Tab => {
                    // Between the search text and the file mask.
                    let field = if self.pointer.field_at_key().is(MASK_ID) {
                        INPUT_ID
                    } else {
                        MASK_ID
                    };
                    operation::focus(field)
                }
                Key::Enter => self.open_selected_find(false),
                _ => Task::none(),
            };
        }
        match k.shortcut {
            Some(Shortcut::Escape) => self.close_find_in_files(),
            // ⌘⏎: the external editor.
            Some(Shortcut::Commit) => self.open_selected_find(true),
            Some(Shortcut::FindInFiles) => {
                Task::batch([operation::focus(INPUT_ID), operation::select_all(INPUT_ID)])
            }
            Some(
                s @ (Shortcut::CloseTab
                | Shortcut::TabList
                | Shortcut::Open
                | Shortcut::Settings
                | Shortcut::Quit
                | Shortcut::CycleTab { .. }
                | Shortcut::PrevTab
                | Shortcut::NextTab
                | Shortcut::SelectTab(_)),
            ) => {
                let close = self.close_find_in_files();
                Task::batch([close, self.on_shortcut(s)])
            }
            _ => Task::none(),
        }
    }

    fn open_selected_find(&mut self, editor: bool) -> Task<Message> {
        let Some(target) = self
            .active_tab()
            .and_then(|tab| tab.find_in_files.selected_target())
        else {
            return Task::none();
        };
        if editor {
            self.open_found_in_editor(target.path)
        } else {
            self.open_found(target)
        }
    }
}
