//! AI agents on the cards (docs/AI_INTEGRATION.md §4), laid out as agent
//! session lists do (Orca, Claude Code's agent view, Conductor): a line
//! that names the task and stays while the agent works, then a state mark
//! at the left edge, what the agent does now, and at the right the agent's
//! name as a tag (like the tree's `EDITING`) with how long; a border only
//! on the cards that need a look. Hovering tells the turn ([`Recap`]).
//!
//! ```text
//! ╭ warning, 2px ─────────────────────────╮
//! │ └● ⎇ feature/payment     EDITING 12s  │
//! │      3 uncommitted                    │
//! │      ⎇ main ← 2 to merge              │
//! │      Fix rounding in totals           │
//! │  ?   Bash rm -rf build    [Claude] 2m │
//! ╰───────────────────────────────────────╯
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use gf_core::model::Oid;

use super::{Card, Recap};

/// What an agent needs from the user, least first: the card shows the most
/// pressing of its agents.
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

/// The agent a card shows, and how many others work in the same tree.
#[derive(Debug, Clone, PartialEq)]
pub struct OnCard {
    pub agent: AgentCard,
    pub others: usize,
}

/// Which card each agent works in: the tree whose folder holds the agent's
/// folder, the deepest when trees nest. Agents outside every tree are not
/// shown.
pub fn assign(cards: &[Card], agents: &[AgentCard]) -> HashMap<PathBuf, OnCard> {
    let mut on: HashMap<PathBuf, OnCard> = HashMap::new();
    for agent in agents {
        let Some(card) = holder(cards, &agent.folder) else {
            continue;
        };
        match on.get_mut(&card.tree.path) {
            None => {
                on.insert(
                    card.tree.path.clone(),
                    OnCard {
                        agent: agent.clone(),
                        others: 0,
                    },
                );
            }
            Some(shown) => {
                shown.others += 1;
                // The most pressing; between equals, the one in it longest.
                if (agent.state, std::cmp::Reverse(agent.since))
                    > (shown.agent.state, std::cmp::Reverse(shown.agent.since))
                {
                    shown.agent = agent.clone();
                }
            }
        }
    }
    on
}

/// The card whose tree holds `folder`, the deepest when trees nest.
pub(super) fn holder<'a>(cards: &'a [Card], folder: &Path) -> Option<&'a Card> {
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
        .map(|(_, c)| c)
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
    fn agents_go_to_the_deepest_tree_holding_their_folder() {
        let cards = super::super::tests::cards(&["/r", "/r/.trees/a", "/elsewhere/b"]);
        let agents = [
            agent(1, "/r/src", AgentState::Working, 5),
            agent(2, "/r/.trees/a", AgentState::Working, 5),
            agent(3, "/r/.trees/a/sub", AgentState::Asking, 1),
            agent(4, "/nowhere", AgentState::Asking, 1),
        ];
        let on = assign(&cards, &agents);
        assert_eq!(on[Path::new("/r")].agent.shell, 1);
        let a = &on[Path::new("/r/.trees/a")];
        assert_eq!((a.agent.shell, a.others), (3, 1), "asking wins");
        assert!(!on.contains_key(Path::new("/elsewhere/b")));
        assert_eq!(on.len(), 2, "the agent outside every tree is left out");
    }
}
