//! The list of a tab's shells, right of the shown one (as VS Code's
//! terminal tabs): one line each, with what runs in it. Shown only while
//! the tab has more than one shell. A split's shells are drawn as a tree
//! (`┌ ├ └`), as VS Code draws a terminal group. Narrowed (the header's
//! `›`), each line keeps only its tree and mark, so a question or new output
//! in a hidden shell still shows; the name is on hover.

use iced::widget::text::Wrapping;
use iced::widget::{button, column, container, mouse_area, row, scrollable, space};
use iced::{Alignment, Color, Element, Length, Padding};

use gf_agent::Activity;

use super::{Job, Message, Session};
use crate::features::worktrees::{AgentState, agent_color};
use crate::theme::{Tokens, style};
use crate::widgets::{self, format};

/// Width of the list, in columns of the base font.
pub const COLUMNS: usize = 24;

/// Width of the narrowed list: the tree, the mark and the unseen dot.
pub const NARROW_COLUMNS: usize = 5;

pub const SCROLL_ID: &str = "terminal-list";

/// Gaps beside the list: the panel row's, and the one inside the list's
/// border line.
pub const GAP_OUTSIDE: f32 = 6.0;
const GAP_INSIDE: f32 = 4.0;

fn columns(narrow: bool) -> usize {
    if narrow { NARROW_COLUMNS } else { COLUMNS }
}

/// How much the list takes from the shell beside it.
pub fn width(t: &Tokens, narrow: bool) -> f32 {
    t.cols(columns(narrow)) + GAP_INSIDE + 1.0 + GAP_OUTSIDE
}

/// Starts another shell in the tab (also from inside a shell).
pub const NEW_KEY: &str = "⌘⇧T";

/// Splits a shell: another one beside it.
pub const SPLIT_ICON: &str = "◫";

/// The hint of a split button.
pub fn split_hint() -> String {
    format!(
        "split: another terminal beside this one, in its folder {}",
        crate::platform::keys::TERMINAL_SPLIT
    )
}

/// Where the line of shell `at` sits in its split: `┌` first, `├` inside,
/// `└` last; `None` alone.
pub fn tree(sessions: &[Session], at: usize) -> Option<&'static str> {
    let group = sessions[at].group;
    let joined = |i: Option<usize>| {
        i.and_then(|i| sessions.get(i))
            .is_some_and(|s| s.group == group)
    };
    match (joined(at.checked_sub(1)), joined(Some(at + 1))) {
        (false, false) => None,
        (false, true) => Some("┌"),
        (true, true) => Some("├"),
        (true, false) => Some("└"),
    }
}

/// The glyph before a shell's name, and its color: `❯` at the prompt,
/// `●` while a program runs.
pub fn mark(t: &Tokens, job: &Job) -> (&'static str, Color) {
    match job {
        Job::Idle => ("❯", t.dim),
        Job::Running(_) => ("●", t.accent()),
        Job::Alive => ("●", t.dim),
    }
}

/// The glyph before an AI agent's name, the same mark and color as on the
/// worktree cards and the status line: `◐` while it works, `?` while it
/// waits for the user to allow a tool, `○` at its own prompt (`✓` while a
/// turn that ended out of sight is not looked at, see [`session_mark`]).
/// Not a shell's `●` / `❯`, so an agent never reads as just a program or
/// an empty prompt.
pub fn agent_mark(t: &Tokens, activity: &Activity) -> (&'static str, Color) {
    let state = match activity {
        Activity::Working => AgentState::Working,
        Activity::Asking(_) => AgentState::Asking,
        Activity::Waiting | Activity::Ended => AgentState::Waiting,
    };
    (state.glyph(), agent_color(t, state))
}

/// A shell's line mark: its agent's when one runs there.
pub fn session_mark(t: &Tokens, s: &Session) -> (&'static str, Color) {
    if s.done() {
        let state = AgentState::Done;
        return (state.glyph(), agent_color(t, state));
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
    narrow: bool,
) -> Element<'a, Message> {
    // Mark, space, name, the unseen dot and the split and close buttons;
    // the tree before them while a shell is split.
    let split = (0..sessions.len()).any(|i| tree(sessions, i).is_some());
    let name_cols = COLUMNS - 8 - if split { 2 } else { 0 };
    let rows = sessions.iter().enumerate().map(|(i, s)| {
        if narrow {
            return narrow_line(t, sessions, i, selected, split);
        }
        let (glyph, color) = session_mark(t, s);
        // `≠` after the name: away from the tab's repository.
        let away = s.label().is_some_and(|l| l.away);
        let name_cols = if away { name_cols - 2 } else { name_cols };
        // An agent's mark before its name: which agent, at a glance.
        let logo = s
            .agent()
            .and_then(|agent| widgets::agent_logo(t, agent.provider.key));
        let name_cols = if logo.is_some() {
            name_cols - 2
        } else {
            name_cols
        };
        let name = format::truncate_columns(&s.name(), name_cols);
        let name = if s.unseen {
            widgets::colored(t, name, t.accent())
        } else {
            widgets::mono(t, name)
        };
        let line = row![
            split.then(|| widgets::dim(t, tree(sessions, i).unwrap_or(" "))),
            widgets::colored(t, glyph, color),
            logo,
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
        let split = widgets::icon_button(t, SPLIT_ICON, t.dim, split_hint(), Message::Split(s.id));
        let close = widgets::icon_button(
            t,
            "×",
            t.dim,
            "close this terminal; stops what runs in it",
            Message::Close(s.id),
        );
        let item = mouse_area(row![body, split, close].align_y(Alignment::Center))
            .on_right_press(Message::ListMenu(s.id));
        widgets::tip(t, item, s.hint())
    });
    let list = scrollable(column(rows).spacing(1))
        .id(SCROLL_ID)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(4).scroller_width(4),
        ))
        .height(Length::Fill)
        .width(Length::Fixed(t.cols(columns(narrow))));
    // The line between the shell and the list.
    let border = t.border;
    let line = container(space().width(1).height(Length::Fill))
        .style(move |_| container::Style::default().background(border));
    row![line, list].spacing(GAP_INSIDE).into()
}

/// A line of the narrowed list: the tree, the mark, and after it the
/// unseen dot, else `≠` while the shell is away from the repository. The
/// name and what it does show on hover.
fn narrow_line<'a>(
    t: &'a Tokens,
    sessions: &'a [Session],
    i: usize,
    selected: Option<u64>,
    split: bool,
) -> Element<'a, Message> {
    let s = &sessions[i];
    let (glyph, color) = session_mark(t, s);
    let line = row![
        split.then(|| widgets::dim(t, tree(sessions, i).unwrap_or(" "))),
        widgets::colored(t, glyph, if s.unseen { t.accent() } else { color }),
        if s.unseen {
            widgets::colored(t, "•", t.accent())
        } else if s.label().is_some_and(|l| l.away) {
            widgets::colored(t, "≠", t.warning())
        } else {
            widgets::mono(t, " ")
        },
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    let body = button(line)
        .width(Length::Fill)
        .padding(Padding::from([1, 4]))
        .style(style::row_button(t, Some(s.id) == selected))
        .on_press(Message::Select(s.id));
    widgets::tip(t, body, narrow_hint(&s.name(), s.hint()))
}

/// The hover text of a narrowed line: the name the wide list shows, then
/// its own hover text (an agent's work, the folder away, the shell's
/// title) unless that only repeats the name.
pub fn narrow_hint(name: &str, hint: String) -> String {
    if hint == name {
        hint
    } else {
        format!("{name} · {hint}")
    }
}

/// Tells the program in the shown shell to redraw its screen.
pub const REDRAW_HINT: &str = "redraw: the program repaints its screen at this size";

/// The panel header's buttons, small icons as in VS Code's terminal title
/// bar: redraw, new shell, split, move between the panel and tab, and
/// close.
/// `list`: whether the list beside the shells is narrowed, while there is
/// one (then the first button narrows or widens it).
pub(super) fn actions(
    t: &Tokens,
    shown: Option<u64>,
    in_tab: bool,
    list: Option<bool>,
) -> Element<'_, Message> {
    let (move_icon, move_hint) = if in_tab {
        ("❐", "restore terminal panel ⇧F12")
    } else {
        ("⛶", "maximize terminal ⇧F12")
    };
    let toggle = list.map(|narrow| {
        let (icon, hint) = if narrow {
            ("‹", "widen the list of terminals: names and buttons")
        } else {
            ("›", "narrow the list of terminals to their marks")
        };
        widgets::icon_button(t, icon, t.fg, hint, Message::ToggleList)
    });
    row![
        toggle,
        widgets::icon_button_maybe(t, "↻", t.fg, REDRAW_HINT, shown.map(Message::Redraw)),
        widgets::icon_button(
            t,
            "+",
            t.accent(),
            format!("new terminal {NEW_KEY}"),
            Message::New,
        ),
        widgets::icon_button_maybe(t, SPLIT_ICON, t.fg, split_hint(), shown.map(Message::Split)),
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
