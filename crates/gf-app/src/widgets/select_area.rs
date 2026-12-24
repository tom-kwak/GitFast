//! Text that reads as one piece however many widgets draw it: a drag
//! selects from any [`passage`] inside a [`select_area`] to any other, and
//! ⌘C copies what is selected. Widgets between the passages (names, buttons,
//! line numbers) keep working and are left out of what is copied.
//!
//! As in `selectable_text`, the selection lives in the widgets, any other
//! press or key clears it, and ⌘C is captured only while there is one.
//!
//! Each passage draws its own part of the selection. The area finds its
//! passages with a widget operation, so it needs to know nothing of what is
//! between them.

use std::any::Any;
use std::sync::Arc;

use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{Id, Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::widget::markdown::Uri;
use iced::{Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Vector};
use iced::{keyboard, window};

use super::selectable_text::{floor_boundary, is_modifier, word_at};

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;
type Spans = Arc<[text::Span<'static, Uri>]>;

/// A line of the paragraph and a byte offset into it.
type Place = (usize, usize);

/// Text that takes part in the selection of the area it is in.
#[derive(Debug)]
pub struct Passage {
    spans: Spans,
    size: f32,
    font: Font,
    color: Option<Color>,
    /// Selection background and text.
    colors: (Color, Color),
    wrapping: text::Wrapping,
}

pub fn passage(spans: Spans, size: f32, font: Font, colors: (Color, Color)) -> Passage {
    Passage {
        spans,
        size,
        font,
        color: None,
        colors,
        wrapping: text::Wrapping::default(),
    }
}

impl Passage {
    /// The color of the text whose span has none.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    #[must_use]
    pub fn wrapping(mut self, wrapping: text::Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }
}

#[derive(Default)]
struct PassageState {
    spans: Vec<text::Span<'static, Uri>>,
    paragraph: Paragraph,
    /// The text without the colors of its spans, which a selection's
    /// background may hide. There only while some of it is selected.
    plain: Option<Paragraph>,
    selected: Option<(Place, Place)>,
    /// The span of the link under the pointer.
    hovered: Option<usize>,
}

impl PassageState {
    fn end(&self) -> Place {
        let lines = &self.paragraph.buffer().lines;
        let last = lines.len().saturating_sub(1);
        (last, lines.get(last).map_or(0, |line| line.text().len()))
    }

    fn line(&self, i: usize) -> &str {
        self.paragraph
            .buffer()
            .lines
            .get(i)
            .map_or("", |line| line.text())
    }

    /// The place nearest to `at`, from the text's top left corner.
    fn place_at(&self, at: Point) -> Place {
        if at.y < 0.0 {
            return (0, 0);
        }
        if at.y > self.paragraph.min_height() {
            return self.end();
        }
        let Some(cursor) = self.paragraph.buffer().hit(at.x.max(0.0), at.y) else {
            return self.end();
        };
        let line = self.line(cursor.line);
        let index = floor_boundary(line, cursor.index.min(line.len()));
        (cursor.line, index)
    }

    fn select(&mut self, range: Option<(Place, Place)>) {
        self.selected = range;
        if range.is_none() {
            self.plain = None;
        } else if self.plain.is_none() {
            self.plain = Some(self.without_colors());
        }
    }

    fn without_colors(&self) -> Paragraph {
        let spans: Vec<_> = self
            .spans
            .iter()
            .cloned()
            .map(|span| text::Span {
                color: None,
                ..span
            })
            .collect();
        Paragraph::with_spans(text::Text {
            content: spans.as_slice(),
            bounds: self.paragraph.bounds(),
            size: self.paragraph.size(),
            line_height: self.paragraph.line_height(),
            font: self.paragraph.font(),
            align_x: self.paragraph.align_x(),
            align_y: self.paragraph.align_y(),
            shaping: self.paragraph.shaping(),
            wrapping: self.paragraph.wrapping(),
        })
    }

    fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selected?;
        let part = |i: usize| {
            let line = self.line(i);
            let start = if i == from.0 { from.1 } else { 0 };
            let end = if i == to.0 { to.1 } else { line.len() };
            line.get(start..end).unwrap_or_default()
        };
        Some((from.0..=to.0).map(part).collect::<Vec<_>>().join("\n"))
    }

    /// What is selected, a rectangle for each line on screen, from the
    /// text's top left corner.
    fn selected_areas(&self) -> Vec<Rectangle> {
        let Some((from, to)) = self.selected else {
            return Vec::new();
        };
        let areas = self.paragraph.buffer().layout_runs().filter_map(|run| {
            let inside = run
                .glyphs
                .iter()
                .filter(|glyph| (run.line_i, glyph.start) < to && (run.line_i, glyph.end) > from);
            let (left, right) = inside
                .map(|glyph| (glyph.x, glyph.x + glyph.w))
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
            Some(Rectangle {
                x: left,
                y: run.line_top,
                width: right - left,
                height: run.line_height,
            })
        });
        areas.collect()
    }

    /// The span of the link at `at`, from the text's top left corner.
    fn link_at(&self, at: Point) -> Option<usize> {
        let mut links = (self.spans.iter().enumerate()).filter(|(_, span)| span.link.is_some());
        // `Paragraph::hit_span` misses the right half of the last letter.
        let is_at = |i| {
            let areas: Vec<Rectangle> = self.paragraph.span_bounds(i);
            areas.iter().any(|area| area.contains(at))
        };
        links.find(|&(i, _)| is_at(i)).map(|(i, _)| i)
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Passage {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PassageState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PassageState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<PassageState>();
        layout::sized(limits, Length::Shrink, Length::Shrink, |limits| {
            let wanted = |content| text::Text {
                content,
                bounds: limits.max(),
                size: Pixels(self.size),
                line_height: text::LineHeight::default(),
                font: self.font,
                align_x: text::Alignment::Default,
                align_y: iced::alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: self.wrapping,
            };
            if state.spans.as_slice() != self.spans.as_ref() {
                state.paragraph = Paragraph::with_spans(wanted(self.spans.as_ref()));
                state.spans = self.spans.to_vec();
                // Other text: what was selected is not in it.
                state.select(None);
                state.hovered = None;
            } else {
                let look = wanted(self.spans.as_ref());
                match state.paragraph.compare(text::Text {
                    content: (),
                    bounds: look.bounds,
                    size: look.size,
                    line_height: look.line_height,
                    font: look.font,
                    align_x: look.align_x,
                    align_y: look.align_y,
                    shaping: look.shaping,
                    wrapping: look.wrapping,
                }) {
                    text::Difference::None => return state.paragraph.min_bounds(),
                    text::Difference::Bounds => state.paragraph.resize(look.bounds),
                    text::Difference::Shape => state.paragraph = Paragraph::with_spans(look),
                }
                if state.plain.is_some() {
                    state.plain = Some(state.without_colors());
                }
            }
            state.paragraph.min_bounds()
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<PassageState>();
        let shown: String = self.spans.iter().map(|span| span.text.as_ref()).collect();
        operation.text(None, layout.bounds(), &shown);
        operation.custom(None, layout.bounds(), state);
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
        _viewport: &Rectangle,
    ) {
        if !matches!(event, Event::Mouse(_)) {
            return;
        }
        let state = tree.state.downcast_mut::<PassageState>();
        let hovered = cursor
            .position_in(layout.bounds())
            .and_then(|at| state.link_at(at));
        if state.hovered != hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            mouse::Interaction::default()
        } else if tree.state.downcast_ref::<PassageState>().hovered.is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Text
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
        let bounds = layout.bounds();
        let Some(visible) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<PassageState>();
        let origin = bounds.position() - Point::ORIGIN;
        let color = self.color.unwrap_or(style.text_color);
        let fill = |renderer: &mut iced::Renderer, bounds, border, background| {
            let quad = renderer::Quad {
                bounds,
                border,
                ..renderer::Quad::default()
            };
            renderer.fill_quad(quad, background);
        };
        for (i, span) in self.spans.iter().enumerate() {
            let underline = span.underline || state.hovered == Some(i);
            if span.highlight.is_none() && !underline && !span.strikethrough {
                continue;
            }
            let areas = state.paragraph.span_bounds(i);
            if let Some(highlight) = span.highlight {
                for area in &areas {
                    let area = area.expand(span.padding) + origin;
                    fill(renderer, area, highlight.border, highlight.background);
                }
            }
            let ink = span.color.unwrap_or(color);
            for area in &areas {
                let mut rule = |down: f32| {
                    let rule = Rectangle {
                        y: area.y + area.height * down,
                        height: 1.0,
                        ..*area
                    };
                    fill(
                        renderer,
                        rule + origin,
                        iced::Border::default(),
                        iced::Background::Color(ink),
                    );
                };
                if underline {
                    rule(0.88);
                }
                if span.strikethrough {
                    rule(0.5);
                }
            }
        }
        renderer.fill_paragraph(&state.paragraph, bounds.position(), color, visible);
        let Some(plain) = &state.plain else {
            return;
        };
        for area in state.selected_areas() {
            let Some(clip) = (area + origin).intersection(&visible) else {
                continue;
            };
            renderer.with_layer(clip, |renderer| {
                fill(
                    renderer,
                    clip,
                    iced::Border::default(),
                    iced::Background::Color(self.colors.0),
                );
                renderer.fill_paragraph(plain, bounds.position(), self.colors.1, clip);
            });
        }
    }
}

impl<'a, M: 'a> From<Passage> for Element<'a, M> {
    fn from(passage: Passage) -> Self {
        Element::new(passage)
    }
}

/// Visits every passage of an area in reading order, with its bounds as the
/// pointer meets them (a passage may be in something scrolled).
struct Visit<'f> {
    each: &'f mut (dyn FnMut(&mut PassageState, Rectangle) + Send),
    scrolled: Vector,
    /// How far the scrollable whose content comes next is scrolled.
    next: Vector,
}

impl Operation for Visit<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let outer = self.scrolled;
        self.scrolled = outer + std::mem::replace(&mut self.next, Vector::ZERO);
        operate(self);
        self.scrolled = outer;
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.next = translation;
    }

    fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        if let Some(passage) = state.downcast_mut::<PassageState>() {
            (self.each)(passage, bounds - self.scrolled);
        }
    }
}

/// A passage of the area and a place in it.
type Spot = (usize, Place);

pub struct SelectArea<'a, M> {
    content: Element<'a, M>,
    on_copy: fn(String) -> M,
    on_link: fn(Uri) -> M,
}

/// Makes the text of the [`passage`]s in `content` selectable as one. ⌘C on
/// a selection sends `on_copy`, a click on a link `on_link`.
pub fn select_area<'a, M>(
    content: impl Into<Element<'a, M>>,
    on_copy: fn(String) -> M,
    on_link: fn(Uri) -> M,
) -> SelectArea<'a, M> {
    SelectArea {
        content: content.into(),
        on_copy,
        on_link,
    }
}

impl<M> std::fmt::Debug for SelectArea<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectArea").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct AreaState {
    /// Where the selection started and where it is now.
    selection: Option<(Spot, Spot)>,
    dragging: bool,
    last_click: Option<mouse::Click>,
}

impl AreaState {
    fn selected(&self) -> Option<(Spot, Spot)> {
        self.selection
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|(from, to)| from != to)
    }
}

/// How far `at` is from `bounds`: rows first, then along the row.
fn distance(bounds: Rectangle, at: Point) -> (f32, f32) {
    let beyond = |at: f32, start: f32, length: f32| (start - at).max(at - start - length).max(0.0);
    (
        beyond(at.y, bounds.y, bounds.height),
        beyond(at.x, bounds.x, bounds.width),
    )
}

impl<M> SelectArea<'_, M> {
    fn visit(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        mut each: impl FnMut(&mut PassageState, Rectangle) + Send,
    ) {
        let mut visit = Visit {
            each: &mut each,
            scrolled: Vector::ZERO,
            next: Vector::ZERO,
        };
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut visit);
    }

    /// The spot nearest to `at`.
    fn spot_at(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        at: Point,
    ) -> Option<Spot> {
        let mut nearest: Option<((f32, f32), Spot)> = None;
        let mut i = 0;
        self.visit(tree, layout, renderer, |passage, bounds| {
            let away = distance(bounds, at);
            if nearest.is_none_or(|(least, _)| away < least) {
                let inside = Point::new(at.x - bounds.x, at.y - bounds.y);
                nearest = Some((away, (i, passage.place_at(inside))));
            }
            i += 1;
        });
        nearest.map(|(_, spot)| spot)
    }

    /// Has every passage draw its part of the selection.
    fn show(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer) {
        let selected = tree.state.downcast_ref::<AreaState>().selected();
        let mut i = 0;
        self.visit(tree, layout, renderer, |passage, _| {
            let part = selected
                .filter(|(from, to)| (from.0..=to.0).contains(&i))
                .map(|(from, to)| {
                    let start = if i == from.0 { from.1 } else { (0, 0) };
                    let end = if i == to.0 { to.1 } else { passage.end() };
                    (start, end)
                });
            passage.select(part);
            i += 1;
        });
    }

    fn selected_text(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
    ) -> Option<String> {
        let mut copied: Option<String> = None;
        let mut last = Rectangle::default();
        self.visit(tree, layout, renderer, |passage, bounds| {
            let Some(part) = passage.selected_text() else {
                return;
            };
            copied = Some(match copied.take() {
                Some(before) if beside(last, bounds) => format!("{before}\t{part}"),
                Some(before) => format!("{before}\n{part}"),
                None => part,
            });
            last = bounds;
        });
        copied.filter(|text| !text.is_empty())
    }

    /// The double-clicked word, or the triple-clicked line.
    fn around(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        spot: Spot,
        kind: mouse::click::Kind,
    ) -> (Spot, Spot) {
        let (wanted, (line, index)) = spot;
        let mut range = (index, index);
        let mut i = 0;
        self.visit(tree, layout, renderer, |passage, _| {
            if i == wanted {
                let text = passage.line(line);
                range = match kind {
                    mouse::click::Kind::Single => (index, index),
                    mouse::click::Kind::Double => word_at(text, index),
                    mouse::click::Kind::Triple => (0, text.len()),
                };
            }
            i += 1;
        });
        ((wanted, (line, range.0)), (wanted, (line, range.1)))
    }

    fn link_at(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        at: Point,
    ) -> Option<Uri> {
        let mut link = None;
        self.visit(tree, layout, renderer, |passage, bounds| {
            if bounds.contains(at) {
                let inside = Point::new(at.x - bounds.x, at.y - bounds.y);
                let span = passage.link_at(inside).and_then(|i| passage.spans.get(i));
                link = span.and_then(|span| span.link.clone());
            }
        });
        link
    }
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for SelectArea<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<AreaState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(AreaState::default())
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

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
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
        let had = tree.state.downcast_ref::<AreaState>().selection.is_some();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let over = layout
                    .bounds()
                    .intersection(viewport)
                    .and_then(|visible| cursor.position_over(visible))
                    .filter(|_| *button == mouse::Button::Left && !shell.is_event_captured());
                let spot = over.and_then(|at| self.spot_at(tree, layout, renderer, at));
                let Some((at, spot)) = over.zip(spot) else {
                    if had {
                        let state = tree.state.downcast_mut::<AreaState>();
                        state.selection = None;
                        state.dragging = false;
                        self.show(tree, layout, renderer);
                        shell.request_redraw();
                    }
                    return;
                };
                let state = tree.state.downcast_mut::<AreaState>();
                let click = mouse::Click::new(at, mouse::Button::Left, state.last_click);
                state.last_click = Some(click);
                state.dragging = click.kind() == mouse::click::Kind::Single;
                let range = self.around(tree, layout, renderer, spot, click.kind());
                tree.state.downcast_mut::<AreaState>().selection = Some(range);
                self.show(tree, layout, renderer);
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
                if tree.state.downcast_ref::<AreaState>().dragging =>
            {
                // Past the edge of what scrolls, the cursor only hovers.
                let at = cursor.land().position();
                let spot = at.and_then(|at| self.spot_at(tree, layout, renderer, at));
                let state = tree.state.downcast_mut::<AreaState>();
                if let Some(((from, to), spot)) = state.selection.zip(spot)
                    && to != spot
                {
                    state.selection = Some((from, spot));
                    self.show(tree, layout, renderer);
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let state = tree.state.downcast_mut::<AreaState>();
                if !std::mem::take(&mut state.dragging) || state.selected().is_some() {
                    return;
                }
                state.selection = None;
                // Pressed and let go in one place: a click.
                let at = cursor.position_over(layout.bounds());
                let link = at.and_then(|at| self.link_at(tree, layout, renderer, at));
                if let Some(link) = link {
                    shell.publish((self.on_link)(link));
                }
            }
            Event::Window(window::Event::Unfocused) => {
                tree.state.downcast_mut::<AreaState>().dragging = false;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                ..
            }) if had && !shell.is_event_captured() => {
                if modifiers.command() && key.to_latin(*physical_key) == Some('c') {
                    if let Some(text) = self.selected_text(tree, layout, renderer) {
                        shell.publish((self.on_copy)(text));
                        shell.capture_event();
                    }
                } else if !is_modifier(key) {
                    let state = tree.state.downcast_mut::<AreaState>();
                    state.selection = None;
                    state.dragging = false;
                    self.show(tree, layout, renderer);
                    shell.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<AreaState>();
        if state.dragging && state.selected().is_some() {
            return mouse::Interaction::Text;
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: 'a> From<SelectArea<'a, M>> for Element<'a, M> {
    fn from(area: SelectArea<'a, M>) -> Self {
        Element::new(area)
    }
}

/// Whether `next` stands beside `last`, as cells of a table do. Lines under
/// each other touch, and rounding can let them overlap by a hair.
fn beside(last: Rectangle, next: Rectangle) -> bool {
    let shared = last.y + last.height - next.y;
    shared > last.height.min(next.height) / 2.0
}

#[cfg(test)]
mod tests {
    use iced::widget::{button, column, container, row, scrollable, space, span, text};
    use iced_test::Simulator;
    use iced_test::simulator::press_key;

    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    enum Said {
        Copied(String),
        Followed(String),
        Pressed,
    }

    type Shown<'a> = Simulator<'a, Said, iced::Theme, iced::Renderer>;

    fn words<'a>(spans: impl Into<Spans>) -> Element<'a, Said> {
        let colors = (Color::BLACK, Color::WHITE);
        passage(spans.into(), 16.0, Font::MONOSPACE, colors).into()
    }

    fn line<'a>(content: &'static str) -> Element<'a, Said> {
        words([span(content)])
    }

    fn show<'a>(content: impl Into<Element<'a, Said>>) -> Shown<'a> {
        let area = select_area(content, Said::Copied, Said::Followed);
        iced_test::simulator(container(area).width(400))
    }

    fn bounds(ui: &mut Shown<'_>, content: &str) -> Rectangle {
        ui.find(content.to_owned()).expect("shown").bounds()
    }

    fn start(ui: &mut Shown<'_>, content: &str) -> Point {
        let b = bounds(ui, content);
        Point::new(b.x + 1.0, b.center_y())
    }

    fn end(ui: &mut Shown<'_>, content: &str) -> Point {
        let b = bounds(ui, content);
        Point::new(b.x + b.width - 1.0, b.center_y())
    }

    fn mouse_to(ui: &mut Shown<'_>, at: Point, event: Option<mouse::Event>) {
        ui.point_at(at);
        let moved = Event::Mouse(mouse::Event::CursorMoved { position: at });
        let _ = ui.simulate(std::iter::once(moved).chain(event.map(Event::Mouse)));
    }

    fn drag(ui: &mut Shown<'_>, from: Point, to: Point) {
        let left = mouse::Button::Left;
        mouse_to(ui, from, Some(mouse::Event::ButtonPressed(left)));
        mouse_to(ui, to, None);
        mouse_to(ui, to, Some(mouse::Event::ButtonReleased(left)));
    }

    fn copy(ui: &mut Shown<'_>) {
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            physical_key,
            location,
            text,
            repeat,
            ..
        }) = press_key(keyboard::Key::Character("c".into()), None)
        else {
            unreachable!("a key press");
        };
        let _ = ui.simulate([Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            physical_key,
            location,
            modifiers: keyboard::Modifiers::COMMAND,
            text,
            repeat,
        })]);
    }

    fn said(ui: Shown<'_>) -> Vec<Said> {
        ui.into_messages().collect()
    }

    fn copied(text: &str) -> Vec<Said> {
        vec![Said::Copied(text.to_owned())]
    }

    #[test]
    fn a_drag_copies_across_passages_and_leaves_out_what_is_between() {
        let mut ui = show(column![
            line("first one"),
            text("ann · 2h"),
            line("한글 문장"),
            line("last one"),
        ]);
        let (from, to) = (start(&mut ui, "first one"), end(&mut ui, "last one"));
        drag(&mut ui, from, to);
        copy(&mut ui);
        // Upwards is the same.
        drag(&mut ui, to, from);
        copy(&mut ui);
        let all = "first one\n한글 문장\nlast one";
        assert_eq!(said(ui), [copied(all), copied(all)].concat());
    }

    #[test]
    fn a_drag_copies_only_the_letters_it_covers() {
        let mut ui = show(line("abcdefghij"));
        let b = bounds(&mut ui, "abcdefghij");
        let at = |i: f32| Point::new(b.x + b.width / 10.0 * i, b.center_y());
        drag(&mut ui, at(2.1), at(5.1));
        copy(&mut ui);
        assert_eq!(said(ui), copied("cde"));
    }

    #[test]
    fn lines_of_one_passage_are_copied_as_lines() {
        let content = "one\n\nthree";
        let mut ui = show(line(content));
        let b = bounds(&mut ui, content);
        let to = Point::new(b.x + b.width - 1.0, b.y + b.height - 2.0);
        drag(&mut ui, Point::new(b.x + 1.0, b.y + 2.0), to);
        copy(&mut ui);
        assert_eq!(said(ui), copied(content));
    }

    #[test]
    fn cells_side_by_side_are_copied_with_a_tab() {
        let mut ui = show(row![line("left"), space().width(20), line("right")]);
        let (from, to) = (start(&mut ui, "left"), end(&mut ui, "right"));
        drag(&mut ui, from, to);
        copy(&mut ui);
        assert_eq!(said(ui), copied("left\tright"));
    }

    #[test]
    fn lines_that_overlap_by_a_hair_are_not_cells() {
        let at = |y, height| Rectangle {
            x: 0.0,
            y,
            width: 100.0,
            height,
        };
        assert!(!beside(at(10.0, 16.9), at(26.899_998, 16.9)));
        assert!(!beside(at(10.0, 16.9), at(26.9, 16.9)));
        assert!(beside(at(10.0, 16.9), at(10.0, 16.9)));
        assert!(beside(at(10.0, 16.9), at(10.0, 50.7)), "a taller cell");
    }

    #[test]
    fn two_clicks_pick_a_word_and_three_the_line() {
        let mut ui = show(line("one two_2 three"));
        let b = bounds(&mut ui, "one two_2 three");
        let at = Point::new(b.x + b.width * 0.4, b.center_y());
        drag(&mut ui, at, at);
        drag(&mut ui, at, at);
        copy(&mut ui);
        drag(&mut ui, at, at);
        copy(&mut ui);
        let line = copied("one two_2 three");
        assert_eq!(said(ui), [copied("two_2"), line].concat());
    }

    #[test]
    fn a_click_or_another_key_drops_the_selection() {
        let mut ui = show(line("some words"));
        let (from, to) = (start(&mut ui, "some words"), end(&mut ui, "some words"));
        drag(&mut ui, from, to);
        let _ = ui.tap_key(keyboard::key::Named::Escape);
        copy(&mut ui);
        drag(&mut ui, from, to);
        // Far from the last press, so not a second click.
        drag(&mut ui, to, to);
        copy(&mut ui);
        assert_eq!(said(ui), []);
    }

    #[test]
    fn a_link_is_followed_by_a_click_and_not_by_a_drag() {
        let link = span("the docs").link("https://example.com".to_owned());
        let mut ui = show(words([span("see "), link]));
        let (from, on) = (start(&mut ui, "see the docs"), end(&mut ui, "see the docs"));
        drag(&mut ui, from, on);
        copy(&mut ui);
        drag(&mut ui, on, on);
        let followed = Said::Followed("https://example.com".to_owned());
        assert_eq!(said(ui), [copied("see the docs"), vec![followed]].concat());
    }

    #[test]
    fn a_button_between_passages_keeps_its_click() {
        let mut ui = show(column![
            line("words"),
            button(text("reply")).on_press(Said::Pressed),
        ]);
        let _ = ui.click("reply").expect("shown");
        copy(&mut ui);
        assert_eq!(said(ui), [Said::Pressed]);
    }

    #[test]
    fn a_passage_in_something_scrolled_is_found_where_it_is_seen() {
        let bar = scrollable::Direction::Horizontal(scrollable::Scrollbar::new());
        let id = Id::unique();
        let code = passage(
            Arc::from([span("0123456789".repeat(20))]),
            16.0,
            Font::MONOSPACE,
            (Color::BLACK, Color::WHITE),
        )
        .wrapping(text::Wrapping::None);
        let content: Element<'_, Said> = scrollable(code).id(id).direction(bar).width(200).into();
        let mut ui = show(content);
        let at = Point::new(10.0, 5.0);
        ui.point_at(at);
        let letter = {
            let whole = bounds(&mut ui, &"0123456789".repeat(20));
            whole.width / 200.0
        };
        let delta = mouse::ScrollDelta::Pixels {
            x: -letter * 13.0,
            y: 0.0,
        };
        let _ = ui.simulate([Event::Mouse(mouse::Event::WheelScrolled { delta })]);
        drag(
            &mut ui,
            Point::new(letter * 0.1, 5.0),
            Point::new(letter * 4.1, 5.0),
        );
        copy(&mut ui);
        assert_eq!(said(ui), copied("3456"));
    }
}
