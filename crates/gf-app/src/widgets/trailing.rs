//! A list row with a button at the right edge of the list.
//!
//! - The button stays at the viewport's right edge while the list scrolls
//!   sideways, drawn over a name that runs under it.
//! - It shows always, or only while the pointer is on the row. That is
//!   decided here when drawing: hovering sends no message, so moving over
//!   the list does not rebuild the view.
//! - The pointer over it belongs to it alone: the row neither gets the
//!   press nor shows its tooltip, but keeps its hover color.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Border, Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use super::virtual_list::SCROLLBAR;
use crate::theme::{Tokens, style};

/// How [`trailing`] draws the button.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    /// Shown without the pointer on the row.
    pub always: bool,
    /// The row's color under the pointer.
    pub hover: Color,
    /// The row's color otherwise (the list's, or a selected row's).
    pub fill: Color,
    pub selected: bool,
    pub border: Border,
    /// How far below the row's top the middle of the button is; `None`: in
    /// the row's own middle.
    pub middle: Option<f32>,
}

/// `row` with `end` at its right. `lit`: the same button as drawn under
/// the pointer (it must be built alike, only its colors differ).
pub fn trailing<'a, M: 'a>(
    row: impl Into<Element<'a, M>>,
    end: impl Into<Element<'a, M>>,
    lit: impl Into<Element<'a, M>>,
    look: Look,
) -> Element<'a, M> {
    Element::new(Trailing {
        row: row.into(),
        end: end.into(),
        lit: lit.into(),
        look,
    })
}

/// A row of a floating list with its `×`: part of the row, and only where
/// the pointer or the keys are, since a column of them reads as a second
/// list. The row leaves [`close_room`] at its right.
pub fn closable<'a, M: Clone + 'a>(
    t: &'a Tokens,
    row: impl Into<Element<'a, M>>,
    selected: bool,
    hint: &str,
    on_close: M,
) -> Element<'a, M> {
    let close = |color| super::icon_button(t, "×", color, hint, on_close.clone());
    let (fill, hover) = style::floating_row_colors(t, selected);
    let look = Look {
        always: selected,
        hover,
        fill,
        selected,
        border: style::control_border(t, Color::TRANSPARENT, 0.0),
        middle: None,
    };
    trailing(row, close(t.dim), close(t.fg), look)
}

/// The room of the `×` in a [`closable`] row.
pub fn close_room<'a, M: 'a>(t: &Tokens) -> Element<'a, M> {
    let width = t.glyph_width() + t.gap(8.0);
    iced::widget::space().width(Length::Fixed(width)).into()
}

struct Trailing<'a, M> {
    row: Element<'a, M>,
    end: Element<'a, M>,
    lit: Element<'a, M>,
    look: Look,
}

/// Where the pointer is, as last seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Over {
    #[default]
    Outside,
    Row,
    End,
}

#[derive(Default)]
struct State {
    /// The button's own layout: its place depends on how far the list has
    /// scrolled, which only the viewport tells.
    end: layout::Node,
    over: Over,
}

/// How far from the row's left the button starts: at the row's own end, or
/// clear of the scrollbar when the row is wider than what is on screen. (A
/// row that fits already leaves the scrollbar's room.)
fn offset(row: Rectangle, viewport: &Rectangle, width: f32) -> f32 {
    let mut right = row.x + row.width;
    if row.width > viewport.width + 0.5 {
        right = right.min(viewport.x + viewport.width - SCROLLBAR);
    }
    (right - width - row.x).max(0.0)
}

fn end_layout<'n>(
    node: &'n layout::Node,
    row: Rectangle,
    viewport: &Rectangle,
    middle: Option<f32>,
) -> Layout<'n> {
    let size = node.size();
    let down = middle.unwrap_or(row.height / 2.0) - size.height / 2.0;
    Layout::with_offset(
        Vector::new(row.x + offset(row, viewport, size.width), row.y + down),
        node,
    )
}

fn over(row: Rectangle, end: Rectangle, cursor: mouse::Cursor) -> Over {
    if cursor.is_over(end) {
        Over::End
    } else if cursor.is_over(row) {
        Over::Row
    } else {
        Over::Outside
    }
}

impl<M> Widget<M, Theme, Renderer> for Trailing<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.row), Tree::new(&self.end)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[self.row.as_widget(), self.end.as_widget()]);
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
        let row = self
            .row
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let free = layout::Limits::new(Size::ZERO, row.size());
        tree.state.downcast_mut::<State>().end =
            self.end
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &free);
        row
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        // No viewport here: where it is while nothing has scrolled.
        let end = end_layout(&state.end, bounds, &Rectangle::INFINITE, self.look.middle);
        self.end
            .as_widget_mut()
            .operate(&mut tree.children[1], end, renderer, operation);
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let end = end_layout(&state.end, bounds, viewport, self.look.middle);
        let now = over(bounds, end.bounds(), cursor);
        self.end.as_widget_mut().update(
            &mut tree.children[1],
            event,
            end,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if state.over != now {
            state.over = now;
            shell.request_redraw();
        }
        let cursor = match now {
            Over::End => mouse::Cursor::Unavailable,
            Over::Row | Over::Outside => cursor,
        };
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
        let state = tree.state.downcast_ref::<State>();
        let end = end_layout(&state.end, layout.bounds(), viewport, self.look.middle);
        let (child, content, layout) = if cursor.is_over(end.bounds()) {
            (1, &self.end, end)
        } else {
            (0, &self.row, layout)
        };
        content.as_widget().mouse_interaction(
            &tree.children[child],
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        let end = end_layout(&state.end, bounds, viewport, self.look.middle);
        let now = over(bounds, end.bounds(), cursor);
        let fill = if now == Over::Outside || self.look.selected {
            self.look.fill
        } else {
            self.look.hover
        };
        // The row does not see the pointer on the button.
        if now == Over::End && !self.look.selected {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: self.look.border,
                    ..renderer::Quad::default()
                },
                fill,
            );
        }
        let row_cursor = match now {
            Over::End => mouse::Cursor::Unavailable,
            Over::Row | Over::Outside => cursor,
        };
        self.row.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            row_cursor,
            viewport,
        );
        if now == Over::Outside && !self.look.always {
            return;
        }
        // Everything right of where the button starts, when the row runs on
        // under it.
        // Half a pixel is rounding: covering then would square the row's
        // round corners.
        let runs_on = end.bounds().x + end.bounds().width + 0.5 < bounds.x + bounds.width;
        let cover = Rectangle {
            x: end.bounds().x,
            width: bounds.x + bounds.width - end.bounds().x,
            ..bounds
        };
        let Some(clip) = cover.intersection(viewport) else {
            return;
        };
        let button = if now == Over::End {
            &self.lit
        } else {
            &self.end
        };
        renderer.with_layer(clip, |renderer| {
            if runs_on {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: clip,
                        ..renderer::Quad::default()
                    },
                    fill,
                );
            }
            button.as_widget().draw(
                &tree.children[1],
                renderer,
                theme,
                style,
                end,
                cursor,
                viewport,
            );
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
        let state = tree.state.downcast_ref::<State>();
        let end = end_layout(&state.end, layout.bounds(), viewport, self.look.middle);
        let mut children = tree.children.iter_mut();
        let row = self.row.as_widget_mut().overlay(
            children.next()?,
            layout,
            renderer,
            viewport,
            translation,
        );
        let end = self.end.as_widget_mut().overlay(
            children.next()?,
            end,
            renderer,
            viewport,
            translation,
        );
        let all: Vec<_> = row.into_iter().chain(end).collect();
        (!all.is_empty()).then(|| overlay::Group::with_children(all).overlay())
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
    fn the_button_stays_at_the_right_edge_on_screen() {
        // The row fits: at its own right end, clear of the scrollbar.
        assert_eq!(
            offset(rect(10.0, 300.0), &rect(10.0, 300.0 + SCROLLBAR), 20.0),
            280.0
        );
        // The viewport may come cut to the row.
        assert_eq!(offset(rect(10.0, 300.0), &rect(10.0, 300.0), 20.0), 280.0);
        // A wider row, unscrolled and scrolled by 100.
        let row = rect(10.0, 600.0);
        let seen = 300.0 + SCROLLBAR;
        assert_eq!(offset(row, &rect(10.0, seen), 20.0), 280.0);
        assert_eq!(offset(row, &rect(110.0, seen), 20.0), 380.0);
    }

    #[test]
    fn the_pointer_on_the_button_is_not_on_the_row() {
        let (row, end) = (rect(0.0, 300.0), rect(280.0, 20.0));
        let at = |x: f32| over(row, end, mouse::Cursor::Available(iced::Point::new(x, 5.0)));
        assert_eq!(at(10.0), Over::Row);
        assert_eq!(at(290.0), Over::End);
        assert_eq!(at(310.0), Over::Outside);
    }
}
