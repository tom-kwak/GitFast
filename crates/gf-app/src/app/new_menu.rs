//! The `+` beside the main area's tabs (⌘N): what can be opened there.
//!
//! ```text
//! AGENTS
//!   1  claude
//!   2  codex
//!   3  copilot              not installed
//! REMOTE
//!   r  pull requests        ⌘⇧P
//! ──────────────────────────────
//!   t  terminal             ⌘⇧T
//!   f  files
//! ```

use iced::Task;

use super::{App, Message, Shortcut, agent_roles};
use crate::features::context_menu::{Entry, Menu};
use crate::features::terminal;

impl App {
    pub(super) fn open_new_menu(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let request = tab.requests.link().map(|link| link.terms.change);
        self.open_menu(new_menu(
            request,
            tab.terminal.has_shells() && !tab.terminal.visible() && !tab.terminal.has_tab(),
            tab.worktrees.sessions_here().is_some(),
        ))
    }
}

/// The one way to start an agent comes first: its window lists them all.
/// `request` is the hosting service's word for one, `None` without a login.
/// `hidden_shells`: the tab has shells in the bottom panel, put away, which
/// nothing else on screen brings back. `past_sessions`: its worktree has
/// agent sessions to continue.
fn new_menu(request: Option<&str>, hidden_shells: bool, past_sessions: bool) -> Menu<Message> {
    let mut entries = vec![
        Entry::item(
            'w',
            "New Session",
            "an AI agent in this worktree, with a role if you like",
            Message::AgentRole(agent_roles::Message::NewHere),
        )
        .glyph("+"),
    ];
    if past_sessions {
        entries.push(
            Entry::item(
                'p',
                "past sessions…",
                "continue an earlier session of an agent in this worktree",
                Message::AgentRole(agent_roles::Message::PastHere),
            )
            .glyph("↺"),
        );
    }
    let (label, hint) = match request {
        Some(change) => (format!("{change}s"), "those of this repository's project"),
        None => (
            "pull / merge requests".to_owned(),
            "needs a login to this repository's server: Settings (⌘,)",
        ),
    };
    entries.extend([
        Entry::Heading("REMOTE"),
        Entry::item('r', label, hint, Message::Key(Shortcut::Requests))
            .glyph("⎇")
            .shortcut("⌘⇧P"),
        Entry::Separator,
    ]);
    if hidden_shells {
        entries.push(
            Entry::item(
                's',
                "show shells",
                "the hidden shells of this tab",
                Message::Key(Shortcut::ToggleTerminal),
            )
            .glyph("▣")
            .shortcut(crate::platform::keys::TERMINAL),
        );
    }
    entries.extend([
        Entry::item(
            't',
            "terminal",
            "a new shell in this working tree",
            Message::Terminals(terminal::Message::New),
        )
        .glyph("▣")
        .shortcut(terminal::NEW_KEY),
        Entry::item(
            'f',
            "files",
            "browse this working tree's files, to read and edit them",
            Message::ShowFiles,
        )
        .glyph("≡"),
    ]);
    Menu {
        title: "Open".into(),
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_started_from_the_first_entry_alone() {
        let entries = new_menu(None, false, false).entries;
        assert!(matches!(
            &entries[0],
            Entry::Item {
                label,
                on: Message::AgentRole(agent_roles::Message::NewHere),
                ..
            } if label == "New Session"
        ));
        let starts = |e: &Entry<Message>| {
            matches!(
                e,
                Entry::Item {
                    on: Message::Terminals(terminal::Message::Agent(_)),
                    ..
                }
            )
        };
        assert!(!entries.iter().any(starts));
    }

    #[test]
    fn requests_go_by_the_service_s_word() {
        let has = |request, word: &str| {
            let entries = new_menu(request, false, false).entries;
            entries
                .iter()
                .any(|e| matches!(e, Entry::Item { label, .. } if label == word))
        };
        assert!(has(Some("merge request"), "merge requests"));
        assert!(has(None, "pull / merge requests"));
    }

    #[test]
    fn hidden_shells_can_be_brought_back() {
        let shows = |hidden| {
            new_menu(None, hidden, false).entries.iter().any(|e| {
                matches!(
                    e,
                    Entry::Item {
                        on: Message::Key(Shortcut::ToggleTerminal),
                        ..
                    }
                )
            })
        };
        assert!(shows(true));
        assert!(!shows(false));
    }
}
