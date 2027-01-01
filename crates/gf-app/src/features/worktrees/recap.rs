//! What hovering an agent on a card tells: enough to pick its work up
//! again after looking elsewhere. What it is about, what the user asked
//! last, what it answered and how the turn went.
//!
//! ```text
//! Claude Code
//! Finished while you looked elsewhere
//!
//! Task         Fix rounding in totals
//! You asked    add tests for it too
//! Answer       Rounding moved to the totals; three tests cover it.
//! Last turn    14 steps · 4 files changed
//! Session      worked 1h05m · 1.2M tokens
//! Name         claude@feature/payment
//!
//! ⏎ show its shell · y copy its name
//! click to show its shell · right-click for all actions
//! ```
//!
//! The prompts and answers stay in memory (docs/AI_INTEGRATION.md §4.3).

use std::time::Duration;

use gf_agent::usage::Usage;

use super::agents::{AgentCard, AgentState};
use super::details::{Details, Row};
use super::{Part, sessions};
use crate::widgets::format;

/// Longest request and answer shown, in columns: a few wrapped lines.
const ASKED_COLS: usize = 160;
const ANSWER_COLS: usize = 320;

/// How an agent's current or last turn went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recap {
    /// What the user asked last.
    pub asked: Option<String>,
    /// What it said at the end of its last turn, or the error that ended it;
    /// none while it works.
    pub answer: Option<String>,
    /// Its last turn failed.
    pub failed: bool,
    /// Its latest tool calls in the turn, oldest first, and how many it
    /// made in all.
    pub steps: Vec<String>,
    pub step_count: usize,
    /// Each subagent of the turn and what it does.
    pub subagents: Vec<String>,
}

impl AgentCard {
    /// The hover text. Keys act on the picked agent, so only its own names
    /// them.
    pub(super) fn details(&self, picked: bool) -> Details {
        let mut actions = Vec::new();
        if picked {
            let mut keys = vec!["⏎ show its shell"];
            if self.address.is_some() {
                keys.push("y copy its name");
            }
            if self.turn.is_some() {
                keys.push("v view what its last turn changed");
            }
            actions.push(keys.join(" · "));
        }
        actions.push("click to show its shell · right-click for all actions".to_owned());
        Details {
            name: (
                gf_agent::provider::find(self.key)
                    .map_or(self.key, |p| p.name)
                    .to_owned(),
                Part::Strong,
            ),
            summary: vec![self.sentence()],
            rows: self.rows(),
            actions,
        }
    }
}

impl AgentCard {
    /// Whether its turn is over.
    fn at_rest(&self) -> bool {
        matches!(self.state, AgentState::Done | AgentState::Waiting)
    }

    fn sentence(&self) -> (String, Part) {
        let part = Part::Agent(self.state);
        match self.state {
            AgentState::Asking => (format!("Waits for you: {}", self.text()), part),
            AgentState::Working => (format!("Working: {}", self.text()), part),
            AgentState::Done if self.recap.failed => {
                ("Its turn failed while you looked elsewhere".into(), part)
            }
            AgentState::Done => ("Finished while you looked elsewhere".into(), part),
            AgentState::Waiting if self.recap.asked.is_none() && self.task.is_none() => (
                "Started: its work shows here from its first prompt".into(),
                part,
            ),
            AgentState::Waiting => ("Waiting for a prompt".into(), part),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let recap = &self.recap;
        let mut rows = Vec::new();
        let mut add = |label, lines| rows.push(Row { label, lines });
        let strong = |s: &str, cols| vec![(format::truncate_columns(s, cols), Part::Strong)];
        // A task named after the only request so far says it twice.
        let same = |task: &str| {
            recap
                .asked
                .as_deref()
                .is_some_and(|asked| asked.starts_with(task.trim_end_matches('…')))
        };
        if let Some(task) = self.task.as_deref().filter(|task| !same(task)) {
            add("Task", strong(task, ASKED_COLS));
        }
        if let Some(asked) = &recap.asked {
            add("You asked", strong(asked, ASKED_COLS));
        }
        if let Some(answer) = &recap.answer {
            // One flowing text: an answer's first line is often a heading.
            let answer = answer.split_whitespace().collect::<Vec<_>>().join(" ");
            let label = if recap.failed { "Error" } else { "Answer" };
            add(label, strong(&answer, ANSWER_COLS));
        }
        if recap.step_count > 0 {
            let mut turn = format::count(recap.step_count as u64, "step");
            if let Some(files) = self.turn_files {
                turn = format!("{turn} · {} changed", format::count(files as u64, "file"));
            }
            let mut lines = vec![(turn, Part::Strong)];
            // The answer sums the steps up; without one they tell.
            if recap.answer.is_none() {
                if recap.step_count > recap.steps.len() {
                    lines.push(("…".to_owned(), Part::Dim));
                }
                lines.extend(recap.steps.iter().map(|s| (s.clone(), Part::Dim)));
            }
            add(
                if self.at_rest() {
                    "Last turn"
                } else {
                    "This turn"
                },
                lines,
            );
        }
        if let Some(usage) = self.usage.as_ref().and_then(took) {
            add("Session", vec![(usage, Part::Strong)]);
        }
        // Without a session yet the summary says what it waits for.
        if let Some(address) = &self.address {
            add("Name", vec![(address.clone(), Part::Strong)]);
        } else if self.session.is_some() {
            add(
                "Name",
                vec![(format!("none: {}", self.unnamed()), Part::Dim)],
            );
        }
        if let Some(role) = &self.role {
            add("Role", vec![(role.clone(), Part::Strong)]);
        }
        if let Some(leader) = &self.started_by {
            add("Started by", vec![(leader.clone(), Part::Dim)]);
        }
        if self.waiting > 0 {
            let waiting = format::count(self.waiting as u64, "message");
            let line = format!("{waiting} for it: typed once it is free and its prompt is empty");
            add("Messages", vec![(line, Part::Dim)]);
        }
        if !recap.subagents.is_empty() {
            let lines = recap.subagents.iter().map(|s| (s.clone(), Part::Dim));
            add("Subagents", lines.collect());
        }
        rows
    }
}

/// The latest session of a tree no agent works in, for the tree's details.
pub(super) fn last_session(past: &sessions::Past) -> Option<Row> {
    let title = past.title()?;
    let name = gf_agent::provider::find(&past.record.agent).map_or("agent", |p| p.name);
    let mut lines = vec![
        (title.to_owned(), Part::Strong),
        (format!("{name} · {}", ago(&past.age())), Part::Dim),
    ];
    lines.extend(
        (past.record.usage.as_ref())
            .and_then(took)
            .map(|t| (t, Part::Dim)),
    );
    Some(Row {
        label: "Last session",
        lines,
    })
}

/// What a session took: `worked 1h05m · 1.2M tokens`. Its cost is kept
/// ([`Usage::cost_nanos`]) but not shown.
fn took(usage: &Usage) -> Option<String> {
    let tokens = (usage.tokens > 0).then(|| format!("{} tokens", format::amount(usage.tokens)));
    let parts: Vec<_> = [worked(usage), tokens].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// `worked 1h05m`.
pub(super) fn worked(usage: &Usage) -> Option<String> {
    let time = Duration::from_millis(usage.worked_ms);
    (time.as_secs() > 0).then(|| format!("worked {}", format::span(time)))
}

pub(super) fn ago(age: &str) -> String {
    if age == "now" {
        "just now".to_owned()
    } else {
        format!("{age} ago")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(state: AgentState, task: Option<&str>, recap: Recap) -> AgentCard {
        AgentCard {
            shell: 1,
            folder: "/r".into(),
            key: "claude",
            session: None,
            state,
            task: task.map(str::to_owned),
            status: "Bash cargo test".into(),
            subagents: Vec::new(),
            since: super::super::agents::ago(5),
            recap,
            turn: None,
            turn_files: None,
            waiting: 0,
            address: None,
            elsewhere: false,
            started_by: None,
            role: None,
            usage: None,
        }
    }

    fn rows(card: &AgentCard) -> Vec<String> {
        let text = |r: &Row| {
            let lines: Vec<_> = r.lines.iter().map(|(s, _)| s.as_str()).collect();
            format!("{}: {}", r.label, lines.join(" | "))
        };
        card.details(false).rows.iter().map(text).collect()
    }

    #[test]
    fn a_finished_turn_is_told_by_its_request_answer_and_size() {
        let mut card = on(
            AgentState::Done,
            Some("Fix rounding"),
            Recap {
                asked: Some("add tests too".into()),
                answer: Some("## Done\n\nThree tests cover it.".into()),
                steps: vec!["Edit a.rs".into()],
                step_count: 14,
                ..Recap::default()
            },
        );
        card.turn_files = Some(4);
        assert_eq!(
            rows(&card),
            [
                "Task: Fix rounding",
                "You asked: add tests too",
                "Answer: ## Done Three tests cover it.",
                "Last turn: 14 steps · 4 files changed",
            ]
        );
    }

    #[test]
    fn a_failed_turn_is_not_told_as_finished() {
        let recap = Recap {
            answer: Some("You've hit your 5-hour limit".into()),
            failed: true,
            ..Recap::default()
        };
        let card = on(AgentState::Done, None, recap);
        assert_eq!(rows(&card), ["Error: You've hit your 5-hour limit"]);
        assert!(card.details(false).summary[0].0.contains("failed"));
    }

    #[test]
    fn a_turn_at_work_lists_its_latest_steps() {
        let recap = Recap {
            asked: Some("fix the rounding of totals".into()),
            steps: vec!["Read a.rs".into(), "Edit a.rs".into()],
            step_count: 7,
            subagents: vec!["explorer · Grep x".into()],
            ..Recap::default()
        };
        // Named after its first prompt: not told twice.
        let card = on(AgentState::Working, Some("fix the rounding…"), recap);
        assert_eq!(
            rows(&card),
            [
                "You asked: fix the rounding of totals",
                "This turn: 7 steps | … | Read a.rs | Edit a.rs",
                "Subagents: explorer · Grep x",
            ]
        );
        assert_eq!(card.details(false).summary[0].0, "Working: Bash cargo test");
    }

    #[test]
    fn what_a_session_took_says_only_what_is_known_and_no_cost() {
        let usage = |worked_ms, tokens| Usage {
            worked_ms,
            tokens,
            cost_nanos: Some(3_104_000_000),
            ..Usage::default()
        };
        let mut card = on(AgentState::Waiting, None, Recap::default());
        card.usage = Some(usage(3_900_000, 1_240_000));
        assert_eq!(rows(&card), ["Session: worked 1h05m · 1.2M tokens"]);
        assert_eq!(took(&usage(0, 900)).as_deref(), Some("900 tokens"));
        assert_eq!(took(&usage(0, 0)), None);
    }

    #[test]
    fn keys_show_only_on_the_picked_agent() {
        let mut card = on(AgentState::Waiting, None, Recap::default());
        let click = "click to show its shell · right-click for all actions";
        assert_eq!(card.details(false).actions, [click]);
        assert_eq!(card.details(true).actions, ["⏎ show its shell", click]);
        let tree = |c: char| c.to_string().repeat(40).parse().expect("oid");
        card.turn = Some((tree('a'), tree('b')));
        card.session = Some("s".into());
        assert!(rows(&card)[0].starts_with("Name: none: messages are off"));
        card.address = Some("claude@main".into());
        assert_eq!(rows(&card), ["Name: claude@main"]);
        let keys = card.details(true).actions.remove(0);
        assert!(keys.contains("y copy") && keys.contains("v view"), "{keys}");
    }
}
