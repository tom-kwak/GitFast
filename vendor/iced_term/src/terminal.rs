use crate::actions::Action;
use crate::backend;
use crate::bindings::{Binding, BindingAction, BindingsLayout, InputKind};
use crate::font::TermFont;
use crate::settings::{FontSettings, Settings, ThemeSettings};
use crate::theme::{ColorPalette, Theme};
use crate::AlacrittyEvent;
use alacritty_terminal::grid::Dimensions;
use iced::futures::stream::BoxStream;
use iced::futures::{SinkExt, StreamExt};
use iced::widget::canvas::Cache;
use iced::Subscription;
use std::hash::{Hash, Hasher};
use std::io::Result;
use std::sync::Arc;
use tokio::sync::mpsc::{self, Receiver};
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub enum Event {
    BackendCall(u64, backend::Command),
}

#[derive(Debug, Clone)]
pub enum Command {
    ChangeTheme(Box<ColorPalette>),
    ChangeFont(FontSettings),
    AddBindings(Vec<(Binding<InputKind>, BindingAction)>),
    ProxyToBackend(backend::Command),
}

/// gf patch: background and text of find matches.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FindColors {
    pub matched: (iced::Color, iced::Color),
    pub current: (iced::Color, iced::Color),
}

/// How far the view is scrolled back into the output history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollPosition {
    /// Lines scrolled back from the bottom (0 follows new output).
    pub offset: usize,
    /// Lines of history above the screen.
    pub history: usize,
    /// Lines on the screen.
    pub screen: usize,
}

pub struct Terminal {
    pub id: u64,
    widget_id: iced::widget::Id,
    pub(crate) font: TermFont,
    pub(crate) theme: Theme,
    pub(crate) cache: Cache,
    pub(crate) bindings: BindingsLayout,
    pub(crate) backend: backend::Backend,
    /// ⌥ + a key sends ESC and the key (see [`Self::set_option_as_meta`]).
    pub(crate) option_as_meta: bool,
    /// gf patch: how find matches are drawn.
    pub(crate) find_colors: FindColors,
    backend_event_rx: Arc<Mutex<Receiver<AlacrittyEvent>>>,
}

impl Terminal {
    pub fn new(id: u64, settings: Settings) -> Result<Self> {
        let (backend_event_tx, backend_event_rx) = mpsc::channel(100);
        let theme = Theme::new(settings.theme);
        let font = TermFont::new(settings.font);
        let cell = font.measure;

        Ok(Self {
            id,
            widget_id: iced::widget::Id::unique(),
            font,
            theme,
            bindings: BindingsLayout::default(),
            cache: Cache::default(),
            backend: backend::Backend::new(
                id,
                backend_event_tx,
                settings.backend,
                cell,
            )?,
            backend_event_rx: Arc::new(Mutex::new(backend_event_rx)),
            option_as_meta: false,
            find_colors: FindColors::default(),
        })
    }

    pub fn widget_id(&self) -> &iced::widget::Id {
        &self.widget_id
    }

    pub fn scroll_position(&self) -> ScrollPosition {
        let content = self.backend.renderable_content();
        ScrollPosition {
            offset: content.display_offset,
            history: content.history_size,
            screen: content.screen_lines,
        }
    }

    /// Whether the shell or a program it started holds the terminal.
    pub fn foreground(&self) -> crate::Foreground {
        self.backend.foreground()
    }

    /// What the program in it last said it does (OSC 7501, gf patch).
    pub fn program_status(&self) -> Option<crate::ProgramStatus> {
        self.backend.program_status()
    }

    /// How far the program in it says it is (OSC 9;4, gf patch).
    pub fn progress(&self) -> Option<crate::Progress> {
        self.backend.progress()
    }

    /// Forgets that: its program may be gone without taking it back (gf patch).
    pub fn clear_progress(&self) {
        self.backend.clear_progress();
    }

    /// How the shell's last command ended, when the shell tells (OSC 133,
    /// gf patch).
    pub fn last_command(&self) -> Option<crate::Ended> {
        self.backend.last_command()
    }

    /// Forgets its status and progress: the program that told them is gone
    /// (gf patch).
    pub fn clear_program_status(&self) {
        self.backend.clear_program_status();
    }

    /// The shell's working directory, where `cd` took it (gf patch).
    /// `None` where the system does not tell (Windows).
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        self.backend.cwd()
    }

    /// Releases the viewport kept for drawing a hidden terminal.
    /// The next command or [`Self::refresh`] takes it again.
    pub fn release_snapshot(&mut self) {
        self.backend.release_snapshot();
        self.cache.clear();
    }

    /// Keeps `lines` of scrollback from now on (fewer drops the oldest).
    pub fn set_scrollback(&mut self, lines: usize) {
        self.backend.set_scrollback(lines);
        self.sync_and_redraw();
    }

    /// Whether ⌥ (Alt) + a key sends ESC and the key, as a Meta key, instead
    /// of the character the keyboard layout gives it.
    pub fn set_option_as_meta(&mut self, on: bool) {
        self.option_as_meta = on;
    }

    /// gf patch: marks what `regex` matches on screen, for [`Self::find`] to
    /// go through; `None` marks nothing. The selection stays.
    pub fn set_find(&mut self, regex: Option<regex::Regex>, colors: FindColors) {
        self.find_colors = colors;
        self.backend.set_find(regex);
        self.sync_and_redraw();
    }

    /// gf patch: searches the scrollback and the screen; the match `seek`
    /// asks for becomes the selection and is scrolled into view.
    pub fn find(&mut self, seek: crate::Seek) -> crate::Found {
        let found = self.backend.find(seek);
        if seek != crate::Seek::Stay {
            self.sync_and_redraw();
        }
        found
    }

    /// Whether a program asked for mouse clicks (then they are its, not
    /// the terminal's: no selection, no context menu).
    pub fn mouse_reporting(&self) -> bool {
        self.backend
            .renderable_content()
            .terminal_mode
            .intersects(alacritty_terminal::term::TermMode::MOUSE_MODE)
    }

    /// The line the program's cursor is on, gf patch: also one that it draws
    /// itself. `None` while it shows none.
    pub fn cursor_line(&self) -> Option<crate::CursorLine> {
        self.backend.cursor_line()
    }

    /// The text from the cursor on, without pale hints, while the program
    /// hides it (gf patch): it may leave it on the mark of what is chosen in
    /// a list. `None` while the cursor shows.
    pub fn hidden_cursor_text(&self) -> Option<String> {
        self.backend.hidden_cursor_text()
    }

    /// Whether the program takes a paste as one (bracketed paste, gf patch).
    pub fn takes_paste(&self) -> bool {
        self.backend.takes_paste()
    }

    /// The visible screen as text (tests).
    pub fn screen_text(&self) -> String {
        let size = self.backend.renderable_content().terminal_size;
        format!(
            "[{}x{} drawn]\n{}",
            size.columns(),
            size.screen_lines(),
            self.backend.screen_text()
        )
    }

    /// The widget size the grid was last fitted to, once laid out.
    pub fn layout_size(&self) -> Option<iced::Size<f32>> {
        self.backend.layout_size()
    }

    /// The selected text, if any.
    pub fn selection(&self) -> Option<String> {
        self.backend.selectable_content()
    }

    /// gf patch: the selected text on one line, to look for with
    /// [`Self::set_find`].
    pub fn selected_line(&self) -> Option<String> {
        self.backend.selected_line()
    }

    /// Takes the copy of the grid kept for drawing from the terminal now.
    pub fn refresh(&mut self) {
        self.sync_and_redraw();
    }

    /// The font size the grid is drawn in.
    pub fn font_size(&self) -> f32 {
        self.font.size
    }

    /// The cursor's cell, relative to the widget's top-left corner.
    /// Input methods put their composing text and candidates there.
    pub fn cursor_cell(&self) -> iced::Rectangle {
        let content = self.backend.renderable_content();
        let size = content.terminal_size;
        let (width, height) = (size.cell_width as f32, size.cell_height as f32);
        let point = content.cursor;
        let line = point.line.0 as f32 + content.display_offset as f32;
        iced::Rectangle::new(
            iced::Point::new(point.column.0 as f32 * width, line * height),
            iced::Size::new(width, height),
        )
    }

    /// gf patch: the terminal's events, for a subscription that paces them
    /// (gf coalesces `Wakeup`s instead of handling each one).
    pub fn event_source(&self) -> EventSource {
        EventSource {
            id: self.id,
            receiver: self.backend_event_rx.clone(),
        }
    }

    pub fn subscription(&self) -> Subscription<Event> {
        let data = TerminalSubscriptionData {
            id: self.id,
            event_receiver: self.backend_event_rx.clone(),
        };

        Subscription::run_with(data, terminal_subscription_stream)
    }

    pub fn handle(&mut self, cmd: Command) -> Action {
        let mut action = Action::default();

        match cmd {
            Command::ChangeTheme(color_pallete) => {
                self.theme = Theme::new(ThemeSettings::new(color_pallete));
            },
            Command::ChangeFont(font_settings) => {
                self.font = TermFont::new(font_settings);
            },
            Command::AddBindings(bindings) => {
                self.bindings.add_bindings(bindings);
            },
            // gf patch: programs ask for the background to pick colors for a
            // light or a dark screen; only the theme knows it.
            Command::ProxyToBackend(backend::Command::ProcessAlacrittyEvent(
                AlacrittyEvent::ColorRequest(index, reply),
            )) => {
                if let Some(color) = self.theme.requested(index) {
                    let reply = AlacrittyEvent::PtyWrite(reply(color));
                    action = self
                        .backend
                        .handle(backend::Command::ProcessAlacrittyEvent(reply));
                }
            },
            Command::ProxyToBackend(cmd) => {
                action = self.backend.handle(cmd);
            },
        };

        self.sync_and_redraw();
        action
    }

    fn sync_and_redraw(&mut self) {
        self.sync_font();
        self.backend.sync();
        self.redraw();
    }

    fn sync_font(&mut self) {
        self.font.sync();
        self.backend
            .handle(backend::Command::Resize(None, Some(self.font.measure)));
    }

    fn redraw(&mut self) {
        self.cache.clear();
    }
}

/// gf patch: a handle on a terminal's backend events (see
/// [`Terminal::event_source`]).
#[derive(Clone)]
pub struct EventSource {
    id: u64,
    receiver: Arc<Mutex<Receiver<AlacrittyEvent>>>,
}

impl EventSource {
    /// The terminal's id.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The next event; `None` once the terminal is gone. Cancel-safe: an
    /// event is never lost when the future is dropped before it is ready.
    pub async fn recv(&self) -> Option<AlacrittyEvent> {
        self.receiver.lock().await.recv().await
    }
}

#[derive(Clone)]
struct TerminalSubscriptionData {
    id: u64,
    event_receiver: Arc<Mutex<Receiver<AlacrittyEvent>>>,
}

impl Hash for TerminalSubscriptionData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

fn terminal_subscription_stream(
    data: &TerminalSubscriptionData,
) -> BoxStream<'static, Event> {
    let id = data.id;
    let event_receiver = data.event_receiver.clone();
    // gf patch: the stream ends when the terminal goes away (its shell
    // exited, or gf dropped it) instead of panicking or spinning on a
    // closed channel.
    iced::stream::channel(1000, async move |mut output| loop {
        let event = event_receiver.lock().await.recv().await;
        let Some(event) = event else { return };
        let sent = output
            .send(Event::BackendCall(id, backend::Command::ProcessAlacrittyEvent(event)))
            .await;
        if sent.is_err() {
            return;
        }
    })
    .boxed()
}
