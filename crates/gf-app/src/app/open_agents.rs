//! The agents that were open when gf ended, continued when it starts again
//! (docs/AI_INTEGRATION.md §11). Which are open is written as it changes, so
//! that a gf that was killed leaves them too (`crate::store::open_agents`).

use std::sync::Arc;

use gf_agent::Provider;
use gf_agent::history::Record;
use gf_agent::role::Prepared;
use iced::Task;

use super::agent_sessions::maybe_open_elsewhere;
use super::writer::Taken;
use super::{App, Message, terminals, writer};
use crate::app_state::{AgentTab, Change, OpenAgent};
use crate::features::command_log::NoteKind;
use crate::store::open_agents::Run;
use crate::widgets::format;

#[derive(Debug, Default)]
pub(super) struct OpenAgents {
    /// `None`: nothing is written, see [`Taken::run`].
    run: Option<Arc<Run>>,
    /// Of the gfs before this one, until they are looked at.
    left: Option<Vec<AgentTab>>,
    /// gf listens for the agents' events, or cannot: a shell started before
    /// that is known would not name the socket to its agent.
    socket_known: bool,
    /// Those of earlier gfs are in their shells: the open ones are the whole
    /// list from now on.
    continued: bool,
    /// As last sent to be written.
    pub(super) stored: Vec<AgentTab>,
}

/// An agent to continue, looked at off the UI thread.
#[derive(Debug, Clone)]
pub struct Left {
    provider: &'static Provider,
    agent: OpenAgent,
    title: Option<String>,
    /// With what its role needs, or why it is not continued.
    start: Result<Option<Box<Prepared>>, String>,
}

/// The agents of each tab that came back.
#[derive(Debug, Clone)]
pub struct Looked(Vec<(AgentTab, Vec<Left>)>);

impl App {
    /// Takes over the agents that the gfs before this one left open.
    pub(super) fn take_left_agents(&mut self) -> Task<Message> {
        let taken = self.writer.take_agents(self.paths.runs_dir());
        Task::perform(taken, |taken| {
            let taken = taken.unwrap_or_else(|_| Taken::failed(writer::stopped()));
            Message::LeftAgents(taken)
        })
    }

    pub(super) fn on_left_agents(&mut self, taken: Taken) -> Task<Message> {
        let Taken { run, tabs, error } = taken;
        self.open_agents.run = run;
        self.open_agents.stored.clone_from(&tabs);
        self.open_agents.left = Some(tabs);
        error.map_or_else(Task::none, |error| self.on_store_failed(&error))
    }

    pub(super) fn on_agent_socket(&mut self, ready: bool) {
        self.agent_socket_ready = ready;
        self.open_agents.socket_known = true;
    }

    /// After each message: looks at the agents that were left open, once
    /// their tabs are back and what is known of their sessions was read.
    pub(super) fn continue_left_agents(&mut self) -> Task<Message> {
        if self.stored.restoring || !self.sessions_loaded() || !self.open_agents.socket_known {
            return Task::none();
        }
        let Some(mut tabs) = self.open_agents.left.take() else {
            return Task::none();
        };
        tabs.retain(|tab| self.tab_index(&tab.path).is_some());
        if tabs.is_empty() {
            self.open_agents.continued = true;
            return Task::none();
        }
        let tabs: Vec<_> = tabs
            .into_iter()
            .map(|tab| {
                let looks: Vec<_> = (tab.agents.iter())
                    .filter_map(|agent| self.look_at_left(agent.clone()))
                    .collect();
                (tab, looks)
            })
            .collect();
        Task::future(async move {
            // All at once: an agent may be asked what options it has.
            let tabs = tabs.into_iter().map(async |(tab, looks)| {
                let left = iced::futures::future::join_all(looks).await;
                (tab, left)
            });
            Message::LeftAgentsLooked(Looked(iced::futures::future::join_all(tabs).await))
        })
    }

    fn look_at_left(
        &self,
        agent: OpenAgent,
    ) -> Option<impl Future<Output = Left> + Send + 'static> {
        let provider = gf_agent::provider::find(&agent.agent)?;
        let record = self.agent_session(&agent.agent, &agent.session).cloned();
        let title = (record.as_ref().map(|r| r.title.clone())).filter(|title| !title.is_empty());
        let role = (record.as_ref().and_then(|r| r.role.clone()))
            .map(|started| self.resume_role(provider, started));
        let transcript = agent.transcript.clone();
        Some(async move {
            let look = move || {
                if transcript.is_some_and(|file| !file.exists()) {
                    return Err("the agent no longer has the conversation".to_owned());
                }
                if record.as_ref().is_some_and(maybe_open_elsewhere) {
                    return Err("it was used outside gf just now".to_owned());
                }
                let prepared = role.map(|prepare| prepare()).transpose();
                prepared
                    .map(|prepared| prepared.map(Box::new))
                    .map_err(|e| format!("its role could not be prepared: {e}"))
            };
            let start = tokio::task::spawn_blocking(look)
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            Left {
                provider,
                agent,
                title,
                start,
            }
        })
    }

    pub(super) fn on_left_agents_looked(&mut self, Looked(tabs): Looked) -> Task<Message> {
        let mut started = 0;
        let mut not = Vec::new();
        let mut notes = Vec::new();
        for (tab, agents) in tabs {
            started += self.reopen_agents(&tab, agents, &mut not, &mut notes);
        }
        self.open_agents.continued = true;
        if !notes.is_empty() {
            self.log
                .note(NoteKind::Info, "agent role".to_owned(), notes);
        }
        if started > 0 {
            let agents = format::count(started, "agent");
            self.flash(NoteKind::Info, format!("continued {agents} from last time"));
        }
        if !not.is_empty() {
            let agents = format::count(not.len() as u64, "agent");
            self.flash(
                NoteKind::Info,
                format!("{agents} from last time not continued: see the Command Log"),
            );
            not.push("Their sessions are on the worktree cards, to continue by hand.".to_owned());
            self.log.note(
                NoteKind::Info,
                "agents from last time not continued".to_owned(),
                not,
            );
        }
        // As the terminal in front was left, unless the user is at something
        // else by now.
        let shown = self.active_tab().is_some_and(|t| t.terminal.visible());
        if started > 0 && shown && self.modal().is_none() && !self.typing {
            self.terminal_focused = true;
            return self.restore_focus();
        }
        Task::none()
    }

    /// Starts the agents of a tab in shells as they were left. What the user
    /// has opened there since stays in front. Returns how many started.
    fn reopen_agents(
        &mut self,
        tab: &AgentTab,
        agents: Vec<Left>,
        not: &mut Vec<String>,
        notes: &mut Vec<String>,
    ) -> u64 {
        let Some(index) = self.tab_index(&tab.path) else {
            return 0;
        };
        let untouched = !self.tabs[index].terminal.has_shells();
        let (mut started, mut front, mut before) = (0, None, None);
        for left in agents {
            let Left {
                provider,
                agent,
                title,
                start,
            } = left;
            let name = title.unwrap_or_else(|| "untitled session".to_owned());
            let mut fail = |why: &str| not.push(format!("{} “{name}”: {why}", provider.badge));
            // The user was faster.
            let runs = |t: &crate::repo_tab::RepoTab| {
                let shell = t.terminal.shell_of_session(provider.key, &agent.session);
                shell.is_some()
            };
            if self.tabs.iter().any(runs) {
                continue;
            }
            let prepared = match start {
                Ok(prepared) => prepared,
                Err(why) => {
                    fail(&why);
                    continue;
                }
            };
            let Some(line) = self.resume_program(provider, &agent.session) else {
                continue;
            };
            let (line, role) = match prepared.as_deref() {
                Some(prepared) => self.role_line(provider, &line, prepared),
                None => (line, None),
            };
            let socket = self
                .agent_socket_ready
                .then_some(self.agent_socket.as_path());
            let tab = &mut self.tabs[index];
            let launch = terminals::launch(
                &tab.repo,
                &self.tokens,
                &self.settings,
                &self.state.layout,
                socket,
                &self.paths,
            );
            if let Some(role) = role {
                tab.terminal.give_role(role);
            }
            let session = (provider.key, agent.session);
            let beside = before.filter(|_| agent.beside);
            let shell = tab
                .terminal
                .reopen(&launch, session, &agent.cwd, &line, beside);
            let Some(shell) = shell else {
                fail("its shell did not start");
                continue;
            };
            notes.extend(prepared.and_then(|p| p.note));
            started += 1;
            before = Some(shell);
            front = front.or(agent.front.then_some(shell));
        }
        if untouched && started > 0 {
            let terminal = &mut self.tabs[index].terminal;
            if let Some(front) = front {
                let _ = terminal.select::<()>(front);
            }
            if tab.shown {
                terminal.show(self.state.layout.terminal_in_tab);
            }
        }
        started
    }

    /// The agents open now that have a session to go back to: one that never
    /// got a prompt has none.
    fn open_agents_now(&self) -> Vec<AgentTab> {
        let tabs = self.tabs.iter().filter(|tab| tab.terminal.has_shells());
        tabs.filter_map(|tab| {
            let agents: Vec<_> = (tab.terminal.open_agents())
                .filter_map(|open| {
                    let record: &Record = self.agent_session(open.key, open.session)?;
                    Some(OpenAgent {
                        agent: open.key.to_owned(),
                        session: open.session.to_owned(),
                        cwd: record.cwd.clone(),
                        transcript: record.transcript.clone(),
                        front: open.front,
                        beside: open.beside,
                    })
                })
                .collect();
            (!agents.is_empty()).then(|| AgentTab {
                path: tab.repo.cwd().to_path_buf(),
                shown: tab.terminal.visible(),
                agents,
            })
        })
        .collect()
    }

    /// The open agents, when they are others than those written.
    pub(super) fn open_agents_changed(&mut self) -> Option<Change> {
        // Until then the ones to continue are in the database.
        if !self.open_agents.continued {
            return None;
        }
        let run = Arc::clone(self.open_agents.run.as_ref()?);
        let now = self.open_agents_now();
        if now == self.open_agents.stored {
            return None;
        }
        self.open_agents.stored.clone_from(&now);
        Some(Change::OpenAgents(run, now))
    }

    /// Whether agents that run now are continued at the next start.
    pub(super) fn agents_come_back(&self) -> bool {
        self.open_agents.run.is_some() && !self.open_agents_now().is_empty()
    }
}
