//! A headless window for the sweep, like `iced_test::Simulator` but kept
//! warm the way the running app is.
//!
//! `Simulator` starts from nothing every time: a new renderer and an empty
//! widget tree, so every press, look for targets or frame shaped all the
//! text again. Here the renderer is one per test thread, and each [`Ui`]
//! keeps its widget state between layouts (`user_interface::Cache`), as
//! the app keeps it between frames.
//!
//! [`Ui`]: super::Ui

use std::cell::RefCell;
use std::hash::{Hash, Hasher};

use iced_test::core::renderer::Headless;
use iced_test::core::{Element, Event, Size, clipboard, mouse, renderer, widget, window};
use iced_test::renderer::Renderer;
use iced_test::runtime::{UserInterface, user_interface};

use super::{Message, profile};

std::thread_local! {
    /// The thread's renderer while no window holds it.
    static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) };
}

/// The app's own font files, as `main` loads them: once for all threads.
fn load_fonts() {
    static LOADED: std::sync::Once = std::sync::Once::new();
    LOADED.call_once(|| {
        let mut system = iced_test::renderer::graphics::text::font_system()
            .write()
            .expect("the font system");
        for file in crate::theme::font::FILES {
            system.load_font(file.into());
        }
    });
}

fn renderer() -> Renderer {
    RENDERER.take().unwrap_or_else(|| {
        load_fonts();
        let backend = std::env::var("ICED_TEST_BACKEND").ok();
        iced::futures::executor::block_on(Renderer::new(
            crate::platform::mono_font(),
            iced_test::core::Settings::default().default_text_size,
            backend.as_deref(),
        ))
        .expect("a headless renderer")
    })
}

/// `view` laid out in a window.
pub(super) struct Sim<'a> {
    ui: Option<UserInterface<'a, Message, iced::Theme, Renderer>>,
    renderer: Option<Renderer>,
    window: Size,
    /// Where the widget state goes back when the window is done.
    widgets: &'a RefCell<Option<user_interface::Cache>>,
    cursor: mouse::Cursor,
    /// When it is drawn; `None`: now.
    now: Option<iced_test::core::time::Instant>,
    messages: Vec<Message>,
}

impl<'a> Sim<'a> {
    /// `view` laid out with the widget state in `widgets` (empty: a fresh
    /// window), which gets the state back when the window is dropped.
    pub fn new(
        view: Element<'a, Message, iced::Theme, Renderer>,
        window: Size,
        widgets: &'a RefCell<Option<user_interface::Cache>>,
    ) -> Self {
        let mut renderer = renderer();
        let cache = widgets.take().unwrap_or_default();
        let ui = UserInterface::build(view, window, cache, &mut renderer);
        Self {
            ui: Some(ui),
            renderer: Some(renderer),
            window,
            widgets,
            cursor: mouse::Cursor::Unavailable,
            now: None,
            messages: Vec::new(),
        }
    }

    fn parts(
        &mut self,
    ) -> (
        &mut UserInterface<'a, Message, iced::Theme, Renderer>,
        &mut Renderer,
    ) {
        (
            self.ui.as_mut().expect("laid out"),
            self.renderer.as_mut().expect("a renderer"),
        )
    }

    /// What `selector` finds in the window, if anything.
    pub fn find<S>(&mut self, selector: S) -> Option<S::Output>
    where
        S: iced_test::Selector + Send,
        S::Output: Clone + Send,
    {
        use widget::Operation;
        let mut operation = selector.find();
        let (ui, renderer) = self.parts();
        ui.operate(renderer, &mut widget::operation::black_box(&mut operation));
        match operation.finish() {
            widget::operation::Outcome::Some(found) => found,
            _ => None,
        }
    }

    /// Runs a widget operation (a focus, a scroll) as the runtime would.
    pub fn operate(&mut self, mut operation: Box<dyn widget::Operation>) {
        let (ui, renderer) = self.parts();
        loop {
            ui.operate(renderer, operation.as_mut());
            match operation.finish() {
                widget::operation::Outcome::Chain(next) => operation = next,
                _ => return,
            }
        }
    }

    /// Draws a frame, as after every event in the running app.
    pub fn redraw(&mut self) {
        let now = iced_test::core::time::Instant::now();
        self.simulate([Event::Window(window::Event::RedrawRequested(now))]);
    }

    /// Points the mouse at `at` (without a move event).
    pub fn point_at(&mut self, at: iced_test::core::Point) {
        self.cursor = mouse::Cursor::Available(at);
    }

    /// Draws the window as at `now` from here on, for what moves by itself.
    #[cfg(unix)] // Its one caller runs a shell.
    pub fn set_time(&mut self, now: iced_test::core::time::Instant) {
        self.now = Some(now);
    }

    /// Feeds `events` to the window; the messages they produce are kept.
    pub fn simulate(&mut self, events: impl IntoIterator<Item = Event>) {
        let events: Vec<Event> = events.into_iter().collect();
        let cursor = self.cursor;
        let ui = self.ui.as_mut().expect("laid out");
        let renderer = self.renderer.as_mut().expect("a renderer");
        let _ = ui.update(
            &events,
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut self.messages,
        );
    }

    /// Feeds `events` with `clipboard` as the system clipboard.
    #[cfg(target_os = "macos")]
    pub fn simulate_with(
        &mut self,
        events: impl IntoIterator<Item = Event>,
        clipboard: &mut dyn clipboard::Clipboard,
    ) {
        let events: Vec<Event> = events.into_iter().collect();
        let cursor = self.cursor;
        let ui = self.ui.as_mut().expect("laid out");
        let renderer = self.renderer.as_mut().expect("a renderer");
        let _ = ui.update(&events, cursor, renderer, clipboard, &mut self.messages);
    }

    /// A hash of the window drawn as `Simulator::snapshot` draws it.
    ///
    /// Drawn at 1×, not the 2× of [`Self::pixels`]: a quarter of the pixels
    /// to rasterize (that is what costs), and a change one shows is shown
    /// by the other (compared on 476 clicks of six sweeps: no difference).
    pub fn frame(&mut self, theme: &iced::Theme) -> u64 {
        let scale = 1.0;
        let (_, rgba) = self.pixels_at(theme, scale);
        profile::time("frame › hash", || {
            let mut hasher = std::hash::DefaultHasher::new();
            rgba.hash(&mut hasher);
            hasher.finish()
        })
    }

    /// The window drawn at 2× as RGBA bytes, with its size in pixels.
    pub fn pixels(&mut self, theme: &iced::Theme) -> (Size<u32>, Vec<u8>) {
        self.pixels_at(theme, 2.0)
    }

    /// Redraws the window at `now`: when it asks to be redrawn next, and
    /// how many messages that sent.
    #[cfg(unix)] // Its one caller runs a shell.
    pub fn next_redraw(
        &mut self,
        now: iced_test::core::time::Instant,
    ) -> (window::RedrawRequest, usize) {
        let before = self.messages.len();
        let cursor = self.cursor;
        let ui = self.ui.as_mut().expect("laid out");
        let renderer = self.renderer.as_mut().expect("a renderer");
        let (state, _) = ui.update(
            &[Event::Window(window::Event::RedrawRequested(now))],
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut self.messages,
        );
        let request = match state {
            user_interface::State::Updated { redraw_request, .. } => redraw_request,
            user_interface::State::Outdated => window::RedrawRequest::NextFrame,
        };
        (request, self.messages.len() - before)
    }

    /// Hands the window to the renderer, without turning it into pixels.
    pub fn draw(&mut self, theme: &iced::Theme) {
        use iced_test::core::theme::Base;
        let base = theme.base();
        let now = self.now.unwrap_or_else(iced_test::core::time::Instant::now);
        let cursor = self.cursor;
        let ui = self.ui.as_mut().expect("laid out");
        let renderer = self.renderer.as_mut().expect("a renderer");
        profile::time("frame › layout+draw", || {
            let _ = ui.update(
                &[Event::Window(window::Event::RedrawRequested(now))],
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut self.messages,
            );
            ui.draw(
                renderer,
                theme,
                &renderer::Style {
                    text_color: base.text_color,
                },
                cursor,
            );
        });
    }

    fn pixels_at(&mut self, theme: &iced::Theme, scale: f32) -> (Size<u32>, Vec<u8>) {
        use iced_test::core::theme::Base;
        let base = theme.base();
        self.draw(theme);
        let renderer = self.renderer.as_mut().expect("a renderer");
        let size = Size::new(
            (self.window.width * scale).round() as u32,
            (self.window.height * scale).round() as u32,
        );
        let rgba = profile::time("frame › screenshot", || {
            renderer.screenshot(size, scale, base.background_color)
        });
        (size, rgba)
    }

    /// The messages the events produced.
    pub fn into_messages(mut self) -> std::vec::IntoIter<Message> {
        std::mem::take(&mut self.messages).into_iter()
    }
}

impl Drop for Sim<'_> {
    fn drop(&mut self) {
        if let Some(ui) = self.ui.take() {
            *self.widgets.borrow_mut() = Some(ui.into_cache());
        }
        if let Some(renderer) = self.renderer.take() {
            RENDERER.with_borrow_mut(|slot| {
                if slot.is_none() {
                    *slot = Some(renderer);
                }
            });
        }
    }
}
