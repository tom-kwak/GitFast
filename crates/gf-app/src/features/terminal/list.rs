//! The list of a tab's shells, right of the shown one (as VS Code's
//! terminal tabs): one line each, with what runs in it. Shown only while
//! the tab has more than one shell.

use iced::widget::text::Wrapping;
use iced::widget::{button, column, container, mouse_area, row, scrollable, space};
use iced::{Alignment, Color, Element, Length, Padding};

use gf_agent::Activity;

use super::{Job, Message, Session};
use crate::theme::{Tokens, style};
use crate::widgets::{self, format};

/// Width of the list, in columns of the base font.
pub const COLUMNS: usize = 22;

pub const SCROLL_ID: &str = "terminal-list";

/// Gaps beside the list: the panel row's, and the one inside the list's
/// border line.
pub const GAP_OUTSIDE: f32 = 6.0;
const GAP_INSIDE: f32 = 4.0;

/// How much the list takes from the shell beside it.
pub fn width(t: &Tokens) -> f32 {
    t.cols(COLUMNS) + GAP_INSIDE + 1.0 + GAP_OUTSIDE
}

/// Starts another shell in the tab (also from inside a shell).
pub const NEW_KEY: &str = "⌘⇧T";

/// The glyph before a shell's name, and its color: `❯` at the prompt,
/// `●` while a program runs.
pub fn mark(t: &Tokens, job: &Job) -> (&'static str, Color) {
    match job {
        Job::Idle => ("❯", t.dim),
        Job::Running(_) => ("●", t.accent()),
        Job::Alive => ("●", t.dim),
    }
}

/// The glyph before an AI agent's name: `●` while it works, `?` while it
/// waits for the user to allow a tool, `❯` at its own prompt (`✓` while a
/// turn that ended out of sight is not looked at, see [`session_mark`]).
pub fn agent_mark(t: &Tokens, activity: &Activity) -> (&'static str, Color) {
    match activity {
        Activity::Working => ("●", t.accent()),
        Activity::Asking(_) => ("?", t.warning()),
        Activity::Waiting => ("❯", t.accent()),
        Activity::Ended => ("●", t.dim),
    }
}

/// A shell's line mark: its agent's when one runs there.
pub fn session_mark(t: &Tokens, s: &Session) -> (&'static str, Color) {
    if s.done() {
        return ("✓", t.success());
    }
    match s.agent() {
        Some(agent) => agent_mark(t, &agent.activity),
        None => mark(t, &s.job()),
    }
}

pub(super) fn view<'a>(
    t: &'a Tokens,
    sessions: &'a [Session],
    selected: Option<u64>,
) -> Element<'a, Message> {
    // Mark, space, name, the unseen dot and the close button.
    let name_cols = COLUMNS - 6;
    let rows = sessions.iter().map(|s| {
        let (glyph, color) = session_mark(t, s);
        // `≠` after the name: away from the tab's repository.
        let away = s.label().is_some_and(|l| l.away);
        let name_cols = if away { name_cols - 2 } else { name_cols };
        let name = format::truncate_columns(&s.name(), name_cols);
        let name = if s.unseen {
            widgets::colored(t, name, t.accent())
        } else {
            widgets::mono(t, name)
        };
        let line = row![
            widgets::colored(t, glyph, color),
            name.wrapping(Wrapping::None),
            away.then(|| widgets::colored(t, "≠", t.warning())),
            space::horizontal(),
            widgets::colored(t, if s.unseen { "•" } else { " " }, t.accent()),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let body = button(line)
            .width(Length::Fill)
            .padding(Padding::from([1, 6]))
            .style(style::row_button(t, Some(s.id) == selected))
            .on_press(Message::Select(s.id));
        let close = widgets::icon_button(
            t,
            "×",
            t.dim,
            "close this terminal; stops what runs in it",
            Message::Close(s.id),
        );
        let item = mouse_area(row![body, close].align_y(Alignment::Center))
            .on_right_press(Message::ListMenu(s.id));
        widgets::tip(t, item, s.hint())
    });
    let list = scrollable(column(rows).spacing(1))
        .id(SCROLL_ID)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(4).scroller_width(4),
        ))
        .height(Length::Fill)
        .width(Length::Fixed(t.cols(COLUMNS)));
    // The line between the shell and the list.
    let border = t.border;
    let line = container(space().width(1).height(Length::Fill))
        .style(move |_| container::Style::default().background(border));
    row![line, list].spacing(GAP_INSIDE).into()
}

/// Tells the program in the shown shell to redraw its screen.
pub const REDRAW_HINT: &str = "redraw: the program repaints its screen at this size";

/// The panel header's buttons, small icons as in VS Code's terminal title
/// bar: redraw, new shell, move between the panel and tab, and close.
pub(super) fn actions(t: &Tokens, shown: Option<u64>, in_tab: bool) -> Element<'_, Message> {
    let (move_icon, move_hint) = if in_tab {
        ("❐", "restore terminal panel ⇧F12")
    } else {
        ("⛶", "maximize terminal ⇧F12")
    };
    row![
        widgets::icon_button_maybe(t, "↻", t.fg, REDRAW_HINT, shown.map(Message::Redraw)),
        widgets::icon_button(
            t,
            "+",
            t.accent(),
            format!("new terminal {NEW_KEY}"),
            Message::New,
        ),
        widgets::icon_button(t, move_icon, t.fg, move_hint, Message::Move),
        widgets::icon_button_maybe(
            t,
            "×",
            t.dim,
            "close this terminal; stops what runs in it",
            shown.map(Message::Close),
        ),
    ]
    // Apart enough that `+` is not taken for the `×` beside it.
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}
