//! The layer an open menu is drawn on. Like `opaque`, it takes every
//! press, so nothing under the menu reacts to one, with one exception: a
//! right press outside the menu box closes the menu and goes on to what is
//! under it. Right-clicking another row while a menu is open opens that
//! row's menu at once, as native menus do, instead of only closing.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector};

/// `content` covers the window; `menu` finds the menu box as drawn in
/// `content`'s layout, so the box that keeps a right press is the one on
/// screen, not a size worked out beside it; `close` is sent when a right
/// press passes through. Without a box nothing passes through.
pub fn layer<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    menu: impl Fn(Layout<'_>) -> Option<Rectangle> + 'a,
    close: M,
) -> Element<'a, M> {
    Element::new(Layer {
        content: content.into(),
        menu: Box::new(menu),
        close,
    })
}

struct Layer<'a, M> {
    content: Element<'a, M>,
    menu: Box<dyn Fn(Layout<'_>) -> Option<Rectangle> + 'a>,
    close: M,
}

/// Set while the current event is a right press that passes through, so
/// `mouse_interaction` lets the layers underneath see the cursor.
#[derive(Default)]
struct Passing(bool);

impl<M> Layer<'_, M> {
    fn passes(&self, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor) -> bool {
        let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event else {
            return false;
        };
        let Some(menu) = (self.menu)(layout) else {
            return false;
        };
        cursor
            .position()
            .is_some_and(|p| layout.bounds().contains(p) && !menu.contains(p))
    }
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for Layer<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Passing>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Passing::default())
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
        let passes = self.passes(event, layout, cursor);
        tree.state.downcast_mut::<Passing>().0 = passes;
        if passes {
            // Not captured: the row underneath gets the press next.
            shell.publish(self.close.clone());
            return;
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
        if matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)))
            && cursor.is_over(layout.bounds())
        {
            shell.capture_event();
        }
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
        // `stack` hides the cursor from the layers underneath while this
        // one reports an interaction; a passing press must reach them.
        if tree.state.downcast_ref::<Passing>().0 {
            return mouse::Interaction::None;
        }
        let interaction = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        if interaction == mouse::Interaction::None && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Idle
        } else {
            interaction
        }
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
