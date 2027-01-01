//! The shells of a repository tab: opened lazily, as many as wanted, and
//! listed right of the shown one once there are several (see [`list`]),
//! as VS Code's terminal panel does.
//!
//! A shell can be split: the new one starts beside it, in its folder, and
//! the two make a group shown side by side (VS Code's terminal groups).
//! The list keeps a group's shells together, in pane order.

pub mod find;
mod input;
mod list;
mod pace;
mod place;
mod role;
mod scrollbar;

pub use list::NEW_KEY;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::{Element, Subscription, Task};
use iced_term::settings::{BackendSettings, FontSettings, Settings, ThemeSettings};
use iced_term::{
    BlockedOn, ColorPalette, Command, Event, Foreground, ProgramState, ProgramStatus, Terminal,
    TerminalView, actions::Action,
};

use crate::{platform, theme::Tokens};

pub use place::{Label, Place, locate};
pub use role::Role;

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
    /// This shell was right-clicked: its menu.
    Menu(u64),
    /// A shell's line in the list was right-clicked: that shell's menu.
    ListMenu(u64),
    /// Start another shell beside this one, in its folder.
    Split(u64),
    /// The divider right of this shell is dragged.
    Divide(u64, Drag),
    /// Copy this shell's selected text.
    Copy(u64),
    /// Paste the clipboard into this shell.
    Paste(u64),
    /// Clear this shell's scrollback and screen.
    Clear(u64),
    /// Find text in this shell's screen and scrollback.
    Find(u64, find::Message),
    /// Make the program in this shell redraw its whole screen, at the same
    /// size (as dragging the panel's height does).
    Redraw(u64),
    /// Narrow the list of shells to their marks, or widen it back.
    ToggleList,
    /// Start this AI agent (its provider key) in another shell.
    Agent(&'static str),
    /// Continue this session of agent `key` in another shell, started in
    /// the folder the session ran in.
    Resume {
        key: &'static str,
        session: String,
        cwd: PathBuf,
        /// What the role it began with needs.
        role: Option<Box<gf_agent::role::Prepared>>,
    },
    /// Start the agent `key` with a role.
    AgentAs {
        key: &'static str,
        role: Box<gf_agent::role::Prepared>,
    },
    /// Show the agent's shell `id`, whichever tab it is in.
    ShowAgent(u64),
}

/// A drag of the divider between two shells of a split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    Start,
    /// Pixels from where the drag started.
    Moved(i32),
    Done,
    /// Double-click: every shell of the split as wide as the others.
    Reset,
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
/// screen before its turn counts as interrupted. Not every agent and version
/// has a hook for a turn the user stops (Esc), but while they work their
/// screen ticks (a spinner, a timer) at least every second.
pub const AGENT_QUIET: Duration = Duration::from_secs(10);

/// The same while a subagent runs: the main screen may stand still while it
/// waits for one, and a subagent sends no hook during a long tool.
pub const AGENT_QUIET_SUBAGENTS: Duration = Duration::from_secs(90);

/// The same once gf itself stopped the turn of an agent that does not tell of
/// it (Copilot): at work it draws several times a second.
const STOPPED_QUIET: Duration = Duration::from_secs(3);

/// How long an agent told to continue a session may take to appear: the
/// shell's startup files run first.
const RESUME_START: Duration = Duration::from_secs(15);

/// How long after Return in a shell a session that appears in its agent may
/// be the one started there: the prompt's first hook waits for the hooks
/// before it, and `codex "…"` for the program to load.
const SUBMIT_WINDOW: Duration = Duration::from_secs(30);

/// Whether a folder of `path` is called `name`.
fn in_path(path: &Path, name: &str) -> bool {
    path.iter().any(|part| part == name)
}

/// How surely an event of an agent with a shared server belongs to a shell
/// ([`State::claim`]); the greatest wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Claim {
    /// The agent runs here and Return was pressed at that time: the latest
    /// is the one most likely to have begun the session.
    Pressed(Instant),
    /// So, and its title says it is at work already. Of several, the first
    /// is meant: the hooks of the others are still to come.
    AtWork(std::cmp::Reverse<Instant>),
    /// It was started to continue this session, or showed it before the
    /// agent was suspended.
    Resumed,
    /// It already shows this session.
    Bound,
}

/// The agent session a shell was started to continue.
struct Resumed {
    key: &'static str,
    session: String,
    at: Instant,
    /// The agent was seen in the shell.
    ran: bool,
}

impl Resumed {
    /// The agent is not to be expected any more once the shell is at its
    /// prompt.
    fn over(&self) -> bool {
        self.ran || self.at.elapsed() >= RESUME_START
    }
}

/// An agent that is open ([`State::open_agents`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open<'a> {
    /// Its provider's key.
    pub key: &'static str,
    pub session: &'a str,
    /// Its shell is the one shown.
    pub front: bool,
    /// Its shell is in one split with that of the agent before it.
    pub beside: bool,
}

/// What the user left in the input of the agent in a shell, as far as the
/// keys tell: gf must not add to it (docs/AI_INTEGRATION.md §12.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Draft {
    Empty,
    /// Return was the last key: empty once the agent says it got the prompt.
    Submitted,
    /// So, but gf pressed it, behind a message of its own.
    Sent,
    Text,
}

impl Draft {
    /// After the user typed `input`. `asking`: the agent asks something, so
    /// the keys that choose an answer go there.
    fn typed(self, input: &[u8], asking: bool) -> Self {
        let answers = matches!(input, b"\r" | b"\t" | b"\x1b" | b"y" | b"n" | [b'0'..=b'9'])
            || (input.len() == 3 && matches!(input, [0x1b, b'[' | b'O', b'A'..=b'D']));
        if asking && answers {
            self
        } else if input.ends_with(b"\r") && !input.ends_with(b"\x1b\r") {
            Self::Submitted
        } else {
            Self::Text
        }
    }
}

/// How long after a Return the screen may still show the input that it
/// emptied, though the agent is about to work or to open a list.
const RETURN_SETTLES: Duration = Duration::from_secs(2);

/// The same for an agent that draws its cursor itself: its input looks empty
/// at work too, so gf goes by its hooks, and the one of the prompt that Return
/// sent may be late.
const RETURN_TOLD: Duration = Duration::from_secs(10);

/// How long after a key the screen may not show yet what it wrote.
const KEY_SHOWS: Duration = Duration::from_secs(1);

/// What became of a turn that gf stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The key is sent. The turn may go on, and a message typed into it would
    /// get the answer to what came before.
    Sent,
    /// The key is sent once more, as nothing was heard after the first.
    Again,
    /// It is over. Text in the input is then what gf had typed: Claude Code
    /// puts a prompt back there that it had not begun to answer.
    Over,
}

impl Stop {
    /// Whether gf has still to hear that the turn is over.
    fn unheard(self) -> bool {
        matches!(self, Self::Sent | Self::Again)
    }
}

/// The marks agents put before their input.
const PROMPT_MARKS: [char; 4] = ['❯', '›', '>', '┃'];

/// Whether `line` is an agent's input with nothing in it.
fn is_empty_prompt(line: &iced_term::CursorLine) -> bool {
    let mut before = line.before.chars();
    !line.written
        && before.next().is_some_and(|c| PROMPT_MARKS.contains(&c))
        && before.next().is_some_and(char::is_whitespace)
        && before.next().is_none()
}

/// Whether `text`, from a hidden cursor on, is what is chosen in a list: its
/// mark and the choice. The cursor of an input is behind the mark.
fn is_choice(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| PROMPT_MARKS.contains(&c))
        && chars.next().is_some_and(char::is_whitespace)
        && !chars.as_str().trim().is_empty()
}

/// What gf typed for an agent, from its paste until the agent took it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    None,
    /// Its Return is due.
    Typed,
    /// So many Returns were sent.
    Returned(u8),
}

/// How many Returns a message gets at most.
const MESSAGE_RETURNS: u8 = 5;

/// Whether `input`, a line up to its cursor, is the end of a message that gf
/// typed: its closing tag, of which a narrow terminal may have wrapped the
/// start, or what agents show in place of a long paste.
fn ends_message(input: &str) -> bool {
    let ends = [gf_agent::mail::END, gf_agent::role::END];
    // `> ` is an empty input: a tag wrapped to its last character has no
    // space behind it.
    if input.trim_start() == ">" {
        return true;
    }
    let input = input.trim_end();
    let last = input.split_whitespace().next_back().unwrap_or_default();
    ends.iter()
        .any(|end| last.ends_with(end) || (last.len() > 1 && end.ends_with(last)))
        || (input.ends_with(']') && input.contains("[Paste"))
}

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
    /// When `foreground` or `title_busy` last changed: how long an agent
    /// whose hooks have not said a word is in its state.
    quiet_since: Instant,
    /// Where its agent worked when the linked worktree holding that was seen
    /// to be removed.
    gone_folder: Option<PathBuf>,
    /// Output it printed while another shell was shown.
    unseen: bool,
    last_output: Option<Instant>,
    /// When it last printed or its agent last sent an event, for
    /// [`AGENT_QUIET`].
    last_sign: Instant,
    /// When Return was last sent to it, until a prompt accounts for it.
    submitted: Option<Instant>,
    /// When anything was last typed or pasted into it.
    keyed: Option<Instant>,
    /// What the user has typed for its agent since.
    draft: Draft,
    /// gf pressed Return behind a message, and its agent has not told of a
    /// prompt since: the next one it tells of is that.
    ours_next: bool,
    /// A message gf typed is in its input, without its Return yet.
    message: Pending,
    /// gf stopped its turn ([`State::stop_turn`]), until its next prompt.
    stop: Option<Stop>,
    /// The next message goes in though its helpers work ([`State::let_in`]),
    /// until the prompt that this makes.
    let_in: bool,
    /// The agent session (provider key, id) it showed when it went back to
    /// its prompt: suspended with Ctrl+Z, `fg` brings it back.
    left: Option<(&'static str, String)>,
    /// The AI agent running in it, from its hook events.
    agent: Option<gf_agent::Session>,
    /// The `#2` that tells it from another of its kind in the same tree.
    agent_number: Option<String>,
    /// What the card of an agent without a hook event yet shows (see
    /// [`Session::quiet_agent_card`]).
    quiet_state: Option<crate::features::worktrees::AgentState>,
    /// What that agent says it works on, from its terminal title.
    agent_title: Option<String>,
    /// The role the agent in it was started with.
    role: Option<Role>,
    /// That title says the agent is at work ([`gf_agent::title::busy`]).
    title_busy: bool,
    /// What its agent last reported of itself, for one that does so to its
    /// terminal ([`gf_agent::Provider::reports_status`]).
    status: Option<iced_term::ProgramStatus>,
    /// When the turn that agent last reported began.
    reported_turn: Option<Instant>,
    /// The session it was started to continue: known before the agent's
    /// first event (Codex sends none until a prompt).
    resumed: Option<Resumed>,
    permission: Option<PermissionWatch>,
    /// What holds it, or did until its prompt came back: its name, and since
    /// when the shell was not at its prompt.
    ran: Option<(Option<String>, Instant)>,
    /// Its last command, when the shell tells how those end, until the next.
    command: Option<LastCommand>,
    /// The number of the last one it told of ([`iced_term::Ended`]).
    command_number: u64,
    /// Its agent finished a turn while the user looked elsewhere.
    done: bool,
    /// The working tree when its agent got the last prompt and when it
    /// answered, to show what the turn changed.
    turn: Turn,
    /// The split it is in: the id of the shell the split began from. A
    /// group's shells stand together in [`State::sessions`].
    group: u64,
    /// Its part of the split's width, against the others'.
    share: f32,
    /// Output came that is not drawn yet ([`State::paint`]).
    dirty: bool,
    find: find::Find,
}

/// Whether an event of an agent that waits for the user may come from what
/// goes on beside the prompt.
fn goes_beside_a_prompt(kind: &gf_agent::EventKind) -> bool {
    use gf_agent::EventKind as K;
    matches!(
        kind,
        K::ToolStarted(_)
            | K::ToolFinished(_)
            | K::ToolFailed(_)
            | K::SubagentStarted
            | K::SubagentStopped { .. }
    )
}

/// An agent's turn as two snapshots of its working tree
/// (`Repository::snapshot_tree`), taken in the background: when it got the
/// prompt and when it answered. `id` counts the prompts, so a snapshot that
/// comes back after the next prompt is dropped.
#[derive(Debug, Clone, Default)]
struct Turn {
    id: u64,
    /// The tree both snapshots are of, as it was at the prompt: an agent
    /// that moves to another tree mid-turn must not be compared across two.
    folder: Option<PathBuf>,
    /// How many end snapshots were asked for: a turn can end twice (taken
    /// for interrupted while quiet, then answered), and only the latest
    /// counts, whichever comes back last.
    ends: u64,
    start: Option<gf_core::model::Oid>,
    /// The last commit there at the prompt.
    head: Option<gf_core::model::Oid>,
    end: Option<gf_core::model::Oid>,
    /// How many files differ between the two, once counted.
    files: Option<usize>,
}

impl Turn {
    /// What it changed, once both snapshots are in and differ.
    fn changes(&self) -> Option<(gf_core::model::Oid, gf_core::model::Oid)> {
        match (&self.start, &self.end) {
            (Some(start), Some(end)) if start != end => Some((start.clone(), end.clone())),
            _ => None,
        }
    }
}

/// Where an agent's files were when a turn began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnStart {
    /// Where it worked.
    pub folder: PathBuf,
    /// The tree that holds it, as a snapshot.
    pub tree: gf_core::model::Oid,
    /// The last commit there; `None` when gf does not know it.
    pub head: Option<gf_core::model::Oid>,
}

/// A snapshot of an agent's working tree to take for a turn.
#[derive(Debug, Clone)]
pub struct TurnSnap {
    pub shell: u64,
    pub turn: u64,
    /// 0 at the prompt, else which end of the turn (see `Turn::ends`).
    pub end: u64,
    pub folder: PathBuf,
}

/// A command from this long on is worth telling that it is done, when it
/// ended out of sight.
const LONG_COMMAND: Duration = Duration::from_secs(5);

/// A command of a shell that ended.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LastCommand {
    /// The program, unless it was gone before gf looked.
    program: Option<String>,
    exit: Option<i32>,
    took: Option<Duration>,
    /// It was a long one, and the user has not looked at the shell since.
    unseen: bool,
}

impl LastCommand {
    fn failed(&self) -> bool {
        // Stopped with Ctrl+C, put aside with Ctrl+Z (SIGTSTP is 18 on
        // macOS and 20 on Linux), or its pager was left (SIGPIPE, `git
        // log`): the user did that.
        !matches!(self.exit, None | Some(0 | 130 | 141 | 146 | 148))
    }

    /// `cargo · failed (exit 101) after 1m12s`.
    fn text(&self) -> String {
        let program = self.program.as_deref().unwrap_or("last command");
        let took = self.took.map(crate::widgets::format::duration);
        let (how, link) = match self.exit {
            Some(exit) if self.failed() => (format!("failed (exit {exit})"), "after"),
            Some(0) => ("done".to_owned(), "in"),
            _ => ("stopped".to_owned(), "after"),
        };
        let took = took.map_or_else(String::new, |took| format!(" {link} {took}"));
        format!("{program} · {how}{took}")
    }
}

/// How the last command of a shell at its prompt ended, where the list
/// marks that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Shown until the next command.
    Failed,
    /// It took long, and ended out of sight.
    Done,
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
        if let Some(provider) = self.provider() {
            // Another of its kind there: `Claude #2`; subagents at work:
            // `Claude ·2`.
            let mut name = provider.badge.to_owned();
            if let Some(number) = &self.agent_number {
                name = format!("{name} {number}");
            }
            let agent = self.agent.as_ref();
            return match agent.map_or(0, gf_agent::Session::running_subagents) {
                0 => name,
                n => format!("{name} ·{n}"),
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
            return agent_hint(agent, self.agent_title());
        }
        let hint = if let Some(label) = self.label().filter(|l| l.away) {
            label.text
        } else {
            self.title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map_or_else(|| self.shell.clone(), str::to_owned)
        };
        match self.command_hint() {
            Some(command) => format!("{hint}\n{command}"),
            None => hint,
        }
    }

    /// What its command does, or how the last one ended.
    fn command_hint(&self) -> Option<String> {
        match self.job() {
            Job::Idle => self.command.as_ref().map(LastCommand::text),
            Job::Running(Some(program)) if self.provider().is_none() => {
                let (_, since) = self.ran.as_ref()?;
                let time = crate::widgets::format::span(since.elapsed());
                Some(format!("{program} · running for {time}"))
            }
            Job::Running(_) | Job::Alive => None,
        }
    }

    /// How its last command ended, while it is at its prompt and that is
    /// worth a mark.
    pub fn outcome(&self) -> Option<Outcome> {
        let command = self.command.as_ref()?;
        match self.job() {
            Job::Idle if command.failed() => Some(Outcome::Failed),
            Job::Idle if command.unseen => Some(Outcome::Done),
            _ => None,
        }
    }

    /// How long that command took, from a second on.
    pub fn command_took(&self) -> Option<Duration> {
        self.outcome()?;
        let took = self.command.as_ref()?.took?;
        (took >= Duration::from_secs(1)).then_some(took)
    }

    /// How far the program in it says it is. An agent's state says more.
    pub fn progress(&self) -> Option<iced_term::Progress> {
        if self.job() == Job::Idle || self.provider().is_some() {
            return None;
        }
        self.term.progress()
    }

    /// Looks at what holds the shell now, and how its last command ended.
    /// Returns whether either changed.
    fn look(&mut self) -> bool {
        // In this order: what holds it after a command's end is the next.
        let ended = self.term.last_command();
        let foreground = self.term.foreground();
        self.take(ended, foreground)
    }

    fn take(&mut self, ended: Option<iced_term::Ended>, foreground: Foreground) -> bool {
        // Before the next command, typed while that one ran, takes its place.
        let told = self.take_command(ended);
        if told && foreground == self.foreground && foreground != Foreground::Shell {
            // The same program once more.
            self.begin_program(&foreground);
        }
        self.set_foreground(foreground) || told
    }

    /// Notes the program that holds the shell from now on.
    fn begin_program(&mut self, foreground: &Foreground) {
        // One command may run several programs (`make && ./run`); the
        // shell's own name is a part of it in parentheses, or a program
        // about to start.
        let name = match foreground {
            Foreground::Program(name) => name.clone().filter(|n| *n != self.shell),
            _ => None,
        };
        let (before, began) = match self.ran.take() {
            Some(ran) if matches!(self.foreground, Foreground::Program(_)) => ran,
            _ => (None, Instant::now()),
        };
        self.ran = Some((name.or(before), began));
        self.command = None;
    }

    /// Takes how the shell's last command ended, once it tells. Returns
    /// whether it did.
    fn take_command(&mut self, ended: Option<iced_term::Ended>) -> bool {
        let Some(ended) = ended.filter(|e| e.number != self.command_number) else {
            return false;
        };
        self.command_number = ended.number;
        let (program, since) = match self.ran.take() {
            Some((program, since)) => (program, Some(since)),
            None => (None, None),
        };
        let took = ended.took.or_else(|| since.map(|since| since.elapsed()));
        self.command = Some(LastCommand {
            program,
            exit: ended.exit,
            took,
            unseen: ended.exit == Some(0) && took.is_some_and(|took| took >= LONG_COMMAND),
        });
        true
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
        // A program of the shell's startup files may come and go before the
        // agent does.
        if foreground == Foreground::Shell {
            self.resumed.take_if(|r| r.over());
        }
        if foreground == self.foreground {
            return false;
        }
        if foreground == Foreground::Shell {
            if let Some(agent) = self.agent.take() {
                self.left = Some((agent.provider.key, agent.id));
            }
            self.stop = None;
            self.let_in = false;
            self.agent_title = None;
            self.title_busy = false;
            if let Some(role) = &mut self.role {
                role.at_shell();
            }
            // Killed, it had no time to take its report back: the next agent
            // here must not show it.
            self.status = None;
            self.term.clear_program_status();
            self.permission = None;
            self.done = false;
        } else {
            self.begin_program(&foreground);
        }
        self.foreground = foreground;
        self.quiet_since = Instant::now();
        let program = self.agent_program().map(|p| p.key);
        if let Some(resumed) = &mut self.resumed {
            resumed.ran |= program == Some(resumed.key);
        }
        if let (Some(role), Some(program)) = (&mut self.role, program) {
            role.runs(program);
        }
        true
    }

    /// The session (provider key, id) of the agent in it, or of the one it
    /// was told to continue while that is there or about to be.
    fn open_session(&self) -> Option<(&'static str, &str)> {
        if let Some(agent) = &self.agent {
            return Some((agent.provider.key, &agent.id));
        }
        let resumed = self.resumed.as_ref()?;
        let there = match self.foreground {
            Foreground::Program(_) => true,
            Foreground::Shell => !resumed.over(),
            // Heard of and without a session now: it ended.
            Foreground::Unknown => !resumed.ran,
        };
        there.then_some((resumed.key, &resumed.session))
    }

    /// The AI agent running in it, when its hooks reach gf.
    pub fn agent(&self) -> Option<&gf_agent::Session> {
        self.agent.as_ref()
    }

    /// Which AI agent runs in it: told by its hooks, or before the first of
    /// them (Codex sends none until its first prompt) and without them by
    /// the program's name.
    pub fn provider(&self) -> Option<&'static gf_agent::Provider> {
        let known = self.agent.as_ref().map(|a| a.provider);
        known.or_else(|| self.agent_program())
    }

    /// The state of its agent, as its worktree card shows it; `None` without
    /// an agent, or for one that gf knows only to run.
    pub fn agent_state(&self) -> Option<crate::features::worktrees::AgentState> {
        if self.done() {
            return Some(crate::features::worktrees::AgentState::Done);
        }
        match &self.agent {
            Some(agent) => Some(list::agent_state(&agent.activity)),
            None => self.quiet_state,
        }
    }

    /// What its agent says it works on.
    pub fn agent_title(&self) -> Option<&str> {
        self.agent_title.as_deref()
    }

    /// Takes the title a program set. One that names no task keeps the last
    /// (Codex says `Action Required` while it asks). At its prompt, the
    /// shell set it.
    fn set_title(&mut self, title: &str) {
        self.title = Some(title.to_owned());
        if self.foreground == Foreground::Shell {
            return;
        }
        let provider = self
            .agent
            .as_ref()
            .map(|a| a.provider)
            .or_else(|| self.agent_program());
        if let Some(task) = provider.and_then(|p| gf_agent::title::task(p, title)) {
            self.agent_title = Some(task);
        }
        // Only the project's name: the agent just started, so it is not the
        // one that was suspended.
        if let Some((key, _)) = &self.left
            && let Some(p) = gf_agent::provider::find(key)
            && gf_agent::title::task(p, title).is_none()
            && !title.contains(" | ")
            && gf_agent::title::project(p, title).is_some_and(|n| in_path(&self.agent_folder(), n))
        {
            self.left = None;
        }
        let busy = provider.is_some_and(|p| gf_agent::title::busy(p, title));
        if busy != self.title_busy {
            self.title_busy = busy;
            self.quiet_since = Instant::now();
        }
    }

    /// The agent in it, when gf reads the status it reports to the terminal:
    /// some agents' only until their hooks tell.
    fn reporter(&self) -> Option<&'static gf_agent::Provider> {
        let hooked = self.agent.is_some();
        self.provider()
            .filter(|p| p.reports_status || (p.reports_without_hooks && !hooked))
    }

    /// Whether its agent says, right now, that it waits for the user.
    fn reports_blocked(&self) -> bool {
        self.reporter().is_some()
            && self
                .term
                .program_status()
                .is_some_and(|s| matches!(s.state, ProgramState::Blocked(_)))
    }

    /// Takes what its agent reports of itself, and what that says beyond
    /// its hooks, as one of its events.
    fn take_status(
        &mut self,
        status: Option<iced_term::ProgramStatus>,
    ) -> Option<gf_agent::AgentEvent> {
        use gf_agent::{Abort, Activity, EventKind, Failure, Tool};
        if self.reporter().is_none() {
            // Kept up to date for when its hooks end, as after `/new` in
            // Codex: an old `working` would then look like a turn that ends.
            if self.provider().is_some_and(|p| p.reports_without_hooks) {
                self.status = status;
            }
            return None;
        }
        if status == self.status {
            return None;
        }
        let before = std::mem::replace(&mut self.status, status);
        let (before, said) = before.map_or((None, None), |s| (Some(s.state), s.message));
        let ProgramStatus {
            state,
            title,
            message,
        } = self.status.clone()?;
        let active = self
            .agent
            .as_ref()
            .is_none_or(|a| matches!(a.activity, Activity::Working | Activity::Asking(_)));
        // At rest, the title may be of another conversation the user went to
        // in the agent, which only its next hook names: `agent_event` takes
        // it then.
        if (active || state == ProgramState::Done)
            && let Some(task) = title.as_deref().and_then(gf_agent::title::reported)
        {
            self.agent_title = Some(task);
        }
        // One prompt can follow another at once, or before gf looks again.
        let asks_anew = matches!(state, ProgramState::Blocked(_)) && said != message;
        if before == Some(state) && !asks_anew {
            return None;
        }
        self.quiet_since = Instant::now();
        if state == ProgramState::Working
            && !matches!(
                before,
                Some(ProgramState::Working | ProgramState::Blocked(_))
            )
        {
            self.reported_turn = Some(self.quiet_since);
        }
        if self.agent.is_none() {
            // Without hooks, only this tells that a turn ended.
            self.done = state == ProgramState::Done;
        }
        let agent = self.agent.as_ref()?;
        let kind = match state {
            ProgramState::Blocked(Some(BlockedOn::Permission)) => {
                EventKind::PermissionAsked(message.as_deref().map(Tool::asked_for))
            }
            ProgramState::Blocked(_) => EventKind::InputAsked(message),
            ProgramState::Working if matches!(before, Some(ProgramState::Blocked(_))) => {
                EventKind::Answered
            }
            // Esc, also on a prompt; but it does not say so.
            ProgramState::Idle if active => {
                EventKind::TurnAborted(if before == Some(ProgramState::Error) {
                    Abort::Failed(Failure::new(None, said.as_deref()))
                } else {
                    Abort::Unknown
                })
            }
            // Its hook tells that too, but not the answer.
            ProgramState::Done => EventKind::TurnEnded { message },
            // A failed turn ends by its hook.
            ProgramState::Working | ProgramState::Idle | ProgramState::Error => return None,
        };
        Some(gf_agent::AgentEvent {
            session: agent.id.clone(),
            subagent: None,
            cwd: None,
            kind,
            prompt: None,
            messages: None,
            call: None,
            same_program: None,
            background: Vec::new(),
            // A hook that ran before may still be on its way.
            sent: Some(gf_agent::transport::now()),
        })
    }

    /// What its agent does by its own report alone; `None` once hooks tell.
    fn reported(&self) -> Option<gf_agent::Activity> {
        use gf_agent::{Activity, Ask, Tool};
        if self.agent.is_some() {
            return None;
        }
        self.reporter()?;
        let status = self.status.as_ref()?;
        let message = status.message.as_deref();
        Some(match status.state {
            // Antigravity CLI says so for a moment at every start, before
            // it has read who is signed in: nothing to call the user for.
            ProgramState::Blocked(Some(BlockedOn::Auth))
            | ProgramState::Idle
            | ProgramState::Done
            | ProgramState::Error => Activity::Waiting,
            ProgramState::Blocked(Some(BlockedOn::Permission)) => {
                let tool = message.map(Tool::asked_for);
                Activity::Asking(match tool {
                    Some(tool) => tool.question.map_or(Ask::Tool(tool.summary), Ask::Question),
                    None => Ask::Tool("a tool".to_owned()),
                })
            }
            ProgramState::Blocked(_) => {
                Activity::Asking(Ask::Question(message.unwrap_or("your input").to_owned()))
            }
            ProgramState::Working => Activity::Working,
        })
    }

    /// Whether its agent finished a turn the user has not looked at.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Its agent as the worktree cards show it. `connected`: the agents
    /// whose hooks report to gf, the only ones a card shows before their
    /// first event.
    fn agent_card(&self, connected: &[&str]) -> Option<crate::features::worktrees::AgentCard> {
        use crate::features::worktrees::{AgentCard, AgentState, CardSubagent, Recap};
        use gf_agent::Activity;
        let Some(agent) = self.agent.as_ref() else {
            return self.quiet_agent_card(connected);
        };
        let answer = || {
            let said = agent.message.as_deref().map(one_line);
            said.or_else(|| agent.failed.then(|| "its turn failed".to_owned()))
        };
        // The task has a line of its own: this one is what happens now.
        let (state, status) = match &agent.activity {
            Activity::Asking(ask) => (AgentState::Asking, Some(ask.text().to_owned())),
            Activity::Working => {
                // Its turn is over: only the background keeps it at work.
                let waited = agent.running_subagents();
                let status = if !agent.in_turn() && waited > 0 {
                    let waited = crate::widgets::format::count(waited as u64, "subagent");
                    Some(format!("waits for {waited}"))
                } else {
                    agent.tool.clone()
                };
                (AgentState::Working, status)
            }
            Activity::Waiting if self.done => (AgentState::Done, answer()),
            Activity::Waiting => (AgentState::Waiting, answer()),
            Activity::Ended => return None,
        };
        let turn = matches!(state, AgentState::Done | AgentState::Waiting)
            .then(|| self.turn.changes())
            .flatten();
        // Finished ones stay while it works, so that rows do not move.
        let subagents = if matches!(state, AgentState::Working | AgentState::Asking) {
            let subagents = agent.subagents.iter().map(|s| CardSubagent {
                kind: s.kind.clone(),
                tool: s.tool.clone(),
                running: s.running,
            });
            subagents.collect()
        } else {
            Vec::new()
        };
        let (steps, step_count) = agent.steps();
        let role = self.role.as_ref();
        let role = role.and_then(|r| r.label(agent.provider.key, Some(&agent.id)));
        let recap = Recap {
            asked: agent.prompt.clone(),
            answer: agent
                .message
                .clone()
                .filter(|_| agent.activity == Activity::Waiting),
            failed: agent.failed,
            steps: steps.map(one_line).collect(),
            step_count,
            subagents: agent.subagents.iter().map(subagent_line).collect(),
        };
        Some(AgentCard {
            shell: self.id,
            folder: self.agent_folder(),
            key: agent.provider.key,
            session: Some(agent.id.clone()),
            state,
            task: self.agent_title.clone(),
            status: status.unwrap_or_default(),
            subagents,
            since: agent.since,
            recap,
            turn_files: turn.as_ref().and(self.turn.files),
            turn,
            waiting: 0,
            address: None,
            elsewhere: false,
            started_by: None,
            role,
            usage: None,
        })
    }

    /// An agent program that holds the shell before its hooks said a
    /// word: Codex sends its first event with the first prompt, so until
    /// then the card shows it waiting. Its title still tells when it works,
    /// should its hooks not get through: not trusted yet, or run away from
    /// this shell (`claude attach`). Only for an agent whose hooks are
    /// connected, as another would stay "ready" however it works, or one
    /// that reports its status to the terminal without them.
    fn quiet_agent_card(
        &self,
        connected: &[&str],
    ) -> Option<crate::features::worktrees::AgentCard> {
        use crate::features::worktrees::AgentState;
        let provider = self.agent_program().filter(|p| {
            connected.contains(&p.key) || (self.reporter().is_some() && self.status.is_some())
        })?;
        let reported = self.reported();
        let said = self.status.as_ref().and_then(|s| s.message.as_deref());
        let (state, status) = match &reported {
            Some(gf_agent::Activity::Asking(ask)) => (AgentState::Asking, ask.text()),
            Some(gf_agent::Activity::Working) => (AgentState::Working, "working"),
            // Its answer, or that it is not signed in.
            Some(_) if self.done => (AgentState::Done, said.unwrap_or("ready")),
            Some(_) => (AgentState::Waiting, said.unwrap_or("ready")),
            None if self.title_busy => (AgentState::Working, "working"),
            _ => (AgentState::Waiting, "ready"),
        };
        let status = one_line(status);
        Some(crate::features::worktrees::AgentCard {
            shell: self.id,
            folder: self.agent_folder(),
            key: provider.key,
            session: None,
            state,
            task: self.agent_title.clone(),
            status,
            subagents: Vec::new(),
            since: self.quiet_since,
            recap: crate::features::worktrees::Recap::default(),
            turn_files: None,
            turn: None,
            waiting: 0,
            address: None,
            elsewhere: false,
            started_by: None,
            role: self.role.as_ref().and_then(|r| r.label(provider.key, None)),
            usage: None,
        })
    }

    /// See [`State::claim`].
    fn claim(
        &self,
        provider: &gf_agent::Provider,
        event: &gf_agent::AgentEvent,
        now: Instant,
    ) -> Option<Claim> {
        if let Some(agent) = &self.agent {
            if agent.provider != provider {
                return None;
            }
            if agent.id == event.session {
                return Some(Claim::Bound);
            }
        }
        // At its prompt it runs no agent; one that is gone is not revived
        // by an event that comes late.
        if self.foreground == Foreground::Shell {
            return None;
        }
        let resumed = self
            .resumed
            .as_ref()
            .is_some_and(|r| r.key == provider.key && r.session == event.session);
        if resumed && self.agent.is_none() {
            return Some(Claim::Resumed);
        }
        let cwd = event.cwd.as_ref()?;
        let title = self.title.as_deref().unwrap_or_default();
        // The agent names its repository, or its folder outside of one.
        let project = gf_agent::title::project(provider, title).filter(|p| in_path(cwd, p));
        let runs = match &self.foreground {
            Foreground::Program(Some(program)) if provider.runs_as(program) => true,
            // npm's launcher, or a system that does not tell: the agent's
            // title has to.
            Foreground::Program(Some(program)) if program != "node" => false,
            _ => project.is_some(),
        };
        if !runs {
            return None;
        }
        let left = self
            .left
            .as_ref()
            .is_some_and(|(key, id)| *key == provider.key && *id == event.session);
        if left && self.agent.is_none() {
            return Some(Claim::Resumed);
        }
        // From here on a guess: only for what begins a session, and never
        // against one at work.
        let begins = event.subagent.is_none()
            && matches!(
                event.kind,
                gf_agent::EventKind::SessionStarted | gf_agent::EventKind::PromptSubmitted
            );
        let at_work = self.agent.as_ref().is_some_and(|a| {
            matches!(
                a.activity,
                gf_agent::Activity::Working | gf_agent::Activity::Asking(_)
            )
        });
        if !begins || at_work {
            return None;
        }
        // gf knows the shell's folder as of its last prompt: `cd x && codex`
        // is below it, `codex -C x` anywhere, told by a title that the
        // shell's own folder does not explain.
        let folder = self.agent_folder();
        let here = *cwd == folder
            || project.is_some_and(|p| cwd.starts_with(&folder) || !in_path(&folder, p));
        // Return came before the hook ran, but not long before.
        let ran = event
            .sent
            .map(|sent| Duration::from_nanos(gf_agent::transport::now().saturating_sub(sent)))
            .and_then(|age| now.checked_sub(age))
            .unwrap_or(now);
        let submitted = self
            .submitted
            .filter(|at| *at <= ran && ran.duration_since(*at) <= SUBMIT_WINDOW)?;
        here.then(|| {
            if gf_agent::title::busy(provider, title) {
                Claim::AtWork(std::cmp::Reverse(submitted))
            } else {
                Claim::Pressed(submitted)
            }
        })
    }

    /// The agent whose program holds the shell, by the program's name.
    fn agent_program(&self) -> Option<&'static gf_agent::Provider> {
        let Foreground::Program(Some(program)) = &self.foreground else {
            return None;
        };
        gf_agent::provider::ALL
            .into_iter()
            .find(|p| p.runs_as(program))
    }

    /// Where its agent works: the folder the agent reports, else the
    /// shell's.
    fn agent_folder(&self) -> PathBuf {
        self.agent
            .as_ref()
            .and_then(|a| a.cwd.clone())
            .or_else(|| self.cwd.clone())
            .unwrap_or_else(|| self.root.clone())
    }

    /// Whether its agent is at its own prompt, whatever is in that.
    fn at_prompt(&self) -> bool {
        use gf_agent::Activity;
        let rests = match &self.agent {
            Some(agent) => {
                agent.activity == Activity::Waiting
                    || (self.let_in && agent.only_helpers_work())
                    || self.question_closed(agent)
            }
            // As far as its title and its report tell.
            None => !self.title_busy && matches!(self.reported(), None | Some(Activity::Waiting)),
        };
        // A question it asks between turns, such as to sign in, is only in
        // its report, or on the screen: Return would answer it.
        rests && self.runs_agent() && !self.reports_blocked() && !self.shows_list()
    }

    /// Whether a list to choose from is on the screen in the input's place.
    /// The hooks do not always tell: one that Claude Code opened at rest stays
    /// while what ran in the background begins a turn and ends it.
    fn shows_list(&self) -> bool {
        self.term
            .hidden_cursor_text()
            .is_some_and(|text| is_choice(&text))
    }

    /// Whether what `agent` asked at rest is gone: its input is back. No hook
    /// says so when the user turns it down.
    fn question_closed(&self, agent: &gf_agent::Session) -> bool {
        matches!(agent.activity, gf_agent::Activity::Asking(_))
            && !agent.in_turn()
            && agent.running_subagents() == 0
            && self
                .term
                .cursor_line()
                .is_some_and(|line| is_empty_prompt(&line) || ends_message(&line.before))
    }

    /// Whether its agent still holds the shell. Else the shell itself would
    /// run what gf types. Asked anew: it may have ended without a word.
    fn runs_agent(&self) -> bool {
        let known = self.agent.as_ref().map(|a| a.provider);
        let Some(agent) = known.or_else(|| self.agent_program()) else {
            return false;
        };
        match self.term.foreground() {
            Foreground::Shell => false,
            Foreground::Program(Some(program)) => gf_agent::provider::ALL
                .into_iter()
                .find(|p| p.runs_as(&program))
                .is_none_or(|p| p == agent),
            // Windows does not tell; an agent that ends there says so.
            Foreground::Program(None) | Foreground::Unknown => true,
        }
    }

    /// See [`State::takes_message`].
    fn takes_message(&self) -> bool {
        if self.message != Pending::None
            || self.stop.is_some_and(Stop::unheard)
            || !self.at_prompt()
        {
            return false;
        }
        // Hooks and keys tell of an input that nobody touched, or only gf.
        // After other keys (`⇧⇥`, `/model`, text that was deleted again), or
        // a turn that ended without a word, the screen does.
        let untouched = self.draft == Draft::Empty
            && self.agent.as_ref().is_some_and(|agent| {
                self.stop == Some(Stop::Over)
                    || agent.takes_prompt()
                    || (self.let_in && agent.only_helpers_work())
            });
        let past = |at: Option<Instant>, limit| at.is_none_or(|at| at.elapsed() >= limit);
        untouched
            || (past(self.keyed, KEY_SHOWS)
                && self.term.cursor_line().is_some_and(|line| {
                    let returned = if line.drawn {
                        self.agent.as_ref().is_some_and(|a| a.said_over())
                            && past(self.submitted, RETURN_TOLD)
                    } else {
                        past(self.submitted, RETURN_SETTLES)
                    };
                    returned && is_empty_prompt(&line)
                }))
    }

    /// Whether its agent waits for the user to allow a tool.
    pub fn asking(&self) -> bool {
        let asks = |activity: &_| matches!(activity, gf_agent::Activity::Asking(_));
        match &self.agent {
            Some(agent) => asks(&agent.activity),
            None => self.reported().is_some_and(|activity| asks(&activity)),
        }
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

/// An agent's hover text: what it does, what its session is about, then
/// each subagent of the turn.
fn agent_hint(agent: &gf_agent::Session, title: Option<&str>) -> String {
    let mut lines = vec![format!("{} · {}", agent.provider.name, agent.status())];
    lines.extend(title.map(|title| format!("“{}”", one_line(title))));
    if let (gf_agent::Activity::Waiting, Some(message)) = (&agent.activity, &agent.message) {
        lines.push(format!("  {}", one_line(message)));
    }
    // How the turn went: its latest tool calls, the count of all of them.
    let (steps, count) = agent.steps();
    if count > 0 {
        let turn = match agent.activity {
            gf_agent::Activity::Working | gf_agent::Activity::Asking(_) => "this turn",
            _ => "last turn",
        };
        let plural = if count == 1 { "" } else { "s" };
        lines.push(format!("{turn} · {count} step{plural}"));
        if count > gf_agent::MAX_STEPS {
            lines.push("  …".to_owned());
        }
        lines.extend(steps.map(|step| format!("  {}", one_line(step))));
    }
    let subagents = agent.subagents.iter();
    lines.extend(subagents.map(|sub| format!("↳ {}", subagent_line(sub))));
    lines.join("\n")
}

/// A subagent and what it does, in a line.
fn subagent_line(sub: &gf_agent::Subagent) -> String {
    let kind = sub.kind.as_deref().unwrap_or("subagent");
    let what = match (sub.running, &sub.tool, &sub.message) {
        (true, Some(tool), _) => tool.clone(),
        (true, None, _) => "working".to_owned(),
        (false, _, Some(message)) => format!("done · {}", one_line(message)),
        (false, _, None) => "done".to_owned(),
    };
    format!("{kind} · {what}")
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
    /// In list order: a split's shells together, left to right.
    sessions: Vec<Session>,
    /// The shown shell's id (in a split, the one with the keyboard).
    selected: Option<u64>,
    /// A divider being dragged.
    drag: Option<PaneDrag>,
    /// Why the last shell could not start.
    pub status: Option<String>,
    /// The input method is composing (its ⏎ / Esc are its own).
    pub composing: bool,
    /// The role of the agent that the next shell is started for.
    next_role: Option<Role>,
}

/// Where a divider drag started: the shells either side, their widths and
/// shares then.
#[derive(Debug, Clone, Copy)]
struct PaneDrag {
    left: u64,
    right: u64,
    widths: (f32, f32),
    shares: (f32, f32),
}

/// The narrowest a shell of a split gets by dragging, in columns.
const MIN_PANE_COLS: usize = 12;

/// The gap a divider takes between two shells of a split.
const DIVIDER: f32 = crate::widgets::splitter::WIDTH;

/// How a shell on screen is outlined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ring {
    /// Alone, or beside the one that would get the keys.
    None,
    /// The split's shell that gets the keys once the panel has them.
    Dim,
    /// The split's shell typing goes to now.
    Accent,
}

impl Ring {
    /// The ring of a shell among `panes` on screen: only a split marks
    /// which of its shells is `selected`, in the accent while the panel
    /// has the keyboard (`focused`).
    fn of(panes: usize, selected: bool, focused: bool) -> Self {
        match (panes > 1 && selected, focused) {
            (false, _) => Self::None,
            (true, false) => Self::Dim,
            (true, true) => Self::Accent,
        }
    }

    fn color(self, t: &Tokens) -> iced::Color {
        match self {
            Self::None => iced::Color::TRANSPARENT,
            Self::Dim => t.dim,
            Self::Accent => t.accent(),
        }
    }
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
    /// gf's data folder, for what makes a shell tell how its commands end
    /// (`terminal.shell_integration`).
    pub shell_files: Option<&'a Path>,
    /// The list of shells is narrowed (`layout.terminal_list_narrow`):
    /// what it takes from a new shell's width.
    pub narrow_list: bool,
    /// The terminal shows in the main area (`layout.terminal_in_tab`),
    /// else in the bottom panel.
    pub in_tab: bool,
}

/// Cargo tells its progress (OSC 9;4) only to terminals it knows by name.
/// Before 1.87 it refuses to run with a part of this table and no `when`;
/// `auto` is its default.
fn cargo_progress() -> impl Iterator<Item = (String, String)> {
    [
        ("CARGO_TERM_PROGRESS_TERM_INTEGRATION", "true"),
        ("CARGO_TERM_PROGRESS_WHEN", "auto"),
    ]
    .into_iter()
    .filter(|(name, _)| std::env::var_os(name).is_none())
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
}

/// Starts a shell in `folder`. `layout`: the widget size it will get, when
/// known.
fn start(
    launch: &Launch<'_>,
    folder: &Path,
    layout: Option<iced::Size<f32>>,
) -> std::io::Result<Terminal> {
    let Launch {
        directory: _,
        tokens,
        scrollback,
        option_as_meta,
        agent_socket,
        shell_files,
        narrow_list: _,
        in_tab: _,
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
    let program = platform::terminal_shell();
    let integration = shell_files
        .map(|data| platform::shell_integration::env(&program, &data.join("shell")))
        .unwrap_or_default();
    let settings = Settings {
        backend: BackendSettings {
            program,
            working_directory: Some(folder.to_owned()),
            scrollback,
            layout,
            env: [
                ("TERM".into(), "xterm-256color".into()),
                // Antigravity CLI tells its state only to terminals that
                // say they read it. gf does so for this agent alone: others
                // would drop what gf follows them by. Not with the hooks'
                // variables: a shell opened before their socket needs it too.
                ("AGY_CLI_OSC7501".into(), "on".into()),
                (
                    "PATH".into(),
                    gf_core::tool_path::tool_path()
                        .to_string_lossy()
                        .into_owned(),
                ),
            ]
            .into_iter()
            .chain(
                platform::terminal_locale()
                    .into_iter()
                    .chain(platform::terminal_images())
                    .map(|(k, v)| (k.to_owned(), v.to_owned())),
            )
            .chain(cargo_progress())
            .chain(agent_env)
            .chain(integration)
            .collect(),
            ..BackendSettings::default()
        },
        font: font(tokens),
        theme: ThemeSettings::new(Box::new(palette(tokens))),
    };
    // macOS's openpty(3) names the new pty through ptsname(3), which keeps
    // it in one buffer for the whole process: two shells opened at once
    // could fail with a bogus error (seen as tests running in parallel
    // losing a shell). One at a time.
    let mut term = {
        static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = OPENING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Terminal::new(id, settings)?
    };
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

    /// Moves the shown terminal between the bottom panel and the main area.
    /// Returns where it went (`true`: the main area), or `None` when it is
    /// not on screen.
    pub fn move_placement(&mut self) -> Option<bool> {
        self.placement = match self.placement {
            Placement::Panel => Placement::ActiveTab,
            Placement::ActiveTab => Placement::Panel,
            Placement::Hidden | Placement::BackgroundTab => return None,
        };
        Some(self.tab_selected())
    }

    /// Follows the place another tab moved its terminal to (`in_tab`: the
    /// main area). A shown terminal moves there; one waiting behind the
    /// TERMINAL tab is put away rather than laid over the view in front.
    pub fn set_mode(&mut self, in_tab: bool) {
        self.placement = match (&self.placement, in_tab) {
            (Placement::Panel, true) => Placement::ActiveTab,
            (Placement::ActiveTab, false) => Placement::Panel,
            (Placement::BackgroundTab, false) => Placement::Hidden,
            _ => return,
        };
    }

    pub fn hide(&mut self) {
        self.placement = if self.has_tab() {
            Placement::BackgroundTab
        } else {
            Placement::Hidden
        };
    }

    /// Shows the terminal where every tab keeps it (`in_tab`: the main
    /// area, else the bottom panel).
    pub fn show(&mut self, in_tab: bool) {
        self.placement = if in_tab {
            Placement::ActiveTab
        } else {
            Placement::Panel
        };
    }

    /// Shows the panel, starting the tab's first shell if it has none.
    pub fn open<M: 'static>(&mut self, launch: &Launch<'_>) -> Task<M> {
        self.show(launch.in_tab);
        if self.sessions.is_empty() {
            return self.spawn(launch);
        }
        self.focus()
    }

    /// Starts another shell in `directory` and shows it.
    pub fn spawn<M: 'static>(&mut self, launch: &Launch<'_>) -> Task<M> {
        let layout = self.next_layout(launch, 1);
        self.start_at(launch, launch.directory, layout, None)
    }

    /// Starts another shell beside shell `id`, in that shell's folder (VS
    /// Code's `splitCwd: inherited`), and shows the two side by side. Where
    /// the folder is not known (Windows), or is gone, it starts in the
    /// tab's folder.
    pub fn split<M: 'static>(&mut self, id: u64, launch: &Launch<'_>) -> Task<M> {
        let Some(at) = self.sessions.iter().position(|s| s.id == id) else {
            return Task::none();
        };
        let s = &self.sessions[at];
        let group = s.group;
        let folder = s
            .cwd
            .clone()
            .filter(|cwd| cwd.is_dir())
            .unwrap_or_else(|| s.root.clone());
        // Shown, so its size is what the split shares.
        let _ = self.select::<()>(id);
        let panes = self.panes().count() + 1;
        let layout = self.next_layout(launch, panes);
        self.start_at(launch, &folder, layout, Some((group, at + 1)))
    }

    /// Starts a shell in `folder` and shows it: alone at the end of the
    /// list, or in `split` (its group, and where it goes in the list), the
    /// split's shells then all as wide.
    fn start_at<M: 'static>(
        &mut self,
        launch: &Launch<'_>,
        folder: &Path,
        layout: Option<iced::Size<f32>>,
        split: Option<(u64, usize)>,
    ) -> Task<M> {
        self.show(launch.in_tab);
        let role = self.next_role.take();
        match start(launch, folder, layout) {
            Ok(term) => {
                let id = term.id;
                let foreground = term.foreground();
                let (group, at) = split.unwrap_or((id, self.sessions.len()));
                self.sessions.insert(
                    at,
                    Session {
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
                        quiet_since: Instant::now(),
                        gone_folder: None,
                        unseen: false,
                        last_output: None,
                        last_sign: Instant::now(),
                        submitted: None,
                        keyed: None,
                        draft: Draft::Empty,
                        ours_next: false,
                        message: Pending::None,
                        stop: None,
                        let_in: false,
                        left: None,
                        agent: None,
                        agent_number: None,
                        quiet_state: None,
                        agent_title: None,
                        role,
                        title_busy: false,
                        status: None,
                        reported_turn: None,
                        resumed: None,
                        permission: None,
                        ran: None,
                        command: None,
                        command_number: 0,
                        done: false,
                        turn: Turn::default(),
                        group,
                        share: 1.0,
                        dirty: false,
                        find: find::Find::default(),
                    },
                );
                for s in self.sessions.iter_mut().filter(|s| s.group == group) {
                    s.share = 1.0;
                }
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
        self.spawn_running_in(launch, launch.directory, line, None)
            .1
    }

    /// As [`Self::spawn_running`], for the `line` that continues `session`
    /// of agent `key`, in the folder it ran in while that exists.
    pub fn spawn_resuming<M: 'static>(
        &mut self,
        launch: &Launch<'_>,
        (key, session): (&'static str, String),
        cwd: &Path,
        line: &str,
    ) -> Task<M> {
        let folder = if cwd.is_dir() { cwd } else { launch.directory };
        let (started, shown) = self.spawn_running_in(launch, folder, line, None);
        self.resumes(started, key, session);
        shown
    }

    /// Notes which session the agent in the shell `id` is to continue.
    fn resumes(&mut self, id: Option<u64>, key: &'static str, session: String) {
        if let Some(s) = self.sessions.iter_mut().find(|s| Some(s.id) == id) {
            s.resumed = Some(Resumed {
                key,
                session,
                at: Instant::now(),
                ran: false,
            });
        }
    }

    /// The new shell's id (`None`: it did not start) and showing it.
    /// `beside`: the shell it is split off.
    fn spawn_running_in<M: 'static>(
        &mut self,
        launch: &Launch<'_>,
        folder: &Path,
        line: &str,
        beside: Option<u64>,
    ) -> (Option<u64>, Task<M>) {
        let before = self.sessions.len();
        let layout = self.next_layout(launch, 1);
        let split = beside.and_then(|id| {
            let at = self.sessions.iter().position(|s| s.id == id)?;
            Some((self.sessions[at].group, at + 1))
        });
        let shown = self.start_at(launch, folder, layout, split);
        let started = self.selected.filter(|_| self.sessions.len() > before);
        if let Some(id) = started {
            let mut input = line.as_bytes().to_vec();
            input.push(b'\r');
            self.update(id, iced_term::BackendCommand::Write(input));
        }
        (started, shown)
    }

    /// As [`Self::spawn_running`], for a shell the user did not ask for: what
    /// is on screen stays, with a TERMINAL tab to find the shell by. Returns
    /// the shell.
    pub fn spawn_behind(&mut self, launch: &Launch<'_>, line: &str) -> Option<u64> {
        self.spawn_behind_in(launch, launch.directory, line, None)
    }

    /// As [`Self::spawn_behind`], for the `line` that continues the session
    /// of `agent`, which was open when gf ended. `beside`: the shell of the
    /// one it was split off.
    pub fn reopen(
        &mut self,
        launch: &Launch<'_>,
        (key, session): (&'static str, String),
        cwd: &Path,
        line: &str,
        beside: Option<u64>,
    ) -> Option<u64> {
        let folder = if cwd.is_dir() { cwd } else { launch.directory };
        let started = self.spawn_behind_in(launch, folder, line, beside);
        self.resumes(started, key, session);
        started
    }

    fn spawn_behind_in(
        &mut self,
        launch: &Launch<'_>,
        folder: &Path,
        line: &str,
        beside: Option<u64>,
    ) -> Option<u64> {
        let place = std::mem::take(&mut self.placement);
        let shown = self.selected;
        // The keyboard stays where it is: the task that moves it is dropped.
        let (started, _) = self.spawn_running_in::<()>(launch, folder, line, beside);
        if let Some(shown) = shown {
            let _ = self.select::<()>(shown);
        }
        self.placement = match place {
            Placement::Hidden if launch.in_tab && started.is_some() => Placement::BackgroundTab,
            place => place,
        };
        started
    }

    /// The shell in which `session` of agent `key` runs, or is about to.
    pub fn shell_of_session(&self, key: &str, session: &str) -> Option<u64> {
        self.sessions
            .iter()
            .find(|s| match &s.agent {
                Some(agent) => agent.provider.key == key && agent.id == session,
                None => s.resumed.as_ref().is_some_and(|r| {
                    r.key == key
                        && r.session == session
                        && (matches!(s.foreground, Foreground::Program(_)) || !r.over())
                }),
            })
            .map(|s| s.id)
    }

    /// The agents' sessions: provider key, session id, whether at work.
    pub fn agent_sessions(&self) -> impl Iterator<Item = (&'static str, &str, bool)> {
        self.sessions.iter().filter_map(|s| {
            let agent = s.agent.as_ref()?;
            let busy = !matches!(
                agent.activity,
                gf_agent::Activity::Waiting | gf_agent::Activity::Ended
            );
            Some((agent.provider.key, agent.id.as_str(), busy))
        })
    }

    /// The agents that are open, as the list has them: those in a shell, and
    /// those told to continue a session that have not said a word yet.
    pub fn open_agents(&self) -> impl Iterator<Item = Open<'_>> {
        let mut group = None;
        self.sessions.iter().filter_map(move |s| {
            let (key, session) = s.open_session()?;
            let beside = group.replace(s.group) == Some(s.group);
            Some(Open {
                key,
                session,
                front: self.selected == Some(s.id),
                beside,
            })
        })
    }

    /// What the agents say they work on: provider key, session id, title.
    pub fn agent_titles(&self) -> impl Iterator<Item = (&'static str, &str, &str)> {
        self.sessions.iter().filter_map(|s| {
            let agent = s.agent.as_ref()?;
            Some((agent.provider.key, agent.id.as_str(), s.agent_title()?))
        })
    }

    /// The size a new shell's widget will have, as one of `panes` that
    /// share the width the shown shell (with its split) has now, less the
    /// list when this shell makes it appear. A shell started at its real
    /// size draws its prompt (and a program run at once) for it, not for
    /// 80 x 50 until the widget is first laid out.
    fn next_layout(&self, launch: &Launch<'_>, panes: usize) -> Option<iced::Size<f32>> {
        let mut size = self.shown()?.term.layout_size()?;
        let shown: Vec<_> = self.panes().map(|s| s.term.layout_size()).collect();
        let dividers = |n: usize| DIVIDER * n.saturating_sub(1) as f32;
        // Every shell keeps the room for its ring, so nothing moves when
        // the keyboard goes to another one.
        let ring = launch.tokens.ring_room();
        let mut width = dividers(shown.len());
        for pane in shown {
            width += pane?.width + 2.0 * ring;
        }
        if !self.list_shown() {
            width -= list::width(launch.tokens, launch.narrow_list);
        }
        #[allow(clippy::cast_precision_loss)]
        let each = (width - dividers(panes)) / panes as f32 - 2.0 * ring;
        size.width = each.max(1.0);
        Some(size)
    }

    /// The shells on screen together: the shown one's split, left to right.
    fn panes(&self) -> impl Iterator<Item = &Session> + '_ {
        let group = self.shown().map(|s| s.group);
        self.sessions.iter().filter(move |s| Some(s.group) == group)
    }

    /// Whether shell `id` is the shown one or beside it in its split.
    fn beside(&self, id: u64) -> bool {
        self.panes().any(|s| s.id == id)
    }

    /// Whether shell `id` is on screen (when this tab is).
    pub fn in_view(&self, id: u64) -> bool {
        self.visible() && self.beside(id)
    }

    /// Whether `id` is the widget of a shell on screen.
    pub fn shows_widget(&self, id: &iced::widget::Id) -> bool {
        self.visible() && self.panes().any(|s| s.term.widget_id() == id)
    }

    /// Gives the keyboard to the shell left (`back`) or right of the shown
    /// one in its split, wrapping around.
    pub fn step_pane<M: 'static>(&mut self, back: bool) -> Task<M> {
        let ids: Vec<u64> = self.panes().map(|s| s.id).collect();
        let len = ids.len();
        let Some(at) = ids
            .iter()
            .position(|&id| Some(id) == self.selected)
            .filter(|_| len > 1)
        else {
            return Task::none();
        };
        let next = if back {
            (at + len - 1) % len
        } else {
            (at + 1) % len
        };
        self.select(ids[next])
    }

    /// A drag of the divider right of shell `id`: the shells either side
    /// trade width, neither narrower than [`MIN_PANE_COLS`].
    pub fn divide(&mut self, id: u64, drag: Drag, t: &Tokens) {
        match drag {
            Drag::Start => {
                let Some(at) = self.sessions.iter().position(|s| s.id == id) else {
                    return;
                };
                let (Some(left), Some(right)) = (self.sessions.get(at), self.sessions.get(at + 1))
                else {
                    return;
                };
                if left.group != right.group {
                    return;
                }
                self.drag = left
                    .term
                    .layout_size()
                    .zip(right.term.layout_size())
                    .map(|(l, r)| PaneDrag {
                        left: left.id,
                        right: right.id,
                        widths: (l.width, r.width),
                        shares: (left.share, right.share),
                    });
            }
            Drag::Moved(dx) => {
                let Some(d) = self.drag.filter(|d| d.left == id) else {
                    return;
                };
                #[allow(clippy::cast_precision_loss)]
                let (left, right) =
                    resized_shares(d.widths, d.shares, dx as f32, t.cols(MIN_PANE_COLS));
                for s in &mut self.sessions {
                    if s.id == d.left {
                        s.share = left;
                    } else if s.id == d.right {
                        s.share = right;
                    }
                }
            }
            Drag::Done => self.drag = None,
            Drag::Reset => {
                self.drag = None;
                let group = self.session(id).map(|s| s.group);
                for s in self.sessions.iter_mut().filter(|s| Some(s.group) == group) {
                    s.share = 1.0;
                }
            }
        }
    }

    /// Shows the shell `id`.
    pub fn select<M: 'static>(&mut self, id: u64) -> Task<M> {
        if !self.owns(id) {
            return Task::none();
        }
        let before: Vec<u64> = self.panes().map(|s| s.id).collect();
        self.selected = Some(id);
        let group = self.shown().map(|s| s.group);
        for s in &mut self.sessions {
            if Some(s.group) == group {
                s.unseen = false;
                // Its grid moved on while hidden (and its copy was let go):
                // take it as it is now, before it is drawn.
                if s.id == id || !before.contains(&s.id) {
                    s.term.refresh();
                }
            } else if before.contains(&s.id) {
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

    /// Whether a shell is not known to be at its prompt: closing them all
    /// may stop something, though [`Self::running`] cannot name it.
    pub fn may_be_running(&self) -> bool {
        self.sessions.iter().any(|s| s.current_job() != Job::Idle)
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
        let group = self.sessions.remove(at).group;
        if self.drag.is_some_and(|d| d.left == id || d.right == id) {
            self.drag = None;
        }
        if self.selected == Some(id) {
            // The shell beside it in its split, else the one below.
            let near = |s: &&Session| s.group == group;
            self.selected = self
                .sessions
                .get(at)
                .filter(near)
                .or_else(|| {
                    at.checked_sub(1)
                        .and_then(|i| self.sessions.get(i))
                        .filter(near)
                })
                .or_else(|| self.sessions.get(at))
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

    /// Closes every shell, hanging up whatever runs in them.
    pub fn close_all(&mut self) {
        while let Some(id) = self.sessions.last().map(|s| s.id) {
            self.close(id);
        }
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

    /// The shell here that an event of `provider` belongs to, for an agent
    /// whose hooks cannot tell (`Provider::shared_server`): the one showing
    /// its session, else, for an event that begins one, the one where the
    /// agent runs in the event's folder and Return was just pressed.
    pub fn claim(
        &self,
        provider: &gf_agent::Provider,
        event: &gf_agent::AgentEvent,
        now: Instant,
    ) -> Option<(Claim, u64)> {
        self.sessions
            .iter()
            .filter_map(|s| Some((s.claim(provider, event, now)?, s.id)))
            .max()
    }

    /// What the agent in shell `id` told its terminal since the last call,
    /// beyond its hooks (see [`Session::take_status`]).
    pub fn take_status(
        &mut self,
        id: u64,
    ) -> Option<(&'static gf_agent::Provider, gf_agent::AgentEvent)> {
        let s = self.sessions.iter_mut().find(|s| s.id == id)?;
        let event = s.take_status(s.term.program_status())?;
        Some((s.reporter()?, event))
    }

    /// The agent in shell `id` whose hooks do not reach gf, what it reports
    /// that it does, and for how long its turn has gone on.
    pub fn reported(
        &self,
        id: u64,
        now: Instant,
    ) -> Option<(
        &'static gf_agent::Provider,
        gf_agent::Activity,
        Option<Duration>,
    )> {
        let s = self.session(id)?;
        let turn = s.reported_turn.map(|began| now.duration_since(began));
        Some((s.reporter()?, s.reported()?, turn))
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
            .find(|p| p.key == program || p.runs_as(&program))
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
        let shown = in_view && self.in_view(id);
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        s.last_sign = now;
        // Not what came after that Return: the next prompt, already begun.
        // A session that goes on (compacted) leaves the prompt as it is.
        let new = s.agent.as_ref().is_none_or(|a| a.id != event.session);
        if event.subagent.is_none()
            && match event.kind {
                gf_agent::EventKind::PromptSubmitted => {
                    matches!(s.draft, Draft::Submitted | Draft::Sent)
                }
                gf_agent::EventKind::SessionStarted => new,
                _ => false,
            }
        {
            // What the user sent right behind gf's message waits in the agent.
            let ours = std::mem::take(&mut s.ours_next);
            if !(ours && s.draft == Draft::Submitted) {
                s.draft = Draft::Empty;
            }
            s.message = Pending::None;
        }
        if event.subagent.is_none()
            && matches!(
                event.kind,
                gf_agent::EventKind::SessionStarted | gf_agent::EventKind::PromptSubmitted
            )
        {
            s.submitted = None;
        }
        // Also one whose program has another name (`node`).
        if let Some(resumed) = s.resumed.as_mut().filter(|r| r.key == provider.key) {
            resumed.ran = true;
        }
        if event.subagent.is_none()
            && let Some(role) = &mut s.role
        {
            if s.foreground == Foreground::Unknown {
                role.heard_blind(provider.key, event, now);
            } else if event.kind != gf_agent::EventKind::SessionEnded {
                role.heard(provider.key, &event.session);
            }
        }
        if event.kind == gf_agent::EventKind::SessionEnded {
            let removed = s
                .agent
                .take_if(|agent| agent.id == event.session && agent.provider == provider);
            if removed.is_some() {
                s.agent_title = None;
                s.done = false;
                s.permission = None;
                // The next agent here may not tell of its session.
                s.stop = None;
                s.let_in = false;
                return true;
            }
            return false;
        }
        // A subagent's events belong to the agent running in the shell, even
        // when they name a session of their own (Copilot nests subagents).
        let same = s.agent.as_ref().is_some_and(|agent| {
            agent.provider == provider && (agent.id == event.session || event.subagent.is_some())
        });
        // What a session leaves behind, or a notice, starts none: it may come
        // after the agent is gone.
        if !same
            && matches!(
                event.kind,
                gf_agent::EventKind::SubagentStopped { .. } | gf_agent::EventKind::InputAsked(_)
            )
        {
            return false;
        }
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
                && !matches!(
                    event.kind,
                    gf_agent::EventKind::PermissionAsked(None) | gf_agent::EventKind::InputAsked(_)
                ))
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
        // The agent says itself when the prompt is gone; until then another
        // tool, or a subagent's, may go on beside it.
        let asked = s
            .agent
            .as_ref()
            .filter(|_| same && goes_beside_a_prompt(&event.kind))
            .and_then(|agent| match &agent.activity {
                gf_agent::Activity::Asking(ask) => Some((ask.clone(), agent.since)),
                _ => None,
            })
            .filter(|_| s.reports_blocked());
        let changed = match &mut s.agent {
            Some(agent) if same => {
                let changed = agent.apply(event, now);
                if let Some((ask, since)) = asked {
                    agent.still_asks(ask, since);
                }
                changed
            }
            // A new session in the same shell (`/clear`, another agent).
            _ => {
                // The title read before an agent's first event is its own;
                // the one of the session before is not.
                if s.agent.is_some() {
                    s.agent_title = None;
                }
                s.agent = Some(gf_agent::Session::new(provider, event, now));
                true
            }
        };
        // One that came late changed nothing.
        let in_turn = s.agent.as_ref().is_some_and(gf_agent::Session::in_turn);
        if event.subagent.is_none() {
            match event.kind {
                gf_agent::EventKind::PromptSubmitted if in_turn => {
                    s.stop = None;
                    // A helper's notice may begin a turn before the Return.
                    s.let_in &= s.message != Pending::None;
                }
                gf_agent::EventKind::SessionStarted if !in_turn => {
                    s.stop = None;
                    s.let_in = false;
                }
                gf_agent::EventKind::TurnEnded { .. } | gf_agent::EventKind::TurnAborted(_)
                    if !in_turn =>
                {
                    s.stop = s.stop.map(|_| Stop::Over);
                }
                _ => {}
            }
        }
        // It reports a new turn before its hook names the session.
        if event.subagent.is_none()
            && matches!(
                event.kind,
                gf_agent::EventKind::SessionStarted | gf_agent::EventKind::PromptSubmitted
            )
            && s.reporter().is_some()
            && let Some(status) = &s.status
            && status.state == ProgramState::Working
            && let Some(task) = status.title.as_deref().and_then(gf_agent::title::reported)
        {
            s.agent_title = Some(task);
        }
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
            gf_agent::EventKind::TurnEnded { .. } | gf_agent::EventKind::TurnAborted(_)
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

    /// The shells on screen are in view: their finished turns have been
    /// seen. Returns whether that changed anything.
    pub fn seen(&mut self) -> bool {
        if !self.visible() {
            return false;
        }
        let group = self.shown().map(|s| s.group);
        let mut changed = false;
        for s in self.sessions.iter_mut().filter(|s| Some(s.group) == group) {
            changed |= std::mem::take(&mut s.done);
            if let Some(command) = &mut s.command {
                changed |= std::mem::take(&mut command.unseen);
            }
        }
        changed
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
    /// `connected`: see [`Session::agent_card`].
    pub fn agent_cards<'a>(
        &'a self,
        connected: &'a [&str],
    ) -> impl Iterator<Item = crate::features::worktrees::AgentCard> + 'a {
        self.sessions.iter().filter_map(|s| s.agent_card(connected))
    }

    /// Whether an agent in one of this tab's shells waits for the user to
    /// allow a tool.
    pub fn asking(&self) -> bool {
        self.sessions.iter().any(Session::asking)
    }

    /// Starts a new turn for the agent in shell `id` (it got a prompt):
    /// what it changed so far is forgotten. Returns the snapshot to take.
    pub fn begin_turn(&mut self, id: u64) -> Option<TurnSnap> {
        let s = self.sessions.iter_mut().find(|s| s.id == id)?;
        s.agent.as_ref()?;
        let folder = s.agent_folder();
        s.turn = Turn {
            id: s.turn.id + 1,
            folder: Some(folder.clone()),
            ..Turn::default()
        };
        Some(TurnSnap {
            shell: id,
            turn: s.turn.id,
            end: 0,
            folder,
        })
    }

    /// The snapshot to take now that the turn of the agent in shell `id`
    /// ended; `None` when no turn began in gf's sight.
    pub fn end_turn(&mut self, id: u64) -> Option<TurnSnap> {
        let s = self.sessions.iter_mut().find(|s| s.id == id)?;
        let folder = s.turn.folder.clone()?;
        s.turn.end = None;
        s.turn.files = None;
        s.turn.ends += 1;
        Some(TurnSnap {
            shell: id,
            turn: s.turn.id,
            end: s.turn.ends,
            folder,
        })
    }

    /// Keeps the tree a snapshot `snap` came back with, and of a prompt the
    /// last commit then (`head`). Returns whether it was kept: not when a
    /// newer turn or end began since.
    pub fn turn_snapshot(
        &mut self,
        snap: &TurnSnap,
        tree: Option<gf_core::model::Oid>,
        head: Option<gf_core::model::Oid>,
    ) -> bool {
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == snap.shell) else {
            return false;
        };
        if s.turn.id != snap.turn {
            return false;
        }
        match snap.end {
            0 => (s.turn.start, s.turn.head) = (tree, head),
            n if n == s.turn.ends => s.turn.end = tree,
            _ => return false,
        }
        true
    }

    /// What the last turn of the agent in shell `id` changed, once both its
    /// snapshots are in and differ.
    pub fn turn_changes(&self, id: u64) -> Option<(gf_core::model::Oid, gf_core::model::Oid)> {
        self.session(id)?.turn.changes()
    }

    /// Where the last turn of the agent in shell `id` began, once that
    /// snapshot is in.
    pub fn turn_start(&self, id: u64) -> Option<TurnStart> {
        let turn = &self.session(id)?.turn;
        Some(TurnStart {
            folder: turn.folder.clone()?,
            tree: turn.start.clone()?,
            head: turn.head.clone(),
        })
    }

    /// `files` files differ between the trees `turn` of shell `id`. Returns
    /// whether that is still its last turn.
    pub fn turn_files(
        &mut self,
        id: u64,
        turn: &(gf_core::model::Oid, gf_core::model::Oid),
        files: usize,
    ) -> bool {
        let shell = self.sessions.iter_mut().find(|s| s.id == id);
        let Some(s) = shell.filter(|s| s.turn.changes().as_ref() == Some(turn)) else {
            return false;
        };
        s.turn.files = Some(files);
        true
    }

    /// The session of the agent in shell `id` and how many prompts it took
    /// in; `None` without one.
    pub fn agent_prompts(&self, id: u64) -> Option<(String, u64)> {
        self.session(id)
            .and_then(Session::agent)
            .map(|a| (a.id.clone(), a.prompts()))
    }

    /// How long ago the turn of the agent in shell `id` began.
    pub fn agent_turn_age(&self, id: u64, now: Instant) -> Option<Duration> {
        let began = self.session(id).and_then(Session::agent)?.prompted()?;
        Some(now.duration_since(began))
    }

    /// What the agent in shell `id` is doing; `None` without one.
    pub fn agent_activity(&self, id: u64) -> Option<gf_agent::Activity> {
        self.session(id)
            .and_then(Session::agent)
            .map(|a| a.activity.clone())
    }

    /// Whether the agent in shell `id` waits for the user to allow a tool.
    pub fn agent_asking(&self, id: u64) -> bool {
        self.session(id).is_some_and(Session::asking)
    }

    /// Whether shell `id` watches its agent's log for a turned-down prompt.
    // Only the Unix UI tests replay Copilot in a shell.
    #[cfg(all(test, unix))]
    pub(crate) fn watching_permission(&self, id: u64) -> bool {
        self.session(id)
            .and_then(|s| s.permission.as_ref())
            .is_some_and(|p| p.stop.is_some())
    }

    /// Whether the agent in shell `id` is at rest with an empty input, so
    /// that gf can type a message there.
    pub fn takes_message(&self, id: u64) -> bool {
        !self.composes_in(id) && self.session(id).is_some_and(Session::takes_message)
    }

    /// Whether the user has begun to write to the agent in shell `id`.
    pub fn has_draft(&self, id: u64) -> bool {
        // Keys that write nothing (`⇧⇥`) count as text too: the screen tells.
        let wrote = |s: &Session| {
            let line = s.term.cursor_line();
            let shown = s.keyed.is_none_or(|at| at.elapsed() >= KEY_SHOWS);
            s.draft == Draft::Text && !(shown && line.is_some_and(|line| is_empty_prompt(&line)))
        };
        self.composes_in(id) || self.session(id).is_some_and(wrote)
    }

    /// Whether the user has written to the agent in shell `id` and it has not
    /// taken that in: a prompt sent to one at work waits in the agent.
    pub fn user_writes(&self, id: u64) -> bool {
        self.has_draft(id)
            || self
                .session(id)
                .is_some_and(|s| s.draft == Draft::Submitted)
    }

    /// Whether gf typed a message into shell `id` that its agent has not
    /// taken in yet.
    pub fn gets_message(&self, id: u64) -> bool {
        self.session(id).is_some_and(|s| {
            // An agent without hooks never says so.
            let lately = |at: Instant| at.elapsed() < SUBMIT_WINDOW;
            s.message != Pending::None
                || (s.draft == Draft::Sent && s.submitted.is_some_and(lately))
        })
    }

    /// Whether the agent in shell `id` says that it waits for the user, also
    /// between its turns.
    pub fn blocked(&self, id: u64) -> bool {
        self.session(id)
            .is_some_and(|s| s.asking() || s.reports_blocked() || s.shows_list())
    }

    /// Whether the agent in shell `id` is on a turn that gf sent the key to
    /// stop, as far as gf was told.
    pub fn stopping(&self, id: u64) -> bool {
        self.session(id)
            .is_some_and(|s| s.stop.is_some_and(Stop::unheard))
    }

    /// Whether the main agent in shell `id` is on a turn.
    pub fn in_turn(&self, id: u64) -> bool {
        let agent = self.session(id).and_then(Session::agent);
        agent.is_some_and(gf_agent::Session::in_turn)
    }

    /// Whether the agent in shell `id` is at its prompt while what it runs in
    /// the background goes on.
    pub fn only_helpers_work(&self, id: u64) -> bool {
        let agent = self.session(id).and_then(Session::agent);
        agent.is_some_and(gf_agent::Session::only_helpers_work)
    }

    /// Whether the next message to the agent in shell `id` waits for that.
    pub fn waits_for_helpers(&self, id: u64) -> bool {
        self.only_helpers_work(id) && self.session(id).is_some_and(|s| !s.let_in)
    }

    /// Has the next message to the agent in shell `id` not wait for what that
    /// one runs in the background.
    pub fn let_in(&mut self, id: u64) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            s.let_in = true;
        }
    }

    /// Stops the turn of the agent in shell `id`. Not while it asks the user
    /// something, which the key would answer, nor twice at once
    /// ([`gf_agent::Provider::stop_key`]).
    pub fn stop_turn(&mut self, id: u64) {
        let Some(agent) = self.session(id).and_then(Session::agent) else {
            return;
        };
        let key = agent.provider.stop_key().to_vec();
        self.update(id, iced_term::BackendCommand::Write(key));
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            // Not the user's typing ([`Draft`]).
            s.draft = Draft::Empty;
            s.stop = Some(if s.stop.is_some_and(Stop::unheard) {
                Stop::Again
            } else {
                Stop::Sent
            });
            // Its turn may end by itself with helpers at work.
            s.let_in = true;
            s.last_sign = Instant::now();
        }
    }

    /// The same for a shell that is closed next.
    pub fn stop_for_good(&mut self, id: u64) {
        if let Some(agent) = self.session(id).and_then(Session::agent) {
            let key = agent.provider.end_key().to_vec();
            self.update(id, iced_term::BackendCommand::Write(key));
        }
    }

    /// Whether the input method holds text for shell `id`: it is not in the
    /// shell yet.
    fn composes_in(&self, id: u64) -> bool {
        self.composing && self.id() == Some(id)
    }

    /// Types a message into shell `id` for its agent, without Return: an
    /// agent takes both at once for pasted text and leaves it in its input.
    /// Only where [`Self::takes_message`].
    pub fn type_message(&mut self, id: u64, mut text: String) {
        let Some(s) = self.session(id) else {
            return;
        };
        if !s.term.takes_paste() {
            // Each line would go by itself.
            text = text.replace('\n', " ");
        }
        self.update(id, iced_term::BackendCommand::Paste(text));
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            // Not the user's typing ([`Draft`]).
            s.draft = Draft::Empty;
            s.message = Pending::Typed;
        }
    }

    /// The next shell is started for an agent with this role.
    pub fn give_role(&mut self, role: Role) {
        self.next_role = Some(role);
    }

    /// The role of the agent in shell `id` that goes with its `session`.
    pub fn role_of(&self, id: u64, agent: &str, session: &str) -> Option<gf_agent::role::Assigned> {
        let role = self.session(id)?.role.as_ref()?;
        role.of_session(agent, session)
    }

    /// The shells whose role gf has still to type: the shell, what to type,
    /// since when, and whether the user was told that it waits.
    pub fn unsent_roles(&self) -> impl Iterator<Item = (u64, &str, Instant, bool)> {
        self.sessions.iter().filter_map(|s| {
            let unsent = s.role.as_ref()?.unsent()?;
            Some((s.id, unsent.text.as_str(), unsent.since, unsent.told))
        })
    }

    /// The role of shell `id` waits and the user was told, or it was typed
    /// (`sent`).
    pub fn role_waited(&mut self, id: u64, sent: bool) {
        let role = self.sessions.iter_mut().find(|s| s.id == id);
        if let Some(role) = role.and_then(|s| s.role.as_mut()) {
            if sent {
                role.sent();
            } else {
                role.tell();
            }
        }
    }

    /// Takes away the role of shell `id` when another agent than its own is
    /// there, and returns its name: that one must not be told it.
    pub fn drop_foreign_role(&mut self, id: u64) -> Option<String> {
        let s = self.sessions.iter_mut().find(|s| s.id == id)?;
        let hooked = s.agent.as_ref().map(|a| a.provider);
        let agent = hooked.or_else(|| s.agent_program())?;
        let role = s.role.take_if(|r| !r.is_for(agent.key))?;
        Some(role.name().to_owned())
    }

    /// Takes away the roles that were not typed before their agent ended,
    /// and returns their names.
    pub fn roles_missed(&mut self) -> Vec<String> {
        let missed = self.sessions.iter_mut().filter_map(|s| {
            let role = s.role.take_if(|r| r.missed())?;
            Some(role.name().to_owned())
        });
        missed.collect()
    }

    /// Whether a message typed into shell `id` still waits for its Return.
    pub fn holds_message(&self, id: u64) -> bool {
        self.session(id)
            .is_some_and(|s| s.message == Pending::Typed)
    }

    /// The Return after [`Self::type_message`]. Returns whether to call this
    /// again in a while: Return would now answer something else, or it is to
    /// be seen whether the agent took it. One that is still starting may
    /// not, and its message would stay in its input.
    #[must_use]
    pub fn submit_message(&mut self, id: u64) -> bool {
        let composing = self.composes_in(id);
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        let returns = match s.message {
            Pending::None => return false,
            Pending::Typed => 0,
            Pending::Returned(n) => n,
        };
        // The user has begun to type behind it: it goes with their Return.
        let theirs = composing || matches!(s.draft, Draft::Submitted | Draft::Text);
        let there = s
            .term
            .cursor_line()
            .is_some_and(|line| ends_message(&line.before));
        // Codex shows its input, and only then asks whether to trust the
        // folder: Return would say yes for the user. Until its hooks speak,
        // only the screen tells.
        let ready = s.at_prompt() && (there || s.agent.is_some());
        if returns == 0 && !theirs && s.runs_agent() && !ready {
            return true;
        }
        let due = returns == 0 || (returns < MESSAGE_RETURNS && there);
        if theirs || !due || !s.at_prompt() {
            s.message = Pending::None;
            return false;
        }
        s.message = Pending::Returned(returns + 1);
        self.update(id, iced_term::BackendCommand::Write(b"\r".to_vec()));
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            s.draft = Draft::Sent;
            s.ours_next = true;
        }
        true
    }

    /// The shells with an agent whose session is known: the shell, the
    /// agent, and the folder it works in.
    pub fn agents(&self) -> impl Iterator<Item = (u64, &gf_agent::Session, PathBuf)> {
        self.sessions
            .iter()
            .filter_map(|s| Some((s.id, s.agent.as_ref()?, s.agent_folder())))
    }

    /// The shells with an agent, named or not, and the folder each works in.
    pub fn agent_folders(&self) -> impl Iterator<Item = (u64, PathBuf)> {
        self.sessions
            .iter()
            .filter(|s| s.agent.is_some() || s.agent_program().is_some())
            .map(|s| (s.id, s.agent_folder()))
    }

    /// Takes whether `folder`, where the agent of shell `id` works, went with
    /// its worktree.
    pub fn set_folder_gone(&mut self, id: u64, folder: PathBuf, gone: bool) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            s.gone_folder = gone.then_some(folder);
        }
    }

    /// The shells whose agent works in a removed worktree and has nothing left to do:
    /// it rests at its prompt, with nothing of the user's typed into it.
    pub fn done_in_gone_folder(&self) -> impl Iterator<Item = u64> {
        self.sessions
            .iter()
            .filter(|s| s.gone_folder.as_ref() == Some(&s.agent_folder()))
            .filter(|s| s.at_prompt() && !self.has_draft(s.id))
            .map(|s| s.id)
    }

    /// The shells with an agent that has not named its session yet: the
    /// shell, the agent's kind, and the folder it works in.
    pub fn fresh_agents(
        &self,
    ) -> impl Iterator<Item = (u64, &'static gf_agent::Provider, PathBuf)> {
        self.sessions
            .iter()
            .filter(|s| s.agent.is_none())
            .filter_map(|s| Some((s.id, s.agent_program()?, s.agent_folder())))
    }

    /// Takes what the list shows of the agents from their cards: the numbers
    /// in their names, and the state of those without a hook event yet.
    pub fn take_cards(&mut self, cards: &[crate::features::worktrees::AgentCard]) {
        for s in &mut self.sessions {
            let card = cards.iter().find(|c| c.shell == s.id);
            let number = card.and_then(|c| c.number());
            if s.agent_number.as_deref() != number {
                s.agent_number = number.map(str::to_owned);
            }
            s.quiet_state = card.filter(|_| s.agent.is_none()).map(|c| c.state);
        }
    }

    /// Whether the shell `id` is one of this tab's.
    pub fn owns(&self, id: u64) -> bool {
        self.sessions.iter().any(|s| s.id == id)
    }

    /// Whether an agent in one of this tab's shells is working, or was
    /// stopped without a word since (so its turn may need ending:
    /// [`State::end_quiet_turns`]).
    pub fn agents_working(&self) -> bool {
        self.sessions.iter().any(|s| {
            s.agent.as_ref().is_some_and(|a| {
                a.activity == gf_agent::Activity::Working || s.stop.is_some_and(Stop::unheard)
            })
        })
    }

    /// Ends the turns of working agents quiet for [`AGENT_QUIET`]: the user
    /// stopped them. A later event of the same turn makes them work again.
    /// Returns whether a shell changed.
    pub fn end_quiet_turns(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            let quiet = now.duration_since(s.last_sign);
            // It says that it works: silence means nothing.
            if s.reporter().is_some()
                && s.status.as_ref().is_some_and(|status| {
                    matches!(
                        status.state,
                        ProgramState::Working | ProgramState::Blocked(_)
                    )
                })
            {
                continue;
            }
            if let Some(agent) = &mut s.agent {
                // It counts as waiting since it was quiet after the first key.
                if s.stop == Some(Stop::Again)
                    && agent.provider.may_stop_untold()
                    && !matches!(agent.activity, gf_agent::Activity::Asking(_))
                    && quiet >= AGENT_QUIET
                {
                    agent.interrupted(now);
                    s.stop = Some(Stop::Over);
                    changed = true;
                    continue;
                }
                // One that tells of it may be silent at work: Claude Code is
                // for seconds, without its animations.
                let unheard = s.stop.is_some() && !agent.provider.tells_of_stop();
                let limit = if unheard {
                    STOPPED_QUIET
                } else if agent.running_subagents() > 0 {
                    AGENT_QUIET_SUBAGENTS
                } else {
                    AGENT_QUIET
                };
                // The key may meet a question and turn it down: then it waits.
                let waits = unheard
                    && s.stop.is_some_and(Stop::unheard)
                    && agent.activity == gf_agent::Activity::Waiting;
                if quiet >= limit && (agent.interrupted(now) || waits) {
                    changed = true;
                    if unheard {
                        s.stop = Some(Stop::Over);
                    }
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
                s.find.leave();
                TerminalView::focus(s.term.widget_id().clone())
            })
    }

    /// The shown shell's id.
    pub fn id(&self) -> Option<u64> {
        self.selected
    }

    /// The shown shell with the rest of its split, left to right, each with
    /// its scroll position on the right once it has history. In a split
    /// the shell with the keyboard is outlined: in the accent while the
    /// panel has the keys (`focused`), dimly otherwise. A press on a shell
    /// gives it the keyboard; a right-click asks for its menu.
    pub fn view<'a, M: Clone + 'static>(
        &'a self,
        interactive: bool,
        focused: bool,
        t: &'a Tokens,
        on_event: fn(Event) -> M,
        on_card: fn(Message) -> M,
    ) -> Option<Element<'a, M>> {
        self.shown()?;
        let count = self.panes().count();
        let mut panes = iced::widget::Row::new();
        let mut left: Option<u64> = None;
        for s in self.panes() {
            if let Some(left) = left {
                let divide = move |drag| on_card(Message::Divide(left, drag));
                #[allow(clippy::cast_possible_truncation)]
                let divider = crate::widgets::splitter::Splitter::new(
                    move |dx: f32| divide(Drag::Moved(dx.round() as i32)),
                    t.border,
                    t.accent(),
                )
                .on_press(divide(Drag::Start))
                .on_release(divide(Drag::Done))
                .on_reset(divide(Drag::Reset));
                panes = panes.push(divider);
            }
            left = Some(s.id);
            let term: Element<'a, Event> = input::view(&s.term, interactive, s.find.open);
            let bar = scrollbar::view(s.id, s.term.scroll_position(), t.dim);
            // While the find bar has the keyboard: a press in the shell
            // gives it to the shell, one on the scrollbar leaves it there
            // (the text field lets go of it on any press outside).
            let typing = self.selected == Some(s.id) && s.find.typing();
            let find = |m| typing.then(|| on_card(Message::Find(s.id, m)));
            let term = crate::widgets::press::on_press_first(
                term.map(on_event),
                find(find::Message::Leave),
            );
            let bar = crate::widgets::press::on_press_first(
                bar.map(on_event),
                find(find::Message::Focus),
            );
            // Keyed: a shell keeps its widget state wherever it is drawn.
            let shell: Element<'a, M> = iced::widget::row![term, bar].into();
            let shell = iced::widget::keyed_column([(s.id, shell)]);
            let shell =
                iced::widget::mouse_area(shell).on_right_press(on_card(Message::Menu(s.id)));
            let shell = crate::widgets::press::on_press_first(
                shell,
                (self.selected != Some(s.id)).then(|| on_card(Message::Select(s.id))),
            );
            // The find bar lies over the shell, which keeps its size. The
            // stack stays without one, and with it the shell's widget state.
            let shell = iced::widget::stack![shell, find::view(s, t).map(|bar| bar.map(on_card))];
            let ring = Ring::of(count, self.selected == Some(s.id), focused);
            panes = panes.push(
                iced::widget::container(shell)
                    .padding(t.ring_room())
                    .style(crate::theme::style::focus_ring(t, ring.color(t)))
                    .width(iced::Length::FillPortion(portion(s.share)))
                    .height(iced::Length::Fill),
            );
        }
        Some(panes.into())
    }

    /// The list of shells, newest last, while there are several; `narrow`:
    /// only each shell's mark.
    pub fn list<'a>(&'a self, t: &'a Tokens, narrow: bool) -> Option<Element<'a, Message>> {
        self.list_shown()
            .then(|| list::view(t, &self.sessions, self.selected, narrow))
    }

    /// The panel header's buttons (narrow or widen the list while there is
    /// one; redraw, split and close the shown shell; another shell).
    pub fn actions<'a>(&'a self, t: &'a Tokens, narrow: bool) -> Element<'a, Message> {
        let list = self.list_shown().then_some(narrow);
        list::actions(t, self.selected, self.tab_selected(), list)
    }

    /// The panel title: with one shell, what it runs (`TERMINAL · zsh`),
    /// and what its agent does (`TERMINAL · Claude · Edit src/x.rs`).
    pub fn title(&self) -> String {
        match self.lone() {
            Some(s) => match s.agent() {
                Some(agent) => {
                    let title = s.agent_title().map_or_else(String::new, |title| {
                        format!("{} · ", crate::widgets::format::truncate_columns(title, 40))
                    });
                    format!("TERMINAL · {} · {title}{}", s.name(), agent.status())
                }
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

    #[cfg(test)]
    fn ids(&self) -> Vec<u64> {
        self.sessions.iter().map(|s| s.id).collect()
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

    /// Paces each shell's output to what is on screen: the shells shown in
    /// the tab in front to the frame, the others to [`pace::HIDDEN`].
    pub fn pace(&self, in_front: bool) {
        let drawn = in_front && self.visible();
        let group = self.shown().map(|s| s.group);
        for s in &self.sessions {
            let shown = drawn && Some(s.group) == group;
            s.pace.set(if shown { pace::SHOWN } else { pace::HIDDEN });
        }
    }

    pub fn needs_paint(&self) -> bool {
        let now = Instant::now();
        self.visible() && self.panes().any(|s| s.dirty || s.find.due(now))
    }

    /// The widget size the shown shell's grid was last fitted to (tests).
    #[cfg(test)]
    pub fn layout_size(&self) -> Option<iced::Size<f32>> {
        self.shown()?.term.layout_size()
    }

    /// Takes the shown shell's grid for drawing now (tests).
    #[cfg(all(test, unix))]
    fn paint_now(&mut self) {
        let selected = self.selected;
        for s in self.sessions.iter_mut().filter(|s| Some(s.id) == selected) {
            s.dirty = true;
        }
        self.paint();
    }

    /// Takes the grid of each shell on screen that printed since it was
    /// last drawn.
    pub fn paint(&mut self) {
        let group = self.shown().map(|s| s.group);
        for s in self.sessions.iter_mut().filter(|s| Some(s.group) == group) {
            if std::mem::take(&mut s.dirty) {
                s.term.handle(Command::ProxyToBackend(
                    iced_term::BackendCommand::ProcessAlacrittyEvent(
                        iced_term::AlacrittyEvent::Wakeup,
                    ),
                ));
            }
            s.recount(Instant::now());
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
            changed |= s.look();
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
        let shown = self.beside(id);
        let session = self.sessions.iter_mut().find(|s| s.id == id)?;
        if matches!(cmd, BackendCommand::Write(_) | BackendCommand::Paste(_)) {
            session.keyed = Some(Instant::now());
        }
        match &cmd {
            BackendCommand::Write(input) => {
                session.draft = session.draft.typed(input, session.asking());
                // Where gf cannot tell that a program is gone (Windows), its
                // progress goes with Return and Ctrl+C: one that is still
                // there tells it again.
                if session.foreground == Foreground::Unknown
                    && input.iter().any(|b| matches!(b, b'\r' | 0x03))
                {
                    session.term.clear_progress();
                }
            }
            BackendCommand::Paste(_) => session.draft = Draft::Text,
            _ => {}
        }
        match &cmd {
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Wakeup) => {
                session.find.stale = true;
                if shown {
                    session.dirty = true;
                } else {
                    session.unseen = true;
                }
                let now = Instant::now();
                session.last_output = Some(now);
                session.last_sign = now;
                session.look();
                session.read_cwd();
                return None;
            }
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Title(title)) => {
                // Titles come before the `Wakeup` of the same output, so
                // who holds the shell may have changed.
                session.look();
                session.set_title(title);
                return None;
            }
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::ResetTitle) => {
                session.title = None;
                return None;
            }
            BackendCommand::ProcessAlacrittyEvent(
                AlacrittyEvent::Exit
                | AlacrittyEvent::PtyWrite(_)
                | AlacrittyEvent::ColorRequest(..),
            ) => {}
            BackendCommand::ProcessAlacrittyEvent(_) => return None,
            // Only route terminal input and output; gf owns external navigation.
            BackendCommand::ProcessLink(_, _) => return None,
            BackendCommand::Write(input) if input.iter().any(|b| matches!(b, b'\r' | b'\n')) => {
                session.submitted = Some(Instant::now());
            }
            // Runs the line in a shell without bracketed paste.
            BackendCommand::Paste(text) if text.contains(['\r', '\n']) => {
                session.submitted = Some(Instant::now());
            }
            _ => {}
        }

        // Anything but scrolling may change the text or the selection.
        if !matches!(cmd, BackendCommand::Scroll(_) | BackendCommand::Wheel(..)) {
            session.find.stale = true;
        }
        if session.term.handle(Command::ProxyToBackend(cmd)) != Action::Shutdown {
            if !shown {
                session.term.release_snapshot();
            }
            return None;
        }
        Some(self.close(id))
    }

    /// Shell `id` shows `session` of agent `key`, as after its first event
    /// (tests).
    #[cfg(all(test, unix))]
    pub fn show_session(&mut self, id: u64, key: &str, session: &str) {
        let provider = gf_agent::provider::find(key).expect("provider");
        let event = gf_agent::AgentEvent {
            session: session.to_owned(),
            subagent: None,
            cwd: None,
            kind: gf_agent::EventKind::SessionStarted,
            prompt: None,
            messages: None,
            call: None,
            same_program: None,
            background: Vec::new(),
            sent: None,
        };
        self.agent_event(id, provider, &event, true, Instant::now());
    }

    /// Takes the events of shell `id` off it for good, as the app's
    /// subscription would: a shell whose events nobody takes stops once they
    /// have piled up (tests).
    #[cfg(all(test, unix))]
    pub fn drain(&self, id: u64) {
        let events = self.session(id).expect("shell").term.event_source();
        std::thread::spawn(move || {
            pollster::block_on(async { while events.recv().await.is_some() {} })
        });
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

    /// How far shell `id` is scrolled up (tests).
    #[cfg(all(test, target_os = "macos"))]
    pub fn scroll_offset(&self, id: u64) -> usize {
        self.session(id)
            .map_or(0, |s| s.term.scroll_position().offset)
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

    /// Whether shell `id` runs a program that takes mouse clicks itself
    /// (its right-click is the program's, not gf's menu).
    pub fn mouse_reporting(&self, id: u64) -> bool {
        self.session(id).is_some_and(|s| s.term.mouse_reporting())
    }

    /// Keeps `lines` of scrollback in each open shell from now on.
    pub fn set_scrollback(&mut self, lines: usize) {
        let group = self.shown().map(|s| s.group);
        for s in &mut self.sessions {
            s.term.set_scrollback(lines);
            if Some(s.group) != group {
                s.term.release_snapshot();
            }
        }
    }

    pub fn restyle(&mut self, t: &Tokens, previous: &Tokens) {
        let group = self.shown().map(|s| s.group);
        for s in &mut self.sessions {
            s.term.handle(Command::ChangeTheme(Box::new(palette(t))));
            if t.font_size != previous.font_size {
                s.term.handle(Command::ChangeFont(font(t)));
            }
            s.mark_matches(t);
            if Some(s.group) != group {
                s.term.release_snapshot();
            }
        }
    }
}

/// A share of a split's width as `FillPortion` takes it.
fn portion(share: f32) -> u16 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let portion = (share * 1000.0).round().clamp(1.0, f32::from(u16::MAX)) as u16;
    portion
}

/// The shares of two shells either side of a divider dragged `dx` pixels
/// from where it was, when they were `widths` wide with `shares`: the
/// divider follows the pointer, and neither gets narrower than `min`
/// (when both can be that wide).
fn resized_shares(widths: (f32, f32), shares: (f32, f32), dx: f32, min: f32) -> (f32, f32) {
    let total = widths.0 + widths.1;
    let share = shares.0 + shares.1;
    if total <= 0.0 {
        return shares;
    }
    let min = min.min(total / 2.0);
    let left = (widths.0 + dx).clamp(min, total - min);
    let left = share * left / total;
    (left, share - left)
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
    // The white of a light theme is its background. A program that fills
    // with white (a status bar) has to show, and text in it is darkened as
    // it is drawn (`iced_term`'s `contrast`).
    let (white, bright_white) = if t.dark {
        (a.white, a.white)
    } else {
        (t.border, t.surface)
    };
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
        white: hex(white),
        bright_white: hex(bright_white),
        dim_white: hex(white),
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
            shell_files: None,
            narrow_list: false,
            in_tab: false,
        }
    }

    #[test]
    fn a_terminal_opens_where_every_tab_keeps_it_and_follows_a_move() {
        let mut state = State::default();
        state.show(true);
        assert!(state.tab_selected());
        state.show(false);
        assert!(state.in_panel());

        // Shown: it moves along.
        state.set_mode(true);
        assert!(state.tab_selected());
        state.set_mode(false);
        assert!(state.in_panel());

        // Behind the TERMINAL tab: put away when the panel is chosen.
        state.show(true);
        state.leave_tab();
        state.set_mode(true);
        assert!(state.has_tab() && !state.visible());
        state.set_mode(false);
        assert!(!state.has_tab() && !state.visible());

        // Put away: stays so.
        state.set_mode(true);
        assert!(!state.visible());

        // Only a shown terminal moves itself, and says where it went.
        assert_eq!(state.move_placement(), None);
        state.show(false);
        assert_eq!(state.move_placement(), Some(true));
        assert_eq!(state.move_placement(), Some(false));
    }

    fn three_shells() -> (State, Vec<u64>) {
        let tokens = crate::theme::preset("dark");
        // A folder that outlives the shells: a split starts in it, and
        // Windows refuses to start a shell in a folder that is gone.
        let dir = std::env::temp_dir();
        let mut state = State::default();
        let _ = state.open::<()>(&launch(&dir, &tokens));
        let _ = state.spawn::<()>(&launch(&dir, &tokens));
        let _ = state.spawn::<()>(&launch(&dir, &tokens));
        let ids = state.sessions.iter().map(|s| s.id).collect();
        (state, ids)
    }

    /// The list's tree marks, one per line (`-` for a shell alone).
    fn trees(state: &State) -> String {
        (0..state.sessions.len())
            .map(|i| list::tree(&state.sessions, i).unwrap_or("-"))
            .collect()
    }

    fn pane_ids(state: &State) -> Vec<u64> {
        state.panes().map(|s| s.id).collect()
    }

    #[test]
    fn a_split_starts_beside_its_shell_and_the_list_keeps_the_group_together() {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let (mut state, ids) = three_shells();
        // Split the first shell: the new one goes right after it.
        let _ = state.split::<()>(ids[0], &launch(dir.path(), &tokens));
        let new = state.id().expect("shown");
        assert_eq!(state.ids(), [ids[0], new, ids[1], ids[2]]);
        assert_eq!(pane_ids(&state), [ids[0], new], "the two side by side");
        assert_eq!(trees(&state), "┌└--");
        assert!(state.in_view(ids[0]) && !state.in_view(ids[1]));
        // Again from the first: in the middle of its group.
        let _ = state.split::<()>(ids[0], &launch(dir.path(), &tokens));
        let third = state.id().expect("shown");
        assert_eq!(pane_ids(&state), [ids[0], third, new]);
        assert_eq!(trees(&state), "┌├└--");
        // ⌘⇧↓ walks the list into the next group, which shows alone.
        let _ = state.cycle::<()>(false);
        assert_eq!(state.id(), Some(new));
        let _ = state.cycle::<()>(false);
        assert_eq!(pane_ids(&state), [ids[1]]);
    }

    // Only macOS and Linux tell a shell's folder.
    #[cfg(unix)]
    #[test]
    fn a_split_starts_in_its_shells_folder_or_the_tabs_when_that_is_gone() {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).expect("sub");
        let mut state = State::default();
        let _ = state.open::<()>(&launch(dir.path(), &tokens));
        let first = state.id().expect("shell");
        let folder_of = |state: &State, id| {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if let Some(cwd) = state.session(id).and_then(|s| s.term.cwd()) {
                    return cwd.canonicalize().expect("cwd");
                }
                assert!(Instant::now() < deadline, "no folder");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // As if the shell had `cd sub`.
        state.sessions[0].cwd = Some(sub.clone());
        let _ = state.split::<()>(first, &launch(dir.path(), &tokens));
        let second = state.id().expect("split");
        assert_eq!(folder_of(&state, second), sub.canonicalize().expect("sub"));
        assert_eq!(
            state.session(second).expect("split").root,
            dir.path(),
            "it belongs to the tab's worktree all the same"
        );
        std::fs::remove_dir(&sub).expect("rm");
        let _ = state.split::<()>(first, &launch(dir.path(), &tokens));
        let third = state.id().expect("split");
        assert_eq!(
            folder_of(&state, third),
            dir.path().canonicalize().expect("dir")
        );
    }

    #[test]
    fn pane_keys_move_within_the_split_and_wrap() {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let (mut state, ids) = three_shells();
        let _ = state.split::<()>(ids[2], &launch(dir.path(), &tokens));
        let new = state.id().expect("shown");
        let _ = state.step_pane::<()>(true);
        assert_eq!(state.id(), Some(ids[2]));
        let _ = state.step_pane::<()>(true);
        assert_eq!(state.id(), Some(new), "wraps around");
        let _ = state.select::<()>(ids[0]);
        let _ = state.step_pane::<()>(false);
        assert_eq!(state.id(), Some(ids[0]), "a shell alone stays");
    }

    #[test]
    fn closing_a_shell_of_a_split_shows_the_one_beside_it() {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let (mut state, ids) = three_shells();
        let _ = state.split::<()>(ids[0], &launch(dir.path(), &tokens));
        let new = state.id().expect("shown");
        // The last of its group: the one left of it, not the next group.
        assert!(state.close(new));
        assert_eq!(state.id(), Some(ids[0]));
        assert_eq!(trees(&state), "---", "a split of one is no split");
        let _ = state.split::<()>(ids[0], &launch(dir.path(), &tokens));
        let new = state.id().expect("shown");
        let _ = state.select::<()>(ids[0]);
        assert!(state.close(ids[0]));
        assert_eq!(state.id(), Some(new), "the one right of it");
    }

    #[test]
    fn shells_of_a_split_are_all_drawn_and_paced_and_the_rest_let_go() {
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let (mut state, ids) = three_shells();
        let _ = state.split::<()>(ids[0], &launch(dir.path(), &tokens));
        let new = state.id().expect("shown");
        let screen = |state: &State, id| {
            state
                .session(id)
                .expect("shell")
                .term
                .scroll_position()
                .screen
        };
        assert!(screen(&state, ids[0]) > 1, "beside the shown one: drawn");
        assert!(screen(&state, new) > 1);
        assert_eq!(screen(&state, ids[2]), 1, "the group left: let go");
        // Output from the other shell of the split is drawn, not marked.
        state.update(ids[0], event(AlacrittyEvent::Wakeup));
        assert!(!state.session(ids[0]).expect("shell").unseen);
        assert!(state.needs_paint());
        state.paint();
        assert!(!state.needs_paint());
        state.pace(true);
        let paces: Vec<Duration> = state.sessions.iter().map(|s| s.pace.get()).collect();
        assert_eq!(
            paces,
            [pace::SHOWN, pace::SHOWN, pace::HIDDEN, pace::HIDDEN]
        );
    }

    #[test]
    fn the_narrow_list_takes_less_and_names_a_shell_on_hover() {
        let t = crate::theme::preset("dark");
        assert!(list::width(&t, true) < list::width(&t, false));
        assert_eq!(list::narrow_hint("zsh", "zsh".into()), "zsh");
        assert_eq!(
            list::narrow_hint("Claude", "Claude Code · working".into()),
            "Claude · Claude Code · working"
        );
    }

    #[test]
    fn only_a_split_outlines_the_shell_with_the_keyboard() {
        assert_eq!(Ring::of(1, true, true), Ring::None, "a lone shell");
        assert_eq!(Ring::of(2, false, true), Ring::None, "beside it");
        assert_eq!(Ring::of(2, true, true), Ring::Accent);
        assert_eq!(Ring::of(3, true, false), Ring::Dim, "panel unfocused");
    }

    #[test]
    fn a_divider_follows_the_pointer_but_leaves_each_side_its_minimum() {
        // Two shells 300 and 100 px wide, shares 1 and 1.
        let (l, r) = resized_shares((300.0, 100.0), (1.0, 1.0), -100.0, 50.0);
        assert!((l - 1.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6, "200/200");
        let (l, r) = resized_shares((300.0, 100.0), (1.0, 1.0), 500.0, 50.0);
        assert!((l - 1.75).abs() < 1e-6 && (r - 0.25).abs() < 1e-6, "350/50");
        // Too narrow for two minimums: halves at most.
        let (l, _) = resized_shares((30.0, 30.0), (1.0, 1.0), -30.0, 50.0);
        assert!((l - 1.0).abs() < 1e-6);
        assert_eq!(portion(1.0), 1000);
        assert_eq!(portion(0.0), 1, "never nothing");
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
            shell_files: None,
            narrow_list: false,
            in_tab: false,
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
    fn a_title_is_its_sessions_and_goes_with_it() {
        use gf_agent::EventKind::{PromptSubmitted, SessionStarted};
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.spawn::<()>(&launch(dir.path(), &tokens));
        let id = state.id().expect("shell");
        let say = |state: &mut State, title: &str| {
            state.update(id, event(AlacrittyEvent::Title(title.into())));
        };
        let titles = |state: &State| -> Vec<String> {
            state.agent_titles().map(|(_, _, t)| t.to_owned()).collect()
        };
        // A shell's own title is no agent's.
        say(&mut state, "~/work");
        #[cfg(unix)]
        run_sleep(&mut state, id);
        let mut first = hook(PromptSubmitted, None);
        first.session = "one".into();
        let now = Instant::now();
        state.agent_event(id, &gf_agent::provider::CODEX, &first, true, now);
        assert!(titles(&state).is_empty());
        say(&mut state, "⠹ Fix it | gf");
        say(&mut state, "[ ! ] Action Required | gf");
        assert_eq!(titles(&state), ["Fix it"], "kept while it asks");
        assert_eq!(state.shell_of_session("codex", "one"), Some(id));
        assert_eq!(state.shell_of_session("claude", "one"), None);
        // `/clear`: another session, not named yet.
        let mut second = hook(SessionStarted, None);
        second.session = "two".into();
        state.agent_event(id, &gf_agent::provider::CODEX, &second, true, now);
        assert!(titles(&state).is_empty());
        assert_eq!(state.shell_of_session("codex", "one"), None);
    }

    /// Runs a program in shell `id`, as an agent would, and waits for it to
    /// hold the terminal. gf is not told: no `Wakeup` is passed on.
    #[cfg(unix)]
    fn run_sleep(state: &mut State, id: u64) {
        state.update(id, BackendCommand::Write(b"sleep 300\r".to_vec()));
        wait_for(state, id, &Foreground::Program(Some("sleep".into())));
    }

    #[cfg(unix)]
    fn wait_for(state: &State, id: u64, foreground: &Foreground) {
        let deadline = Instant::now() + Duration::from_secs(15);
        let shell = state.session(id).expect("shell");
        while shell.term.foreground() != *foreground {
            assert!(Instant::now() < deadline, "never {foreground:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // Windows does not tell what holds a shell.
    #[cfg(unix)]
    #[test]
    fn a_prompt_that_sets_a_title_does_not_rename_the_session_that_ended() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.spawn::<()>(&launch(dir.path(), &tokens));
        let id = state.id().expect("shell");
        run_sleep(&mut state, id);
        let say = |state: &mut State, title: &str| {
            state.update(id, event(AlacrittyEvent::Title(title.into())));
        };
        let claude = &gf_agent::provider::CLAUDE;
        let prompt = hook(gf_agent::EventKind::PromptSubmitted, None);
        state.agent_event(id, claude, &prompt, true, Instant::now());
        say(&mut state, "✳ Fix the login");
        assert_eq!(state.agent_titles().count(), 1);

        // Stopped: the shell's title arrives before any `Wakeup`.
        state.update(id, BackendCommand::Write(vec![0x03]));
        wait_for(&state, id, &Foreground::Shell);
        say(&mut state, "user@host: ~/repo");
        assert_eq!(state.agent_titles().count(), 0);
        // An event sent before it was stopped comes late.
        state.agent_event(id, claude, &prompt, true, Instant::now());
        say(&mut state, "user@host: ~/repo");
        assert_eq!(state.agent_titles().count(), 0);
    }

    #[test]
    fn a_session_goes_on_in_its_folder_or_the_tabs_when_that_is_gone() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _entered = runtime.enter();
        let tokens = crate::theme::preset("dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        for cwd in [dir.path().to_owned(), dir.path().join("gone")] {
            let _ = state.spawn_resuming::<()>(
                &launch(dir.path(), &tokens),
                ("codex", "one".into()),
                &cwd,
                "echo resumed",
            );
        }
        assert_eq!(state.sessions.len(), 2, "both started");
        let program = |name: &str| Foreground::Program(Some(name.into()));
        state.sessions.remove(0);
        let id = state.sessions[0].id;
        let shell = |state: &State| state.shell_of_session("codex", "one");
        assert_eq!(shell(&state), Some(id), "about to start");
        // The shell's startup files run a program first.
        state.sessions[0].set_foreground(program("git"));
        state.sessions[0].set_foreground(Foreground::Shell);
        assert_eq!(shell(&state), Some(id), "still about to start");
        // Codex says nothing before its first prompt, but holds the shell.
        state.sessions[0].set_foreground(program("codex"));
        assert_eq!(shell(&state), Some(id));
        state.sessions[0].set_foreground(Foreground::Shell);
        assert_eq!(shell(&state), None, "it ended");
    }

    #[test]
    fn an_agent_that_never_starts_is_not_waited_for_long() {
        let (mut state, ids) = three_shells();
        state.sessions[0].foreground = Foreground::Shell;
        state.sessions[0].resumed = Some(Resumed {
            key: "codex",
            session: "one".into(),
            at: Instant::now(),
            ran: false,
        });
        assert_eq!(state.shell_of_session("codex", "one"), Some(ids[0]));
        let late = Instant::now()
            .checked_sub(RESUME_START)
            .expect("the machine is up that long");
        state.sessions[0].resumed.as_mut().expect("resumed").at = late;
        assert_eq!(state.shell_of_session("codex", "one"), None);
        // What runs there next is not the agent either.
        state.sessions[0].set_foreground(Foreground::Shell);
        state.sessions[0].set_foreground(Foreground::Program(Some("vim".into())));
        assert_eq!(state.shell_of_session("codex", "one"), None);
    }

    #[test]
    fn marks_tell_the_prompt_from_a_program() {
        let t = crate::theme::preset("dark");
        let mark = |job| list::mark(&t, &job);
        assert_eq!(mark(Job::Idle), ("❯", t.dim));
        assert_eq!(mark(Job::Running(Some("vim".into()))), ("●", t.accent()));
        let agent = |a| {
            let state = list::agent_state(&a);
            (
                state.glyph(),
                crate::features::worktrees::agent_color(&t, state),
            )
        };
        assert_eq!(
            agent(gf_agent::Activity::Asking(gf_agent::Ask::Tool(
                "Bash rm x".into()
            ))),
            ("?", t.warning())
        );
        // An agent uses the cards' marks, never a shell's `●` / `❯`.
        assert_eq!(agent(gf_agent::Activity::Working), ("◐", t.accent()));
        assert_eq!(agent(gf_agent::Activity::Waiting), ("○", t.dim));
        assert_eq!(agent(gf_agent::Activity::Ended), ("○", t.dim));
        for activity in [
            gf_agent::Activity::Working,
            gf_agent::Activity::Waiting,
            gf_agent::Activity::Ended,
        ] {
            let (glyph, _) = agent(activity);
            assert_ne!(glyph, mark(Job::Idle).0);
            assert_ne!(glyph, mark(Job::Running(None)).0);
        }
    }

    #[test]
    fn the_hint_says_how_the_turn_went() {
        use gf_agent::EventKind;
        let now = Instant::now();
        let tool = |summary: &str| gf_agent::Tool {
            name: "Read".into(),
            summary: summary.into(),
            files: Vec::new(),
            spawns: false,
            question: None,
        };
        let mut agent = gf_agent::Session::new(
            &gf_agent::provider::CLAUDE,
            &hook(EventKind::PromptSubmitted, None),
            now,
        );
        assert!(!agent_hint(&agent, None).contains("step"));
        agent.apply(&hook(EventKind::ToolStarted(tool("Read a.rs")), None), now);
        assert!(agent_hint(&agent, None).contains("this turn · 1 step\n  Read a.rs"));
        for i in 0..6 {
            agent.apply(
                &hook(EventKind::ToolStarted(tool(&format!("Edit {i}.rs"))), None),
                now,
            );
        }
        agent.apply(&hook(EventKind::TurnEnded { message: None }, None), now);
        let hint = agent_hint(&agent, None);
        // The older steps fold into `…`; the latest show, oldest first.
        assert!(
            hint.contains("last turn · 7 steps\n  …\n  Edit 1.rs"),
            "{hint}"
        );
        assert!(hint.ends_with("  Edit 5.rs"), "{hint}");
    }

    #[test]
    fn a_turn_compares_one_tree_and_keeps_its_latest_end() {
        use gf_agent::EventKind::*;
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        let claude = &gf_agent::provider::CLAUDE;
        let tree =
            |c: char| -> gf_core::model::Oid { c.to_string().repeat(40).parse().expect("oid") };
        let mut prompt = hook(PromptSubmitted, None);
        prompt.cwd = Some(PathBuf::from("/work/main"));
        state.agent_event(ids[0], claude, &prompt, true, now);
        let start = state.begin_turn(ids[0]).expect("a turn");
        assert_eq!(start.end, 0);
        // The agent moves to another tree mid-turn: still the first one.
        let edit = gf_agent::Tool {
            name: "Edit".into(),
            summary: "Edit b.rs".into(),
            files: Vec::new(),
            spawns: false,
            question: None,
        };
        let mut moved = hook(ToolStarted(edit), None);
        moved.cwd = Some(PathBuf::from("/work/feature"));
        state.agent_event(ids[0], claude, &moved, true, now);
        let first = state.end_turn(ids[0]).expect("an end");
        let second = state.end_turn(ids[0]).expect("an end");
        assert_eq!(first.folder, PathBuf::from("/work/main"));
        assert_eq!(second.folder, PathBuf::from("/work/main"));
        assert!(state.turn_snapshot(&start, Some(tree('a')), None));
        // The later end comes back first; the earlier one no longer counts.
        assert!(state.turn_snapshot(&second, Some(tree('c')), None));
        assert!(!state.turn_snapshot(&first, Some(tree('b')), None));
        let turn = &state.session(ids[0]).expect("shell").turn;
        assert_eq!(turn.changes(), Some((tree('a'), tree('c'))));
    }

    #[test]
    fn what_a_gone_agent_leaves_behind_starts_no_other() {
        use gf_agent::EventKind::*;
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        let claude = &gf_agent::provider::CLAUDE;
        for late in [SubagentStopped { message: None }, InputAsked(None)] {
            assert!(!state.agent_event(ids[0], claude, &hook(late, None), true, now));
            assert!(state.session(ids[0]).expect("shell").agent().is_none());
        }
        // An interrupt ends the turn at once, also one that asks.
        state.agent_event(ids[0], claude, &hook(PromptSubmitted, None), true, now);
        state.agent_event(
            ids[0],
            claude,
            &hook(PermissionAsked(None), None),
            true,
            now,
        );
        assert!(state.asking());
        let stop = hook(TurnAborted(gf_agent::Abort::ByUser), None);
        assert!(state.agent_event(ids[0], claude, &stop, true, now));
        assert_eq!(
            state.agent_activity(ids[0]),
            Some(gf_agent::Activity::Waiting)
        );
    }

    #[test]
    fn a_gone_agent_leaves_the_next_one_in_its_shell_free() {
        use gf_agent::EventKind::*;
        let now = Instant::now();
        let copilot = gf_agent::provider::find("copilot").expect("Copilot");
        // It says so, or was killed.
        for says in [true, false] {
            let (mut state, ids) = three_shells();
            state.sessions[0].set_foreground(Foreground::Program(Some("copilot".into())));
            state.agent_event(ids[0], copilot, &hook(PromptSubmitted, None), true, now);
            state.stop_turn(ids[0]);
            assert!(state.stopping(ids[0]) && state.sessions[0].let_in);
            if says {
                state.agent_event(ids[0], copilot, &hook(SessionEnded, None), true, now);
            } else {
                state.sessions[0].set_foreground(Foreground::Shell);
            }
            assert!(!state.stopping(ids[0]) && !state.sessions[0].let_in);
        }
    }

    /// `claude attach`: the session's hooks run elsewhere, its title here.
    #[test]
    fn claude_without_hooks_here_works_by_its_title() {
        use crate::features::worktrees::AgentState;
        let (mut state, _) = three_shells();
        let s = &mut state.sessions[0];
        s.set_foreground(Foreground::Program(Some("claude".into())));
        for (title, at) in [
            ("✳ Claude Code", (AgentState::Waiting, "ready")),
            ("◐ Claude Code", (AgentState::Working, "working")),
            ("◑ Fix the login", (AgentState::Working, "Fix the login")),
            ("✳ Fix the login", (AgentState::Waiting, "Fix the login")),
        ] {
            s.set_title(title);
            let card = s.agent_card(&["claude"]).expect("a card");
            assert_eq!((card.state, card.about()), at, "{title}");
        }
        assert!(s.agent_card(&[]).is_none(), "not connected");
    }

    /// Codex sends no hook before its first prompt, and an agent that is not
    /// connected never does: the list names them all the same.
    #[test]
    fn the_list_knows_an_agent_before_its_first_hook() {
        use crate::features::worktrees::AgentState;
        let (mut state, _) = three_shells();
        let list = |state: &mut State, connected: &[&str]| {
            let cards: Vec<_> = state.agent_cards(connected).collect();
            state.take_cards(&cards);
            let s = &state.sessions[0];
            (s.provider().map(|p| p.key), s.name(), s.agent_state())
        };
        for p in gf_agent::provider::ALL {
            let program = Foreground::Program(Some(p.programs[0].into()));
            state.sessions[0].set_foreground(program);
            let badge = p.badge.to_owned();
            let ready = Some(AgentState::Waiting);
            let shown = list(&mut state, &[p.key]);
            assert_eq!(shown, (Some(p.key), badge.clone(), ready));
            // Whatever it does, gf would not know.
            let shown = list(&mut state, &[]);
            assert_eq!(shown, (Some(p.key), badge, None));
        }

        let s = &mut state.sessions[0];
        s.set_foreground(Foreground::Program(Some("codex".into())));
        s.set_title("⠋ Explain git rebase | gf");
        let (_, _, at) = list(&mut state, &["codex"]);
        assert_eq!(at, Some(AgentState::Working));

        state.sessions[0].set_foreground(Foreground::Program(Some("vim".into())));
        assert_eq!(list(&mut state, &["codex"]), (None, "vim".into(), None));
        state.sessions[0].set_foreground(Foreground::Shell);
        let (key, _, at) = list(&mut state, &["codex"]);
        assert_eq!((key, at), (None, None));
    }

    /// Codex and Copilot report their state as well: read until hooks tell.
    #[test]
    fn a_report_stands_in_for_hooks_until_they_tell() {
        use crate::features::worktrees::AgentState;
        for p in [
            &gf_agent::provider::CODEX,
            gf_agent::provider::find("copilot").expect("Copilot"),
        ] {
            let (mut state, ids) = three_shells();
            let report = |state: ProgramState| {
                Some(ProgramStatus {
                    state,
                    title: None,
                    message: None,
                })
            };
            let program = Foreground::Program(Some(p.programs[0].into()));
            state.sessions[0].set_foreground(program);
            for (said, shown) in [
                (ProgramState::Idle, AgentState::Waiting),
                (ProgramState::Working, AgentState::Working),
                (
                    ProgramState::Blocked(Some(BlockedOn::Permission)),
                    AgentState::Asking,
                ),
                (ProgramState::Done, AgentState::Done),
            ] {
                let s = &mut state.sessions[0];
                assert_eq!(s.take_status(report(said)), None);
                let card = s.agent_card(&[]).expect("a card, not connected");
                assert_eq!(card.state, shown, "{}", p.key);
            }

            state.show_session(ids[0], p.key, "one");
            let s = &mut state.sessions[0];
            let working = report(ProgramState::Working);
            assert_eq!(s.take_status(working.clone()), None, "hooks tell");
            assert!(s.reporter().is_none());
            assert_eq!(s.status, working, "known once the hooks end");
        }
    }

    #[test]
    fn a_line_shows_how_its_last_command_ended() {
        let (mut state, _) = three_shells();
        let program = |name: &str| Foreground::Program(Some(name.into()));
        let ended = |number, exit, secs| {
            Some(iced_term::Ended {
                number,
                exit: Some(exit),
                took: Some(Duration::from_secs(secs)),
            })
        };
        let s = &mut state.sessions[0];
        s.set_foreground(Foreground::Shell);
        assert_eq!((s.outcome(), s.command_hint()), (None, None));

        s.set_foreground(program("cargo"));
        assert!(
            s.command_hint()
                .expect("runs")
                .starts_with("cargo · running for")
        );
        s.set_foreground(Foreground::Shell);
        assert!(s.take_command(ended(1, 101, 72)));
        assert!(!s.take_command(ended(1, 101, 72)), "told before");
        assert_eq!(s.outcome(), Some(Outcome::Failed));
        assert_eq!(s.command_took(), Some(Duration::from_secs(72)));
        let hint = s.command_hint().expect("ended");
        assert_eq!(hint, "cargo · failed (exit 101) after 1m12s");

        // `cargo test; (exit 1)`: the shell's own part has no name.
        let shell = s.shell.clone();
        s.set_foreground(program("cargo"));
        s.set_foreground(program(&shell));
        assert_eq!(s.ran.as_ref().and_then(|r| r.0.as_deref()), Some("cargo"));
        s.set_foreground(Foreground::Shell);

        // The next one takes its place, also when too short to be seen.
        s.set_foreground(program("cargo"));
        assert_eq!(s.outcome(), None);
        s.set_foreground(Foreground::Shell);
        for (number, exit, secs, outcome) in [
            (2, 0, 8, Some(Outcome::Done)),
            (3, 0, 1, None),
            (4, 1, 0, Some(Outcome::Failed)),
            (5, 130, 90, None),
            // `q` in the pager of `git log`.
            (6, 141, 90, None),
        ] {
            s.take_command(ended(number, exit, secs));
            assert_eq!(s.outcome(), outcome, "command {number}");
        }

        // Done is news until looked at; failed is how the shell stands.
        for (number, exit, after) in [(7, 0, None), (8, 2, Some(Outcome::Failed))] {
            let id = state.sessions[0].id;
            state.sessions[0].take_command(ended(number, exit, 8));
            assert!(state.sessions[0].outcome().is_some());
            state.show(true);
            let _ = state.select::<()>(id);
            state.seen();
            assert_eq!(state.sessions[0].outcome(), after, "command {number}");
        }
    }

    /// gf sees the end of the first together with the next in front.
    #[test]
    fn a_command_typed_while_another_runs_keeps_its_own_name() {
        let program = |name: &str| Foreground::Program(Some(name.into()));
        let ended = |number, exit| {
            Some(iced_term::Ended {
                number,
                exit: Some(exit),
                took: Some(Duration::from_secs(9)),
            })
        };
        for next in ["cargo", "npm"] {
            let (mut state, _) = three_shells();
            let s = &mut state.sessions[0];
            s.take(None, Foreground::Shell);
            s.take(None, program("cargo"));
            s.take(ended(1, 0), program(next));
            assert_eq!(s.outcome(), None, "the next one runs");
            let hint = s.command_hint().expect("runs");
            assert!(hint.starts_with(&format!("{next} · running")), "{hint}");
            s.take(ended(2, 1), Foreground::Shell);
            let hint = s.command_hint().expect("ended");
            assert_eq!(hint, format!("{next} · failed (exit 1) after 9.0s"));
        }
    }

    /// Three shells running Codex in these folders, Return pressed so many
    /// seconds ago.
    fn codexes(shells: [(&str, u64); 3]) -> (State, Vec<u64>, Instant) {
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        for (s, (folder, ago)) in state.sessions.iter_mut().zip(shells) {
            s.set_foreground(Foreground::Program(Some("codex".into())));
            s.cwd = Some(folder.into());
            s.submitted = now.checked_sub(Duration::from_secs(ago));
        }
        (state, ids.to_vec(), now)
    }

    fn codex_event(kind: gf_agent::EventKind, session: &str, cwd: &str) -> gf_agent::AgentEvent {
        let mut event = hook(kind, None);
        event.session = session.into();
        event.cwd = Some(cwd.into());
        event
    }

    /// The shell that takes `event` of Codex, by its place.
    fn taker(state: &State, event: &gf_agent::AgentEvent, now: Instant) -> Option<usize> {
        let (_, id) = state.claim(&gf_agent::provider::CODEX, event, now)?;
        state.sessions.iter().position(|s| s.id == id)
    }

    #[test]
    fn a_session_begins_where_return_was_pressed_and_stays_there() {
        use gf_agent::EventKind::*;
        let codex = &gf_agent::provider::CODEX;
        let (mut state, ids, now) = codexes([("/work/a", 20), ("/work/a", 10), ("/work/b", 5)]);
        let one = codex_event(SessionStarted, "one", "/work/a");
        assert_eq!(taker(&state, &one, now), Some(1));
        let two = codex_event(PromptSubmitted, "two", "/work/b");
        assert_eq!(taker(&state, &two, now), Some(2));
        state.agent_event(ids[1], codex, &one, true, now);
        let end = codex_event(TurnEnded { message: None }, "one", "/work/a");
        assert_eq!(taker(&state, &end, now), Some(1));
        // That Return is accounted for: the next session is the other's.
        let three = codex_event(PromptSubmitted, "three", "/work/a");
        assert_eq!(taker(&state, &three, now), Some(0));
        // Nothing begins in the middle, or long after Return.
        let lost = codex_event(TurnEnded { message: None }, "four", "/work/a");
        assert_eq!(taker(&state, &lost, now), None);
        let later = now + SUBMIT_WINDOW;
        assert_eq!(taker(&state, &two, later), None);
    }

    #[test]
    fn a_session_from_elsewhere_does_not_take_over_a_shell() {
        use gf_agent::EventKind::*;
        let codex = &gf_agent::provider::CODEX;
        let (mut state, ids, now) = codexes([("/work/gf", 1), ("/x", 90), ("/x", 90)]);
        let mine = codex_event(PromptSubmitted, "mine", "/work/gf");
        let other = codex_event(SessionStarted, "other", "/work/gf");
        // A checkout of the same name.
        state.sessions[0].set_title("gf");
        let twin = codex_event(SessionStarted, "twin", "/tmp/review/gf");
        assert_eq!(taker(&state, &twin, now), None);
        state.agent_event(ids[0], codex, &mine, true, now);
        assert_eq!(taker(&state, &other, now), None, "Return is used up");
        // Return for a message that waits while it works.
        state.sessions[0].submitted = Some(now);
        assert_eq!(taker(&state, &other, now), None, "at work");
        // At rest, `/new` and a prompt begin another here.
        let end = codex_event(TurnEnded { message: None }, "mine", "/work/gf");
        state.agent_event(ids[0], codex, &end, true, now);
        assert_eq!(taker(&state, &other, now), Some(0));
    }

    #[test]
    fn prompts_sent_in_quick_succession_keep_their_shells() {
        use gf_agent::EventKind::*;
        let codex = &gf_agent::provider::CODEX;
        let (mut state, ids, now) = codexes([("/work/a", 4), ("/work/a", 3), ("/x", 90)]);
        for s in &mut state.sessions {
            s.set_title("⠹ Fix it | a");
        }
        // The hooks were slow: both work before the first event is here.
        let first = codex_event(SessionStarted, "first", "/work/a");
        assert_eq!(taker(&state, &first, now), Some(0));
        state.agent_event(ids[0], codex, &first, true, now);
        let second = codex_event(SessionStarted, "second", "/work/a");
        assert_eq!(taker(&state, &second, now), Some(1));

        // One whose Return came after the hook ran cannot have begun it.
        let (state, _, now) = codexes([("/work/a", 4), ("/work/a", 0), ("/x", 90)]);
        let mut slow = codex_event(SessionStarted, "slow", "/work/a");
        slow.sent = Some(gf_agent::transport::now() - 2_000_000_000);
        assert_eq!(taker(&state, &slow, now), Some(0));
    }

    #[test]
    fn a_title_tells_codex_and_where_it_works() {
        use gf_agent::EventKind::SessionStarted;
        let (mut state, _, now) = codexes([("/work/gf", 1), ("/x", 90), ("/x", 90)]);
        let at = |cwd| codex_event(SessionStarted, "s", cwd);
        // `cd crates && codex` names the repository, `codex -C` the other.
        assert_eq!(taker(&state, &at("/work/gf/crates"), now), None);
        state.sessions[0].set_title("⠹ gf");
        assert_eq!(taker(&state, &at("/work/gf/crates"), now), Some(0));
        state.sessions[0].set_title("other");
        assert_eq!(taker(&state, &at("/work/other"), now), Some(0));
        // npm's launcher and Windows do not name the program.
        for held in [
            Foreground::Program(Some("node".into())),
            Foreground::Program(None),
            Foreground::Unknown,
        ] {
            state.sessions[0].set_foreground(held);
            state.sessions[0].title = None;
            assert_eq!(taker(&state, &at("/work/gf"), now), None, "a dev server");
            state.sessions[0].set_title("gf");
            assert_eq!(taker(&state, &at("/work/gf"), now), Some(0));
        }
        for program in ["cargo", "claude"] {
            state.sessions[0].set_foreground(Foreground::Program(Some(program.into())));
            assert_eq!(taker(&state, &at("/work/gf"), now), None, "{program}");
        }
        state.sessions[0].set_foreground(Foreground::Shell);
        assert_eq!(taker(&state, &at("/work/gf"), now), None);
    }

    #[test]
    fn a_suspended_codex_is_known_again_when_it_comes_back() {
        use gf_agent::EventKind::*;
        let codex = &gf_agent::provider::CODEX;
        let program = |name: &str| Foreground::Program(Some(name.into()));
        let (mut state, ids, now) = codexes([("/work/a", 1), ("/x", 90), ("/x", 90)]);
        let prompt = codex_event(PromptSubmitted, "one", "/work/a");
        state.agent_event(ids[0], codex, &prompt, true, now);
        let asks = codex_event(PermissionAsked(None), "one", "/work/a");
        // Ctrl+Z, another program, `fg`.
        state.sessions[0].set_foreground(Foreground::Shell);
        assert_eq!(taker(&state, &asks, now), None);
        state.sessions[0].set_foreground(program("vim"));
        assert_eq!(taker(&state, &asks, now), None);
        state.sessions[0].set_foreground(program("codex"));
        assert_eq!(taker(&state, &asks, now), Some(0));
        // A new Codex: the old session may still run in the server.
        state.sessions[0].set_title("⠋ a");
        assert_eq!(taker(&state, &asks, now), None);
    }

    /// `codex "…"` pasted with its line end runs at once in some shells.
    #[test]
    fn a_pasted_line_counts_as_return() {
        let (mut state, ids) = three_shells();
        state.update(ids[0], BackendCommand::Paste("x".into()));
        assert!(state.sessions[0].submitted.is_none());
        state.update(ids[0], BackendCommand::Paste("true\n".into()));
        assert!(state.sessions[0].submitted.is_some());
    }

    /// Without a hook (not trusted yet) the title still tells.
    #[test]
    fn a_quiet_codex_works_while_its_title_turns() {
        use crate::features::worktrees::AgentState::{Waiting, Working};
        let (mut state, ids) = three_shells();
        let s = &mut state.sessions[0];
        s.set_foreground(Foreground::Program(Some("codex".into())));
        for (title, want) in [
            ("⠹ gf", (Waiting, "ready")),
            ("⠹ Fix it | gf", (Working, "Fix it")),
            ("Fix it | gf", (Waiting, "Fix it")),
        ] {
            s.set_title(title);
            let card = s.agent_card(&["codex"]).expect("a card");
            assert_eq!((card.state, card.about()), want, "{title}");
        }
        s.set_title("⠹ Fix it | gf");
        s.set_foreground(Foreground::Shell);
        s.set_foreground(Foreground::Program(Some("codex".into())));
        let card = s.agent_card(&["codex"]).expect("a card");
        assert_eq!((card.shell, card.state), (ids[0], Waiting), "a new run");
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
            prompt: None,
            messages: None,
            call: None,
            same_program: None,
            background: Vec::new(),
            sent: None,
        }
    }

    /// Where gf cannot see what runs in a shell (Windows), the agent's own
    /// events tell whether its program went on to another session.
    #[test]
    fn a_role_ends_with_its_program_where_gf_cannot_see_that() {
        use gf_agent::provider::{CLAUDE, CODEX, COPILOT};
        const LONG: Duration = Duration::from_secs(5);
        const SOON: Duration = Duration::from_millis(100);
        // The role of the session "b", which follows "a" in the shell.
        let second = |provider: &'static gf_agent::Provider, seen: bool, events: &[_]| {
            let (mut state, ids) = three_shells();
            let role = gf_agent::role::Assigned::written("x");
            let shell = &mut state.sessions[0];
            shell.role = Some(Role::new(provider.key, role, false, None));
            shell.foreground = if seen {
                Foreground::Program(Some(provider.key.into()))
            } else {
                Foreground::Unknown
            };
            let mut now = Instant::now();
            let first = ("a", "SessionStart", "startup", SOON);
            for (session, name, why, after) in std::iter::once(&first).chain(events) {
                now += *after;
                let payload = serde_json::json!({
                    "session_id": session, "hook_event_name": name, "source": why, "reason": why,
                    "transcript_path": "/t.jsonl", "cwd": "/r",
                });
                let payload = payload.to_string();
                let event = gf_agent::event::parse(provider, payload.as_bytes()).expect("event");
                state.agent_event(ids[0], provider, &event, true, now);
            }
            state.role_of(ids[0], provider.key, "b").is_some()
        };
        let quit = ("a", "SessionEnd", "prompt_input_exit", SOON);
        let clear = ("a", "SessionEnd", "clear", SOON);
        let ends = ("a", "SessionEnd", "whatever", SOON);
        let prompt = ("b", "UserPromptSubmit", "", SOON);
        // Quit, and started by hand: also when that is quick.
        for after in [SOON, LONG] {
            let new = ("b", "SessionStart", "startup", after);
            assert!(!second(&CLAUDE, false, &[quit, new, prompt]));
            assert!(!second(&CLAUDE, false, &[ends, new, prompt]));
            // What the system tells counts, where it does.
            assert!(second(&CLAUDE, true, &[quit, new, prompt]));
        }
        // `/clear`, also when gf hears of it the other way round.
        let new = ("b", "SessionStart", "clear", SOON);
        assert!(second(&CLAUDE, false, &[clear, new, prompt]));
        assert!(second(&CLAUDE, false, &[new, clear, prompt]));
        // One that does not say why it ended: by whether another follows.
        let new = |after| ("b", "SessionStart", "new", after);
        assert!(second(&COPILOT, false, &[ends, new(SOON), prompt]));
        assert!(!second(&COPILOT, false, &[ends, new(LONG), prompt]));
        // Codex tells of no end. Unless it says so, it may be another one.
        assert!(second(
            &CODEX,
            false,
            &[("b", "SessionStart", "clear", LONG)]
        ));
        assert!(!second(
            &CODEX,
            false,
            &[("b", "SessionStart", "startup", LONG)]
        ));
        assert!(!second(&CODEX, false, &[prompt]));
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

    /// Hands shell `i` a status its agent reported, as an output of it does.
    fn report(
        state: &mut State,
        i: usize,
        status: ProgramState,
        message: Option<&str>,
    ) -> Option<gf_agent::EventKind> {
        let event = state.sessions[i].take_status(Some(ProgramStatus {
            state: status,
            title: Some("Fix the login".into()),
            message: message.map(str::to_owned),
        }))?;
        let id = state.sessions[i].id;
        let agy = &gf_agent::provider::ANTIGRAVITY;
        state.agent_event(id, agy, &event, false, Instant::now());
        Some(event.kind)
    }

    #[test]
    fn a_copilot_whose_question_the_key_turned_down_takes_a_message_again() {
        use gf_agent::Activity;
        use gf_agent::EventKind::*;
        let copilot = gf_agent::provider::find("copilot").expect("copilot");
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        state.agent_event(ids[0], copilot, &hook(PromptSubmitted, None), false, now);
        state.stop_turn(ids[0]);
        let asks = hook(PermissionAsked(None), None);
        state.agent_event(ids[0], copilot, &asks, false, now);
        let later = Instant::now() + STOPPED_QUIET;
        assert!(!state.end_quiet_turns(later), "it asks the user");
        let (stop, _watch) = tokio::sync::oneshot::channel();
        state.watch_permission(ids[0], 1, stop);
        assert!(state.permission_rejected(ids[0], 1, now));
        assert_eq!(state.agent_activity(ids[0]), Some(Activity::Waiting));
        assert!(state.stopping(ids[0]) && state.agents_working());
        assert!(!state.end_quiet_turns(now), "it may go on");
        assert!(state.end_quiet_turns(later));
        assert!(!state.stopping(ids[0]) && !state.agents_working());
        assert!(!state.end_quiet_turns(later), "once");
    }

    #[test]
    fn antigravity_tells_the_terminal_what_its_hooks_do_not() {
        use gf_agent::EventKind::*;
        use gf_agent::{Activity, Ask};
        const PERMISSION: ProgramState = ProgramState::Blocked(Some(BlockedOn::Permission));
        const QUESTION: ProgramState = ProgramState::Blocked(Some(BlockedOn::Question));
        let agy = &gf_agent::provider::ANTIGRAVITY;
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        let activity = |state: &State| state.agent_activity(ids[0]).expect("agent");
        let working = ProgramState::Working;

        // Reported by a shell without the agent, it means nothing.
        assert_eq!(report(&mut state, 0, working, None), None);
        assert!(state.sessions[0].status.is_none());

        state.agent_event(ids[0], agy, &hook(PromptSubmitted, None), false, now);
        assert_eq!(report(&mut state, 0, working, None), None);
        assert_eq!(state.sessions[0].agent_title(), Some("Fix the login"));
        assert_eq!(state.sessions[0].name(), "Agy");
        let card = state.agent_cards(&[]).next().expect("card");
        assert_eq!(card.badge(), "Agy");
        // Its terminal title is the user's to script: no task.
        state.sessions[0].set_foreground(Foreground::Program(Some("agy".into())));
        state.sessions[0].set_title("✨ working | gf");
        assert_eq!(state.sessions[0].agent_title(), Some("Fix the login"));

        // Allowed.
        report(&mut state, 0, PERMISSION, Some("Approve Bash: touch a"));
        let asks = Activity::Asking(Ask::Tool("Bash touch a".into()));
        assert_eq!(activity(&state), asks);
        assert_eq!(report(&mut state, 0, working, None), Some(Answered));
        assert_eq!(activity(&state), Activity::Working);
        // It says that it works: however quiet, it does.
        assert!(!state.end_quiet_turns(now + AGENT_QUIET * 10));

        // Turned down with Esc: no hook comes.
        report(&mut state, 0, QUESTION, Some("Which color?"));
        assert_eq!(
            activity(&state),
            Activity::Asking(Ask::Question("Which color?".into()))
        );
        report(&mut state, 0, ProgramState::Idle, None);
        assert_eq!(activity(&state), Activity::Waiting);

        // The answer comes with the report, whichever is first.
        for hook_first in [true, false] {
            state.agent_event(ids[0], agy, &hook(PromptSubmitted, None), false, now);
            report(&mut state, 0, working, None);
            let stop = hook(TurnEnded { message: None }, None);
            if hook_first {
                state.agent_event(ids[0], agy, &stop, false, now);
            }
            report(&mut state, 0, ProgramState::Done, Some("Fixed it"));
            if !hook_first {
                state.agent_event(ids[0], agy, &stop, false, now);
            }
            let shell = state.session(ids[0]).expect("shell");
            assert!(shell.done);
            let agent = shell.agent().expect("agent");
            assert_eq!(agent.message.as_deref(), Some("Fixed it"));
        }
        // Typing the next prompt.
        report(&mut state, 0, ProgramState::Idle, None);
        assert_eq!(activity(&state), Activity::Waiting);
    }

    /// Before its first hook, or without one (`agy --server`).
    #[test]
    fn a_reported_status_shows_on_the_card_without_hooks() {
        use crate::features::worktrees::AgentState;
        let (mut state, ids) = three_shells();
        state.sessions[0].set_foreground(Foreground::Program(Some("agy".into())));
        let card = |state: &State| {
            let card = state
                .agent_cards(&[])
                .find(|c| c.shell == ids[0])
                .expect("card");
            (card.state, card.status)
        };
        // Its hooks are not connected: until it reports, as unknown as any.
        assert!(state.agent_cards(&[]).next().is_none());
        report(&mut state, 0, ProgramState::Idle, None);
        assert_eq!(card(&state), (AgentState::Waiting, "ready".into()));
        let auth = ProgramState::Blocked(Some(BlockedOn::Auth));
        report(&mut state, 0, auth, Some("Sign in required"));
        assert_eq!(
            card(&state),
            (AgentState::Waiting, "Sign in required".into())
        );
        report(&mut state, 0, ProgramState::Working, None);
        assert_eq!(card(&state), (AgentState::Working, "working".into()));
        let folder = Some("Trust this folder?");
        report(&mut state, 0, ProgramState::Blocked(None), folder);
        assert!(state.asking(), "the tab shows it too");
        assert_eq!(
            card(&state),
            (AgentState::Asking, "Trust this folder?".into())
        );
        // Its answer, until the user looks at the shell.
        report(&mut state, 0, ProgramState::Done, Some("Fixed it"));
        assert_eq!(card(&state), (AgentState::Done, "Fixed it".into()));
        state.clear_done(&ids);
        assert_eq!(card(&state), (AgentState::Waiting, "Fixed it".into()));
        report(&mut state, 0, ProgramState::Working, None);
        report(&mut state, 0, ProgramState::Done, None);
        state.sessions[0].set_foreground(Foreground::Shell);
        assert!(state.sessions[0].status.is_none());
        assert!(!state.sessions[0].done());
        assert!(state.agent_cards(&[]).next().is_none());
    }

    /// The report comes from a real shell's output here.
    #[cfg(unix)]
    #[test]
    fn a_prompt_stays_while_another_tool_goes_on() {
        use gf_agent::Activity;
        use gf_agent::EventKind::*;
        let agy = &gf_agent::provider::ANTIGRAVITY;
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        state.agent_event(ids[0], agy, &hook(PromptSubmitted, None), true, now);
        // As the app does: a shell whose events nobody takes stops.
        let events = state.sessions[0].term.event_source();
        std::thread::spawn(move || {
            pollster::block_on(async { while events.recv().await.is_some() {} })
        });
        let say = |state: &mut State, typed: &str| {
            state.sessions[0].term.handle(Command::ProxyToBackend(
                iced_term::BackendCommand::Write(typed.as_bytes().to_vec()),
            ));
            let started = Instant::now();
            loop {
                if let Some((_, event)) = state.take_status(ids[0]) {
                    state.agent_event(ids[0], agy, &event, true, now);
                    return;
                }
                assert!(started.elapsed() < Duration::from_secs(20), "{typed}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // One command that waits for Return: a shell drawing its prompt
        // may drop what is typed meanwhile. It reports only where the shell
        // asks agy to, hooks or not.
        let agent = "[ \"$AGY_CLI_OSC7501\" = on ] \
            && printf '\\033]7501;state=blocked:kind=permission\\007' \
            && read -r _ && printf '\\033]7501;state=working\\007'\r";
        let tool = || gf_agent::Tool::asked_for("Read: a");
        say(&mut state, agent);
        state.agent_event(
            ids[0],
            agy,
            &hook(ToolStarted(tool()), Some("sub")),
            true,
            now,
        );
        state.agent_event(ids[0], agy, &hook(ToolFinished(tool()), None), true, now);
        assert!(state.agent_asking(ids[0]), "still asks");
        say(&mut state, "\r");
        assert_eq!(state.agent_activity(ids[0]), Some(Activity::Working));

        // Killed as it worked: the next one here does not start with that.
        let shell = &mut state.sessions[0];
        shell.set_foreground(Foreground::Program(Some("agy".into())));
        shell.set_foreground(Foreground::Shell);
        shell.set_foreground(Foreground::Program(Some("agy".into())));
        assert!(state.take_status(ids[0]).is_none());
        assert!(state.agent_cards(&[]).next().is_none());
    }

    #[test]
    fn the_prompt_shown_is_the_one_up_now() {
        use gf_agent::EventKind::*;
        use gf_agent::{Activity, Ask};
        const PERMISSION: ProgramState = ProgramState::Blocked(Some(BlockedOn::Permission));
        let agy = &gf_agent::provider::ANTIGRAVITY;
        let (mut state, ids) = three_shells();
        state.agent_event(
            ids[0],
            agy,
            &hook(PromptSubmitted, None),
            true,
            Instant::now(),
        );
        let asks = |state: &State, ask| {
            assert_eq!(state.agent_activity(ids[0]), Some(Activity::Asking(ask)));
        };
        report(&mut state, 0, PERMISSION, Some("Approve Bash: touch a"));
        asks(&state, Ask::Tool("Bash touch a".into()));
        // gf saw nothing of the time between them.
        report(&mut state, 0, PERMISSION, Some("Approve Bash: rm -rf b"));
        asks(&state, Ask::Tool("Bash rm -rf b".into()));
        let question = ProgramState::Blocked(Some(BlockedOn::Question));
        report(&mut state, 0, question, Some("Which color?"));
        asks(&state, Ask::Question("Which color?".into()));
        report(&mut state, 0, question, Some("Which size?"));
        asks(&state, Ask::Question("Which size?".into()));
    }

    #[test]
    fn a_hook_that_comes_after_the_report_of_the_end_is_late() {
        use gf_agent::Activity;
        use gf_agent::EventKind::*;
        let agy = &gf_agent::provider::ANTIGRAVITY;
        for (end, message) in [
            (ProgramState::Idle, None),
            (ProgramState::Done, Some("Fixed it")),
        ] {
            let (mut state, ids) = three_shells();
            let now = Instant::now();
            state.agent_event(ids[0], agy, &hook(PromptSubmitted, None), true, now);
            report(&mut state, 0, ProgramState::Working, None);
            let sent = Some(gf_agent::transport::now());
            std::thread::sleep(Duration::from_millis(2));
            report(&mut state, 0, end, message);
            for kind in [
                ToolFinished(gf_agent::Tool::asked_for("Bash: x")),
                TurnEnded { message: None },
            ] {
                let mut late = hook(kind, None);
                late.sent = sent;
                state.agent_event(ids[0], agy, &late, true, now);
            }
            let agent = state
                .session(ids[0])
                .and_then(Session::agent)
                .expect("agent");
            assert_eq!(agent.activity, Activity::Waiting);
            assert_eq!(agent.message.as_deref(), message);
        }
    }

    #[test]
    fn the_name_of_another_conversation_waits_for_its_hook() {
        use gf_agent::EventKind::*;
        let agy = &gf_agent::provider::ANTIGRAVITY;
        let (mut state, ids) = three_shells();
        let now = Instant::now();
        let say = |state: &mut State, status, title: &str| {
            let event = state.sessions[0].take_status(Some(ProgramStatus {
                state: status,
                title: Some(title.into()),
                message: None,
            }));
            if let Some(event) = event {
                state.agent_event(ids[0], agy, &event, true, now);
            }
        };
        let named = |state: &State| {
            let (_, session, title) = state.agent_titles().next().expect("a title");
            (session.to_owned(), title.to_owned())
        };
        state.agent_event(ids[0], agy, &hook(PromptSubmitted, None), true, now);
        say(&mut state, ProgramState::Working, "One");
        say(&mut state, ProgramState::Done, "One");
        assert_eq!(named(&state), ("s".into(), "One".into()));
        // `/resume` to another, then a prompt there.
        say(&mut state, ProgramState::Idle, "Two");
        say(&mut state, ProgramState::Working, "Two");
        assert_eq!(named(&state), ("s".into(), "One".into()));
        let mut other = hook(PromptSubmitted, None);
        other.session = "t".into();
        other.sent = Some(gf_agent::transport::now());
        state.agent_event(ids[0], agy, &other, true, now);
        assert_eq!(named(&state), ("t".into(), "Two".into()));
    }

    /// Codex says nothing until its first prompt: the card shows a
    /// connected agent from the program that holds the shell.
    #[test]
    fn an_agent_program_gets_a_card_before_its_first_hook() {
        use crate::features::worktrees::AgentState;
        use gf_agent::EventKind::*;
        let (mut state, ids) = three_shells();
        let program = |name: &str| Foreground::Program(Some(name.into()));
        let card = |state: &State| state.agent_cards(&["codex"]).find(|c| c.shell == ids[0]);
        let shell = state
            .sessions
            .iter_mut()
            .find(|s| s.id == ids[0])
            .expect("shell");
        shell.set_foreground(program("vim"));
        assert!(card(&state).is_none());
        // An agent whose hooks are not connected would only ever be "ready".
        let shell = state
            .sessions
            .iter_mut()
            .find(|s| s.id == ids[0])
            .expect("shell");
        shell.set_foreground(program("copilot"));
        assert!(card(&state).is_none());

        let shell = state
            .sessions
            .iter_mut()
            .find(|s| s.id == ids[0])
            .expect("shell");
        shell.set_foreground(program("codex"));
        let quiet = card(&state).expect("a card");
        assert_eq!(
            (quiet.key, quiet.state, quiet.text()),
            ("codex", AgentState::Waiting, "ready")
        );

        // Its first event takes over the card.
        let codex = &gf_agent::provider::CODEX;
        let now = Instant::now();
        state.agent_event(ids[0], codex, &hook(PromptSubmitted, None), true, now);
        let working = card(&state).expect("a card");
        assert_eq!((working.key, working.state), ("codex", AgentState::Working));

        // Back at the prompt, both are gone.
        let shell = state
            .sessions
            .iter_mut()
            .find(|s| s.id == ids[0])
            .expect("shell");
        shell.set_foreground(Foreground::Shell);
        assert!(card(&state).is_none());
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
            (TurnAborted(gf_agent::Abort::ByUser), None),
        ]));
    }

    #[test]
    fn a_card_lists_the_subagents_while_its_agent_works_or_asks() {
        use crate::features::worktrees::AgentState;
        use gf_agent::EventKind::*;
        let (mut state, ids) = three_shells();
        let mut send = |kind, sub: Option<&str>| {
            state.agent_event(
                ids[0],
                &gf_agent::provider::CLAUDE,
                &hook(kind, sub),
                false,
                Instant::now(),
            );
            let card = state.agent_cards(&[]).next().expect("card");
            let running: Vec<_> = card.subagents.iter().map(|s| s.running).collect();
            (card.state, card.status, running)
        };
        let working = AgentState::Working;
        send(PromptSubmitted, None);
        send(SubagentStarted, Some("a"));
        send(SubagentStarted, Some("b"));
        let in_turn = send(SubagentStopped { message: None }, Some("a"));
        assert_eq!(in_turn, (working, String::new(), vec![false, true]));
        let asks = send(PermissionAsked(None), None);
        assert_eq!((asks.0, asks.2), (AgentState::Asking, vec![false, true]));
        send(Answered, None);
        let waits = send(TurnEnded { message: None }, None);
        assert_eq!(
            waits,
            (working, "waits for 1 subagent".into(), vec![false, true])
        );
        let two = send(SubagentStarted, Some("c"));
        assert_eq!(two.1, "waits for 2 subagents");
        send(SubagentStopped { message: None }, Some("b"));
        let rest = send(SubagentStopped { message: None }, Some("c"));
        assert!(matches!(rest.0, AgentState::Done | AgentState::Waiting));
        assert!(rest.2.is_empty(), "folded at rest");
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

    #[test]
    fn an_empty_prompt_is_told_from_one_with_text_and_from_a_list() {
        let empty = |before: &str, written| {
            is_empty_prompt(&iced_term::CursorLine {
                before: before.into(),
                written,
                drawn: false,
            })
        };
        // Claude Code (a no-break space) and Copilot, Codex, Antigravity.
        for prompt in ["❯\u{a0}", "┃ ", "› ", "> "] {
            assert!(empty(prompt, false), "{prompt:?}");
            assert!(!empty(prompt, true), "text behind the cursor");
        }
        for other in ["❯ fix", "  ", "", "$ ", "! ", ">"] {
            assert!(!empty(other, false), "{other:?}");
        }
    }

    #[test]
    fn a_hidden_cursor_on_a_mark_is_a_list() {
        for list in ["❯ Deny — drop it", "❯ 1. Yes ", "> No, exit"] {
            assert!(is_choice(list), "{list}");
        }
        // An input: the cursor is behind the mark, or only a hint follows it.
        for input in ["", "  ", "fix it", "❯ ", "❯", "❯fix"] {
            assert!(!is_choice(input), "{input}");
        }
    }

    #[test]
    fn a_message_left_in_the_input_is_known_by_its_end() {
        for left in [
            "  </gf-message>",
            "</gf-message> ",
            "❯ [Pasted text #1 +20 lines]",
            "› [Pasted Content 2048 chars]",
            // Wrapped.
            "message>",
            ">",
        ] {
            assert!(ends_message(left), "{left:?}");
        }
        for other in ["❯ ", "> ", "", "› 1. Yes", "</gf-message> and mine", "a[0]"] {
            assert!(!ends_message(other), "{other:?}");
        }
    }

    #[test]
    fn a_draft_is_what_was_typed_and_not_taken_in() {
        let after = |keys: &[&[u8]], asking| {
            keys.iter()
                .fold(Draft::Empty, |draft, key| draft.typed(key, asking))
        };
        assert_eq!(after(&[b"f", b"i", b"x"], false), Draft::Text);
        assert_eq!(after(&[b"f", b"\r"], false), Draft::Submitted);
        assert_eq!(after(&[b"f", b"\r", b"g"], false), Draft::Text);
        assert_eq!(after(&[b"f", b"\x1b\r"], false), Draft::Text, "a new line");
        // Allowing a tool leaves the prompt as it was; other text does not.
        assert_eq!(after(&[b"\x1b[B", b"2", b"\r"], true), Draft::Empty);
        assert_eq!(after(&[b"y"], false), Draft::Text);
        assert_eq!(after(&[b"also"], true), Draft::Text);
    }
}
