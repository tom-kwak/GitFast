//! What every settings page is made of: a titled card of rows, each row a
//! name and what it does at the left and its control at the right.

use crate::theme::space as scale;
use iced::widget::{Column, Text, button, column, container, row, space};
use iced::{Alignment, Color, Element, Length, Padding, border};

use super::Message;
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, mono};

/// Text that explains: closer to the text's own color than [`dim`], as
/// it is read and not just glanced at, with room between its lines.
pub(super) fn desc<'a>(t: &Tokens, s: impl iced::widget::text::IntoFragment<'a>) -> Text<'a> {
    dim(t, s)
        .color(style::tint(t.dim, t.fg, 0.35))
        .line_height(1.4)
}

/// A page's title with a note and an action at its right end.
pub(super) fn heading<'a>(
    t: &'a Tokens,
    title: &'a str,
    note: Option<String>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let title = widgets::panel_title(t, title, None)
        .size(t.heading_size())
        .font(widgets::title_font(t));
    let mut line = row![title].spacing(scale::M).align_y(Alignment::Center);
    line = line.push(note.map(|note| desc(t, note)));
    line.push(space().width(Length::Fill)).push(action).into()
}

/// One setting. `name` is what it is about, `note` what it does now, and
/// `control` changes it.
pub(super) fn setting<'a>(
    t: &'a Tokens,
    name: &str,
    note: Option<Element<'a, Message>>,
    control: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let name = mono(t, t.action(name)).font(widgets::title_font(t));
    let text = column![name]
        .push(note)
        .spacing(scale::XS)
        .width(Length::Fill);
    row![text]
        .push(control)
        .spacing(scale::L)
        .align_y(Alignment::Center)
        .into()
}

/// A sentence of a page as the look writes it ([`Tokens::action`]), but
/// for one that starts with the name of a program (`gf`, `git`).
pub(super) fn say(t: &Tokens, text: &str) -> String {
    let first = text
        .split(|c: char| !c.is_alphanumeric())
        .find(|word| !word.is_empty());
    if matches!(first, Some("gf" | "git")) {
        text.to_owned()
    } else {
        t.action(text)
    }
}

/// A [`setting`]'s note in the secondary color.
pub(super) fn note<'a>(t: &'a Tokens, text: impl Into<String>) -> Option<Element<'a, Message>> {
    Some(desc(t, say(t, &text.into())).into())
}

/// Rows that belong together, boxed and ruled off from each other, under
/// their own title where the page has several groups.
pub(super) fn card<'a>(
    t: &'a Tokens,
    title: Option<&'a str>,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut list = Column::new();
    for (i, item) in rows.into_iter().enumerate() {
        if i > 0 {
            list = list.push(rule(t));
        }
        list = list.push(container(item).padding(t.pad(8.0, 12.0)));
    }
    let outline = style::control_border(t, t.border, 1.0);
    let boxed = container(list)
        .width(Length::Fill)
        .padding(1)
        .style(move |_| container::Style::default().border(outline));
    column![]
        .push(title.map(|title| {
            container(widgets::panel_title(t, title, None)).padding(Padding {
                top: 2.0 * t.look.extra_gap,
                ..Padding::ZERO
            })
        }))
        .push(boxed)
        .spacing(scale::S)
        .into()
}

fn rule<'a>(t: &'a Tokens) -> Element<'a, Message> {
    let color = t.border;
    container(space().width(Length::Fill).height(1))
        .style(move |_| container::Style::default().background(color))
        .into()
}

/// An on/off setting, showing what it is: `On` beside a switch that is
/// filled and pushed right, `Off` beside an empty one. Pressing flips it.
pub(super) fn switch<'a>(t: &'a Tokens, on: bool, flip: Message) -> Element<'a, Message> {
    let state = if on { "On" } else { "Off" };
    let label: Element<'a, Message> = if t.look.bracketed_labels {
        let mark = if on { "[x]" } else { "[ ]" };
        row![
            colored(t, mark, if on { t.accent() } else { t.dim }),
            mono(t, state)
        ]
        .spacing(scale::S)
        .into()
    } else {
        row![dim(t, state), track(t, on)]
            .spacing(scale::M)
            .align_y(Alignment::Center)
            .into()
    };
    button(label)
        .padding(t.pad(2.0, 4.0))
        .style(style::row_button(t, false))
        .on_press(flip)
        .into()
}

fn track<'a>(t: &'a Tokens, on: bool) -> Element<'a, Message> {
    let height = (t.font_size * 1.3).round();
    let width = (height * 1.75).round();
    let knob = height - 4.0;
    let fill = if on { t.accent() } else { t.border };
    let knob_color = if on { t.bg } else { t.fg };
    let square = t.corners() == gf_config::Corners::Square;
    let round = |color: Color, radius: f32| {
        move |_: &iced::Theme| {
            container::Style::default()
                .background(color)
                .border(border::rounded(if square { 0.0 } else { radius }))
        }
    };
    let knob = container(space().width(knob).height(knob)).style(round(knob_color, knob / 2.0));
    container(knob)
        .width(width)
        .height(height)
        .padding(scale::XXS)
        .align_x(if on { Alignment::End } else { Alignment::Start })
        .style(round(fill, height / 2.0))
        .into()
}

/// One of a few choices, side by side; the chosen one is lit.
pub(super) fn segments<'a>(
    t: &'a Tokens,
    choices: impl IntoIterator<Item = (&'static str, bool, Message)>,
) -> Element<'a, Message> {
    let buttons = choices.into_iter().map(|(label, current, pick)| {
        let text = widgets::label(t, label, if current { t.fg } else { t.dim });
        button(text)
            .padding(t.pad(2.0, 10.0))
            .style(style::segment_button(t, t.accent(), current))
            .on_press_maybe((!current).then_some(pick))
            .into()
    });
    iced::widget::Row::with_children(buttons)
        .spacing(scale::XS)
        .into()
}
