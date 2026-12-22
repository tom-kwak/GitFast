//! The agent sessions gf saw in its shells (`gf_agent::history`): kept in
//! the data folder as they get prompts and titles, and continued from the
//! worktree cards. Those run elsewhere (`gf_agent::outside`) are listed with
//! them, and become gf's own with their next prompt here.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_agent::Provider;
use gf_agent::history::{History, Record};
use gf_agent::outside;
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu;
use crate::widgets::format;

/// A session used outside gf this recently may still be open there.
const MAYBE_OPEN: Duration = Duration::from_secs(10 * 60);

/// The sessions, and how far they are written.
#[derive(Debug, Default)]
pub(super) struct Sessions {
    /// Shared with every tab's worktree cards; a change makes a new one.
    pub(super) history: Arc<History>,
    /// The file was read. Until then nothing is written: that would drop
    /// what it holds.
    loaded: bool,
    /// Counts the writes asked for, and the latest one done: they run in
    /// the background, and an older one must not end up last.
    asked: u64,
    written: Arc<Mutex<u64>>,
    /// The sessions the agents ran outside gf, as last found; some may be
    /// in `history` too.
    pub(super) outside: Arc<Vec<Record>>,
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
    fn agent_sessions_file(&self) -> PathBuf {
        self.paths.data_dir().join("agent-sessions.json")
    }

    /// Reads the sessions of earlier runs, off the UI thread.
    pub(super) fn load_agent_sessions(&self) -> Task<Message> {
        let path = self.agent_sessions_file();
        Task::perform(
            tokio::task::spawn_blocking(move || {
                History::load(&path).unwrap_or_else(|error| {
                    tracing::warn!(%error, "agent sessions not read");
                    History::default()
                })
            }),
            |read| Message::AgentSessions(read.unwrap_or_default()),
        )
    }

    pub(super) fn on_agent_sessions(&mut self, read: History) -> Task<Message> {
        // Prompts may have come in before the file was read.
        let before = self.sessions.history.iter().next().is_some();
        self.sessions.loaded = true;
        self.change_agent_sessions(|h| h.merge(read));
        if before {
            self.save_agent_sessions()
        } else {
            Task::none()
        }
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
                let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
                let known = |agent: &str, session: &str| {
                    history.find(agent, session).is_some() || history.hides(agent, session)
                };
                outside::scan(&targets, &trees, known, &mut cache)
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
    fn agent_session(&self, key: &str, session: &str) -> Option<&Record> {
        self.sessions.history.find(key, session).or_else(|| {
            self.sessions
                .outside
                .iter()
                .find(|r| r.agent == key && r.session == session)
        })
    }

    fn change_agent_sessions(&mut self, change: impl FnOnce(&mut History)) {
        let mut history = History::clone(&self.sessions.history);
        change(&mut history);
        self.sessions.history = Arc::new(history);
        // The cards take it in `refresh_agent_cards`, after each message.
    }

    fn save_agent_sessions(&mut self) -> Task<Message> {
        if !self.sessions.loaded {
            return Task::none();
        }
        self.sessions.asked += 1;
        let turn = self.sessions.asked;
        let written = Arc::clone(&self.sessions.written);
        let history = Arc::clone(&self.sessions.history);
        let path = self.agent_sessions_file();
        Task::future(async move {
            let save = tokio::task::spawn_blocking(move || {
                let mut written = written.lock().unwrap_or_else(PoisonError::into_inner);
                if *written < turn {
                    match history.save(&path) {
                        Ok(()) => *written = turn,
                        Err(error) => tracing::warn!(%error, "agent sessions not saved"),
                    }
                }
            });
            if let Err(error) = save.await {
                tracing::warn!(%error, "saving agent sessions failed");
            }
        })
        .discard()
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
            prompt: Option<String>,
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
        let record = Record {
            agent: provider.key.to_owned(),
            session: event.session.clone(),
            title: title.unwrap_or_default(),
            titled,
            cwd,
            transcript: hook.transcript_path.filter(|p| p.is_absolute()),
            used: now(),
        };
        // One from outside gf keeps its name and folder.
        let before = self.agent_session(&record.agent, &record.session).cloned();
        self.change_agent_sessions(|h| {
            if let Some(before) = before {
                h.prompted(before);
            }
            h.prompted(record);
        });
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
            .map(|(agent, session, title)| (agent, session.to_owned(), title.to_owned()))
            .collect();
        if new.is_empty() {
            return Task::none();
        }
        self.change_agent_sessions(|h| {
            for (agent, session, title) in &new {
                h.retitle(agent, session, title);
            }
        });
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
            self.change_agent_sessions(|h| h.remove(key, &session));
            Arc::make_mut(&mut self.sessions.outside)
                .retain(|r| !(r.agent == key && r.session == session));
            return self.save_agent_sessions();
        }
        let cwd = record.cwd.clone();
        // gf cannot see whether it is still open outside its shells.
        let idle = Duration::from_secs(now().saturating_sub(record.used));
        let ours = self.sessions.history.find(key, &session).is_some();
        self.confirm(
            Confirm::change(
                "resume-outside-session",
                "Continue agent session",
                vec![
                    format!(
                        "This {key} session ran outside gf (last used: {}).",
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
            .skip_if(ours || idle >= MAYBE_OPEN),
        )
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
        self.change_agent_sessions(|h| h.forget(key, session));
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
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
