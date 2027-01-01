//! The agent sessions in the database. The rules of the list (what a change
//! does, how long it gets) are [`History`]'s; this keeps its rows.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gf_agent::history::{Change, History, Record};
use gf_agent::role::{Assigned, TakenBy};
use gf_agent::usage::Usage;
use gf_store::{
    Collection, Key, KeyError, KeyReader, KeyWriter, ReadTx, Store, StoreError, WriteTx,
};
use serde::{Deserialize, Serialize};

use super::readable_rows;

/// At most 200, the last used: `History::settle`.
pub(super) const SESSIONS: Collection<SessionKey, StoredSession> =
    Collection::new("agent-sessions", 1);

/// At most 1000, the last forgotten: `History::settle`.
pub(super) const HIDDEN: Collection<SessionKey, HiddenSession> =
    Collection::new("agent-sessions-hidden", 1);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SessionKey {
    agent: String,
    session: String,
}

impl SessionKey {
    fn new(agent: &str, session: &str) -> Self {
        Self {
            agent: agent.to_owned(),
            session: session.to_owned(),
        }
    }
}

impl Key for SessionKey {
    fn write(&self, w: &mut KeyWriter) {
        w.text(&self.agent).text(&self.session);
    }

    fn read(r: &mut KeyReader<'_>) -> Result<Self, KeyError> {
        Ok(Self {
            agent: r.text()?,
            session: r.text()?,
        })
    }
}

/// A [`Record`] without what its key says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct StoredSession {
    /// The agent's own title; empty when a prompt named the session, as
    /// prompts are never stored.
    #[serde(default)]
    title: String,
    #[serde(default)]
    titled: bool,
    cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transcript: Option<PathBuf>,
    used_secs: u64,
    #[serde(default)]
    seen_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<StoredRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<StoredUsage>,
}

/// [`Usage`] as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StoredUsage {
    began_secs: u64,
    worked_ms: u64,
    tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost_nanos: Option<u64>,
    read_bytes: u64,
}

/// [`Assigned`] as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StoredRole {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    given: Option<TakenBy>,
}

impl StoredSession {
    fn new(record: &Record) -> Self {
        Self {
            title: if record.titled {
                record.title.clone()
            } else {
                String::new()
            },
            titled: record.titled,
            cwd: record.cwd.clone(),
            transcript: record.transcript.clone(),
            used_secs: record.used,
            seen_secs: record.seen,
            role: record.role.as_ref().map(|role| StoredRole {
                id: role.id.clone(),
                name: role.name.clone(),
                instructions: role.instructions.clone(),
                given: role.given,
            }),
            usage: record.usage.as_ref().map(|usage| StoredUsage {
                began_secs: usage.began,
                worked_ms: usage.worked_ms,
                tokens: usage.tokens,
                cost_nanos: usage.cost_nanos,
                read_bytes: usage.read_bytes,
            }),
        }
    }

    fn record(&self, key: &SessionKey) -> Record {
        Record {
            agent: key.agent.clone(),
            session: key.session.clone(),
            title: self.title.clone(),
            titled: self.titled,
            cwd: self.cwd.clone(),
            transcript: self.transcript.clone(),
            used: self.used_secs,
            seen: self.seen_secs,
            role: self.role.as_ref().map(|role| Assigned {
                id: role.id.clone(),
                name: role.name.clone(),
                instructions: role.instructions.clone(),
                given: role.given,
            }),
            usage: self.usage.as_ref().map(|usage| Usage {
                began: usage.began_secs,
                worked_ms: usage.worked_ms,
                tokens: usage.tokens,
                cost_nanos: usage.cost_nanos,
                read_bytes: usage.read_bytes,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct HiddenSession {
    /// Unix milliseconds; later for each one forgotten after another, so
    /// the order is kept.
    forgotten_ms: u64,
}

/// The sessions as stored, without those the agents deleted.
pub(crate) fn load(store: &Store) -> Result<History, StoreError> {
    let rows = store.read(Rows::read)?;
    Ok(rows.history(&rows.gone()))
}

/// The conversations of stored sessions that the agents deleted. Looks at
/// their files, so it is left out of the write, which every gf waits for.
pub(crate) fn gone(store: &Store) -> Result<HashSet<PathBuf>, StoreError> {
    store.read(|tx| Rows::read(tx).map(|rows| rows.gone()))
}

/// Makes `changes` to the list as it is stored now; `gone` is [`gone`]'s.
pub(crate) fn apply<'a>(
    tx: &mut WriteTx<'_>,
    gone: &HashSet<PathBuf>,
    changes: impl IntoIterator<Item = &'a Change>,
) -> Result<(), StoreError> {
    let rows = Rows::read(&tx.reading())?;
    let mut history = rows.history(gone);
    for change in changes {
        history.apply(change);
    }
    rows.write(tx, &history)
}

#[cfg(test)]
fn update(store: &Store, changes: &[Change]) -> Result<(), StoreError> {
    let gone = gone(store)?;
    store.write(|tx| apply(tx, &gone, changes))
}

/// The rows that can be read; one that cannot is taken as not there.
struct Rows {
    sessions: BTreeMap<SessionKey, StoredSession>,
    hidden: BTreeMap<SessionKey, HiddenSession>,
}

impl Rows {
    fn read(tx: &ReadTx<'_>) -> Result<Self, StoreError> {
        Ok(Self {
            sessions: readable_rows(tx, &SESSIONS)?,
            hidden: readable_rows(tx, &HIDDEN)?,
        })
    }

    /// The conversations the agents deleted since.
    fn gone(&self) -> HashSet<PathBuf> {
        self.sessions
            .iter()
            .map(|(key, stored)| stored.record(key))
            .filter(Record::gone)
            .filter_map(|record| record.transcript)
            .collect()
    }

    fn history(&self, gone: &HashSet<PathBuf>) -> History {
        let sessions = self
            .sessions
            .iter()
            .filter(|(_, s)| s.transcript.as_ref().is_none_or(|t| !gone.contains(t)))
            .map(|(key, stored)| stored.record(key))
            .collect();
        let mut hidden: Vec<_> = self.hidden.iter().collect();
        hidden.sort_by_key(|(_, h)| h.forgotten_ms);
        let hidden = hidden
            .into_iter()
            .map(|(key, _)| (key.agent.clone(), key.session.clone()))
            .collect();
        History::from_parts(sessions, hidden)
    }

    /// Writes what `history` changes in these rows. A session with a path
    /// that is not UTF-8 cannot be stored: it is left out, so that it does
    /// not fail every write after it.
    fn write(&self, tx: &mut WriteTx<'_>, history: &History) -> Result<(), StoreError> {
        let mut unstorable = 0;
        for record in history.iter() {
            let mut paths = std::iter::once(&record.cwd).chain(&record.transcript);
            if paths.any(|path| path.to_str().is_none()) {
                unstorable += 1;
                continue;
            }
            let key = SessionKey::new(&record.agent, &record.session);
            let new = StoredSession::new(record);
            if self.sessions.get(&key) != Some(&new) {
                tx.put(&SESSIONS, &key, &new)?;
            }
        }
        if unstorable > 0 {
            tracing::warn!(
                rows = unstorable,
                "agent sessions with a path that is not UTF-8 are not stored"
            );
        }
        for key in self.sessions.keys() {
            if history.find(&key.agent, &key.session).is_none() {
                tx.remove(&SESSIONS, key)?;
            }
        }

        let mut latest = self.hidden.values().map(|h| h.forgotten_ms).max();
        for (agent, session) in history.hidden() {
            let key = SessionKey::new(agent, session);
            if self.hidden.contains_key(&key) {
                continue;
            }
            let after = latest.map_or(0, |ms| ms.saturating_add(1));
            let forgotten_ms = now_ms().max(after);
            latest = Some(forgotten_ms);
            tx.put(&HIDDEN, &key, &HiddenSession { forgotten_ms })?;
        }
        for key in self.hidden.keys() {
            if !history.hides(&key.agent, &key.session) {
                tx.remove(&HIDDEN, key)?;
            }
        }
        Ok(())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests;
