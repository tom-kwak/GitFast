//! Keeps a row's leading columns (line numbers, markers, blame) in place
//! while its list scrolls sideways.
//!
//! The row is laid out and drawn as usual. When the list has scrolled
//! right, the row's first `width` pixels are drawn again over the left
//! edge of the viewport, on an opaque fill, and the pointer over that
//! strip reaches the row as if it pointed at those columns. The
//! scrollable hands every child the visible rectangle in content
//! coordinates, which tells how far it has scrolled.
//!
//! - A list too narrow to spare the columns lets them scroll away
//!   ([`pinned_width`]), so the code stays reachable.
//! - A drag (a held button) that runs into the strip stops at the first
//!   code column on screen instead of jumping to the hidden line start.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

/// Pins the first `width` pixels of `row` to the viewport's left edge,
/// drawn over `fill` (the list's background).
pub fn pin<'a, M: 'a>(row: impl Into<Element<'a, M>>, width: f32, fill: Color) -> Element<'a, M> {
    Element::new(Pin {
        row: row.into(),
        width,
        fill,
    })
}

/// The width the leading columns keep in a viewport `viewport` wide:
/// all of it while they take at most half, otherwise none (they scroll
/// with the code).
pub fn pinned_width(width: f32, viewport: f32) -> f32 {
    if width <= viewport / 2.0 { width } else { 0.0 }
}

struct Pin<'a, M> {
    row: Element<'a, M>,
    width: f32,
    fill: Color,
}

#[derive(Default)]
struct State {
    /// A mouse button is down (a drag may be running).
    held: bool,
    /// How far the pointer was last moved right-to-left for the row, so
    /// overlays placed at it (tooltips) come back under the real pointer.
    moved: f32,
}

/// How far the row's start lies left of the viewport, while the columns
/// are pinned.
fn scrolled(bounds: Rectangle, viewport: &Rectangle, width: f32) -> f32 {
    if pinned_width(width, viewport.width) > 0.0 {
        (viewport.x - bounds.x).max(0.0)
    } else {
        0.0
    }
}

/// The strip the pinned columns cover, in the row's coordinates.
fn strip(bounds: Rectangle, shift: f32, width: f32) -> Rectangle {
    Rectangle {
        x: bounds.x + shift,
        width: width.min(bounds.width - shift).max(0.0),
        ..bounds
    }
}

/// The point the row should see for `at` over the strip: the pinned
/// column under it, or while `held` the first code column on screen.
fn pointed(strip: Rectangle, shift: f32, at: Point, held: bool) -> Point {
    if held {
        Point::new(strip.x + strip.width, at.y)
    } else {
        Point::new(at.x - shift, at.y)
    }
}

impl<M> Pin<'_, M> {
    /// The pointer as the row sees it (see [`pointed`]).
    fn cursor(
        &self,
        bounds: Rectangle,
        viewport: &Rectangle,
        cursor: mouse::Cursor,
        held: bool,
    ) -> mouse::Cursor {
        let shift = scrolled(bounds, viewport, self.width);
        let strip = strip(bounds, shift, self.width);
        match cursor.position_over(strip) {
            Some(at) if shift > 0.0 => mouse::Cursor::Available(pointed(strip, shift, at, held)),
            _ => cursor,
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for Pin<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.row)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.row));
    }

    fn size(&self) -> Size<Length> {
        self.row.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.row
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.row
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let pointer = self.cursor(layout.bounds(), viewport, cursor, state.held);
        state.moved = match (cursor.position(), pointer.position()) {
            (Some(real), Some(seen)) => real.x - seen.x,
            _ => 0.0,
        };
        // After the event is seen: a press on the strip picks the pinned
        // column; only the moves that follow are a drag.
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_)) => state.held = true,
            Event::Mouse(mouse::Event::ButtonReleased(_) | mouse::Event::CursorLeft) => {
                state.held = false;
            }
            _ => {}
        }
        let cursor = pointer;
        self.row.as_widget_mut().update(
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
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let held = tree.state.downcast_ref::<State>().held;
        let cursor = self.cursor(layout.bounds(), viewport, cursor, held);
        self.row.as_widget().mouse_interaction(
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
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let row = self.row.as_widget();
        let bounds = layout.bounds();
        let held = tree.state.downcast_ref::<State>().held;
        let pinned = self.cursor(bounds, viewport, cursor, held);
        row.draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            pinned,
            viewport,
        );
        let shift = scrolled(bounds, viewport, self.width);
        if shift <= 0.0 {
            return;
        }
        let Some(clip) = strip(bounds, shift, self.width).intersection(viewport) else {
            return;
        };
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: clip,
                    ..renderer::Quad::default()
                },
                self.fill,
            );
            let offset = Vector::new(shift, 0.0);
            renderer.with_translation(offset, |renderer| {
                row.draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout,
                    pinned,
                    &Rectangle {
                        x: clip.x - shift,
                        ..clip
                    },
                );
            });
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        // Overlays placed at the pointer (tooltips) took the moved one.
        let moved = tree.state.downcast_ref::<State>().moved;
        self.row.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation + Vector::new(moved, 0.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, width: f32) -> Rectangle {
        Rectangle {
            x,
            y: 0.0,
            width,
            height: 20.0,
        }
    }

    #[test]
    fn the_strip_follows_the_viewport_once_the_row_scrolls_left() {
        let row = rect(10.0, 1000.0);
        assert_eq!(scrolled(row, &rect(10.0, 300.0), 50.0), 0.0);
        assert_eq!(scrolled(row, &rect(130.0, 300.0), 50.0), 120.0);
        assert_eq!(strip(row, 120.0, 50.0), rect(130.0, 50.0));
        assert_eq!(strip(row, 980.0, 50.0).width, 20.0, "never past the row");
    }

    #[test]
    fn columns_wider_than_half_the_viewport_scroll_with_the_code() {
        assert_eq!(pinned_width(150.0, 300.0), 150.0);
        assert_eq!(pinned_width(151.0, 300.0), 0.0);
        let row = rect(10.0, 1000.0);
        assert_eq!(scrolled(row, &rect(130.0, 300.0), 200.0), 0.0);
    }

    #[test]
    fn a_drag_into_the_strip_stops_at_the_first_code_column_on_screen() {
        let strip = rect(130.0, 50.0);
        let at = Point::new(140.0, 5.0);
        assert_eq!(pointed(strip, 120.0, at, false), Point::new(20.0, 5.0));
        assert_eq!(pointed(strip, 120.0, at, true), Point::new(180.0, 5.0));
    }
}
