//! AI agents on the cards (docs/AI_INTEGRATION.md §4): what gf knows of
//! each, and which card it belongs to. [`super::tree`] draws them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use gf_core::model::Oid;

use super::{Card, Recap};

/// What an agent needs from the user, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentState {
    /// At its prompt, and the user saw it finish.
    Waiting,
    Working,
    /// Finished its turn while the user looked elsewhere.
    Done,
    /// Waits for the user to allow a tool.
    Asking,
}

impl AgentState {
    /// The mark at the left edge: a shape as well as a color, so the
    /// state does not rest on color alone.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Waiting => "○",
            // Not `●`: that marks the tree open in this tab. On screen it
            // turns instead (`widgets::spinner`).
            Self::Working => "◐",
            Self::Done => "✓",
            Self::Asking => "?",
        }
    }

    /// What it does when it says nothing more.
    pub fn word(self) -> &'static str {
        match self {
            Self::Waiting => "idle",
            Self::Working => "working",
            Self::Done => "finished",
            Self::Asking => "asks to run a tool",
        }
    }

    /// Whether the card gets a border: only when it needs a look (as Orca
    /// tints only its "needs you" and "done" cards).
    pub fn marks_card(self) -> bool {
        matches!(self, Self::Asking | Self::Done)
    }
}

/// One agent in one of gf's shells, as the cards show it.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentCard {
    /// The shell it runs in (`a` goes there).
    pub shell: u64,
    /// The folder it works in.
    pub folder: PathBuf,
    /// Its provider's key (`claude`): the tag that says an AI works here.
    pub key: &'static str,
    /// Its session, once it said so.
    pub session: Option<String>,
    pub state: AgentState,
    /// What its session is about: its own title, else (from the app's list
    /// of sessions) the first prompt.
    pub task: Option<String>,
    /// What it does now, short: the tool it runs or asks to run, the first
    /// line of its last answer; empty when it said nothing.
    pub status: String,
    /// Subagents at work.
    pub subagents: usize,
    /// Since when it is in this state.
    pub since: Instant,
    /// What was asked and how the turn went, for the hover text.
    pub recap: Recap,
    /// What its last finished turn changed: the working tree when it got
    /// the prompt and when it answered (`v` shows the difference). `None`
    /// while working, before the snapshots are in, or when the turn
    /// changed no file.
    pub turn: Option<(Oid, Oid)>,
    /// How many files that is, once counted.
    pub turn_files: Option<usize>,
    /// Messages from other agents that wait until it is free.
    pub waiting: usize,
    /// Its name, which other agents write to: `codex@main`, or `codex@main#2`
    /// while another has that. `None` while no message can reach it.
    pub address: Option<String>,
    /// It has none as it works in another repository than its card's: a
    /// submodule, or a clone inside the tree.
    pub elsewhere: bool,
    /// The name of the agent that started it; `None`: the user did.
    pub started_by: Option<String>,
    /// The role it was started with, as the card says it.
    pub role: Option<String>,
}

impl AgentCard {
    /// Its agent's short name, beside its mark.
    pub fn badge(&self) -> String {
        gf_agent::provider::find(self.key)
            .map_or(self.key, |p| p.badge)
            .to_owned()
    }

    /// The line's text: what it does, else the state in a word.
    pub fn text(&self) -> &str {
        if self.status.is_empty() {
            self.state.word()
        } else {
            &self.status
        }
    }

    /// What it works on, else which agent it is.
    pub fn title(&self) -> String {
        self.task.clone().unwrap_or_else(|| self.name())
    }

    /// `Claude`, or `Claude #2` when its name has a number.
    pub fn name(&self) -> String {
        let name = self.badge();
        match self.number() {
            Some(number) => format!("{name} {number}"),
            None => name,
        }
    }

    /// The `#2` of its name, which tells it from another agent of the same
    /// kind in the tree. A branch in an address holds no `#`.
    pub fn number(&self) -> Option<&str> {
        let address = self.address.as_deref()?;
        address.find('#').map(|at| &address[at..])
    }

    /// Why it has no name.
    pub fn unnamed(&self) -> &'static str {
        if self.elsewhere {
            "it works in another repository"
        } else {
            "messages are off in Settings → AGENTS"
        }
    }

    /// What it is about, for where one text is all there is room for: the
    /// task, else what it does.
    pub fn about(&self) -> &str {
        self.task.as_deref().unwrap_or_else(|| self.text())
    }

    /// How long it has been in this state: `12s`.
    pub fn age(&self, now: Instant) -> String {
        crate::widgets::format::age(now.saturating_duration_since(self.since))
    }
}

/// The agents in one card's tree, never none.
#[derive(Debug, Clone, PartialEq)]
pub struct OnCard {
    /// As they were started, whatever they do: a row stays where it is.
    pub agents: Vec<AgentCard>,
}

impl OnCard {
    /// The most pressing; between equals, the one in its state longest.
    pub fn main(&self) -> &AgentCard {
        let pressing = |a: &&AgentCard| (a.state, std::cmp::Reverse(a.since));
        self.agents
            .iter()
            .max_by_key(pressing)
            .expect("a card has an entry only with an agent")
    }
}

/// Which card each agent works in: the tree whose folder holds the agent's
/// folder, the deepest when trees nest. Agents outside every tree are not
/// shown.
pub fn assign(cards: &[Card], agents: &[AgentCard]) -> HashMap<PathBuf, OnCard> {
    let mut on: HashMap<PathBuf, OnCard> = HashMap::new();
    for agent in agents {
        if let Some((_, card)) = holder(cards, &agent.folder) {
            on.entry(card.tree.path.clone())
                .or_insert_with(|| OnCard { agents: Vec::new() })
                .agents
                .push(agent.clone());
        }
    }
    for card in on.values_mut() {
        // Shells are numbered as they open.
        card.agents.sort_by_key(|a| a.shell);
    }
    on
}

/// The card whose tree holds `folder`, the deepest when trees nest, and how
/// deep that is.
pub(super) fn holder<'a>(cards: &'a [Card], folder: &Path) -> Option<(usize, &'a Card)> {
    cards
        .iter()
        .filter_map(|c| {
            [Some(&c.tree.path), c.real.as_ref()]
                .into_iter()
                .flatten()
                .filter(|root| folder.starts_with(root))
                .map(|root| root.components().count())
                .max()
                .map(|depth| (depth, c))
        })
        .max_by_key(|(depth, _)| *depth)
}

/// How long ago, for tests.
#[cfg(test)]
pub fn ago(secs: u64) -> Instant {
    Instant::now() - std::time::Duration::from_secs(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(shell: u64, folder: &str, state: AgentState, secs: u64) -> AgentCard {
        AgentCard {
            shell,
            folder: folder.into(),
            key: "claude",
            session: None,
            state,
            task: None,
            status: String::new(),
            subagents: 0,
            since: ago(secs),
            recap: Recap::default(),
            turn: None,
            turn_files: None,
            waiting: 0,
            address: None,
            elsewhere: false,
            started_by: None,
            role: None,
        }
    }

    #[test]
    fn the_line_says_what_the_agent_does_or_its_state() {
        let mut a = agent(1, "/r", AgentState::Asking, 12);
        assert_eq!(a.text(), "asks to run a tool");
        a.status = "Bash rm x".into();
        assert_eq!(a.text(), "Bash rm x");
        assert_eq!(a.about(), "Bash rm x");
        a.task = Some("Clean up".into());
        assert_eq!((a.about(), a.text()), ("Clean up", "Bash rm x"));
        assert_eq!(a.age(Instant::now()), "12s");
        assert!(a.state.marks_card());
        assert!(!AgentState::Working.marks_card(), "work needs no look");
    }

    #[test]
    fn an_agent_is_told_from_another_of_its_kind_by_a_number() {
        let mut a = agent(1, "/r", AgentState::Waiting, 1);
        assert_eq!((a.title(), a.number()), ("Claude".into(), None));
        assert!(a.unnamed().contains("AGENTS"));
        a.elsewhere = true;
        assert!(a.unnamed().contains("another repository"));
        a.key = "antigravity";
        assert_eq!(a.name(), "Agy");
        a.key = "claude";
        a.address = Some("claude@feature/x".into());
        assert_eq!((a.name(), a.number()), ("Claude".into(), None));
        a.address = Some("claude@feature/x#2".into());
        assert_eq!((a.name(), a.number()), ("Claude #2".into(), Some("#2")));
        a.task = Some("Fix the login".into());
        assert_eq!(a.title(), "Fix the login");
    }

    #[test]
    fn agents_go_to_the_deepest_tree_holding_their_folder() {
        let cards = super::super::tests::cards(&["/r", "/r/.trees/a", "/elsewhere/b"]);
        let agents = [
            agent(1, "/r/src", AgentState::Working, 5),
            agent(2, "/r/.trees/a", AgentState::Working, 5),
            agent(3, "/r/.trees/a/sub", AgentState::Asking, 1),
            agent(4, "/nowhere", AgentState::Asking, 1),
        ];
        let on = assign(&cards, &agents);
        assert_eq!(on[Path::new("/r")].main().shell, 1);
        let a = &on[Path::new("/r/.trees/a")];
        assert_eq!(a.main().shell, 3, "asking wins");
        let order: Vec<_> = a.agents.iter().map(|a| a.shell).collect();
        assert_eq!(order, [2, 3], "as they were started");
        assert!(!on.contains_key(Path::new("/elsewhere/b")));
        assert_eq!(on.len(), 2, "the agent outside every tree is left out");
    }
}
