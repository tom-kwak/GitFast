//! The shells of a repository tab: opened lazily, as many as wanted, and
//! listed right of the shown one once there are several (see [`list`]),
//! as VS Code's terminal panel does.

mod input;
mod list;
mod scrollbar;

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::{Element, Subscription, Task};
use iced_term::settings::{BackendSettings, FontSettings, Settings, ThemeSettings};
use iced_term::{
    ColorPalette, Command, Event, Foreground, Terminal, TerminalView, actions::Action,
};

use crate::{platform, theme::Tokens};

/// Clicks on the list and the panel header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Start another shell in the tab's folder and show it.
    New,
    /// Show this shell.
    Select(u64),
    /// Start a new shell in this line, where the last one failed.
    Reopen(u64),
    /// Close this shell (asks first while a program runs there).
    Close(u64),
    /// The shown shell was right-clicked: its menu.
    Menu,
    /// Copy this shell's selected text.
    Copy(u64),
    /// Paste the clipboard into this shell.
    Paste(u64),
    /// Clear this shell's scrollback and screen.
    Clear(u64),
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
    /// The shell ended, with its exit code when it gave one.
    Exited(Option<i32>),
}

/// After output, how long the list keeps asking what holds a shell: a
/// program that starts without printing shows up in that time.
const SETTLE: Duration = Duration::from_secs(2);

/// One shell and its line in the list.
pub struct Session {
    /// The live terminal's id; a new one when it is reopened.
    id: u64,
    /// The shell program's name (`zsh`, `powershell`).
    shell: String,
    term: Option<Terminal>,
    /// What the shell last set as its title (OSC 0/2).
    title: Option<String>,
    exit_code: Option<i32>,
    foreground: Foreground,
    /// Output it printed while another shell was shown.
    unseen: bool,
    last_output: Option<Instant>,
}

impl Session {
    /// Its name in the list: the program it runs, else the shell (as
    /// VS Code's `${process}`).
    pub fn name(&self) -> String {
        match self.job() {
            Job::Running(Some(program)) => program,
            Job::Exited(Some(code)) if code != 0 => format!("{} · exit {code}", self.shell),
            _ => self.shell.clone(),
        }
    }

    /// The hover text of its line: the title the shell set (often its
    /// folder), and how it ended.
    pub fn hint(&self) -> String {
        let title = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        match (title, self.job()) {
            (_, Job::Exited(Some(code))) => format!("{} exited with {code}", self.shell),
            (_, Job::Exited(None)) => format!("{} ended", self.shell),
            (Some(title), _) => title.to_owned(),
            (None, _) => self.shell.clone(),
        }
    }

    pub fn job(&self) -> Job {
        if self.term.is_none() {
            return Job::Exited(self.exit_code);
        }
        match &self.foreground {
            Foreground::Shell => Job::Idle,
            Foreground::Program(name) => Job::Running(name.clone()),
            Foreground::Unknown => Job::Alive,
        }
    }
}

/// The gap between the shell and the list of shells.
pub use list::GAP_OUTSIDE as LIST_GAP;

#[derive(Default)]
pub struct State {
    pub visible: bool,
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
}

/// `layout`: the widget size the shell will get, when known.
fn start(launch: &Launch<'_>, layout: Option<iced::Size<f32>>) -> std::io::Result<Terminal> {
    let Launch {
        directory,
        tokens,
        scrollback,
        option_as_meta,
    } = *launch;
    static NEXT: AtomicU64 = AtomicU64::new(1);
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
            .collect(),
            ..BackendSettings::default()
        },
        font: font(tokens),
        theme: ThemeSettings::new(Box::new(palette(tokens))),
    };
    let mut term = Terminal::new(NEXT.fetch_add(1, Ordering::Relaxed), settings)?;
    term.set_option_as_meta(option_as_meta);
    Ok(term)
}

impl State {
    /// Shows the panel, starting the tab's first shell if it has none.
    pub fn open(&mut self, launch: &Launch<'_>) -> Task<crate::app::Message> {
        self.visible = true;
        if self.sessions.is_empty() {
            return self.spawn(launch);
        }
        self.focus()
    }

    /// Starts another shell in `directory` and shows it.
    pub fn spawn(&mut self, launch: &Launch<'_>) -> Task<crate::app::Message> {
        self.visible = true;
        match start(launch, self.next_layout(launch.tokens)) {
            Ok(term) => {
                let id = term.id;
                self.sessions.push(Session {
                    id,
                    shell: platform::shell_name(),
                    term: Some(term),
                    title: None,
                    exit_code: None,
                    foreground: Foreground::Shell,
                    unseen: false,
                    last_output: None,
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

    /// Starts a new shell in the line `id`, whose shell exited.
    pub fn reopen(&mut self, id: u64, launch: &Launch<'_>) -> Task<crate::app::Message> {
        let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return Task::none();
        };
        if session.term.is_some() {
            return self.select(id);
        }
        let layout = self.next_layout(launch.tokens);
        let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return Task::none();
        };
        match start(launch, layout) {
            Ok(term) => {
                session.id = term.id;
                session.term = Some(term);
                session.title = None;
                session.exit_code = None;
                session.foreground = Foreground::Shell;
                self.status = None;
                let id = session.id;
                self.select(id)
            }
            Err(error) => {
                self.status = Some(format!("Could not open shell: {error}"));
                Task::none()
            }
        }
    }

    /// The size a new shell's widget will have: the shown one's, less the
    /// list when this shell makes it appear. A shell started at its real
    /// size draws its prompt (and a program run at once) for it, not for
    /// 80 x 50 until the widget is first laid out.
    fn next_layout(&self, t: &Tokens) -> Option<iced::Size<f32>> {
        let mut size = self.shown()?.term.as_ref()?.layout_size()?;
        if !self.list_shown() {
            size.width -= list::width(t);
        }
        Some(size)
    }

    /// Shows the shell `id`.
    pub fn select(&mut self, id: u64) -> Task<crate::app::Message> {
        if !self.owns(id) {
            return Task::none();
        }
        let previous = self.selected.replace(id);
        for s in &mut self.sessions {
            if s.id == id {
                s.unseen = false;
                // Its grid moved on while hidden (and its copy was let go):
                // take it as it is now, before it is drawn.
                if let Some(term) = &mut s.term {
                    term.refresh();
                }
            } else if Some(s.id) == previous
                && let Some(term) = &mut s.term
            {
                // Hidden shells keep no drawing copy of their scrollback.
                term.release_snapshot();
            }
        }
        self.focus()
    }

    /// Shows the shell above (`back`) or below the shown one, wrapping
    /// around, and scrolls the shells to it.
    pub fn cycle(&mut self, back: bool) -> Task<crate::app::Message> {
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
                let _ = self.select(next);
            }
        }
        if self.sessions.is_empty() {
            self.visible = false;
        }
        !self.sessions.is_empty()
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

    /// Whether the shell `id` is one of this tab's (its shell may have exited).
    pub fn owns(&self, id: u64) -> bool {
        self.sessions.iter().any(|s| s.id == id)
    }

    pub fn focus(&self) -> Task<crate::app::Message> {
        self.shown()
            .and_then(|s| s.term.as_ref())
            .filter(|_| self.visible)
            .map_or_else(Task::none, |s| TerminalView::focus(s.widget_id().clone()))
    }

    pub fn widget_id(&self) -> Option<&iced::widget::Id> {
        self.shown()
            .and_then(|s| s.term.as_ref())
            .map(Terminal::widget_id)
    }

    /// The shown shell's id, while it runs.
    pub fn id(&self) -> Option<u64> {
        self.shown().filter(|s| s.term.is_some()).map(|s| s.id)
    }

    /// Why the shown shell is not there: it could not start, or how it ended.
    pub fn ended(&self) -> String {
        self.status
            .clone()
            .or_else(|| self.shown().map(Session::hint))
            .unwrap_or_else(|| "Shell exited".to_owned())
    }

    /// The shown shell's id, running or not.
    pub fn selected(&self) -> Option<u64> {
        self.selected
    }

    /// The shown shell, with its scroll position on the right once it has history.
    pub fn view(&self, interactive: bool, t: &Tokens) -> Option<Element<'_, Event>> {
        self.shown().and_then(|s| s.term.as_ref()).map(|s| {
            iced::widget::row![
                input::view(s, interactive),
                scrollbar::view(s.id, s.scroll_position(), t.dim)
            ]
            .into()
        })
    }

    /// The list of shells, newest last, while there are several.
    pub fn list<'a>(&'a self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        self.list_shown()
            .then(|| list::view(t, &self.sessions, self.selected))
    }

    /// The panel header's buttons (another shell, close the shown one).
    pub fn actions<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        list::actions(t, self.selected)
    }

    /// The panel title: with one shell, what it runs (`TERMINAL · zsh`).
    pub fn title(&self) -> String {
        match self.shown().filter(|_| !self.list_shown()) {
            Some(s) => format!("TERMINAL · {}", s.name()),
            None => "TERMINAL".to_owned(),
        }
    }

    pub fn subscriptions(&self) -> impl Iterator<Item = Subscription<Event>> + '_ {
        self.sessions
            .iter()
            .filter_map(|s| s.term.as_ref().map(Terminal::subscription))
    }

    pub fn needs_paint(&self) -> bool {
        self.visible && self.dirty && self.id().is_some()
    }

    /// Takes the shown shell's grid for drawing now (tests).
    #[cfg(test)]
    fn paint_now(&mut self) {
        self.dirty = true;
        self.paint();
    }

    pub fn paint(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let selected = self.selected;
        if let Some(term) = self
            .sessions
            .iter_mut()
            .find(|s| Some(s.id) == selected)
            .and_then(|s| s.term.as_mut())
        {
            term.handle(Command::ProxyToBackend(
                iced_term::BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Wakeup),
            ));
        }
    }

    /// Whether a shell printed lately: what holds it may change without
    /// another word from it (a program that starts silently).
    pub fn settling(&self, now: Instant) -> bool {
        self.sessions.iter().any(|s| {
            s.term.is_some()
                && s.last_output
                    .is_some_and(|at| now.duration_since(at) < SETTLE)
        })
    }

    /// Asks each live shell what holds it now. Returns whether a shell changed.
    pub fn refresh(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for s in &mut self.sessions {
            let Some(term) = &s.term else { continue };
            let foreground = term.foreground();
            if foreground != s.foreground {
                s.foreground = foreground;
                changed = true;
            }
            if s.last_output
                .is_some_and(|at| now.duration_since(at) >= SETTLE)
            {
                s.last_output = None;
            }
        }
        changed
    }

    /// Hands a shell's event or input to it. When the shell ended on its
    /// own with status 0 (`exit`) its line goes, as in VS Code; then this
    /// returns whether another shell is left. A shell that failed stays
    /// with its exit code.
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
                session.last_output = Some(Instant::now());
                if let Some(term) = &session.term {
                    session.foreground = term.foreground();
                }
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
            BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::ChildExit(code)) => {
                session.exit_code = Some(*code);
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

        let term = session.term.as_mut()?;
        if term.handle(Command::ProxyToBackend(cmd)) != Action::Shutdown {
            if !shown {
                term.release_snapshot();
            }
            return None;
        }
        session.term = None;
        session.last_output = None;
        (session.exit_code == Some(0)).then(|| self.close(id))
    }

    /// The visible screen of shell `id` (tests).
    #[cfg(test)]
    pub fn screen_text(&self, id: u64) -> String {
        self.session(id)
            .and_then(|s| s.term.as_ref())
            .map(Terminal::screen_text)
            .unwrap_or_default()
    }

    /// Lines of scrollback shell `id` holds now (tests).
    #[cfg(test)]
    pub fn history_lines(&mut self, id: u64) -> usize {
        let Some(term) = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id)
            .and_then(|s| s.term.as_mut())
        else {
            return 0;
        };
        term.refresh();
        term.scroll_position().history
    }

    /// Whether ⌥ + a key is Meta in each open shell from now on.
    pub fn set_option_as_meta(&mut self, on: bool) {
        for term in self.sessions.iter_mut().filter_map(|s| s.term.as_mut()) {
            term.set_option_as_meta(on);
        }
    }

    /// The selected text of shell `id`.
    pub fn selection(&self, id: u64) -> Option<String> {
        self.session(id)?.term.as_ref()?.selection()
    }

    /// Whether the shown shell runs a program that takes mouse clicks
    /// itself (its right-click is the program's, not gf's menu).
    pub fn mouse_reporting(&self) -> bool {
        self.shown()
            .and_then(|s| s.term.as_ref())
            .is_some_and(Terminal::mouse_reporting)
    }

    /// Keeps `lines` of scrollback in each open shell from now on.
    pub fn set_scrollback(&mut self, lines: usize) {
        let selected = self.selected;
        for s in &mut self.sessions {
            let Some(term) = &mut s.term else { continue };
            term.set_scrollback(lines);
            if Some(s.id) != selected {
                term.release_snapshot();
            }
        }
    }

    pub fn restyle(&mut self, t: &Tokens) {
        let selected = self.selected;
        for s in &mut self.sessions {
            let Some(term) = &mut s.term else { continue };
            term.handle(Command::ChangeTheme(Box::new(palette(t))));
            term.handle(Command::ChangeFont(font(t)));
            if Some(s.id) != selected {
                term.release_snapshot();
            }
        }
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

    fn event(e: AlacrittyEvent) -> BackendCommand {
        BackendCommand::ProcessAlacrittyEvent(e)
    }

    fn launch<'a>(directory: &'a Path, tokens: &'a Tokens) -> Launch<'a> {
        Launch {
            directory,
            tokens,
            scrollback: gf_config::DEFAULT_SCROLLBACK,
            option_as_meta: false,
        }
    }

    fn three_shells() -> (State, Vec<u64>) {
        let tokens = crate::theme::preset("gf-dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.open(&launch(dir.path(), &tokens));
        let _ = state.spawn(&launch(dir.path(), &tokens));
        let _ = state.spawn(&launch(dir.path(), &tokens));
        let ids = state.sessions.iter().map(|s| s.id).collect();
        (state, ids)
    }

    #[test]
    fn shells_draw_text_one_point_below_the_app_and_follow_its_size() {
        let mut tokens = crate::theme::preset("gf-dark");
        tokens.font_size = 13.0;
        assert!((font(&tokens).size - 12.0).abs() < f32::EPSILON);
        tokens.font_size = 16.0;
        assert!((font(&tokens).size - 15.0).abs() < f32::EPSILON);
    }

    #[test]
    fn each_new_shell_is_listed_by_its_program_and_shown() {
        let (state, ids) = three_shells();
        assert_eq!(ids.len(), 3);
        assert_eq!(state.selected(), Some(ids[2]));
        let shell = platform::shell_name();
        let names: Vec<String> = state.sessions.iter().map(Session::name).collect();
        assert_eq!(names, [shell.clone(), shell.clone(), shell]);
        assert!(state.visible);
    }

    #[test]
    fn arrows_walk_the_shells_around_and_closing_shows_the_next_one() {
        let (mut state, ids) = three_shells();
        let _ = state.cycle(false);
        assert_eq!(state.selected(), Some(ids[0]), "wraps past the last");
        let _ = state.cycle(true);
        assert_eq!(state.selected(), Some(ids[2]), "wraps before the first");
        let _ = state.select(ids[1]);
        assert!(state.close(ids[1]));
        assert_eq!(
            state.selected(),
            Some(ids[2]),
            "the shell below takes its place"
        );
        assert!(state.close(ids[2]));
        assert_eq!(
            state.selected(),
            Some(ids[0]),
            "or the one above at the end"
        );
        assert!(!state.close(ids[0]));
        assert_eq!(state.selected(), None);
        assert!(!state.visible, "no shell left: back to gf's prompt");
    }

    #[test]
    fn a_line_shows_new_output_and_how_its_shell_exited() {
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
        let _ = state.select(ids[0]);
        assert!(!state.session(ids[0]).expect("shell").unseen);
        let later = Instant::now() + SETTLE;
        state.refresh(later);
        assert!(!state.settling(later));

        // A failed shell stays, with its code.
        state.update(ids[1], event(AlacrittyEvent::ChildExit(2)));
        assert_eq!(state.update(ids[1], event(AlacrittyEvent::Exit)), None);
        let line = state.session(ids[1]).expect("line stays");
        assert_eq!(line.job(), Job::Exited(Some(2)));
        assert_eq!(line.name(), format!("{shell} · exit 2"));
        assert!(!state.settling(later));

        // `exit`: the line goes, as in VS Code; the last one closes the panel.
        state.update(ids[0], event(AlacrittyEvent::ChildExit(0)));
        assert_eq!(
            state.update(ids[0], event(AlacrittyEvent::Exit)),
            Some(true)
        );
        assert!(state.session(ids[0]).is_none());
        state.close(ids[1]);
        state.update(ids[2], event(AlacrittyEvent::ChildExit(0)));
        assert_eq!(
            state.update(ids[2], event(AlacrittyEvent::Exit)),
            Some(false)
        );
        assert!(!state.visible);
    }

    #[test]
    fn the_list_shows_with_a_second_shell_and_the_title_names_a_lone_one() {
        let tokens = crate::theme::preset("gf-dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.open(&launch(dir.path(), &tokens));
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
                .as_ref()
                .expect("live")
                .scroll_position()
                .screen
        };
        assert!(screen(&state, ids[2]) > 1, "the shown shell keeps its grid");
        assert_eq!(screen(&state, ids[0]), 1, "a hidden shell keeps none");
        assert_eq!(screen(&state, ids[1]), 1);
        // Output reaching a hidden shell does not bring the copy back.
        state.update(ids[0], BackendCommand::Write(b"echo hi\r".to_vec()));
        assert_eq!(screen(&state, ids[0]), 1);
        let _ = state.select(ids[0]);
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
        let tokens = crate::theme::preset("gf-dark");
        let dir = tempfile::tempdir().expect("dir");
        let mut state = State::default();
        let _ = state.open(&Launch {
            directory: dir.path(),
            tokens: &tokens,
            scrollback: 300,
            option_as_meta: false,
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
                .as_ref()
                .expect("live")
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

    #[test]
    fn marks_tell_the_prompt_a_program_and_a_failed_exit() {
        let t = crate::theme::preset("gf-dark");
        let mark = |job| list::mark(&t, &job);
        assert_eq!(mark(Job::Idle), ("❯", t.dim));
        assert_eq!(mark(Job::Running(Some("vim".into()))), ("●", t.accent()));
        assert_eq!(mark(Job::Exited(Some(0))), ("✕", t.dim));
        assert_eq!(mark(Job::Exited(Some(130))), ("✕", t.error()));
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
