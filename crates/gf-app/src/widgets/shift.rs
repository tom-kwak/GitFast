//! Horizontal panning for columns that share one vertical scroll.
//!
//! A row of columns inside a single vertical list cannot use one scrollable
//! per column without the columns drifting apart while they sync. Instead
//! every cell draws its content moved by its column's offset ([`shift`]),
//! and one wrapper around the list turns sideways wheel input into a new
//! offset for the column under the pointer ([`pan_columns`]).

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

/// Pixels moved by one wheel line, matching iced's scrollable.
const LINE: f32 = 60.0;

/// Draws `content` moved by (`-x`, `y`) and clipped to its own bounds.
/// `content_width` is the width the content is laid out at (never less
/// than the available width); `None` uses the available width.
pub fn shift<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    x: f32,
    y: f32,
    content_width: Option<f32>,
) -> Element<'a, M> {
    Element::new(Shift {
        content: content.into(),
        x,
        y,
        content_width,
        content_height: None,
    })
}

/// [`shift`] up or down for `content` of a height of its own. Laid out in
/// the height available, a column taller than that loses its last rows.
pub fn shift_tall<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    y: f32,
    content_height: f32,
) -> Element<'a, M> {
    Element::new(Shift {
        content: content.into(),
        x: 0.0,
        y,
        content_width: None,
        content_height: Some(content_height),
    })
}

struct Shift<'a, M> {
    content: Element<'a, M>,
    x: f32,
    y: f32,
    content_width: Option<f32>,
    content_height: Option<f32>,
}

impl<M> Widget<M, Theme, Renderer> for Shift<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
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
        let size = limits.resolve(Length::Fill, Length::Fill, Size::ZERO);
        let width = self.content_width.map_or(size.width, |w| w.max(size.width));
        let height = self
            .content_height
            .map_or(size.height, |h| h.max(size.height));
        let child_limits = layout::Limits::new(Size::ZERO, Size::new(width, height));
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &child_limits)
            .move_to(Point::new(-self.x, self.y));
        layout::Node::with_children(size, vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child) = layout.children().next() {
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], child, renderer, operation);
        }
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
        let Some(child) = layout.children().next() else {
            return;
        };
        // The content reaches past the clip: only the visible part may take
        // the pointer.
        let cursor = if cursor.is_over(layout.bounds()) {
            cursor
        } else {
            mouse::Cursor::Unavailable
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            child,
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
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        layout
            .children()
            .next()
            .map_or(mouse::Interaction::None, |child| {
                self.content.as_widget().mouse_interaction(
                    &tree.children[0],
                    child,
                    cursor,
                    viewport,
                    renderer,
                )
            })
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
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let Some(child) = layout.children().next() else {
            return;
        };
        renderer.with_layer(clip, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child,
                cursor,
                &clip,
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
        let child = layout.children().next()?;
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            child,
            renderer,
            viewport,
            translation,
        )
    }
}

/// One panned column: its share of the width (as in `FillPortion`), the
/// width it keeps fixed (line numbers, padding) and the width of its
/// content, which is what moves.
#[derive(Debug, Clone, Copy)]
pub struct Column {
    pub portion: u16,
    pub fixed: f32,
    pub content: f32,
    pub offset: f32,
}

impl Column {
    /// Furthest offset that still fills a column `width` wide.
    pub fn max_offset(&self, width: f32) -> f32 {
        (self.content - (width - self.fixed).max(0.0)).max(0.0)
    }
}

/// Wraps a list whose rows are split into `columns` (separated by `gap`
/// pixels) and reports sideways wheel input over column `i` as
/// `on_pan(i, new_offset)`. Mostly vertical input reaches the list.
pub fn pan_columns<'a, M: 'a, const N: usize>(
    content: impl Into<Element<'a, M>>,
    columns: [Column; N],
    gap: f32,
    on_pan: impl Fn(usize, f32) -> M + 'a,
) -> Element<'a, M> {
    Element::new(Pan {
        content: content.into(),
        columns,
        gap,
        on_pan: Box::new(on_pan),
    })
}

struct Pan<'a, M, const N: usize> {
    content: Element<'a, M>,
    columns: [Column; N],
    gap: f32,
    on_pan: Box<dyn Fn(usize, f32) -> M + 'a>,
}

/// Splits `width` like a row of `FillPortion` columns with `gap` between
/// them, and returns each column's left edge and width.
pub fn column_spans<const N: usize>(
    columns: &[Column; N],
    width: f32,
    gap: f32,
) -> [(f32, f32); N] {
    let total: f32 = columns.iter().map(|c| f32::from(c.portion)).sum();
    #[allow(clippy::cast_precision_loss)]
    let free = (width - gap * N.saturating_sub(1) as f32).max(0.0);
    let mut left = 0.0;
    columns.map(|c| {
        let w = if total > 0.0 {
            free * f32::from(c.portion) / total
        } else {
            0.0
        };
        let span = (left, w);
        left += w + gap;
        span
    })
}

/// A wheel `delta` in pixels, as iced's scrollable moves by it.
pub fn pixels(delta: mouse::ScrollDelta) -> (f32, f32) {
    match delta {
        mouse::ScrollDelta::Lines { x, y } => (x * LINE, y * LINE),
        mouse::ScrollDelta::Pixels { x, y } => (x, y),
    }
}

/// The new offset for a sideways wheel `delta` (`None` when the input is
/// mostly vertical).
pub fn pan_delta(delta: mouse::ScrollDelta, shift: bool) -> Option<f32> {
    let (x, y) = pixels(delta);
    // A plain wheel with Shift held pans; platforms that already turn it
    // into sideways input report `x` instead.
    let (x, y) = if shift && x == 0.0 { (y, 0.0) } else { (x, y) };
    (x != 0.0 && x.abs() >= y.abs()).then_some(x)
}

#[derive(Default)]
struct PanState {
    shift: bool,
}

impl<M, const N: usize> Widget<M, Theme, Renderer> for Pan<'_, M, N> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<PanState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(PanState::default())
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
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child) = layout.children().next() {
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], child, renderer, operation);
        }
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
        let state = tree.state.downcast_mut::<PanState>();
        match event {
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let bounds = layout.bounds();
                if let Some(at) = cursor.position_over(bounds)
                    && let Some(dx) = pan_delta(*delta, state.shift)
                {
                    let spans = column_spans(&self.columns, bounds.width, self.gap);
                    let x = at.x - bounds.x;
                    if let Some(i) = spans.iter().position(|(l, w)| x >= *l && x < l + w) {
                        let column = self.columns[i];
                        let next = (column.offset - dx).clamp(0.0, column.max_offset(spans[i].1));
                        if (next - column.offset).abs() > 0.5 {
                            shell.publish((self.on_pan)(i, next));
                        }
                    }
                    shell.capture_event();
                    return;
                }
            }
            _ => {}
        }
        if let Some(child) = layout.children().next() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        layout
            .children()
            .next()
            .map_or(mouse::Interaction::None, |child| {
                self.content.as_widget().mouse_interaction(
                    &tree.children[0],
                    child,
                    cursor,
                    viewport,
                    renderer,
                )
            })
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
        if let Some(child) = layout.children().next() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child,
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        let child = layout.children().next()?;
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            child,
            renderer,
            viewport,
            translation,
        )
    }
}

/// Takes every wheel turn over `content` and reports it as
/// `on_wheel(delta)` instead, so a widget that would scroll itself (a text
/// editor laid over a list) moves the list it sits on.
pub fn wheel<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    on_wheel: impl Fn(mouse::ScrollDelta) -> M + 'a,
) -> Element<'a, M> {
    Element::new(Wheel {
        content: content.into(),
        on_wheel: Box::new(on_wheel),
    })
}

struct Wheel<'a, M> {
    content: Element<'a, M>,
    on_wheel: Box<dyn Fn(mouse::ScrollDelta) -> M + 'a>,
}

impl<M> Widget<M, Theme, Renderer> for Wheel<'_, M> {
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
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child) = layout.children().next() {
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], child, renderer, operation);
        }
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
        if let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event
            && cursor.is_over(layout.bounds())
        {
            shell.publish((self.on_wheel)(*delta));
            shell.capture_event();
            return;
        }
        if let Some(child) = layout.children().next() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        layout
            .children()
            .next()
            .map_or(mouse::Interaction::None, |child| {
                self.content.as_widget().mouse_interaction(
                    &tree.children[0],
                    child,
                    cursor,
                    viewport,
                    renderer,
                )
            })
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
        if let Some(child) = layout.children().next() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child,
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        let child = layout.children().next()?;
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            child,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(portion: u16) -> Column {
        Column {
            portion,
            fixed: 10.0,
            content: 500.0,
            offset: 0.0,
        }
    }

    #[test]
    fn splits_width_by_portion_around_gaps() {
        let spans = column_spans(&[column(3), column(4), column(3)], 1002.0, 1.0);
        assert_eq!(spans, [(0.0, 300.0), (301.0, 400.0), (702.0, 300.0)]);
    }

    #[test]
    fn stops_where_the_content_ends() {
        let c = column(1);
        assert_eq!(c.max_offset(210.0), 300.0);
        assert_eq!(c.max_offset(900.0), 0.0);
    }

    #[test]
    fn only_mostly_sideways_input_pans() {
        let px = |x, y| mouse::ScrollDelta::Pixels { x, y };
        assert_eq!(pan_delta(px(-30.0, 4.0), false), Some(-30.0));
        assert_eq!(pan_delta(px(4.0, -30.0), false), None);
        assert_eq!(pan_delta(px(0.0, 0.0), false), None);
        let lines = mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 };
        assert_eq!(pan_delta(lines, true), Some(-LINE));
        assert_eq!(pan_delta(lines, false), None);
    }
}
