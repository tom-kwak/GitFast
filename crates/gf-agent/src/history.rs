//! The agent sessions gf saw in its shells, kept across restarts so one can
//! be continued: which agent, its session id, what it was about and where it
//! ran. The conversation itself stays with the agent.

use std::path::PathBuf;

use crate::provider::valid_session;
use crate::role::{Assigned, TakenBy};
use crate::usage::Usage;

/// Sessions kept; the ones unused the longest go first.
const MAX_RECORDS: usize = 200;
/// Forgotten sessions remembered as such; the ones forgotten first go first.
const MAX_HIDDEN: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The agent's provider key (`claude`).
    pub agent: String,
    /// Its session id.
    pub session: String,
    /// What it is about: the agent's own title, else its first prompt.
    pub title: String,
    /// `title` is the agent's own.
    pub titled: bool,
    /// The folder it ran in when first seen. Claude Code finds a session
    /// only from there.
    pub cwd: PathBuf,
    /// The agent's file of the conversation, when it told.
    pub transcript: Option<PathBuf>,
    /// When it last got a prompt (Unix seconds).
    pub used: u64,
    /// When gf last saw it at work in one of its shells (Unix seconds): the
    /// agent's file changed after that was changed elsewhere.
    pub seen: u64,
    /// The role it was started with, to be given again when it goes on.
    pub role: Option<Assigned>,
    /// What it took so far, once its conversation was read for that.
    pub usage: Option<Usage>,
}

impl Record {
    /// The agent deleted the conversation (Claude Code does after a while).
    pub fn gone(&self) -> bool {
        self.transcript.as_ref().is_some_and(|t| !t.exists())
    }

    fn is(&self, agent: &str, session: &str) -> bool {
        self.agent == agent && self.session == session
    }
}

/// One change to the list. Kept until written, as the list is shared with
/// other gfs that run: each writes what it changed, not its whole list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// [`History::prompted`].
    Prompted(Record),
    /// [`History::retitle`].
    Retitled {
        agent: String,
        session: String,
        title: String,
    },
    /// [`History::seen`].
    Seen {
        agent: String,
        session: String,
        at: u64,
    },
    /// [`History::used`].
    Used {
        agent: String,
        session: String,
        usage: Usage,
    },
    /// [`History::remove`].
    Removed { agent: String, session: String },
    /// [`History::forget`].
    Forgotten { agent: String, session: String },
}

/// The sessions, the last used first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    sessions: Vec<Record>,
    /// Sessions the user took off the list: the agent still has them, so
    /// [`crate::outside`] would find them again. The last one is the latest.
    hidden: Vec<Hidden>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hidden {
    agent: String,
    session: String,
}

impl Hidden {
    fn is(&self, agent: &str, session: &str) -> bool {
        self.agent == agent && self.session == session
    }
}

impl History {
    /// The list from its parts, as a store keeps them: `hidden` as
    /// (agent, session), the first forgotten first.
    pub fn from_parts(sessions: Vec<Record>, hidden: Vec<(String, String)>) -> Self {
        let hidden = hidden
            .into_iter()
            .map(|(agent, session)| Hidden { agent, session })
            .collect();
        let mut history = Self { sessions, hidden };
        history.sessions.retain(|r| valid_session(&r.session));
        history.settle();
        history
    }

    pub fn apply(&mut self, change: &Change) {
        match change {
            Change::Prompted(record) => self.prompted(record.clone()),
            Change::Retitled {
                agent,
                session,
                title,
            } => self.retitle(agent, session, title),
            Change::Seen { agent, session, at } => self.seen(agent, session, *at),
            Change::Used {
                agent,
                session,
                usage,
            } => self.used(agent, session, usage),
            Change::Removed { agent, session } => self.remove(agent, session),
            Change::Forgotten { agent, session } => self.forget(agent, session),
        }
    }

    /// The changes that make this list out of an empty one, or out of one
    /// some of them were made to already.
    pub fn as_changes(&self) -> impl Iterator<Item = Change> {
        let sessions = self.sessions.iter().cloned().map(Change::Prompted);
        let hidden = self.hidden.iter().cloned().map(|h| Change::Forgotten {
            agent: h.agent,
            session: h.session,
        });
        sessions.chain(hidden)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Record> {
        self.sessions.iter()
    }

    pub fn find(&self, agent: &str, session: &str) -> Option<&Record> {
        self.sessions.iter().find(|r| r.is(agent, session))
    }

    /// The sessions taken off the list, the first forgotten first.
    pub fn hidden(&self) -> impl Iterator<Item = (&str, &str)> {
        self.hidden
            .iter()
            .map(|h| (h.agent.as_str(), h.session.as_str()))
    }

    /// Whether the user took the session off the list.
    pub fn hides(&self, agent: &str, session: &str) -> bool {
        self.hidden.iter().any(|h| h.is(agent, session))
    }

    /// A session got a prompt: it goes first, forgotten before or not. One
    /// seen before keeps its folder, the role it began with unless gf typed
    /// it one since, and its title unless `record` has the agent's own.
    pub fn prompted(&mut self, mut record: Record) {
        if !valid_session(&record.session) {
            return;
        }
        if let Some(i) = self
            .sessions
            .iter()
            .position(|r| r.is(&record.agent, &record.session))
        {
            let old = self.sessions.remove(i);
            record.cwd = old.cwd;
            let typed = |role: &Option<Assigned>| {
                (role.as_ref()).is_some_and(|r| r.given == Some(TakenBy::Message))
            };
            // Typed into the conversation, it is there from now on.
            if old.role.is_none() || typed(&old.role) || !typed(&record.role) {
                record.role = old.role;
            }
            record.transcript = record.transcript.or(old.transcript);
            record.usage = record.usage.or(old.usage);
            if !record.titled && !old.title.is_empty() {
                record.title = old.title;
                record.titled = old.titled;
            }
        }
        self.hidden
            .retain(|h| !h.is(&record.agent, &record.session));
        self.sessions.push(record);
        self.settle();
    }

    /// Whether the agent's own `title` would change what is kept.
    pub fn retitles(&self, agent: &str, session: &str, title: &str) -> bool {
        self.find(agent, session)
            .is_some_and(|r| !r.titled || r.title != title)
    }

    /// Takes the agent's own title of a session it has.
    pub fn retitle(&mut self, agent: &str, session: &str, title: &str) {
        if let Some(r) = self.sessions.iter_mut().find(|r| r.is(agent, session)) {
            title.clone_into(&mut r.title);
            r.titled = true;
        }
    }

    /// Names a session that has no name, as its first prompt is not
    /// stored. `titled`: the name is the agent's own.
    pub fn name(&mut self, agent: &str, session: &str, title: &str, titled: bool) {
        if let Some(r) = self
            .sessions
            .iter_mut()
            .find(|r| r.is(agent, session) && r.title.is_empty())
        {
            title.clone_into(&mut r.title);
            r.titled = titled;
        }
    }

    /// gf saw the session in one of its shells at `at`.
    pub fn seen(&mut self, agent: &str, session: &str, at: u64) {
        if let Some(r) = self.sessions.iter_mut().find(|r| r.is(agent, session)) {
            r.seen = r.seen.max(at);
        }
    }

    /// What the session took, as its conversation says now.
    pub fn used(&mut self, agent: &str, session: &str, usage: &Usage) {
        if let Some(r) = self.sessions.iter_mut().find(|r| r.is(agent, session)) {
            r.usage = Some(usage.clone());
        }
    }

    /// Takes a session the agent no longer has off the list.
    pub fn remove(&mut self, agent: &str, session: &str) {
        self.sessions.retain(|r| !r.is(agent, session));
    }

    /// Takes a session off the list for the user, until it gets a prompt in
    /// gf again.
    pub fn forget(&mut self, agent: &str, session: &str) {
        self.remove(agent, session);
        self.hidden.retain(|h| !h.is(agent, session));
        self.hidden.push(Hidden {
            agent: agent.to_owned(),
            session: session.to_owned(),
        });
        self.settle();
    }

    fn settle(&mut self) {
        self.sessions.sort_by_key(|r| std::cmp::Reverse(r.used));
        self.sessions.truncate(MAX_RECORDS);
        let extra = self.hidden.len().saturating_sub(MAX_HIDDEN);
        self.hidden.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn record(session: &str, title: &str, used: u64) -> Record {
        Record {
            agent: "claude".into(),
            session: session.into(),
            title: title.into(),
            titled: false,
            cwd: "/r".into(),
            transcript: None,
            used,
            seen: used,
            role: None,
            usage: None,
        }
    }

    #[test]
    fn a_session_keeps_the_role_it_began_with() {
        let role = |text: &str| Some(Assigned::written(text));
        let mut h = History::default();
        let mut first = record("a", "first", 1);
        first.role = role("Review.");
        h.prompted(first);
        let mut again = record("a", "second", 2);
        again.role = role("Something else.");
        h.prompted(again);
        h.prompted(record("a", "third", 3));
        assert_eq!(h.find("claude", "a").expect("a").role, role("Review."));
    }

    #[test]
    fn a_role_typed_into_a_session_since_is_the_one_it_has() {
        let role = |text: &str, given| {
            Some(Assigned {
                given,
                ..Assigned::written(text)
            })
        };
        let with = |used, role| Record {
            role,
            ..record("a", "x", used)
        };
        let typed = role("New.", Some(TakenBy::Message));
        for before in [None, Some(TakenBy::InstructionsDir)] {
            let mut h = History::default();
            h.prompted(with(1, role("Old.", before)));
            // Still to be typed.
            h.prompted(with(2, role("New.", None)));
            assert_eq!(h.find("claude", "a").expect("a").role, role("Old.", before));
            h.prompted(with(3, typed.clone()));
            h.prompted(with(4, role("Later.", Some(TakenBy::Message))));
            assert_eq!(h.find("claude", "a").expect("a").role, typed);
        }
    }

    fn ids(h: &History) -> Vec<&str> {
        h.iter().map(|r| r.session.as_str()).collect()
    }

    #[test]
    fn a_list_is_made_again_from_its_changes_even_where_some_were_made() {
        let mut h = History::default();
        for (id, used) in [("a", 1), ("b", 3), ("c", 2), ("x", 4), ("y", 5)] {
            h.prompted(record(id, id, used));
        }
        h.retitle("claude", "b", "Own title");
        h.forget("claude", "y");
        h.forget("claude", "x");
        let again = |mut from: History| {
            h.as_changes().for_each(|change| from.apply(&change));
            from
        };
        assert_eq!(again(History::default()), h);
        assert_eq!(again(h.clone()), h);
        let mut some = History::default();
        some.forget("claude", "x");
        some.prompted(record("c", "c", 2));
        assert_eq!(again(some), h);
    }

    #[test]
    fn a_prompt_puts_its_session_first_and_keeps_its_name_and_folder() {
        let mut h = History::default();
        h.prompted(record("a", "first", 1));
        h.prompted(record("b", "other", 2));
        let mut again = record("a", "second prompt", 3);
        again.cwd = "/r/sub".into();
        h.prompted(again);
        assert_eq!(ids(&h), ["a", "b"]);
        let a = h.find("claude", "a").expect("a");
        assert_eq!(
            (a.title.as_str(), a.cwd.as_path()),
            ("first", Path::new("/r"))
        );

        // The agent's own title wins, and a later prompt keeps it.
        assert!(h.retitles("claude", "a", "Own title"));
        h.retitle("claude", "a", "Own title");
        assert!(!h.retitles("claude", "a", "Own title"));
        h.prompted(record("a", "third prompt", 4));
        assert_eq!(h.find("claude", "a").expect("a").title, "Own title");
        assert!(!h.retitles("claude", "unknown", "x"));
        assert!(!h.retitles("codex", "a", "x"), "another agent's");
    }

    #[test]
    fn a_prompt_keeps_what_its_session_took() {
        let mut h = History::default();
        h.prompted(record("a", "x", 1));
        let usage = Usage {
            worked_ms: 5,
            ..Usage::default()
        };
        h.used("claude", "a", &usage);
        h.used("claude", "unknown", &usage);
        h.prompted(record("a", "x", 2));
        assert_eq!(h.find("claude", "a").expect("a").usage, Some(usage));
        assert_eq!(ids(&h), ["a"]);
    }

    #[test]
    fn an_id_that_could_be_a_command_is_not_kept() {
        let mut h = History::default();
        h.prompted(record("a; rm -rf ~", "x", 1));
        h.prompted(record("--help", "x", 1));
        assert_eq!(ids(&h), [""; 0]);
        let stored = History::from_parts(vec![record("--help", "x", 1)], Vec::new());
        assert_eq!(ids(&stored), [""; 0]);
    }

    #[test]
    fn the_oldest_go() {
        let mut h = History::default();
        for i in 0..=MAX_RECORDS as u64 {
            h.prompted(record(&format!("s{i}"), "x", i));
        }
        assert_eq!(h.iter().count(), MAX_RECORDS);
        assert!(h.find("claude", "s0").is_none(), "the oldest went");
    }

    #[test]
    fn only_a_session_without_a_name_is_named() {
        let mut h = History::default();
        h.prompted(record("a", "", 1));
        h.prompted(record("b", "its own", 1));
        for session in ["a", "b"] {
            h.name("claude", session, "found", false);
        }
        let title = |s: &str| h.find("claude", s).expect("kept").title.clone();
        assert_eq!((title("a"), title("b")), ("found".into(), "its own".into()));
    }

    #[test]
    fn a_forgotten_session_stays_hidden_until_it_gets_a_prompt() {
        let mut h = History::default();
        h.prompted(record("a", "x", 1));
        h.forget("claude", "a");
        // One found outside gf was never on this list.
        h.forget("claude", "b");

        let hidden = h
            .hidden()
            .map(|(a, s)| (a.to_owned(), s.to_owned()))
            .collect();
        let mut later = History::from_parts(Vec::new(), hidden);
        later.prompted(record("b", "x", 2));
        assert!(later.hides("claude", "a"));
        assert!(!later.hides("codex", "a"), "another agent's");
        assert!(!later.hides("claude", "b"), "in use again");
        later.prompted(record("a", "x", 3));
        assert!(!later.hides("claude", "a"));

        // One the agent deleted needs no hiding.
        later.remove("claude", "a");
        assert!(later.find("claude", "a").is_none() && !later.hides("claude", "a"));

        for i in 0..=MAX_HIDDEN {
            later.forget("claude", &format!("s{i}"));
        }
        assert_eq!(later.hidden().count(), MAX_HIDDEN);
        assert!(!later.hides("claude", "s0"), "the first one went");
    }
}
