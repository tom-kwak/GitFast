//! The one thread that reads and writes the database after the start. A
//! `std::thread` and not `spawn_blocking`: the async runtime waits for the
//! latter when gf quits, and a write can wait 5 s for another gf's.
//!
//! It is started by the first call that needs it and ends when the [`Writer`]
//! is dropped. Changes are written in the order they were sent; what has
//! gathered meanwhile goes in one transaction, and what failed goes with the
//! next one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use gf_agent::history::History;
use gf_agent::limits::Limits;
use gf_store::{Store, StoreError};
use tokio::sync::oneshot;

use crate::app_state::{AgentTab, Change};
use crate::store::open_agents::{self, Run};
use crate::store::{agent_limits, agent_sessions, app_state, worktree_order};

/// How one write went.
#[derive(Debug, Clone, Default)]
pub struct Written {
    /// The database failed; the changes are kept for the next write.
    pub(super) store: Option<StoreError>,
    /// A file in a git folder was not written; said once until it is.
    pub(super) file: Option<String>,
}

impl Written {
    /// The thread is gone: nothing is written any more.
    pub(super) fn stopped() -> Self {
        Self {
            store: Some(stopped()),
            file: None,
        }
    }
}

pub(super) fn stopped() -> StoreError {
    StoreError::Other("the thread that writes gf's local data stopped".to_owned())
}

enum Command {
    LoadSessions(oneshot::Sender<Result<History, StoreError>>),
    TakeAgents(PathBuf, oneshot::Sender<Taken>),
    /// See [`agent_limits::look`]: the agent, and the time.
    LookAtLimits(&'static str, u64, oneshot::Sender<(Option<Limits>, bool)>),
    Write(Vec<Change>, oneshot::Sender<Written>),
    /// Writes these and what failed before, then says so.
    Flush(Vec<Change>, mpsc::Sender<()>),
    #[cfg(test)]
    Panic,
}

/// This run of gf, and the agents that those before it left open.
#[derive(Debug, Clone)]
pub struct Taken {
    /// `None`: it has no lock file, so another gf would take it for gone and
    /// continue its agents. They are not written then.
    pub(super) run: Option<Arc<Run>>,
    pub(super) tabs: Vec<AgentTab>,
    pub(super) error: Option<StoreError>,
}

impl Taken {
    pub(super) fn failed(error: StoreError) -> Self {
        Self {
            run: None,
            tabs: Vec::new(),
            error: Some(error),
        }
    }

    fn take(store: &Store, runs: &Path) -> Self {
        let run = match Run::begin(runs) {
            Ok(run) => run,
            Err(error) => return Self::failed(error.into()),
        };
        let (tabs, error) = match open_agents::take_left(store, runs, &run) {
            Ok(tabs) => (tabs, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        Self {
            run: Some(Arc::new(run)),
            tabs,
            error,
        }
    }
}

#[derive(Debug)]
pub(super) struct Writer {
    store: Store,
    thread: Option<(mpsc::Sender<Command>, JoinHandle<()>)>,
    /// Writes sent and not yet tried.
    untried: Arc<AtomicUsize>,
}

impl Writer {
    pub(super) fn new(store: Store) -> Self {
        Self {
            store,
            thread: None,
            untried: Arc::default(),
        }
    }

    /// See [`Store::take_set_aside`].
    pub(super) fn take_set_aside(&self) -> Option<PathBuf> {
        self.store.take_set_aside()
    }

    /// Whether a write is running or waits to be tried. One that failed and
    /// waits for the next does not count: with a database that stays shut,
    /// that would hold up every logout.
    pub(super) fn busy(&self) -> bool {
        self.untried.load(Ordering::SeqCst) > 0
            && self.thread.as_ref().is_some_and(|(_, t)| !t.is_finished())
    }

    /// The stored agent sessions; the receiver fails if the thread is gone.
    pub(super) fn load_sessions(&mut self) -> oneshot::Receiver<Result<History, StoreError>> {
        let (reply, read) = oneshot::channel();
        self.send(Command::LoadSessions(reply));
        read
    }

    /// See [`open_agents::take_left`]; `runs` is its folder.
    pub(super) fn take_agents(&mut self, runs: PathBuf) -> oneshot::Receiver<Taken> {
        let (reply, taken) = oneshot::channel();
        self.send(Command::TakeAgents(runs, reply));
        taken
    }

    /// See [`agent_limits::look`]. With the database failing, nobody asks.
    pub(super) fn look_at_limits(
        &mut self,
        agent: &'static str,
        now: u64,
    ) -> oneshot::Receiver<(Option<Limits>, bool)> {
        let (reply, looked) = oneshot::channel();
        self.send(Command::LookAtLimits(agent, now, reply));
        looked
    }

    pub(super) fn write(&mut self, changes: Vec<Change>) -> oneshot::Receiver<Written> {
        let (reply, written) = oneshot::channel();
        self.untried.fetch_add(1, Ordering::SeqCst);
        self.send(Command::Write(changes, reply));
        written
    }

    /// Writes `changes` and what failed before, waiting at most `limit`.
    /// The thread is not joined: redb stays whole if the process ends in
    /// the middle of a write.
    pub(super) fn flush(&mut self, changes: Vec<Change>, limit: Duration) {
        if self.thread.is_none() && changes.is_empty() {
            return;
        }
        let (done, wait) = mpsc::channel();
        self.send(Command::Flush(changes, done));
        // Fails at once when the thread is gone.
        if wait.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
            tracing::warn!("local data was not all written before quitting");
        }
    }

    #[cfg(test)]
    pub(super) fn panic(&mut self) {
        self.send(Command::Panic);
    }

    /// A command that cannot be sent is dropped, and its reply with it.
    fn send(&mut self, command: Command) {
        if self.thread.is_none() {
            let (sender, commands) = mpsc::channel();
            let (store, untried) = (self.store.clone(), Arc::clone(&self.untried));
            let spawned = std::thread::Builder::new()
                .name("gf-store".to_owned())
                .spawn(move || run(&store, &commands, &untried));
            match spawned {
                Ok(thread) => self.thread = Some((sender, thread)),
                Err(error) => tracing::warn!(%error, "the writing thread did not start"),
            }
        }
        if let Some((sender, _)) = &self.thread
            && sender.send(command).is_err()
        {
            tracing::warn!("the writing thread is gone");
        }
    }
}

/// What has not been written yet.
#[derive(Default)]
struct Unwritten {
    rows: Vec<Change>,
    /// Worktree orders by common git folder.
    files: BTreeMap<PathBuf, Vec<PathBuf>>,
    /// The folders whose failing was said already.
    reported: BTreeSet<PathBuf>,
}

impl Unwritten {
    fn add(&mut self, change: Change) {
        match change {
            Change::WorktreeOrder { common_dir, order } => {
                self.files.insert(common_dir, order);
            }
            // Only the latest of these counts.
            Change::Layout(_) => {
                self.rows.retain(|c| !matches!(c, Change::Layout(_)));
                self.rows.push(change);
            }
            Change::Tabs(_) => {
                self.rows.retain(|c| !matches!(c, Change::Tabs(_)));
                self.rows.push(change);
            }
            Change::OpenAgents(..) => {
                self.rows.retain(|c| !matches!(c, Change::OpenAgents(..)));
                self.rows.push(change);
            }
            change => self.rows.push(change),
        }
    }

    /// Tries everything. The files and the database do not hold each other
    /// up; each keeps what it could not write.
    fn write(&mut self, store: &Store) -> Written {
        let mut written = Written::default();
        let reported = &mut self.reported;
        self.files.retain(|common_dir, order| {
            let Err(error) = worktree_order::save(common_dir, order) else {
                reported.remove(common_dir);
                return false;
            };
            // With the repository gone, there is nothing to keep it for.
            if matches!(common_dir.try_exists(), Ok(false)) {
                reported.remove(common_dir);
                return false;
            }
            tracing::warn!(%error, "worktree order not saved");
            if reported.insert(common_dir.clone()) {
                written.file = Some(error.to_string());
            }
            true
        });
        if !self.rows.is_empty() {
            match write_rows(store, &self.rows) {
                Ok(()) => self.rows.clear(),
                Err(error) => written.store = Some(error),
            }
        }
        written
    }
}

fn write_rows(store: &Store, changes: &[Change]) -> Result<(), StoreError> {
    let sessions = || {
        changes
            .iter()
            .filter_map(|c| match c {
                Change::Sessions(changes) => Some(changes),
                _ => None,
            })
            .flatten()
    };
    let any_sessions = sessions().next().is_some();
    let gone = if any_sessions {
        agent_sessions::gone(store)?
    } else {
        Default::default()
    };
    store.write(|tx| {
        for change in changes {
            match change {
                Change::OpenAgents(run, tabs) => open_agents::write(tx, run, tabs)?,
                change => app_state::apply(tx, change)?,
            }
        }
        if any_sessions {
            agent_sessions::apply(tx, &gone, sessions())?;
        }
        Ok(())
    })
}

fn run(store: &Store, commands: &mpsc::Receiver<Command>, untried: &AtomicUsize) {
    let mut unwritten = Unwritten::default();
    while let Ok(first) = commands.recv() {
        let mut replies = Vec::new();
        let mut flushed = Vec::new();
        for command in std::iter::once(first).chain(commands.try_iter()) {
            match command {
                Command::LoadSessions(reply) => {
                    let _ = reply.send(agent_sessions::load(store));
                }
                Command::TakeAgents(runs, reply) => {
                    let _ = reply.send(Taken::take(store, &runs));
                }
                Command::LookAtLimits(agent, now, reply) => {
                    let looked = agent_limits::look(store, agent, now);
                    let _ = reply.send(looked.unwrap_or_else(|error| {
                        tracing::warn!(%error, "the agents' limits were not read");
                        (None, false)
                    }));
                }
                Command::Write(changes, reply) => {
                    changes.into_iter().for_each(|c| unwritten.add(c));
                    replies.push(reply);
                }
                Command::Flush(changes, done) => {
                    changes.into_iter().for_each(|c| unwritten.add(c));
                    flushed.push(done);
                }
                #[cfg(test)]
                Command::Panic => panic!("asked by a test"),
            }
        }
        if replies.is_empty() && flushed.is_empty() {
            continue;
        }
        let written = unwritten.write(store);
        // Before the replies: the update they cause asks `busy`.
        untried.fetch_sub(replies.len(), Ordering::SeqCst);
        for reply in replies {
            let _ = reply.send(written.clone());
        }
        for done in flushed {
            let _ = done.send(());
        }
    }
}
