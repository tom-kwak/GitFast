//! Starting and continuing agents with a role (docs/AI_INTEGRATION.md §13):
//! the "New Session" window, the files a role needs, the roles gf types as
//! messages. Settings' roles are in role_settings.rs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gf_agent::Provider;
use gf_agent::role::{self, Assigned, Folders, Prepared, TakenBy};
use iced::Task;
use iced::widget::operation;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message as AppMessage, agents, events::Shortcut, focus::KeyInput};
use crate::features::command_log::NoteKind;
use crate::features::new_session::{self, Chosen, Control, Key, Output};
use crate::features::settings_view::Probe;
use crate::features::terminal;
use crate::nav::Key as NavKey;
use crate::platform::shell::Shell;

/// How long an agent may take to reach its prompt before the user is told
/// that it has not got its role: it may ask them something first.
const TAKES_ROLE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub enum Message {
    /// Start this agent in the worktree at this path, with no role.
    Start(PathBuf, &'static str),
    /// Open the window that starts one with a role there.
    New(PathBuf),
    /// The files of the role chosen in the window are written, or why not.
    Prepared {
        number: u64,
        /// Where which agent was to start when it was asked for.
        path: PathBuf,
        key: &'static str,
        result: Result<Box<Prepared>, String>,
    },
    /// The same for a session that goes on.
    Resumed(Resume, Result<Box<Prepared>, String>),
}

/// A session to go on with.
#[derive(Debug, Clone)]
pub struct Resume {
    pub path: PathBuf,
    pub key: &'static str,
    pub session: String,
    pub cwd: PathBuf,
}

impl Resume {
    /// The message that runs it in its tab's terminal.
    fn start(self, role: Option<Box<Prepared>>) -> (PathBuf, terminal::Message) {
        let start = terminal::Message::Resume {
            key: self.key,
            session: self.session,
            cwd: self.cwd,
            role,
        };
        (self.path, start)
    }
}

#[derive(Debug, Default)]
pub(super) struct State {
    /// Counts the windows, and what they asked to have written: an answer
    /// for a window that was closed is dropped.
    number: u64,
    /// The window as it was when a notice took the user out of it.
    aside: Option<new_session::State>,
    /// The sessions whose role is being written: asked once.
    resuming: HashSet<(&'static str, String)>,
}

impl App {
    /// Every provider, with why it cannot be started when it cannot. One
    /// that is installed starts without being connected too: gf only does
    /// not see how it is doing.
    pub(super) fn session_agents(&self) -> Vec<new_session::Agent> {
        let connectable: Vec<_> = self.settings_page.unconnected_agents().collect();
        gf_agent::provider::ALL
            .into_iter()
            .map(|p| {
                let row = self
                    .settings_page
                    .agents
                    .iter()
                    .find(|row| row.provider.key == p.key);
                let unavailable = match row {
                    Some(row) if row.found => None,
                    Some(row) if !matches!(row.hook, Probe::Checking) => {
                        Some(new_session::NOT_INSTALLED)
                    }
                    _ => Some(new_session::CHECKING),
                };
                new_session::Agent {
                    key: p.key,
                    name: p.name,
                    unavailable,
                    can_connect: connectable.iter().any(|c| c.key == p.key),
                }
            })
            .collect()
    }

    /// The branch or folder of the worktree at `path`.
    pub(super) fn place_of(&self, path: &Path) -> String {
        self.tabs
            .iter()
            .find_map(|tab| tab.worktrees.place_of(path))
            .unwrap_or_else(|| {
                path.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            })
    }

    /// An agent picked in a `+` menu. One that is not connected is asked
    /// about over the window, which connects it and then starts it; the one
    /// used last starts as it did then.
    fn start_plain(&mut self, path: PathBuf, key: &'static str) -> Task<AppMessage> {
        let asks = self.state.last_agent.as_deref() != Some(key)
            && self
                .settings_page
                .unconnected_agents()
                .any(|p| p.key == key);
        if !asks {
            return self.start_agent_in(path, key);
        }
        let open = self.open_new_session(path);
        let ask = self.on_new_session(new_session::Message::Agent(key));
        Task::batch([open, ask])
    }

    pub(super) fn open_new_session(&mut self, path: PathBuf) -> Task<AppMessage> {
        if self.dialog.is_some() || self.settings_open {
            return Task::none();
        }
        let place = self.place_of(&path);
        let window = new_session::State::new(
            path,
            place,
            self.session_agents(),
            self.roles(),
            self.state.last_agent.as_deref(),
        );
        self.show_new_session(window)
    }

    /// The window for the worktree at `path`, with what was written in it
    /// when a notice took the user out of it.
    fn reopen_new_session(&mut self, path: PathBuf) -> Task<AppMessage> {
        if self.dialog.is_some() || self.settings_open {
            return Task::none();
        }
        let Some(window) = self.agent_roles.aside.take_if(|w| w.path == path) else {
            return self.open_new_session(path);
        };
        let show = self.show_new_session(window);
        self.refresh_new_session();
        show
    }

    /// Makes `window` the one there is, or closes it. Nothing else does, as
    /// what is being prepared for the one before must not come to this one.
    fn set_new_session(
        &mut self,
        window: Option<new_session::State>,
    ) -> Option<new_session::State> {
        self.agent_roles.number += 1;
        std::mem::replace(&mut self.new_session, window)
    }

    fn show_new_session(&mut self, window: new_session::State) -> Task<AppMessage> {
        self.menu = None;
        self.set_new_session(Some(window));
        self.typing = false;
        self.terminal_focused = false;
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    /// Takes the window away from over a shell. What the user wrote in it is
    /// there when it is opened for that worktree again.
    pub(super) fn put_new_session_aside(&mut self) {
        let Some(mut window) = self.set_new_session(None) else {
            return;
        };
        if window.put_aside() {
            self.agent_roles.aside = Some(window);
            self.flash(
                NoteKind::Info,
                "the new session is kept: “session as a role…” there opens it again",
            );
        }
    }

    /// What the window offers may have changed under it (Settings).
    pub(super) fn refresh_new_session(&mut self) {
        if self.new_session.is_none() {
            return;
        }
        let (agents, roles) = (self.session_agents(), self.roles());
        if let Some(window) = &mut self.new_session {
            window.set_agents(agents);
            window.set_roles(roles);
        }
    }

    /// Starts the agent the window has just connected.
    pub(super) fn start_connected(&mut self) -> Task<AppMessage> {
        let start = self.new_session.as_mut().and_then(|w| w.start_connected());
        match start {
            Some(Output::Start { key, role }) if self.dialog.is_none() && !self.settings_open => {
                self.start_session(key, role)
            }
            _ => Task::none(),
        }
    }

    pub(super) fn on_new_session(&mut self, message: new_session::Message) -> Task<AppMessage> {
        if self.dialog.is_some() || self.settings_open {
            return Task::none();
        }
        let Some(window) = &mut self.new_session else {
            return Task::none();
        };
        let lit = window.lit_row();
        let output = window.update(message);
        let reveal = match window.lit_row() {
            Some(row) if Some(row) != lit => new_session::reveal_row(row),
            _ => Task::none(),
        };
        let done = output.map_or_else(Task::none, |output| self.on_new_session_output(output));
        Task::batch([done, reveal])
    }

    fn on_new_session_output(&mut self, output: Output) -> Task<AppMessage> {
        match output {
            Output::Focus(Some(id)) => operation::focus(id),
            Output::Focus(None) => iced::advanced::widget::operate(
                iced::advanced::widget::operation::focusable::unfocus(),
            ),
            Output::Close => {
                self.set_new_session(None);
                self.restore_focus()
            }
            // The window stays behind Settings, for when that closes.
            Output::ManageRoles => self.manage_roles(),
            Output::Connect(key) => self.ask_agent_hook(key, true),
            Output::Start { key, role } => self.start_session(key, role),
        }
    }

    /// Start in the window: writes what the role needs first.
    fn start_session(&mut self, key: &'static str, chosen: Option<Chosen>) -> Task<AppMessage> {
        let Some(provider) = gf_agent::provider::find(key) else {
            return Task::none();
        };
        let assigned = chosen.map(|chosen| match chosen {
            Chosen::Saved(role) => Assigned::from(&role),
            Chosen::Changed(role) => Assigned::changed(&role),
            Chosen::Written {
                instructions,
                keep: Some(name),
            } => {
                let saved = self.save_role(None, &name, &instructions);
                let roles = self.roles();
                // Pressed again after a failure, it is that role: the name
                // is taken now.
                if let Some(window) = &mut self.new_session {
                    window.set_roles(roles);
                    let choice = new_session::Choice::Saved(saved.id.clone());
                    window.update(new_session::Message::Role(choice));
                }
                Assigned::from(&saved)
            }
            Chosen::Written {
                instructions,
                keep: None,
            } => Assigned::written(&instructions),
        });
        let Some(window) = &mut self.new_session else {
            return Task::none();
        };
        let path = window.path.clone();
        let Some(assigned) = assigned else {
            self.set_new_session(None);
            return self.start_agent_in(path, key);
        };
        window.wait();
        self.agent_roles.number += 1;
        let number = self.agent_roles.number;
        let (by, folders) = (self.role_taken_by(provider), self.role_folders());
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || role::prepare(by, &assigned, &folders))
                    .await
                    .map_err(|e| e.to_string())?
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            },
            move |result| {
                AppMessage::AgentRole(Message::Prepared {
                    number,
                    path: path.clone(),
                    key,
                    result,
                })
            },
        )
    }

    pub(super) fn on_agent_role(&mut self, message: Message) -> Task<AppMessage> {
        match message {
            Message::Start(path, key) => self.start_plain(path, key),
            Message::New(path) => self.reopen_new_session(path),
            Message::Prepared {
                number,
                path,
                key,
                result,
            } => {
                let current = number == self.agent_roles.number;
                let Some(window) = self.new_session.as_mut().filter(|_| current) else {
                    return Task::none();
                };
                match result {
                    Ok(prepared) => {
                        self.set_new_session(None);
                        let start = terminal::Message::AgentAs {
                            key,
                            role: prepared,
                        };
                        self.run_agent_in(path, start)
                    }
                    Err(why) => {
                        window.fail(why);
                        Task::none()
                    }
                }
            }
            Message::Resumed(resume, result) => self.resume_prepared(resume, result),
        }
    }

    /// How `provider` gets a role from gf here.
    pub(super) fn role_taken_by(&self, provider: &Provider) -> TakenBy {
        let Some(shell) = Shell::of_terminal() else {
            return TakenBy::Message;
        };
        // Its folders are a list separated by commas.
        let listed =
            || shell.sets_lists() && !self.paths.data_dir().to_string_lossy().contains(',');
        match provider.role {
            TakenBy::InstructionsDir if !listed() => TakenBy::Message,
            by => by,
        }
    }

    /// The folders role files are written to.
    pub(super) fn role_folders(&self) -> Folders {
        let codex = self
            .agent_home
            .targets()
            .into_iter()
            .find(|t| t.provider.key == "codex")
            .and_then(|t| t.file.parent().map(Path::to_owned));
        Folders {
            data: self.paths.data_dir().to_owned(),
            codex,
        }
    }

    /// Goes on with a session: with the role it began with, when it had one.
    pub(super) fn continue_session(&mut self, resume: Resume) -> Task<AppMessage> {
        let record = self.agent_session(resume.key, &resume.session);
        let started = record.and_then(|r| r.role.clone());
        let provider = gf_agent::provider::find(resume.key);
        let (Some(started), Some(provider)) = (started, provider) else {
            let (path, start) = resume.start(None);
            return self.run_agent_in(path, start);
        };
        let session = (resume.key, resume.session.clone());
        if !self.agent_roles.resuming.insert(session) {
            return Task::none();
        }
        let prepare = self.resume_role(provider, started);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(prepare)
                    .await
                    .map_err(|e| e.to_string())?
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            },
            move |result| AppMessage::AgentRole(Message::Resumed(resume.clone(), result)),
        )
    }

    /// Prepares the role a session `started` with, for it to go on with.
    /// Blocking: not for the UI thread.
    pub(super) fn resume_role(
        &self,
        provider: &'static Provider,
        started: Assigned,
    ) -> impl FnOnce() -> std::io::Result<Prepared> + Send + 'static {
        let current = started.id.as_deref().and_then(|id| self.role(id));
        let (by, folders) = (self.role_taken_by(provider), self.role_folders());
        let path = self.agent_home.path.clone();
        move || {
            let can_replace = by == TakenBy::SystemPromptFile
                && agents::knows_option(provider, &path, "--system-prompt-snapshot");
            role::prepare_resume(by, &started, current.as_ref(), can_replace, &folders)
        }
    }

    fn resume_prepared(
        &mut self,
        resume: Resume,
        result: Result<Box<Prepared>, String>,
    ) -> Task<AppMessage> {
        self.agent_roles
            .resuming
            .remove(&(resume.key, resume.session.clone()));
        match result {
            Ok(prepared) => {
                if let Some(note) = &prepared.note {
                    self.flash(NoteKind::Info, note.clone());
                    self.log
                        .note(NoteKind::Info, "agent role".to_owned(), vec![note.clone()]);
                }
                let (path, start) = resume.start(Some(prepared));
                self.run_agent_in(path, start)
            }
            Err(why) => {
                let kept = if resume.key == "claude" {
                    "Claude Code keeps the instructions the conversation began with."
                } else {
                    "The agent may go on without the role."
                };
                self.confirm(
                    Confirm::change(
                        "resume-without-role",
                        "Continue without preparing the role?",
                        vec![
                            format!("The session's role could not be prepared: {why}"),
                            kept.to_owned(),
                        ],
                        "Continue",
                        Purpose::ResumeWithoutRole(resume),
                    )
                    .always(),
                )
            }
        }
    }

    pub(super) fn resume_without_role(&mut self, resume: Resume) -> Task<AppMessage> {
        let (path, start) = resume.start(None);
        self.run_agent_in(path, start)
    }

    /// The line that runs `program` with what `prepared` needs, and the role
    /// its shell is to remember.
    pub(super) fn role_line(
        &self,
        provider: &'static Provider,
        program: &str,
        prepared: &Prepared,
    ) -> (String, Option<terminal::Role>) {
        let give = &prepared.give;
        let env = give
            .env
            .as_ref()
            .map(|(name, value)| (*name, value.as_str()));
        // Without a shell gf can write for, it is a message: nothing to add.
        let line = Shell::of_terminal().map_or_else(
            || program.to_owned(),
            |shell| shell.line(program, &give.args, env),
        );
        // Nothing on the command line: the conversation has it, as a message.
        let as_message = give.args.is_empty() && give.env.is_none();
        let role = prepared.holds.clone().map(|holds| {
            terminal::Role::new(provider.key, holds, as_message, give.message.clone())
        });
        (line, role)
    }

    /// After each message: types the roles whose agents are at their prompt.
    pub(super) fn settle_agent_roles(&mut self) -> Task<AppMessage> {
        let mut tasks = Vec::new();
        let mut said = Vec::new();
        for tab in &mut self.tabs {
            for name in tab.terminal.roles_missed() {
                said.push(format!("the agent ended before it got its role {name}"));
            }
            let unsent: Vec<_> = tab
                .terminal
                .unsent_roles()
                .map(|(shell, text, since, told)| (shell, text.to_owned(), since, told))
                .collect();
            for (shell, text, since, told) in unsent {
                if tab.terminal.takes_message(shell) {
                    if let Some(name) = tab.terminal.drop_foreign_role(shell) {
                        said.push(format!(
                            "another agent is in the shell: it was not given the role {name}"
                        ));
                        continue;
                    }
                    let pause = super::agent_messages::return_pause(&text);
                    tab.terminal.type_message(shell, text);
                    tab.terminal.role_waited(shell, true);
                    tasks.push(super::agent_messages::submit_after(pause, shell));
                } else if !told && Instant::now().duration_since(since) > TAKES_ROLE {
                    tab.terminal.role_waited(shell, false);
                    said.push("an agent has not taken its role: see what its shell asks".into());
                }
            }
        }
        for text in said {
            self.log
                .note(NoteKind::Error, "agent role".to_owned(), vec![text.clone()]);
            self.flash(NoteKind::Error, text);
        }
        Task::batch(tasks)
    }

    /// Whether a role waits to be typed: something has to look after it
    /// though the app has nothing to do.
    pub(super) fn roles_wait(&self) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.terminal.unsent_roles().next().is_some())
    }

    /// The keys of the "New Session" window.
    pub(super) fn new_session_key(&mut self, k: &KeyInput) -> Task<AppMessage> {
        let field = self.pointer.field_at_key();
        let field = if field.is(new_session::INSTRUCTIONS_ID) {
            Some(Control::Instructions)
        } else if field.is(new_session::NAME_ID) {
            Some(Control::Name)
        } else {
            None
        };
        let Some(window) = &mut self.new_session else {
            return Task::none();
        };
        if let Some(field) = field {
            window.focused(field);
        }
        // The input method's own ⏎ and Esc.
        if self.composing {
            return Task::none();
        }
        let typing = field.is_some() && !window.list_is_open();
        let key = match (k.shortcut, k.nav) {
            (Some(Shortcut::Quit), _) => return self.request_quit(),
            (Some(Shortcut::Escape), _) => Key::Escape,
            (Some(Shortcut::Commit), _) => Key::Start,
            (Some(Shortcut::Undo), _) if field == Some(Control::Name) => Key::Undo,
            (Some(Shortcut::Redo), _) if field == Some(Control::Name) => Key::Redo,
            (_, Some(nav)) => match nav.key {
                NavKey::Tab if nav.shift => Key::Back,
                NavKey::Tab => Key::Next,
                // The field's own.
                _ if typing => return Task::none(),
                NavKey::Up => Key::Up,
                NavKey::Down => Key::Down,
                NavKey::Space => Key::Space,
                NavKey::Enter => Key::Enter,
                _ => return Task::none(),
            },
            _ => return Task::none(),
        };
        self.on_new_session(new_session::Message::Key(key))
    }
}
