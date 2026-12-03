//! Something that can be picked up and dropped elsewhere: a branch in the
//! refs panel, a commit in the history.
//!
//! A press that moves a few pixels starts a drag and reports `on_start`;
//! the app then follows the mouse itself (see `App::subscription`) and
//! decides what a release over a drop target means. A press that does not
//! move stays a click for the content (its button gets it as usual). While
//! dragging, the content sees no mouse events, so the release that ends
//! the drag does not click it.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, keyboard, window};

/// How far (pixels) a press moves before it becomes a drag.
const THRESHOLD: f32 = 6.0;

pub struct Drag<'a, M> {
    content: Element<'a, M>,
    on_start: M,
}

impl<M> std::fmt::Debug for Drag<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drag").finish_non_exhaustive()
    }
}

/// `content` that starts a drag (`on_start`) when pressed and moved.
pub fn drag<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>, on_start: M) -> Drag<'a, M> {
    Drag {
        content: content.into(),
        on_start,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    /// Pressed at this point, not moved far enough yet.
    Pressed(Point),
    Dragging,
}

/// Whether the cursor went far enough from the press to be a drag.
fn moved_far(from: Point, to: Point) -> bool {
    (to.x - from.x).hypot(to.y - from.y) >= THRESHOLD
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for Drag<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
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
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = *tree.state.downcast_ref::<State>();
        let mut next = state;
        // The content sees the event as usual unless a drag is on.
        let mut forward = Some(cursor);
        match (state, event) {
            (
                State::Idle | State::Pressed(_),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ) => {
                next = cursor
                    .position_over(layout.bounds())
                    .map_or(State::Idle, State::Pressed);
            }
            // Scrollables translate the cursor into content coordinates,
            // while CursorMoved's position is still in window coordinates.
            (State::Pressed(from), Event::Mouse(mouse::Event::CursorMoved { .. }))
                if cursor
                    .land()
                    .position()
                    .is_some_and(|to| moved_far(from, to)) =>
            {
                next = State::Dragging;
                shell.publish(self.on_start.clone());
                // Let go of the hover and press the content had.
                forward = Some(mouse::Cursor::Unavailable);
            }
            (
                State::Pressed(_),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) => {
                next = State::Idle;
            }
            (State::Dragging, Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))) => {
                next = State::Idle;
                // The button pressed when the drag began resets unclicked.
                forward = Some(mouse::Cursor::Unavailable);
            }
            (
                State::Pressed(_) | State::Dragging,
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                })
                | Event::Window(window::Event::Unfocused)
                | Event::Mouse(mouse::Event::CursorLeft),
            ) => {
                next = State::Idle;
                forward = Some(mouse::Cursor::Unavailable);
            }
            (State::Dragging, Event::Mouse(_)) => forward = None,
            _ => {}
        }
        *tree.state.downcast_mut::<State>() = next;
        if next != state {
            shell.request_redraw();
        }
        let Some(cursor) = forward else {
            return;
        };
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

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if *tree.state.downcast_ref::<State>() == State::Dragging {
            return mouse::Interaction::Grabbing;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        // No hover look on the row being dragged.
        let cursor = if *tree.state.downcast_ref::<State>() == State::Dragging {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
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

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        // No tooltip over the row while it is dragged.
        if *tree.state.downcast_ref::<State>() == State::Dragging {
            return None;
        }
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: Clone + 'a> From<Drag<'a, M>> for Element<'a, M> {
    fn from(drag: Drag<'a, M>) -> Self {
        Element::new(drag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_starts_only_past_the_threshold() {
        let at = Point::new(10.0, 10.0);
        assert!(!moved_far(at, Point::new(13.0, 13.0)));
        assert!(moved_far(at, Point::new(10.0, 16.0)));
        assert!(moved_far(at, Point::new(4.0, 10.0)));
    }
}
