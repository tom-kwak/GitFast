//! gf's code editor widget. It is as large as all of the text and meant to
//! sit in a scrollable: only the lines in view are shaped, colored and drawn,
//! so a long file opens as fast as a short one. The text is a [`Buffer`] its
//! owner keeps; the widget says what the user did with [`Input`].

mod buffer;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use iced::advanced::text::highlighter::Highlighter as _;
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{Operation, Tree, operation, tree};
use iced::advanced::{
    Clipboard, InputMethod, Layout, Renderer as _, Shell, Widget, clipboard, input_method, layout,
    mouse, renderer,
};
use iced::widget::text_editor::{Action, Binding, Edit, KeyPress, Position, Status};
use iced::{Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, keyboard};
use iced::{time, window};
use unicode_segmentation::UnicodeSegmentation;

pub use buffer::{Buffer, Unit, columns};

use crate::highlight::editor::{Editor as Colorer, Settings};
use crate::theme::Tokens;

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;
type Colors = Vec<(Range<usize>, Color)>;

const BLINK: time::Duration = time::Duration::from_millis(500);

/// What the user did in the editor.
#[derive(Debug, Clone)]
pub enum Input {
    /// A move or an edit, to run on the buffer.
    Act(Action),
    /// A press of the mouse ([`Buffer::press`]).
    Press {
        at: Position,
        unit: Unit,
        extend: bool,
    },
    Drag(Position),
}

pub struct CodeEditor<'a, M> {
    buffer: &'a Buffer,
    id: &'static str,
    path: &'a Path,
    tokens: &'a Tokens,
    font: Font,
    line_height: f32,
    width: f32,
    height: f32,
    on_input: Box<dyn Fn(Input) -> M + 'a>,
    key_binding: Box<dyn Fn(KeyPress) -> Option<Binding<M>> + 'a>,
}

impl<M> std::fmt::Debug for CodeEditor<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeEditor")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl<'a, M: Clone + 'a> CodeEditor<'a, M> {
    /// The editor of `buffer`, `size` large, coloring it as the file at
    /// `path`. `key_binding` says what each key does while it has the keys.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        buffer: &'a Buffer,
        id: &'static str,
        path: &'a Path,
        tokens: &'a Tokens,
        line_height: f32,
        size: Size,
        on_input: impl Fn(Input) -> M + 'a,
        key_binding: impl Fn(KeyPress) -> Option<Binding<M>> + 'a,
    ) -> Self {
        Self {
            buffer,
            id,
            path,
            tokens,
            font: crate::platform::mono_font(),
            line_height,
            width: size.width,
            height: size.height,
            on_input: Box::new(on_input),
            key_binding: Box::new(key_binding),
        }
    }

    /// The lines that show in `viewport`.
    fn visible(&self, bounds: Rectangle, viewport: &Rectangle) -> Range<usize> {
        let lines = self.buffer.line_count();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let line = |y: f32| ((y - bounds.y).max(0.0) / self.line_height) as usize;
        let first = line(viewport.y).min(lines);
        let last = line(viewport.y + viewport.height).saturating_add(1);
        first..last.min(lines)
    }

    /// Line `index`, shaped with the colors it has now.
    fn shaped<'c>(&self, cache: &'c mut Cache, index: usize) -> &'c Shaped {
        let text = self.buffer.line(index);
        let colors = cache.colors.get(index).map_or(&[][..], Vec::as_slice);
        let fresh = cache
            .lines
            .get(&index)
            .is_some_and(|line| line.text == *text && line.colors == colors);
        if !fresh {
            let shaped = self.shape(text.into_owned(), colors.to_vec());
            cache.lines.insert(index, shaped);
        }
        &cache.lines[&index]
    }

    fn shape(&self, text: String, colors: Colors) -> Shaped {
        let mut spans: Vec<text::Span<'_, (), Font>> = Vec::with_capacity(colors.len() + 1);
        let mut done = 0;
        for (range, color) in &colors {
            // Colors of the line as it was may not fit it now.
            if range.start < done || text.get(range.clone()).is_none() {
                continue;
            }
            if range.start > done {
                spans.push(text::Span::new(&text[done..range.start]));
            }
            spans.push(text::Span::new(&text[range.clone()]).color(*color));
            done = range.end;
        }
        spans.push(text::Span::new(&text[done..]));
        let paragraph = Paragraph::with_spans(text::Text {
            content: spans.as_slice(),
            bounds: Size::new(f32::INFINITY, f32::INFINITY),
            size: Pixels(self.tokens.font_size),
            line_height: text::LineHeight::Absolute(Pixels(self.line_height)),
            font: self.font,
            align_x: text::Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        });
        Shaped {
            text,
            colors,
            paragraph,
        }
    }

    /// Colors the lines down to the last one in view.
    fn color(&self, cache: &mut Cache, view: Range<usize>) {
        let lines = self.buffer.line_count();
        let settings = Settings {
            path: self.path.to_owned(),
            tokens: self.tokens.clone(),
            view: view.clone(),
            lines,
        };
        let Cache {
            colorer,
            colors,
            seen,
            ..
        } = cache;
        let colorer = colorer.get_or_insert_with(|| Colorer::new(&settings));
        colorer.update(&settings);
        let (id, revision) = (self.buffer.id(), self.buffer.revision());
        if *seen != (id, revision) {
            let from = if seen.0 == id {
                self.buffer.changed_since(seen.1)
            } else {
                0
            };
            colorer.change_line(from);
            *seen = (id, revision);
        }
        colors.resize_with(lines, Colors::new);
        let from = colorer.current_line();
        for (index, line) in colors.iter_mut().enumerate().take(view.end).skip(from) {
            *line = colorer.highlight_line(&self.buffer.line(index)).collect();
        }
    }

    /// Where the place before byte `column` of `line` is.
    fn point(&self, bounds: Rectangle, cache: &mut Cache, line: usize, column: usize) -> Point {
        let x = self.shaped(cache, line).x(column);
        #[allow(clippy::cast_precision_loss)]
        let y = line as f32 * self.line_height;
        Point::new(bounds.x + x, bounds.y + y)
    }

    /// The place in the text nearest to `point`.
    fn hit(&self, bounds: Rectangle, cache: &mut Cache, point: Point) -> Position {
        let y = ((point.y - bounds.y).max(0.0) / self.line_height).floor();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let line = (y as usize).min(self.buffer.line_count() - 1);
        let shaped = self.shaped(cache, line);
        let x = (point.x - bounds.x).max(0.0);
        let column = shaped
            .paragraph
            .hit_test(Point::new(x, self.line_height / 2.0))
            .map_or(shaped.text.len(), |hit| hit.cursor());
        Position { line, column }
    }

    /// Does what a key is bound to.
    fn apply(
        &self,
        binding: Binding<M>,
        state: &mut State,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        let action = match binding {
            Binding::Unfocus => {
                state.focus = None;
                return;
            }
            Binding::Copy | Binding::Cut => {
                let Some(text) = self.buffer.selection() else {
                    return;
                };
                clipboard.write(clipboard::Kind::Standard, text);
                if matches!(binding, Binding::Copy) {
                    return;
                }
                Action::Edit(Edit::Delete)
            }
            Binding::Paste => {
                let Some(text) = clipboard.read(clipboard::Kind::Standard) else {
                    return;
                };
                Action::Edit(Edit::Paste(text.into()))
            }
            Binding::Move(motion) => Action::Move(motion),
            Binding::Select(motion) => Action::Select(motion),
            Binding::SelectWord => Action::SelectWord,
            Binding::SelectLine => Action::SelectLine,
            Binding::SelectAll => Action::SelectAll,
            Binding::Insert(c) => Action::Edit(Edit::Insert(c)),
            Binding::Enter => Action::Edit(Edit::Enter),
            Binding::Backspace => Action::Edit(Edit::Backspace),
            Binding::Delete => Action::Edit(Edit::Delete),
            Binding::Sequence(sequence) => {
                for binding in sequence {
                    self.apply(binding, state, clipboard, shell);
                }
                return;
            }
            Binding::Custom(message) => {
                shell.publish(message);
                return;
            }
        };
        shell.publish((self.on_input)(Input::Act(action)));
    }
}

/// One line, ready to draw.
struct Shaped {
    text: String,
    colors: Colors,
    paragraph: Paragraph,
}

impl Shaped {
    /// How far from the line's start the place before byte `column` is.
    fn x(&self, column: usize) -> f32 {
        let before = &self.text[..self.text.floor_char_boundary(column)];
        if before.is_empty() {
            return 0.0;
        }
        let letters = before.graphemes(false).count();
        self.paragraph
            .grapheme_position(0, letters)
            .map_or(0.0, |point| point.x)
    }
}

/// What is kept between frames. The renderer holds on to the paragraphs
/// only weakly, so they live here.
#[derive(Default)]
struct Cache {
    colorer: Option<Colorer>,
    colors: Vec<Colors>,
    /// The buffer and revision the colorer knows.
    seen: (u64, u64),
    lines: HashMap<usize, Shaped>,
    /// The line being composed in.
    composed: Option<Shaped>,
    /// Font size and line height of `lines`.
    metrics: (f32, f32),
}

#[derive(Default)]
struct State {
    cache: RefCell<Cache>,
    focus: Option<Focus>,
    last_click: Option<mouse::Click>,
    dragging: bool,
    dragged_to: Option<Position>,
    shift: bool,
    preedit: String,
}

/// The keys are here.
struct Focus {
    /// The caret blinks from this moment.
    since: time::Instant,
    now: time::Instant,
    window: bool,
}

impl Focus {
    fn new() -> Self {
        let now = time::Instant::now();
        Self {
            since: now,
            now,
            window: true,
        }
    }

    fn restart(&mut self) {
        self.since = time::Instant::now();
        self.now = self.since;
    }

    fn caret_shows(&self) -> bool {
        self.window && ((self.now - self.since).as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }
}

impl operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    fn focus(&mut self) {
        self.focus = Some(Focus::new());
    }

    fn unfocus(&mut self) {
        self.focus = None;
        self.dragging = false;
        self.preedit.clear();
    }
}

impl<'a, M: Clone + 'a> Widget<M, Theme, iced::Renderer> for CodeEditor<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let cache = tree.state.downcast_mut::<State>().cache.get_mut();
        let metrics = (self.tokens.font_size, self.line_height);
        if cache.metrics != metrics {
            cache.metrics = metrics;
            cache.lines.clear();
        }
        let size = Size::new(self.width, self.height);
        layout::Node::new(limits.resolve(
            Length::Fixed(self.width),
            Length::Fixed(size.height),
            size,
        ))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        operation.focusable(Some(&self.id.into()), layout.bounds(), state);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(point) = cursor.position_over(bounds) else {
                    operation::Focusable::unfocus(state);
                    return;
                };
                let click = mouse::Click::new(point, mouse::Button::Left, state.last_click);
                let unit = match click.kind() {
                    mouse::click::Kind::Single => Unit::Letter,
                    mouse::click::Kind::Double => Unit::Word,
                    mouse::click::Kind::Triple => Unit::Line,
                };
                let at = self.hit(bounds, state.cache.get_mut(), point);
                state.last_click = Some(click);
                state.dragging = true;
                state.dragged_to = Some(at);
                state.focus = Some(Focus::new());
                shell.publish((self.on_input)(Input::Press {
                    at,
                    unit,
                    extend: state.shift,
                }));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.dragging = false;
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                let Some(point) = cursor.land().position() else {
                    return;
                };
                let at = self.hit(bounds, state.cache.get_mut(), point);
                if state.dragged_to != Some(at) {
                    state.dragged_to = Some(at);
                    shell.publish((self.on_input)(Input::Drag(at)));
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                ..
            }) if state.focus.is_some() => {
                let press = KeyPress {
                    key: key.clone(),
                    modified_key: modified_key.clone(),
                    physical_key: *physical_key,
                    modifiers: *modifiers,
                    text: text.clone(),
                    status: Status::Focused {
                        is_hovered: cursor.is_over(bounds),
                    },
                };
                if let Some(binding) = (self.key_binding)(press) {
                    if !matches!(binding, Binding::Unfocus) {
                        shell.capture_event();
                    }
                    self.apply(binding, state, clipboard, shell);
                    if let Some(focus) = &mut state.focus {
                        focus.restart();
                    }
                }
            }
            Event::InputMethod(event) => match event {
                input_method::Event::Opened | input_method::Event::Closed => {
                    state.preedit.clear();
                    shell.request_redraw();
                }
                input_method::Event::Preedit(content, _) if state.focus.is_some() => {
                    state.preedit.clone_from(content);
                    shell.request_redraw();
                }
                input_method::Event::Commit(content) if state.focus.is_some() => {
                    state.preedit.clear();
                    let paste = Edit::Paste(content.clone().into());
                    shell.publish((self.on_input)(Input::Act(Action::Edit(paste))));
                    shell.capture_event();
                }
                _ => {}
            },
            Event::Window(window::Event::Unfocused) => {
                if let Some(focus) = &mut state.focus {
                    focus.window = false;
                }
            }
            Event::Window(window::Event::Focused) => {
                if let Some(focus) = &mut state.focus {
                    focus.window = true;
                    focus.restart();
                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                let Some(focus) = state.focus.as_mut().filter(|focus| focus.window) else {
                    return;
                };
                focus.now = *now;
                let since = now.saturating_duration_since(focus.since).as_millis();
                #[allow(clippy::cast_possible_truncation)]
                let left = BLINK.as_millis() - since % BLINK.as_millis();
                shell.request_redraw_at(
                    *now + time::Duration::from_millis(u64::try_from(left).unwrap_or(0)),
                );
                let head = self.buffer.cursor().position;
                let at = self.point(bounds, state.cache.get_mut(), head.line, head.column);
                // The composing text is drawn here, not by the system.
                shell.request_input_method::<&str>(&InputMethod::Enabled {
                    cursor: Rectangle::new(at, Size::new(1.0, self.line_height)),
                    purpose: input_method::Purpose::Normal,
                    preedit: None,
                });
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let view = self.visible(bounds, viewport);
        let cache = &mut *state.cache.borrow_mut();
        self.color(cache, view.clone());
        cache.lines.retain(|line, _| view.contains(line));
        cache.composed = None;

        let lh = self.line_height;
        let (head, anchor) = {
            let at = self.buffer.cursor();
            (at.position, at.selection.unwrap_or(at.position))
        };
        let order = |p: Position| (p.line, p.column);
        let (from, to) = if order(head) < order(anchor) {
            (head, anchor)
        } else {
            (anchor, head)
        };
        let focused = state.focus.is_some();
        let (fg, selection) = (self.tokens.fg, self.tokens.selection);
        let quad = |renderer: &mut iced::Renderer, bounds: Rectangle, color: Color| {
            if let Some(bounds) = bounds.intersection(&clip) {
                let quad = renderer::Quad {
                    bounds,
                    ..renderer::Quad::default()
                };
                renderer.fill_quad(quad, color);
            }
        };

        for index in view {
            #[allow(clippy::cast_precision_loss)]
            let origin = Point::new(bounds.x, bounds.y + index as f32 * lh);
            let shaped = self.shaped(cache, index);
            if focused && from != to && (from.line..=to.line).contains(&index) {
                let left = if index == from.line {
                    shaped.x(from.column)
                } else {
                    0.0
                };
                let right = if index == to.line {
                    shaped.x(to.column)
                } else {
                    // The line break is selected too.
                    shaped.x(shaped.text.len()) + self.tokens.font_size / 2.0
                };
                let area = Rectangle::new(
                    Point::new(origin.x + left, origin.y),
                    Size::new(right - left, lh),
                );
                quad(renderer, area, selection);
            }
            let composing = focused && index == head.line && !state.preedit.is_empty();
            let column = shaped.text.floor_char_boundary(head.column);
            if composing {
                let mut text = shaped.text.clone();
                text.insert_str(column, &state.preedit);
                let colors = shaped
                    .colors
                    .iter()
                    .filter(|(range, _)| range.end <= column);
                let colors = colors.cloned().collect();
                cache.composed = Some(self.shape(text, colors));
            }
            let shaped = match &cache.composed {
                Some(composed) if composing => composed,
                _ => &cache.lines[&index],
            };
            renderer.fill_paragraph(&shaped.paragraph, origin, fg, clip);
            if !focused || index != head.line {
                continue;
            }
            let mut caret = shaped.x(column);
            if composing {
                let end = shaped.x(column + state.preedit.len());
                let line = Rectangle::new(
                    Point::new(origin.x + caret, origin.y + lh - 2.0),
                    Size::new(end - caret, 1.0),
                );
                quad(renderer, line, fg);
                caret = end;
            }
            if state.focus.as_ref().is_some_and(Focus::caret_shows) {
                let area =
                    Rectangle::new(Point::new(origin.x + caret, origin.y), Size::new(1.0, lh));
                quad(renderer, area, fg);
            }
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

impl<'a, M: Clone + 'a> From<CodeEditor<'a, M>> for Element<'a, M> {
    fn from(editor: CodeEditor<'a, M>) -> Self {
        Element::new(editor)
    }
}

#[cfg(test)]
mod tests;
