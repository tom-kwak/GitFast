//! A strip that scrolls sideways, with a control beside it that is there
//! only while the strip does not fit.
//!
//! Whether it fits is settled while laying out, without the control: taking
//! its room cannot bring it up, and the app keeps no state for it.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::widget::Scrollable;
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

/// `strip` over the whole width; `control` at its right end, `spacing` away,
/// while the strip has more than it can show.
pub fn overflow<'a, M: 'a>(
    strip: Scrollable<'a, M>,
    control: impl Into<Element<'a, M>>,
    spacing: f32,
) -> Element<'a, M> {
    let strip = strip.width(Length::Fill);
    Element::new(Overflow {
        children: [strip.into(), control.into()],
        spacing,
    })
}

struct Overflow<'a, M> {
    /// The strip, then the control.
    children: [Element<'a, M>; 2],
    spacing: f32,
}

/// Whether the strip laid out as `node` has more than it can show.
fn cut(node: &layout::Node) -> bool {
    let content = node.children().first().map_or(0.0, |c| c.size().width);
    content > node.size().width + 0.5
}

impl<M> Widget<M, Theme, Renderer> for Overflow<'_, M> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    // The layout has one child while the control is hidden, so that what goes
    // through the children's layouts leaves it out.
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.loose();
        let width = limits.max().width;
        let [strip, control] = &mut self.children;
        let [strip_tree, control_tree] = &mut tree.children[..] else {
            return layout::Node::new(Size::ZERO);
        };
        let whole = strip.as_widget_mut().layout(strip_tree, renderer, &limits);
        if !cut(&whole) {
            return layout::Node::with_children(Size::new(width, whole.size().height), vec![whole]);
        }
        let control = control
            .as_widget_mut()
            .layout(control_tree, renderer, &limits);
        let taken = control.size().width + self.spacing;
        let strip = strip.as_widget_mut().layout(
            strip_tree,
            renderer,
            &limits.shrink(Size::new(taken, 0.0)),
        );
        let height = strip.size().height.max(control.size().height);
        let middle = |node: &layout::Node| (height - node.size().height) / 2.0;
        let strip_at = Point::new(0.0, middle(&strip));
        let control_at = Point::new(width - control.size().width, middle(&control));
        layout::Node::with_children(
            Size::new(width, height),
            vec![strip.move_to(strip_at), control.move_to(control_at)],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child
                .as_widget_mut()
                .operate(tree, layout, renderer, operation);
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
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, tree), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
        for ((child, tree), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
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
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
