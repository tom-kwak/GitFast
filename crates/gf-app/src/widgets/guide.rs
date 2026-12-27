//! The upright line that ties the parts of a tree to what they belong to.
//!
//! It is drawn in the text color it inherits, so the button around it can
//! turn it up under the pointer: hovering sends no message.

use iced::advanced::widget::Tree;
use iced::advanced::{Layout, Renderer as _, Widget, layout, mouse, renderer};
use iced::{Element, Length, Rectangle, Renderer, Size, Theme};

const WIDTH: f32 = 1.0;

/// The line, as tall as there is room for.
pub fn guide<'a, M: 'a>() -> Element<'a, M> {
    Element::new(Guide)
}

struct Guide;

impl<M> Widget<M, Theme, Renderer> for Guide {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(WIDTH), Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fixed(WIDTH), Length::Fill)
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    // On whole pixels: between two it would be a faint blur.
                    x: bounds.x.round(),
                    ..bounds
                },
                ..renderer::Quad::default()
            },
            style.text_color,
        );
    }
}
