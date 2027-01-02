//! Theme selection with miniature previews of the repository view.

use crate::theme::space as scale;
use gf_config::{AppearanceSettings, Corners, Density};
use iced::widget::{Row, button, column, container, row, space};
use iced::{Alignment, Color, Element, Length, border};

use super::parts::{card, desc as dim, heading, segments, setting};
use super::{FONT_SIZES, Message};
use crate::theme::{self, ThemeChoice, Tokens, style};
use crate::widgets::{self, colored, mono};

pub(super) fn view<'a>(
    t: &'a Tokens,
    appearance: &AppearanceSettings,
    system_dark: bool,
) -> Element<'a, Message> {
    // `CHOICES` lists each style as: following the system, dark, light.
    let current = theme::CHOICES
        .iter()
        .position(|choice| choice.key == appearance.theme)
        .unwrap_or(0);
    let (style, mode) = (current / MODES.len(), current % MODES.len());
    // Offered as System, Light, Dark.
    let modes = [0, 2, 1].map(|i| {
        let key = theme::CHOICES[style * MODES.len() + i].key;
        (MODES[i], i == mode, Message::SetTheme(key))
    });
    let styles = theme::CHOICES
        .chunks(MODES.len())
        .enumerate()
        .map(|(i, family)| {
            let preview = theme::themed(family[mode].key, appearance, system_dark);
            theme_card(t, &preview, &family[mode], family[0].label, i == style)
        });
    let styles = Row::with_children(styles).spacing(scale::S);

    let size = appearance.font_size;
    let smaller = (size > *FONT_SIZES.start()).then_some(Message::FontSize(-1));
    let larger = (size < *FONT_SIZES.end()).then_some(Message::FontSize(1));
    let font = row![
        widgets::text_button(t, "−", None, smaller),
        mono(t, format!("{size} pt")),
        widgets::text_button(t, "+", None, larger),
    ]
    .spacing(scale::M)
    .align_y(Alignment::Center);
    let mode_row = setting(
        t,
        "light or dark",
        Some(dim(t, "System follows your computer's setting").into()),
        Some(segments(t, modes)),
    );
    let corners = [("Rounded", Corners::Rounded), ("Square", Corners::Square)]
        .map(|(name, corners)| (name, t.corners() == corners, Message::SetCorners(corners)));
    let densities = [
        ("Comfortable", Density::Comfortable),
        ("Compact", Density::Compact),
    ]
    .map(|(name, density)| {
        let current = appearance.density == density;
        (name, current, Message::SetDensity(density))
    });
    column![
        heading(t, "APPEARANCE", None, None),
        card(t, None, vec![mode_row]),
        column![
            widgets::panel_title(t, "THEME", None),
            styles,
            dim(t, t.action("press ←/→ to try each theme")),
        ]
        .spacing(scale::S),
        card(
            t,
            None,
            vec![
                setting(t, "corners", None, Some(segments(t, corners))),
                setting(t, "density", None, Some(segments(t, densities))),
                setting(t, "text size", None, Some(font.into())),
            ]
        ),
    ]
    .spacing(scale::M)
    .into()
}

/// The modes of a style, as `CHOICES` orders them.
const MODES: [&str; 3] = ["System", "Dark", "Light"];

/// A style's card, drawn in the mode in use.
fn theme_card<'a>(
    t: &'a Tokens,
    preview: &Tokens,
    choice: &ThemeChoice,
    name: &'static str,
    selected: bool,
) -> Element<'a, Message> {
    let label = row![
        mono(t, name),
        space().width(Length::Fill),
        colored(
            t,
            if selected { "●" } else { "○" },
            if selected { t.accent() } else { t.dim }
        ),
    ]
    .spacing(scale::S)
    .align_y(Alignment::Center);
    let content = column![miniature(preview), label].spacing(scale::XS);
    let row_style = style::row_button(t, selected);
    button(content)
        .width(Length::Fill)
        .padding(scale::S)
        .style(move |theme, status| button::Style {
            border: style::control_border(t, if selected { t.accent() } else { t.border }, 1.0),
            ..row_style(theme, status)
        })
        .on_press_maybe((!selected).then_some(Message::SetTheme(choice.key)))
        .into()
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
    .spacing(scale::XS)
    .padding([scale::XS, scale::XS]);

    let sidebar = column![block(lead, 16, 3), block(t.dim, 12, 3), block(t.dim, 18, 3),]
        .padding(scale::XS)
        .spacing(scale::XS);
    let history = column![
        row![block(t.branch(), 4, 4), block(t.dim, 29, 3)].spacing(scale::XS),
        row![block(t.head(), 4, 4), block(t.dim, 21, 3)].spacing(scale::XS),
    ]
    .spacing(scale::XS);
    let diff = row![
        block(t.added(), 20, 3),
        block(t.removed(), 14, 3),
        space().width(Length::Fill),
        neutral.then(|| block(t.accent(), 14, 5)),
    ]
    .spacing(scale::XS);
    let main = column![history, diff].padding(scale::XS).spacing(scale::XS);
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
