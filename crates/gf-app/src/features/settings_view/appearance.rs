//! Theme selection with miniature previews of the repository view.

use gf_config::AppearanceSettings;
use iced::widget::{Column, Row, button, column, container, mouse_area, row, space};
use iced::{Alignment, Color, Element, Length};

use super::{FONT_SIZES, Message, heading};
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
        heading(t, "THEME", Some("Hover to preview · ←/→ to change"), None),
        themes,
        heading(t, "FONT SIZE", None, None),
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
    let label = row![
        mono(t, choice.label),
        space().width(Length::Fill),
        colored(
            t,
            if selected { "●" } else { "○" },
            if selected { t.accent() } else { t.dim }
        ),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let note = dim(
        t,
        if theme::follows_system(choice.key) {
            "Follows system"
        } else {
            ""
        },
    );
    let content = column![miniature(&preview), label, note].spacing(3);
    let row_style = style::row_button(t, selected);
    let card = button(content)
        .width(Length::Fill)
        .padding(6)
        .style(move |theme, status| button::Style {
            border: style::control_border(t, if selected { t.accent() } else { t.border }, 1.0),
            ..row_style(theme, status)
        })
        .on_press_maybe((!selected).then_some(Message::SetTheme(choice.key)));
    mouse_area(card)
        .on_enter(Message::EnterThemeCard(choice.key))
        .on_exit(Message::LeaveThemeCard(choice.key))
        .into()
}

fn miniature(t: &Tokens) -> Element<'static, Message> {
    let toolbar = row![
        block(t.accent(), 17, 4),
        block(t.dim, 8, 4),
        block(t.dim, 8, 4),
        space().width(Length::Fill),
        block(t.dim, 6, 4),
    ]
    .spacing(4)
    .padding([3, 5]);

    let sidebar = column![
        block(t.accent(), 16, 3),
        block(t.dim, 12, 3),
        block(t.dim, 18, 3),
    ]
    .padding(4)
    .spacing(3);
    let history = column![
        row![block(t.branch(), 4, 4), block(t.dim, 29, 3)].spacing(4),
        row![block(t.head(), 4, 4), block(t.dim, 21, 3)].spacing(4),
    ]
    .spacing(3);
    let diff = row![block(t.added(), 20, 3), block(t.removed(), 14, 3),].spacing(4);
    let main = column![history, diff].padding(4).spacing(4);
    let body = row![
        container(sidebar)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(surface(t.surface)),
        container(main).width(Length::FillPortion(2)),
    ]
    .height(33);
    let background = t.bg;
    let border = style::control_border(t, t.border, 1.0);
    container(column![container(toolbar).style(surface(t.surface)), body])
        .width(Length::Fill)
        .clip(true)
        .style(move |_| {
            container::Style::default()
                .background(background)
                .border(border)
        })
        .into()
}

fn block(color: Color, width: u32, height: u32) -> Element<'static, Message> {
    container(space().width(width).height(height))
        .style(surface(color))
        .into()
}

fn surface(color: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style::default().background(color)
}
