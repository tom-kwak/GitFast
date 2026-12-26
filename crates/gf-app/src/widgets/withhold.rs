//! Keeps gf's shortcuts from a text field, which would act on them too:
//! iced's types the letter of any ⌘ key it does not know (⌘G puts a `g` in
//! the query, in place of what is selected), and takes ⌥⌘C for ⌘C.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

pub fn withhold<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    withhold_click(content, None)
}

/// How far the pointer may slip between press and release of a click; more
/// is a drag, which selects text.
const SLIP: f32 = 5.0;

/// [`withhold`], and a click on the field publishes `on_click` too (a
/// field with a list drops it down). iced's says nothing of a click. On the
/// release: until then the field takes any move for a drag, which would cut
/// short a selection made in answer.
pub fn withhold_click<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    on_click: Option<M>,
) -> Element<'a, M> {
    Element::new(Withhold {
        content: content.into(),
        on_click,
    })
}

/// Whether `event` is the press of a ⌘ key other than the text field's own:
/// ⌘A, ⌘C, ⌘X and ⌘V.
fn is_shortcut(event: &Event) -> bool {
    use iced::keyboard::Event::KeyPressed;
    let Event::Keyboard(KeyPressed {
        key,
        modifiers,
        physical_key,
        text,
        ..
    }) = event
    else {
        return false;
    };
    !crate::platform::keys::types_with_alt_gr(*modifiers, text.as_deref())
        && crate::keymap::Chord::of_press(key, *modifiers, *physical_key)
            .is_some_and(|c| c.alt || !matches!(c.key, 'a' | 'c' | 'x' | 'v'))
}

struct Withhold<'a, M> {
    content: Element<'a, M>,
    on_click: Option<M>,
}

/// Where the button went down on the field, while it is held.
#[derive(Default)]
struct Pressed(Option<Point>);

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for Withhold<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Pressed>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Pressed::default())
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
        if is_shortcut(event) {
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
        let pressed = &mut tree.state.downcast_mut::<Pressed>().0;
        let over = cursor.position_over(layout.bounds());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => *pressed = over,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some((from, to)) = pressed.take().zip(over)
                    && from.distance(to) <= SLIP
                    && let Some(message) = &self.on_click
                {
                    shell.publish(message.clone());
                }
            }
            _ => {}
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
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{self, Key, Modifiers, key};

    fn press(key: Key, code: key::Code, modifiers: Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            text: match &key {
                Key::Character(c) => Some(c.clone()),
                _ => None,
            },
            key,
            physical_key: key::Physical::Code(code),
            location: keyboard::Location::Standard,
            modifiers,
            repeat: false,
        })
    }

    #[test]
    fn a_field_keeps_its_own_command_keys_only() {
        use key::{Code, Named};
        let cmd = Modifiers::COMMAND;
        let letter = |c: &str, code, modifiers| {
            is_shortcut(&press(Key::Character(c.into()), code, modifiers))
        };
        assert!(letter("g", Code::KeyG, cmd));
        assert!(letter("ㅎ", Code::KeyG, cmd), "by the physical key");
        assert!(letter("f", Code::KeyF, cmd | Modifiers::SHIFT));
        for (c, code) in [
            ("a", Code::KeyA),
            ("c", Code::KeyC),
            ("x", Code::KeyX),
            ("v", Code::KeyV),
        ] {
            assert!(!letter(c, code, cmd), "{c}");
        }
        assert!(!letter("g", Code::KeyG, Modifiers::empty()));
        assert!(!letter("G", Code::KeyG, Modifiers::SHIFT));
        for (name, code) in [
            (Named::Enter, Code::Enter),
            (Named::Backspace, Code::Backspace),
            (Named::ArrowLeft, Code::ArrowLeft),
        ] {
            assert!(!is_shortcut(&press(Key::Named(name), code, cmd)));
        }
    }
}
