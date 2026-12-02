//! The column of cards left of the shell: one per shell of the tab, with
//! its title and what it is doing. Click a card to show its shell.

use iced::widget::text::Wrapping;
use iced::widget::{button, column, container, row, scrollable, space};
use iced::{Alignment, Color, Element, Length, Padding};

use super::{Job, Message, Session};
use crate::theme::{Tokens, style};
use crate::widgets::{self, format};

/// Width of the card column, in columns of the base font.
pub const COLUMNS: usize = 24;

pub const SCROLL_ID: &str = "terminal-cards";

/// The status line of a card, and its color.
pub fn status(t: &Tokens, job: &Job) -> (String, Color) {
    match job {
        Job::Idle => ("○ idle".to_owned(), t.dim),
        Job::Running(Some(name)) => (format!("● {name}"), t.accent()),
        Job::Running(None) => ("● running".to_owned(), t.accent()),
        Job::Alive => ("● shell".to_owned(), t.dim),
        Job::Exited(Some(code)) if *code != 0 => (format!("✕ exited {code}"), t.error()),
        Job::Exited(_) => ("✕ exited".to_owned(), t.dim),
    }
}

/// `title` in `max` columns. Shells often put their folder last
/// (`user@host:~/src/gf`): such a title keeps its end, others their start.
pub fn short_title(title: &str, max: usize) -> String {
    if title.contains(crate::platform::is_path_sep) {
        format::truncate_front(title, max)
    } else {
        format::truncate_columns(title, max)
    }
}

pub(super) fn view<'a>(
    t: &'a Tokens,
    sessions: &'a [Session],
    selected: Option<u64>,
) -> Element<'a, Message> {
    let text_cols = COLUMNS - 4;
    let cards = sessions.iter().map(|s| {
        let shown = Some(s.id) == selected;
        let (line, color) = status(t, &s.job());
        let mark = if s.unseen { "•" } else { " " };
        let title = row![
            widgets::colored(t, mark, t.accent()),
            widgets::mono(t, short_title(&s.title(), text_cols)).wrapping(Wrapping::None)
        ]
        .spacing(2);
        let body = button(column![
            title,
            widgets::colored(t, format::truncate_columns(&line, text_cols), color)
                .size(t.small())
                .wrapping(Wrapping::None)
        ])
        .width(Length::Fill)
        .padding(Padding::from([3, 4]))
        .style(style::card_button(t, shown))
        .on_press(Message::Select(s.id));
        let close = widgets::icon_button(
            t,
            "×",
            t.dim,
            "close this terminal; stops what runs in it",
            Message::Close(s.id),
        );
        container(row![body, close].align_y(Alignment::Start))
            .padding(Padding {
                bottom: 4.0,
                ..Padding::ZERO
            })
            .into()
    });
    let new = widgets::text_button(t, "New", Some(NEW_KEY), Some(Message::New));
    let hide = widgets::icon_button(
        t,
        "«",
        t.dim,
        "hide the terminal cards",
        Message::ToggleCards,
    );
    let list = column![
        row![new, space::horizontal(), hide].align_y(Alignment::Center),
        scrollable(column(cards))
            .id(SCROLL_ID)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(4).scroller_width(4),
            ))
            .height(Length::Fill),
    ]
    .spacing(4)
    .width(Length::Fixed(t.cols(COLUMNS)));
    // The line between the cards and the shell.
    let border = t.border;
    let line = container(space().width(1).height(Length::Fill))
        .style(move |_| container::Style::default().background(border));
    row![list, line].spacing(4).into()
}

/// The closed card column: a strip with the number of shells.
pub(super) fn collapsed<'a>(t: &'a Tokens, shells: usize) -> Element<'a, Message> {
    widgets::collapsed_strips(
        t,
        "»",
        vec![widgets::StripTab {
            label: if shells > 9 { "+" } else { DIGITS[shells] },
            hint: format!(
                "show the terminal cards ({})",
                format::count(shells as u64, "shell")
            ),
            on_press: Message::ToggleCards,
            current: true,
        }],
    )
}

const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// Starts another shell in the tab (also from inside a shell).
pub const NEW_KEY: &str = "⌘⇧T";
