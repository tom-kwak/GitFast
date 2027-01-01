use crate::actions::Action;
use crate::graphics::{self, GraphicsPty, SharedImages};
use crate::status::SharedStatus;
use crate::settings::BackendSettings;
use alacritty_terminal::event::{
    Event, EventListener, Notify, OnResize, WindowSize,
};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Indexed, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{
    self, cell::{Cell, Flags}, test::TermSize, viewport_to_point, Term, TermMode,
};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use alacritty_terminal::{tty, Grid};
use iced::keyboard::Modifiers;
use iced_core::Size;
use std::borrow::Cow;
use std::cmp::min;
use std::io::Result;
use std::sync::Arc;
use tokio::sync::mpsc;

const URL_REGEX: &str = r#"(ipfs:|ipns:|magnet:|mailto:|gemini://|gopher://|https://|http://|news:|file://|git://|ssh:|ftp://)[^\u{0000}-\u{001F}\u{007F}-\u{009F}<>"\s{-}\^⟨⟩`]+"#;

#[derive(Debug, Clone)]
pub enum Command {
    Write(Vec<u8>),
    Paste(String),
    Scroll(i32),
    Wheel(i32, Point, Modifiers),
    Resize(Option<Size<f32>>, Option<Size<f32>>),
    SelectStart(SelectionType, (f32, f32)),
    SelectUpdate((f32, f32)),
    ProcessLink(LinkAction, Point),
    MouseReport(MouseButton, Modifiers, Point, bool),
    /// Drops the scrollback, the selection and, outside full-screen
    /// programs, the screen above the cursor's line (⌘K).
    Clear,
    /// gf patch: tells the program in the terminal that the screen is a
    /// line shorter, without touching the grid. With [`Command::RedrawEnd`]
    /// a moment later it makes a program redraw its whole screen at the
    /// same size, as dragging the panel's height would.
    RedrawStart,
    /// gf patch: tells the program the terminal's real size again.
    RedrawEnd,
    ProcessAlacrittyEvent(Event),
}

#[derive(Debug, Clone)]
pub enum MouseMode {
    Sgr,
    Normal(bool),
}

impl From<TermMode> for MouseMode {
    fn from(term_mode: TermMode) -> Self {
        if term_mode.contains(TermMode::SGR_MOUSE) {
            MouseMode::Sgr
        } else if term_mode.contains(TermMode::UTF8_MOUSE) {
            MouseMode::Normal(true)
        } else {
            MouseMode::Normal(false)
        }
    }
}

#[derive(Debug, Clone)]
pub enum MouseButton {
    LeftButton = 0,
    MiddleButton = 1,
    RightButton = 2,
    LeftMove = 32,
    MiddleMove = 33,
    RightMove = 34,
    NoneMove = 35,
    ScrollUp = 64,
    ScrollDown = 65,
    Other = 99,
}

#[derive(Debug, Clone)]
pub enum LinkAction {
    Clear,
    Hover,
    Open,
}

#[derive(Clone, Copy, Debug)]
pub struct TerminalSize {
    /// The font's cell, unrounded: the grid is drawn and hit-tested with
    /// it, so the columns line up with the glyphs across the whole width.
    pub cell_width: f32,
    pub cell_height: f32,
    num_cols: u16,
    num_lines: u16,
    layout_width: f32,
    layout_height: f32,
    /// Whether the widget has said how big it is. Until then a font
    /// change keeps the starting grid instead of fitting it to a made-up
    /// layout (which gave a new shell 11 columns for its first prompt).
    layout_known: bool,
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            cell_width: 1.0,
            cell_height: 1.0,
            num_cols: 80,
            num_lines: 50,
            layout_width: 80.0,
            layout_height: 50.0,
            layout_known: false,
        }
    }
}

impl TerminalSize {
    /// The grid `layout` holds in cells of `cell`, if any cell fits.
    fn fitting(layout: Size<f32>, cell: Size<f32>) -> Option<Self> {
        let cols = (layout.width / cell.width).floor() as u16;
        let lines = (layout.height / cell.height).floor() as u16;
        (cols > 0 && lines > 0).then_some(Self {
            cell_width: cell.width,
            cell_height: cell.height,
            num_cols: cols,
            num_lines: lines,
            layout_width: layout.width,
            layout_height: layout.height,
            layout_known: true,
        })
    }
}

impl Dimensions for TerminalSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn columns(&self) -> usize {
        self.num_cols as usize
    }

    fn last_column(&self) -> Column {
        Column(self.num_cols as usize - 1)
    }

    fn bottommost_line(&self) -> Line {
        Line(self.num_lines as i32 - 1)
    }

    fn screen_lines(&self) -> usize {
        self.num_lines as usize
    }
}

impl From<TerminalSize> for WindowSize {
    fn from(size: TerminalSize) -> Self {
        Self {
            num_lines: size.num_lines,
            num_cols: size.num_cols,
            cell_width: size.cell_width.round() as u16,
            cell_height: size.cell_height.round() as u16,
        }
    }
}

fn scrollback_config(lines: usize) -> term::Config {
    term::Config {
        scrolling_history: lines,
        kitty_keyboard: true,
        ..term::Config::default()
    }
}

pub struct Backend {
    term: Arc<FairMutex<Term<EventProxy>>>,
    size: TerminalSize,
    notifier: Notifier,
    last_content: RenderableContent,
    pub(crate) url_regex: RegexSearch,
    /// gf patch: the text being looked for, marked on screen.
    find: Option<regex::Regex>,
    /// gf patch: see `crate::graphics`.
    images: SharedImages,
    status: SharedStatus,
    watch: crate::foreground::Watch,
}

/// gf patch: the line a program's cursor is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorLine {
    /// What is left of the cursor.
    pub before: String,
    /// Whether there is text from the cursor on, other than the pale hint
    /// that programs show in an empty input.
    pub written: bool,
    /// The program hides the terminal's cursor and draws its own: an inverse
    /// cell, as Claude Code does.
    pub drawn: bool,
}

/// The cursor that a program draws itself: the only inverse cell of the
/// lowest line that has any.
fn drawn_cursor<T>(term: &Term<T>) -> Option<CursorLine> {
    let grid = term.grid();
    let columns = grid.columns();
    let inverse = |line: Line| {
        (0..columns).filter(move |&c| grid[line][Column(c)].flags.contains(Flags::INVERSE))
    };
    let last = grid.screen_lines() as i32 - 1;
    let line = (0..=last).rev().map(Line).find(|&line| inverse(line).next().is_some())?;
    let mut cells = inverse(line);
    let (Some(column), None) = (cells.next(), cells.next()) else {
        return None;
    };
    let row = &grid[line];
    let on_text = !row[Column(column)].c.is_whitespace();
    let behind = (column + 1..columns)
        .map(|c| &row[Column(c)])
        .any(|cell| !cell.c.is_whitespace() && !is_pale(cell));
    let below = goes_on_below(term, line).unwrap_or_else(|| {
        line.0 < last
            && (0..columns).any(|c| !grid[Line(line.0 + 1)][Column(c)].c.is_whitespace())
    });
    Some(CursorLine {
        before: (0..column).map(|c| row[Column(c)].c).collect(),
        written: on_text || behind || below,
        drawn: true,
    })
}

/// Whether an input with the cursor on `line` has text in the lines below it,
/// down to its frame. `None` when no frame follows.
fn goes_on_below<T>(term: &Term<T>, line: Line) -> Option<bool> {
    let grid = term.grid();
    let mut text = false;
    for below in line.0 + 1..grid.screen_lines() as i32 {
        let row = &grid[Line(below)];
        let cells = (0..grid.columns()).map(|c| &row[Column(c)]);
        let mut cells = cells.filter(|cell| !cell.c.is_whitespace()).peekable();
        if cells.peek().is_some_and(|cell| ('\u{2500}'..='\u{257f}').contains(&cell.c)) {
            return Some(text);
        }
        text |= cells.any(|cell| !is_pale(cell));
    }
    None
}

/// Whether a cell's text is faint or gray, as a hint in an empty input is.
fn is_pale(cell: &Cell) -> bool {
    /// How far the parts of a gray may be apart: some are bluish.
    const TINT: u8 = 24;
    if cell.flags.contains(Flags::DIM) {
        return true;
    }
    match cell.fg {
        Color::Named(NamedColor::BrightBlack) | Color::Indexed(8 | 232..=255) => true,
        Color::Spec(Rgb { r, g, b }) => {
            let (low, high) = (r.min(g).min(b), r.max(g).max(b));
            high - low <= TINT && high < 0xd0
        },
        _ => false,
    }
}

fn paste_bytes(text: String, mode: TermMode) -> Vec<u8> {
    if !mode.contains(TermMode::BRACKETED_PASTE) {
        return text.into_bytes();
    }
    // Clipboard text must not terminate the bracket or interrupt the reader.
    let mut bytes = b"\x1b[200~".to_vec();
    bytes.extend(text.bytes().filter(|b| !matches!(b, 0x1b | 0x03)));
    bytes.extend_from_slice(b"\x1b[201~");
    bytes
}

impl Backend {
    pub fn new(
        id: u64,
        pty_event_proxy_sender: mpsc::Sender<Event>,
        settings: BackendSettings,
        cell: Size<f32>,
    ) -> Result<Self> {
        let scrollback = settings.scrollback;
        let pty_config = tty::Options {
            shell: Some(tty::Shell::new(settings.program, settings.args)),
            working_directory: settings.working_directory,
            env: settings.env,
            ..tty::Options::default()
        };

        let config = scrollback_config(scrollback);
        let terminal_size = settings
            .layout
            .and_then(|layout| TerminalSize::fitting(layout, cell))
            .unwrap_or_default();
        let pty = tty::new(&pty_config, terminal_size.into(), id)?;
        let watch = crate::foreground::Watch::new(&pty);

        let event_proxy = EventProxy(pty_event_proxy_sender);

        let term = Term::new(config, &terminal_size, event_proxy.clone());

        let mut initial_content = RenderableContent::default();
        initial_content.sync(&term, terminal_size);

        let term = Arc::new(FairMutex::new(term));

        let images = SharedImages::default();
        let status = SharedStatus::default();
        let pty = GraphicsPty::new(
            pty,
            event_proxy.clone(),
            images.clone(),
            status.clone(),
        );
        let pty_event_loop =
            EventLoop::new(term.clone(), event_proxy, pty, false, false)?;

        let notifier = Notifier(pty_event_loop.channel());

        let _ = pty_event_loop.spawn();

        Ok(Self {
            term: term.clone(),
            size: terminal_size,
            notifier,
            last_content: initial_content,
            url_regex: RegexSearch::new(URL_REGEX).expect("invalid url regexp"),
            find: None,
            images,
            status,
            watch,
        })
    }

    pub fn foreground(&self) -> crate::foreground::Foreground {
        self.watch.foreground()
    }

    /// What its program last said it does (OSC 7501).
    pub fn program_status(&self) -> Option<crate::ProgramStatus> {
        self.status.status()
    }

    /// How far its program says it is (OSC 9;4).
    pub fn progress(&self) -> Option<crate::Progress> {
        self.status.progress()
    }

    /// Forgets that: its program may be gone without taking it back.
    pub fn clear_progress(&self) {
        self.status.clear_progress();
    }

    /// How the shell's last command ended (OSC 133).
    pub fn last_command(&self) -> Option<crate::Ended> {
        self.status.last_command()
    }

    /// Forgets both: the program is gone, maybe without clearing them.
    pub fn clear_program_status(&self) {
        self.status.clear_program();
    }

    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        self.watch.cwd()
    }

    pub fn handle(&mut self, cmd: Command) -> Action {
        let mut action = Action::default();
        let mut url = None;
        let term = self.term.clone();
        let mut term = term.lock();
        match cmd {
            Command::ProcessAlacrittyEvent(event) => {
                match event {
                    Event::Exit => {
                        action = Action::Shutdown;
                    },
                    Event::Title(title) => {
                        action = Action::ChangeTitle(title);
                    },
                    Event::PtyWrite(pty) => {
                        self.notifier.notify(pty.into_bytes())
                    },
                    _ => {},
                };
            },
            Command::Write(input) => {
                self.write(input);
                term.scroll_display(Scroll::Bottom);
            },
            Command::Paste(text) => {
                self.write(paste_bytes(text, *term.mode()));
                term.scroll_display(Scroll::Bottom);
            },
            Command::Wheel(lines, point, modifiers) => {
                if term.mode().intersects(TermMode::MOUSE_MODE) && !modifiers.shift() {
                    for _ in 0..lines.unsigned_abs() {
                        let button = if lines > 0 { MouseButton::ScrollUp } else { MouseButton::ScrollDown };
                        self.process_mouse_report(*term.mode(), button, modifiers, point, true);
                    }
                } else {
                    self.scroll(&mut term, lines);
                }
            },
            Command::Scroll(delta) => {
                self.scroll(&mut term, delta);
            },
            Command::Resize(layout_size, font_measure) => {
                self.resize(&mut term, layout_size, font_measure);
            },
            Command::SelectStart(selection_type, (x, y)) => {
                self.start_selection(&mut term, selection_type, x, y);
            },
            Command::SelectUpdate((x, y)) => {
                self.update_selection(&mut term, x, y);
            },
            Command::ProcessLink(link_action, point) => {
                url = self.process_link_action(&term, link_action, point);
            },
            Command::MouseReport(button, modifiers, point, pressed) => {
                self.process_mouse_report(*term.mode(), button, modifiers, point, pressed);
            },
            Command::Clear => {
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
                // As iTerm2's Clear Buffer: the cursor's line (the prompt)
                // moves to the top and everything else goes. Nothing is
                // sent to the shell, so a running program is not disturbed.
                if !term.mode().contains(TermMode::ALT_SCREEN) {
                    let screen = term.screen_lines() as i32;
                    let grid = term.grid_mut();
                    let line = grid.cursor.point.line.0.clamp(0, screen - 1);
                    grid.scroll_up(&(Line(0)..Line(screen)), line as usize);
                    grid.reset_region(Line(1)..);
                    grid.cursor.point.line = Line(0);
                }
                term.grid_mut().clear_history();
            },
            // A program redraws only when the size really changes (Node
            // ignores a SIGWINCH at the same size), so the PTY gets a line
            // less and then its own size again; the grid keeps its size.
            Command::RedrawStart => {
                if self.size.num_lines > 1 {
                    let mut size: WindowSize = self.size.into();
                    size.num_lines -= 1;
                    self.notifier.on_resize(size);
                }
            },
            Command::RedrawEnd => {
                self.notifier.on_resize(self.size.into());
            },
        };

        drop(term);
        if let Some(url) = url {
            let _ = open::that(url);
        }
        action
    }

    fn process_link_action(
        &mut self,
        terminal: &Term<EventProxy>,
        link_action: LinkAction,
        point: Point,
    ) -> Option<String> {
        match link_action {
            LinkAction::Hover => {
                self.last_content.hovered_hyperlink =
                    self.regex_match_at(terminal, point);
            },
            LinkAction::Clear => {
                self.last_content.hovered_hyperlink = None;
            },
            LinkAction::Open => {
                // A wrapped URL can extend beyond the viewport. Resolve it in
                // the live grid so a stale highlight cannot open changed text.
                let range = self.regex_match_at(terminal, point)?;
                return Some(url_text(terminal.grid(), &range));
            },
        }
        None
    }

    fn process_mouse_report(
        &self,
        mode: TermMode,
        button: MouseButton,
        modifiers: Modifiers,
        point: Point,
        pressed: bool,
    ) {
        let mut mods = 0;
        if modifiers.contains(Modifiers::SHIFT) {
            mods += 4;
        }
        if modifiers.contains(Modifiers::ALT) {
            mods += 8;
        }
        if modifiers.contains(Modifiers::CTRL) {
            mods += 16;
        }

        match MouseMode::from(mode) {
            MouseMode::Sgr => {
                self.sgr_mouse_report(point, button as u8 + mods, pressed)
            },
            MouseMode::Normal(is_utf8) => {
                if pressed {
                    self.normal_mouse_report(
                        point,
                        button as u8 + mods,
                        is_utf8,
                    )
                } else {
                    self.normal_mouse_report(point, 3 + mods, is_utf8)
                }
            },
        }
    }

    fn sgr_mouse_report(&self, point: Point, button: u8, pressed: bool) {
        let c = if pressed { 'M' } else { 'm' };

        let msg = format!(
            "\x1b[<{};{};{}{}",
            button,
            point.column + 1,
            point.line + 1,
            c
        );

        self.notifier.notify(msg.as_bytes().to_vec());
    }

    fn normal_mouse_report(&self, point: Point, button: u8, is_utf8: bool) {
        let Point { line, column } = point;
        let max_point = if is_utf8 { 2015 } else { 223 };

        if line >= max_point || column >= max_point {
            return;
        }

        let mut msg = vec![b'\x1b', b'[', b'M', 32 + button];

        let mouse_pos_encode = |pos: usize| -> Vec<u8> {
            let pos = 32 + 1 + pos;
            let first = 0xC0 + pos / 64;
            let second = 0x80 + (pos & 63);
            vec![first as u8, second as u8]
        };

        if is_utf8 && column >= Column(95) {
            msg.append(&mut mouse_pos_encode(column.0));
        } else {
            msg.push(32 + 1 + column.0 as u8);
        }

        if is_utf8 && line >= 95 {
            msg.append(&mut mouse_pos_encode(line.0 as usize));
        } else {
            msg.push(32 + 1 + line.0 as u8);
        }

        self.notifier.notify(msg);
    }

    fn start_selection(
        &mut self,
        terminal: &mut Term<EventProxy>,
        selection_type: SelectionType,
        x: f32,
        y: f32,
    ) {
        let location = Self::selection_point(
            x,
            y,
            &self.size,
            terminal.grid().display_offset(),
        );
        terminal.selection = Some(Selection::new(
            selection_type,
            location,
            self.selection_side(x),
        ));
    }

    fn update_selection(
        &mut self,
        terminal: &mut Term<EventProxy>,
        x: f32,
        y: f32,
    ) {
        let display_offset = terminal.grid().display_offset();
        if let Some(ref mut selection) = terminal.selection {
            let location =
                Self::selection_point(x, y, &self.size, display_offset);
            selection.update(location, self.selection_side(x));
        }
    }

    pub fn selection_point(
        x: f32,
        y: f32,
        terminal_size: &TerminalSize,
        display_offset: usize,
    ) -> Point {
        let col = (x.max(0.0) / terminal_size.cell_width) as usize;
        let col = min(Column(col), Column(terminal_size.num_cols as usize - 1));

        let line = (y.max(0.0) / terminal_size.cell_height) as usize;
        let line = min(line, terminal_size.num_lines as usize - 1);

        viewport_to_point(display_offset, Point::new(line, col))
    }

    fn selection_side(&self, x: f32) -> Side {
        let cell_x = x.max(0.0) % self.size.cell_width;

        if cell_x > self.size.cell_width / 2.0 {
            Side::Right
        } else {
            Side::Left
        }
    }

    fn resize(
        &mut self,
        terminal: &mut Term<EventProxy>,
        layout_size: Option<Size<f32>>,
        font_measure: Option<Size<f32>>,
    ) {
        if let Some(size) = layout_size {
            self.size.layout_height = size.height;
            self.size.layout_width = size.width;
            self.size.layout_known = true;
        };

        if let Some(size) = font_measure {
            self.size.cell_height = size.height;
            self.size.cell_width = size.width;
        }
        if !self.size.layout_known {
            return;
        }

        let lines = (self.size.layout_height / self.size.cell_height).floor() as u16;
        let cols = (self.size.layout_width / self.size.cell_width).floor() as u16;
        let same = lines == self.size.num_lines && cols == self.size.num_cols;
        if lines > 0 && cols > 0 && !same {
            self.size.num_lines = lines;
            self.size.num_cols = cols;
            self.notifier.on_resize(self.size.into());
            terminal.resize(TermSize::new(
                self.size.num_cols as usize,
                self.size.num_lines as usize,
            ));
        }
    }

    fn write<I: Into<Cow<'static, [u8]>>>(&self, input: I) {
        self.notifier.notify(input);
    }

    fn scroll(&mut self, terminal: &mut Term<EventProxy>, delta_value: i32) {
        if delta_value != 0 {
            let scroll = Scroll::Delta(delta_value);
            if terminal
                .mode()
                .contains(TermMode::ALTERNATE_SCROLL | TermMode::ALT_SCREEN)
            {
                let line_cmd = if delta_value > 0 { b'A' } else { b'B' };
                let mut content = vec![];

                for _ in 0..delta_value.abs() {
                    content.push(0x1b);
                    content.push(if terminal.mode().contains(TermMode::APP_CURSOR) { b'O' } else { b'[' });
                    content.push(line_cmd);
                }

                self.notifier.notify(content);
            } else {
                terminal.grid_mut().scroll_display(scroll);
            }
        }
    }

    pub fn selectable_content(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .map(graphics::without_placeholders)
            .filter(|s| !s.is_empty())
    }

    pub fn sync(&mut self) {
        let term = self.term.clone();
        let term = term.lock();
        self.last_content.sync(&term, self.size);
        self.last_content.place(&self.images);
        self.last_content.matches = self
            .find
            .as_ref()
            .map(|regex| crate::find::visible(&term, regex))
            .unwrap_or_default();
    }

    /// gf patch: what [`Self::find`] looks for and what is marked on screen.
    pub fn set_find(&mut self, regex: Option<regex::Regex>) {
        self.find = regex;
    }

    /// gf patch: searches the scrollback and the screen (see `crate::find`).
    pub fn find(&mut self, seek: crate::find::Seek) -> crate::find::Found {
        match &self.find {
            Some(regex) => crate::find::find(&mut *self.term.lock(), regex, seek),
            None => crate::find::Found::default(),
        }
    }

    /// gf patch: see `crate::find::selected_line`.
    pub fn selected_line(&self) -> Option<String> {
        crate::find::selected_line(&*self.term.lock())
    }

    /// gf patch: keeps `lines` of scrollback from now on; fewer drops the
    /// oldest at once.
    pub fn set_scrollback(&mut self, lines: usize) {
        self.term.lock().set_options(scrollback_config(lines));
    }

    /// Releases the viewport cells of a hidden terminal until its next sync.
    pub fn release_snapshot(&mut self) {
        self.last_content.release();
    }

    /// The widget size the grid was last fitted to, once known.
    pub fn layout_size(&self) -> Option<Size<f32>> {
        self.size
            .layout_known
            .then(|| Size::new(self.size.layout_width, self.size.layout_height))
    }

    /// gf patch: see [`crate::Terminal::cursor_line`].
    pub fn cursor_line(&self) -> Option<CursorLine> {
        let term = self.term.lock();
        if !term.mode().contains(TermMode::SHOW_CURSOR) {
            return drawn_cursor(&term);
        }
        let grid = term.grid();
        let Point { line, column } = grid.cursor.point;
        let row = &grid[line];
        let behind = (column.0..grid.columns())
            .map(|c| &row[Column(c)])
            .any(|cell| !cell.c.is_whitespace() && !is_pale(cell));
        Some(CursorLine {
            before: (0..column.0).map(|c| row[Column(c)].c).collect(),
            // Without a frame, what is below may be a hint of the program's.
            written: behind || goes_on_below(&term, line).unwrap_or(false),
            drawn: false,
        })
    }

    /// gf patch: see [`crate::Terminal::hidden_cursor_text`].
    pub fn hidden_cursor_text(&self) -> Option<String> {
        let term = self.term.lock();
        if term.mode().contains(TermMode::SHOW_CURSOR) {
            return None;
        }
        let grid = term.grid();
        let Point { line, column } = grid.cursor.point;
        let cells = (column.0..grid.columns()).map(|c| &grid[line][Column(c)]);
        Some(cells.filter(|cell| !is_pale(cell)).map(|cell| cell.c).collect())
    }

    /// gf patch: see [`crate::Terminal::takes_paste`].
    pub fn takes_paste(&self) -> bool {
        self.term.lock().mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// The live screen as text, a line each with trailing spaces trimmed.
    pub fn screen_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let mut out = String::new();
        for line in 0..grid.screen_lines() as i32 {
            let row = &grid[Line(line)];
            let text: String = (0..grid.columns()).map(|c| row[Column(c)].c).collect();
            out.push_str(text.trim_end());
            out.push('\n');
        }
        out
    }

    pub fn renderable_content(&self) -> &RenderableContent {
        &self.last_content
    }

    /// Based on alacritty/src/display/hint.rs > regex_match_at
    /// Retrieve the match, if the specified point is inside the content matching the regex.
    fn regex_match_at(
        &mut self,
        terminal: &Term<EventProxy>,
        point: Point,
    ) -> Option<Match> {
        visible_regex_match_iter(terminal, &mut self.url_regex)
            .find(|rm| rm.contains(&point))
    }
}

/// Reads a freshly matched URL, including any wrapped rows outside the viewport.
fn url_text(grid: &Grid<Cell>, range: &Match) -> String {
    let start = *range.start();
    let end = *range.end();
    let mut url = String::from(grid[start].c);
    url.extend(
        grid.iter_from(start)
            .take_while(|indexed| indexed.point <= end)
            .map(|indexed| indexed.c),
    );
    url
}

/// Copied from alacritty/src/display/hint.rs:
/// Iterate over all visible regex matches.
fn visible_regex_match_iter<'a>(
    term: &'a Term<impl EventListener>,
    regex: &'a mut RegexSearch,
) -> impl Iterator<Item = Match> + 'a {
    let viewport_start = Line(-(term.grid().display_offset() as i32));
    let viewport_end = viewport_start + term.bottommost_line();
    let mut start =
        term.line_search_left(Point::new(viewport_start, Column(0)));
    let mut end = term.line_search_right(Point::new(viewport_end, Column(0)));
    start.line = start.line.max(viewport_start - 100);
    end.line = end.line.min(viewport_end + 100);

    RegexIter::new(start, end, Direction::Right, term, regex)
        .skip_while(move |rm| rm.end().line < viewport_start)
        .take_while(move |rm| rm.start().line <= viewport_end)
}

/// Drawing data for one viewport. Positions keep the live grid's coordinates
/// so scrolled cells still line up with selection and link ranges.
pub struct RenderableContent {
    cells: Vec<Cell>,
    pub display_offset: usize,
    pub history_size: usize,
    pub screen_lines: usize,
    pub cursor: Point,
    pub hovered_hyperlink: Option<Match>,
    pub selectable_range: Option<SelectionRange>,
    /// gf patch: the find matches on screen, in order.
    pub matches: Vec<Match>,
    /// gf patch: the images on screen.
    pub(crate) images: Vec<graphics::Placed>,
    /// gf patch: cells kept for images that gf does not have.
    pub(crate) missing_images: Vec<graphics::Piece>,
    pub terminal_mode: TermMode,
    pub terminal_size: TerminalSize,
}

impl Default for RenderableContent {
    fn default() -> Self {
        Self {
            cells: Vec::new(),
            display_offset: 0,
            history_size: 0,
            screen_lines: 0,
            cursor: Point::default(),
            hovered_hyperlink: None,
            selectable_range: None,
            matches: Vec::new(),
            images: Vec::new(),
            missing_images: Vec::new(),
            terminal_mode: TermMode::empty(),
            terminal_size: TerminalSize::default(),
        }
    }
}

impl RenderableContent {
    fn sync(&mut self, terminal: &Term<impl EventListener>, size: TerminalSize) {
        let grid = terminal.grid();
        let viewport_len = grid.screen_lines() * grid.columns();
        if self.cells.len() != viewport_len {
            self.cells = Vec::with_capacity(viewport_len);
        } else {
            self.cells.clear();
        }
        self.cells
            .extend(grid.display_iter().map(|indexed| indexed.cell.clone()));
        self.display_offset = grid.display_offset();
        self.history_size = grid.history_size();
        self.screen_lines = grid.screen_lines();
        self.cursor = grid.cursor.point;
        self.selectable_range = terminal
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(terminal));
        self.terminal_mode = *terminal.mode();
        self.terminal_size = size;
    }

    /// Finds the images the copied cells show.
    fn place(&mut self, images: &SharedImages) {
        let cells = self.display_iter().map(|i| (i.point, i.cell));
        let mut pieces = graphics::pieces(cells);
        self.images.clear();
        if !pieces.is_empty() {
            let images = images.lock();
            self.images
                .extend(pieces.iter().filter_map(|piece| images.placed(piece)));
            pieces.retain(|piece| !images.knows(piece));
        }
        self.missing_images = pieces;
    }

    fn release(&mut self) {
        self.cells = Vec::new();
        self.images = Vec::new();
        self.missing_images = Vec::new();
        self.display_offset = 0;
        self.history_size = 0;
        self.screen_lines = 1;
        self.cursor = Point::default();
        self.selectable_range = None;
        self.matches = Vec::new();
        self.hovered_hyperlink = None;
    }

    pub fn display_iter(&self) -> impl Iterator<Item = Indexed<&Cell>> {
        let cols = self.terminal_size.columns();
        let offset = self.display_offset as i32;
        self.cells
            .chunks_exact(cols)
            .enumerate()
            .flat_map(move |(row, cells)| {
                let line = Line(row as i32 - offset);
                cells.iter().enumerate().map(move |(column, cell)| Indexed {
                    cell,
                    point: Point::new(line, Column(column)),
                })
            })
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.watch.drain_on_close();
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}

#[derive(Clone)]
pub struct EventProxy(mpsc::Sender<Event>);

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.blocking_send(event);
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn shell_output_negotiates_the_shift_enter_binding() {
        use crate::bindings::{BindingAction, BindingsLayout, InputKind};
        use alacritty_terminal::{event::VoidListener, vte::ansi::Processor};
        use iced_core::keyboard::key::Named;

        let mut term = Term::new(scrollback_config(1000), &TerminalSize::default(), VoidListener);
        let mut parser: Processor = Processor::new();
        let bindings = BindingsLayout::default();
        for (sequence, expected) in [(b"\x1b[>1u".as_slice(), "\x1b[13;2u"), (b"\x1b[<u", "\x1b\r")] {
            parser.advance(&mut term, sequence);
            let action = bindings.get_action(InputKind::KeyCode(Named::Enter), Modifiers::SHIFT, *term.mode());
            assert_eq!(action, BindingAction::Esc(expected.into()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_grid_waits_for_the_widget_size_and_uses_the_exact_cell() {
        let (tx, _rx) = mpsc::channel(1000);
        let mut backend =
            Backend::new(1, tx, BackendSettings::default(), Size::new(1.0, 1.0)).expect("a shell");
        let cell = Size::new(7.83, 16.9);
        // A font change before the widget is laid out keeps 80 x 50.
        let _ = backend.handle(Command::Resize(None, Some(cell)));
        backend.sync();
        let size = backend.renderable_content().terminal_size;
        assert_eq!((size.columns(), size.screen_lines()), (80, 50));
        // 1000 px wide: 127 columns of 7.83 px (not 142 of 7).
        let _ = backend.handle(Command::Resize(Some(Size::new(1000.0, 170.0)), Some(cell)));
        backend.sync();
        let size = backend.renderable_content().terminal_size;
        assert_eq!((size.columns(), size.screen_lines()), (127, 10));

        // Beside a shell already laid out, a new one starts at its size.
        let (tx, _rx) = mpsc::channel(1000);
        let settings = BackendSettings {
            layout: Some(Size::new(1000.0, 170.0)),
            ..BackendSettings::default()
        };
        let backend = Backend::new(2, tx, settings, cell).expect("a shell");
        let size = backend.renderable_content().terminal_size;
        assert_eq!((size.columns(), size.screen_lines()), (127, 10));
    }

    use super::*;

    #[test]
    fn the_snapshot_copies_only_viewport_cells_from_deep_scrollback() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::vte::ansi::Processor;

        let size = TerminalSize {
            num_cols: 8,
            num_lines: 4,
            ..TerminalSize::default()
        };
        let mut term = Term::new(scrollback_config(100_000), &size, VoidListener);
        let mut parser: Processor = Processor::new();
        for line in 0..=100_005 {
            parser.advance(&mut term, format!("{line:06}\r\n").as_bytes());
        }
        term.scroll_display(Scroll::Delta(87_654));
        let start = Point::new(Line(-87_654), Column(0));
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(Point::new(start.line + 1usize, Column(5)), Side::Right);
        term.selection = Some(selection);

        let mut snapshot = RenderableContent::default();
        snapshot.sync(&term, size);
        assert_eq!(snapshot.history_size, 100_000);
        assert_eq!(snapshot.display_offset, 87_654);
        assert_eq!(snapshot.screen_lines, 4);
        assert_eq!(snapshot.cursor, term.grid().cursor.point);
        assert_eq!(snapshot.cells.len(), 32);
        assert_eq!(snapshot.cells.capacity(), 32);
        assert!(snapshot.display_iter().eq(term.grid().display_iter()));
        assert!(snapshot.selectable_range.expect("selection").contains(start));
        assert_eq!(
            term.selection_to_string().as_deref(),
            Some("012349\n012350"),
        );

        let allocation = snapshot.cells.as_ptr();
        term.scroll_display(Scroll::Bottom);
        snapshot.sync(&term, size);
        assert_eq!(snapshot.cells.as_ptr(), allocation);
        assert!(snapshot.display_iter().eq(term.grid().display_iter()));

        snapshot.release();
        assert_eq!(snapshot.cells.capacity(), 0);
        assert!(snapshot.display_iter().next().is_none());
        assert!(snapshot.selectable_range.is_none());
        assert_eq!(term.history_size(), 100_000);
        snapshot.sync(&term, size);
        assert_eq!(snapshot.cells.len(), 32);
        assert!(snapshot.display_iter().eq(term.grid().display_iter()));
    }

    #[test]
    fn a_url_continues_through_wrapped_rows_outside_the_viewport() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::vte::ansi::Processor;

        let size = TerminalSize {
            num_cols: 8,
            num_lines: 3,
            ..TerminalSize::default()
        };
        let mut term = Term::new(scrollback_config(20), &size, VoidListener);
        let mut parser: Processor = Processor::new();
        let url = "https://example.org/path";
        parser.advance(&mut term, format!("{url}\r\n").as_bytes());

        let mut regex = RegexSearch::new(URL_REGEX).expect("valid URL regex");
        let range = visible_regex_match_iter(&term, &mut regex)
            .next()
            .expect("visible URL");
        assert!(range.start().line < Line(0));
        assert_eq!(url_text(term.grid(), &range), url);
    }

    /// Waits up to 5 s for the screen to show `text`.
    #[cfg(unix)]
    fn wait_for(backend: &Backend, text: &str) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < until {
            if backend.screen_text().contains(text) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    #[cfg(unix)]
    #[test]
    fn the_cursors_line_tells_an_empty_input_from_a_written_one() {
        let line = |output: &str| {
            let (tx, _rx) = mpsc::channel(1000);
            let settings = BackendSettings {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), format!("printf 'ready\\r\\n{output}'; sleep 5")],
                ..BackendSettings::default()
            };
            let backend = Backend::new(1, tx, settings, Size::new(1.0, 1.0)).expect("a shell");
            assert!(wait_for(&backend, "ready"));
            // The rest came in the same write.
            backend.cursor_line()
        };
        let empty = |before: &str| {
            Some(CursorLine { before: before.into(), written: false, drawn: false })
        };
        assert_eq!(line("> "), empty("> "));
        assert_eq!(line("> \\033[2mTry this\\033[0m\\033[3G"), empty("> "));
        assert_eq!(line("> \\033[38;2;154;160;166mAuto\\033[0m\\033[3G"), empty("> "));
        assert!(line("> mine\\033[3G").is_some_and(|l| l.written));
        assert!(line("> \\033[38;2;80;80;250m/model\\033[3G").is_some_and(|l| l.written));
        assert_eq!(line("> \\033[?25l"), None);

        // Below an empty first line, as Claude Code 2.1.358 draws it.
        let (up, rule) = ("\\033[A\\033[A\\033[3G", "\\r\\n────");
        let written = |input: String| line(&input).expect("a cursor").written;
        assert!(written(format!("> \\r\\n  below{rule}{up}")));
        assert!(written(format!("> \\r\\n\\r\\n  below{rule}{up}\\033[A")));
        assert!(!written(format!("> \\r\\n  \\033[2mTry\\033[0m{rule}{up}")));
        // What others show there: a frame and hints below it, a hint without
        // a frame, a bar beside the input.
        assert!(!written(format!("> {rule}\\r\\n  ? for shortcuts{up}")));
        assert!(!written(format!("> \\r\\n  ? for shortcuts\\033[A\\033[3G")));
        assert!(!written(format!("> \\r\\n\\r\\n  gpt-5 high{up}")));
        assert!(!written(format!("┃ \\r\\n┃ hint{rule}{up}")));
    }

    /// As Claude Code 2.1.358 draws its input.
    #[cfg(unix)]
    #[test]
    fn a_cursor_that_the_program_draws_tells_the_same() {
        let line = |input: &str| {
            let (tx, _rx) = mpsc::channel(1000);
            let output = format!("ready\\r\\n\\033[?25l{input}");
            let settings = BackendSettings {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), format!("printf '{output}'; sleep 5")],
                ..BackendSettings::default()
            };
            let backend = Backend::new(1, tx, settings, Size::new(1.0, 1.0)).expect("a shell");
            assert!(wait_for(&backend, "ready"));
            backend.cursor_line()
        };
        let at = |text: &str| format!("\\033[7m{text}\\033[0m");
        let (rest, rule) = (at(" "), "\\r\\n────\\r\\n  ? for shortcuts");
        let empty = Some(CursorLine { before: "> ".into(), written: false, drawn: true });
        assert_eq!(line(&format!("> {rest}{rule}")), empty);
        let written = |input: String| line(&input).expect("a cursor").written;
        // At the start of its text, and of a second line below an empty one.
        assert!(written(format!("> {}ix it{rule}", at("f"))));
        assert!(written(format!("> {}{rule}", at("f"))));
        assert!(written(format!("> {rest}\\r\\n  more{rule}")));
        assert_eq!(line(&format!("> fix{rest}{rule}")).expect("a cursor").before, "> fix");
        // No cursor: what is chosen in a list.
        assert_eq!(line(&format!("> {}{rule}", at("two"))), None);
    }

    #[cfg(unix)]
    #[test]
    fn redraw_tells_the_program_a_line_less_then_its_size_and_keeps_the_grid() {
        let (tx, _rx) = mpsc::channel(1000);
        let settings = BackendSettings {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "trap 'echo size $(stty size)' WINCH; echo ready; while :; do sleep 0.05; done"
                    .into(),
            ],
            ..BackendSettings::default()
        };
        let mut backend = Backend::new(1, tx, settings, Size::new(1.0, 1.0)).expect("a shell");
        assert!(wait_for(&backend, "ready"), "{}", backend.screen_text());

        let _ = backend.handle(Command::RedrawStart);
        assert!(wait_for(&backend, "size 49 80"), "{}", backend.screen_text());
        let _ = backend.handle(Command::RedrawEnd);
        assert!(wait_for(&backend, "size 50 80"), "{}", backend.screen_text());
        backend.sync();
        let size = backend.renderable_content().terminal_size;
        assert_eq!((size.columns(), size.screen_lines()), (80, 50));
    }

    #[cfg(unix)]
    #[test]
    fn an_image_a_program_sends_is_placed_and_its_command_not_printed() {
        // A red pixel, sent in two parts.
        const PNG: [&str; 2] = [
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAA",
            "DUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==",
        ];
        let script = format!(
            "printf '\\033_Ga=T,U=1,q=2,f=100,i=9,c=2,r=1,m=1;{}\\033\\\\'; \
             printf '\\033_Gm=0,q=2;{}\\033\\\\'; \
             printf 'a\\033[38;5;9m\u{10EEEE}\u{305}\u{305}\u{10EEEE}\u{305}\u{30D}\\033[0mb'; \
             sleep 5",
            PNG[0], PNG[1]
        );
        let (tx, _rx) = mpsc::channel(100);
        let settings = BackendSettings {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script],
            ..BackendSettings::default()
        };
        let mut backend =
            Backend::new(1, tx, settings, Size::new(8.0, 16.0)).expect("a shell");
        assert!(wait_for(&backend, "b"), "{}", backend.screen_text());
        // It is decoded on another thread.
        for _ in 0..250 {
            backend.sync();
            if !backend.renderable_content().images.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let content = backend.renderable_content();
        assert_eq!(content.images.len(), 1);
        assert!(content.missing_images.is_empty());
        assert_eq!(content.images[0].piece.columns, 1..3);
        assert_eq!(backend.screen_text().trim(), "a\u{10EEEE}\u{10EEEE}b");
        backend.release_snapshot();
        assert!(backend.renderable_content().images.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn copy_preserves_hard_breaks_and_combining_marks_across_soft_wraps() {
        use alacritty_terminal::vte::ansi::Processor;

        let (sender, _events) = mpsc::channel(16);
        let backend = Backend::new(1, sender, BackendSettings {
            program: "/bin/cat".into(),
            ..BackendSettings::default()
        }, Size::new(1.0, 1.0)).expect("test PTY");
        assert!(backend.selectable_content().is_none());
        let first = "x".repeat(backend.size.columns());
        let mut term = backend.term.lock();
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *term, format!("{first}e\u{301}\r\nend").as_bytes());
        let mut selection = Selection::new(
            SelectionType::Simple, Point::new(Line(0), Column(0)), Side::Left,
        );
        selection.update(Point::new(Line(2), Column(2)), Side::Right);
        term.selection = Some(selection);
        drop(term);
        assert_eq!(backend.selectable_content(), Some(format!("{first}e\u{301}\nend")));
    }

    /// gf puts a program's OSC 52 copy on the clipboard (Claude Code copies
    /// its mouse selection this way); reading the clipboard back stays off.
    #[test]
    fn programs_may_copy_to_the_clipboard_but_not_read_it() {
        use alacritty_terminal::term::ClipboardType;
        use alacritty_terminal::vte::ansi::Processor;
        use std::sync::Mutex;

        #[derive(Default)]
        struct Events(Mutex<Vec<Event>>);
        impl EventListener for &Events {
            fn send_event(&self, event: Event) {
                self.0.lock().unwrap().push(event);
            }
        }

        let events = Events::default();
        let mut term = Term::new(scrollback_config(1000), &TerminalSize::default(), &events);
        let mut parser: Processor = Processor::new();
        // "하나 two" in base64, then a request to read the clipboard.
        parser.advance(&mut term, b"\x1b]52;c;7ZWY64KYIHR3bw==\x07\x1b]52;c;?\x07");
        let events = events.0.into_inner().unwrap();
        assert!(
            matches!(
                events.as_slice(),
                [Event::ClipboardStore(ClipboardType::Clipboard, text)] if text == "하나 two"
            ),
            "{events:?}"
        );
    }

    #[test]
    fn brackets_only_clipboard_input_when_requested() {
        let text = "하나\n둘\x1b[201~\x03";
        assert_eq!(paste_bytes(text.into(), TermMode::empty()), text.as_bytes());
        assert_eq!(
            paste_bytes(text.into(), TermMode::BRACKETED_PASTE),
            "\x1b[200~하나\n둘[201~\x1b[201~".as_bytes()
        );
    }
}
