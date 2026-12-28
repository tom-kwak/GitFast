//! Virtualized list with horizontal scrolling.
//!
//! - Only rows inside the viewport (plus a margin) are built, so lists of
//!   thousands of commits or diff lines cost the same as a screenful. iced
//!   rebuilds the whole view on every message; without this a single click
//!   on a long history re-created thousands of widgets.
//! - Rows are as wide as the widest content (measured in monospace columns
//!   by the caller) or the viewport, whichever is larger, and the list
//!   scrolls sideways when content is wider — nothing wraps or gets cut.

use std::ops::Range;
use std::rc::Rc;

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::widget::{Column, container, responsive, row, scrollable, sensor, space};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use super::reorder::Reorder;

/// Reports a row dragged from one index to another (see
/// [`virtual_list_reorder`]).
type OnReorder<'a, M> = Rc<dyn Fn(usize, usize) -> M + 'a>;

/// Rows built beyond each edge of the viewport, so fast scrolling does not
/// show blank space for a frame.
const OVERSCAN: usize = 10;
/// Assumed viewport height before the first scroll event reports the real one.
const INITIAL_HEIGHT: f32 = 1400.0;
/// Room for the vertical scrollbar.
pub const SCROLLBAR: f32 = 8.0;

/// Scroll position reported by the list (kept in the feature's state).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ScrollPos {
    pub offset: f32,
    /// How far it is scrolled sideways.
    pub across: f32,
    pub height: f32,
    /// Height of everything in the list (0 until the first scroll).
    pub content: f32,
}

impl ScrollPos {
    pub fn from_viewport(v: scrollable::Viewport) -> Self {
        Self {
            offset: v.absolute_offset().y,
            across: v.absolute_offset().x,
            height: v.bounds().height,
            content: v.content_bounds().height,
        }
    }

    /// Whether the viewport is within `margin` pixels of the list's end.
    pub fn near_end(&self, margin: f32) -> bool {
        self.content > 0.0 && self.offset + self.height >= self.content - margin
    }

    /// Indices of the rows to build.
    pub fn visible(&self, total: usize, row_height: f32) -> Range<usize> {
        if total == 0 || row_height <= 0.0 {
            return 0..0;
        }
        let height = if self.height > 0.0 {
            self.height
        } else {
            INITIAL_HEIGHT
        };
        // Truncation is intended: these are row indices.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let first = (self.offset.max(0.0) / row_height) as usize;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let count = (height / row_height).ceil() as usize;
        let start = first.saturating_sub(OVERSCAN).min(total);
        let end = (first + count + OVERSCAN).min(total);
        start..end.max(start)
    }

    /// [`Self::visible`] for rows that start `top` pixels down the list.
    fn visible_from(&self, top: f32, total: usize, row_height: f32) -> Range<usize> {
        let height = if self.height > 0.0 {
            self.height
        } else {
            INITIAL_HEIGHT
        };
        // Truncation is intended: these are row indices.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let row = |y: f32| ((y - top) / row_height).clamp(0.0, total as f32) as usize;
        let start = row(self.offset).saturating_sub(OVERSCAN);
        let end = (row(self.offset + height) + 1 + OVERSCAN).min(total);
        start..end
    }
}

/// Where the rows of a list begin and end when each has a height of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Heights {
    /// The top of every row, and the end of the last.
    tops: Vec<f32>,
}

impl Heights {
    pub fn new(heights: impl IntoIterator<Item = f32>) -> Self {
        let mut end = 0.0;
        let ends = heights.into_iter().map(|height| {
            end += height;
            end
        });
        Self {
            tops: std::iter::once(0.0).chain(ends).collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.tops.len() - 1
    }

    /// Where row `i` begins (`len`: where the last ends).
    pub fn top(&self, i: usize) -> f32 {
        self.tops[i.min(self.len())]
    }

    pub fn height(&self, i: usize) -> f32 {
        self.top(i + 1) - self.top(i)
    }

    /// Indices of the rows to build at `pos`, as [`ScrollPos::visible`].
    fn visible(&self, pos: ScrollPos) -> Range<usize> {
        let seen = if pos.height > 0.0 {
            pos.height
        } else {
            INITIAL_HEIGHT
        };
        let offset = pos.offset.max(0.0);
        let ends = &self.tops[1..];
        let first = ends.partition_point(|end| *end <= offset);
        let end = self.tops[..self.len()].partition_point(|top| *top < offset + seen);
        let start = first.saturating_sub(OVERSCAN);
        start..(end + OVERSCAN).min(self.len()).max(start)
    }
}

/// How tall the rows of a list are.
#[derive(Clone, Copy)]
enum Rows<'a> {
    Even(f32),
    Each(&'a Heights),
}

impl Rows<'_> {
    fn top(self, i: usize) -> f32 {
        match self {
            #[allow(clippy::cast_precision_loss)]
            Self::Even(height) => i as f32 * height,
            Self::Each(heights) => heights.top(i),
        }
    }

    fn height(self, i: usize) -> f32 {
        match self {
            Self::Even(height) => height,
            Self::Each(heights) => heights.height(i),
        }
    }
}

/// What stands between the rows of a list: each piece under one row, as
/// wide as the viewport and as tall as it needs.
pub struct Between<'a, M> {
    /// The row each piece stands under, first to last.
    pub after: Vec<usize>,
    /// How tall each was when last drawn, as `on_height` reported it.
    pub heights: &'a [f32],
    pub render: Box<dyn Fn(usize) -> Element<'a, M> + 'a>,
    pub on_height: Rc<dyn Fn(usize, f32) -> M + 'a>,
}

/// A [`virtual_list`] with other things between its rows. Those are all
/// built, on screen or not: their height is known only then.
#[allow(clippy::too_many_arguments)]
pub fn virtual_list_between<'a, M: 'a>(
    id: &'static str,
    total: usize,
    row_height: f32,
    content_width: f32,
    pos: ScrollPos,
    render: impl Fn(usize) -> Element<'a, M> + 'a,
    on_scroll: impl Fn(ScrollPos) -> M + Clone + 'a,
    between: Between<'a, M>,
) -> Element<'a, M> {
    responsive(move |size| {
        let seen = size.width - SCROLLBAR;
        let width = content_width.max(seen);
        let mut pieces = Column::new().width(Length::Fixed(width));
        let (mut top, mut start) = (0.0, 0);
        let rows = |start: usize, end: usize, top: f32| {
            let count = end - start;
            let range = pos.visible_from(top, count, row_height);
            let render = |i| render(start + i);
            let size = Rows::Even(row_height);
            virtual_rows(count, size, Length::Fixed(width), range, render, None)
        };
        for (n, after) in between.after.iter().enumerate() {
            let end = (after + 1).min(total).max(start);
            #[allow(clippy::cast_precision_loss)]
            let tall = (end - start) as f32 * row_height;
            let on_height = between.on_height.clone();
            // It stays in view however far the rows are scrolled sideways.
            let piece = row![
                space().width(Length::Fixed(pos.across.min(width - seen))),
                container((between.render)(n)).width(Length::Fixed(seen)),
            ];
            pieces = pieces
                .push(rows(start, end, top))
                .push(sensor(piece).on_resize(move |size| on_height(n, size.height)));
            top += tall + between.heights.get(n).copied().unwrap_or_default();
            start = end;
        }
        pieces = pieces.push(rows(start, total, top));
        let on_scroll = on_scroll.clone();
        let bar = || scrollable::Scrollbar::new().width(6).scroller_width(6);
        scrollable(pieces)
            .id(id)
            .direction(scrollable::Direction::Both {
                vertical: bar(),
                horizontal: bar(),
            })
            .on_scroll(move |v| on_scroll(ScrollPos::from_viewport(v)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    })
    .into()
}

/// Builds the list. `render(i)` creates row `i`; `on_scroll` reports the
/// new position so the owner can store it and re-render. `content_width` is
/// the width the widest row needs.
#[allow(clippy::too_many_arguments)]
pub fn virtual_list<'a, M: 'a>(
    id: &'static str,
    total: usize,
    row_height: f32,
    content_width: f32,
    pos: ScrollPos,
    render: impl Fn(usize) -> Element<'a, M> + 'a,
    on_scroll: impl Fn(ScrollPos) -> M + Clone + 'a,
) -> Element<'a, M> {
    virtual_list_with_rail(
        id,
        total,
        row_height,
        content_width,
        pos,
        render,
        on_scroll,
        scrollable::Scrollbar::new().width(6).scroller_width(6),
    )
}

/// Allows code comparisons to use a wider horizontal scroll handle.
#[allow(clippy::too_many_arguments)]
pub fn virtual_list_with_rail<'a, M: 'a>(
    id: &'static str,
    total: usize,
    row_height: f32,
    content_width: f32,
    pos: ScrollPos,
    render: impl Fn(usize) -> Element<'a, M> + 'a,
    on_scroll: impl Fn(ScrollPos) -> M + Clone + 'a,
    horizontal: scrollable::Scrollbar,
) -> Element<'a, M> {
    responsive(move |size| {
        let width = Length::Fixed(content_width.max(size.width - SCROLLBAR));
        let range = pos.visible(total, row_height);
        let rows = virtual_rows(total, Rows::Even(row_height), width, range, &render, None);
        let on_scroll = on_scroll.clone();
        scrollable(rows)
            .id(id)
            .direction(scrollable::Direction::Both {
                vertical: scrollable::Scrollbar::new().width(6).scroller_width(6),
                horizontal,
            })
            .on_scroll(move |v| on_scroll(ScrollPos::from_viewport(v)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    })
    .into()
}

/// A vertical list whose rows each have a height of their own and can be
/// dragged into another order, like the tabs (see [`Reorder`]):
/// `on_reorder(from, to)` reports a row let go
/// at another place, by row index. Only the rows built (those on screen)
/// take part, and the list does not scroll while one is held.
pub fn virtual_list_reorder<'a, M: 'a>(
    id: &'static str,
    heights: Heights,
    pos: ScrollPos,
    render: impl Fn(usize) -> Element<'a, M> + 'a,
    on_scroll: impl Fn(ScrollPos) -> M + Clone + 'a,
    on_reorder: impl Fn(usize, usize) -> M + 'a,
) -> Element<'a, M> {
    let on_reorder: OnReorder<'a, M> = Rc::new(on_reorder);
    responsive(move |size| {
        let rows = virtual_rows(
            heights.len(),
            Rows::Each(&heights),
            Length::Fixed(size.width - SCROLLBAR),
            heights.visible(pos),
            &render,
            Some(on_reorder.clone()),
        );
        let on_scroll = on_scroll.clone();
        let bar = || scrollable::Scrollbar::new().width(6).scroller_width(6);
        scrollable(rows)
            .id(id)
            .direction(scrollable::Direction::Both {
                vertical: bar(),
                horizontal: bar(),
            })
            .on_scroll(move |v| on_scroll(ScrollPos::from_viewport(v)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    })
    .into()
}

/// A fixed-width gutter that scrolls vertically with its adjacent lists.
#[allow(clippy::too_many_arguments)]
pub fn virtual_gutter<'a, M: 'a>(
    id: &'static str,
    total: usize,
    row_height: f32,
    width: f32,
    pos: ScrollPos,
    render: impl Fn(usize) -> Element<'a, M>,
    on_scroll: impl Fn(ScrollPos) -> M + 'a,
) -> Element<'a, M> {
    scrollable(virtual_rows(
        total,
        Rows::Even(row_height),
        Length::Fixed(width),
        pos.visible(total, row_height),
        render,
        None,
    ))
    .id(id)
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::hidden(),
    ))
    .on_scroll(move |v| on_scroll(ScrollPos::from_viewport(v)))
    .width(Length::Fixed(width))
    .height(Length::Fill)
    .into()
}

/// A vertical-only list whose rows fill the width. `on_scroll` also gets
/// the list's width. Rows that pan sideways
/// do it themselves (see [`crate::widgets::shift`]), so several columns can
/// share this one vertical scroll.
pub fn virtual_column<'a, M: 'a>(
    id: &'static str,
    total: usize,
    row_height: f32,
    pos: ScrollPos,
    render: impl Fn(usize) -> Element<'a, M>,
    on_scroll: impl Fn(ScrollPos, f32) -> M + 'a,
    vertical: scrollable::Scrollbar,
) -> Element<'a, M> {
    scrollable(virtual_rows(
        total,
        Rows::Even(row_height),
        Length::Fill,
        pos.visible(total, row_height),
        render,
        None,
    ))
    .id(id)
    .direction(scrollable::Direction::Vertical(vertical))
    .on_scroll(move |v| on_scroll(ScrollPos::from_viewport(v), v.bounds().width))
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn virtual_rows<'a, M: 'a>(
    total: usize,
    size: Rows<'_>,
    width: Length,
    range: Range<usize>,
    render: impl Fn(usize) -> Element<'a, M>,
    on_reorder: Option<OnReorder<'a, M>>,
) -> Element<'a, M> {
    let rows = range.clone().map(|i| {
        container(render(i))
            .height(Length::Fixed(size.height(i)))
            .width(width)
            .clip(true)
            .into()
    });
    let mut children = Vec::with_capacity(range.len() + 2);
    children.push(space().height(Length::Fixed(size.top(range.start))).into());
    let reorder = on_reorder.is_some();
    if let Some(on_reorder) = on_reorder {
        // The rows sit in one widget that moves them; it reports places
        // within the rows built, which start at `range.start`.
        let start = range.start;
        children.push(
            Reorder::column(rows.collect())
                .on_drop(move |from, to| on_reorder(start + from, start + to))
                .into(),
        );
    } else {
        children.extend(rows);
    }
    let below = size.top(total) - size.top(range.end);
    children.push(space().height(Length::Fixed(below)).into());
    // Column::push skips zero-height spacers, but their slots are fixed.
    let column = Column::from_vec(children).width(width);
    Element::new(VisibleRows {
        range,
        reorder,
        column,
    })
}

/// Keep each visible row's widget state (including text layout) attached
/// to its row index as the viewport shifts. The column holds a spacer at
/// each end, so actual rows always begin at child index one; with
/// `reorder` they are the children of the column's middle child instead.
struct VisibleRows<'a, M> {
    range: Range<usize>,
    reorder: bool,
    column: Column<'a, M>,
}

struct VisibleRange(Range<usize>);

/// `children` are the states of the rows in `previous`; afterwards they
/// are those of `next`, the rows of both kept and empty ones for the new.
fn reconcile_rows(children: &mut Vec<Tree>, previous: &Range<usize>, next: &Range<usize>) {
    struct NewRow;

    let mut old = std::mem::take(children)
        .into_iter()
        .skip(next.start.saturating_sub(previous.start));
    children.reserve(next.len());
    children.extend(next.clone().map(|index| {
        if previous.contains(&index) {
            old.next().expect("overlapping row")
        } else {
            Tree {
                tag: tree::Tag::of::<NewRow>(),
                ..Tree::empty()
            }
        }
    }));
}

/// [`reconcile_rows`] for a column with a spacer at each end.
fn reconcile_row_states(children: &mut Vec<Tree>, previous: &Range<usize>, next: &Range<usize>) {
    let bottom = children.pop().expect("bottom spacer");
    let mut rows = children.split_off(1);
    reconcile_rows(&mut rows, previous, next);
    children.append(&mut rows);
    children.push(bottom);
}

impl<M> Widget<M, Theme, Renderer> for VisibleRows<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<VisibleRange>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(VisibleRange(self.range.clone()))
    }

    fn children(&self) -> Vec<Tree> {
        self.column.children()
    }

    fn diff(&self, tree: &mut Tree) {
        let previous = &mut tree.state.downcast_mut::<VisibleRange>().0;
        if *previous != self.range {
            if !self.reorder {
                reconcile_row_states(&mut tree.children, previous, &self.range);
            } else if let Some(rows) = tree.children.get_mut(1)
                && rows.children.len() == previous.len()
            {
                reconcile_rows(&mut rows.children, previous, &self.range);
            }
            *previous = self.range.clone();
        }
        self.column.diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.column.size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.column.layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.column.operate(tree, layout, renderer, operation);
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
        self.column.update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        self.column
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        self.column
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.column
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

/// Display width of `s` in monospace columns: East Asian wide characters
/// (Hangul, CJK, full-width forms) take two columns.
pub fn columns(s: &str) -> usize {
    s.chars().map(char_columns).sum()
}

/// Display width of one character: see [`columns`].
pub fn char_columns(c: char) -> usize {
    let u = u32::from(c);
    let wide = matches!(u,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x20000..=0x3FFFD);
    if wide { 2 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_under_a_tall_piece_are_built_where_it_ends() {
        let pos = ScrollPos {
            offset: 1000.0,
            height: 200.0,
            ..ScrollPos::default()
        };
        // 100 rows of 10 pixels from 900 on: the 10th is at the top.
        assert_eq!(pos.visible_from(900.0, 100, 10.0), 0..41);
        assert_eq!(pos.visible_from(500.0, 100, 10.0), 40..81);
        // Past the view and before it: only what a quick scroll may show.
        assert_eq!(pos.visible_from(5000.0, 100, 10.0), 0..11);
        assert_eq!(pos.visible_from(0.0, 20, 10.0), 10..20);
    }

    #[test]
    fn visible_range_follows_the_viewport() {
        let pos = ScrollPos {
            offset: 2000.0,
            height: 400.0,
            ..ScrollPos::default()
        };
        // Rows of 20px: first visible is 100, 20 rows fit.
        assert_eq!(pos.visible(10_000, 20.0), 90..130);
        assert_eq!(pos.visible(105, 20.0), 90..105, "clamped to the end");
        assert_eq!(ScrollPos::default().visible(0, 20.0), 0..0);
    }

    #[test]
    fn rows_of_different_heights_are_built_where_they_are() {
        // Every third row is ten times as tall: 120 pixels for three.
        let heights = Heights::new((0..300).map(|i| if i % 3 == 0 { 100.0 } else { 10.0 }));
        assert_eq!(heights.len(), 300);
        assert_eq!((heights.top(3), heights.height(3)), (120.0, 100.0));
        assert_eq!(heights.top(300), 12_000.0);
        let at = |offset| {
            heights.visible(ScrollPos {
                offset,
                height: 240.0,
                ..ScrollPos::default()
            })
        };
        assert_eq!(at(0.0), 0..16);
        assert_eq!(at(6_000.0), 140..166);
        assert_eq!(at(11_760.0), 284..300, "clamped to the end");
        assert_eq!(at(99_999.0), 290..300, "scrolled past a list that shrank");
        assert_eq!(Heights::new([]).visible(ScrollPos::default()), 0..0);
    }

    #[test]
    fn before_first_scroll_assumes_a_screenful() {
        let r = ScrollPos::default().visible(10_000, 20.0);
        assert_eq!(r.start, 0);
        assert!(r.end >= 70 && r.end < 200, "{r:?}");
    }

    #[test]
    fn preserves_row_state_when_the_visible_range_moves_or_resizes() {
        fn state(index: usize) -> Tree {
            Tree {
                state: tree::State::new(index),
                ..Tree::empty()
            }
        }

        let previous = 5..10;
        for next in [3..8, 7..12, 6..9, 4..11, 20..24, 0..0] {
            let mut children: Vec<_> = std::iter::once(state(0))
                .chain(previous.clone().map(state))
                .chain(std::iter::once(state(1)))
                .collect();
            reconcile_row_states(&mut children, &previous, &next);
            assert_eq!(children.len(), next.len() + 2);
            assert_eq!(*children[0].state.downcast_ref::<usize>(), 0);
            for (index, child) in next.zip(&children[1..]) {
                if previous.contains(&index) {
                    assert_eq!(*child.state.downcast_ref::<usize>(), index);
                } else {
                    assert!(matches!(child.state, tree::State::None));
                }
            }
            assert_eq!(
                *children
                    .last()
                    .expect("bottom spacer")
                    .state
                    .downcast_ref::<usize>(),
                1
            );
        }
    }

    #[test]
    fn counts_wide_characters_twice() {
        assert_eq!(columns("main"), 4);
        assert_eq!(columns("기능/로그인"), 11);
        assert_eq!(columns("feat: 한글"), 10);
    }
}
