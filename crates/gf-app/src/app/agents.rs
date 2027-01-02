//! AI agents in gf's shells: their hook events arrive on a local socket
//! (docs/AI_INTEGRATION.md §3.3) and update the shell they run in.

use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gf_agent::install::{self, BRIDGE, Change, HookState, Target};
use gf_agent::register::{self, Registry, ServerState};
use gf_agent::status_line::LineState;
use gf_agent::transport::{self, Envelope, Incoming, Listener};
use gf_core::model::Oid;
use iced::Task;
use iced::futures::{SinkExt, Stream};

use super::agent_notices::Call;
use super::dialogs::{Confirm, Purpose};
use super::permission_watch;
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{Entry, Menu};
use crate::features::settings_view::{AgentRow, Probe};
use crate::features::worktrees::{AgentCard, AgentState};
use crate::features::{status_line, terminal};
use crate::widgets::Used;
use crate::widgets::format::{tilde, truncate};

/// Whose agent settings gf reads and changes.
#[derive(Debug, Clone)]
pub(super) struct Home {
    /// The home folder (`None`: unknown, nothing to change).
    pub(super) dir: Option<PathBuf>,
    /// Take the agents' own variables (`CODEX_HOME` …) into account.
    pub(super) env: bool,
    /// The bridge shipped with gf, copied from on install.
    pub(super) bridge: Option<PathBuf>,
    /// Where the agents' programs are looked for (a `PATH`).
    pub(super) path: OsString,
}

impl Home {
    /// The user's own. Tests never touch it: theirs is none unless they
    /// give one ([`Home::at`]).
    pub(super) fn user() -> Self {
        Self {
            dir: crate::platform::home_dir().filter(|_| !cfg!(test)),
            env: !cfg!(test),
            bridge: std::env::current_exe()
                .ok()
                .map(|gf| gf.with_file_name(bridge_name())),
            path: gf_core::tool_path::tool_path().to_owned(),
        }
    }

    /// Only `dir`, whatever the environment says, with no agent installed
    /// (tests).
    #[cfg(test)]
    pub(super) fn at(dir: &Path, bridge: Option<PathBuf>) -> Self {
        Self {
            dir: Some(dir.to_owned()),
            env: false,
            bridge,
            path: OsString::new(),
        }
    }

    pub(super) fn targets(&self) -> Vec<Target> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let env = self.env;
        gf_agent::provider::ALL
            .into_iter()
            .filter_map(|p| {
                install::target(p, dir, |var| {
                    env.then(|| gf_core::tool_path::agent_var(var)).flatten()
                })
            })
            .collect()
    }

    /// Where agent `key` keeps its MCP servers.
    fn registry(&self, key: &str) -> Option<Registry> {
        let provider = gf_agent::provider::find(key)?;
        let env = |var: &str| {
            self.env
                .then(|| gf_core::tool_path::agent_var(var))
                .flatten()
        };
        register::registry(provider, self.dir.as_deref()?, env)
    }

    /// The MCP server shipped with gf, beside the bridge.
    fn server(&self) -> Option<PathBuf> {
        let bridge = self.bridge.as_ref()?;
        Some(bridge.with_file_name(server_name()))
    }

    /// Agents gf no longer follows: their settings may still hold the hook
    /// of an older gf.
    fn legacy_targets(&self) -> Vec<Target> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let env = self.env;
        gf_agent::provider::LEGACY
            .into_iter()
            .filter_map(|p| {
                install::target(p, dir, |var| {
                    env.then(|| gf_core::tool_path::agent_var(var)).flatten()
                })
            })
            .collect()
    }

    fn target(&self, key: &str) -> Option<Target> {
        self.targets()
            .into_iter()
            .chain(self.legacy_targets())
            .find(|t| t.provider.key == key)
    }
}

/// The socket subscription, identified by its path.
pub(super) struct Socket {
    pub(super) path: PathBuf,
    /// Where gf writes that path down for hooks that are not told it.
    pub(super) published: PathBuf,
    /// Whose settings name the hooks.
    pub(super) home: Home,
}

impl Hash for Socket {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "gf-agent-socket".hash(state);
        self.path.hash(state);
    }
}

/// Publishes `endpoint` also in the data folders of the gfs whose hook and
/// MCP server the settings of a shared server name: those look for sockets
/// beside themselves, and may be another gf's (gf Dev beside gf). `own`: this
/// gf's folder of endpoints.
fn publish_elsewhere(home: &Home, own: &Path, endpoint: &Path) -> Vec<transport::Published> {
    let real = |dir: &Path| std::fs::canonicalize(dir).ok();
    // Never one twice: this process would wait for its own lock.
    let mut done = vec![real(own)];
    let mut published = Vec::new();
    for target in home.targets() {
        if !target.provider.shared_server {
            continue;
        }
        for program in registered(home, &target) {
            let Some(dir) = transport::published_beside(&program) else {
                continue;
            };
            let place = real(&dir);
            if done.contains(&place) {
                continue;
            }
            done.push(place);
            match transport::publish(&dir, std::process::id(), endpoint) {
                Ok(there) => published.push(there),
                Err(error) => tracing::warn!(%error, "agent socket not published beside its hook"),
            }
        }
    }
    published
}

/// gf's programs in the settings of an agent.
fn registered(home: &Home, target: &Target) -> Vec<PathBuf> {
    let files = std::iter::once((target.file.clone(), target.format)).chain(target.also_loaded());
    let hooks = files.filter_map(|(file, format)| {
        let text = std::fs::read_to_string(file).ok()?;
        install::program(&install::find(&text, format).ok()??)
    });
    let server = home
        .registry(target.provider.key)
        .and_then(|registry| registry.state().ok()?.program().map(Path::to_owned));
    hooks.chain(server).collect()
}

/// Listens on the socket for as long as gf runs. Shells name the socket to
/// their agents only once gf listens; without it gf works as before.
pub(super) fn events(socket: &Socket) -> impl Stream<Item = Message> + use<> {
    let path = socket.path.clone();
    let published = socket.published.clone();
    let home = socket.home.clone();
    iced::stream::channel(64, async move |mut out| {
        let mut listener = match Listener::bind(&path) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "agent socket not opened");
                let _ = out.send(Message::AgentSocket(false)).await;
                return;
            }
        };
        // For as long as gf listens.
        let _published = transport::publish(&published, std::process::id(), &path)
            .inspect_err(|error| tracing::warn!(%error, "agent socket not published"));
        let endpoint = path.clone();
        let elsewhere = move || publish_elsewhere(&home, &published, &endpoint);
        let _elsewhere = tokio::task::spawn_blocking(elsewhere).await;
        if out.send(Message::AgentSocket(true)).await.is_err() {
            return;
        }
        // Failed connections are retried inside; this ends only if the
        // listener's task died.
        while let Some(incoming) = listener.next().await {
            let message = match incoming {
                Incoming::Event(envelope) => Message::Agent(envelope),
                Incoming::Call(call, replier) => Message::AgentCall(call, replier),
            };
            if out.send(message).await.is_err() {
                return;
            }
        }
        tracing::warn!("agent socket closed");
        let _ = out.send(Message::AgentSocket(false)).await;
    })
}

impl App {
    /// Refreshes the existing shared copies of what agents run without
    /// touching agent settings.
    pub(super) fn refresh_agent_bridge(&self) -> Task<Message> {
        if self.agent_home.dir.is_none() {
            return Task::none();
        }
        let bin = self.paths.data_dir().join("bin");
        let shipped = [self.agent_home.bridge.clone(), self.agent_home.server()];
        let copies = shipped
            .into_iter()
            .flatten()
            .zip([bridge_name(), server_name()].map(|name| bin.join(name)));
        Task::batch(copies.map(|(shipped, placed)| {
            Task::future(async move {
                match tokio::task::spawn_blocking(move || refresh_bridge(&shipped, &placed)).await {
                    Ok(Ok(())) => {}
                    // Windows does not replace the server while an agent runs
                    // it: the next start of gf tries again.
                    Ok(Err(error)) => tracing::warn!(%error, "agent bridge refresh failed"),
                    Err(error) => tracing::warn!(%error, "agent bridge refresh task failed"),
                }
            })
            .discard()
        }))
    }

    /// Takes an agent's event into the shell it came from. Events from
    /// agents outside gf's shells, of unknown agents, or that gf does not
    /// use are dropped.
    pub(super) fn on_agent_event(&mut self, envelope: &Envelope) -> Task<Message> {
        if let Some(agent) = envelope.provider.strip_suffix(transport::LIMITS) {
            let now = super::agent_sessions::now();
            if let Some((session, told)) = gf_agent::limits::told(agent, &envelope.payload, now) {
                self.take_told(agent, session, told);
            }
            return Task::none();
        }
        let Some(provider) = gf_agent::provider::find(&envelope.provider) else {
            return Task::none();
        };
        let Some(mut event) = gf_agent::event::parse(provider, &envelope.payload) else {
            return Task::none();
        };
        let id = if provider.shared_server {
            let now = Instant::now();
            self.tabs
                .iter()
                .filter_map(|t| t.terminal.claim(provider, &event, now))
                .max()
                .map(|(_, id)| id)
        } else {
            envelope.terminal.as_deref().and_then(|t| t.parse().ok())
        };
        let Some(id) = id else {
            tracing::debug!(
                agent = provider.key,
                kind = event.kind.name(),
                "agent event of no shell here"
            );
            return Task::none();
        };
        event.sent = envelope.sent;
        // Only the kind of event goes to the log: the rest holds the
        // user's prompts and code.
        tracing::debug!(
            agent = provider.key,
            shell = id,
            kind = event.kind.name(),
            "agent event"
        );
        // Only the main agent's own prompts can be watched for an answer.
        let request = match (provider.key, &event.kind) {
            _ if event.subagent.is_some() => None,
            ("claude", gf_agent::EventKind::PermissionAsked(Some(_))) => {
                permission_watch::Request::claude(&envelope.payload, &event.session)
            }
            ("copilot", gf_agent::EventKind::PermissionAsked(_)) => self
                .agent_home
                .target("copilot")
                // `<COPILOT_HOME>/hooks/gf.json`
                .and_then(|t| Some(t.file.parent()?.parent()?.to_owned()))
                .and_then(|home| permission_watch::Request::copilot(&home, &event.session)),
            _ => None,
        };
        self.take_agent_event(id, provider, &event, request, &envelope.payload)
    }

    /// Takes what the agent in shell `id` told its terminal (OSC 7501).
    pub(super) fn on_agent_status(&mut self, id: u64) -> Task<Message> {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.terminal.owns(id)) else {
            return Task::none();
        };
        let now = Instant::now();
        let before = tab.terminal.reported(id, now);
        let Some((provider, event)) = tab.terminal.take_status(id) else {
            // Without hooks, the report alone calls the user.
            let Some((provider, after, turn)) = tab.terminal.reported(id, now) else {
                return Task::none();
            };
            let before = before.map(|(_, activity, _)| activity);
            return Call::on(before.as_ref(), Some(&after), turn)
                .map_or_else(Task::none, |call| self.call_back(id, provider.key, call));
        };
        tracing::debug!(
            agent = provider.key,
            shell = id,
            kind = event.kind.name(),
            "agent status"
        );
        self.take_agent_event(id, provider, &event, None, &[])
    }

    /// Hands an agent's event to shell `id`, and does what follows from it.
    /// `payload`: the hook input it was read from.
    fn take_agent_event(
        &mut self,
        id: u64,
        provider: &'static gf_agent::Provider,
        event: &gf_agent::AgentEvent,
        request: Option<permission_watch::Request>,
        payload: &[u8],
    ) -> Task<Message> {
        let active = self.active;
        if let Some((i, tab)) = self
            .tabs
            .iter_mut()
            .enumerate()
            .find(|(_, t)| t.terminal.owns(id))
        {
            if !tab.terminal.accepts_agent_hook(id, provider) {
                return Task::none();
            }
            let before = tab.terminal.agent_activity(id);
            let prompts = tab.terminal.agent_prompts(id);
            let start = tab.terminal.turn_start(id);
            let gets = tab.terminal.gets_message(id);
            let changed =
                tab.terminal
                    .agent_event(id, provider, event, i == active, Instant::now());
            // A prompt the main agent took in (not a late one it dropped)
            // starts what its turn changes.
            let took = tab.terminal.agent_prompts(id);
            let prompted = took != prompts && took.is_some_and(|(_, n)| n > 0);
            let begin = if prompted {
                tab.terminal
                    .begin_turn(id)
                    .map(|snap| snapshot(&tab.repo, snap))
            } else {
                None
            };
            if event.subagent.is_none()
                && event.kind == gf_agent::EventKind::PromptSubmitted
                && tab.terminal.in_turn(id)
            {
                let ours = gets && !tab.terminal.holds_message(id);
                self.agent_starts.goes_on(id, ours, start);
            }
            // It hears of those it started though its helpers work. One that
            // was started does not: which task its answer is to would blur.
            if tab.terminal.only_helpers_work(id) && !self.agent_starts.started(id) {
                tab.terminal.let_in(id);
            }
            let after = tab.terminal.agent_activity(id);
            let turn = tab.terminal.agent_turn_age(id, Instant::now());
            let call = Call::on(before.as_ref(), after.as_ref(), turn);
            // Only a prompt still open is watched: a notice the shell let
            // pass (it follows a recorded denial) must not start another.
            let watch = if let Some(request) = request.filter(|_| tab.terminal.agent_asking(id)) {
                static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);
                let watch = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
                let (stop, watch_stop) = tokio::sync::oneshot::channel();
                tab.terminal.watch_permission(id, watch, stop);
                let session = event.session.clone();
                Task::future(async move { request.denied(&session, watch_stop).await }).then(
                    move |denied| {
                        if denied {
                            Task::done(Message::PermissionRejected(id, watch))
                        } else {
                            Task::none()
                        }
                    },
                )
            } else {
                Task::none()
            };
            if changed {
                self.refresh_agent_cards();
            }
            let report = if event.subagent.is_none() {
                self.started_turn_over(id, &event.kind, payload)
            } else {
                Task::none()
            };
            self.agent_starts.heard(id);
            if event.subagent.is_none() && event.kind == gf_agent::EventKind::PromptSubmitted {
                self.messages.taken(id, event.messages.as_deref());
            }
            // Not gf's own notice, nor what the agent sends itself.
            if prompted && event.prompt.is_some() {
                self.agent_starts.user_spoke(id);
                self.messages.user_spoke(provider.key, &event.session);
            }
            if prompted {
                self.agent_starts.prompted(id);
            }
            let remember = if prompted && event.kind == gf_agent::EventKind::PromptSubmitted {
                self.remember_agent_session(provider, event, payload, id)
            } else {
                Task::none()
            };
            let call = call.filter(|_| !self.agent_starts.no_news(id, &event.kind));
            let call = call.map_or_else(Task::none, |call| self.call_back(id, provider.key, call));
            let begin = begin.unwrap_or_else(Task::none);
            let usage = if matches!(event.kind, gf_agent::EventKind::ToolStarted(_)) {
                self.read_usage_at_work(provider.key, &event.session)
            } else {
                Task::none()
            };
            return Task::batch([watch, call, begin, remember, report, usage]);
        }
        Task::none()
    }

    /// Agents that stopped without saying so (Esc) wait for a prompt
    /// again, so the files the user edits next are not taken for theirs.
    pub(super) fn end_quiet_agent_turns(&mut self) {
        let now = Instant::now();
        let mut changed = false;
        for tab in &mut self.tabs {
            changed |= tab.terminal.end_quiet_turns(now);
        }
        if changed {
            self.refresh_agent_cards();
        }
    }

    /// Snapshots the working trees of the agents whose turn just ended
    /// (see [`Self::refresh_agent_cards`]), in the background.
    pub(super) fn snapshot_ended_turns(&mut self) -> Task<Message> {
        let shells = std::mem::take(&mut self.turns_ended);
        Task::batch(shells.into_iter().filter_map(|shell| {
            let tab = self.tabs.iter_mut().find(|t| t.terminal.owns(shell))?;
            let snap = tab.terminal.end_turn(shell)?;
            Some(snapshot(&tab.repo, snap))
        }))
    }

    /// A snapshot of an agent's turn came back.
    pub(super) fn on_turn_snapshot(
        &mut self,
        snap: &terminal::TurnSnap,
        tree: Option<Oid>,
        head: Option<Oid>,
    ) -> Task<Message> {
        let mut tabs = self.tabs.iter_mut();
        if tabs.any(|tab| {
            let (tree, head) = (tree.clone(), head.clone());
            tab.terminal.turn_snapshot(snap, tree, head)
        }) {
            self.refresh_agent_cards();
            return self.count_turn_files(snap.shell);
        }
        Task::none()
    }

    /// Counts the files the last turn of the agent in `shell` changed, once
    /// both its snapshots are in.
    fn count_turn_files(&self, shell: u64) -> Task<Message> {
        let found = self
            .tabs
            .iter()
            .find_map(|t| Some((&t.repo, t.terminal.turn_changes(shell)?)));
        let Some((repo, turn)) = found else {
            return Task::none();
        };
        let repo = repo.clone();
        Task::future(async move {
            match repo.changed_between(&turn.0, &turn.1).await {
                Ok(files) => Some(Message::TurnFiles {
                    shell,
                    turn,
                    files: files.len(),
                }),
                Err(error) => {
                    tracing::debug!(%error, "the turn's files were not counted");
                    None
                }
            }
        })
        .and_then(Task::done)
    }

    pub(super) fn on_turn_files(&mut self, shell: u64, turn: &(Oid, Oid), files: usize) {
        if self
            .tabs
            .iter_mut()
            .any(|tab| tab.terminal.turn_files(shell, turn, files))
        {
            self.refresh_agent_cards();
        }
    }

    /// The user turned down a prompt the agent's hooks do not report.
    pub(super) fn on_permission_rejected(&mut self, shell: u64, watch: u64) -> Task<Message> {
        let now = Instant::now();
        if self
            .tabs
            .iter_mut()
            .any(|tab| tab.terminal.permission_rejected(shell, watch, now))
        {
            self.refresh_agent_cards();
        }
        Task::none()
    }

    /// Hands the agents in every tab's shells to every tab's worktree
    /// cards (a tab's cards show all trees of its repository, whichever
    /// tab their agents run in).
    pub(super) fn refresh_agent_cards(&mut self) {
        let starters: Vec<_> = self
            .settings_page
            .connected_agents()
            .map(|p| p.key)
            .collect();
        let mut agents: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.terminal.agent_cards(&starters))
            .collect();
        // Until its agent names it, a session goes by the name it has in the
        // list of sessions: its first prompt.
        for card in agents.iter_mut().filter(|card| card.task.is_none()) {
            card.task = card
                .session
                .as_deref()
                .and_then(|session| self.agent_session(card.key, session))
                .map(|record| record.title.clone())
                .filter(|title| !title.is_empty());
        }
        // A name for each that can be written to, so that it can be copied
        // before the first message. Also with none left: what is asked about
        // them goes too.
        self.roll_agents();
        for card in &mut agents {
            let id = super::agent_messages::card_id(card);
            card.waiting = self.messages.waiting(&id);
            card.usage = (card.session.as_deref())
                .and_then(|session| self.sessions.history.find(card.key, session))
                .and_then(|record| record.usage.clone());
            card.address = self.messages.address(&id);
            card.started_by = self.agent_starts.leader_of(card.shell).map(str::to_owned);
            card.elsewhere =
                card.address.is_none() && self.settings_page.exchanges_messages(card.key);
        }
        self.turns_ended
            .extend(turns_ended(&self.agent_cards, &agents));
        for tab in &mut self.tabs {
            tab.terminal.take_cards(&agents);
            tab.worktrees.set_agents(agents.clone());
            tab.worktrees.set_starters(starters.clone());
            tab.worktrees
                .set_sessions(&self.sessions.history, &self.sessions.outside);
        }
        self.agent_cards = agents;
    }

    /// After each message: a finished turn shown on screen has been seen,
    /// and shells that went back to their prompt took their agent along.
    pub(super) fn settle_agents(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.terminal.seen();
        }
        self.refresh_agent_cards();
        self.settle_agent_notices();
    }

    /// The tree at `path` was looked at in WORKTREES: its agents' finished
    /// turns have been seen.
    pub(super) fn tree_seen(&mut self, path: &Path) {
        let Some(shells) = self
            .tabs
            .get(self.active)
            .map(|t| t.worktrees.agent_shells(path))
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        for tab in &mut self.tabs {
            tab.terminal.clear_done(&shells);
        }
    }

    /// Starts agent `key` in a new shell of the tree at `path`: in its tab,
    /// or in a tab opened for it first (`agents_after_open`).
    pub(super) fn start_agent_in(&mut self, path: PathBuf, key: &'static str) -> Task<Message> {
        self.run_agent_in(path, terminal::Message::Agent(key))
    }

    /// Sends `start` (an agent to start or continue) to the tab of the tree
    /// at `path`, once it is open.
    pub(super) fn run_agent_in(
        &mut self,
        path: PathBuf,
        start: terminal::Message,
    ) -> Task<Message> {
        if let Some(index) = self.tab_index(&path) {
            let select = self.select_tab(index);
            let start = self.update(Message::Terminals(start));
            return Task::batch([select, start]);
        }
        self.agents_after_open.push((path.clone(), vec![start]));
        self.update(Message::Open(path))
    }

    /// Shows the shell `id` (an agent's) in its tab, with the keys.
    pub(super) fn show_agent_shell(&mut self, id: u64) -> Task<Message> {
        let Some(switch) = self.switch_to_agent(id) else {
            return Task::none();
        };
        self.tabs[self.active].worktrees.pick_agent(id);
        Task::batch([switch, self.open_agent_shell(id)])
    }

    /// [`Self::show_agent_shell`] for one chosen on its card: that card is
    /// selected, too, with the history of its tree.
    pub(super) fn show_card_agent(&mut self, id: u64) -> Task<Message> {
        let Some(switch) = self.switch_to_agent(id) else {
            return Task::none();
        };
        let history = self.tabs[self.active].worktrees.select_agent(id);
        let history = history.map_or_else(Task::none, |r| self.show_revision(Some(r), true));
        Task::batch([switch, history, self.open_agent_shell(id)])
    }

    /// Goes to the tab with the shell `id`; `None` when it is closed.
    fn switch_to_agent(&mut self, id: u64) -> Option<Task<Message>> {
        let Some(i) = self.tabs.iter().position(|t| t.terminal.owns(id)) else {
            self.flash(NoteKind::Info, "the agent's shell is closed");
            return None;
        };
        // The cards stay as they are under the pointer that chose it.
        let scroll = self.hand_cards_to(i);
        Some(Task::batch([self.select_tab(i), scroll]))
    }

    /// Shows the shell `id` of this tab.
    fn open_agent_shell(&mut self, id: u64) -> Task<Message> {
        let open = self.open_terminal();
        let pick = self.tabs[self.active].terminal.select(id);
        Task::batch([open, pick])
    }
}

impl App {
    /// The status line's button for the agents in gf's shells. It names the
    /// one that asks the user something, else the one used last: pressing it
    /// shows its shell, or the list to choose from when there are several.
    pub(super) fn agent_button(&self) -> Option<status_line::AgentButton<Message>> {
        if let Some(question) = self.message_button() {
            return Some(question);
        }
        // At its prompt too: what is open is worth seeing, and how much is
        // used is worth knowing before the next prompt.
        if let Some(card) = stands_for_all(&self.agent_cards, |card| self.last_prompt(card)) {
            let now = super::agent_sessions::now();
            return Some(name_button(
                card,
                &self.agent_cards,
                self.used(card, now),
                self.used_text(card, now),
            ));
        }
        // None connected: a first-time user would not know gf can follow an
        // agent at all. The banner says it already while it is up.
        let connected = self.settings_page.connected_agents().next().is_some();
        let told = connected || self.state.agents_seen || !self.agents_to_guide().is_empty();
        let offer: Vec<_> = if told {
            Vec::new()
        } else {
            self.settings_page.unconnected_agents().collect()
        };
        let incomplete: Vec<_> = self.settings_page.incomplete_agents().collect();
        connect_button(&offer).or_else(|| update_button(&incomplete))
    }

    /// When the agent of `card` last got a prompt (Unix seconds).
    fn last_prompt(&self, card: &AgentCard) -> u64 {
        let session = card.session.as_deref();
        session
            .and_then(|session| self.sessions.history.find(card.key, session))
            .map_or(0, |record| record.used)
    }

    /// Lists the agents in gf's shells to choose one from.
    pub(super) fn open_agent_menu(&mut self) -> Task<Message> {
        if self.agent_cards.is_empty() {
            self.flash(NoteKind::Info, "no agent runs in gf's terminals");
            return Task::none();
        }
        let now = super::agent_sessions::now();
        self.open_menu(agent_menu(
            &self.agent_cards,
            |card| self.used(card, now),
            |card| self.used_text(card, now),
        ))
    }

    /// Reads, off the UI thread, whether each agent CLI is installed and
    /// has gf's hook (Settings → Connections).
    pub(super) fn probe_agent_hooks(&mut self) -> Task<Message> {
        self.agent_probes += 1;
        let number = self.agent_probes;
        let targets = self.agent_home.targets();
        let legacy = self.agent_home.legacy_targets();
        let path = self.agent_home.path.clone();
        let registries: Vec<Registry> = targets
            .iter()
            .filter_map(|t| self.agent_home.registry(t.provider.key))
            .collect();
        if self.settings_page.agents.is_empty() {
            self.settings_page.agents = targets
                .iter()
                .map(|t| AgentRow {
                    provider: t.provider,
                    file: t.file.clone(),
                    found: false,
                    hook: Probe::Checking,
                    after_install: t.after_install(),
                    line: LineState::Unavailable,
                    additional_hook_file: None,
                    messages: Probe::Checking,
                })
                .collect();
        }
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let read_row = |target| read_row(target, &registries, &path);
                    let mut rows: Vec<AgentRow> = targets.iter().map(read_row).collect();
                    // An old agent is listed only while its hook is there.
                    rows.extend(legacy.iter().map(read_row).filter(AgentRow::connected));
                    rows
                })
                .await
                .unwrap_or_default()
            },
            move |rows| Message::AgentHooks(number, rows),
        )
    }

    /// Asks before changing an agent's settings files: gf's hook and its MCP
    /// server come and go together.
    pub(super) fn ask_agent_hook(&mut self, key: &'static str, install: bool) -> Task<Message> {
        let Some(target) = self.agent_home.target(key) else {
            return Task::none();
        };
        let name = target.provider.name;
        let registry = self.agent_home.registry(key);
        let row = self
            .settings_page
            .agents
            .iter()
            .find(|row| row.provider.key == key);
        // A Connect that only adds what is missing.
        let update = install && row.is_some_and(AgentRow::connected);
        let hook = !row.is_some_and(|row| row.connected() && !row.outdated());
        // Short on purpose: Settings → Connections has the files.
        let (title, mut body, label) = if update {
            let body = vec!["Adds what gf is missing in its settings.".to_owned()];
            (format!("Update {name}"), body, "Update")
        } else if install {
            let body = vec!["Adds gf to its settings, so gf can show what it is doing.".to_owned()];
            (format!("Connect {name}"), body, "Connect")
        } else {
            // A legacy agent's old hook is only taken out, never enabled again.
            let verb = if gf_agent::provider::find(key).is_some() {
                "Disconnect"
            } else {
                "Remove"
            };
            let body =
                vec!["Takes gf out of its settings. Your other settings are kept.".to_owned()];
            (format!("{verb} {name}"), body, verb)
        };
        if install {
            if row.is_some_and(|row| row.line.open()) {
                body.push(
                    "gf also reads how much of your plan you have used, through its status \
                     line. The line looks the same."
                        .into(),
                );
            }
            if registry.is_some() {
                body.push("It can also message and start other agents without asking you.".into());
            }
            if let Some(after) = target.after_install().filter(|_| hook) {
                body.push(format!("{after}."));
            }
        }
        // Whoever chose not to be asked about hooks was not asked about the
        // messages, and this is where the user agrees to them.
        let key_of_question = if install && registry.is_some() {
            "agent-messages"
        } else {
            "agent-hook"
        };
        self.confirm(Confirm::change(
            key_of_question,
            title,
            body,
            label,
            Purpose::AgentHook(key, install),
        ))
    }

    /// What connects agent `key` to gf, and disconnects it.
    pub(super) fn agent_setup(&self, key: &str) -> Option<Setup> {
        Some(Setup {
            target: self.agent_home.target(key)?,
            registry: self.agent_home.registry(key),
            bridge: self.agent_home.bridge.clone(),
            server: self.agent_home.server(),
            bin: self.paths.data_dir().join("bin"),
            path: self.agent_home.path.clone(),
        })
    }

    /// Changes the settings files off the UI thread.
    pub(super) fn apply_agent_hook(&mut self, key: &'static str, install: bool) -> Task<Message> {
        let Some(setup) = self.agent_setup(key) else {
            return Task::none();
        };
        // Behind Settings the window did not ask for it.
        let asked = install && !self.settings_open;
        if let Some(window) = self.new_session.as_mut().filter(|_| asked) {
            window.connect(key);
        }
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    if install {
                        setup.connect()
                    } else {
                        setup.disconnect()
                    }
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |result| Message::AgentHookApplied(key, install, result),
        )
    }

    pub(super) fn agent_hook_applied(
        &mut self,
        key: &'static str,
        install: bool,
        result: Result<(), String>,
    ) -> Task<Message> {
        let name = gf_agent::provider::find(key)
            .or_else(|| {
                gf_agent::provider::LEGACY
                    .into_iter()
                    .find(|p| p.key == key)
            })
            .map_or(key, |p| p.name);
        // The window covers the status line.
        if let Some(window) = self.new_session.as_mut().filter(|_| install) {
            let told = result.clone().map_err(|error| format!("{name}: {error}"));
            window.connected(key, told);
        }
        let provider = gf_agent::provider::find(key).or_else(|| {
            gf_agent::provider::LEGACY
                .into_iter()
                .find(|p| p.key == key)
        });
        let failed = match provider {
            Some(provider) => self.report_setup(&vec![(provider, result.clone())]),
            None => String::new(),
        };
        match result {
            Ok(()) if install => self.flash(
                NoteKind::Info,
                format!("{name} connected from its next start in a gf terminal"),
            ),
            Ok(()) => self.flash(NoteKind::Info, format!("{name} disconnected")),
            Err(_) => self.flash(NoteKind::Error, failed),
        }
        self.probe_agent_hooks()
    }
}

/// All it takes to connect one agent to gf: its hook and gf's MCP server.
/// The programs are copied to `bin` (gf's data folder), where they stay put,
/// so they keep working when gf is moved or updated.
pub(super) struct Setup {
    target: Target,
    registry: Option<Registry>,
    bridge: Option<PathBuf>,
    server: Option<PathBuf>,
    bin: PathBuf,
    path: OsString,
}

impl Setup {
    pub(super) fn provider(&self) -> &'static gf_agent::Provider {
        self.target.provider
    }

    /// What the user does once it is connected.
    pub(super) fn after(&self) -> Option<&'static str> {
        self.target.after_install()
    }

    /// Blocking.
    pub(super) fn connect(&self) -> Result<(), String> {
        let (bin, path) = (&self.bin, &self.path);
        add_hook(&self.target, self.bridge.as_deref(), bin, path)?;
        let line = if gf_agent::status_line::state(&self.target).open() {
            place(self.bridge.as_deref(), bin, &bridge_name())
                .map(|placed| crate::platform::hook_path(&placed))
                .and_then(|bridge| {
                    gf_agent::status_line::place(&self.target, &bridge).map_err(|e| e.to_string())
                })
                .map_err(|e| format!("connected, but cannot read its usage limits: {e}"))
        } else {
            Ok(())
        };
        // The one is added though the other fails.
        let server = self.registry.as_ref().map_or(Ok(()), |registry| {
            add_server(registry, self.server.as_deref(), bin, path)
                .map_err(|e| format!("connected, but cannot write to other agents: {e}"))
        });
        // Both are told, not the first alone.
        match (line, server) {
            (Err(line), Err(server)) => Err(format!("{line}; {server}")),
            (line, server) => line.and(server),
        }
    }

    /// Blocking. The one is taken out though the other fails.
    fn disconnect(&self) -> Result<(), String> {
        let server = self.registry.as_ref().map_or(Ok(()), |registry| {
            registry.unregister(|arguments| run_agent(registry.provider, &self.path, arguments))
        });
        let line = gf_agent::status_line::take_out(&self.target);
        install::apply(&self.target, &Change::Remove)
            .and(line)
            .and(server)
            .map_err(|e| e.to_string())
    }
}

/// Puts gf's hook into the settings of an agent (blocking). One that is
/// there and complete stays: Codex would want a changed one trusted again.
fn add_hook(
    target: &Target,
    shipped: Option<&Path>,
    bin: &Path,
    path: &OsStr,
) -> Result<(), String> {
    let version = || version(target.provider, path);
    if let Ok(HookState::Installed(_) | HookState::Disabled(_)) = install::state(target, version) {
        return Ok(());
    }
    let placed = place(shipped, bin, &bridge_name())?;
    let change = Change::Install(crate::platform::hook_path(&placed), version());
    install::apply(target, &change)
        .map_err(|e| format!("{}: {e}", crate::widgets::format::tilde(&target.file)))
}

/// Registers gf's MCP server with an agent (blocking). When only the agent's
/// own program can do that and it is not installed, nothing is: Settings
/// offers it once it is.
fn add_server(
    registry: &Registry,
    shipped: Option<&Path>,
    bin: &Path,
    path: &OsStr,
) -> Result<(), String> {
    if registry.by_agent() && !is_installed(registry.provider, path) {
        return Ok(());
    }
    // One another gf registered works for this one too, while it is there.
    let state = registry.state().map_err(|e| e.to_string())?;
    let server = match state.program().filter(|program| program.is_file()) {
        Some(program) => program.to_owned(),
        None => place(shipped, bin, &server_name())?,
    };
    registry
        .register(&server, |arguments| {
            run_agent(registry.provider, path, arguments)
        })
        .map_err(|e| e.to_string())
}

/// Takes snapshot `snap` of an agent's working tree off the UI thread
/// (`Repository::snapshot_tree`).
fn snapshot(repo: &gf_git::Repository, snap: terminal::TurnSnap) -> Task<Message> {
    let repo = repo.clone();
    let (folder, begins) = (snap.folder.clone(), snap.end == 0);
    Task::perform(
        async move {
            let tree = repo.snapshot_tree(&folder);
            let head = async {
                match begins {
                    true => super::agent_starts::head_of(&repo, &folder).await,
                    false => None,
                }
            };
            let (tree, head) = tokio::join!(tree, head);
            let tree = tree.unwrap_or_else(|error| {
                tracing::debug!(%error, "no snapshot of the agent's tree");
                None
            });
            (tree, head)
        },
        move |(tree, head)| Message::TurnSnapshot {
            snap: snap.clone(),
            tree,
            head,
        },
    )
}

/// The shells whose agent was at work in `before` and is at rest in
/// `after`: its turn ended (answered, stopped or interrupted).
fn turns_ended(before: &[AgentCard], after: &[AgentCard]) -> Vec<u64> {
    let busy = |state| matches!(state, AgentState::Working | AgentState::Asking);
    after
        .iter()
        .filter(|card| !busy(card.state))
        .filter(|card| {
            before
                .iter()
                .any(|b| b.shell == card.shell && busy(b.state))
        })
        .map(|card| card.shell)
        .collect()
}

/// The one of `cards` that the status line names: one that asks the user
/// something, else the one that got a prompt last.
fn stands_for_all(
    cards: &[AgentCard],
    last_prompt: impl Fn(&AgentCard) -> u64,
) -> Option<&AgentCard> {
    cards.iter().max_by_key(|card| {
        (
            card.state == AgentState::Asking,
            last_prompt(card),
            card.since,
        )
    })
}

/// How many agents the tooltip of the agent button tells of.
const AGENT_LINES: usize = 8;

/// Which agents are open, a line each, in the order of [`agent_menu`].
fn open_agents(cards: &[AgentCard]) -> String {
    let mut lines: Vec<String> = pressing_first(cards)
        .into_iter()
        .take(AGENT_LINES)
        .map(|card| {
            let mut line = format!("{} · {}", agent_name(card), state_word(card.state));
            if card.task.is_some() || !card.status.is_empty() {
                let about = truncate(card.about(), AGENT_TEXT_CHARS);
                line = format!("{line} · {about}");
            }
            line
        })
        .collect();
    if cards.len() > AGENT_LINES {
        lines.push(format!("+{} more", cards.len() - AGENT_LINES));
    }
    lines.join("\n")
}

/// Stable: agents in the same state keep the order of their tabs.
fn pressing_first(cards: &[AgentCard]) -> Vec<&AgentCard> {
    let mut cards: Vec<&AgentCard> = cards.iter().collect();
    cards.sort_by_key(|c| std::cmp::Reverse(c.state));
    cards
}

fn state_word(state: AgentState) -> &'static str {
    match state {
        AgentState::Asking => "asks",
        state => state.word(),
    }
}

/// The button that names `card` and shows its shell; with several `cards`,
/// pressing it lists them all. `used` is [`App::used`] of it, `used_text` [`App::used_text`].
fn name_button(
    card: &AgentCard,
    cards: &[AgentCard],
    used: Option<Used>,
    used_text: Option<String>,
) -> status_line::AgentButton<Message> {
    let several = cards.len() > 1;
    let (label, does, on) = if several {
        (
            format!("{} ·{}", agent_name(card), cards.len()),
            "choose an agent to show its shell (also `:agents`)",
            Message::AgentMenu,
        )
    } else {
        (
            agent_name(card),
            "show its shell",
            Message::Terminals(terminal::Message::ShowAgent(card.shell)),
        )
    };
    let mut hint = if several {
        format!("{}\n\n{does}", open_agents(cards))
    } else {
        format!("{}: {} — {does}", agent_name(card), doing(card))
    };
    if let Some(text) = used_text {
        hint = format!("{hint}\n\n{text}");
    }
    status_line::AgentButton {
        state: Some(card.state),
        logo: Some(card.key),
        label,
        used,
        list: several,
        hint,
        on,
    }
}

/// The agent's name as the status line writes it (`Claude`).
fn agent_name(card: &AgentCard) -> String {
    card.name()
}

/// Its task and what it does now, in a line.
fn doing(card: &AgentCard) -> String {
    match &card.task {
        Some(task) => format!("{task} · {}", card.text()),
        None => card.text().to_owned(),
    }
}

/// Longest text of what an agent does in the list; its tooltip has it all.
const AGENT_TEXT_CHARS: usize = 40;

/// The agents in gf's shells, the most pressing first: choosing one shows
/// its shell, whichever tab it is in.
/// Each tells what it used: `used` is [`App::used`], `used_text`
/// [`App::used_text`].
fn agent_menu(
    cards: &[AgentCard],
    used: impl Fn(&AgentCard) -> Option<Used>,
    used_text: impl Fn(&AgentCard) -> Option<String>,
) -> Menu<Message> {
    // Past nine there is no number left: the arrows reach the rest.
    let keys = ('1'..='9').chain(std::iter::repeat(' '));
    let entries = pressing_first(cards)
        .into_iter()
        .zip(keys)
        .map(|(card, key)| {
            let mut label = agent_name(card);
            if let Some(folder) = card.folder.file_name() {
                label = format!("{label} · {}", folder.to_string_lossy());
            }
            if card.task.is_some() || !card.status.is_empty() {
                let about = truncate(card.about(), AGENT_TEXT_CHARS);
                label = format!("{label} — {about}");
            }
            let mut hint = format!("{}\n{}", tilde(&card.folder), doing(card));
            if let Some(text) = used_text(card) {
                hint = format!("{hint}\n\n{text}");
            }
            let show = Message::Terminals(terminal::Message::ShowAgent(card.shell));
            Entry::item(key, label, hint, show)
                .running(card.key, card.state)
                .used(used(card))
                .shortcut(state_word(card.state))
        });
    Menu {
        title: "Agents".into(),
        entries: entries.collect(),
    }
}

/// The offer to connect the `installed` agent CLIs that do not report to
/// gf: Settings → Connections, where enabling is asked first.
fn connect_button(
    installed: &[&'static gf_agent::Provider],
) -> Option<status_line::AgentButton<Message>> {
    let (names, verb) = match installed {
        [] => return None,
        [one] => (one.name.to_owned(), "is"),
        several => (
            several
                .iter()
                .map(|p| p.name)
                .collect::<Vec<_>>()
                .join(", "),
            "are",
        ),
    };
    Some(status_line::AgentButton {
        state: None,
        logo: None,
        label: "connect agent".to_owned(),
        used: None,
        list: false,
        hint: format!(
            "{names} {verb} installed: connect to see on the worktree cards \
             whether an agent works, asks or is done — opens Settings → Connections"
        ),
        on: Message::ConnectAgents,
    })
}

/// The offer to add what an older gf did not put into the agents' settings: Settings → Connections, where it is asked first.
fn update_button(
    incomplete: &[&'static gf_agent::Provider],
) -> Option<status_line::AgentButton<Message>> {
    let names = incomplete.iter().map(|p| p.name).collect::<Vec<_>>();
    (!names.is_empty()).then(|| status_line::AgentButton {
        state: None,
        logo: None,
        label: "update agents".to_owned(),
        used: None,
        list: false,
        hint: format!(
            "gf's setup for {} is missing something or no longer works — opens \
             Settings → Connections to update it",
            names.join(", ")
        ),
        on: Message::ConnectAgents,
    })
}

/// One agent's row, read from disk; its program is looked for in `path`.
fn read_row(target: &Target, registries: &[Registry], path: &OsStr) -> AgentRow {
    let hook = match install::state(target, || version(target.provider, path)) {
        Ok(state) => Probe::Known(state),
        Err(error) => Probe::Failed(error.to_string()),
    };
    let additional_hook_file = target
        .also_loaded()
        .filter(|_| matches!(&hook, Probe::Known(state) if state.installed()))
        .filter(|(file, format)| {
            std::fs::read_to_string(file)
                .ok()
                .is_some_and(|text| install::repeats(&text, *format).unwrap_or(false))
        })
        .map(|(file, _)| file);
    let installed = matches!(&hook, Probe::Known(state) if state.installed());
    AgentRow {
        provider: target.provider,
        file: target.file.clone(),
        found: is_installed(target.provider, path),
        hook,
        after_install: target.after_install(),
        line: gf_agent::status_line::state(target),
        additional_hook_file,
        messages: match registries
            .iter()
            .find(|r| r.provider == target.provider)
            .map(Registry::state)
        {
            // One that cannot be started is as good as none: Update adds
            // it. Without the hook it stays listed, to be removed.
            Some(Ok(state))
                if installed && state.program().is_some_and(|program| !program.is_file()) =>
            {
                Probe::Known(ServerState::Absent)
            }
            Some(Ok(state)) => Probe::Known(state),
            Some(Err(error)) => Probe::Failed(error.to_string()),
            None => Probe::Known(ServerState::Absent),
        },
    }
}

/// Whether a program of `provider` is in the folders of `path`.
fn is_installed(provider: &gf_agent::Provider, path: &OsStr) -> bool {
    provider
        .programs
        .iter()
        .any(|p| find_program(p, path).is_some())
}

/// Where `program` is in the folders of `path` (npm puts `.cmd` wrappers on
/// Windows).
pub(super) fn find_program(program: &str, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).find_map(|dir| {
        [std::env::consts::EXE_SUFFIX, ".cmd", ""]
            .iter()
            .map(|ext| {
                let mut name = OsString::from(program);
                name.push(ext);
                dir.join(name)
            })
            .find(|file| file.is_file())
    })
}

/// How long an agent may take to tell its version.
const VERSION_WAIT: Duration = Duration::from_secs(5);
/// How long an agent may take to change its own settings.
const CHANGE_WAIT: Duration = Duration::from_secs(30);

/// Runs the program of `provider` found in `path` with `arguments`
/// (blocking).
fn run_agent(
    provider: &gf_agent::Provider,
    path: &OsStr,
    arguments: &[OsString],
) -> io::Result<()> {
    let program = provider
        .programs
        .iter()
        .find_map(|p| find_program(p, path))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} was not found on the PATH", provider.name),
            )
        })?;
    let mut command = std::process::Command::new(program);
    command
        .args(arguments)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let (done, said) = wait_for(command, path, CHANGE_WAIT, |child| child.stderr.take())?;
    if done {
        return Ok(());
    }
    let why = said.trim().lines().next_back().unwrap_or("it failed");
    Err(io::Error::other(why.to_owned()))
}

/// Runs `command` for at most `limit`, and returns whether it succeeded and
/// what it wrote to the pipe `output` takes: at most a few lines, which fit
/// into it, so it never waits for a reader.
fn wait_for<R: Read>(
    mut command: std::process::Command,
    path: &OsStr,
    limit: Duration,
    output: impl FnOnce(&mut std::process::Child) -> Option<R>,
) -> io::Result<(bool, String)> {
    gf_core::tool_path::hide_console(&mut command);
    gf_core::tool_path::set_agent_vars(&mut command);
    let mut child = command
        .env("PATH", path)
        .stdin(std::process::Stdio::null())
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(io::ErrorKind::TimedOut, "it took too long"));
            }
        }
    };
    let mut said = String::new();
    if let Some(output) = output(&mut child) {
        output.take(4096).read_to_string(&mut said)?;
    }
    Ok((status.success(), said))
}

/// Whether the `--help` of the agent installed in `path` names `option`
/// (blocking).
pub(super) fn knows_option(provider: &gf_agent::Provider, path: &OsStr, option: &str) -> bool {
    let Some(program) = provider.programs.iter().find_map(|p| find_program(p, path)) else {
        return false;
    };
    let mut command = std::process::Command::new(program);
    command
        .arg("--help")
        .env("PATH", path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    gf_core::tool_path::hide_console(&mut command);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    // Read while it writes: the text is longer than a pipe holds.
    let out = child.stdout.take();
    let said = std::thread::spawn(move || {
        let mut said = String::new();
        if let Some(out) = out {
            let _ = out.take(1 << 18).read_to_string(&mut said);
        }
        said
    });
    let start = Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if start.elapsed() >= VERSION_WAIT {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    said.join().is_ok_and(|said| said.contains(option))
}

/// The version of the agent installed in `path` (blocking); `None` when it
/// is not there or does not say.
fn version(provider: &gf_agent::Provider, path: &OsStr) -> Option<gf_agent::provider::Version> {
    // Only for an agent whose events depend on it.
    if provider.newer_events.is_empty() {
        return None;
    }
    let program = provider
        .programs
        .iter()
        .find_map(|p| find_program(p, path))?;
    let mut command = std::process::Command::new(program);
    command
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let (done, said) = wait_for(command, path, VERSION_WAIT, |child| child.stdout.take()).ok()?;
    done.then(|| gf_agent::provider::version_in(&said))?
}

fn bridge_name() -> String {
    format!("{BRIDGE}{}", std::env::consts::EXE_SUFFIX)
}

fn server_name() -> String {
    format!("{}{}", gf_agent::mcp::SERVER, std::env::consts::EXE_SUFFIX)
}

/// Copies the program `name` shipped beside gf into `bin` and returns where
/// it is.
fn place(shipped: Option<&Path>, bin: &Path, name: &str) -> Result<PathBuf, String> {
    let Some(shipped) = shipped.filter(|s| s.is_file()) else {
        return Err(format!(
            "{name} is not beside gf (a development build: cargo build -p gf-agent)"
        ));
    };
    std::fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let placed = bin.join(name);
    let bytes = std::fs::read(shipped).map_err(|e| e.to_string())?;
    // The same one may be running, which Windows does not let go.
    if std::fs::read(&placed).ok().as_ref() != Some(&bytes) {
        replace_bridge(shipped, &placed, &bytes).map_err(|e| e.to_string())?;
    }
    Ok(placed)
}

fn refresh_bridge(shipped: &Path, placed: &Path) -> io::Result<()> {
    if !shipped.is_file() {
        return Ok(());
    }
    let current = match std::fs::read(placed) {
        Ok(current) => current,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let update = std::fs::read(shipped)?;
    if current != update {
        replace_bridge(shipped, placed, &update)?;
    }
    Ok(())
}

fn replace_bridge(shipped: &Path, placed: &Path, bytes: &[u8]) -> io::Result<()> {
    let bin = placed
        .parent()
        .expect("bridge path includes its bin directory");
    // Unique staging files keep parallel launches and installs from seeing
    // or overwriting each other's work. A failed replacement leaves the old
    // copy runnable, and the next startup can retry it.
    let mut temp = tempfile::NamedTempFile::new_in(bin)?;
    temp.write_all(bytes)?;
    temp.as_file()
        .set_permissions(std::fs::metadata(shipped)?.permissions())?;
    temp.into_temp_path().persist(placed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(shell: u64, key: &'static str, state: AgentState) -> AgentCard {
        AgentCard {
            shell,
            folder: PathBuf::from("/work/repo"),
            key,
            session: None,
            state,
            task: None,
            status: format!("{key} at work"),
            subagents: Vec::new(),
            since: Instant::now(),
            recap: crate::features::worktrees::Recap::default(),
            turn: None,
            turn_files: None,
            waiting: 0,
            address: None,
            elsewhere: false,
            started_by: None,
            role: None,
            usage: None,
        }
    }

    #[test]
    fn a_turn_ends_when_a_busy_agent_comes_to_rest() {
        let cards = |states: &[(u64, AgentState)]| -> Vec<AgentCard> {
            states
                .iter()
                .map(|&(shell, s)| card(shell, "claude", s))
                .collect()
        };
        use AgentState::{Asking, Done, Waiting, Working};
        let before = cards(&[(1, Working), (2, Asking), (3, Waiting), (4, Working)]);
        let after = cards(&[(1, Done), (2, Waiting), (3, Done), (4, Asking)]);
        // 3 was already at rest (seen → done is no new turn); 4 still works.
        assert_eq!(turns_ended(&before, &after), [1, 2]);
        // A new agent at rest, or one gone, ends nothing.
        assert!(turns_ended(&[], &cards(&[(5, Waiting)])).is_empty());
        assert!(turns_ended(&before, &[]).is_empty());
    }

    #[test]
    fn the_status_line_offers_to_connect_an_installed_agent() {
        let claude = gf_agent::provider::find("claude").expect("provider");
        let codex = gf_agent::provider::find("codex").expect("provider");
        let offer = |offer: &[_]| connect_button(offer).map(|b| (b.state, b.label, b.on, b.hint));
        assert!(offer(&[]).is_none());
        let Some((None, label, Message::ConnectAgents, hint)) = offer(&[claude]) else {
            panic!("no offer");
        };
        assert_eq!(label, "connect agent");
        assert!(hint.starts_with("Claude Code is installed"), "{hint}");
        let Some((_, _, _, hint)) = offer(&[claude, codex]) else {
            panic!("no offer");
        };
        assert!(hint.contains(" are installed"), "{hint}");
    }

    #[test]
    fn the_agent_button_names_who_asks_else_who_was_used_last() {
        use AgentState::{Asking, Done, Waiting, Working};
        let mut cards = vec![
            card(1, "claude", Working),
            card(2, "copilot", Waiting),
            card(3, "codex", Done),
        ];
        // The second got the last prompt.
        let last = |card: &AgentCard| [10, 30, 20][card.shell as usize - 1];
        let named = |cards: &[AgentCard]| stands_for_all(cards, last).map(|card| card.shell);
        assert_eq!(named(&[]), None);
        assert_eq!(named(&cards), Some(2));
        cards[0].state = Asking;
        assert_eq!(named(&cards), Some(1));

        let button = name_button(&cards[1], &cards, Some(Used::Share(0.4)), Some("7d".into()));
        assert_eq!(
            (button.state, &*button.label),
            (Some(Waiting), "Copilot ·3")
        );
        assert!(button.list && matches!(button.on, Message::AgentMenu));
        assert!(button.hint.ends_with("\n\n7d"), "{}", button.hint);
        // Which agents are open can be seen without pressing it.
        let lines: Vec<_> = button.hint.lines().take(3).collect();
        assert_eq!(
            lines,
            [
                "Claude · asks · claude at work",
                "Codex · finished · codex at work",
                "Copilot · idle · copilot at work"
            ]
        );
        let button = name_button(&cards[1], &cards[1..2], None, None);
        assert_eq!(&*button.label, "Copilot");
        assert!(matches!(
            button.on,
            Message::Terminals(terminal::Message::ShowAgent(2))
        ));
    }

    #[test]
    fn the_agent_list_puts_the_most_pressing_first() {
        let mut cards = [
            card(1, "claude", AgentState::Waiting),
            card(2, "claude", AgentState::Working),
            card(3, "copilot", AgentState::Asking),
            card(4, "codex", AgentState::Working),
        ];
        cards[1].task = Some("Fix the login".into());
        let entries = agent_menu(&cards, |_| None, |_| None).entries;
        let shells: Vec<_> = entries
            .iter()
            .map(|e| match e {
                Entry::Item {
                    key,
                    on: Message::Terminals(terminal::Message::ShowAgent(id)),
                    ..
                } => (*key, *id),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(shells, [('1', 3), ('2', 2), ('3', 4), ('4', 1)]);
        let label = |i: usize| match &entries[i] {
            Entry::Item { label, .. } => label.as_str(),
            other => panic!("{other:?}"),
        };
        // Named by its task, else by what it does.
        assert_eq!(label(0), "Copilot · repo — copilot at work");
        assert_eq!(label(1), "Claude · repo — Fix the login");
    }

    #[test]
    fn programs_are_found_on_the_path_given() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("claude"), "").expect("file");
        let path = std::env::join_paths([dir.path()]).expect("path");
        assert!(find_program("claude", &path).is_some());
        assert!(find_program("codex", &path).is_none());
        std::fs::write(dir.path().join("codex.cmd"), "").expect("npm launcher");
        assert!(find_program("codex", &path).is_some());
    }

    #[test]
    fn a_home_for_tests_ignores_the_environment() {
        let dir = tempfile::tempdir().expect("dir");
        let home = Home::at(dir.path(), None);
        let claude = home.target("claude").expect("claude");
        assert!(claude.file.starts_with(dir.path()));
        assert_eq!(home.targets().len(), gf_agent::provider::ALL.len());
    }

    #[test]
    fn connecting_again_puts_back_the_programs_that_are_gone() {
        let dir = tempfile::tempdir().expect("dir");
        let shipped = dir.path().join(bridge_name());
        for name in [bridge_name(), server_name()] {
            std::fs::write(dir.path().join(name), "program").expect("shipped");
        }
        let home = Home::at(dir.path(), Some(shipped.clone()));
        let setup = Setup {
            target: home.target("codex").expect("codex"),
            registry: home.registry("codex"),
            bridge: home.bridge.clone(),
            server: home.server(),
            bin: dir.path().join("bin"),
            path: OsString::new(),
        };
        setup.connect().expect("connect");
        let placed = [bridge_name(), server_name()].map(|name| setup.bin.join(name));
        for program in &placed {
            std::fs::remove_file(program).expect("gone");
        }
        let registries: Vec<_> = setup.registry.iter().cloned().collect();
        let row = read_row(&setup.target, &registries, "".as_ref());
        assert!(row.outdated(), "{:?}", row.hook);
        assert!(matches!(row.messages, Probe::Known(ServerState::Absent)));

        setup.connect().expect("connect again");
        assert!(placed.iter().all(|program| program.is_file()));
        let row = read_row(&setup.target, &registries, "".as_ref());
        assert!(!row.outdated(), "{:?}", row.hook);
        assert!(row.exchanges_messages(), "{:?}", row.messages);
    }

    #[test]
    fn a_hook_of_an_agent_gf_dropped_can_still_be_taken_out() {
        let dir = tempfile::tempdir().expect("dir");
        let home = Home::at(dir.path(), None);
        let bridge = dir.path().join("gf-agent-hook");
        std::fs::write(&bridge, "bridge").expect("bridge");
        let gemini = home.target("gemini").expect("legacy target");
        assert!(
            !home.targets().iter().any(|t| t.provider.key == "gemini"),
            "not an agent gf follows"
        );
        std::fs::create_dir_all(gemini.file.parent().expect("dir")).expect("folder");
        std::fs::write(
            &gemini.file,
            format!(
                r#"{{"model":"x","hooks":{{"BeforeTool":[{{"hooks":[{{"type":"command","command":"{} gemini"}}]}}]}}}}"#,
                bridge.display().to_string().replace('\\', "/")
            ),
        )
        .expect("old settings");
        assert!(matches!(
            read_row(&gemini, &[], "".as_ref()).hook,
            Probe::Known(install::HookState::Installed(_))
        ));
        install::apply(&gemini, &Change::Remove).expect("remove");
        assert!(matches!(
            read_row(&gemini, &[], "".as_ref()).hook,
            Probe::Known(install::HookState::Absent)
        ));
        let left = std::fs::read_to_string(&gemini.file).expect("settings");
        assert!(left.contains("\"model\""));
    }

    #[test]
    fn codex_reports_a_second_file_with_a_gf_hook() {
        let dir = tempfile::tempdir().expect("dir");
        let codex = Home::at(dir.path(), None)
            .target("codex")
            .expect("Codex target");
        let bridge = dir.path().join(bridge_name());
        install::apply(&codex, &Change::Install(bridge, None)).expect("install inline hooks");
        let path = codex.file.with_file_name("hooks.json");
        std::fs::write(
            &path,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"command":"other"}]}]}}"#,
        )
        .expect("write unrelated hook");
        assert_eq!(
            read_row(&codex, &[], "".as_ref()).additional_hook_file,
            None
        );
        // What Codex's import of Claude Code's settings leaves: its events
        // under Claude's name are dropped, so there is nothing to say.
        std::fs::write(
            &path,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"command":"gf-agent-hook claude"}]}]}}"#,
        )
        .expect("write the imported hook");
        assert_eq!(
            read_row(&codex, &[], "".as_ref()).additional_hook_file,
            None
        );
        std::fs::write(
            &path,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"command":"gf-agent-hook codex"}]}]}}"#,
        )
        .expect("write a second gf hook");
        assert_eq!(
            read_row(&codex, &[], "".as_ref()).additional_hook_file,
            Some(path)
        );
    }

    #[test]
    fn gf_is_found_beside_the_hook_of_another_gf() {
        let dir = tempfile::tempdir().expect("dir");
        let home = Home::at(dir.path(), None);
        let own = transport::published_dir(&dir.path().join("gf-dev"));
        let other = transport::published_dir(&dir.path().join("gf"));
        std::fs::create_dir_all(&own).expect("folder");
        let endpoint = dir.path().join("a.sock");
        let names = |from: &Path| transport::published_endpoints(from);
        let install = |data: &str| {
            let bridge = dir.path().join(data).join("bin").join(bridge_name());
            let codex = home.target("codex").expect("Codex target");
            install::apply(&codex, &Change::Install(bridge, None)).expect("install");
        };
        assert!(publish_elsewhere(&home, &own, &endpoint).is_empty());
        // Its own hook: it is there already.
        install("gf-dev");
        assert!(publish_elsewhere(&home, &own, &endpoint).is_empty());
        // One that has never run has no such folder, and gets none.
        install("gf");
        assert!(publish_elsewhere(&home, &own, &endpoint).is_empty());
        assert!(!other.exists());
        std::fs::create_dir_all(&other).expect("folder");
        let published = publish_elsewhere(&home, &own, &endpoint);
        assert_eq!(names(&other), std::slice::from_ref(&endpoint));
        drop(published);
        assert!(names(&other).is_empty(), "gone with this gf");
    }

    #[test]
    fn startup_refreshes_only_an_existing_bridge_when_the_binary_changes() {
        let dir = tempfile::tempdir().expect("dir");
        let shipped = dir.path().join("shipped");
        let placed = dir.path().join("installed");
        std::fs::write(&shipped, b"new").expect("write shipped bridge");
        refresh_bridge(&shipped, &placed).expect("skip a fresh installation");
        assert!(!placed.exists());

        std::fs::write(&placed, b"old").expect("write old bridge");
        refresh_bridge(&shipped, &placed).expect("refresh existing bridge");
        assert_eq!(std::fs::read(&placed).expect("read replacement"), b"new");
        let updated = std::fs::metadata(&placed)
            .expect("replacement metadata")
            .modified();
        refresh_bridge(&shipped, &placed).expect("skip an identical bridge");
        assert_eq!(
            updated.expect("replacement time"),
            std::fs::metadata(&placed)
                .expect("bridge metadata")
                .modified()
                .expect("bridge time")
        );
        refresh_bridge(&dir.path().join("missing"), &placed).expect("skip a missing package");
        assert_eq!(
            std::fs::read(&placed).expect("preserve installation"),
            b"new"
        );
    }

    #[test]
    fn the_status_line_offers_to_update_what_an_older_gf_set_up() {
        let claude = gf_agent::provider::find("claude").expect("provider");
        assert!(update_button(&[]).is_none());
        let button = update_button(&[claude]).expect("offered");
        assert_eq!(button.label, "update agents");
        assert!(button.hint.contains("Claude Code"), "{}", button.hint);
        assert!(matches!(button.on, Message::ConnectAgents));
    }

    #[cfg(unix)]
    #[test]
    fn an_agents_version_is_asked_of_its_program() {
        use std::os::unix::fs::PermissionsExt;
        let claude = gf_agent::provider::find("claude").expect("provider");
        let codex = gf_agent::provider::find("codex").expect("provider");
        let dir = tempfile::tempdir().expect("dir");
        let path = std::env::join_paths([dir.path()]).expect("path");
        assert_eq!(version(claude, &path), None, "not installed");
        for (program, script) in [
            ("claude", "#!/bin/sh\necho '2.1.356 (Claude Code)'\n"),
            ("codex", "#!/bin/sh\necho 'codex-cli 0.179.0'\n"),
        ] {
            let file = dir.path().join(program);
            std::fs::write(&file, script).expect("program");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("mode");
        }
        assert_eq!(version(claude, &path), Some((2, 1, 356)));
        assert_eq!(version(codex, &path), None, "nothing depends on it");
    }
}
