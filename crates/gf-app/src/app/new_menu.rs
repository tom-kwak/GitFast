//! What the `+` buttons open: the one beside the main area's tabs (⌘N) and
//! those of the worktree cards. Both list the agents, each started at once
//! with no role, and the window that gives one a role.
//!
//! ```text
//! AGENTS
//!   1  Claude Code
//!   2  Codex
//!   3  Copilot              not installed
//!   w  session as a role…
//! REMOTE
//!   r  pull requests        ⌘⇧P
//! ──────────────────────────────
//!   t  terminal             ⌘⇧T
//!   f  files
//! ```

use std::path::Path;

use iced::Task;

use super::{App, Message, Shortcut, agent_roles};
use crate::features::context_menu::{Entry, Menu};
use crate::features::new_session::{self, Agent};
use crate::features::terminal;

impl App {
    pub(super) fn open_new_menu(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let request = tab.requests.link().map(|link| link.terms.change);
        let path = tab.repo.cwd();
        let menu = new_menu(
            agent_entries(&self.session_agents(), path),
            request,
            tab.terminal.has_shells() && !tab.terminal.visible() && !tab.terminal.has_tab(),
        );
        self.open_agents_menu(menu)
    }

    /// The menu of a card's `+`.
    pub(super) fn open_start_menu(&mut self, path: &Path) -> Task<Message> {
        let menu = self.start_menu(path);
        self.open_agents_menu(menu)
    }

    /// The agents to start in the tree at `path`, then its sessions that can
    /// go on.
    pub(super) fn start_menu(&self, path: &Path) -> Menu<Message> {
        let agents = self.session_agents();
        let mut entries = agent_entries(&agents, path);
        if let Some(tab) = self.active_tab() {
            let past = Menu {
                title: String::new(),
                entries: tab.worktrees.past_sessions(path, agents.len()),
            };
            entries.extend(past.map(Message::Worktrees).entries);
        }
        Menu {
            title: format!("Start agent in {}", self.place_of(path)),
            entries,
        }
    }

    /// Opens a menu with the agent the user started last chosen: Enter
    /// starts it.
    fn open_agents_menu(&mut self, menu: Menu<Message>) -> Task<Message> {
        let usual = new_session::usual(&self.session_agents(), self.state.last_agent.as_deref());
        let open = self.open_menu(menu);
        if let Some(menu) = &mut self.menu {
            menu.choose(|on| {
                matches!(on, Message::AgentRole(agent_roles::Message::Start(_, key))
                    if Some(*key) == usual)
            });
        }
        open
    }
}

/// Every agent gf knows, by its number, and the window that starts one with
/// a role. One that is not installed leads to Settings.
fn agent_entries(agents: &[Agent], path: &Path) -> Vec<Entry<Message>> {
    // Past nine there is no number left: the arrows reach the rest.
    let keys = ('1'..='9').chain(std::iter::repeat(' '));
    let mut entries: Vec<_> = agents
        .iter()
        .zip(keys)
        .map(|(agent, key)| {
            let name = agent.name;
            let entry = if agent.missing() {
                let hint =
                    format!("{name} was not found on the PATH · opens Settings → Connections");
                Entry::item(key, name, hint, Message::ConnectAgents).shortcut("not installed")
            } else {
                let start = agent_roles::Message::Start(path.to_owned(), agent.key);
                let hint = format!("start {name} in this worktree, with no role");
                Entry::item(key, name, hint, Message::AgentRole(start))
            };
            entry.logo(agent.key)
        })
        .collect();
    entries.push(
        Entry::item(
            'w',
            "session as a role…",
            "choose the agent and the role it starts with",
            Message::AgentRole(agent_roles::Message::New(path.to_owned())),
        )
        .glyph("+"),
    );
    entries
}

/// `agents` are the entries that start one. `request` is the hosting
/// service's word for one, `None` without a login. `hidden_shells`: the tab
/// has shells in the bottom panel, put away, which nothing else on screen
/// brings back. Past sessions are in the menu of the worktree's card alone.
fn new_menu(
    agents: Vec<Entry<Message>>,
    request: Option<&str>,
    hidden_shells: bool,
) -> Menu<Message> {
    let mut entries = vec![Entry::Heading("AGENTS")];
    entries.extend(agents);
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

    fn agent(key: &'static str, unavailable: Option<&'static str>) -> Agent {
        Agent {
            key,
            name: key,
            unavailable,
            can_connect: false,
        }
    }

    #[test]
    fn every_agent_is_listed_and_only_a_missing_one_leads_to_settings() {
        let agents = [
            agent("claude", None),
            agent("codex", Some(new_session::CHECKING)),
            agent("copilot", Some(new_session::NOT_INSTALLED)),
        ];
        let entries = agent_entries(&agents, Path::new("/a"));
        let does: Vec<_> = entries
            .iter()
            .map(|e| match e {
                Entry::Item { key, on, .. } => match on {
                    Message::AgentRole(agent_roles::Message::Start(path, agent)) => {
                        assert_eq!(path, Path::new("/a"));
                        (*key, *agent)
                    }
                    Message::AgentRole(agent_roles::Message::New(_)) => (*key, "with a role"),
                    Message::ConnectAgents => (*key, "settings"),
                    other => panic!("{other:?}"),
                },
                _ => panic!("only items"),
            })
            .collect();
        assert_eq!(
            does,
            [
                ('1', "claude"),
                ('2', "codex"),
                ('3', "settings"),
                ('w', "with a role")
            ]
        );
    }

    #[test]
    fn requests_go_by_the_service_s_word() {
        let has = |request, word: &str| {
            let entries = new_menu(Vec::new(), request, false).entries;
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
            new_menu(Vec::new(), None, hidden).entries.iter().any(|e| {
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
