use crate::backend::{
    Backend, Command, LinkAction, MouseButton, RenderableContent,
};
use crate::bindings::{BindingAction, BindingsLayout, InputKind};
use crate::contrast::{self, Legible};
use crate::graphics::{Placed, PLACEHOLDER};
use crate::terminal::{Event, Terminal};
use crate::theme::TerminalStyle;
use alacritty_terminal::index::Point as TerminalGridPoint;
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::{cell, TermMode};
use alacritty_terminal::vte::ansi::{self as ansi, NamedColor};
use iced::alignment::Vertical;
use iced::font::{Style as FontStyle, Weight as FontWeight};
use iced::mouse::{Cursor, ScrollDelta};
use iced::widget::canvas::{Path, Text};
use iced::widget::container;
use iced::{Color, Element, Length, Point, Rectangle, Size, Theme, Vector};
use iced_core::clipboard::Kind as ClipboardKind;
use iced_core::keyboard::{Key, Modifiers};
use iced_core::mouse::{self, Click};
use iced_core::text::{Alignment, LineHeight, Shaping};
use iced_core::widget::operation::{self, Focusable};
use iced_graphics::core::widget::{tree, Tree};
use iced_graphics::core::Widget;
use iced_graphics::geometry::Stroke;

pub struct TerminalView<'a> {
    term: &'a Terminal,
}

/// The font of a cell: `base` in the weight and slant its flags ask for.
///
/// The text engine only falls back to fonts of the exact style asked for, and
/// the systems' fonts for Hangul, Han and kana have no italic: asking for one
/// draws an empty box. Characters outside the scripts that monospace fonts
/// slant stay upright.
fn cell_font(base: iced::Font, cell: &cell::Cell) -> iced::Font {
    let mut font = base;
    if cell
        .flags
        .contains(cell::Flags::BOLD)
    {
        font.weight = FontWeight::Bold;
    }
    if cell.flags.contains(cell::Flags::ITALIC) && has_italic(cell.c) {
        font.style = FontStyle::Italic;
    }
    font
}

/// Whether `c` is Latin, Greek or Cyrillic, or common punctuation.
fn has_italic(c: char) -> bool {
    matches!(c, '\0'..='\u{52F}' | '\u{1E00}'..='\u{1FFF}' | '\u{2010}'..='\u{2027}')
}

/// How many columns a cell's glyph spans: two for a wide character
/// (Hangul, CJK, most emoji), whose right half is a spacer cell.
fn glyph_columns(cell: &cell::Cell) -> f32 {
    if cell.flags.contains(cell::Flags::WIDE_CHAR) {
        2.0
    } else {
        1.0
    }
}

fn cell_text(cell: &cell::Cell) -> Option<String> {
    let marks = cell.zerowidth().unwrap_or_default();
    if cell.c == '\t'
        || cell.c == PLACEHOLDER
        || (cell.c == ' ' && marks.is_empty())
    {
        return None;
    }
    let mut text = String::from(cell.c);
    text.extend(marks);
    Some(text)
}

/// In place of an image gf does not have (see `Images::knows`).
const NO_IMAGE: &str = "image not shown";

/// Where a piece of an image shows, and the whole image around it: as large
/// as its cells allow in its own proportions, in their middle.
fn image_bounds(
    image: &Placed,
    cell: Size,
    display_offset: f32,
) -> (Rectangle, Rectangle) {
    let piece = &image.piece;
    let at = |column: i32, line: i32| {
        Point::new(
            column as f32 * cell.width,
            (line as f32 + display_offset) * cell.height,
        )
    };
    let clip = Rectangle::new(
        at(piece.columns.start, piece.lines.start),
        Size::new(
            piece.columns.len() as f32 * cell.width,
            piece.lines.len() as f32 * cell.height,
        ),
    );
    let room = Size::new(
        f32::from(image.columns) * cell.width,
        f32::from(image.rows) * cell.height,
    );
    let scale = (room.width / image.size.width).min(room.height / image.size.height);
    let size = Size::new(image.size.width * scale, image.size.height * scale);
    let margin = Vector::new(
        (room.width - size.width) / 2.0,
        (room.height - size.height) / 2.0,
    );
    let corner = at(piece.column, piece.line) + margin;
    (clip, Rectangle::new(corner, size))
}

impl<'a> TerminalView<'a> {
    pub fn show(term: &'a Terminal) -> Element<'a, Event> {
        container(Self { term })
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| term.theme.container_style())
            .into()
    }

    pub fn focus<Message: 'static>(
        id: iced::widget::Id,
    ) -> iced::Task<Message> {
        iced::widget::operation::focus(id)
    }

    fn is_cursor_in_layout(
        &self,
        cursor: Cursor,
        layout: iced_graphics::core::Layout<'_>,
    ) -> bool {
        if let Some(cursor_position) = cursor.position() {
            let layout_position = layout.position();
            let layout_size = layout.bounds();
            let is_triggered = cursor_position.x >= layout_position.x
                && cursor_position.y >= layout_position.y
                && cursor_position.x < (layout_position.x + layout_size.width)
                && cursor_position.y < (layout_position.y + layout_size.height);

            return is_triggered;
        }

        false
    }

    fn is_cursor_hovered_hyperlink(&self, state: &TerminalViewState) -> bool {
        let content = self.term.backend.renderable_content();
        if let Some(hyperlink_range) = &content.hovered_hyperlink {
            return hyperlink_range.contains(&state.mouse_position_on_grid);
        }

        false
    }

    fn handle_resize(
        &mut self,
        state: &mut TerminalViewState,
        layout: iced_graphics::core::Layout<'_>,
        shell: &mut iced_graphics::core::Shell<'_, Event>,
    ) {
        let layout_size = layout.bounds().size();
        // gf patch: the widget state can outlive its terminal (iced keeps
        // it when another tab's or another shell's terminal takes this
        // place), so the terminal's own fitted size is checked too.
        // Otherwise a shell shown after the panel was resized elsewhere
        // keeps its old grid, and its last lines spill under the panel.
        if state.size != layout_size || self.term.layout_size() != Some(layout_size) {
            state.size = layout_size;
            let cmd = Command::Resize(
                Some(layout_size),
                Some(self.term.font.measure),
            );
            shell.publish(Event::BackendCall(self.term.id, cmd));
        }
    }

    fn handle_focus(
        &self,
        event: &iced_core::Event,
        state: &mut TerminalViewState,
        is_cursor_in_layout: bool,
    ) {
        use iced::Event::Mouse;
        use iced_core::mouse::{Button::Left, Event::ButtonPressed};

        if let Mouse(ButtonPressed(Left)) = event {
            state.focus = is_cursor_in_layout;
        }
    }

    fn handle_mouse_event(
        &self,
        state: &mut TerminalViewState,
        layout_position: Point,
        cursor_position: Point,
        event: &iced::mouse::Event,
    ) -> Vec<Command> {
        let mut commands = Vec::new();
        let terminal_content = self.term.backend.renderable_content();

        match event {
            iced_core::mouse::Event::ButtonPressed(
                iced_core::mouse::Button::Left,
            )
            | iced_core::mouse::Event::CursorMoved { .. } => {
                return Self::handle_pointer_event(
                    state,
                    terminal_content,
                    layout_position,
                    cursor_position,
                    event,
                );
            },
            iced::mouse::Event::WheelScrolled { delta } => {
                let lines = Self::wheel_lines(state, *delta, self.term.font.measure.height);
                if lines != 0 {
                    let cell = Backend::selection_point(
                        cursor_position.x - layout_position.x,
                        cursor_position.y - layout_position.y,
                        &terminal_content.terminal_size,
                        0,
                    );
                    commands.push(Command::Wheel(lines, cell, state.keyboard_modifiers));
                }
            },
            _ => {},
        }

        commands
    }

    /// gf patch: a left press or a pointer move. The pointer's cell is
    /// tracked even while the terminal is not focused, so the press that
    /// focuses it is reported where it happens. It used to be reported at
    /// the cell the pointer last crossed while focused: a program that
    /// takes the mouse (Claude Code) saw a drag from there to the click,
    /// selected the text between and copied it over the clipboard.
    fn handle_pointer_event(
        state: &mut TerminalViewState,
        terminal_content: &RenderableContent,
        layout_position: Point,
        cursor_position: Point,
        event: &iced::mouse::Event,
    ) -> Vec<Command> {
        let mut commands = Vec::new();
        match event {
            iced_core::mouse::Event::ButtonPressed(
                iced_core::mouse::Button::Left,
            ) => {
                Self::track_pointer(
                    state,
                    terminal_content,
                    &cursor_position,
                    layout_position,
                );
                if state.is_focused() {
                    Self::handle_left_button_pressed(
                        state,
                        &terminal_content.terminal_mode,
                        cursor_position,
                        layout_position,
                        &mut commands,
                    );
                }
            },
            iced_core::mouse::Event::CursorMoved { position } => {
                if state.is_focused() {
                    Self::handle_cursor_moved(
                        state,
                        terminal_content,
                        position,
                        layout_position,
                        &mut commands,
                    );
                } else {
                    Self::track_pointer(
                        state,
                        terminal_content,
                        position,
                        layout_position,
                    );
                }
            },
            _ => {},
        }
        commands
    }

    /// Records the grid cell under the pointer.
    fn track_pointer(
        state: &mut TerminalViewState,
        terminal_content: &RenderableContent,
        position: &Point,
        layout_position: Point,
    ) {
        state.mouse_position_on_grid = Backend::selection_point(
            position.x - layout_position.x,
            position.y - layout_position.y,
            &terminal_content.terminal_size,
            terminal_content.display_offset,
        );
    }

    fn handle_left_button_pressed(
        state: &mut TerminalViewState,
        terminal_mode: &TermMode,
        cursor_position: Point,
        layout_position: Point,
        commands: &mut Vec<Command>,
    ) {
        let cmd = if terminal_mode.intersects(TermMode::MOUSE_MODE) {
            Command::MouseReport(
                MouseButton::LeftButton,
                state.keyboard_modifiers,
                state.mouse_position_on_grid,
                true,
            )
        } else {
            let current_click = Click::new(
                cursor_position,
                mouse::Button::Left,
                state.last_click,
            );
            let selection_type = match current_click.kind() {
                mouse::click::Kind::Single => SelectionType::Simple,
                mouse::click::Kind::Double => SelectionType::Semantic,
                mouse::click::Kind::Triple => SelectionType::Lines,
            };
            state.last_click = Some(current_click);
            Command::SelectStart(
                selection_type,
                (
                    cursor_position.x - layout_position.x,
                    cursor_position.y - layout_position.y,
                ),
            )
        };
        commands.push(cmd);
        state.is_dragged = true;
    }

    fn handle_cursor_moved(
        state: &mut TerminalViewState,
        terminal_content: &RenderableContent,
        position: &Point,
        layout_position: Point,
        commands: &mut Vec<Command>,
    ) {
        let cursor_x = position.x - layout_position.x;
        let cursor_y = position.y - layout_position.y;
        Self::track_pointer(state, terminal_content, position, layout_position);

        // gf patch: a program that takes the mouse gets the drag when it
        // asked for drags (1002) or all motion (1003), and nothing when it
        // asked for clicks only. The press started no selection then, so
        // updating one would drag out a stale selection of gf's own.
        if state.is_dragged {
            let terminal_mode = terminal_content.terminal_mode;
            if terminal_mode
                .intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG)
            {
                commands.push(Command::MouseReport(
                    MouseButton::LeftMove,
                    state.keyboard_modifiers,
                    state.mouse_position_on_grid,
                    true,
                ));
            } else if !terminal_mode.intersects(TermMode::MOUSE_MODE) {
                commands.push(Command::SelectUpdate((cursor_x, cursor_y)));
            }
        }

        // Handle link hover if applicable
        if state.keyboard_modifiers == Modifiers::COMMAND {
            commands.push(Command::ProcessLink(
                LinkAction::Hover,
                state.mouse_position_on_grid,
            ));
        }
    }

    fn handle_button_released(
        state: &mut TerminalViewState,
        terminal_mode: &TermMode,
        bindings: &BindingsLayout,
        inside: bool,
        commands: &mut Vec<Command>,
    ) {
        state.is_dragged = false;

        if terminal_mode.intersects(TermMode::MOUSE_MODE) {
            commands.push(Command::MouseReport(
                MouseButton::LeftButton,
                state.keyboard_modifiers,
                state.mouse_position_on_grid,
                false,
            ));
        }

        if inside && bindings.get_action(
            InputKind::Mouse(iced_core::mouse::Button::Left),
            state.keyboard_modifiers,
            *terminal_mode,
        ) == BindingAction::LinkOpen
        {
            commands.push(Command::ProcessLink(
                LinkAction::Open,
                state.mouse_position_on_grid,
            ));
        }
    }

    fn wheel_lines(
        state: &mut TerminalViewState,
        delta: ScrollDelta,
        line_height: f32,
    ) -> i32 {
        let lines = match delta {
            ScrollDelta::Lines { y, .. } => y,
            ScrollDelta::Pixels { y, .. } => y / line_height.max(1.0),
        };
        state.scroll_lines += lines;
        let whole = state.scroll_lines.trunc();
        state.scroll_lines -= whole;
        whole as i32
    }

    /// The command a key press sends to the backend, and whether the
    /// terminal used the press. Copy and paste use it without a command,
    /// so it must still be captured, or the app's own ⌘C runs as well.
    fn handle_keyboard_event(
        &self,
        state: &mut TerminalViewState,
        clipboard: &mut dyn iced_graphics::core::Clipboard,
        event: &iced::keyboard::Event,
    ) -> (Option<Command>, bool) {
        let mut binding_action = BindingAction::Ignore;
        let last_content = self.term.backend.renderable_content();
        match event {
            iced::keyboard::Event::ModifiersChanged(m) => {
                state.keyboard_modifiers = *m;
                let action = if state.keyboard_modifiers == Modifiers::COMMAND {
                    LinkAction::Hover
                } else {
                    LinkAction::Clear
                };
                return (
                    Some(Command::ProcessLink(
                        action,
                        state.mouse_position_on_grid,
                    )),
                    false,
                );
            },
            iced::keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                text,
                ..
            } => match &key {
                Key::Character(_) => {
                    binding_action = character_binding(
                        &self.term.bindings,
                        key,
                        *physical_key,
                        *modifiers,
                        last_content.terminal_mode,
                    );

                    // If no binding matched, only write printable text (when provided)
                    if binding_action == BindingAction::Ignore {
                        // ⌘ (and the Windows key) chords are the app's:
                        // never type their letter into the shell.
                        if modifiers.logo() {
                            return (None, false);
                        }
                        if self.term.option_as_meta {
                            if let Some(bytes) =
                                meta_bytes(key, *physical_key, *modifiers)
                            {
                                return (Some(Command::Write(bytes)), true);
                            }
                        }
                        if let Some(c) = text {
                            return (
                                Some(Command::Write(c.as_bytes().to_vec())),
                                true,
                            );
                        }
                    }
                },
                Key::Named(code) => {
                    binding_action = self.term.bindings.get_action(
                        InputKind::KeyCode(*code),
                        *modifiers,
                        last_content.terminal_mode,
                    );
                },
                _ => {},
            },
            _ => {},
        }

        match binding_action {
            BindingAction::Char(c) => {
                let mut buf = [0, 0, 0, 0];
                let str = c.encode_utf8(&mut buf);
                (Some(Command::Write(str.as_bytes().to_vec())), true)
            },
            BindingAction::Esc(seq) => {
                (Some(Command::Write(seq.as_bytes().to_vec())), true)
            },
            BindingAction::Paste => (
                clipboard
                    .read(ClipboardKind::Standard)
                    .map(Command::Paste),
                true,
            ),
            BindingAction::Copy => {
                if let Some(text) = self.term.backend.selectable_content() {
                    clipboard.write(ClipboardKind::Standard, text);
                }
                (None, true)
            },
            BindingAction::Clear => (Some(Command::Clear), true),
            _ => (None, false),
        }
    }
}

/// ⌥ as Meta: ESC and the key's own character (`⌥b` → `ESC b`), as
/// readline and zle expect, instead of the character macOS types (`∫`).
/// The key is read as on a Latin layout, so it works with any input
/// method; Shift makes the letter upper case.
fn meta_bytes(
    key: &Key,
    physical: iced_core::keyboard::key::Physical,
    modifiers: Modifiers,
) -> Option<Vec<u8>> {
    if !modifiers.alt() || modifiers.control() || modifiers.logo() {
        return None;
    }
    let Key::Character(typed) = key else {
        return None;
    };
    let mut chars = typed.chars();
    let c = match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_graphic() => c,
        _ => key.to_latin(physical)?,
    };
    let c = if modifiers.shift() {
        c.to_ascii_uppercase()
    } else {
        c
    };
    Some(vec![0x1b, c as u8])
}

/// The binding for a character key. The typed character is tried first,
/// then the Latin key at the same place, so ⌘C, ⌘V and Ctrl+C still work
/// while a non-Latin input method (Korean, Russian, ...) is on.
fn character_binding(
    bindings: &BindingsLayout,
    key: &Key,
    physical: iced_core::keyboard::key::Physical,
    modifiers: Modifiers,
    mode: TermMode,
) -> BindingAction {
    let Key::Character(typed) = key else {
        return BindingAction::Ignore;
    };
    let action = bindings.get_action(
        InputKind::Char(typed.to_ascii_lowercase()),
        modifiers,
        mode,
    );
    if action != BindingAction::Ignore {
        return action;
    }
    match key.to_latin(physical) {
        Some(latin) if !typed.eq_ignore_ascii_case(&latin.to_string()) => {
            bindings.get_action(
                InputKind::Char(latin.to_ascii_lowercase().to_string()),
                modifiers,
                mode,
            )
        },
        _ => BindingAction::Ignore,
    }
}

impl Widget<Event, Theme, iced::Renderer> for TerminalView<'_> {
    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fill,
            height: Length::Fill,
        }
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TerminalViewState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(TerminalViewState::new())
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &iced_core::layout::Limits,
    ) -> iced_core::layout::Node {
        let size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        iced::advanced::layout::Node::new(size)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: iced_core::Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn operation::Operation,
    ) {
        let state = tree.state.downcast_mut::<TerminalViewState>();
        let wid = self.term.widget_id();
        operation.focusable(Some(wid), layout.bounds(), state);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout,
        _cursor: Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<TerminalViewState>();
        let content = self.term.backend.renderable_content();
        let term_size = content.terminal_size;
        let cell_width = term_size.cell_width;
        let cell_height = term_size.cell_height;
        let font_size = self.term.font.size;
        let font_scale_factor = self.term.font.scale_factor;
        let layout_offset_x = layout.position().x;
        let layout_offset_y = layout.position().y;

        let geom = self.term.cache.draw(renderer, viewport.size(), |frame| {
            // Precompute constants used in the inner loop
            let display_offset = content.display_offset as f32;
            let cell_size = Size::new(cell_width, cell_height);
            let half_w = cell_width * 0.5;
            let half_h = cell_height * 0.5;
            // We use the background pallete color as a default
            // because the widget global background color must be the same
            let default_bg = self
                .term
                .theme
                .get_color(ansi::Color::Named(NamedColor::Background));

            let mut last_line: Option<i32> = None;
            let mut bg_batch_rect = BackgroundRect::default();
            // gf patch: matches and cells both come in order.
            let mut matches = content.matches.iter().peekable();
            let mut legible = Legible::default();

            for indexed in content.display_iter() {
                // Compute per-cell geometry cheaply
                let line = indexed.point.line.0;
                let col = indexed.point.column.0 as f32;

                // Resolve position point for this cell
                let x = layout_offset_x + (col * cell_width);
                let y = layout_offset_y
                    + (((line as f32) + display_offset) * cell_height);
                let cell_center_y = y + half_h;

                // Resolve colors for this cell
                let mut fg = self.term.theme.get_color(indexed.fg);
                let mut bg = self.term.theme.get_color(indexed.bg);

                // If the new line was detected,
                // need to flush pending background rect and init the new one
                if last_line != Some(line) {
                    if bg_batch_rect.can_flush() {
                        let line = last_line.unwrap_or(line);
                        frame.fill(
                            &bg_batch_rect.build(line),
                            bg_batch_rect.color,
                        );
                    }

                    last_line = Some(line);
                    bg_batch_rect = BackgroundRect::default()
                        .with_cell_height(cell_height)
                        .with_display_offset(display_offset)
                        .with_layout_offset_y(layout_offset_y);
                }

                // Handle dim, inverse, and selected text
                // `DIM_BOLD` is both bits: testing for it takes bold for faint.
                let faint = indexed.cell.flags.contains(cell::Flags::DIM);
                if faint {
                    fg = contrast::faint(fg, bg);
                }
                if indexed.cell.flags.contains(cell::Flags::INVERSE)
                    || content
                        .selectable_range
                        .is_some_and(|r| r.contains(indexed.point))
                {
                    std::mem::swap(&mut fg, &mut bg);
                }

                // gf patch: a find match; the current one is the selection.
                while matches
                    .next_if(|found| *found.end() < indexed.point)
                    .is_some()
                {}
                if let Some(found) =
                    matches.peek().filter(|found| found.contains(&indexed.point))
                {
                    let current = content.selectable_range.is_some_and(|r| {
                        r.start == *found.start() && r.end == *found.end()
                    });
                    let colors = &self.term.find_colors;
                    (bg, fg) = if current { colors.current } else { colors.matched };
                }

                if content.cursor == indexed.point
                    && content.terminal_mode.contains(TermMode::SHOW_CURSOR)
                {
                    std::mem::swap(&mut fg, &mut bg);
                }

                // gf patch: last, when both colors are the ones drawn.
                let fg = legible.text(indexed.cell.c, fg, bg, faint);

                // Batch draw backgrounds: skip default background (container already paints it)
                if bg != default_bg {
                    if bg_batch_rect.can_extend(bg, x) {
                        // Same color and contiguous: extend current run
                        bg_batch_rect.extend(cell_width);
                    } else {
                        // New colored run (or non-contiguous): flush previous run if any
                        if bg_batch_rect.can_flush() {
                            frame.fill(
                                &bg_batch_rect.build(line),
                                bg_batch_rect.color,
                            );
                        }

                        // Start a new run but do not draw yet; wait for potential extensions
                        bg_batch_rect = BackgroundRect::default()
                            .with_cell_height(cell_height)
                            .with_display_offset(display_offset)
                            .with_layout_offset_y(layout_offset_y)
                            .activate()
                            .with_color(bg)
                            .with_start_x(x)
                            .with_width(cell_width);
                    }
                } else if bg_batch_rect.can_flush() {
                    // Background returns to default, flush current background rect and init the new one
                    frame.fill(&bg_batch_rect.build(line), bg_batch_rect.color);

                    bg_batch_rect = BackgroundRect::default()
                        .with_cell_height(cell_height)
                        .with_display_offset(display_offset)
                        .with_layout_offset_y(layout_offset_y);
                }

                // Draw hovered hyperlink underline (rare; keep per-cell for correctness)
                if content.hovered_hyperlink.as_ref().is_some_and(|range| {
                    range.contains(&indexed.point)
                        && range.contains(&state.mouse_position_on_grid)
                }) || indexed.cell.flags.contains(cell::Flags::UNDERLINE)
                {
                    let underline_height = y + cell_size.height;
                    let underline = Path::line(
                        Point::new(x, underline_height),
                        Point::new(x + cell_size.width, underline_height),
                    );
                    frame.stroke(
                        &underline,
                        Stroke::default()
                            .with_width(font_size * 0.15)
                            .with_color(fg),
                    );
                }

                // Draw the base character and its combining marks as one glyph cluster.
                if let Some(content) = cell_text(indexed.cell) {
                    let font = cell_font(self.term.font.font_type, indexed.cell);
                    // A wide glyph is centred on both of its columns, or it
                    // spills half a column over the character before it.
                    let glyph_center_x =
                        x + half_w * glyph_columns(indexed.cell);
                    let text = Text {
                        content,
                        position: Point::new(glyph_center_x, cell_center_y),
                        font,
                        size: iced_core::Pixels(font_size),
                        color: fg,
                        align_x: Alignment::Center,
                        align_y: Vertical::Center,
                        shaping: Shaping::Advanced,
                        line_height: LineHeight::Relative(font_scale_factor),
                        ..Default::default()
                    };
                    frame.fill_text(text);
                }
            }

            // Flush any remaining background run at the end
            if bg_batch_rect.can_flush() {
                frame.fill(
                    &bg_batch_rect.build(last_line.unwrap_or(0)),
                    bg_batch_rect.color,
                );
            }

            // gf patch: say why cells kept for an image are empty.
            for piece in &content.missing_images {
                if piece.columns.len() < NO_IMAGE.len() {
                    continue;
                }
                let columns = (piece.columns.start + piece.columns.end) as f32;
                let lines = (piece.lines.start + piece.lines.end) as f32;
                let mut color = self
                    .term
                    .theme
                    .get_color(ansi::Color::Named(NamedColor::Foreground));
                color.a *= 0.7;
                frame.fill_text(Text {
                    content: NO_IMAGE.to_owned(),
                    position: Point::new(
                        layout_offset_x + columns * half_w,
                        layout_offset_y + (lines / 2.0 + display_offset) * cell_height,
                    ),
                    font: self.term.font.font_type,
                    size: iced_core::Pixels(font_size),
                    color,
                    align_x: Alignment::Center,
                    align_y: Vertical::Center,
                    ..Default::default()
                });
            }
        });

        use iced::advanced::graphics::geometry::Renderer as _;
        renderer.draw_geometry(geom);

        // gf patch: the images over the cells kept for them. A layer cuts
        // each to its cells: the software renderer ignores the clip that a
        // canvas or `draw_image` gives an image.
        use iced::advanced::image::Renderer as _;
        use iced::advanced::Renderer as _;
        let cell = Size::new(cell_width, cell_height);
        let origin = Vector::new(layout_offset_x, layout_offset_y);
        for image in &content.images {
            let (clip, bounds) =
                image_bounds(image, cell, content.display_offset as f32);
            let (clip, bounds) = (clip + origin, bounds + origin);
            renderer.with_layer(clip, |renderer| {
                renderer.draw_image((&image.handle).into(), bounds, clip);
            });
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced_core::Event,
        layout: iced_graphics::core::Layout<'_>,
        cursor: Cursor,
        _renderer: &iced::Renderer,
        clipboard: &mut dyn iced_graphics::core::Clipboard,
        shell: &mut iced_graphics::core::Shell<'_, Event>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<TerminalViewState>();
        self.handle_resize(state, layout, shell);

        let is_cursor_in_layout = self.is_cursor_in_layout(cursor, layout);
        self.handle_focus(event, state, is_cursor_in_layout);

        let commands = match event {
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.is_dragged =>
            {
                let mut commands = Vec::new();
                Self::handle_button_released(
                    state,
                    &self.term.backend.renderable_content().terminal_mode,
                    &self.term.bindings,
                    is_cursor_in_layout,
                    &mut commands,
                );
                commands
            },
            iced::Event::Window(iced::window::Event::Unfocused) => {
                state.is_dragged = false;
                Vec::new()
            },
            iced::Event::Mouse(mouse_event) if is_cursor_in_layout => self
                .handle_mouse_event(
                    state,
                    layout.position(),
                    cursor.position().unwrap(),
                    mouse_event,
                ),
            iced::Event::Keyboard(keyboard_event) => {
                if !state.is_focused() {
                    return;
                }

                let (command, used) = self
                    .handle_keyboard_event(state, clipboard, keyboard_event);
                if used {
                    shell.capture_event();
                }
                command.into_iter().collect()
            },
            _ => Vec::new(),
        };

        if !commands.is_empty() {
            shell.capture_event();
        }

        for cmd in commands {
            shell.publish(Event::BackendCall(self.term.id, cmd));
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: iced_core::Layout<'_>,
        cursor: iced_core::mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> iced_core::mouse::Interaction {
        let state = tree.state.downcast_ref::<TerminalViewState>();
        let mut cursor_mode = iced_core::mouse::Interaction::Idle;
        let terminal_mode =
            self.term.backend.renderable_content().terminal_mode;
        if self.is_cursor_in_layout(cursor, layout)
            && !terminal_mode.contains(TermMode::SGR_MOUSE)
        {
            cursor_mode = iced_core::mouse::Interaction::Text;
        }

        if self.is_cursor_hovered_hyperlink(state) {
            cursor_mode = iced_core::mouse::Interaction::Pointer;
        }

        cursor_mode
    }
}

impl<'a> From<TerminalView<'a>> for Element<'a, Event, Theme, iced::Renderer> {
    fn from(widget: TerminalView<'a>) -> Self {
        Self::new(widget)
    }
}

#[derive(Debug, Clone)]
struct TerminalViewState {
    focus: bool,
    is_dragged: bool,
    last_click: Option<mouse::Click>,
    scroll_lines: f32,
    keyboard_modifiers: Modifiers,
    size: Size<f32>,
    mouse_position_on_grid: TerminalGridPoint,
}

impl TerminalViewState {
    fn new() -> Self {
        Self {
            focus: false,
            is_dragged: false,
            last_click: None,
            scroll_lines: 0.0,
            keyboard_modifiers: Modifiers::empty(),
            size: Size::from([0.0, 0.0]),
            mouse_position_on_grid: TerminalGridPoint::default(),
        }
    }
}

impl Default for TerminalViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl operation::Focusable for TerminalViewState {
    fn is_focused(&self) -> bool {
        self.focus
    }

    fn focus(&mut self) {
        self.focus = true;
    }

    fn unfocus(&mut self) {
        self.focus = false;
    }
}

#[derive(Default)]
struct BackgroundRect {
    display_offset: f32,
    cell_height: f32,
    layout_offset_y: f32,
    is_active: bool,
    color: Color,
    start_x: f32,
    width: f32,
}

impl BackgroundRect {
    fn with_display_offset(mut self, value: f32) -> Self {
        self.display_offset = value;
        self
    }

    fn with_cell_height(mut self, value: f32) -> Self {
        self.cell_height = value;
        self
    }

    fn with_layout_offset_y(mut self, value: f32) -> Self {
        self.layout_offset_y = value;
        self
    }

    fn with_width(mut self, value: f32) -> Self {
        self.width = value;
        self
    }

    fn with_start_x(mut self, value: f32) -> Self {
        self.start_x = value;
        self
    }

    fn with_color(mut self, value: Color) -> Self {
        self.color = value;
        self
    }

    fn activate(mut self) -> Self {
        self.is_active = true;
        self
    }

    fn build(&self, line: i32) -> Path {
        let flush_y = self.layout_offset_y
            + ((line as f32 + self.display_offset) * self.cell_height);
        Path::rectangle(
            Point::new(self.start_x, flush_y),
            Size::new(self.width, self.cell_height),
        )
    }

    fn can_flush(&self) -> bool {
        self.is_active && self.width > 0.0
    }

    fn can_extend(&self, bg: Color, x: f32) -> bool {
        self.is_active
            && bg == self.color
            && (self.start_x + self.width - x).abs() < f32::EPSILON
    }

    fn extend(&mut self, value: f32) {
        self.width += value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_combining_marks_in_their_base_cell() {
        let mut cell = cell::Cell::default();
        assert_eq!(cell_text(&cell), None);
        cell.c = 'e';
        cell.push_zerowidth('\u{301}');
        assert_eq!(cell_text(&cell).as_deref(), Some("e\u{301}"));
    }

    #[test]
    fn wide_characters_span_two_columns() {
        let mut cell = cell::Cell::default();
        cell.c = 'a';
        assert_eq!(glyph_columns(&cell), 1.0);
        cell.c = '한';
        cell.flags.insert(cell::Flags::WIDE_CHAR);
        assert_eq!(glyph_columns(&cell), 2.0);
    }

    #[test]
    fn only_scripts_with_an_italic_are_slanted() {
        let mut cell = cell::Cell::default();
        cell.flags.insert(cell::Flags::BOLD_ITALIC);
        for (c, style) in [
            ('G', FontStyle::Italic),
            ('é', FontStyle::Italic),
            ('한', FontStyle::Normal),
            ('漢', FontStyle::Normal),
            ('か', FontStyle::Normal),
            ('→', FontStyle::Normal),
        ] {
            cell.c = c;
            let font = cell_font(iced::Font::MONOSPACE, &cell);
            assert_eq!(font.style, style, "{c}");
            assert_eq!(font.weight, FontWeight::Bold, "{c}");
        }
    }

    #[test]
    fn faint_text_is_not_bold() {
        let mut cell = cell::Cell::default();
        for (flags, weight) in [
            (cell::Flags::DIM, FontWeight::Normal),
            (cell::Flags::BOLD, FontWeight::Bold),
            (cell::Flags::DIM_BOLD, FontWeight::Bold),
        ] {
            cell.flags = flags;
            assert_eq!(cell_font(iced::Font::MONOSPACE, &cell).weight, weight);
        }
    }

    /// Against the system's fonts, as the app draws them.
    #[cfg(target_os = "macos")]
    #[test]
    fn italic_hangul_finds_a_glyph() {
        use iced_graphics::text::{cosmic_text, font_system, to_attributes};

        let mut cell = cell::Cell::default();
        cell.c = '한';
        for flags in [cell::Flags::ITALIC, cell::Flags::BOLD_ITALIC] {
            cell.flags = flags;
            let font = cell_font(iced::Font::MONOSPACE, &cell);
            let mut system = font_system().write().expect("the font system");
            let mut buffer = cosmic_text::Buffer::new(
                system.raw(),
                cosmic_text::Metrics::new(14.0, 18.0),
            );
            buffer.set_text(
                system.raw(),
                "한",
                &to_attributes(font),
                cosmic_text::Shaping::Advanced,
                None,
            );
            buffer.shape_until_scroll(system.raw(), false);
            let glyphs: Vec<u16> = buffer
                .layout_runs()
                .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id))
                .collect();
            // Glyph 0 is the empty box.
            assert!(!glyphs.is_empty() && !glyphs.contains(&0), "{glyphs:?}");
        }
    }

    mod character_binding_tests {
        use super::*;
        use iced_core::keyboard::key::{Code, Physical};

        fn action(typed: &str, code: Code, modifiers: Modifiers) -> BindingAction {
            character_binding(
                &BindingsLayout::default(),
                &Key::Character(typed.into()),
                Physical::Code(code),
                modifiers,
                TermMode::empty(),
            )
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn copy_and_paste_follow_the_key_with_a_korean_input_method() {
            assert_eq!(action("c", Code::KeyC, Modifiers::COMMAND), BindingAction::Copy);
            // Korean 2-set: C types ㅊ, V types ㅍ.
            assert_eq!(action("ㅊ", Code::KeyC, Modifiers::COMMAND), BindingAction::Copy);
            assert_eq!(action("ㅍ", Code::KeyV, Modifiers::COMMAND), BindingAction::Paste);
        }

        #[cfg(not(target_os = "macos"))]
        #[test]
        fn pc_clipboard_and_clear_use_shift_and_preserve_control_keys() {
            for (typed, code, plain, shifted) in [
                ("ㅊ", Code::KeyC, '', BindingAction::Copy),
                ("ㅍ", Code::KeyV, '', BindingAction::Paste),
                ("ㅏ", Code::KeyK, '', BindingAction::Clear),
            ] {
                assert_eq!(action(typed, code, Modifiers::CTRL), BindingAction::Char(plain));
                assert_eq!(action(typed, code, Modifiers::CTRL | Modifiers::SHIFT), shifted);
            }
        }

        #[test]
        fn control_keys_follow_the_key_with_a_korean_input_method() {
            assert_eq!(
                action("ㅊ", Code::KeyC, Modifiers::CTRL),
                action("c", Code::KeyC, Modifiers::CTRL),
            );
            assert_ne!(action("c", Code::KeyC, Modifiers::CTRL), BindingAction::Ignore);
        }

        #[test]
        fn plain_typing_has_no_binding() {
            assert_eq!(action("ㅊ", Code::KeyC, Modifiers::empty()), BindingAction::Ignore);
            assert_eq!(action("c", Code::KeyC, Modifiers::empty()), BindingAction::Ignore);
        }
    }

    mod meta_tests {
        use super::*;
        use iced_core::keyboard::key::{Code, Physical};

        fn meta(typed: &str, code: Code, modifiers: Modifiers) -> Option<Vec<u8>> {
            meta_bytes(&Key::Character(typed.into()), Physical::Code(code), modifiers)
        }

        #[test]
        fn option_sends_escape_and_the_key() {
            assert_eq!(meta("b", Code::KeyB, Modifiers::ALT), Some(b"\x1bb".to_vec()));
            assert_eq!(
                meta("b", Code::KeyB, Modifiers::ALT | Modifiers::SHIFT),
                Some(b"\x1bB".to_vec())
            );
            // The layout's own ⌥ character or a Korean letter: by key.
            assert_eq!(meta("∫", Code::KeyB, Modifiers::ALT), Some(b"\x1bb".to_vec()));
            assert_eq!(meta("ㅠ", Code::KeyB, Modifiers::ALT), Some(b"\x1bb".to_vec()));
            assert_eq!(meta(".", Code::Period, Modifiers::ALT), Some(b"\x1b.".to_vec()));
        }

        #[test]
        fn only_option_alone_is_meta() {
            assert_eq!(meta("b", Code::KeyB, Modifiers::empty()), None);
            assert_eq!(meta("b", Code::KeyB, Modifiers::ALT | Modifiers::CTRL), None);
            assert_eq!(meta("b", Code::KeyB, Modifiers::ALT | Modifiers::LOGO), None);
        }
    }

    mod handle_left_button_pressed_tests {
        use super::*;
        use alacritty_terminal::index::{Column, Line};

        #[test]
        fn handles_mouse_mode_with_left_click() {
            let mut state = TerminalViewState::new();
            let terminal_mode = TermMode::MOUSE_MODE;
            let layout_position = Point { x: 5.0, y: 5.0 };
            let cursor_position = Point { x: 100.0, y: 150.0 };
            let mut commands = Vec::new();
            let _modifiers = Modifiers::empty();

            TerminalView::handle_left_button_pressed(
                &mut state,
                &terminal_mode,
                cursor_position,
                layout_position,
                &mut commands,
            );

            assert_eq!(commands.len(), 1);
            assert!(matches!(
                commands[0],
                Command::MouseReport(
                    MouseButton::LeftButton,
                    _modifiers,
                    TerminalGridPoint {
                        line: Line(0),
                        column: Column(0),
                    },
                    true,
                )
            ));
            assert!(state.is_dragged);
        }

        #[test]
        fn starts_simple_selection_with_left_click() {
            let terminal_mode = TermMode::SGR_MOUSE;
            let cursor_position = Point { x: 200.0, y: 150.0 };
            let layout_position = Point { x: 50.0, y: 50.0 };

            let cases = vec![
                SelectionType::Simple,
                SelectionType::Semantic,
                SelectionType::Lines,
            ];

            for _selection_type in cases {
                let mut state = TerminalViewState::new();
                state.keyboard_modifiers = Modifiers::SHIFT;
                let mut commands = Vec::new();

                TerminalView::handle_left_button_pressed(
                    &mut state,
                    &terminal_mode,
                    cursor_position,
                    layout_position,
                    &mut commands,
                );

                assert_eq!(commands.len(), 1);
                assert!(matches!(
                    commands[0],
                    Command::SelectStart(_selection_type, (150.0, 100.0))
                ),);
                assert!(state.is_dragged);
            }
        }
    }

    mod handle_pointer_event_tests {
        use alacritty_terminal::index::{Column, Line};

        use super::*;

        fn pointer(
            state: &mut TerminalViewState,
            content: &RenderableContent,
            event: iced::mouse::Event,
            at: Point,
        ) -> Vec<Command> {
            TerminalView::handle_pointer_event(
                state,
                content,
                Point::ORIGIN,
                at,
                &event,
            )
        }

        /// A click that focuses the terminal is reported where it lands,
        /// not where the pointer last was while the terminal had focus:
        /// a program taking the mouse would see a drag between the two and
        /// copy the text it selected over the clipboard.
        #[test]
        fn the_focusing_click_is_reported_where_it_lands() {
            let mut content = RenderableContent::default();
            content.terminal_mode = TermMode::MOUSE_MODE | TermMode::MOUSE_DRAG;
            let mut state = TerminalViewState::new();
            state.focus();
            let near = Point::new(2.0, 2.0);
            pointer(&mut state, &content, mouse::Event::CursorMoved { position: near }, near);

            // Focus moves elsewhere in gf; the pointer crosses the terminal.
            state.unfocus();
            let there = Point::new(30.0, 5.0);
            let moved =
                pointer(&mut state, &content, mouse::Event::CursorMoved { position: there }, there);
            assert!(moved.is_empty(), "an unfocused terminal reports nothing");

            // The click focuses it (`handle_focus` runs first).
            state.focus();
            let pressed = pointer(
                &mut state,
                &content,
                mouse::Event::ButtonPressed(mouse::Button::Left),
                there,
            );
            let at = TerminalGridPoint {
                line: Line(5),
                column: Column(30),
            };
            assert!(
                matches!(
                    pressed.as_slice(),
                    [Command::MouseReport(MouseButton::LeftButton, _, point, true)] if *point == at
                ),
                "{pressed:?}"
            );
        }
    }

    mod handle_cursor_moved_tests {
        use alacritty_terminal::index::{Column, Line};

        use super::*;

        #[test]
        fn updates_mouse_position_on_grid() {
            let mut state = TerminalViewState::new();
            let terminal_content = RenderableContent::default();
            let mut commands = Vec::new();
            let cases = vec![
                (
                    Point { x: 0.0, y: 0.0 },
                    Point { x: 1.0, y: 1.0 },
                    TerminalGridPoint {
                        line: Line(1),
                        column: Column(1),
                    },
                ),
                (
                    Point { x: 0.0, y: 0.0 },
                    Point { x: 2.0, y: 2.0 },
                    TerminalGridPoint {
                        line: Line(2),
                        column: Column(2),
                    },
                ),
                (
                    Point { x: 0.0, y: 0.0 },
                    Point { x: 30.0, y: 2.0 },
                    TerminalGridPoint {
                        line: Line(2),
                        column: Column(30),
                    },
                ),
                (
                    Point { x: 10.0, y: 0.0 },
                    Point { x: 30.0, y: 2.0 },
                    TerminalGridPoint {
                        line: Line(2),
                        column: Column(20),
                    },
                ),
                (
                    Point { x: 10.0, y: 10.0 },
                    Point { x: 30.0, y: 2.0 },
                    TerminalGridPoint {
                        line: Line(0),
                        column: Column(20),
                    },
                ),
            ];

            for (layout_position, cursor_position, expected) in cases {
                TerminalView::handle_cursor_moved(
                    &mut state,
                    &terminal_content,
                    &cursor_position,
                    layout_position,
                    &mut commands,
                );

                assert_eq!(state.mouse_position_on_grid, expected);
            }
        }

        #[test]
        fn generates_drag_update_command_when_dragged() {
            let mut state = TerminalViewState::new();
            state.is_dragged = true; // Simulate an ongoing drag operation
            let terminal_content = RenderableContent::default();
            let layout_position = Point { x: 5.0, y: 5.0 };
            let cursor_position = Point { x: 100.0, y: 150.0 };
            let mut commands = Vec::new();

            TerminalView::handle_cursor_moved(
                &mut state,
                &terminal_content,
                &cursor_position,
                layout_position,
                &mut commands,
            );

            assert_eq!(commands.len(), 1);
            assert!(matches!(
                commands[0],
                Command::SelectUpdate((95.0, 145.0))
            ));
        }

        /// A drag goes to a program that asked for drags only (1002), and
        /// with clicks only (1000) it neither goes there nor drags out a
        /// selection of the terminal's own.
        #[test]
        fn a_drag_follows_the_mouse_mode_the_program_asked_for() {
            let drag = |mode| {
                let mut state = TerminalViewState::new();
                state.is_dragged = true;
                let mut content = RenderableContent::default();
                content.terminal_mode = mode;
                let mut commands = Vec::new();
                TerminalView::handle_cursor_moved(
                    &mut state,
                    &content,
                    &Point::new(3.0, 4.0),
                    Point::ORIGIN,
                    &mut commands,
                );
                commands
            };
            assert!(matches!(
                drag(TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG).as_slice(),
                [Command::MouseReport(MouseButton::LeftMove, _, _, true)]
            ));
            assert!(drag(TermMode::MOUSE_REPORT_CLICK).is_empty());
            assert!(matches!(
                drag(TermMode::empty()).as_slice(),
                [Command::SelectUpdate(_)]
            ));
        }

        #[test]
        fn generates_drag_update_command_when_dragged_in_mouse_motion_mode() {
            let mut state = TerminalViewState::new();
            state.is_dragged = true; // Simulate an ongoing drag operation
            let mut terminal_content = RenderableContent::default();
            terminal_content.terminal_mode = TermMode::MOUSE_MOTION;
            let layout_position = Point { x: 5.0, y: 5.0 };
            let cursor_position = Point { x: 100.0, y: 150.0 };
            let mut commands = Vec::new();
            let _modifiers = Modifiers::empty();

            TerminalView::handle_cursor_moved(
                &mut state,
                &terminal_content,
                &cursor_position,
                layout_position,
                &mut commands,
            );

            assert_eq!(commands.len(), 1);
            assert!(matches!(
                commands[0],
                Command::MouseReport(
                    MouseButton::LeftMove,
                    _modifiers,
                    TerminalGridPoint {
                        line: Line(49),
                        column: Column(79),
                    },
                    true,
                )
            ));
        }

        #[test]
        fn generates_drag_update_command_when_dragged_in_srg_mode_with_key_mods(
        ) {
            let mut state = TerminalViewState::new();
            state.keyboard_modifiers = Modifiers::SHIFT;
            state.is_dragged = true; // Simulate an ongoing drag operation
            let mut terminal_content = RenderableContent::default();
            terminal_content.terminal_mode = TermMode::SGR_MOUSE;
            let layout_position = Point { x: 5.0, y: 5.0 };
            let cursor_position = Point { x: 100.0, y: 150.0 };
            let mut commands = Vec::new();

            TerminalView::handle_cursor_moved(
                &mut state,
                &terminal_content,
                &cursor_position,
                layout_position,
                &mut commands,
            );

            assert_eq!(commands.len(), 1);
            assert!(matches!(
                commands[0],
                Command::SelectUpdate((95.0, 145.0))
            ));
        }

        #[test]
        fn generates_drag_update_and_link_open() {
            let mut state = TerminalViewState::new();
            state.keyboard_modifiers = Modifiers::COMMAND;
            state.is_dragged = true; // Simulate an ongoing drag operation
            let mut terminal_content = RenderableContent::default();
            terminal_content.terminal_mode = TermMode::SGR_MOUSE;
            let layout_position = Point { x: 5.0, y: 5.0 };
            let cursor_position = Point { x: 100.0, y: 150.0 };
            let mut commands = Vec::new();

            TerminalView::handle_cursor_moved(
                &mut state,
                &terminal_content,
                &cursor_position,
                layout_position,
                &mut commands,
            );

            assert_eq!(commands.len(), 2);
            assert!(matches!(
                commands[0],
                Command::SelectUpdate((95.0, 145.0))
            ));
            assert!(matches!(
                commands[1],
                Command::ProcessLink(
                    LinkAction::Hover,
                    TerminalGridPoint {
                        line: Line(49),
                        column: Column(79),
                    },
                )
            ));
        }
    }

    mod handle_button_released_tests {
        use super::*;
        use alacritty_terminal::index::{Column, Line};

        #[test]
        fn releasing_outside_ends_drag_without_opening_a_link() {
            let mut state = TerminalViewState::new();
            state.is_dragged = true;
            state.keyboard_modifiers = Modifiers::COMMAND;
            let mut commands = Vec::new();
            TerminalView::handle_button_released(
                &mut state, &TermMode::MOUSE_MODE, &BindingsLayout::new(), false, &mut commands,
            );
            assert!(!state.is_dragged);
            assert!(matches!(commands.as_slice(), [Command::MouseReport(_, _, _, false)]));
        }

        #[test]
        fn mouse_mode_activated() {
            let mut state = TerminalViewState::new();
            let terminal_mode = TermMode::MOUSE_MODE;
            let bindings = BindingsLayout::new();
            let mut commands = Vec::new();
            let _modifiers = Modifiers::empty();

            TerminalView::handle_button_released(
                &mut state,
                &terminal_mode,
                &bindings,
                true,
                &mut commands,
            );

            assert_eq!(commands.len(), 1);
            assert!(matches!(
                commands[0],
                Command::MouseReport(
                    MouseButton::LeftButton,
                    _modifiers,
                    TerminalGridPoint {
                        line: Line(0),
                        column: Column(0)
                    },
                    false
                )
            ));
        }

        #[test]
        fn link_open_on_button_release() {
            let mut state = TerminalViewState::new();
            state.keyboard_modifiers = Modifiers::COMMAND;
            let terminal_mode = TermMode::MOUSE_MODE;
            let bindings = BindingsLayout::new();
            let mut commands = Vec::new();
            let _modifiers = Modifiers::empty();

            TerminalView::handle_button_released(
                &mut state,
                &terminal_mode,
                &bindings,
                true,
                &mut commands,
            );

            assert_eq!(commands.len(), 2);
            assert!(matches!(
                commands[0],
                Command::MouseReport(
                    MouseButton::LeftButton,
                    _modifiers,
                    TerminalGridPoint {
                        line: Line(0),
                        column: Column(0)
                    },
                    false
                )
            ));
            assert!(matches!(
                commands[1],
                Command::ProcessLink(
                    LinkAction::Open,
                    TerminalGridPoint {
                        line: Line(0),
                        column: Column(0)
                    }
                ),
            ));
        }

        #[test]
        fn link_open_on_button_release_in_non_mouse_mode() {
            let mut state = TerminalViewState::new();
            state.keyboard_modifiers = Modifiers::COMMAND;
            state.mouse_position_on_grid = TerminalGridPoint {
                line: Line(4),
                column: Column(10),
            };
            let terminal_mode = TermMode::empty(); // Assume SGR_MOUSE mode doesn't affect link opening
            let bindings = BindingsLayout::new();
            let mut commands = Vec::new();

            TerminalView::handle_button_released(
                &mut state,
                &terminal_mode,
                &bindings,
                true,
                &mut commands,
            );

            assert_eq!(commands.len(), 1);
            assert!(matches!(
                commands[0],
                Command::ProcessLink(
                    LinkAction::Open,
                    TerminalGridPoint {
                        line: Line(4),
                        column: Column(10)
                    }
                ),
            ));
        }
    }

    mod wheel_tests {
        use super::*;

        #[test]
        fn pixel_and_line_events_move_in_the_same_direction() {
            for direction in [-1.0, 1.0] {
                let mut state = TerminalViewState::new();
                for delta in [
                    ScrollDelta::Pixels { x: 0.0, y: 10.0 * direction },
                    ScrollDelta::Lines { x: 0.0, y: 0.5 * direction },
                ] {
                    let lines = TerminalView::wheel_lines(&mut state, delta, 20.0);
                    match delta {
                        ScrollDelta::Pixels { .. } => assert_eq!(lines, 0),
                        _ => assert_eq!(lines, direction as i32),
                    }
                }
            }
        }
    }
}
