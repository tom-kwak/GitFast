//! The list of a project's worktrees under its tab (`features::tree_menu`).

use std::path::Path;

use iced::{Element, Task};

use super::events::Shortcut;
use super::focus::{KeyInput, Modal};
use super::{App, Message, tabs};
use crate::features::tree_menu::{self, Note, Row, State};
use crate::nav::Key;
use crate::theme::Tokens;

impl App {
    /// The worktrees of the repository at `repo`, with a tab or without, in the
    /// order of the WORKTREES panel.
    pub(super) fn tree_rows(&self, repo: &Path) -> Vec<Row> {
        let open = self.tabs.iter().enumerate();
        let open = open.filter(|(_, tab)| tab.repo.common_dir() == repo);
        let mut open: Vec<Row> = open
            .map(|(i, tab)| Row {
                label: tab.head_label().unwrap_or_else(|| tab.name()),
                path: tab.repo.cwd().to_path_buf(),
                tab: Some(i),
                note: if tab.terminal.asking() {
                    Note::Asking
                } else if tab.folder_gone_noted {
                    Note::Gone
                } else if tab.repo.is_linked_worktree() {
                    Note::None
                } else {
                    Note::Main
                },
            })
            .collect();
        let shown = self.projects().into_iter().map(|p| &self.tabs[p.shown]);
        let Some(tab) = shown.into_iter().find(|t| t.repo.common_dir() == repo) else {
            return open;
        };
        let mut rows = Vec::new();
        for card in tab.worktrees.cards() {
            let tree = &card.tree;
            // git may spell a path another way than the tab does; a branch is
            // in one worktree only.
            let same = |row: &Row| {
                row.path == tree.path
                    || card.real.as_ref() == Some(&row.path)
                    || tree.branch.as_ref() == Some(&row.label)
            };
            if let Some(i) = open.iter().position(same) {
                rows.push(open.remove(i));
                continue;
            }
            if tree.bare || tree.prunable {
                continue;
            }
            let commit = || {
                let head = tree.head.as_ref();
                head.map(|oid| format!("HEAD@{}", oid.short()))
            };
            let label = tree.branch.clone().or_else(commit);
            rows.push(Row {
                label: label.unwrap_or_else(|| "(no commits)".into()),
                path: tree.path.clone(),
                tab: None,
                note: if card.main { Note::Main } else { Note::None },
            });
        }
        // Made or removed since git was last asked.
        rows.extend(open);
        rows
    }

    /// The list, and the position of the tab it hangs from.
    pub(super) fn tree_menu_view<'a>(
        &self,
        t: &'a Tokens,
    ) -> Option<(usize, Element<'a, tabs::Message>)> {
        let menu = self.tree_menu.as_ref()?;
        let at = self.projects().into_iter().position(|project| {
            let tab = &self.tabs[project.shown];
            tab.repo.common_dir() == menu.repo
        })?;
        let list = menu.view(t, &self.tree_rows(&menu.repo), self.active);
        Some((at, list.map(tabs::Message::Tree)))
    }

    /// `▾` on the tab that shows worktree `i`.
    pub(super) fn toggle_tree_menu(&mut self, i: usize) -> Task<Message> {
        let Some(repo) = self.tabs.get(i).map(|t| &t.repo) else {
            return Task::none();
        };
        let (repo, on) = (repo.common_dir().to_path_buf(), repo.cwd().to_path_buf());
        if self.tree_menu.take().is_some_and(|menu| menu.repo == repo) {
            return self.restore_focus();
        }
        self.menu = None;
        self.tab_list = None;
        self.undo_list = None;
        let menu = State::new(repo, on);
        let reveal = menu.reveal(&self.tokens, &self.tree_rows(&menu.repo));
        self.tree_menu = Some(menu);
        // The arrows and ⏎ are the list's, not a text field's.
        let unfocus = iced::advanced::widget::operation::focusable::unfocus();
        Task::batch([iced::advanced::widget::operate(unfocus), reveal])
    }

    pub(super) fn on_tree_menu(&mut self, message: tree_menu::Message) -> Task<Message> {
        match message {
            tree_menu::Message::Pick(path) => self.pick_tree(&path),
            tree_menu::Message::Close(path) => self.close_tree(&path),
            tree_menu::Message::Dismiss => self.close_tree_menu(),
        }
    }

    fn close_tree_menu(&mut self) -> Task<Message> {
        self.tree_menu = None;
        self.restore_focus()
    }

    /// Goes to the worktree at `path`, as a click on its card does.
    fn pick_tree(&mut self, path: &Path) -> Task<Message> {
        let close = self.close_tree_menu();
        self.tree_seen(path);
        let go = match self.tab_index(path) {
            Some(i) => {
                let scroll = self.hand_cards_to(i);
                Task::batch([self.select_tab(i), scroll])
            }
            None => self.update(Message::Open(path.to_path_buf())),
        };
        Task::batch([close, go])
    }

    /// Closes the tab of the worktree at `path`; the list stays open for the
    /// next one. A question before it takes over from the list.
    fn close_tree(&mut self, path: &Path) -> Task<Message> {
        let Some(i) = self.tab_index(path) else {
            return Task::none();
        };
        let repo = self.tabs[i].repo.common_dir().to_path_buf();
        let before = self.tree_rows(&repo);
        let task = self.close_tab(i);
        let after = self.tree_rows(&repo);
        if let Some(menu) = self.tree_menu.as_mut() {
            menu.closed(path, &before, &after);
        }
        task
    }

    /// After each message: the list goes when a window or another list comes
    /// over it, and when its project has nothing left to choose.
    pub(super) fn settle_tree_menu(&mut self) {
        let Some(menu) = &self.tree_menu else {
            return;
        };
        let covered = self.menu.is_some()
            || self.tab_list.is_some()
            || self.undo_list.is_some()
            || !matches!(
                self.modal(),
                None | Some(Modal::Conflict(..) | Modal::Rebase(_))
            );
        let open = self.tabs.iter().any(|t| t.repo.common_dir() == menu.repo);
        if covered || !open || self.tree_rows(&menu.repo).len() < 2 {
            self.tree_menu = None;
        }
    }

    /// Keys while the list is open: ↑/↓, ⏎, ⌘W and Esc are its own; any other
    /// shortcut closes it and does what it does.
    pub(super) fn tree_menu_key(&mut self, k: KeyInput) -> Task<Message> {
        let Some(repo) = self.tree_menu.as_ref().map(|menu| menu.repo.clone()) else {
            return Task::none();
        };
        let rows = self.tree_rows(&repo);
        let Some(menu) = self.tree_menu.as_mut() else {
            return Task::none();
        };
        if let Some(n) = k.nav {
            let by = match n.key {
                Key::Up => -1,
                Key::Down => 1,
                Key::PageUp => -10,
                Key::PageDown => 10,
                Key::Enter => {
                    let path = menu.selected(&rows).map(|row| row.path.clone());
                    return path.map_or_else(Task::none, |path| self.pick_tree(&path));
                }
                _ => return Task::none(),
            };
            menu.move_by(&rows, by);
            return menu.reveal(&self.tokens, &rows);
        }
        match k.shortcut {
            Some(Shortcut::Escape) => self.close_tree_menu(),
            Some(Shortcut::CloseTab) => {
                let path = menu.selected(&rows).map(|row| row.path.clone());
                path.map_or_else(Task::none, |path| self.close_tree(&path))
            }
            Some(shortcut) => {
                let close = self.close_tree_menu();
                Task::batch([close, self.on_shortcut(shortcut)])
            }
            None => Task::none(),
        }
    }
}
