//! Shared line rendering for the inline and side-by-side layouts.

use crate::theme::space;
use std::ops::Range;

use gf_core::model::LineKind;
use iced::widget::{column, container, mouse_area, row};
use iced::{Color, Element, Length, Padding};

use super::{
    COMPARE_GUTTER, Code, Message, Pane, State, comparison, lines::Line, row_height, scroll_marks,
};
use crate::theme::{Tokens, style};
use crate::widgets::file_search::code_text;
use crate::widgets::pin::pin;
use crate::widgets::selectable_line::{Geometry, selectable_line};
use crate::widgets::virtual_list::{virtual_gutter, virtual_list};
use crate::widgets::{self, dim};

impl State {
    pub(super) fn lines<'a>(&'a self, t: &'a Tokens, code: &'a Code) -> Element<'a, Message> {
        let digits = code.max_line_number.to_string().len().max(3);
        let blame = self.shown_blame();
        let blame_cols = blame.map_or(0, |_| super::blame::BLAME_COLS);
        let now = super::blame::now();
        let list = virtual_list(
            self.place.list(),
            code.inline_len(),
            row_height(t),
            t.cols(blame_cols + digits + code.widest + 5),
            self.scroll,
            move |row| {
                code.inline_line(row).map_or_else(
                    || iced::widget::space().into(),
                    |line| {
                        let index = line.index;
                        let line = self.line_view(t, code, row, Pane::After, Some(digits), line);
                        let line = match blame {
                            Some(blame) => {
                                row![super::blame::cell(t, blame, index, now), line].into()
                            }
                            None => line,
                        };
                        pin(line, t.cols(blame_cols + digits + 3), t.bg)
                    },
                )
            },
            Message::Scrolled,
        );
        let list = if code.scroll_marks.is_empty() {
            list
        } else {
            row![list, scroll_marks::view(t, &code.scroll_marks)].into()
        };
        self.selection_area(list)
    }

    fn line_view<'a>(
        &'a self,
        t: &'a Tokens,
        code: &'a Code,
        row: usize,
        pane: Pane,
        digits: Option<usize>,
        line: Line<'a>,
    ) -> Element<'a, Message> {
        let kind = line.kind;
        let text = code_text(
            t,
            line.text,
            line.spans,
            change_block(t, code.comparison.as_ref(), line.version, line.index, kind),
            self.find.row_hits(row, pane),
        );
        let (content, marker) = row_content(t, digits.map(|d| (d, line.index + 1)), kind, text);
        let code_x = t.cols(digits.unwrap_or(0) + 3);
        let selection = if self.active_pane == pane {
            line.selected(row, &self.selection()).into_iter().collect()
        } else {
            Vec::new()
        };
        selectable_line(
            content,
            line.text,
            Geometry {
                marker_x: code_x - t.char_width(),
                code_x,
                cell: t.char_width(),
                size: t.font_size,
            },
            move |pointer| Message::Pressed(pane, row, pointer),
        )
        .background(style::diff_line_color(t, kind))
        .selected(selection, t.diff_selection, marker)
        .on_drag(self.dragging && self.active_pane == pane, move |pointer| {
            Message::Dragged(pane, row, pointer)
        })
        .into()
    }

    pub(super) fn comparison_view<'a>(
        &'a self,
        t: &'a Tokens,
        code: &'a Code,
        comparison: &'a comparison::Comparison,
        labels: [&'static str; 2],
    ) -> Element<'a, Message> {
        let caption_height = row_height(t);
        let has_marks = !comparison.marks.is_empty();
        let caption = |side, label: &'static str| {
            let label = if code.compared_code(side).is_none() {
                format!("{label} · no file")
            } else {
                label.to_owned()
            };
            container(dim(t, label))
                .padding(Padding::from([0.0, space::M]))
                .center_y(caption_height)
                .width(Length::FillPortion(1))
        };
        let pane = |side: Pane| {
            let source = code.compared_code(side);
            let id = side.list_id();
            let list = virtual_list(
                id,
                comparison.rows.len(),
                row_height(t),
                t.cols(source.map_or(0, |c| c.widest) + 5),
                self.scroll,
                move |row| {
                    code.compared_line(row, side).map_or_else(
                        || iced::widget::space().into(),
                        |line| {
                            let line = self.line_view(t, code, row, side, None, line);
                            pin(line, t.cols(3), t.bg)
                        },
                    )
                },
                move |pos| Message::CompareScrolled(id, pos),
            );
            let list = if side == Pane::After && has_marks {
                row![list, scroll_marks::view(t, &comparison.marks)].into()
            } else {
                list
            };
            container(list).width(Length::FillPortion(1))
        };
        let longest = [Pane::Before, Pane::After]
            .into_iter()
            .filter_map(|side| code.compared_code(side))
            .map(|code| code.lines.len())
            .max()
            .unwrap_or(0);
        let digits = longest.to_string().len().max(3);
        let number_width = t.cols(digits + 2);
        let gutter_width = 2.0 * number_width + 1.0;
        let gutter = virtual_gutter(
            COMPARE_GUTTER,
            comparison.rows.len(),
            row_height(t),
            gutter_width,
            self.scroll,
            |index| {
                let aligned = comparison.rows[index];
                let cell = |side| {
                    gutter_number(
                        t,
                        digits,
                        number_width,
                        side,
                        index,
                        aligned.line(side),
                        self.dragging && self.active_pane == side,
                    )
                };
                row![
                    cell(Pane::Before),
                    container(iced::widget::space().width(1).height(Length::Fill))
                        .style(move |_| container::Style::default().background(t.border)),
                    cell(Pane::After),
                ]
                .into()
            },
            |pos| Message::CompareScrolled(COMPARE_GUTTER, pos),
        );
        let gutter =
            container(gutter).style(move |_| container::Style::default().background(t.surface));
        let right_caption = caption(Pane::After, labels[1]);
        let right_caption: Element<'a, Message> = if has_marks {
            row![right_caption, scroll_marks::cap(t, caption_height)]
                .width(Length::FillPortion(1))
                .into()
        } else {
            right_caption.into()
        };
        column![
            row![
                caption(Pane::Before, labels[0]),
                iced::widget::space().width(gutter_width),
                right_caption
            ],
            self.selection_area(row![pane(Pane::Before), gutter, pane(Pane::After)].into()),
        ]
        .into()
    }

    fn selection_area<'a>(&self, list: Element<'a, Message>) -> Element<'a, Message> {
        // Always: a quick click is released before the view is made again.
        let area = mouse_area(list).on_release(Message::DragEnd);
        if self.dragging {
            area.on_exit(Message::DragEnd).into()
        } else {
            area.into()
        }
    }
}

fn change_block(
    t: &Tokens,
    comparison: Option<&comparison::Comparison>,
    pane: Pane,
    index: usize,
    kind: LineKind,
) -> Option<(Range<usize>, Color)> {
    let color = style::diff_block_color(t, kind)?;
    Some((comparison?.changed_bytes(pane, index)?, color))
}

fn row_content<'a>(
    t: &Tokens,
    number: Option<(usize, usize)>,
    kind: LineKind,
    text: Element<'a, Message>,
) -> (iced::widget::Container<'a, Message>, char) {
    let (marker, color) = match kind {
        LineKind::Context => (' ', t.dim),
        LineKind::Added => ('+', t.added()),
        LineKind::Removed => ('−', t.removed()),
    };
    let gutter: Element<'a, Message> = match number {
        Some((digits, number)) => container(line_number(t, digits, number))
            .width(Length::Fixed(t.cols(digits + 1)))
            .into(),
        None => iced::widget::space()
            .width(Length::Fixed(t.char_width()))
            .into(),
    };
    let row = row![
        gutter,
        iced::widget::space().width(Length::Fixed(t.char_width())),
        container(widgets::code(t, marker.to_string()).color(color))
            .width(Length::Fixed(t.char_width())),
        text,
    ]
    .align_y(iced::Alignment::Center);
    (
        container(row).width(Length::Fill).height(Length::Fill),
        marker,
    )
}

fn line_number(t: &Tokens, digits: usize, number: usize) -> iced::widget::Text<'static> {
    widgets::code(t, format!("{number:>digits$}"))
        .size(t.small())
        .color(t.dim)
}

fn gutter_number(
    t: &Tokens,
    digits: usize,
    width: f32,
    side: Pane,
    row: usize,
    line: Option<(usize, LineKind)>,
    dragging: bool,
) -> Element<'_, Message> {
    let Some((index, kind)) = line else {
        return iced::widget::space()
            .width(width)
            .height(Length::Fill)
            .into();
    };
    let number = index + 1;
    let number = container(line_number(t, digits, number))
        .center_x(width)
        .center_y(Length::Fill);
    selectable_line(
        number,
        "",
        Geometry {
            marker_x: width,
            code_x: width + t.char_width(),
            cell: t.char_width(),
            size: t.font_size,
        },
        move |pointer| Message::Pressed(side, row, pointer),
    )
    .background(style::diff_line_color(t, kind))
    .on_drag(dragging, move |pointer| {
        Message::Dragged(side, row, pointer)
    })
    .into()
}
