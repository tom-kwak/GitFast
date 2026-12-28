//! The agent sessions gf saw in its shells (`gf_agent::history`): kept in
//! the database as they get prompts and titles, and continued from the
//! worktree cards. Those run elsewhere (`gf_agent::outside`) are listed with
//! them, and become gf's own with their next prompt here.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_agent::Provider;
use gf_agent::history::{Change, History, Record};
use gf_agent::outside::{self, Want};
use gf_store::StoreError;
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu;
use crate::store::agent_sessions as stored;
use crate::widgets::format;

/// A session used outside gf this recently may still be open there.
const MAYBE_OPEN: Duration = Duration::from_secs(10 * 60);

/// An agent may write to its file a little after gf saw it at work last.
const SETTLED: u64 = 10;

/// The sessions, and how far they are written.
#[derive(Debug, Default)]
pub(super) struct Sessions {
    /// Shared with every tab's worktree cards; a change makes a new one.
    pub(super) history: Arc<History>,
    /// The stored list was read, or could not be.
    loaded: bool,
    /// Changes to the history no write has taken yet.
    changes: Arc<Mutex<Vec<Change>>>,
    /// Changes a write took, in order, until they are stored. Held by
    /// the write that runs, in the background.
    writing: Arc<Mutex<Vec<Change>>>,
    /// The sessions the agents' own files tell of, as last found; some may
    /// be in `history` too.
    pub(super) outside: Arc<Vec<Record>>,
    /// The agents' sessions in gf's shells (agent, session), and whether
    /// each is at work.
    live: Vec<(&'static str, String, bool)>,
    search: Search,
}

/// The search for sessions run outside gf.
#[derive(Debug, Default)]
struct Search {
    /// The agents and trees last searched for.
    agents: Vec<&'static str>,
    trees: Vec<PathBuf>,
    /// One runs; `again` when another was asked for meanwhile.
    running: bool,
    again: bool,
    cache: Arc<Mutex<outside::Cache>>,
}

impl App {
    /// Reads the sessions of earlier runs, off the UI thread.
    pub(super) fn load_agent_sessions(&self) -> Task<Message> {
        let store = self.store.clone();
        let read = tokio::task::spawn_blocking(move || stored::load(&store));
        Task::future(read).then(|read| match read {
            Ok(Ok(history)) => Task::done(Message::AgentSessions(history)),
            Ok(Err(error)) => Task::done(Message::StoreFailed(error))
                .chain(Task::done(Message::AgentSessions(History::default()))),
            Err(error) => {
                tracing::warn!(%error, "reading agent sessions failed");
                Task::done(Message::AgentSessions(History::default()))
            }
        })
    }

    /// The database failed. Said once: gf goes on with what it has in
    /// memory, and writes it with the next change.
    pub(super) fn on_store_failed(&mut self, error: &StoreError) -> Task<Message> {
        tracing::warn!(%error, "the local database failed");
        if !std::mem::replace(&mut self.store_failed, true) {
            self.log.note(
                NoteKind::Error,
                "gf could not use its local data",
                vec![
                    error.to_string(),
                    "Agent sessions stay in memory, and are saved once this works again."
                        .to_owned(),
                ],
            );
        }
        Task::none()
    }

    pub(super) fn on_agent_sessions(&mut self, read: History) -> Task<Message> {
        // Prompts may have come in before the list was read.
        let before = lock(&self.sessions.changes).clone();
        let mut history = read;
        for change in &before {
            history.apply(change);
        }
        self.sessions.history = Arc::new(history);
        self.sessions.loaded = true;
        self.save_agent_sessions()
    }

    /// After each message: looks for sessions run outside gf once the
    /// agents or the trees on the cards are others.
    pub(super) fn follow_agent_folders(&mut self) -> Task<Message> {
        if !self.sessions.loaded {
            return Task::none();
        }
        let agents = || self.settings_page.connected_agents().map(|p| p.key);
        let trees = self
            .tabs
            .iter()
            .flat_map(|t| t.worktrees.cards())
            .flat_map(|c| std::iter::once(&c.tree.path).chain(&c.real));
        let search = &mut self.sessions.search;
        if agents().eq(search.agents.iter().copied()) && trees.clone().eq(search.trees.iter()) {
            return Task::none();
        }
        search.agents = agents().collect();
        search.trees = trees.cloned().collect();
        self.find_outside_sessions()
    }

    /// Looks for sessions run outside gf, off the UI thread, one search at
    /// a time.
    pub(super) fn find_outside_sessions(&mut self) -> Task<Message> {
        let search = &mut self.sessions.search;
        if search.running {
            search.again = true;
            return Task::none();
        }
        let mut targets = self.agent_home.targets();
        targets.retain(|t| search.agents.contains(&t.provider.key));
        if targets.is_empty() || search.trees.is_empty() {
            self.sessions.outside = Arc::default();
            return Task::none();
        }
        search.running = true;
        let trees = search.trees.clone();
        let cache = Arc::clone(&search.cache);
        let history = Arc::clone(&self.sessions.history);
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let want = |agent: &str, session: &str| {
                    if history.find(agent, session).is_some() {
                        Want::Known
                    } else if history.hides(agent, session) {
                        Want::Skipped
                    } else {
                        Want::Listed
                    }
                };
                outside::scan(&targets, &trees, want, &mut lock(&cache))
            }),
            |found| {
                Message::OutsideSessions(found.unwrap_or_else(|error| {
                    tracing::warn!(%error, "looking for agent sessions failed");
                    Vec::new()
                }))
            },
        )
    }

    pub(super) fn on_outside_sessions(&mut self, found: Vec<Record>) -> Task<Message> {
        // Names taken from prompts are not stored: after a restart
        // they come from the agents' files again.
        let history = &self.sessions.history;
        let nameless = |r: &&Record| {
            !r.title.is_empty()
                && history
                    .find(&r.agent, &r.session)
                    .is_some_and(|ours| ours.title.is_empty())
        };
        if found.iter().any(|r| nameless(&r)) {
            let history = Arc::make_mut(&mut self.sessions.history);
            for r in &found {
                history.name(&r.agent, &r.session, &r.title, r.titled);
            }
        }
        // The same as before moves nothing on the cards.
        if *self.sessions.outside != found {
            self.sessions.outside = Arc::new(found);
        }
        let search = &mut self.sessions.search;
        search.running = false;
        if std::mem::take(&mut search.again) {
            self.find_outside_sessions()
        } else {
            Task::none()
        }
    }

    /// The session as gf has it, else as found outside gf.
    pub(super) fn agent_session(&self, key: &str, session: &str) -> Option<&Record> {
        self.sessions.history.find(key, session).or_else(|| {
            self.sessions
                .outside
                .iter()
                .find(|r| r.agent == key && r.session == session)
        })
    }

    /// Makes `changes` here, and in the database with the next write.
    fn change_agent_sessions(&mut self, changes: Vec<Change>) {
        let history = Arc::make_mut(&mut self.sessions.history);
        for change in &changes {
            history.apply(change);
        }
        lock(&self.sessions.changes).extend(changes);
        // The cards take it in `refresh_agent_cards`, after each message.
    }

    /// Writes the changes made since the last write. Those of a write that
    /// failed go with the next one.
    fn save_agent_sessions(&mut self) -> Task<Message> {
        if !self.sessions.loaded || lock(&self.sessions.changes).is_empty() {
            return Task::none();
        }
        let changes = Arc::clone(&self.sessions.changes);
        let writing = Arc::clone(&self.sessions.writing);
        let store = self.store.clone();
        let save = async move {
            tokio::task::spawn_blocking(move || {
                let mut writing = lock(&writing);
                writing.append(&mut lock(&changes));
                if writing.is_empty() {
                    // An earlier write took them along.
                    return Ok(());
                }
                stored::update(&store, &writing).map(|()| writing.clear())
            })
            .await
        };
        Task::future(save).then(|saved| match saved {
            Ok(Ok(())) => Task::none(),
            Ok(Err(error)) => Task::done(Message::StoreFailed(error)),
            Err(error) => {
                tracing::warn!(%error, "saving agent sessions failed");
                Task::none()
            }
        })
    }

    /// After each message: agents that stopped working or left their shell
    /// were last seen now. What is written to their conversations later is
    /// from outside gf.
    pub(super) fn follow_live_sessions(&mut self) -> Task<Message> {
        let live = || self.tabs.iter().flat_map(|t| t.terminal.agent_sessions());
        let before = &self.sessions.live;
        if live().eq(before.iter().map(|(a, s, busy)| (*a, s.as_str(), *busy))) {
            return Task::none();
        }
        let now_live: Vec<_> = live()
            .map(|(agent, session, busy)| (agent, session.to_owned(), busy))
            .collect();
        let at = now();
        let rested: Vec<_> = before
            .iter()
            .filter(|(agent, session, busy)| {
                match now_live.iter().find(|(a, s, _)| a == agent && s == session) {
                    Some((.., busy_now)) => *busy && !busy_now,
                    None => true,
                }
            })
            .filter(|(agent, session, _)| self.sessions.history.find(agent, session).is_some())
            .map(|(agent, session, _)| Change::Seen {
                agent: (*agent).to_owned(),
                session: session.clone(),
                at,
            })
            .collect();
        self.sessions.live = now_live;
        if rested.is_empty() {
            return Task::none();
        }
        self.change_agent_sessions(rested);
        self.save_agent_sessions()
    }

    /// The agent in `shell` took in a prompt: its session can be continued
    /// from now on (one without a prompt has nothing to go back to).
    pub(super) fn remember_agent_session(
        &mut self,
        provider: &'static Provider,
        event: &gf_agent::AgentEvent,
        payload: &[u8],
        shell: u64,
    ) -> Task<Message> {
        /// What the hook of a prompt says beyond [`gf_agent::AgentEvent`].
        #[derive(Default, serde::Deserialize)]
        struct Prompt {
            // Antigravity CLI has names of its own.
            #[serde(alias = "lastUserInput")]
            prompt: Option<String>,
            #[serde(alias = "transcriptPath")]
            transcript_path: Option<PathBuf>,
        }
        let Some(cwd) = event.cwd.clone() else {
            return Task::none();
        };
        let hook: Prompt = serde_json::from_slice(payload).unwrap_or_default();
        let own = self
            .tabs
            .iter()
            .find_map(|t| t.terminal.session(shell)?.agent_title().map(str::to_owned));
        let titled = own.is_some();
        let title = own.or_else(|| gf_agent::title::from_prompt(hook.prompt.as_deref()?));
        let now = now();
        let record = Record {
            agent: provider.key.to_owned(),
            session: event.session.clone(),
            title: title.unwrap_or_default(),
            titled,
            cwd,
            transcript: hook
                .transcript_path
                .filter(|p| p.is_absolute())
                .map(|p| gf_agent::outside::conversation(provider, &event.session, p)),
            used: now,
            seen: now,
        };
        // One from outside gf keeps its name and folder.
        let before = self.agent_session(&record.agent, &record.session).cloned();
        self.change_agent_sessions(
            before
                .into_iter()
                .chain([record])
                .map(Change::Prompted)
                .collect(),
        );
        self.save_agent_sessions()
    }

    /// After each message: titles the agents gave their work since.
    pub(super) fn follow_agent_titles(&mut self) -> Task<Message> {
        let history = &self.sessions.history;
        let new: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.terminal.agent_titles())
            .filter(|(agent, session, title)| history.retitles(agent, session, title))
            .map(|(agent, session, title)| Change::Retitled {
                agent: agent.to_owned(),
                session: session.to_owned(),
                title: title.to_owned(),
            })
            .collect();
        if new.is_empty() {
            return Task::none();
        }
        self.change_agent_sessions(new);
        self.save_agent_sessions()
    }

    /// Continues `session` of agent `key` in a new shell of the tree at
    /// `path`, or shows the shell it still runs in.
    pub(super) fn resume_agent_in(
        &mut self,
        path: PathBuf,
        key: &'static str,
        session: String,
    ) -> Task<Message> {
        if let Some(shell) = self
            .tabs
            .iter()
            .find_map(|t| t.terminal.shell_of_session(key, &session))
        {
            return self.show_agent_shell(shell);
        }
        let Some(record) = self.agent_session(key, &session) else {
            return Task::none();
        };
        if record.gone() {
            self.flash(
                NoteKind::Info,
                format!("{key} no longer has this session; taken off the list"),
            );
            self.change_agent_sessions(vec![Change::Removed {
                agent: key.to_owned(),
                session: session.clone(),
            }]);
            Arc::make_mut(&mut self.sessions.outside)
                .retain(|r| !(r.agent == key && r.session == session));
            return self.save_agent_sessions();
        }
        let cwd = record.cwd.clone();
        // gf cannot see whether it is still open outside its shells, only
        // that it was used there.
        let elsewhere = self.used_elsewhere(key, &session);
        let idle = Duration::from_secs(now().saturating_sub(elsewhere.unwrap_or_default()));
        self.confirm(
            Confirm::change(
                "resume-outside-session",
                "Continue agent session",
                vec![
                    format!(
                        "This {key} session was used outside gf (last used: {}).",
                        format::age(idle)
                    ),
                    "If it is still open there, quit it first: in two places at once, \
                     the conversation gets mixed up."
                        .to_owned(),
                ],
                "Continue",
                Purpose::ResumeAgentSession {
                    path,
                    key,
                    session,
                    cwd,
                },
            )
            .skip_if(elsewhere.is_none() || idle >= MAYBE_OPEN),
        )
    }

    /// When the session was last used outside gf's shells (Unix seconds);
    /// `None` when all that gf knows of happened in them.
    fn used_elsewhere(&self, key: &str, session: &str) -> Option<u64> {
        let ours = self.sessions.history.find(key, session);
        let found = self
            .sessions
            .outside
            .iter()
            .find(|r| r.agent == key && r.session == session);
        // The files may have changed since the last search.
        let changed = [ours, found]
            .into_iter()
            .flatten()
            .filter_map(|r| gf_agent::outside::last_used(r.transcript.as_ref()?))
            .map(unix_seconds)
            .chain(found.map(|r| r.used))
            .max()?;
        match ours {
            Some(ours) => (changed > ours.used.max(ours.seen) + SETTLED).then_some(changed),
            None => Some(changed),
        }
    }

    /// Asks before a session is taken off a tree's list.
    pub(super) fn forget_agent_session_dialog(
        &mut self,
        path: PathBuf,
        key: &'static str,
        session: String,
    ) -> Task<Message> {
        let title = self
            .agent_session(key, &session)
            .map(|r| r.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "untitled session".to_owned());
        let at = self.last_menu_at;
        // Only gf's list changes, so it need not be asked every time.
        self.confirm(Confirm::change(
            "forget-agent-session",
            "Forget agent session",
            vec![
                format!("Take “{title}” off gf's list?"),
                format!("{key} keeps the conversation."),
            ],
            "Forget",
            Purpose::ForgetAgentSession {
                path,
                key,
                session,
                at,
            },
        ))
    }

    /// Forgets a session and shows what is left where the list was, to go
    /// on tidying.
    pub(super) fn forget_agent_session(
        &mut self,
        path: &Path,
        key: &'static str,
        session: &str,
        at: Option<iced::Point>,
    ) -> Task<Message> {
        self.change_agent_sessions(vec![Change::Forgotten {
            agent: key.to_owned(),
            session: session.to_owned(),
        }]);
        self.refresh_agent_cards();
        let save = self.save_agent_sessions();
        let left = self
            .active_tab()
            .and_then(|tab| tab.worktrees.sessions_menu(path));
        match left {
            Some(menu) => {
                let menu = menu.map(Message::Worktrees);
                self.menu = Some(match at {
                    Some(at) => context_menu::State::open(at, menu),
                    None => context_menu::State::centered(menu),
                });
                save
            }
            None => Task::batch([save, self.restore_focus()]),
        }
    }
}

fn now() -> u64 {
    unix_seconds(SystemTime::now())
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
