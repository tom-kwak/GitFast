//! The shells of a repository tab: opened lazily, as many as wanted, and
//! listed right of the shown one once there are several (see [`list`]),
//! as VS Code's terminal panel does.

mod input;
mod list;
mod pace;
mod place;
mod scrollbar;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::{Element, Subscription, Task};
use iced_term::settings::{BackendSettings, FontSettings, Settings, ThemeSettings};
use iced_term::{
    ColorPalette, Command, Event, Foreground, Terminal, TerminalView, actions::Action,
};

use crate::{platform, theme::Tokens};

pub use place::{Label, Place, locate};

/// Clicks on the list and the panel header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Start another shell in the tab's folder and show it.
    New,
    /// Move the terminal between the bottom panel and the main area.
    Move,
    /// Show this shell.
    Select(u64),
    /// Close this shell (asks first while a program runs there).
    Close(u64),
    /// The shown shell was right-clicked: its menu.
    Menu,
    /// A shell's line in the list was right-clicked: that shell's menu.
    ListMenu(u64),
    /// Copy this shell's selected text.
    Copy(u64),
    /// Paste the clipboard into this shell.
    Paste(u64),
    /// Clear this shell's scrollback and screen.
    Clear(u64),
    /// Make the program in this shell redraw its whole screen, at the same
    /// size (as dragging the panel's height does).
    Redraw(u64),
    /// Start this AI agent (its provider key) in another shell.
    Agent(&'static str),
    /// Choose which connected agent to start: its menu.
    Agents,
    /// Show the agent's shell `id`, whichever tab it is in.
    ShowAgent(u64),
}

/// What the list says a shell is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// At its prompt.
    Idle,
    /// Running a program it started (its name, when known).
    Running(Option<String>),
    /// Alive, but this platform cannot tell what it runs (Windows).
    Alive,
}

/// After output, how long the list keeps asking what holds a shell: a
/// program that starts without printing shows up in that time.
const SETTLE: Duration = Duration::from_secs(2);

/// How long a working agent may go without a hook event or a character on
/// screen before its turn counts as interrupted. Agents send no hook when
/// the user stops a turn (Esc), but while they work their screen ticks
/// (a spinner, a timer) at least every second.
pub const AGENT_QUIET: Duration = Duration::from_secs(10);

/// The same while a subagent runs: the main screen may stand still while it
/// waits for one, and a subagent sends no hook during a long tool.
pub const AGENT_QUIET_SUBAGENTS: Duration = Duration::from_secs(90);

/// One shell and its line in the list.
pub struct Session {
    /// Its terminal's id.
    id: u64,
    /// The shell program's name (`zsh`, `powershell`).
    shell: String,
    term: Terminal,
    /// How often its output reaches the app ([`State::pace`]).
    pace: pace::Pace,
    /// What the shell last set as its title (OSC 0/2).
    title: Option<String>,
    /// The folder it started in: the tab's worktree.
    root: PathBuf,
    /// Its working directory, when the system tells it.
    cwd: Option<PathBuf>,
    /// Where `cwd` is against the tab's repository, once worked out.
    place: Option<Place>,
    /// The folder last handed out to be located ([`State::unlocated`]).
    asked: Option<PathBuf>,
    foreground: Foreground,
    /// Output it printed while another shell was shown.
    unseen: bool,
    last_output: Option<Instant>,
    /// When it last printed or its agent last sent an event, for
    /// [`AGENT_QUIET`].
    last_sign: Instant,
    /// The AI agent running in it, from its hook events.
    agent: Option<gf_agent::Session>,
    permission: Option<PermissionWatch>,
    /// Its agent finished a turn while the user looked elsewhere.
    done: bool,
}

/// One permission watch in this shell. Dropping the sender stops its reader.
struct PermissionWatch {
    watch: u64,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Session {
    /// Its name in the list: the program it runs, else the shell (as
    /// VS Code's `${process}`).
    pub fn name(&self) -> String {
        if let Some(agent) = &self.agent {
            // Subagents at work: `claude ·2`.
            return match agent.running_subagents() {
                0 => agent.provider.key.to_owned(),
                n => format!("{} ·{n}", agent.provider.key),
            };
        }
        match self.job() {
            Job::Running(Some(program)) => program,
            _ => self.shell.clone(),
        }
    }

    /// The hover text of its line: its folder when that is away from the
    /// tab's repository, else the title the shell set (often its folder).
    pub fn hint(&self) -> String {
        if let Some(agent) = &self.agent {
            return agent_hint(agent);
        }
        if let Some(label) = self.label().filter(|l| l.away) {
            return label.text;
        }
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map_or_else(|| self.shell.clone(), str::to_owned)
    }

    pub fn job(&self) -> Job {
        Self::job_for(&self.foreground)
    }

    /// Where it is, for the title and its line; `None` until known.
    pub fn label(&self) -> Option<Label> {
        self.place.as_ref().map(|p| p.label(&self.root))
    }

    /// Reads the shell's folder again. Only the shell moves it (`cd`), so
    /// it is read while the shell holds the terminal.
    fn read_cwd(&mut self) -> bool {
        if self.foreground != Foreground::Shell {
            return false;
        }
        let cwd = self.term.cwd();
        if cwd.is_none() || cwd == self.cwd {
            return false;
        }
        // At the top no disk is needed; elsewhere it is located off the
        // UI thread, and says nothing until then.
        self.place =
            (cwd.as_deref() == Some(self.root.as_path())).then(|| Place::Inside(PathBuf::new()));
        self.cwd = cwd;
        true
    }

    /// Read the PTY at the moment a close is requested. The list's status
    /// can be stale, especially if a program starts without printing.
    pub fn current_job(&self) -> Job {
        Self::job_for(&self.term.foreground())
    }

    /// Takes what holds the shell now. Back at its prompt, the agent that
    /// ran in it is gone (it may have been killed before saying so).
    /// Returns whether it changed.
    fn set_foreground(&mut self, foreground: Foreground) -> bool {
        if foreground == self.foreground {
            return false;
        }
        if foreground == Foreground::Shell {
            self.agent = None;
            self.permission = None;
            self.done = false;
        }
        self.foreground = foreground;
        true
    }

    /// The AI agent running in it, when its hooks reach gf.
    pub fn agent(&self) -> Option<&gf_agent::Session> {
        self.agent.as_ref()
    }

    /// Whether its agent finished a turn the user has not looked at.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Its agent as the worktree cards show it.
    fn agent_card(&self) -> Option<crate::features::worktrees::AgentCard> {
        use crate::features::worktrees::{AgentCard, AgentState};
        use gf_agent::Activity;
        let agent = self.agent.as_ref()?;
        let (state, status) = match &agent.activity {
            Activity::Asking(what) => (AgentState::Asking, what.clone()),
            Activity::Working => (AgentState::Working, agent.tool.clone().unwrap_or_default()),
            // Done or at rest, it says what it answered (quietly at rest).
            Activity::Waiting => (
                if self.done {
                    AgentState::Done
                } else {
                    AgentState::Waiting
                },
                agent.message.as_deref().map(one_line).unwrap_or_default(),
            ),
            Activity::Ended => return None,
        };
        Some(AgentCard {
            shell: self.id,
            folder: agent
                .cwd
                .clone()
                .or_else(|| self.cwd.clone())
                .unwrap_or_else(|| self.root.clone()),
            key: agent.provider.key,
            state,
            status,
            subagents: agent.running_subagents(),
            since: agent.since,
            tip: match state {
                AgentState::Done => {
                    format!("{}\nfinished while you looked elsewhere", agent_hint(agent))
                }
                _ => agent_hint(agent),
            },
        })
    }

    /// Whether its agent waits for the user to allow a tool.
    pub fn asking(&self) -> bool {
        self.agent
            .as_ref()
            .is_some_and(|a| matches!(a.activity, gf_agent::Activity::Asking(_)))
    }

    /// What closing this shell while it holds `job` would stop, as a
    /// dialog names it (see [`at_stake`]).
    fn at_stake(&self, job: Job) -> Option<String> {
        at_stake(self.agent.as_ref().map(|a| a.provider.key), job)
    }

    fn job_for(foreground: &Foreground) -> Job {
        match foreground {
            Foreground::Shell => Job::Idle,
            Foreground::Program(name) => Job::Running(name.clone()),
            Foreground::Unknown => Job::Alive,
        }
    }
}

/// What closing a shell that holds `job`, with the agent `agent` in it,
/// would stop, as a dialog names it; `None` when that loses nothing anyone
/// can tell.
fn at_stake(agent: Option<&str>, job: Job) -> Option<String> {
    match (agent, job) {
        (_, Job::Idle) => None,
        // An agent's process can go by another name (`node`).
        (Some(agent), _) => Some(format!("`{agent}`")),
        (None, Job::Running(Some(program))) => Some(format!("`{program}`")),
        (None, Job::Running(None)) => Some("a program".to_owned()),
        (None, Job::Alive) => None,
    }
}

/// An agent's hover text: what it does, then each subagent of the turn.
fn agent_hint(agent: &gf_agent::Session) -> String {
    let mut lines = vec![format!("{} · {}", agent.provider.name, agent.status())];
    if let (gf_agent::Activity::Waiting, Some(message)) = (&agent.activity, &agent.message) {
        lines.push(format!("  {}", one_line(message)));
    }
    for sub in &agent.subagents {
        let kind = sub.kind.as_deref().unwrap_or("subagent");
        let what = match (sub.running, &sub.tool, &sub.message) {
            (true, Some(tool), _) => tool.clone(),
            (true, None, _) => "working".to_owned(),
            (false, _, Some(message)) => format!("done · {}", one_line(message)),
            (false, _, None) => "done".to_owned(),
        };
        lines.push(format!("↳ {kind} · {what}"));
    }
    lines.join("\n")
}

/// The first line of an agent's message, short enough for a tooltip.
fn one_line(message: &str) -> String {
    let line = message.trim().lines().next().unwrap_or_default();
    crate::widgets::format::truncate_columns(line, 60)
}

/// The gap between the shell and the list of shells.
pub use list::GAP_OUTSIDE as LIST_GAP;

#[derive(Debug, Default, PartialEq, Eq)]
enum Placement {
    #[default]
    Hidden,
    Panel,
    BackgroundTab,
    ActiveTab,
}

#[derive(Default)]
pub struct State {
    placement: Placement,
    sessions: Vec<Session>,
    /// The shown shell's id.
    selected: Option<u64>,
    dirty: bool,
    /// Why the last shell could not start.
    pub status: Option<String>,
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal")
            .field("id", &self.id())
            .field("sessions", &self.sessions.len())
            .finish()
    }
}

/// Where and how a new shell starts.
pub struct Launch<'a> {
    /// The tab's worktree (a bare repository's git directory).
    pub directory: &'a Path,
    pub tokens: &'a Tokens,
    /// Lines of scrollback it keeps (`terminal.scrollback`).
    pub scrollback: usize,
    /// ⌥ + a key is Meta (`terminal.option_as_meta`).
    pub option_as_meta: bool,
    /// Where agents' hooks reach gf (`GF_AGENT_SOCKET`), when it listens.
    pub agent_socket: Option<&'a Path>,
}

/// `layout`: the widget size the shell will get, when known.
fn start(launch: &Launch<'_>, layout: Option<iced::Size<f32>>) -> std::io::Result<Terminal> {
    let Launch {
        directory,
        tokens,
        scrollback,
        option_as_meta,
        agent_socket,
    } = *launch;
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    // An agent started in this shell sends its hook events to gf, naming
    // the shell (docs/AI_INTEGRATION.md §3.3).
    let agent_env = agent_socket.into_iter().flat_map(|socket| {
        [
            (
                gf_agent::transport::SOCKET_ENV.to_owned(),
                socket.to_string_lossy().into_owned(),
            ),
            (gf_agent::transport::TERMINAL_ENV.to_owned(), id.to_string()),
        ]
    });
    let settings = Settings {
        backend: BackendSettings {
            program: platform::terminal_shell(),
            working_directory: Some(directory.to_owned()),
            scrollback,
            layout,
            env: [
                ("TERM".into(), "xterm-256color".into()),
                (
                    "PATH".into(),
                    gf_core::tool_path::tool_path()
                        .to_string_lossy()
                        .into_owned(),
                ),
            ]
            .into_iter()
            .chain(platform::terminal_locale().map(|(k, v)| (k.to_owned(), v.to_owned())))
            .chain(agent_env)
            .collect(),
            ..BackendSettings::default()
        },
        font: font(tokens),
        theme: ThemeSettings::new(Box::new(palette(tokens))),
    };
    let mut term = Terminal::new(id, settings)?;
    term.set_option_as_meta(option_as_meta);
    Ok(term)
}

impl State {
    pub fn visible(&self) -> bool {
        self.in_panel() || self.tab_selected()
    }

    pub fn in_panel(&self) -> bool {
        self.placement == Placement::Panel
    }

    pub fn has_tab(&self) -> bool {
        matches!(
            self.placement,
            Placement::ActiveTab | Placement::BackgroundTab
        )
    }

    pub fn tab_selected(&self) -> bool {
        self.placement == Placement::ActiveTab
    }

    pub fn leave_tab(&mut self) {
        if self.tab_selected() {
            self.placement = Placement::BackgroundTab;
        }
    }

    pub fn move_placement(&mut self) {
        self.placement = match self.placement {
            Placement::Panel => Placement::ActiveTab,
            Placement::ActiveTab => Placement::Panel,
            Placement::Hidden | Placement::BackgroundTab => return,
        };
    }

    pub fn hide(&mut self) {
        self.placement = if self.has_tab() {
            Placement::BackgroundTab
        } else {
            Placement::Hidden
        };
    }

    pub fn show(&mut self) {
        self.placement = if self.has_tab() {
            Placement::ActiveTab
        } else {
            Placement::Panel
        };
    }

    /// Shows the panel, starting the tab's first shell if it has none.
    pub fn open<M: 'static>(&mut self, launch: &Launch<'_>) -> Task<M> {
        self.show();
        if self.sessions.is_empty() {
            return self.spawn(launch);
        }
        self.focus()
    }

    /// Starts another shell in `directory` and shows it.
    pub fn spawn<M: 'static>(&mut self, launch: &Launch<'_>) -> Task<M> {
        self.show();
        match start(launch, self.next_layout(launch.tokens)) {
            Ok(term) => {
                let id = term.id;
                let foreground = term.foreground();
                self.sessions.push(Session {
                    id,
                    shell: platform::shell_name(),
                    term,
                    pace: pace::Pace::default(),
                    title: None,
                    root: launch.directory.to_owned(),
                    cwd: None,
                    place: None,
                    asked: None,
                    foreground,
                    unseen: false,
                    last_output: None,
                    last_sign: Instant::now(),
                    agent: None,
                    permission: None,
                    done: false,
                });
                self.status = None;
                self.select(id)
            }
            Err(error) => {
                self.status = Some(format!("Could not open shell: {error}"));
                Task::none()
            }
        }
    }

    /// Starts another shell, shows it and types `line` and Return into it:
    /// its prompt runs the line as if typed there, and the shell stays
    /// when the program ends.
    pub fn spawn_running<M: 'static>(&mut self, launch: &Launch<'_>, line: &str) -> Task<M> {
        let before = self.sessions.len();
        let shown = self.spawn(launch);
        if self.sessions.len() > before
            && let Some(id) = self.sessions.last().map(|s| s.id)
        {
            let mut input = line.as_bytes().to_vec();
            input.push(b'\r');
            self.update(id, iced_term::BackendCommand::Write(input));
        }
        shown
    }

    /// The size a new shell's widget will have: the shown one's, less the
    /// list when this shell makes it appear. A shell started at its real
    /// size draws its prompt (and a program run at once) for it, not for
    /// 80 x 50 until the widget is first laid out.
    fn next_layout(&self, t: &Tokens) -> Option<iced::Size<f32>> {
        let mut size = self.shown()?.term.layout_size()?;
        if !self.list_shown() {
            size.width -= list::width(t);
        }
        Some(size)
    }

    /// Shows the shell `id`.
    pub fn select<M: 'static>(&mut self, id: u64) -> Task<M> {
        if !self.owns(id) {
            return Task::none();
        }
        let previous = self.selected.replace(id);
        for s in &mut self.sessions {
            if s.id == id {
                s.unseen = false;
                // Its grid moved on while hidden (and its copy was let go):
                // take it as it is now, before it is drawn.
                s.term.refresh();
            } else if Some(s.id) == previous {
                // Hidden shells keep no drawing copy of their scrollback.
                s.term.release_snapshot();
            }
        }
        self.focus()
    }

    /// Shows the shell above (`back`) or below the shown one, wrapping
    /// around, and scrolls the shells to it.
    pub fn cycle<M: 'static>(&mut self, back: bool) -> Task<M> {
        let len = self.sessions.len();
        let Some(at) = self.selected_index().filter(|_| len > 1) else {
            return Task::none();
        };
        let next = if back {
            (at + len - 1) % len
        } else {
            (at + 1) % len
        };
        let id = self.sessions[next].id;
        #[allow(clippy::cast_precision_loss)]
        let y = next as f32 / (len - 1) as f32;
        Task::batch([
            self.select(id),
            iced::widget::operation::snap_to(
                list::SCROLL_ID,
                iced::widget::scrollable::RelativeOffset { x: 0.0, y },
            ),
        ])
    }

    /// What each shell that is not at its prompt runs now, as a dialog
    /// names it. Empty when closing them all loses nothing.
    ///
    /// A shell whose foreground is unknown (Windows) counts only with an
    /// agent in it: otherwise every shell, idle at its prompt too, would
    /// hold up closing its tab and quitting. Closing that one shell still
    /// asks (see `App::on_terminal`).
    pub fn running(&self) -> Vec<String> {
        self.sessions
            .iter()
            .filter_map(|s| s.at_stake(s.current_job()))
            .collect()
    }

    /// Whether any shell is open.
    pub fn has_shells(&self) -> bool {
        !self.sessions.is_empty()
    }

    /// Closes the shell `id`, stopping its shell; the shell beside it is shown
    /// next. Returns whether any shell is left.
    pub fn close(&mut self, id: u64) -> bool {
        let Some(at) = self.sessions.iter().position(|s| s.id == id) else {
            return !self.sessions.is_empty();
        };
        // Dropping the terminal hangs up its PTY.
        self.sessions.remove(at);
        if self.selected == Some(id) {
            self.selected = self
                .sessions
                .get(at)
                .or_else(|| self.sessions.last())
                .map(|s| s.id);
            if let Some(next) = self.selected {
                let _ = self.select::<()>(next);
            }
        }
        if self.sessions.is_empty() {
            self.placement = Placement::Hidden;
        }
        !self.sessions.is_empty()
    }

    /// The shells now in one of `folders` (or below); one whose folder is not
    /// known yet counts by where it started.
    fn ids_in(&self, folders: &[PathBuf]) -> Vec<u64> {
        let inside = |p: &Path| folders.iter().any(|f| p.starts_with(f));
        // Where a shell is now, not where it started: one that has left the
        // folder holds nothing of it.
        self.sessions
            .iter()
            .filter(|s| s.cwd.as_deref().map_or_else(|| inside(&s.root), inside))
            .map(|s| s.id)
            .collect()
    }

    /// How many shells [`Self::close_in`] would close.
    pub fn count_in(&self, folders: &[PathBuf]) -> usize {
        self.ids_in(folders).len()
    }

    /// Closes the shells in `folders` (a worktree about to be deleted),
    /// hanging up whatever runs in them. Returns how many.
    pub fn close_in(&mut self, folders: &[PathBuf]) -> usize {
        let ids = self.ids_in(folders);
        for id in &ids {
            self.close(*id);
        }
        ids.len()
    }

    /// Whether the list of shells is shown: with more than one (VS Code's
    /// `hideCondition: singleTerminal`).
    pub fn list_shown(&self) -> bool {
        self.sessions.len() > 1
    }

    pub fn session(&self, id: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    fn selected_index(&self) -> Option<usize> {
        self.sessions
            .iter()
            .position(|s| Some(s.id) == self.selected)
    }

    fn shown(&self) -> Option<&Session> {
        self.selected_index().map(|i| &self.sessions[i])
    }

    /// Checks a hook's provider against the agent program when the PTY identifies it.
    pub fn accepts_agent_hook(&self, id: u64, provider: &gf_agent::Provider) -> bool {
        let Some(session) = self.session(id) else {
            return false;
        };
        let Foreground::Program(Some(program)) = session.term.foreground() else {
            return true;
        };
        gf_agent::provider::ALL
            .iter()
            .find(|p| p.key == program || p.programs.contains(&program.as_str()))
            .is_none_or(|expected| *expected == provider)
    }

    /// Takes an agent's hook event from shell `id`. Returns whether the
    /// shell's line changed.
    /// `in_view`: this tab is the one on screen.
    pub fn agent_event(
        &mut self,
        id: u64,
        provider: &'static gf_agent::Provider,
        event: &gf_agent::AgentEvent,
        in_view: bool,
        now: Instant,
    ) -> bool {
        let shown = in_view && self.selected == Some(id) && self.visible();
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        s.last_sign = now;
        if event.kind == gf_agent::EventKind::SessionEnded {
            let removed = s
                .agent
                .take_if(|agent| agent.id == event.session && agent.provider == provider);
            if removed.is_some() {
                s.done = false;
                s.permission = None;
                return true;
            }
            return false;
        }
        // A subagent's events belong to the agent running in the shell, even
        // when they name a session of their own (Copilot nests subagents).
        let same = s.agent.as_ref().is_some_and(|agent| {
            agent.provider == provider && (agent.id == event.session || event.subagent.is_some())
        });
        if same
            && matches!(event.kind, gf_agent::EventKind::PermissionAsked(None))
            && s.permission
                .as_ref()
                .is_some_and(|permission| permission.stop.is_none())
        {
            // The agent may send its generic notice after recording the denial.
            return false;
        }
        if !same
            || (event.subagent.is_none()
                && !matches!(event.kind, gf_agent::EventKind::PermissionAsked(None)))
        {
            s.permission = None;
        }
        // Only a session that was at work can end a turn: a new one (an
        // agent that just started, `/clear`) begins by waiting.
        let was_active = same
            && s.agent.as_ref().is_some_and(|a| {
                matches!(
                    a.activity,
                    gf_agent::Activity::Working | gf_agent::Activity::Asking(_)
                )
            });
        let changed = match &mut s.agent {
            Some(agent) if same => agent.apply(event, now),
            // A new session in the same shell (`/clear`, another agent).
            _ => {
                s.agent = Some(gf_agent::Session::new(provider, event, now));
                true
            }
        };
        // A question in a shell not in view is marked like unseen output.
        if s.asking() && !shown {
            s.unseen = true;
        }
        // A turn that ends out of sight stays marked done until looked at.
        let waiting = s
            .agent
            .as_ref()
            .is_some_and(|a| a.activity == gf_agent::Activity::Waiting);
        let ended_turn = matches!(
            event.kind,
            gf_agent::EventKind::TurnEnded { .. } | gf_agent::EventKind::TurnAborted { .. }
        );
        // The turn's last subagent can be what ends it.
        let ended = ended_turn || was_active;
        let done = waiting && (s.done || (ended && !shown));
        let changed = changed || done != s.done;
        s.done = done;
        changed
    }

    /// Replaces the transcript watch when this shell receives a fresh permission request.
    pub(crate) fn watch_permission(
        &mut self,
        id: u64,
        watch: u64,
        stop: tokio::sync::oneshot::Sender<()>,
    ) {
        if let Some(shell) = self.sessions.iter_mut().find(|shell| shell.id == id) {
            shell.permission = Some(PermissionWatch {
                watch,
                stop: Some(stop),
            });
        }
    }

    /// A result from an earlier permission request cannot affect this one.
    pub(crate) fn permission_rejected(&mut self, id: u64, watch: u64, now: Instant) -> bool {
        let Some(shell) = self.sessions.iter_mut().find(|shell| shell.id == id) else {
            return false;
        };
        let Some(permission) = shell
            .permission
            .as_mut()
            .filter(|permission| permission.watch == watch)
        else {
            return false;
        };
        if shell
            .agent
            .as_mut()
            .is_some_and(|agent| agent.permission_rejected(now))
        {
            permission.stop = None;
            true
        } else {
            false
        }
    }

    /// The shown shell is in view: its finished turn has been seen.
    /// Returns whether that changed anything.
    pub fn seen(&mut self) -> bool {
        if !self.visible() {
            return false;
        }
        let selected = self.selected;
        match self.sessions.iter_mut().find(|s| Some(s.id) == selected) {
            Some(s) if s.done => {
                s.done = false;
                true
            }
            _ => false,
        }
    }

    /// The finished turns of these shells have been seen (their tree was
    /// looked at). Returns whether that changed anything.
    pub fn clear_done(&mut self, ids: &[u64]) -> bool {
        let mut changed = false;
        for s in self.sessions.iter_mut().filter(|s| ids.contains(&s.id)) {
            changed |= std::mem::take(&mut s.done);
        }
        changed
    }

    /// The agents in this tab's shells, as the worktree cards show them.
    pub fn agent_cards(&self) -> impl Iterator<Item = crate::features::worktrees::AgentCard> + '_ {
        self.sessions.iter().filter_map(Session::agent_card)
    }

    /// Whether an agent in one of this tab's shells waits for the user to
    /// allow a tool.
    pub fn asking(&self) -> bool {
        self.sessions.iter().any(Session::asking)
    }

    /// Whether the agent in shell `id` waits for the user to allow a tool.
    pub fn agent_asking(&self, id: u64) -> bool {
        self.session(id).is_some_and(Session::asking)
    }

    /// Whether shell `id` watches its agent's log for a turned-down prompt.
    #[cfg(test)]
    pub(crate) fn watching_permission(&self, id: u64) -> bool {
        self.session(id)
            .and_then(|s| s.permission.as_ref())
            .is_some_and(|p| p.stop.is_some())
    }

    /// Whether the shell `id` is one of this tab's.
    pub fn owns(&self, id: u64) -> bool {
        self.sessions.iter().any(|s| s.id == id)
    }

    /// Whether an agent in one of this tab's shells is working (so its
    /// turn may need ending: [`State::end_quiet_turns`]).
    pub fn agents_working(&self) -> bool {
        self.sessions.iter().any(|s| {
            s.agent
                .as_ref()
                .is_some_and(|a| a.activity == gf_agent::Activity::Working)
        })
    }

    /// Ends the turns of working agents quiet for [`AGENT_QUIET`]: the user
    /// stopped them. A later event of the same turn makes them work again.
    /// Returns whether a shell changed.
    pub fn end_quiet_turns(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            let quiet = now.duration_since(s.last_sign);
            if let Some(agent) = &mut s.agent {
                let limit = if agent.running_subagents() > 0 {
                    AGENT_QUIET_SUBAGENTS
                } else {
                    AGENT_QUIET
                };
                if quiet >= limit {
                    changed |= agent.interrupted(now);
                }
            }
        }
        changed
    }

    /// Focuses the shown shell with a widget operation in the caller's task.
    pub fn focus<M: 'static>(&self) -> Task<M> {
        self.shown()
            .filter(|_| self.visible())
            .map_or_else(Task::none, |s| {
                TerminalView::focus(s.term.widget_id().clone())
            })
    }

    pub fn widget_id(&self) -> Option<&iced::widget::Id> {
        self.shown().map(|s| s.term.widget_id())
    }

    /// The shown shell's id.
    pub fn id(&self) -> Option<u64> {
        self.selected
    }

    /// The shown shell, with its scroll position on the right once it has history.
    pub fn view(&self, interactive: bool, t: &Tokens) -> Option<Element<'_, Event>> {
        self.shown().map(|s| {
            iced::widget::row![
                input::view(&s.term, interactive),
                scrollbar::view(s.id, s.term.scroll_position(), t.dim)
            ]
            .into()
        })
    }

    /// The list of shells, newest last, while there are several.
    pub fn list<'a>(&'a self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        self.list_shown()
            .then(|| list::view(t, &self.sessions, self.selected))
    }

    /// The panel header's buttons (redraw and close the shown shell, another shell).
    pub fn actions<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        list::actions(t, self.selected, self.tab_selected())
    }

    /// The panel title: with one shell, what it runs (`TERMINAL · zsh`),
    /// and what its agent does (`TERMINAL · claude · Edit src/x.rs`).
    pub fn title(&self) -> String {
        match self.lone() {
            Some(s) => match s.agent() {
                Some(agent) => format!("TERMINAL · {} · {}", s.name(), agent.status()),
                None => format!("TERMINAL · {}", s.name()),
            },
            None => "TERMINAL".to_owned(),
        }
    }

    /// After the title, with one shell: where it is (`crates/gf-app`), or a
    /// warning when that is not in the tab's repository.
    pub fn location(&self) -> Option<Label> {
        self.lone()?.label()
    }

    fn lone(&self) -> Option<&Session> {
        self.shown().filter(|_| !self.list_shown())
    }

    /// Shells whose new folder is still to be located: `(id, top, folder)`
    /// for [`locate`], each handed out once.
    pub fn unlocated(&mut self) -> Vec<(u64, PathBuf, PathBuf)> {
        self.sessions
            .iter_mut()
            .filter(|s| s.place.is_none() && s.cwd.is_some() && s.asked != s.cwd)
            .filter_map(|s| {
                s.asked.clone_from(&s.cwd);
                Some((s.id, s.root.clone(), s.cwd.clone()?))
            })
            .collect()
    }

    /// Takes where shell `id` is, unless it moved on from `cwd` meanwhile.
    pub fn located(&mut self, id: u64, cwd: &Path, place: Place) {
        if let Some(s) = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id && s.cwd.as_deref() == Some(cwd))
        {
            s.place = Some(place);
        }
    }

    pub fn subscriptions(&self) -> impl Iterator<Item = Subscription<Event>> + '_ {
        self.sessions.iter().map(|s| {
            let paced = pace::Paced {
                source: s.term.event_source(),
                pace: s.pace.clone(),
            };
            Subscription::run_with(paced, pace::stream)
        })
    }

    /// Paces each shell's output to what is on screen: the shown shell of
    /// the tab in front to the frame, the others to [`pace::HIDDEN`].
    pub fn pace(&self, in_front: bool) {
        let drawn = in_front && self.visible();
        for s in &self.sessions {
            let shown = drawn && self.selected == Some(s.id);
            s.pace.set(if shown { pace::SHOWN } else { pace::HIDDEN });
        }
    }

    pub fn needs_paint(&self) -> bool {
        self.visible() && self.dirty && self.id().is_some()
    }

    /// The widget size the shown shell's grid was last fitted to (tests).
    #[cfg(test)]
    pub fn layout_size(&self) -> Option<iced::Size<f32>> {
        self.shown()?.term.layout_size()
    }

    /// Takes the shown shell's grid for drawing now (tests).
    #[cfg(all(test, unix))]
    fn paint_now(&mut self) {
        self.dirty = true;
        self.paint();
    }

    pub fn paint(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let selected = self.selected;
        if let Some(s) = self.sessions.iter_mut().find(|s| Some(s.id) == selected) {
            s.term.handle(Command::ProxyToBackend(
                iced_term::BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Wakeup),
            ));
        }
    }

    /// Whether a shell printed lately: what holds it may change without
    /// another word from it (a program that starts silently).
    pub fn settling(&self, now: Instant) -> bool {
        self.sessions.iter().any(|s| {
            s.last_output
                .is_some_and(|at| now.duration_since(at) < SETTLE)
        })
    }

    /// Asks each live shell what holds it now. Returns whether a shell changed.
    pub fn refresh(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            changed |= s.set_foreground(s.term.foreground());
            changed |= s.read_cwd();
            if s.last_output
                .is_some_and(|at| now.duration_since(at) >= SETTLE)
            {
                s.last_output = None;
            }
        }
        changed
    }

    /// Hands a shell's event or input to it. When the shell ended on its
    /// own (`exit`, ⌃D, a crash) its line goes, whatever its exit status;
    /// then this returns whether another shell is left. A copy the program
    /// asks for is the app's to make: see [`copy_request`].
    pub fn update(&mut self, id: u64, cmd: iced_term::BackendCommand) -> Option<bool> {
        use iced_term::{AlacrittyEvent, BackendCommand};
        let shown = self.selected == Some(id);
        let session = self.sessions.iter_mut().find(|s| s.id == id)?;
        match &cmd {
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Wakeup) => {
                if shown {
                    self.dirty = true;
                } else {
                    session.unseen = true;
                }
                let now = Instant::now();
                session.last_output = Some(now);
                session.last_sign = now;
                session.set_foreground(session.term.foreground());
                session.read_cwd();
                return None;
            }
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Title(title)) => {
                session.title = Some(title.clone());
                return None;
            }
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::ResetTitle) => {
                session.title = None;
                return None;
            }
            BackendCommand::ProcessAlacrittyEvent(
                AlacrittyEvent::Exit | AlacrittyEvent::PtyWrite(_),
            ) => {}
            BackendCommand::ProcessAlacrittyEvent(_) => return None,
            // Only route terminal input and output; gf owns external navigation.
            BackendCommand::ProcessLink(_, _) => return None,
            _ => {}
        }

        if session.term.handle(Command::ProxyToBackend(cmd)) != Action::Shutdown {
            if !shown {
                session.term.release_snapshot();
            }
            return None;
        }
        Some(self.close(id))
    }

    /// The visible screen of shell `id` (tests).
    #[cfg(all(test, unix))]
    pub fn screen_text(&self, id: u64) -> String {
        self.session(id)
            .map(|s| s.term.screen_text())
            .unwrap_or_default()
    }

    /// Lines of scrollback shell `id` holds now (tests).
    #[cfg(all(test, target_os = "macos"))]
    pub fn history_lines(&mut self, id: u64) -> usize {
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return 0;
        };
        s.term.refresh();
        s.term.scroll_position().history
    }

    /// Whether ⌥ + a key is Meta in each open shell from now on.
    pub fn set_option_as_meta(&mut self, on: bool) {
        for s in &mut self.sessions {
            s.term.set_option_as_meta(on);
        }
    }

    /// The selected text of shell `id`.
    pub fn selection(&self, id: u64) -> Option<String> {
        self.session(id)?.term.selection()
    }

    /// Whether the shown shell runs a program that takes mouse clicks
    /// itself (its right-click is the program's, not gf's menu).
    pub fn mouse_reporting(&self) -> bool {
        self.shown().is_some_and(|s| s.term.mouse_reporting())
    }

    /// Keeps `lines` of scrollback in each open shell from now on.
    pub fn set_scrollback(&mut self, lines: usize) {
        let selected = self.selected;
        for s in &mut self.sessions {
            s.term.set_scrollback(lines);
            if Some(s.id) != selected {
                s.term.release_snapshot();
            }
        }
    }

    pub fn restyle(&mut self, t: &Tokens, previous: &Tokens) {
        let selected = self.selected;
        for s in &mut self.sessions {
            s.term.handle(Command::ChangeTheme(Box::new(palette(t))));
            if t.font_size != previous.font_size {
                s.term.handle(Command::ChangeFont(font(t)));
            }
            if Some(s.id) != selected {
                s.term.release_snapshot();
            }
        }
    }
}

/// Text a program in a shell asked to put on the clipboard (OSC 52).
/// Claude Code copies its mouse selection this way, and also starts
/// `pbcopy` without waiting for it: without this, ⌘V pressed before
/// `pbcopy` finishes pastes what was copied before. The selection buffer
/// (`p`, `s`) is ignored: macOS and Windows have none.
pub fn copy_request(cmd: &iced_term::BackendCommand) -> Option<&str> {
    use iced_term::{AlacrittyEvent, BackendCommand, ClipboardType};
    match cmd {
        BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::ClipboardStore(
            ClipboardType::Clipboard,
            text,
        )) => Some(text),
        _ => None,
    }
}

/// How much smaller a shell's text is than the app's: dense output reads
/// better a step down, as stand-alone terminals default to (11–12 pt).
const FONT_STEP_DOWN: f32 = 1.0;

fn font(t: &Tokens) -> FontSettings {
    FontSettings {
        size: t.font_size - FONT_STEP_DOWN,
        font_type: platform::mono_font(),
        ..FontSettings::default()
    }
}

fn palette(t: &Tokens) -> ColorPalette {
    let hex = |color: iced::Color| {
        let [r, g, b, _] = color.into_rgba8();
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    let a = t.ansi;
    ColorPalette {
        foreground: hex(t.fg),
        background: hex(t.bg),
        bright_foreground: Some(hex(t.fg)),
        dim_foreground: hex(t.dim),
        black: hex(a.black),
        bright_black: hex(t.dim),
        dim_black: hex(a.black),
        red: hex(a.red),
        bright_red: hex(a.red),
        dim_red: hex(a.red),
        green: hex(a.green),
        bright_green: hex(a.green),
        dim_green: hex(a.green),
        yellow: hex(a.yellow),
        bright_yellow: hex(a.yellow),
        dim_yellow: hex(a.yellow),
        blue: hex(a.blue),
        bright_blue: hex(a.blue),
        dim_blue: hex(a.blue),
        magenta: hex(a.magenta),
        bright_magenta: hex(a.magenta),
        dim_magenta: hex(a.magenta),
        cyan: hex(a.cyan),
        bright_cyan: hex(a.cyan),
        dim_cyan: hex(a.cyan),
        white: hex(a.white),
        bright_white: hex(a.white),
        dim_white: hex(a.white),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_term::{AlacrittyEvent, BackendCommand};

    /// A shell whose foreground is unknown (Windows) holds up a tab close
    /// or a quit only with an agent in it: an idle prompt looks the same.
    #[test]
    fn only_known_work_is_at_stake() {
        assert_eq!(at_stake(None, Job::Idle), None);
        assert_eq!(at_stake(None, Job::Alive), None);
        assert_eq!(
            at_stake(Some("claude"), Job::Alive).as_deref(),
            Some("`claude`")
        );
        assert_eq!(
            at_stake(None, Job::Running(Some("sleep".into()))).as_deref(),
            Some("`sleep`")
        );
        assert_eq!(
            at_stake(None, Job::Running(None)).as_deref(),
            Some("a program")
        );
        assert_eq!(at_stake(Some("claude"), Job::Idle), None);
    }

    fn event(e: AlacrittyEvent) -> BackendCommand {
        BackendCommand::ProcessAlacrittyEvent(e)
    }

    #[test]
    fn a_program_copies_to_the_clipboard_but_not_to_the_selection_buffer() {
        use iced_term::ClipboardType;
        let store = |kind, text: &str| event(AlacrittyEvent::ClipboardStore(kind, text.into()));
        assert_eq!(
            copy_request(&store(ClipboardType::Clipboard, "하나\n둘")),
            Some("하나\n둘")
        );
        assert_eq!(copy_request(&store(ClipboardType::Selection, "x")), None);
        assert_eq!(copy_request(&event(AlacrittyEvent::Wakeup)), None);
        assert_eq!(copy_request(&BackendCommand::Paste("x".into())), None);
    }

    fn launch<'a>(directory: &'a Path, tokens: &'a Tokens) -> Launch<'a> {
        Launch {
            directory,
            tokens,
            scrollback: gf_config::DEFAULT_SCROLLBACK,
            option_as_meta: false,
            agent_socket: None,
        }
    }

    fn three_shells() -> (State, Vec<u64>) {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.open::<()>(&launch(dir.path(), &tokens));
        let _ = state.spawn::<()>(&launch(dir.path(), &tokens));
        let _ = state.spawn::<()>(&launch(dir.path(), &tokens));
        let ids = state.sessions.iter().map(|s| s.id).collect();
        (state, ids)
    }

    #[test]
    fn shells_draw_text_one_point_below_the_app_and_follow_its_size() {
        let mut tokens = crate::theme::preset("dark");
        tokens.font_size = 13.0;
        assert!((font(&tokens).size - 12.0).abs() < f32::EPSILON);
        tokens.font_size = 16.0;
        assert!((font(&tokens).size - 15.0).abs() < f32::EPSILON);
    }

    #[test]
    fn each_new_shell_is_listed_by_its_program_and_shown() {
        let (state, ids) = three_shells();
        assert_eq!(ids.len(), 3);
        assert_eq!(state.id(), Some(ids[2]));
        let shell = platform::shell_name();
        let names: Vec<String> = state.sessions.iter().map(Session::name).collect();
        assert_eq!(names, [shell.clone(), shell.clone(), shell]);
        assert!(state.visible());
    }

    #[test]
    fn arrows_walk_the_shells_around_and_closing_shows_the_next_one() {
        let (mut state, ids) = three_shells();
        let _ = state.cycle::<()>(false);
        assert_eq!(state.id(), Some(ids[0]), "wraps past the last");
        let _ = state.cycle::<()>(true);
        assert_eq!(state.id(), Some(ids[2]), "wraps before the first");
        let _ = state.select::<()>(ids[1]);
        assert!(state.close(ids[1]));
        assert_eq!(state.id(), Some(ids[2]), "the shell below takes its place");
        assert!(state.close(ids[2]));
        assert_eq!(state.id(), Some(ids[0]), "or the one above at the end");
        assert!(!state.close(ids[0]));
        assert_eq!(state.id(), None);
        assert!(!state.visible(), "no shell left: back to gf's prompt");
    }

    #[test]
    fn a_line_shows_new_output_and_goes_when_its_shell_ends() {
        let (mut state, ids) = three_shells();
        let shell = platform::shell_name();
        // The title the shell sets is the hover text; the name stays.
        state.update(ids[0], event(AlacrittyEvent::Title("~/src/gf".into())));
        let line = state.session(ids[0]).expect("line");
        assert_eq!(
            (line.name(), line.hint()),
            (shell.clone(), "~/src/gf".to_owned())
        );
        state.update(ids[0], event(AlacrittyEvent::ResetTitle));
        assert_eq!(state.session(ids[0]).expect("line").hint(), shell);

        // Output from a hidden shell marks it until it is shown.
        state.update(ids[0], event(AlacrittyEvent::Wakeup));
        assert!(state.session(ids[0]).expect("shell").unseen);
        assert!(state.settling(Instant::now()));
        state.update(ids[2], event(AlacrittyEvent::Wakeup));
        assert!(
            !state.session(ids[2]).expect("shell").unseen,
            "shown already"
        );
        let _ = state.select::<()>(ids[0]);
        assert!(!state.session(ids[0]).expect("shell").unseen);
        let later = Instant::now() + SETTLE;
        state.refresh(later);
        assert!(!state.settling(later));

        // A shell that ends goes, whatever its status (`exit` after a failed
        // command returns that failure); the last one closes the panel.
        state.update(ids[1], event(AlacrittyEvent::ChildExit(2)));
        assert_eq!(
            state.update(ids[1], event(AlacrittyEvent::Exit)),
            Some(true)
        );
        assert!(state.session(ids[1]).is_none());
        assert_eq!(
            state.update(ids[0], event(AlacrittyEvent::Exit)),
            Some(true),
            "no status at all"
        );
        assert!(state.session(ids[0]).is_none());
        state.update(ids[2], event(AlacrittyEvent::ChildExit(0)));
        assert_eq!(
            state.update(ids[2], event(AlacrittyEvent::Exit)),
            Some(false)
        );
        assert!(!state.visible());
    }

    #[test]
    fn a_folder_is_located_once_and_a_late_answer_for_an_old_one_is_dropped() {
        let (mut state, ids) = three_shells();
        let s = state
            .sessions
            .iter_mut()
            .find(|s| s.id == ids[0])
            .expect("shell");
        s.cwd = Some(PathBuf::from("/a"));
        let root = s.root.clone();
        assert_eq!(state.unlocated(), vec![(ids[0], root, PathBuf::from("/a"))]);
        assert!(state.unlocated().is_empty(), "handed out once");

        // The shell moved on before the answer came.
        let s = state
            .sessions
            .iter_mut()
            .find(|s| s.id == ids[0])
            .expect("shell");
        s.cwd = Some(PathBuf::from("/b"));
        state.located(ids[0], Path::new("/a"), Place::NoRepo("/a".into()));
        assert_eq!(state.session(ids[0]).expect("shell").label(), None);
        assert_eq!(state.unlocated().len(), 1, "the new folder is asked");
        state.located(ids[0], Path::new("/b"), Place::NoRepo("/b".into()));
        let label = state
            .session(ids[0])
            .expect("shell")
            .label()
            .expect("label");
        assert!(label.away);
        assert_eq!(state.session(ids[0]).expect("shell").hint(), label.text);
    }

    #[test]
    fn the_list_shows_with_a_second_shell_and_the_title_names_a_lone_one() {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.open::<()>(&launch(dir.path(), &tokens));
        assert!(!state.list_shown(), "one shell: no list");
        assert_eq!(
            state.title(),
            format!("TERMINAL · {}", platform::shell_name())
        );

        let (mut state, ids) = three_shells();
        assert!(state.list_shown(), "several shells: the list");
        assert_eq!(state.title(), "TERMINAL");
        state.close(ids[0]);
        state.close(ids[1]);
        assert!(!state.list_shown(), "back to one shell");
    }

    #[test]
    fn hidden_shells_let_go_of_their_drawing_copy_until_shown() {
        let (mut state, ids) = three_shells();
        let screen = |state: &State, id| {
            state
                .session(id)
                .expect("shell")
                .term
                .scroll_position()
                .screen
        };
        assert!(screen(&state, ids[2]) > 1, "the shown shell keeps its grid");
        assert_eq!(screen(&state, ids[0]), 1, "a hidden shell keeps none");
        assert_eq!(screen(&state, ids[1]), 1);
        // Output reaching a hidden shell does not bring the copy back.
        state.update(ids[0], BackendCommand::Write(b"echo hi\r".to_vec()));
        assert_eq!(screen(&state, ids[0]), 1);
        let _ = state.select::<()>(ids[0]);
        assert!(screen(&state, ids[0]) > 1, "shown again: taken at once");
        assert_eq!(screen(&state, ids[2]), 1);
    }

    #[test]
    fn closing_a_running_shell_ends_its_event_stream() {
        use iced::futures::StreamExt;
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        let (mut state, ids) = three_shells();
        let mut events = iced::advanced::subscription::into_recipes(
            state.subscriptions().next().expect("first shell"),
        )
        .pop()
        .expect("recipe")
        .stream(iced::futures::stream::pending().boxed());
        assert!(state.close(ids[0]));
        pollster::block_on(async {
            let ended = tokio::time::timeout(Duration::from_secs(10), async {
                while events.next().await.is_some() {}
            })
            .await;
            assert!(ended.is_ok(), "the stream ends instead of spinning");
        });
    }

    // POSIX `seq` prints the lines.
    #[cfg(unix)]
    #[test]
    fn shells_keep_the_scrollback_set_and_drop_the_oldest_when_it_shrinks() {
        use iced::futures::StreamExt;
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.open::<()>(&Launch {
            directory: dir.path(),
            tokens: &tokens,
            scrollback: 300,
            option_as_meta: false,
            agent_socket: None,
        });
        let id = state.id().expect("shell");
        // Its events are read, as the app's subscription does.
        let mut events = iced::advanced::subscription::into_recipes(
            state.subscriptions().next().expect("shell"),
        )
        .pop()
        .expect("recipe")
        .stream(iced::futures::stream::pending().boxed());
        runtime.spawn(async move { while events.next().await.is_some() {} });
        state.update(id, BackendCommand::Write(b"seq 1 2000\r".to_vec()));
        let history = |state: &mut State| {
            state.paint_now();
            state
                .session(id)
                .expect("shell")
                .term
                .scroll_position()
                .history
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        while history(&mut state) < 300 {
            assert!(Instant::now() < deadline, "{}", history(&mut state));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(history(&mut state), 300, "no more than it was given");
        state.set_scrollback(120);
        assert_eq!(history(&mut state), 120, "the oldest go at once");
    }

    // A POSIX shell does the arithmetic, so the line ran, not just echoed.
    #[cfg(unix)]
    #[test]
    fn a_shell_started_for_a_program_runs_the_line_typed_into_it() {
        use iced::futures::StreamExt;
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.spawn::<()>(&launch(dir.path(), &tokens));
        let _ = state.spawn_running::<()>(&launch(dir.path(), &tokens), "echo gf-$((40 + 2))");
        assert_eq!(state.sessions.len(), 2, "another shell, not the first");
        let id = state.id().expect("shell");
        assert_eq!(state.sessions.last().map(|s| s.id), Some(id), "shown");
        let mut events = iced::advanced::subscription::into_recipes(
            state.subscriptions().last().expect("shell"),
        )
        .pop()
        .expect("recipe")
        .stream(iced::futures::stream::pending().boxed());
        runtime.spawn(async move { while events.next().await.is_some() {} });
        let deadline = Instant::now() + Duration::from_secs(15);
        while !state.screen_text(id).lines().any(|l| l.trim() == "gf-42") {
            assert!(Instant::now() < deadline, "{}", state.screen_text(id));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn marks_tell_the_prompt_from_a_program() {
        let t = crate::theme::preset("dark");
        let mark = |job| list::mark(&t, &job);
        assert_eq!(mark(Job::Idle), ("❯", t.dim));
        assert_eq!(mark(Job::Running(Some("vim".into()))), ("●", t.accent()));
        let agent = |a| list::agent_mark(&t, &a);
        assert_eq!(
            agent(gf_agent::Activity::Asking("Bash rm x".into())),
            ("?", t.warning())
        );
        assert_eq!(agent(gf_agent::Activity::Waiting), ("❯", t.accent()));
    }

    fn hook(kind: gf_agent::EventKind, sub: Option<&str>) -> gf_agent::AgentEvent {
        gf_agent::AgentEvent {
            session: "s".into(),
            subagent: sub.map(|id| gf_agent::SubagentRef {
                id: id.into(),
                kind: None,
            }),
            cwd: None,
            kind,
            sent: None,
        }
    }

    /// Feeds shell `id` the events of an agent out of sight; whether it
    /// ends up marked done.
    fn done_after(kinds: Vec<(gf_agent::EventKind, Option<&str>)>) -> bool {
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        for (kind, sub) in kinds {
            state.agent_event(
                ids[0],
                &gf_agent::provider::CLAUDE,
                &hook(kind, sub),
                false,
                now,
            );
        }
        state.session(ids[0]).expect("shell").done
    }

    #[test]
    fn an_agent_that_only_starts_out_of_sight_is_not_marked_done() {
        use gf_agent::EventKind::*;
        assert!(!done_after(vec![(SessionStarted, None)]));
        // `/clear` over a working agent starts a new, waiting session.
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        let claude = &gf_agent::provider::CLAUDE;
        state.agent_event(ids[0], claude, &hook(PromptSubmitted, None), false, now);
        let mut cleared = hook(SessionStarted, None);
        cleared.session = "other".into();
        state.agent_event(ids[0], claude, &cleared, false, now);
        assert!(!state.session(ids[0]).expect("shell").done);
    }

    #[test]
    fn a_turn_that_ends_out_of_sight_is_marked_done() {
        use gf_agent::EventKind::*;
        assert!(done_after(vec![
            (PromptSubmitted, None),
            (TurnEnded { message: None }, None),
        ]));
        assert!(done_after(vec![
            (PromptSubmitted, None),
            (TurnAborted { message: None }, None),
        ]));
    }

    #[test]
    fn the_last_subagent_after_the_turn_marks_the_shell_done() {
        use gf_agent::EventKind::*;
        let start = || {
            vec![
                (PromptSubmitted, None),
                (SubagentStarted, Some("bg")),
                (TurnEnded { message: None }, None),
            ]
        };
        assert!(!done_after(start()), "still working on a subagent");
        let mut all = start();
        all.push((SubagentStopped { message: None }, Some("bg")));
        assert!(done_after(all));
    }

    #[test]
    fn shells_that_left_a_folder_are_not_closed_with_it() {
        let (mut state, ids) = three_shells();
        let tree = state.sessions[0].root.clone();
        let set = |state: &mut State, i: usize, cwd: Option<PathBuf>| state.sessions[i].cwd = cwd;
        set(&mut state, 0, None);
        set(&mut state, 1, Some(tree.join("src")));
        set(&mut state, 2, Some(PathBuf::from("/somewhere/else")));
        let folders = [tree];
        assert_eq!(state.ids_in(&folders), vec![ids[0], ids[1]]);
        assert_eq!(state.count_in(&folders), 2);
    }

    // POSIX job control: the program is the terminal's foreground group.
    #[cfg(unix)]
    #[test]
    fn a_line_shows_the_program_its_shell_runs_and_the_prompt_after() {
        let (mut state, ids) = three_shells();
        let id = ids[2];
        state.update(id, BackendCommand::Write(b"sleep 30\r".to_vec()));
        let job = |state: &mut State| {
            state.refresh(Instant::now());
            state.session(id).expect("shell").job()
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        while job(&mut state) != Job::Running(Some("sleep".into())) {
            assert!(Instant::now() < deadline, "{:?}", job(&mut state));
            std::thread::sleep(Duration::from_millis(20));
        }
        // Ctrl+C: back at the prompt.
        state.update(id, BackendCommand::Write(vec![3]));
        while job(&mut state) != Job::Idle {
            assert!(Instant::now() < deadline, "{:?}", job(&mut state));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
