//! Bridges iced IME events to the PTY and reserves the panel's keys
//! (F12 / ⌘T on macOS, ⇧F12, ⌘⇧T, ⌘⇧↑↓) and the find bar's for gf.

use iced::advanced::widget::{Operation, Tree, operation::Focusable, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, input_method, layout, mouse, renderer};
use iced::{Element, Event, Length, Rectangle, Size, keyboard, window};
use iced_term::{BackendCommand, Event as TermEvent, Terminal, TerminalView};

/// `finding`: the find bar is open over the shell.
pub(super) fn view(term: &Terminal, interactive: bool, finding: bool) -> Element<'_, TermEvent> {
    Element::new(Input {
        content: TerminalView::show(term),
        id: term.id,
        cursor: term.cursor_cell(),
        text_size: iced::Pixels(term.font_size()),
        interactive,
        finding,
    })
}

/// Where the input method draws composing text: the shell cursor's cell,
/// kept inside the terminal so a cursor scrolled out of view does not send
/// the candidate window off the panel.
fn ime_cursor(bounds: Rectangle, cell: Rectangle) -> Rectangle {
    let x = (bounds.x + cell.x).clamp(
        bounds.x,
        (bounds.x + bounds.width - cell.width).max(bounds.x),
    );
    let y = (bounds.y + cell.y).clamp(
        bounds.y,
        (bounds.y + bounds.height - cell.height).max(bounds.y),
    );
    Rectangle::new(iced::Point::new(x, y), cell.size())
}

struct Input<'a> {
    content: Element<'a, TermEvent>,
    id: u64,
    /// The shell cursor's cell, relative to the terminal's top-left.
    cursor: Rectangle,
    /// Composing text is drawn by iced; without this it uses the default
    /// size and jumps when it lands in the grid.
    text_size: iced::Pixels,
    interactive: bool,
    finding: bool,
}

#[derive(Default)]
struct Composition {
    preedit: Option<input_method::Preedit>,
}

#[derive(Default)]
struct Focus(bool);

impl Operation for Focus {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }
    fn focusable(&mut self, _: Option<&iced::widget::Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

impl Widget<TermEvent, iced::Theme, iced::Renderer> for Input<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Composition>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Composition::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        op: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, op);
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, TermEvent>,
        viewport: &Rectangle,
    ) {
        if !self.interactive {
            return;
        }
        // gf owns the panel's keys; ⌘T must not type a `t` into the shell.
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            ..
        }) = event
            && (crate::platform::keys::terminal_key(key, *modifiers, *physical_key).is_some()
                || crate::platform::keys::find_keeps(key, *modifiers, *physical_key, self.finding))
        {
            return;
        }
        if matches!(
            event,
            Event::InputMethod(_) | Event::Window(window::Event::RedrawRequested(_))
        ) {
            let mut focus = Focus::default();
            self.operate(tree, layout, renderer, &mut focus);
            let state = tree.state.downcast_mut::<Composition>();
            if !focus.0 {
                state.preedit = None;
            } else {
                match event {
                    Event::InputMethod(input_method::Event::Commit(text)) => {
                        state.preedit = None;
                        shell.publish(TermEvent::BackendCall(
                            self.id,
                            BackendCommand::Write(text.as_bytes().to_vec()),
                        ));
                        shell.capture_event();
                    }
                    Event::InputMethod(input_method::Event::Preedit(text, range)) => {
                        state.preedit = Some(input_method::Preedit {
                            content: text.clone(),
                            selection: range.clone(),
                            text_size: Some(self.text_size),
                        });
                        shell.request_redraw();
                    }
                    Event::InputMethod(input_method::Event::Opened) => {
                        state.preedit = Some(input_method::Preedit::new());
                    }
                    Event::InputMethod(input_method::Event::Closed) => state.preedit = None,
                    Event::Window(_) => {
                        shell.request_input_method(&input_method::InputMethod::Enabled {
                            cursor: ime_cursor(layout.bounds(), self.cursor),
                            purpose: input_method::Purpose::Normal,
                            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
                        });
                    }
                    _ => {}
                }
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Point, Size};

    #[test]
    fn composing_text_sits_on_the_shell_cursor_inside_the_panel() {
        let bounds = Rectangle::new(Point::new(100.0, 400.0), Size::new(800.0, 200.0));
        let cell = |x, y| Rectangle::new(Point::new(x, y), Size::new(8.0, 16.0));
        assert_eq!(
            ime_cursor(bounds, cell(24.0, 32.0)),
            cell(124.0, 432.0),
            "column 3, line 2"
        );
        // History scrolled so far that the cursor is below the panel.
        assert_eq!(ime_cursor(bounds, cell(24.0, 900.0)), cell(124.0, 584.0));
    }
}
