//! The agent sessions gf saw in its shells, kept across restarts so one can
//! be continued: which agent, its session id, what it was about and where it
//! ran. The conversation itself stays with the agent.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::provider::valid_session;

/// Sessions kept; the ones unused the longest go first.
const MAX_RECORDS: usize = 200;
/// Forgotten sessions remembered as such; the ones forgotten first go first.
const MAX_HIDDEN: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The agent's provider key (`claude`).
    pub agent: String,
    /// Its session id.
    pub session: String,
    /// What it is about: the agent's own title, else its first prompt.
    #[serde(default)]
    pub title: String,
    /// `title` is the agent's own.
    #[serde(default)]
    pub titled: bool,
    /// The folder it ran in when first seen. Claude Code finds a session
    /// only from there.
    pub cwd: PathBuf,
    /// The agent's file of the conversation, when it told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
    /// When it last got a prompt (Unix seconds).
    pub used: u64,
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

/// The sessions, the last used first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    sessions: Vec<Record>,
    /// Sessions the user took off the list: the agent still has them, so
    /// [`crate::outside`] would find them again. The last one is the latest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden: Vec<Hidden>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Reads the file; none yet is an empty history. Sessions the agent
    /// deleted are left out.
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = match std::fs::read(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut history: Self = serde_json::from_slice(&text)?;
        history
            .sessions
            .retain(|r| valid_session(&r.session) && !r.gone());
        history.settle();
        Ok(history)
    }

    /// Writes the file whole or not at all, readable by the user only.
    /// Prompts are never written: a session named by one is saved without
    /// a name.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut kept = self.clone();
        for record in kept.sessions.iter_mut().filter(|r| !r.titled) {
            record.title.clear();
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec_pretty(&kept)?)?;
        file.persist(path)?;
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Record> {
        self.sessions.iter()
    }

    pub fn find(&self, agent: &str, session: &str) -> Option<&Record> {
        self.sessions.iter().find(|r| r.is(agent, session))
    }

    /// Whether the user took the session off the list.
    pub fn hides(&self, agent: &str, session: &str) -> bool {
        self.hidden.iter().any(|h| h.is(agent, session))
    }

    /// A session got a prompt: it goes first, forgotten before or not. One seen before keeps its
    /// folder, and its title unless `record` has the agent's own.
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
            record.transcript = record.transcript.or(old.transcript);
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

    /// Adds the sessions of `older` it does not have.
    pub fn merge(&mut self, older: Self) {
        for record in older.sessions {
            if self.find(&record.agent, &record.session).is_none() {
                self.sessions.push(record);
            }
        }
        let mut hidden = older.hidden;
        hidden.retain(|h| self.find(&h.agent, &h.session).is_none());
        hidden.append(&mut self.hidden);
        self.hidden = hidden;
        self.settle();
    }

    /// Takes a session the agent no longer has off the list.
    pub fn remove(&mut self, agent: &str, session: &str) {
        self.sessions.retain(|r| !r.is(agent, session));
    }

    /// Takes a session off the list for the user, until it gets a prompt in
    /// gf again.
    pub fn forget(&mut self, agent: &str, session: &str) {
        self.remove(agent, session);
        if !self.hides(agent, session) {
            self.hidden.push(Hidden {
                agent: agent.to_owned(),
                session: session.to_owned(),
            });
        }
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
        }
    }

    fn ids(h: &History) -> Vec<&str> {
        h.iter().map(|r| r.session.as_str()).collect()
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
    fn an_id_that_could_be_a_command_is_not_kept() {
        let mut h = History::default();
        h.prompted(record("a; rm -rf ~", "x", 1));
        h.prompted(record("--help", "x", 1));
        assert_eq!(ids(&h), [""; 0]);
    }

    #[test]
    fn it_survives_a_restart_without_the_sessions_the_agent_deleted() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("data/agent-sessions.json");
        assert_eq!(History::load(&path).expect("none yet"), History::default());
        let kept = dir.path().join("kept.jsonl");
        std::fs::write(&kept, "").expect("transcript");
        let mut h = History::default();
        let mut a = record("a", "로그인", 1);
        a.titled = true;
        a.transcript = Some(kept);
        h.prompted(a);
        let mut b = record("b", "gone", 2);
        b.transcript = Some(dir.path().join("deleted.jsonl"));
        h.prompted(b);
        h.save(&path).expect("save");
        let loaded = History::load(&path).expect("load");
        assert_eq!(ids(&loaded), ["a"]);
        assert_eq!(loaded.find("claude", "a"), h.find("claude", "a"));

        // A name taken from a prompt stays in memory.
        h.prompted(record("c", "my secret prompt", 3));
        h.save(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("text");
        assert!(
            text.contains("로그인") && !text.contains("secret"),
            "{text}"
        );
        let loaded = History::load(&path).expect("load");
        assert_eq!(loaded.find("claude", "c").expect("c").title, "");

        std::fs::write(&path, "not json").expect("write");
        assert!(History::load(&path).is_err());
    }

    #[test]
    fn what_was_kept_before_is_added_behind_and_the_oldest_go() {
        let mut older = History::default();
        for i in 0..MAX_RECORDS as u64 {
            older.prompted(record(&format!("s{i}"), "old", i));
        }
        let mut h = History::default();
        h.prompted(record("s5", "new", 1000));
        h.prompted(record("now", "new", 1001));
        h.merge(older);
        assert_eq!(h.iter().count(), MAX_RECORDS);
        assert_eq!(&ids(&h)[..2], ["now", "s5"]);
        assert_eq!(h.find("claude", "s5").expect("s5").title, "new");
        assert!(h.find("claude", "s0").is_none(), "the oldest went");
        h.forget("claude", "now");
        assert!(h.find("claude", "now").is_none());
    }

    #[test]
    fn a_forgotten_session_stays_hidden_until_it_gets_a_prompt() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("agent-sessions.json");
        let mut h = History::default();
        h.prompted(record("a", "x", 1));
        h.forget("claude", "a");
        // One found outside gf was never on this list.
        h.forget("claude", "b");
        h.save(&path).expect("save");

        let mut later = History::default();
        later.prompted(record("b", "x", 2));
        later.merge(History::load(&path).expect("load"));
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
        assert_eq!(later.hidden.len(), MAX_HIDDEN);
        assert!(!later.hides("claude", "s0"), "the first one went");
    }
}
