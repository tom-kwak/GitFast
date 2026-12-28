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

use gf_agent::Provider;
use iced::Task;

use super::{App, Message, Shortcut, agent_roles};
use crate::features::context_menu::{Entry, Menu};
use crate::features::settings_view::{AgentRow, Probe};
use crate::features::terminal;

impl App {
    pub(super) fn open_new_menu(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let request = tab.requests.link().map(|link| link.terms.change);
        self.open_menu(with_new_session(new_menu(
            &gf_agent::provider::ALL,
            &self.settings_page.agents,
            request,
            tab.terminal.has_shells() && !tab.terminal.visible() && !tab.terminal.has_tab(),
        )))
    }
}

/// With the window that starts an agent with a role after the agents.
fn with_new_session(mut menu: Menu<Message>) -> Menu<Message> {
    let remote = menu
        .entries
        .iter()
        .position(|e| matches!(e, Entry::Heading("REMOTE")));
    let entry = Entry::item(
        'w',
        "New session…",
        "choose the agent and the role it starts with",
        Message::AgentRole(agent_roles::Message::NewHere),
    )
    .glyph("+");
    menu.entries
        .insert(remote.unwrap_or(menu.entries.len()), entry);
    menu
}

/// `rows` say which of the `agents` are installed and connected; `request`
/// is the hosting service's word for one, `None` without a login.
/// `hidden_shells`: the tab has shells in the bottom panel, put away, which
/// nothing else on screen brings back.
fn new_menu(
    agents: &[&'static Provider],
    rows: &[AgentRow],
    request: Option<&str>,
    hidden_shells: bool,
) -> Menu<Message> {
    // Past nine there is no number left: the arrows reach the rest.
    let keys = ('1'..='9').chain(std::iter::repeat(' '));
    let mut entries = vec![Entry::Heading("AGENTS")];
    entries.extend(agents.iter().zip(keys).map(|(&provider, key)| {
        let row = rows.iter().find(|row| row.provider.key == provider.key);
        agent_entry(provider, row, key)
    }));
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

/// Starts the agent; one that is not installed leads to Settings → AGENTS.
/// One still being looked for is taken to be there.
fn agent_entry(provider: &'static Provider, row: Option<&AgentRow>, key: char) -> Entry<Message> {
    let name = provider.name;
    let missing = row.is_some_and(|row| !row.found && !matches!(row.hook, Probe::Checking));
    let entry = if missing {
        let hint = format!("{name} was not found on the PATH · opens Settings → AGENTS");
        Entry::item(key, provider.key, hint, Message::ConnectAgents).shortcut("not installed")
    } else {
        let hint = if row.is_some_and(AgentRow::connected) {
            format!("{name} in a new shell")
        } else {
            format!(
                "{name} in a new shell · connect it in Settings → AGENTS to see how it is doing"
            )
        };
        let start = Message::Terminals(terminal::Message::Agent(provider.key));
        Entry::item(key, provider.key, hint, start)
    };
    entry.logo(provider.key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_agent::install::HookState;
    use gf_agent::provider::ALL;

    fn row(provider: &'static Provider, found: bool, hook: Probe<HookState>) -> AgentRow {
        AgentRow {
            provider,
            file: "settings".into(),
            found,
            hook,
            after_install: None,
            additional_hook_file: None,
            messages: Probe::Known(gf_agent::register::ServerState::Absent),
        }
    }

    #[test]
    fn every_agent_gf_knows_is_listed_whatever_is_installed() {
        for rows in [
            Vec::new(),
            ALL.iter()
                .map(|p| row(p, false, Probe::Known(HookState::NoFile)))
                .collect(),
        ] {
            let menu = new_menu(&ALL, &rows, None, false);
            for provider in ALL {
                let listed = menu
                    .entries
                    .iter()
                    .any(|e| matches!(e, Entry::Item { label, .. } if label == provider.key));
                assert!(listed, "{}", provider.key);
            }
        }
    }

    #[test]
    fn only_a_missing_agent_leads_to_settings() {
        let provider = ALL[0];
        let starts = |found, hook| {
            let entry = agent_entry(provider, Some(&row(provider, found, hook)), '1');
            matches!(
                entry,
                Entry::Item {
                    on: Message::Terminals(terminal::Message::Agent(_)),
                    ..
                }
            )
        };
        assert!(starts(true, Probe::Known(HookState::Absent)));
        assert!(starts(false, Probe::Checking), "still being looked for");
        assert!(!starts(false, Probe::Known(HookState::NoFile)));
    }

    #[test]
    fn requests_go_by_the_service_s_word() {
        let has = |request, word: &str| {
            let entries = new_menu(&ALL, &[], request, false).entries;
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
            new_menu(&ALL, &[], None, hidden).entries.iter().any(|e| {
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
