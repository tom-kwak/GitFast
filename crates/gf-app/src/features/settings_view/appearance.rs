//! Theme selection with miniature previews of the repository view.

use gf_config::AppearanceSettings;
use iced::widget::{Column, Row, button, column, container, row, space};
use iced::{Alignment, Color, Element, Length, border};

use super::{FONT_SIZES, Message, heading, next_heading};
use crate::theme::{self, ThemeChoice, Tokens, style};
use crate::widgets::{self, colored, dim, mono};

pub(super) fn view<'a>(
    t: &'a Tokens,
    appearance: &AppearanceSettings,
    system_dark: bool,
) -> Element<'a, Message> {
    const COLUMNS: usize = 3;
    let themes = Column::with_children(theme::CHOICES.chunks(COLUMNS).map(|choices| {
        let mut cards = Row::with_children(
            choices
                .iter()
                .map(|choice| theme_card(t, choice, choice.key == appearance.theme, system_dark)),
        );
        for _ in choices.len()..COLUMNS {
            cards = cards.push(space().width(Length::Fill));
        }
        cards.spacing(6).into()
    }))
    .spacing(6);

    let size = appearance.font_size;
    let smaller = (size > *FONT_SIZES.start()).then_some(Message::FontSize(-1));
    let larger = (size < *FONT_SIZES.end()).then_some(Message::FontSize(1));
    let font = row![
        widgets::text_button(t, "−", None, smaller),
        mono(t, format!("{size} pt")),
        widgets::text_button(t, "+", None, larger),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![
        heading(t, "THEME", Some("←/→ to change"), None),
        themes,
        next_heading(t, "FONT SIZE", None, None),
        font,
    ]
    .spacing(10)
    .into()
}

fn theme_card<'a>(
    t: &'a Tokens,
    choice: &ThemeChoice,
    selected: bool,
    system_dark: bool,
) -> Element<'a, Message> {
    let preview = theme::preset(theme::resolve(choice.key, system_dark));
    // On the label's line, so every theme and the font size fit at once.
    let follows = theme::follows_system(choice.key).then(|| dim(t, "auto"));
    let label = row![
        mono(t, choice.label),
        follows,
        space().width(Length::Fill),
        colored(
            t,
            if selected { "●" } else { "○" },
            if selected { t.accent() } else { t.dim }
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let content = column![miniature(&preview), label].spacing(3);
    let row_style = style::row_button(t, selected);
    let card = button(content)
        .width(Length::Fill)
        .padding(6)
        .style(move |theme, status| button::Style {
            border: style::control_border(t, if selected { t.accent() } else { t.border }, 1.0),
            ..row_style(theme, status)
        })
        .on_press_maybe((!selected).then_some(Message::SetTheme(choice.key)));
    if theme::follows_system(choice.key) {
        let hint = "light or dark, as the system is";
        return container(widgets::tip(t, card, hint.into()))
            .width(Length::Fill)
            .into();
    }
    card.into()
}

fn miniature(t: &Tokens) -> Element<'static, Message> {
    // A neutral look keeps the accent for its one solid button.
    let neutral = t.look.neutral_controls;
    let lead = if neutral { t.fg } else { t.accent() };
    let toolbar = row![
        block(lead, 17, 4),
        block(t.dim, 8, 4),
        block(t.dim, 8, 4),
        space().width(Length::Fill),
        block(t.dim, 6, 4),
    ]
    .spacing(4)
    .padding([3, 5]);

    let sidebar = column![block(lead, 16, 3), block(t.dim, 12, 3), block(t.dim, 18, 3),]
        .padding(4)
        .spacing(3);
    let history = column![
        row![block(t.branch(), 4, 4), block(t.dim, 29, 3)].spacing(4),
        row![block(t.head(), 4, 4), block(t.dim, 21, 3)].spacing(4),
    ]
    .spacing(3);
    let diff = row![
        block(t.added(), 20, 3),
        block(t.removed(), 14, 3),
        space().width(Length::Fill),
        neutral.then(|| block(t.accent(), 14, 5)),
    ]
    .spacing(4);
    let main = column![history, diff].padding(4).spacing(4);
    // Its main area is a card on the window's surface.
    // What fills a corner of the card is round as it, inside its line.
    let corner = (t.look.control_radius - 1.0).max(0.0);
    let card = container::Style::default()
        .background(t.bg)
        .border(iced::Border {
            radius: if neutral {
                4.0.into()
            } else {
                border::bottom_right(corner)
            },
            ..style::control_border(t, t.divider(), 0.0)
        });
    let card = move |_: &iced::Theme| card;
    let body = row![
        container(sidebar)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(rounded(t.surface, border::bottom_left(corner))),
        container(main)
            .width(Length::FillPortion(2))
            .height(Length::Fill)
            .style(card),
    ]
    .padding(if neutral {
        iced::Padding::ZERO.right(3).bottom(3)
    } else {
        iced::Padding::ZERO
    })
    .height(31);
    let background = t.window();
    let outline = style::control_border(t, t.border, 1.0);
    let toolbar = container(toolbar).style(rounded(t.surface, border::top(corner)));
    container(column![toolbar, body])
        .padding(1)
        .width(Length::Fill)
        .clip(true)
        .style(move |_| {
            container::Style::default()
                .background(background)
                .border(outline)
        })
        .into()
}

fn block(color: Color, width: u32, height: u32) -> Element<'static, Message> {
    container(space().width(width).height(height))
        .style(surface(color))
        .into()
}

fn rounded(color: Color, radius: border::Radius) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| {
        container::Style::default()
            .background(color)
            .border(iced::Border {
                radius,
                ..iced::Border::default()
            })
    }
}

fn surface(color: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style::default().background(color)
}
