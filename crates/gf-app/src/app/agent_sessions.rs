//! The agent sessions gf saw in its shells (`gf_agent::history`): kept in
//! the data folder as they get prompts and titles, and continued from the
//! worktree cards.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use gf_agent::Provider;
use gf_agent::history::{History, Record};
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::{context_menu, terminal};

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
        self.change_agent_sessions(|h| h.prompted(record));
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
        let Some(record) = self.sessions.history.find(key, &session) else {
            return Task::none();
        };
        if record.gone() {
            self.flash(
                NoteKind::Info,
                format!("{key} no longer has this session; taken off the list"),
            );
            self.change_agent_sessions(|h| h.forget(key, &session));
            return self.save_agent_sessions();
        }
        let cwd = record.cwd.clone();
        self.run_agent_in(path, terminal::Message::Resume { key, session, cwd })
    }

    /// Asks before a session is taken off a tree's list.
    pub(super) fn forget_agent_session_dialog(
        &mut self,
        path: PathBuf,
        key: &'static str,
        session: String,
    ) -> Task<Message> {
        let title = self
            .sessions
            .history
            .find(key, &session)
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
