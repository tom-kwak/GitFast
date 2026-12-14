//! A one-line label whose characters can be selected with the mouse and
//! copied with ⌘C, such as the file path above a diff. A drag selects
//! characters, a double-click one part of a path, a triple-click all of
//! it. A press is not captured, so whatever holds the label still gets
//! its click.
//!
//! The selection lives in the widget, not in the owner's state: only one
//! label holds one at a time, because a press anywhere else clears it.
//! ⌘C is captured only while this label has a selection, so the app's own
//! ⌘C keeps working everywhere else.

use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer};
use iced::{Color, Element, Event, Length, Pixels, Point, Rectangle, Size, keyboard};
use unicode_segmentation::UnicodeSegmentation;

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

pub struct SelectableText<'a, M> {
    content: Element<'a, M>,
    text: String,
    size: f32,
    /// Selection background and text.
    colors: (Color, Color),
    on_copy: fn(String) -> M,
}

/// `text` at `size`, in `color` or the theme's text color; `colors` are
/// the selection's background and text. ⌘C on a selection sends
/// `on_copy(selected text)`.
pub fn selectable_text<'a, M: 'a>(
    text: String,
    size: f32,
    color: Option<Color>,
    colors: (Color, Color),
    on_copy: fn(String) -> M,
) -> SelectableText<'a, M> {
    let content = iced::widget::text(text.clone())
        .size(size)
        .color_maybe(color)
        .shaping(text::Shaping::Advanced)
        .wrapping(text::Wrapping::None);
    SelectableText {
        content: content.into(),
        text,
        size,
        colors,
        on_copy,
    }
}

impl<M> std::fmt::Debug for SelectableText<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectableText")
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct State {
    laid_out: Option<(String, f32, Paragraph)>,
    /// `(anchor, head)` byte offsets on character boundaries.
    selection: Option<(usize, usize)>,
    dragging: bool,
    modifiers: keyboard::Modifiers,
    last_click: Option<mouse::Click>,
}

impl State {
    fn lay_out(&mut self, text: &str, size: f32, font: iced::Font) -> &Paragraph {
        let stale = !matches!(&self.laid_out, Some((t, s, _)) if t == text && *s == size);
        if stale {
            let paragraph = Paragraph::with_text(text::Text {
                content: text,
                bounds: Size::INFINITE,
                size: Pixels(size),
                line_height: text::LineHeight::default(),
                font,
                align_x: text::Alignment::Default,
                align_y: iced::alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::None,
            });
            self.laid_out = Some((text.to_owned(), size, paragraph));
        }
        &self.laid_out.as_ref().expect("laid out above").2
    }

    fn selected(&self) -> Option<(usize, usize)> {
        self.selection
            .map(|(a, h)| (a.min(h), a.max(h)))
            .filter(|(s, e)| s < e)
    }

    fn clear(&mut self) -> bool {
        self.dragging = false;
        self.selection.take().is_some()
    }
}

/// The byte offset of the caret nearest to `x` (pixels from the text's
/// left edge).
fn offset_at(text: &str, paragraph: &Paragraph, x: f32, size: f32) -> usize {
    if x <= 0.0 {
        return 0;
    }
    let Some(hit) = paragraph.hit_test(Point::new(x, size * 0.6)) else {
        return text.len();
    };
    floor_boundary(text, hit.cursor().min(text.len()))
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The word around byte offset `at`: a run of letters, digits and `_`,
/// so `/`, `.`, `-` and spaces split a path into its parts. On anything
/// else, just that character.
fn word_at(text: &str, at: usize) -> (usize, usize) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    // The character the caret is before, or the last one at the end.
    let Some((i, c)) = text[at..]
        .char_indices()
        .next()
        .map(|(i, c)| (at + i, c))
        .or_else(|| text.char_indices().next_back())
    else {
        return (0, 0);
    };
    if !is_word(c) {
        return (i, i + c.len_utf8());
    }
    let start = text[..i]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_word(c))
        .last()
        .map_or(i, |(j, _)| j);
    let end = text[i..]
        .char_indices()
        .find(|&(_, c)| !is_word(c))
        .map_or(text.len(), |(j, _)| i + j);
    (start, end)
}

/// The x (from the text's left edge) of byte offset `at`.
fn x_of(text: &str, paragraph: &Paragraph, at: usize) -> f32 {
    let graphemes = text
        .grapheme_indices(true)
        .take_while(|(i, g)| i + g.len() <= at)
        .count();
    if graphemes == 0 {
        return 0.0;
    }
    paragraph
        .grapheme_position(0, graphemes)
        .map_or_else(|| paragraph.min_width(), |p| p.x)
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for SelectableText<'_, M> {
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
        use iced::advanced::text::Renderer as _;
        let state = tree.state.downcast_mut::<State>();
        // A list row reused for another text must not keep the old one's
        // selection.
        if !matches!(&state.laid_out, Some((t, _, _)) if *t == self.text) {
            state.clear();
            state.last_click = None;
        }
        state.lay_out(&self.text, self.size, renderer.default_font());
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
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        use iced::advanced::text::Renderer as _;
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let font = renderer.default_font();
        let offset = |state: &mut State, p: Point| {
            let paragraph = state.lay_out(&self.text, self.size, font);
            offset_at(&self.text, paragraph, p.x - bounds.x, self.size)
        };
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => state.modifiers = *m,
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let over = bounds
                    .intersection(viewport)
                    .and_then(|visible| cursor.position_over(visible));
                match (button, over) {
                    // ⇧ / ⌘ clicks mark rows; they start no text selection.
                    (mouse::Button::Left, Some(p))
                        if !state.modifiers.shift() && !state.modifiers.command() =>
                    {
                        let click = mouse::Click::new(p, mouse::Button::Left, state.last_click);
                        state.last_click = Some(click);
                        let at = offset(state, p);
                        match click.kind() {
                            mouse::click::Kind::Single => {
                                state.selection = Some((at, at));
                                state.dragging = true;
                            }
                            mouse::click::Kind::Double => {
                                state.selection = Some(word_at(&self.text, at));
                                state.dragging = false;
                            }
                            mouse::click::Kind::Triple => {
                                state.selection = Some((0, self.text.len()));
                                state.dragging = false;
                            }
                        }
                        shell.request_redraw();
                    }
                    // A right-click on the selection keeps it for the menu.
                    (mouse::Button::Right, Some(_)) => {}
                    _ => {
                        if state.clear() {
                            shell.request_redraw();
                        }
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.dragging => {
                let at = offset(state, *position);
                if let Some((anchor, head)) = state.selection
                    && head != at
                {
                    state.selection = Some((anchor, at));
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.dragging => {
                state.dragging = false;
                if state.selected().is_none() {
                    state.selection = None;
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                ..
            }) if modifiers.command() && key.to_latin(*physical_key) == Some('c') => {
                if let Some((s, e)) = state.selected() {
                    shell.publish((self.on_copy)(self.text[s..e].to_owned()));
                    shell.capture_event();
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
        use iced::advanced::Renderer as _;
        use iced::advanced::text::Renderer as _;
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let state = tree.state.downcast_ref::<State>();
        let (Some((s, e)), Some((_, _, paragraph))) = (state.selected(), &state.laid_out) else {
            return;
        };
        let bounds = layout.bounds();
        let from = x_of(&self.text, paragraph, s);
        let to = x_of(&self.text, paragraph, e);
        let selection = Rectangle {
            x: bounds.x + from,
            y: bounds.y,
            width: to - from,
            height: bounds.height,
        };
        if let Some(clip) = selection.intersection(viewport) {
            renderer.with_layer(clip, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: clip,
                        ..renderer::Quad::default()
                    },
                    self.colors.0,
                );
                renderer.fill_paragraph(paragraph, bounds.position(), self.colors.1, clip);
            });
        }
    }
}

impl<'a, M: 'a> From<SelectableText<'a, M>> for Element<'a, M> {
    fn from(w: SelectableText<'a, M>) -> Self {
        Element::new(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_stay_on_character_boundaries() {
        let name = "문서.md";
        assert_eq!(floor_boundary(name, 0), 0);
        assert_eq!(floor_boundary(name, 1), 0, "inside 문");
        assert_eq!(floor_boundary(name, 4), 3, "inside 서");
        assert_eq!(floor_boundary(name, name.len()), name.len());
    }

    #[test]
    fn a_double_click_picks_one_part_of_a_path() {
        let path = "crates/gf-app/src/diff_view/mod.rs";
        let word = |at| {
            let (s, e) = word_at(path, at);
            &path[s..e]
        };
        assert_eq!(word(0), "crates");
        assert_eq!(word(3), "crates");
        assert_eq!(word(6), "/", "a separator alone");
        assert_eq!(word(7), "gf");
        assert_eq!(word(10), "app");
        assert_eq!(word(path.find("diff").expect("diff") + 5), "diff_view");
        assert_eq!(word(path.find("mod").expect("mod")), "mod");
        assert_eq!(word(path.len() - 1), "rs");
        assert_eq!(word(path.len()), "rs", "past the end: the last word");
        assert_eq!(word_at("", 0), (0, 0));
        let korean = "문서/보고서.md";
        let (s, e) = word_at(korean, 3);
        assert_eq!(&korean[s..e], "문서");
    }

    #[test]
    fn a_selection_is_ordered_and_empty_ones_are_none() {
        let mut s = State {
            selection: Some((5, 2)),
            ..State::default()
        };
        assert_eq!(s.selected(), Some((2, 5)));
        s.selection = Some((3, 3));
        assert_eq!(s.selected(), None);
        assert!(
            s.clear(),
            "an empty caret still counts as something to clear"
        );
        assert!(!s.clear());
    }
}
