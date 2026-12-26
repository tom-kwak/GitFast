//! The rows of a list of search results, drawn the same in Find in Files
//! and in History's search: headings, file paths, and text with its matches
//! in the accent.
//!
//! `ready` is false while the rows are those of an older query: all of it is
//! dimmed, as they cannot be picked.

use std::ops::Range;

use iced::widget::{Row, button, container, responsive, row};
use iced::{Alignment, Color, Element, Length};

use super::virtual_list::{char_columns, columns};
use super::{code, colored, dim, tip};
use crate::theme::{Tokens, style};

/// Between the parts of a row: mark, name, folder, count.
const GAP: f32 = 8.0;

pub fn row_height(t: &Tokens) -> f32 {
    t.row(1.5)
}

/// One row of the list; the whole of it takes the click.
pub fn result_row<'a, M: Clone + 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    selected: bool,
    on_press: Option<M>,
) -> Element<'a, M> {
    button(
        container(content)
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(row_height(t)))
    .padding(t.pad_x(6.0))
    .style(style::row_button(t, selected))
    .on_press_maybe(on_press)
    .into()
}

/// A row's content behind the mark of the selected one.
pub fn marked_row<'a, M: 'a>(
    t: &Tokens,
    selected: bool,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    row![super::current_mark(t, selected), content.into()]
        .spacing(GAP)
        .align_y(Alignment::Center)
        .into()
}

/// A section's title, where it looked (may be empty) and how much it found.
pub fn heading<'a, M: 'a>(
    t: &Tokens,
    title: &str,
    scope: String,
    count: String,
    ready: bool,
) -> Element<'a, M> {
    let none = iced::widget::text::Wrapping::None;
    let color = if ready { t.accent() } else { t.dim };
    row![
        colored(t, t.title(title), color).wrapping(none),
        dim(t, scope).width(Length::Fill).wrapping(none),
        dim(t, count).wrapping(none),
    ]
    .spacing(GAP)
    .align_y(Alignment::Center)
    .into()
}

/// A file's path: its name, then its folder dimmed. A folder too long for
/// the row loses its front, and the whole path is in a tooltip.
pub fn path<'a, M: 'a>(
    t: &'a Tokens,
    label: &'a str,
    marks: &'a [Range<usize>],
    ready: bool,
) -> Element<'a, M> {
    let split = label.rfind('/').map_or(0, |i| i + 1);
    let (folder, name) = label.split_at(split);
    let accent = if ready { t.accent() } else { t.dim };
    let name_color = if ready { t.branch() } else { t.dim };
    responsive(move |size| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let room = ((size.width - GAP) / t.cols(1)).floor().max(0.0) as usize;
        let room = room.saturating_sub(columns(name));
        let from = cut_front(folder, room);
        let mut shown = Row::new();
        if from > 0 {
            shown = shown.push(code(t, "…").color(t.dim));
        }
        let shown = shown.push(marked(
            t,
            &folder[from..],
            &marks_in(marks, from..split),
            t.dim,
            accent,
        ));
        let name_marks = marks_in(marks, split..label.len());
        let line = row![marked(t, name, &name_marks, name_color, accent), shown].spacing(GAP);
        let line: Element<'a, M> = if from == 0 {
            line.into()
        } else {
            tip(t, line, label.to_owned())
        };
        container(line)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .clip(true)
            .into()
    })
    .into()
}

/// `text` with the parts within `marks` (byte ranges, in order) in
/// `accent`, the rest in `base`.
pub fn marked<'a, M: 'a>(
    t: &Tokens,
    text: &str,
    marks: &[Range<usize>],
    base: Color,
    accent: Color,
) -> Row<'a, M> {
    let piece = |range: Range<usize>, color| {
        code(t, text[range].to_owned())
            .color(color)
            .wrapping(iced::widget::text::Wrapping::None)
    };
    let mut out = Row::new().spacing(0);
    let mut at = 0;
    for mark in marks {
        if mark.start > at {
            out = out.push(piece(at..mark.start, base));
        }
        out = out.push(piece(mark.clone(), accent));
        at = mark.end;
    }
    if at < text.len() {
        out = out.push(piece(at..text.len(), base));
    }
    out
}

/// Where `s` starts when it is cut at the front to `max` columns, one of
/// them for the `…`; 0 when all of it fits.
fn cut_front(s: &str, max: usize) -> usize {
    if columns(s) <= max {
        return 0;
    }
    let mut used = 1;
    s.char_indices()
        .rev()
        .take_while(|&(_, c)| {
            used += char_columns(c);
            used <= max
        })
        .last()
        .map_or(s.len(), |(i, _)| i)
}

/// The parts of `marks` within `part`, counted from its start.
fn marks_in(marks: &[Range<usize>], part: Range<usize>) -> Vec<Range<usize>> {
    marks
        .iter()
        .map(|m| m.start.max(part.start)..m.end.min(part.end))
        .filter(|m| m.start < m.end)
        .map(|m| m.start - part.start..m.end - part.start)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_folder_keeps_its_end() {
        assert_eq!(cut_front("src/app/", 8), 0);
        assert_eq!(
            &"crates/src/app/"[cut_front("crates/src/app/", 9)..],
            "src/app/"
        );
        // Hangul takes two columns.
        assert_eq!(&"가나다/"[cut_front("가나다/", 5)..], "다/");
        assert_eq!(cut_front("src/", 0), 4, "no room: only the `…`");
    }

    #[test]
    fn a_match_across_the_folder_and_the_name_is_marked_in_both() {
        // `app/ma` in `src/app/main.rs`.
        let marks = vec![4..10, 11..12];
        assert_eq!(marks_in(&marks, 0..8).first(), Some(&(4..8)));
        assert_eq!(marks_in(&marks, 8..15), [0..2, 3..4]);
        let cut = marks_in(&marks, 6..8);
        assert_eq!(cut.first(), Some(&(0..2)), "the front was cut");
    }
}
