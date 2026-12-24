//! A one-line label whose characters can be selected with the mouse and
//! copied with ⌘C, such as the file path above a diff. A drag selects
//! characters, a double-click one part of a path, a triple-click all of
//! it. A press is not captured, so whatever holds the label still gets
//! its click.
//!
//! The selection lives in the widget, not in the owner's state. It is
//! short-lived: any mouse press other than one starting a new selection
//! here, and any key press other than ⌘C, clears it. Every way to open a
//! dialog or menu above the label, or to move to another selection, goes
//! through one of those, so a hidden or stale selection never takes ⌘C.
//! ⌘C is captured only while this label has a selection, so the app's own
//! ⌘C keeps working everywhere else. When text gets selected here the
//! owner gets `on_select`, so it can drop a selection of its own: only one
//! selection shows, and it is the one ⌘C copies. A plain click selects
//! nothing and sends nothing.
//!
//! A label wider than the space it has drops the start of its text behind
//! `…`, so a path keeps its file name. Selecting the `…` selects the part
//! it hides.

use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer};
use iced::{Color, Element, Event, Length, Pixels, Point, Rectangle, Size, keyboard, window};
use unicode_segmentation::UnicodeSegmentation;

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

const ELLIPSIS: &str = "…";

pub struct SelectableText<M> {
    text: String,
    size: f32,
    color: Option<Color>,
    /// Selection background and text.
    colors: (Color, Color),
    on_copy: fn(String) -> M,
    on_select: M,
    /// The text from this byte offset on is drawn in this color (a path's
    /// file name after its folder).
    emphasis: Option<(usize, Color)>,
}

/// `text` at `size`, in `color` or the theme's text color; `colors` are
/// the selection's background and text. ⌘C on a selection sends
/// `on_copy(selected text)`; text getting selected sends `on_select`.
pub fn selectable_text<M>(
    text: String,
    size: f32,
    color: Option<Color>,
    colors: (Color, Color),
    on_copy: fn(String) -> M,
    on_select: M,
) -> SelectableText<M> {
    SelectableText {
        text,
        size,
        color,
        colors,
        on_copy,
        on_select,
        emphasis: None,
    }
}

impl<M> SelectableText<M> {
    /// Draws the text from byte offset `at` on in `color`.
    #[must_use]
    pub fn emphasize_from(mut self, at: usize, color: Color) -> Self {
        self.emphasis = Some((at, color));
        self
    }
}

impl<M> std::fmt::Debug for SelectableText<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectableText")
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

/// How the text is shown: whole, or with its first `cut` bytes behind `…`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Elided {
    cut: usize,
}

impl Elided {
    /// The text's byte offset for a caret at `shown` in the shown text.
    fn to_text(self, shown: usize) -> usize {
        match self.cut {
            0 => shown,
            cut if shown < ELLIPSIS.len() => cut.min(shown),
            cut => cut + shown - ELLIPSIS.len(),
        }
    }

    /// The shown range for the text's selected `(start, end)`. A
    /// selection reaching into the hidden part covers the `…`.
    fn shown_range(self, (start, end): (usize, usize)) -> (usize, usize) {
        let cut = self.cut;
        let at = |o: usize, inside: usize| {
            if cut == 0 || o == 0 {
                o
            } else if o < cut {
                inside
            } else {
                o - cut + ELLIPSIS.len()
            }
        };
        (at(start, 0), at(end, ELLIPSIS.len()))
    }
}

/// What the last layout made of the text.
struct Laid {
    text: String,
    size: f32,
    max_width: f32,
    elided: Elided,
    shown: String,
    paragraph: Paragraph,
}

#[derive(Default)]
struct State {
    laid: Option<Laid>,
    /// `(anchor, head)` byte offsets into the text, on character
    /// boundaries.
    selection: Option<(usize, usize)>,
    dragging: bool,
    modifiers: keyboard::Modifiers,
    last_click: Option<mouse::Click>,
}

fn paragraph(content: &str, size: f32, font: iced::Font) -> Paragraph {
    Paragraph::with_text(text::Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: text::LineHeight::default(),
        font,
        align_x: text::Alignment::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
}

/// How many bytes of `text` to hide behind `…` so the rest fits in
/// `max_width`: `x_of(cut)` is where the text after `cut` starts.
fn cut_to_fit(
    text: &str,
    full_width: f32,
    ellipsis_width: f32,
    max_width: f32,
    x_of: impl Fn(usize) -> f32,
) -> usize {
    if full_width <= max_width {
        return 0;
    }
    text.grapheme_indices(true)
        .map(|(i, g)| i + g.len())
        .find(|&cut| ellipsis_width + full_width - x_of(cut) <= max_width)
        .unwrap_or(text.len())
}

impl State {
    fn lay_out(&mut self, text: &str, size: f32, max_width: f32, font: iced::Font) -> &Laid {
        let stale = !matches!(&self.laid,
            Some(l) if l.text == text && l.size == size && l.max_width == max_width);
        if stale {
            let full = paragraph(text, size, font);
            let full_width = full.min_width();
            let cut = if full_width <= max_width {
                0
            } else {
                let ellipsis = paragraph(ELLIPSIS, size, font).min_width();
                cut_to_fit(text, full_width, ellipsis, max_width, |at| {
                    x_of(text, &full, at)
                })
            };
            let (shown, paragraph) = if cut == 0 {
                (text.to_owned(), full)
            } else {
                let shown = format!("{ELLIPSIS}{}", &text[cut..]);
                let p = paragraph(&shown, size, font);
                (shown, p)
            };
            self.laid = Some(Laid {
                text: text.to_owned(),
                size,
                max_width,
                elided: Elided { cut },
                shown,
                paragraph,
            });
        }
        self.laid.as_ref().expect("laid out above")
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

pub(super) fn floor_boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The word around byte offset `at`: a run of letters, digits and `_`,
/// so `/`, `.`, `-` and spaces split a path into its parts. On anything
/// else, just that character.
pub(super) fn word_at(text: &str, at: usize) -> (usize, usize) {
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

/// Keys that only change the modifiers: pressing ⌘ on the way to ⌘C must
/// not clear the selection.
pub(super) fn is_modifier(key: &keyboard::Key) -> bool {
    use keyboard::key::Named;
    matches!(
        key,
        keyboard::Key::Named(
            Named::Shift
                | Named::Control
                | Named::Alt
                | Named::AltGraph
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::Fn
                | Named::FnLock
                | Named::CapsLock
                | Named::NumLock
                | Named::Symbol
                | Named::SymbolLock
        )
    )
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for SelectableText<M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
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
        if !matches!(&state.laid, Some(l) if l.text == self.text) {
            state.clear();
            state.last_click = None;
        }
        let max_width = limits.max().width;
        let laid = state.lay_out(&self.text, self.size, max_width, renderer.default_font());
        let natural = Size::new(laid.paragraph.min_width(), laid.paragraph.min_height());
        layout::Node::new(limits.resolve(Length::Shrink, Length::Shrink, natural))
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let shown = state.laid.as_ref().map_or(&self.text, |l| &l.shown);
        operation.text(None, layout.bounds(), shown);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        // The caret under `p`, in the shown text and in the text.
        let offset = |state: &State, p: Point| {
            let laid = state.laid.as_ref()?;
            let shown = offset_at(&laid.shown, &laid.paragraph, p.x - bounds.x, self.size);
            Some((shown, laid.elided.to_text(shown), laid.elided))
        };
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => state.modifiers = *m,
            // A key-up swallowed while away (⌘Tab, a native dialog) must
            // not leave ⌘ or ⇧ held.
            Event::Window(window::Event::Focused | window::Event::Unfocused) => {
                state.modifiers = keyboard::Modifiers::default();
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let over = bounds
                    .intersection(viewport)
                    .and_then(|visible| cursor.position_over(visible));
                match (button, over) {
                    // ⇧ / ⌘ clicks mark rows; they start no text selection.
                    (mouse::Button::Left, Some(p))
                        if !state.modifiers.shift() && !state.modifiers.command() =>
                    {
                        let Some((shown, at, elided)) = offset(state, p) else {
                            return;
                        };
                        let click = mouse::Click::new(p, mouse::Button::Left, state.last_click);
                        state.last_click = Some(click);
                        match click.kind() {
                            mouse::click::Kind::Single => {
                                state.selection = Some((at, at));
                                state.dragging = true;
                            }
                            mouse::click::Kind::Double => {
                                // On the `…`: the part it hides.
                                state.selection = Some(if elided.cut > 0 && shown == 0 {
                                    (0, elided.cut)
                                } else {
                                    word_at(&self.text, at)
                                });
                                state.dragging = false;
                            }
                            mouse::click::Kind::Triple => {
                                state.selection = Some((0, self.text.len()));
                                state.dragging = false;
                            }
                        }
                        if state.selected().is_some() {
                            shell.publish(self.on_select.clone());
                        }
                        shell.request_redraw();
                    }
                    _ => {
                        if state.clear() {
                            shell.request_redraw();
                        }
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                // The cursor, not the event's window position: inside a
                // scrolled list only the cursor carries the scroll offset.
                let Some((_, at, _)) = cursor.land().position().and_then(|p| offset(state, p))
                else {
                    return;
                };
                if let Some((anchor, head)) = state.selection
                    && head != at
                {
                    let was_empty = state.selected().is_none();
                    state.selection = Some((anchor, at));
                    if was_empty && state.selected().is_some() {
                        shell.publish(self.on_select.clone());
                    }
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
            }) => {
                if modifiers.command() && key.to_latin(*physical_key) == Some('c') {
                    if let Some((s, e)) = state.selected() {
                        shell.publish((self.on_copy)(self.text[s..e].to_owned()));
                        shell.capture_event();
                    }
                } else if !is_modifier(key) {
                    state.modifiers = *modifiers;
                    // ⌘A, Esc, ⌘] opening a dialog, ⇥ to a field: the
                    // selection is done with.
                    if state.clear() {
                        shell.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::text::Renderer as _;
        let state = tree.state.downcast_ref::<State>();
        let Some(laid) = &state.laid else {
            return;
        };
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        renderer.fill_paragraph(
            &laid.paragraph,
            bounds.position(),
            self.color.unwrap_or(style.text_color),
            visible,
        );
        if let Some((at, color)) = self.emphasis
            && at < self.text.len()
        {
            let (from, _) = laid.elided.shown_range((at, self.text.len()));
            let x = bounds.x + x_of(&laid.shown, &laid.paragraph, from);
            let tail = Rectangle {
                x,
                width: (bounds.x + bounds.width - x).max(0.0),
                ..bounds
            };
            if let Some(clip) = tail.intersection(&visible) {
                renderer.with_layer(clip, |renderer| {
                    renderer.fill_paragraph(&laid.paragraph, bounds.position(), color, clip);
                });
            }
        }
        let Some(selected) = state.selected() else {
            return;
        };
        let (s, e) = laid.elided.shown_range(selected);
        let from = x_of(&laid.shown, &laid.paragraph, s);
        let to = x_of(&laid.shown, &laid.paragraph, e);
        let selection = Rectangle {
            x: bounds.x + from,
            y: bounds.y,
            width: to - from,
            height: bounds.height,
        };
        if let Some(clip) = selection.intersection(&visible) {
            renderer.with_layer(clip, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: clip,
                        ..renderer::Quad::default()
                    },
                    self.colors.0,
                );
                renderer.fill_paragraph(&laid.paragraph, bounds.position(), self.colors.1, clip);
            });
        }
    }
}

impl<'a, M: Clone + 'a> From<SelectableText<M>> for Element<'a, M> {
    fn from(w: SelectableText<M>) -> Self {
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

    #[test]
    fn a_path_too_wide_hides_as_little_of_its_start_as_fits() {
        // Ten pixels a character, the `…` too.
        let path = "src/features/mod.rs";
        let width = |chars: usize| chars as f32 * 10.0;
        let x = |at: usize| width(path[..at].chars().count());
        let full = width(path.chars().count());
        assert_eq!(cut_to_fit(path, full, 10.0, full, x), 0, "fits whole");
        // Room for the `…` and the last 9 characters: `…es/mod.rs`.
        let cut = cut_to_fit(path, full, 10.0, width(10), x);
        assert_eq!(&path[cut..], "es/mod.rs");
        assert_eq!(
            cut_to_fit(path, full, 10.0, 5.0, x),
            path.len(),
            "no room: only the `…`"
        );
    }

    #[test]
    fn the_ellipsis_stands_for_the_hidden_start() {
        // "src/features/mod.rs" shown as "…mod.rs".
        let elided = Elided { cut: 13 };
        let e = ELLIPSIS.len();
        assert_eq!(elided.to_text(0), 0, "before the `…`: the very start");
        assert_eq!(elided.to_text(e), 13, "after it: the first shown byte");
        assert_eq!(elided.to_text(e + 3), 16);
        assert_eq!(elided.shown_range((0, 19)), (0, e + 6), "all of it");
        assert_eq!(elided.shown_range((4, 8)), (0, e), "only hidden: the `…`");
        assert_eq!(elided.shown_range((14, 16)), (e + 1, e + 3));
        let whole = Elided::default();
        assert_eq!(whole.to_text(5), 5);
        assert_eq!(whole.shown_range((2, 7)), (2, 7));
    }
}
