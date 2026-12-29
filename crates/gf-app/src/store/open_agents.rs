//! The agents open in each running gf, to be continued by the next one. A
//! gf has a row of its own, so that two at once do not write over each
//! other's; a lock file says whether the gf of a row still runs. One that
//! starts takes the rows of those that are gone.

use std::collections::BTreeSet;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gf_agent::provider::valid_session;
use gf_store::{Collection, Key, KeyError, KeyReader, KeyWriter, Store, StoreError, WriteTx};
use serde::{Deserialize, Serialize};

use super::readable_rows;
use crate::app_state::{AgentTab, OpenAgent};

/// One for each gf with agents, and of those that ended until the next start
/// ([`take_left`]).
pub(super) const OPEN_AGENTS: Collection<RunKey, StoredAgents> = Collection::new("open-agents", 1);

/// This run of gf. The system lets go of the lock with the process, however
/// that ends.
#[derive(Debug)]
pub struct Run {
    id: String,
    lock: File,
}

/// Closing the file is not enough: a program that another thread starts just
/// then holds a copy of it for a moment, and the lock with it.
impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

impl Run {
    /// `dir` holds the lock files of the gfs that share a database.
    pub(crate) fn begin(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let id = format!("{:x}-{nanos:x}", std::process::id());
        // Locked before it has its name: a gf that starts meanwhile takes a
        // lock file that nobody holds for one of a gf that is gone.
        let new = dir.join(format!("{id}.new"));
        let lock = File::create(&new)?;
        lock.try_lock().map_err(io::Error::from)?;
        std::fs::rename(&new, lock_path(dir, &id))?;
        Ok(Self { id, lock })
    }
}

fn lock_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.lock"))
}

/// The lock file at `path`, held, when no gf holds it; `Err` when one does,
/// or that cannot be told.
fn take_over(path: &Path) -> Result<Option<File>, ()> {
    match File::open(path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock | TryLockError::Error(_)) => Err(()),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Hands `run` the agents of the gfs that are gone. They are its own in the
/// database from then on, so none is lost when it ends before it has
/// continued them, and no other gf continues them too.
pub(crate) fn take_left(store: &Store, dir: &Path, run: &Run) -> Result<Vec<AgentTab>, StoreError> {
    let rows = store.read(|tx| readable_rows(tx, &OPEN_AGENTS))?;
    // Held until the rows are taken.
    let gone: Vec<_> = rows
        .into_keys()
        .filter(|key| valid_session(&key.run))
        .filter_map(|key| {
            let lock = take_over(&lock_path(dir, &key.run)).ok()?;
            Some((key, lock))
        })
        .collect();
    let tabs = if gone.is_empty() {
        Vec::new()
    } else {
        store.write(|tx| {
            let mut rows = readable_rows(&tx.reading(), &OPEN_AGENTS)?;
            let mut left = Vec::new();
            for (key, _) in &gone {
                left.extend(rows.remove(key));
                tx.remove(&OPEN_AGENTS, key)?;
            }
            let elsewhere = rows.values().flat_map(StoredAgents::sessions).collect();
            let tabs = merged(left, elsewhere);
            put(tx, &run.id, &tabs)?;
            Ok::<_, StoreError>(tabs)
        })?
    };
    drop(gone);
    sweep(dir);
    Ok(tabs)
}

/// The agents of several rows as one list, without the sessions that are
/// `elsewhere` or were listed before.
fn merged(left: Vec<StoredAgents>, elsewhere: BTreeSet<(String, String)>) -> Vec<AgentTab> {
    let mut seen = elsewhere;
    let mut tabs: Vec<AgentTab> = Vec::new();
    for mut tab in left.into_iter().flat_map(StoredAgents::into_tabs) {
        tab.agents
            .retain(|a| seen.insert((a.agent.clone(), a.session.clone())));
        if tab.agents.is_empty() {
            continue;
        }
        match tabs.iter_mut().find(|t| t.path == tab.path) {
            Some(there) => {
                there.shown |= tab.shown;
                there.agents.extend(tab.agents);
            }
            None => tabs.push(tab),
        }
    }
    tabs
}

/// Removes the lock files of the gfs that are gone.
fn sweep(dir: &Path) {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    for path in files.map(|entry| entry.path()) {
        if path.extension().is_some_and(|e| e == "lock")
            && let Ok(Some(_held)) = take_over(&path)
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Writes the agents open in `run`; one with none has no row.
pub(crate) fn write(tx: &mut WriteTx<'_>, run: &Run, tabs: &[AgentTab]) -> Result<(), StoreError> {
    put(tx, &run.id, tabs)
}

fn put(tx: &mut WriteTx<'_>, run: &str, tabs: &[AgentTab]) -> Result<(), StoreError> {
    let key = RunKey {
        run: run.to_owned(),
    };
    let stored = StoredAgents::new(tabs);
    if stored.tabs.is_empty() {
        tx.remove(&OPEN_AGENTS, &key)?;
        return Ok(());
    }
    tx.put(&OPEN_AGENTS, &key, &stored)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct RunKey {
    run: String,
}

impl Key for RunKey {
    fn write(&self, w: &mut KeyWriter) {
        w.text(&self.run);
    }

    fn read(r: &mut KeyReader<'_>) -> Result<Self, KeyError> {
        Ok(Self { run: r.text()? })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct StoredAgents {
    tabs: Vec<StoredTab>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredTab {
    path: PathBuf,
    shown: bool,
    agents: Vec<StoredAgent>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredAgent {
    agent: String,
    session: String,
    cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transcript: Option<PathBuf>,
    front: bool,
    beside: bool,
}

impl StoredAgents {
    /// Without the paths that are not UTF-8, which cannot be stored.
    fn new(tabs: &[AgentTab]) -> Self {
        let storable = |path: &Path| path.to_str().is_some();
        let tabs = tabs
            .iter()
            .filter(|tab| storable(&tab.path))
            .map(|tab| StoredTab {
                path: tab.path.clone(),
                shown: tab.shown,
                agents: (tab.agents.iter())
                    .filter(|a| storable(&a.cwd))
                    .map(|a| StoredAgent {
                        agent: a.agent.clone(),
                        session: a.session.clone(),
                        cwd: a.cwd.clone(),
                        transcript: a.transcript.clone().filter(|t| storable(t)),
                        front: a.front,
                        beside: a.beside,
                    })
                    .collect(),
            })
            .filter(|tab| !tab.agents.is_empty())
            .collect();
        Self { tabs }
    }

    fn sessions(&self) -> impl Iterator<Item = (String, String)> {
        let agents = self.tabs.iter().flat_map(|tab| &tab.agents);
        agents.map(|a| (a.agent.clone(), a.session.clone()))
    }

    fn into_tabs(self) -> impl Iterator<Item = AgentTab> {
        self.tabs.into_iter().map(|tab| AgentTab {
            path: tab.path,
            shown: tab.shown,
            agents: (tab.agents.into_iter())
                .map(|a| OpenAgent {
                    agent: a.agent,
                    session: a.session,
                    cwd: a.cwd,
                    transcript: a.transcript,
                    front: a.front,
                    beside: a.beside,
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gf {
        store: Store,
        runs: PathBuf,
    }

    impl Gf {
        fn at(dir: &Path) -> Self {
            Self {
                store: Store::new(dir.join("store.redb")),
                runs: dir.join("runs"),
            }
        }

        fn start(&self) -> (Run, Vec<AgentTab>) {
            let run = Run::begin(&self.runs).expect("run");
            let left = take_left(&self.store, &self.runs, &run).expect("left");
            (run, left)
        }

        fn write(&self, run: &Run, tabs: &[AgentTab]) {
            self.store.write(|tx| write(tx, run, tabs)).expect("write");
        }

        fn rows(&self) -> usize {
            let rows = self.store.read(|tx| readable_rows(tx, &OPEN_AGENTS));
            rows.expect("rows").len()
        }
    }

    fn tab(path: &str, sessions: &[&str]) -> AgentTab {
        AgentTab {
            path: path.into(),
            shown: false,
            agents: (sessions.iter())
                .map(|session| OpenAgent {
                    agent: "claude".into(),
                    session: (*session).into(),
                    cwd: path.into(),
                    transcript: None,
                    front: false,
                    beside: false,
                })
                .collect(),
        }
    }

    #[test]
    fn the_next_gf_takes_what_one_that_is_gone_left_and_only_once() {
        let dir = tempfile::tempdir().expect("dir");
        let gf = Gf::at(dir.path());
        let (first, left) = gf.start();
        assert!(left.is_empty());
        let mut open = vec![tab("/a", &["s1", "s2"]), tab("/b", &["s3"])];
        open[0].shown = true;
        open[0].agents[1].front = true;
        open[0].agents[1].beside = true;
        open[1].agents[0].transcript = Some("/t/s3.jsonl".into());
        gf.write(&first, &open);

        // It still runs: another gf beside it leaves its agents alone.
        let (beside, left) = gf.start();
        assert!(left.is_empty());

        drop(first);
        let (next, left) = gf.start();
        assert_eq!(left, open);
        let (_other, left) = gf.start();
        assert!(left.is_empty(), "they are the second one's now");

        // It ended before it had continued them.
        drop((beside, next));
        assert_eq!(gf.start().1, open);
    }

    /// Seen in tests: they start programs at any time, next to one that ends
    /// its gf and starts the next.
    #[test]
    fn a_gf_that_ended_is_gone_though_a_child_still_has_its_files() {
        let dir = tempfile::tempdir().expect("dir");
        let gf = Gf::at(dir.path());
        let (first, _) = gf.start();
        let open = [tab("/a", &["s1"])];
        gf.write(&first, &open);
        // What a fork gives the child.
        let _copy = first.lock.try_clone().expect("copy");
        drop(first);
        assert_eq!(gf.start().1, open);
    }

    #[test]
    fn a_session_that_runs_in_another_gf_is_not_continued() {
        let dir = tempfile::tempdir().expect("dir");
        let gf = Gf::at(dir.path());
        let (one, _) = gf.start();
        let (two, _) = gf.start();
        let (three, _) = gf.start();
        gf.write(&one, &[tab("/a", &["s1", "s2"])]);
        gf.write(&two, &[tab("/a", &["s2", "s3"])]);
        gf.write(&three, &[tab("/c", &["s1"])]);
        drop((one, two));
        let (_run, left) = gf.start();
        assert_eq!(left.len(), 1, "one tab for both: {left:?}");
        let mut sessions: Vec<_> = left[0].agents.iter().map(|a| &a.session).collect();
        sessions.sort_unstable();
        assert_eq!(sessions, ["s2", "s3"]);
    }

    #[test]
    fn a_gf_without_agents_leaves_no_row_and_no_lock_behind() {
        let dir = tempfile::tempdir().expect("dir");
        let gf = Gf::at(dir.path());
        let (run, _) = gf.start();
        gf.write(&run, &[tab("/a", &["s1"])]);
        assert_eq!(gf.rows(), 1);
        gf.write(&run, &[]);
        assert_eq!(gf.rows(), 0);
        drop(run);
        let _run = gf.start();
        let files = std::fs::read_dir(&gf.runs).expect("runs").count();
        assert_eq!(files, 1, "only the one that runs");
    }
}
