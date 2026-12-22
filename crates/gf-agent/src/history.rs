//! The agent sessions gf saw in its shells, kept across restarts so one can
//! be continued: which agent, its session id, what it was about and where it
//! ran. The conversation itself stays with the agent.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::provider::valid_session;

/// Sessions kept; the ones unused the longest go first.
const MAX_RECORDS: usize = 200;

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

    /// A session got a prompt: it goes first. One seen before keeps its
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
        self.settle();
    }

    pub fn forget(&mut self, agent: &str, session: &str) {
        self.sessions.retain(|r| !r.is(agent, session));
    }

    fn settle(&mut self) {
        self.sessions.sort_by_key(|r| std::cmp::Reverse(r.used));
        self.sessions.truncate(MAX_RECORDS);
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
}
