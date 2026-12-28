//! The agent sessions gf saw in its shells, kept across restarts so one can
//! be continued: which agent, its session id, what it was about and where it
//! ran. The conversation itself stays with the agent.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
    /// When gf last saw it at work in one of its shells (Unix seconds): the
    /// agent's file changed after that was changed elsewhere.
    #[serde(default)]
    pub seen: u64,
    /// The role it was started with, to be given again when it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<crate::role::Assigned>,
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

/// One change to the list. Kept until written, as the file is shared with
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
    /// [`History::remove`].
    Removed { agent: String, session: String },
    /// [`History::forget`].
    Forgotten { agent: String, session: String },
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

    /// Makes `changes` to the file as it is now, one gf at a time. A file
    /// that does not read as a history is set aside, not written over; one
    /// that cannot be read stays as it is, and the changes are to be tried
    /// again.
    pub fn update(path: &Path, changes: &[Change]) -> io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        // Beside the file, which is replaced with every write. The lock goes
        // with the handle.
        let lock = std::fs::File::create(path.with_extension("lock"))?;
        match lock.lock() {
            Err(e) if e.kind() != io::ErrorKind::Unsupported => return Err(e),
            _ => {}
        }
        let mut history = match Self::load(path) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) =>
            {
                set_aside(path)?;
                Self::default()
            }
            read => read?,
        };
        for change in changes {
            history.apply(change);
        }
        history.save(path)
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
            Change::Removed { agent, session } => self.remove(agent, session),
            Change::Forgotten { agent, session } => self.forget(agent, session),
        }
    }

    /// Writes the file whole or not at all, readable by the user only.
    /// Prompts are never written: a session named by one is saved without
    /// a name.
    fn save(&self, path: &Path) -> io::Result<()> {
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
    /// folder and the role it began with, and its title unless `record` has the agent's own.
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
            record.role = old.role;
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

    /// Names a session that has no name, as its first prompt is not in the
    /// file. `titled`: the name is the agent's own.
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

/// Moves a file that does not read as a history out of the way.
fn set_aside(path: &Path) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::fs::rename(path, path.with_extension(format!("unreadable-{now}.json")))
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
            seen: used,
            role: None,
        }
    }

    #[test]
    fn a_session_keeps_the_role_it_began_with() {
        let role = |text: &str| Some(crate::role::Assigned::written(text));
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
    fn the_oldest_go() {
        let mut h = History::default();
        for i in 0..=MAX_RECORDS as u64 {
            h.prompted(record(&format!("s{i}"), "x", i));
        }
        assert_eq!(h.iter().count(), MAX_RECORDS);
        assert!(h.find("claude", "s0").is_none(), "the oldest went");
    }

    fn forgotten(session: &str) -> Change {
        Change::Forgotten {
            agent: "claude".into(),
            session: session.into(),
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("dir")
            .map(|e| e.expect("entry").file_name().into_string().expect("name"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn two_gfs_keep_each_others_sessions() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("agent-sessions.json");
        let update = |changes: &[Change]| History::update(&path, changes).expect("update");
        update(&[
            Change::Prompted(record("old", "x", 1)),
            Change::Prompted(record("both", "x", 2)),
        ]);
        // Both have read the two. One adds a session and forgets one, then
        // the other writes.
        update(&[Change::Prompted(record("a", "x", 3)), forgotten("old")]);
        update(&[
            Change::Prompted(record("b", "x", 4)),
            // Forgotten meanwhile: a title or a look does not bring it back.
            Change::Retitled {
                agent: "claude".into(),
                session: "old".into(),
                title: "New".into(),
            },
            Change::Seen {
                agent: "claude".into(),
                session: "old".into(),
                at: 9,
            },
        ]);
        let kept = History::load(&path).expect("load");
        assert_eq!(ids(&kept), ["b", "a", "both"]);
        assert!(kept.hides("claude", "old"));
        // A prompt does.
        update(&[Change::Prompted(record("old", "x", 5))]);
        assert_eq!(ids(&History::load(&path).expect("load"))[0], "old");
    }

    #[test]
    fn updates_at_the_same_time_are_all_kept() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("agent-sessions.json");
        std::thread::scope(|threads| {
            for i in 0..16 {
                let path = &path;
                threads.spawn(move || {
                    let change = Change::Prompted(record(&format!("s{i}"), "x", i));
                    History::update(path, &[change]).expect("update");
                });
            }
        });
        assert_eq!(History::load(&path).expect("load").iter().count(), 16);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        // One entry lacks a field; cut short.
        for text in [
            r#"{"sessions": [{"agent": "claude"}]}"#,
            r#"{"sessions": ["#,
        ] {
            let dir = tempfile::tempdir().expect("dir");
            let path = dir.path().join("agent-sessions.json");
            std::fs::write(&path, text).expect("write");
            assert!(History::load(&path).is_err());
            let change = Change::Prompted(record("a", "x", 1));
            History::update(&path, std::slice::from_ref(&change)).expect("update");
            assert_eq!(ids(&History::load(&path).expect("load")), ["a"]);
            let names = names(dir.path());
            let aside = names.iter().find(|n| n.contains("unreadable"));
            let aside = dir.path().join(aside.expect("set aside"));
            assert_eq!(std::fs::read_to_string(aside).expect("read"), text);
        }
        // Not a file at all: nothing is moved, and the caller tries again.
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("agent-sessions.json");
        std::fs::create_dir(&path).expect("in the way");
        assert!(History::update(&path, &[forgotten("a")]).is_err());
        assert!(path.is_dir());
        assert!(names(dir.path()).iter().all(|n| !n.contains("unreadable")));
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
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("agent-sessions.json");
        let mut h = History::default();
        h.prompted(record("a", "x", 1));
        h.forget("claude", "a");
        // One found outside gf was never on this list.
        h.forget("claude", "b");
        h.save(&path).expect("save");

        let mut later = History::load(&path).expect("load");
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
        assert_eq!(later.hidden.len(), MAX_HIDDEN);
        assert!(!later.hides("claude", "s0"), "the first one went");
    }
}
