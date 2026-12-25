//! One of the three texts side by side: only the lines in view are laid out
//! and drawn, so a file of any length opens and types at once. The middle
//! one is an editor (iced's lays out every line of a file).
//!
//! Exact places in a line come from the paragraph that draws it, so the
//! cursor stands right next to wide and fallback-font letters too.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use iced::advanced::input_method::{self, InputMethod};
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, clipboard, layout, mouse, overlay, renderer,
};
use iced::widget::text_editor::{self, Binding, KeyPress, Motion};
use iced::{Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};
use iced::{keyboard, window};
use unicode_segmentation::UnicodeSegmentation;

use super::Message;
use super::text::{Action, Place, Text};
use crate::highlight::{Spans, Tone};
use crate::theme::Tokens;
use crate::widgets::format::code_text;
use crate::widgets::shift;

type Paragraph = <Renderer as text::Renderer>::Paragraph;

/// Room beside the line numbers, and at the edge of the code.
const GAP: f32 = 8.0;
/// Buttons a line has room for, each as wide as a line is high.
const SLOTS: f32 = 2.0;
const BLINK: u128 = 500;

/// Which part of a pane is where.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shape {
    pub column: usize,
    pub row_height: f32,
    /// Width of the line numbers.
    pub numbers: f32,
}

impl Shape {
    /// Everything but the code, which alone moves sideways.
    pub fn fixed(self) -> f32 {
        SLOTS * self.row_height + self.numbers + 3.0 * GAP
    }

    /// Left edges of the buttons, the numbers and the code. The buttons
    /// are where the pane meets the result.
    fn places(self, width: f32) -> (f32, f32, f32) {
        let slots = SLOTS * self.row_height;
        match self.column {
            0 => (width - slots, width - slots - GAP - self.numbers, GAP),
            1 => (GAP + self.numbers + GAP, GAP, self.fixed()),
            _ => (0.0, slots + GAP, self.fixed()),
        }
    }

    fn code(self, bounds: Rectangle) -> Rectangle {
        let (_, _, x) = self.places(bounds.width);
        Rectangle {
            x: bounds.x + x,
            width: (bounds.width - self.fixed()).max(0.0),
            ..bounds
        }
    }
}

/// A line of code to draw.
pub(super) struct Row<'a> {
    pub text: &'a str,
    pub spans: Option<&'a Spans>,
    /// Bytes set apart from the rest.
    pub marked: &'a [Range<usize>],
    /// Search matches, and whether each is the one the search is at.
    pub hits: Vec<(Range<usize>, bool)>,
}

/// Lines on a background of their own; without lines, the place between two.
#[derive(Debug, Clone)]
pub(super) struct Fill {
    pub rows: Range<usize>,
    pub code: Color,
    pub gutter: Color,
    /// Dashes around it: this is settled.
    pub outline: Option<Color>,
}

/// A button beside line `row`.
pub(super) struct Icon<'a> {
    pub slot: u8,
    pub row: usize,
    pub button: Element<'a, Message>,
}

pub(super) struct Pane<'a> {
    pub t: &'a Tokens,
    pub shape: Shape,
    /// Pixels it is scrolled down, and the code sideways.
    pub offset: f32,
    pub pan: f32,
    /// The lines in view, from line `first`.
    pub first: usize,
    pub rows: Vec<Row<'a>>,
    pub fills: Vec<Fill>,
    icons: Vec<(u8, usize)>,
    buttons: Vec<Element<'a, Message>>,
    editor: Option<(Id, &'a Text)>,
}

impl<'a> Pane<'a> {
    pub fn new(t: &'a Tokens, shape: Shape, first: usize, rows: Vec<Row<'a>>) -> Self {
        Self {
            t,
            shape,
            offset: 0.0,
            pan: 0.0,
            first,
            rows,
            fills: Vec::new(),
            icons: Vec::new(),
            buttons: Vec::new(),
            editor: None,
        }
    }

    pub fn icons(mut self, icons: Vec<Icon<'a>>) -> Self {
        for icon in icons {
            self.icons.push((icon.slot, icon.row));
            self.buttons.push(icon.button);
        }
        self
    }

    /// The text can be typed in; it is that of the rows.
    pub fn editable(mut self, id: &'static str, text: &'a Text) -> Self {
        self.editor = Some((Id::new(id), text));
        self
    }

    /// Top of line `row`, from the top of the pane.
    #[allow(clippy::cast_precision_loss)]
    fn top(&self, row: usize) -> f32 {
        row as f32 * self.shape.row_height - self.offset
    }

    /// Left edge of the code as it is scrolled.
    fn code_x(&self, bounds: Rectangle) -> f32 {
        self.shape.code(bounds).x - self.pan
    }

    /// The place in the text nearest to `point`.
    fn place(&self, state: &State, bounds: Rectangle, point: Point) -> Place {
        let y = (point.y - bounds.y + self.offset) / self.shape.row_height;
        if y < 0.0 {
            return Place::default();
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let line = y as usize;
        let shown = line
            .checked_sub(self.first)
            .and_then(|i| Some((self.rows.get(i)?, state.lines.get(i)?)));
        let column = shown.map_or(usize::MAX, |(row, line)| {
            line.column(row.text, point.x - self.code_x(bounds))
        });
        Place::new(line, column)
    }

    /// Where `place` is drawn, when its line is.
    fn caret(&self, state: &State, bounds: Rectangle, place: Place) -> Option<Rectangle> {
        let i = place.line.checked_sub(self.first)?;
        let x = state.lines.get(i)?.x(self.rows.get(i)?.text, place.column);
        Some(Rectangle {
            x: self.code_x(bounds) + x,
            y: bounds.y + self.top(place.line),
            width: 1.5,
            height: self.shape.row_height,
        })
    }

    fn input_method<'b>(&self, state: &'b State, bounds: Rectangle) -> InputMethod<&'b str> {
        let caret = self
            .editor
            .as_ref()
            .filter(|_| state.focus.as_ref().is_some_and(|focus| focus.window))
            .and_then(|(_, text)| self.caret(state, bounds, text.cursor.at));
        match caret {
            Some(cursor) => InputMethod::Enabled {
                cursor,
                purpose: input_method::Purpose::Normal,
                preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
            },
            None => InputMethod::Disabled,
        }
    }

    /// Handles what the text itself is for. Whether it did.
    #[allow(clippy::too_many_arguments)]
    fn edit(
        &self,
        text: &Text,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        let mut act = |action| {
            shell.publish(Message::Act(action));
            true
        };
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(at) = cursor.position_over(bounds) else {
                    state.focus = None;
                    state.preedit = None;
                    return false;
                };
                let (slots, ..) = self.shape.places(bounds.width);
                let buttons = slots..slots + SLOTS * self.shape.row_height;
                if buttons.contains(&(at.x - bounds.x)) {
                    // Between the buttons: nothing to do, and no reason to
                    // take the keyboard from the text.
                    return false;
                }
                let click = mouse::Click::new(at, mouse::Button::Left, state.click);
                state.focus = Some(Focus::now());
                state.dragging = click.kind() == mouse::click::Kind::Single;
                state.click = Some(click);
                match click.kind() {
                    mouse::click::Kind::Single => {
                        let at = self.place(state, bounds, at);
                        state.last = Some(at);
                        let extend = state.modifiers.shift();
                        act(Action::Press { at, extend })
                    }
                    mouse::click::Kind::Double => act(Action::SelectWord),
                    mouse::click::Kind::Triple => act(Action::SelectLine),
                }
            }
            // Its menu is about what is selected, or the place pressed.
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                let Some(at) = cursor.position_over(self.shape.code(bounds)) else {
                    return false;
                };
                let at = self.place(state, bounds, at);
                let selected = text.cursor.selection();
                if !selected.is_some_and(|range| range.start <= at && at <= range.end) {
                    act(Action::Press { at, extend: false });
                }
                shell.publish(Message::Menu);
                true
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.dragging = false;
                false
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                let Some(at) = cursor.position() else {
                    return false;
                };
                let at = self.place(state, bounds, at);
                if state.last == Some(at) {
                    return false;
                }
                state.last = Some(at);
                act(Action::Drag(at))
            }
            Event::InputMethod(event) if state.focus.is_some() => {
                match event {
                    input_method::Event::Opened => {
                        state.preedit = Some(input_method::Preedit::new());
                    }
                    input_method::Event::Closed => state.preedit = None,
                    input_method::Event::Preedit(content, selection) => {
                        state.preedit = Some(input_method::Preedit {
                            content: content.clone(),
                            selection: selection.clone(),
                            text_size: Some(self.t.font_size.into()),
                        });
                    }
                    input_method::Event::Commit(text) => {
                        act(Action::Type(text.clone()));
                    }
                }
                shell.request_redraw();
                true
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text: typed,
                ..
            }) if state.focus.is_some() => {
                let press = KeyPress {
                    key: key.clone(),
                    modified_key: modified_key.clone(),
                    physical_key: *physical_key,
                    modifiers: *modifiers,
                    text: typed.clone(),
                    status: text_editor::Status::Focused { is_hovered: false },
                };
                let selected = text.cursor.selection().is_some();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let page = ((bounds.height / self.shape.row_height) as usize).max(2) - 1;
                let Some(commands) = commands(press, page, selected) else {
                    if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape)) {
                        state.focus = None;
                        state.preedit = None;
                        shell.request_redraw();
                    }
                    return false;
                };
                for command in commands {
                    match command {
                        Command::Act(action) => shell.publish(Message::Act(action)),
                        Command::Copy { cut } => {
                            if let Some(copied) = text.copied() {
                                clipboard.write(clipboard::Kind::Standard, copied);
                                if cut && !selected {
                                    shell.publish(Message::Act(Action::SelectLine));
                                }
                                if cut {
                                    shell.publish(Message::Act(Action::Delete));
                                }
                            }
                        }
                        Command::Paste => {
                            if let Some(text) = clipboard.read(clipboard::Kind::Standard) {
                                shell.publish(Message::Act(Action::Paste(text)));
                            }
                        }
                        Command::Redo => shell.publish(Message::Redo),
                    }
                }
                if let Some(focus) = &mut state.focus {
                    focus.since = Instant::now();
                }
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Command {
    Act(Action),
    Copy { cut: bool },
    Paste,
    Redo,
}

/// What a key does in the text; `None` for the ones that are the app's.
fn commands(press: KeyPress, page: usize, selected: bool) -> Option<Vec<Command>> {
    use iced::keyboard::{Key, key::Named};
    let m = press.modifiers;
    let one = |action| Some(vec![Command::Act(action)]);
    // Removes what `motion` passes, or what is selected.
    let remove = |motion| {
        let select = (!selected).then_some(Command::Act(Action::Select(motion)));
        let remove = Command::Act(Action::Backspace);
        Some(select.into_iter().chain([remove]).collect())
    };
    match press.key.as_ref() {
        Key::Named(Named::Escape) => return None,
        Key::Named(Named::Enter) if m.command() => return None,
        Key::Named(Named::Tab) if m.control() || m.command() || m.alt() => return None,
        Key::Named(Named::Tab) => return one(Action::Tab { back: m.shift() }),
        Key::Named(page_key @ (Named::PageUp | Named::PageDown)) => {
            return one(Action::Page {
                rows: page,
                back: page_key == Named::PageUp,
                select: m.shift(),
            });
        }
        Key::Named(arrow @ (Named::ArrowUp | Named::ArrowDown))
            if m.alt() && m.shift() && !m.command() =>
        {
            return one(Action::MoveLines {
                back: arrow == Named::ArrowUp,
            });
        }
        Key::Named(Named::Backspace) if m.macos_command() => return one(Action::DeleteToStart),
        Key::Named(Named::Backspace) if m.jump() => return remove(Motion::WordLeft),
        _ => {}
    }
    // ⌘S, ⌘Z and the like are the app's; they must not type their letter.
    if m.command()
        && !m.alt()
        && let Some(letter) = press.key.to_latin(press.physical_key)
        && !matches!(letter, 'a' | 'c' | 'v' | 'x')
    {
        return match letter {
            'd' if !m.shift() => one(Action::Duplicate),
            // Ctrl+Y, the other redo of PCs.
            'y' if !m.shift() && !m.macos_command() => Some(vec![Command::Redo]),
            _ => None,
        };
    }
    let action = match Binding::<()>::from_key_press(press)? {
        Binding::Copy => return Some(vec![Command::Copy { cut: false }]),
        Binding::Cut => return Some(vec![Command::Copy { cut: true }]),
        Binding::Paste => return Some(vec![Command::Paste]),
        Binding::Move(motion) => Action::Move(motion),
        Binding::Select(motion) => Action::Select(motion),
        Binding::SelectWord => Action::SelectWord,
        Binding::SelectLine => Action::SelectLine,
        Binding::SelectAll => Action::SelectAll,
        Binding::Insert(c) => Action::Type(c.into()),
        Binding::Enter => Action::Enter,
        Binding::Backspace => Action::Backspace,
        Binding::Delete => Action::Delete,
        Binding::Unfocus | Binding::Sequence(_) | Binding::Custom(()) => return None,
    };
    one(action)
}

/// A line of code laid out.
struct Shaped {
    shown: String,
    paragraph: Paragraph,
}

impl Shaped {
    fn new(row: &Row<'_>, t: &Tokens, row_height: f32) -> Self {
        let mut spans = Vec::new();
        let mut push = |tone: Tone, part: &str| {
            spans.push(
                text::Span::<(), iced::Font>::new(code_text(part).into_owned()).color(t.tone(tone)),
            );
        };
        match row.spans {
            Some(tones) => tones
                .iter(row.text)
                .for_each(|(tone, part)| push(tone, part)),
            None => push(Tone::Plain, row.text),
        }
        Self {
            shown: code_text(row.text).into_owned(),
            paragraph: Paragraph::with_spans(text::Text {
                content: &spans[..],
                bounds: Size::INFINITE,
                size: t.font_size.into(),
                line_height: text::LineHeight::Absolute(row_height.into()),
                font: crate::platform::mono_font(),
                align_x: text::Alignment::Default,
                align_y: iced::alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
            }),
        }
    }

    /// Left edge of byte `column` of `raw`, from the start of the line.
    fn x(&self, raw: &str, column: usize) -> f32 {
        let end = code_text(&raw[..raw.floor_char_boundary(column)]).len();
        if end == 0 {
            return 0.0;
        }
        let clusters = self.shown[..self.shown.floor_char_boundary(end)]
            .graphemes(true)
            .count();
        self.paragraph
            .grapheme_position(0, clusters)
            .map_or_else(|| self.paragraph.min_width(), |point| point.x)
    }

    /// The byte of `raw` whose left edge is nearest to `x`.
    fn column(&self, raw: &str, x: f32) -> usize {
        if x <= 0.0 {
            return 0;
        }
        let y = f32::from(self.paragraph.size()) * 0.6;
        let Some(hit) = self.paragraph.hit_test(Point::new(x, y)) else {
            return raw.len();
        };
        let shown = hit.cursor();
        let mut seen = 0;
        for (at, cluster) in raw.grapheme_indices(true) {
            let width = code_text(cluster).len();
            // Within a tab, the nearer end of it.
            if shown < seen + width {
                return if (shown - seen) * 2 >= width && shown > seen {
                    at + cluster.len()
                } else {
                    at
                };
            }
            seen += width;
        }
        raw.len()
    }
}

struct Focus {
    since: Instant,
    now: Instant,
    window: bool,
}

impl Focus {
    fn now() -> Self {
        let now = Instant::now();
        Self {
            since: now,
            now,
            window: true,
        }
    }

    fn blinked(&self) -> u128 {
        self.now.saturating_duration_since(self.since).as_millis()
    }
}

#[derive(Default)]
struct State {
    focus: Option<Focus>,
    preedit: Option<input_method::Preedit>,
    click: Option<mouse::Click>,
    dragging: bool,
    /// The place last reported, so moving within it sends nothing.
    last: Option<Place>,
    modifiers: keyboard::Modifiers,
    /// The rows in view, laid out; the same line is not laid out twice.
    lines: Vec<Rc<Shaped>>,
    known: HashMap<u64, Rc<Shaped>>,
}

impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    fn focus(&mut self) {
        self.focus = Some(Focus::now());
    }

    fn unfocus(&mut self) {
        self.focus = None;
        self.preedit = None;
    }
}

fn key(row: &Row<'_>, t: &Tokens) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    row.text.hash(&mut hasher);
    t.font_size.to_bits().hash(&mut hasher);
    let mut color = |tone, len: usize| {
        t.tone(tone).into_rgba8().hash(&mut hasher);
        len.hash(&mut hasher);
    };
    match row.spans {
        Some(spans) => spans.lengths().for_each(|(tone, len)| color(tone, len)),
        None => color(Tone::Plain, 0),
    }
    hasher.finish()
}

fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            ..renderer::Quad::default()
        },
        color,
    );
}

/// A dashed line across `bounds`, at its height `y`.
fn dashes(renderer: &mut Renderer, bounds: Rectangle, y: f32, color: Color) {
    let end = bounds.x + bounds.width;
    let mut x = bounds.x;
    while x < end {
        let dash = Rectangle {
            x,
            y,
            width: 5.0_f32.min(end - x),
            height: 1.0,
        };
        quad(renderer, dash, color);
        x += 9.0;
    }
}

impl Widget<Message, Theme, Renderer> for Pane<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.buttons.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.buttons);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let mut known = HashMap::with_capacity(self.rows.len());
        state.lines = self
            .rows
            .iter()
            .map(|row| {
                let key = key(row, self.t);
                let line = known
                    .get(&key)
                    .cloned()
                    .or_else(|| state.known.remove(&key))
                    .unwrap_or_else(|| Rc::new(Shaped::new(row, self.t, self.shape.row_height)));
                known.insert(key, line.clone());
                line
            })
            .collect();
        state.known = known;
        let size = limits.max();
        let (slots, ..) = self.shape.places(size.width);
        let side = self.shape.row_height;
        let limits = layout::Limits::new(Size::ZERO, Size::new(side, side));
        let tops: Vec<_> = self.icons.iter().map(|(_, row)| self.top(*row)).collect();
        let buttons = self
            .buttons
            .iter_mut()
            .zip(&mut tree.children)
            .zip(self.icons.iter().zip(tops))
            .map(|((button, tree), ((slot, _), top))| {
                button
                    .as_widget_mut()
                    .layout(tree, renderer, &limits)
                    .move_to(Point::new(slots + f32::from(*slot) * side, top))
            })
            .collect();
        layout::Node::with_children(size, buttons)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        if let Some((id, _)) = &self.editor {
            operation.focusable(Some(id), bounds, state);
        }
        operation.container(None, bounds);
        let code = self.shape.code(bounds);
        operation.traverse(&mut |operation| {
            for (i, row) in self.rows.iter().enumerate() {
                let line = Rectangle {
                    y: bounds.y + self.top(self.first + i),
                    height: self.shape.row_height,
                    ..code
                };
                if let Some(line) = line.intersection(&bounds) {
                    operation.text(None, line, row.text);
                }
            }
            for ((button, tree), layout) in self
                .buttons
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                button
                    .as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let over = cursor.is_over(bounds);
        // A button scrolled half out of the pane ends where the pane does.
        let near = if over {
            cursor
        } else {
            mouse::Cursor::Unavailable
        };
        for ((button, tree), layout) in self
            .buttons
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            button.as_widget_mut().update(
                tree, event, layout, near, renderer, clipboard, shell, viewport,
            );
        }
        if shell.is_event_captured() {
            return;
        }
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if over => {
                let (x, y) = match shift::pan_delta(*delta, state.modifiers.shift()) {
                    Some(x) => (x, 0.0),
                    None => (0.0, shift::pixels(*delta).1),
                };
                shell.publish(Message::Wheel(self.shape.column, x, y));
                shell.capture_event();
                return;
            }
            Event::Window(event) => match event {
                window::Event::Unfocused => {
                    if let Some(focus) = &mut state.focus {
                        focus.window = false;
                    }
                }
                window::Event::Focused => {
                    if state.focus.is_some() {
                        state.focus = Some(Focus::now());
                        shell.request_redraw();
                    }
                }
                window::Event::RedrawRequested(now) => {
                    if let Some(focus) = state.focus.as_mut().filter(|focus| focus.window) {
                        focus.now = *now;
                        let left = BLINK - focus.blinked() % BLINK;
                        #[allow(clippy::cast_possible_truncation)]
                        shell.request_redraw_at(*now + Duration::from_millis(left as u64));
                    }
                    if self.editor.is_some() {
                        shell.request_input_method(&self.input_method(state, bounds));
                    }
                }
                _ => {}
            },
            _ => {}
        }
        if let Some((_, text)) = &self.editor
            && self.edit(text, state, event, bounds, cursor, clipboard, shell)
        {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        if !cursor.is_over(bounds) {
            return mouse::Interaction::None;
        }
        let button = self
            .buttons
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((button, tree), layout)| {
                button
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default();
        if button == mouse::Interaction::None
            && self.editor.is_some()
            && cursor.is_over(self.shape.code(bounds))
        {
            mouse::Interaction::Text
        } else {
            button
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<State>();
        let code = self.shape.code(bounds);
        renderer.with_layer(clip, |renderer| {
            self.draw_fills(renderer, bounds, code);
            self.draw_rows(renderer, state, bounds, code, clip);
            let near = if cursor.is_over(bounds) {
                cursor
            } else {
                mouse::Cursor::Unavailable
            };
            for ((button, tree), layout) in self
                .buttons
                .iter()
                .zip(&tree.children)
                .zip(layout.children())
            {
                button
                    .as_widget()
                    .draw(tree, renderer, theme, style, layout, near, viewport);
            }
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        overlay::from_children(
            &mut self.buttons,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl Pane<'_> {
    fn draw_fills(&self, renderer: &mut Renderer, bounds: Rectangle, code: Rectangle) {
        for fill in &self.fills {
            let (top, end) = (self.top(fill.rows.start), self.top(fill.rows.end));
            if fill.rows.is_empty() {
                let color = fill.outline.unwrap_or(fill.gutter);
                let y = bounds.y + top - 1.0;
                if fill.outline.is_some() {
                    dashes(renderer, bounds, y, color);
                } else {
                    let line = Rectangle {
                        y,
                        height: 2.0,
                        ..bounds
                    };
                    quad(renderer, line, color);
                }
                continue;
            }
            // Off screen parts add nothing.
            let top = top.max(-2.0);
            let end = end.min(bounds.height + 2.0);
            let area = Rectangle {
                y: bounds.y + top,
                height: (end - top).max(0.0),
                ..bounds
            };
            quad(renderer, area, fill.gutter);
            let area = if self.shape.column == 0 {
                Rectangle {
                    width: code.width + code.x - bounds.x,
                    ..area
                }
            } else {
                Rectangle {
                    x: code.x - GAP / 2.0,
                    width: bounds.x + bounds.width - code.x + GAP / 2.0,
                    ..area
                }
            };
            quad(renderer, area, fill.code);
            if let Some(color) = fill.outline {
                dashes(renderer, bounds, bounds.y + top, color);
                dashes(renderer, bounds, bounds.y + end - 1.0, color);
            }
        }
    }

    fn draw_rows(
        &self,
        renderer: &mut Renderer,
        state: &State,
        bounds: Rectangle,
        code: Rectangle,
        clip: Rectangle,
    ) {
        let Some(code_clip) = code.intersection(&clip) else {
            return;
        };
        let x = self.code_x(bounds);
        let (_, numbers, _) = self.shape.places(bounds.width);
        let cursor = self.editor.as_ref().map(|(_, text)| &text.cursor);
        let selection = cursor.and_then(|cursor| cursor.selection());
        for (i, (row, line)) in self.rows.iter().zip(&state.lines).enumerate() {
            let n = self.first + i;
            let y = bounds.y + self.top(n);
            let mut mark = |from: f32, to: f32, color| {
                let area = Rectangle {
                    x: x + from,
                    y,
                    width: to - from,
                    height: self.shape.row_height,
                };
                if let Some(area) = area.intersection(&code_clip) {
                    quad(renderer, area, color);
                }
            };
            for range in row.marked {
                let color = self.t.fg.scale_alpha(0.16);
                mark(
                    line.x(row.text, range.start),
                    line.x(row.text, range.end),
                    color,
                );
            }
            if let Some(range) = selection
                .as_ref()
                .filter(|range| (range.start.line..=range.end.line).contains(&n))
            {
                let from = if range.start.line == n {
                    line.x(row.text, range.start.column)
                } else {
                    0.0
                };
                let to = if range.end.line == n {
                    line.x(row.text, range.end.column)
                } else {
                    // The line end is selected too.
                    line.x(row.text, row.text.len()) + self.t.char_width()
                };
                mark(from, to, self.t.selection);
            }
            // Over the selection, which is on the match the search is at.
            for (range, active) in &row.hits {
                let (color, _) = self.t.find_match(*active);
                mark(
                    line.x(row.text, range.start),
                    line.x(row.text, range.end),
                    if *active {
                        color.scale_alpha(0.6)
                    } else {
                        color
                    },
                );
            }
            let number = text::Text {
                content: (n + 1).to_string(),
                bounds: Size::new(self.shape.numbers, self.shape.row_height),
                size: self.t.font_size.into(),
                line_height: text::LineHeight::Absolute(self.shape.row_height.into()),
                font: crate::platform::mono_font(),
                align_x: text::Alignment::Right,
                align_y: iced::alignment::Vertical::Top,
                shaping: text::Shaping::Basic,
                wrapping: text::Wrapping::None,
            };
            let at = Point::new(bounds.x + numbers + self.shape.numbers, y);
            if y >= clip.y && y + self.shape.row_height <= clip.y + clip.height {
                renderer.fill_text(number, at, self.t.dim, clip);
            } else {
                // The software renderer does not cut plain text off.
                let number = Paragraph::with_text(number.as_ref());
                renderer.fill_paragraph(&number, at, self.t.dim, clip);
            }
            renderer.fill_paragraph(&line.paragraph, Point::new(x, y), self.t.fg, code_clip);
        }
        if let (Some(cursor), Some(focus)) = (cursor, &state.focus)
            && focus.window
            && (focus.blinked() / BLINK).is_multiple_of(2)
            && let Some(caret) = self.caret(state, bounds, cursor.at)
            && let Some(caret) = caret.intersection(&Rectangle {
                x: code_clip.x - 1.0,
                width: code_clip.width + 1.0,
                ..code_clip
            })
        {
            quad(renderer, caret, self.t.fg);
        }
    }
}

impl<'a> From<Pane<'a>> for Element<'a, Message> {
    fn from(pane: Pane<'a>) -> Self {
        Self::new(pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::key::{Code, Named, Physical};
    use iced::keyboard::{Key, Modifiers};

    fn press(key: Key, code: Code, modifiers: Modifiers) -> Option<Vec<Command>> {
        let text = match &key {
            Key::Character(c) => Some(c.clone()),
            _ => None,
        };
        let press = KeyPress {
            modified_key: key.clone(),
            key,
            physical_key: Physical::Code(code),
            modifiers,
            text,
            status: text_editor::Status::Focused { is_hovered: false },
        };
        commands(press, 20, false)
    }

    #[test]
    fn the_apps_shortcuts_type_nothing_with_any_input_method() {
        let cmd = Modifiers::COMMAND;
        for (letter, code) in [("s", Code::KeyS), ("ㄴ", Code::KeyS), ("ㅋ", Code::KeyZ)] {
            assert!(press(Key::Character(letter.into()), code, cmd).is_none());
        }
        let none = Modifiers::empty();
        assert!(press(Key::Named(Named::Escape), Code::Escape, none).is_none());
        if cmd.macos_command() {
            assert_eq!(
                press(Key::Named(Named::Backspace), Code::Backspace, cmd),
                Some(vec![Command::Act(Action::DeleteToStart)])
            );
        }
        assert_eq!(
            press(Key::Character("ㅊ".into()), Code::KeyC, cmd),
            Some(vec![Command::Copy { cut: false }])
        );
        assert_eq!(
            press(Key::Character("s".into()), Code::KeyS, none),
            Some(vec![Command::Act(Action::Type("s".into()))])
        );
        assert_eq!(
            press(Key::Character("ㅇ".into()), Code::KeyD, cmd),
            Some(vec![Command::Act(Action::Duplicate)])
        );
        let lines = Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(
            press(Key::Named(Named::ArrowUp), Code::ArrowUp, lines),
            Some(vec![Command::Act(Action::MoveLines { back: true })])
        );
    }

    #[test]
    fn places_in_a_line_count_tabs_and_wide_letters() {
        let raw = "\t가 b";
        let row = Row {
            text: raw,
            spans: None,
            marked: &[],
            hits: Vec::new(),
        };
        let t = crate::theme::preset("dark");
        let line = Shaped::new(&row, &t, 20.0);
        let mut last = -1.0;
        for column in [0, 1, 4, 5, 6] {
            let x = line.x(raw, column);
            assert!(x > last, "{column}: {x}");
            assert_eq!(line.column(raw, x + 0.5), column);
            last = x;
        }
        assert_eq!(line.column(raw, 10_000.0), raw.len());
    }
}
