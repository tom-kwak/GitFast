//! Find in a shell's screen and scrollback: a bar over its top right
//! corner, as in VS Code's terminal. Each shell has its own.
//!
//! The newest output is at the bottom, so the search starts there and
//! Enter goes up (⇧Enter down), unlike in a file. The current match is the
//! shell's selection: Esc leaves it selected, to copy.
//!
//! The matches on screen are found again on every draw (in `iced_term`).
//! Counting them all reads the whole scrollback, so output only marks the
//! count [`Find::stale`], and it is taken again a few times a second.

use crate::theme::space;
use std::cell::Cell;
use std::time::{Duration, Instant};

use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{Id, Operation, operate};
use iced::widget::{container, opaque, operation, row, text_input};
use iced::{Element, Length, Rectangle, Task};
use iced_term::{FindColors, Found, Seek};

use super::{Message as Card, Session, State};
use crate::features::find_in_files::{Options, Toggle, matcher};
use crate::platform::keys;
use crate::theme::{Tokens, style};
use crate::widgets::{self, withhold::withhold};

/// The least time between two counts while output comes.
const RECOUNT: Duration = Duration::from_millis(200);

/// Counting takes at most one part in this many of the time (100,000
/// lines of scrollback take tens of milliseconds to read).
const COUNT_SHARE: u32 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Show the bar, or go back to it: the selected text (on one line) is
    /// looked for, else what was looked for last.
    Open,
    Query(String),
    Toggle(Toggle),
    /// To the match above (`older`) or below, wrapping around.
    Move {
        older: bool,
    },
    /// The bar was pressed: it takes the keyboard from the shell.
    Focus,
    /// The shell was pressed: it has the keyboard again.
    Leave,
    Close,
}

/// A shell's search. Closed, it keeps what was looked for.
#[derive(Debug, Default)]
pub(super) struct Find {
    pub(super) open: bool,
    /// The keyboard goes to the bar, not the shell: also when a dialog or
    /// a finished git command gives it back. Text meant for the bar must
    /// not end up in the shell, where Enter runs it.
    typing: Cell<bool>,
    query: String,
    options: Options,
    /// The query is no valid regular expression.
    invalid: bool,
    found: Found,
    /// The shell printed or its selection changed since the last count.
    pub(super) stale: bool,
    /// When the matches were last counted, and how long that took.
    counted: Option<(Instant, Duration)>,
}

impl Find {
    pub(super) fn due(&self, now: Instant) -> bool {
        self.open
            && self.stale
            && self
                .counted
                .is_none_or(|(at, took)| now.duration_since(at) >= RECOUNT.max(took * COUNT_SHARE))
    }

    pub(super) fn typing(&self) -> bool {
        self.open && self.typing.get()
    }

    /// The shell itself gets the keyboard.
    pub(super) fn leave(&self) {
        self.typing.set(false);
    }

    /// What the bar says about the matches, and whether it is bad news.
    fn status(&self) -> (String, bool) {
        if self.query.is_empty() {
            return (String::new(), false);
        }
        if self.invalid {
            return ("Invalid regex".to_owned(), true);
        }
        match (self.found.current, self.found.total) {
            (_, 0) => ("No results".to_owned(), true),
            (Some(at), total) => (format!("{} of {total}", at + 1), false),
            (None, total) => (format!("? of {total}"), false),
        }
    }

    /// Whether going up or down changes anything.
    fn can_move(&self) -> bool {
        self.found.total > 1 || (self.found.total == 1 && self.found.current.is_none())
    }
}

/// The text field of shell `id`'s bar.
fn field(id: u64) -> Id {
    Id::from(format!("gf-terminal-find-{id}"))
}

/// Gives the keyboard to this field alone. A field that has it already is
/// left as it is: focusing it again moves its caret to the end.
struct TakeKeys(Id);

impl<M> Operation<M> for TakeKeys {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<M>)) {
        visit(self);
    }

    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if id != Some(&self.0) {
            state.unfocus();
        } else if !state.is_focused() {
            state.focus();
        }
    }
}

impl Session {
    /// Searches for the query as it is now.
    fn search(&mut self, t: &Tokens) {
        self.mark_matches(t);
        self.seek(Seek::Here);
    }

    /// Marks what the query matches in the theme's colors.
    pub(super) fn mark_matches(&mut self, t: &Tokens) {
        let regex = (self.find.open && !self.find.query.is_empty())
            .then(|| matcher(&self.find.query, self.find.options));
        self.find.invalid = matches!(regex, Some(None));
        self.term.set_find(regex.flatten(), colors(t));
    }

    fn seek(&mut self, seek: Seek) {
        let started = Instant::now();
        self.find.found = self.term.find(seek);
        self.find.stale = false;
        self.find.counted = Some((started, started.elapsed()));
    }

    /// Counts the matches again if it is time to.
    pub(super) fn recount(&mut self, now: Instant) {
        if self.find.due(now) {
            self.seek(Seek::Stay);
        }
    }
}

fn colors(t: &Tokens) -> FindColors {
    FindColors {
        matched: t.find_match(false),
        current: t.find_match(true),
    }
}

impl State {
    /// Handles a key or click of shell `id`'s find bar.
    pub fn find<M: Send + 'static>(&mut self, id: u64, message: Message, t: &Tokens) -> Task<M> {
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) else {
            return Task::none();
        };
        match message {
            Message::Open => {
                s.find.open = true;
                s.mark_matches(t);
                // The match Esc left selected is not a new query: it would
                // replace a regular expression with one text it matched.
                s.seek(Seek::Stay);
                if s.find.found.current.is_none() {
                    if let Some(text) = s.term.selected_line() {
                        s.find.query = if s.find.options.regex {
                            regex::escape(&text)
                        } else {
                            text
                        };
                    }
                    s.search(t);
                }
                return Task::batch([self.type_in_bar(id), operation::select_all(field(id))]);
            }
            Message::Query(query) => {
                s.find.query = query;
                s.search(t);
                return Task::none();
            }
            Message::Toggle(toggle) => {
                s.find.options.flip(toggle);
                s.search(t);
            }
            Message::Move { older } => {
                s.seek(if older { Seek::Older } else { Seek::Newer });
                // The keys stay where they are: ⌘G also works in the shell.
                return Task::none();
            }
            Message::Focus => {}
            Message::Leave => {
                s.find.leave();
                return Task::none();
            }
            Message::Close => {
                s.find.open = false;
                s.mark_matches(t);
                return self.focus();
            }
        }
        self.type_in_bar(id)
    }

    /// Gives the keyboard to shell `id`'s bar.
    fn type_in_bar<M: Send + 'static>(&mut self, id: u64) -> Task<M> {
        let _ = self.select::<()>(id);
        if let Some(s) = self.session(id) {
            s.find.typing.set(true);
        }
        operate(TakeKeys(field(id)))
    }

    /// Gives the keyboard back to what had it in the shown shell: its find
    /// bar or the shell itself.
    pub fn restore_focus<M: Send + 'static>(&self) -> Task<M> {
        match self.shown().filter(|s| self.visible() && s.find.typing()) {
            Some(s) => operate(TakeKeys(field(s.id))),
            None => self.focus(),
        }
    }

    /// Whether shell `id` shows its find bar.
    pub fn finding(&self, id: u64) -> bool {
        self.session(id).is_some_and(|s| s.find.open)
    }

    /// The shell on screen whose find bar has the text field `widget`.
    pub fn find_field(&self, widget: &Id) -> Option<u64> {
        self.panes()
            .filter(|_| self.visible())
            .find(|s| s.find.open && *widget == field(s.id))
            .map(|s| s.id)
    }

    /// Whether a count on screen waits for its turn (see [`State::paint`]).
    pub fn find_stale(&self) -> bool {
        self.visible() && self.panes().any(|s| s.find.open && s.find.stale)
    }

    /// What shell `id`'s bar says about the matches (tests).
    #[cfg(all(test, target_os = "macos"))]
    pub fn find_status(&self, id: u64) -> String {
        self.session(id)
            .map(|s| s.find.status().0)
            .unwrap_or_default()
    }
}

/// The bar of shell `s`, while it is open.
pub(super) fn view<'a>(s: &'a Session, t: &'a Tokens) -> Option<Element<'a, Card>> {
    let find = &s.find;
    if !find.open {
        return None;
    }
    let id = s.id;
    let on = move |m| Card::Find(id, m);
    // In a narrow shell of a split the text comes first.
    let cols = s
        .term
        .layout_size()
        .map_or(f32::INFINITY, |size| size.width / t.char_width());
    let o = find.options;
    let toggle = |label, active: bool, which, what: &str, key: &str| {
        let state = if active { "on" } else { "off" };
        widgets::tip(
            t,
            widgets::ghost_button_with_color(
                t,
                label,
                None,
                if active { t.accent() } else { t.dim },
                Some(on(Message::Toggle(which))),
            ),
            format!("{what}: {state}  {key}"),
        )
    };
    let toggles = (cols >= 50.0).then(|| {
        row![
            toggle("Aa", o.case_sensitive, Toggle::Case, "match case", "⌥⌘C"),
            toggle("ab", o.whole_word, Toggle::Word, "whole words", "⌥⌘W"),
            toggle(".*", o.regex, Toggle::Regex, "regular expression", "⌥⌘R"),
        ]
        .spacing(space::XXS)
    });
    let (status, bad) = find.status();
    let status = (cols >= 34.0 && !status.is_empty()).then(|| {
        widgets::colored(t, status, if bad { t.error() } else { t.dim })
            .wrapping(iced::widget::text::Wrapping::None)
    });
    let step = |glyph, older, hint: String| {
        let press = find.can_move().then(|| on(Message::Move { older }));
        widgets::icon_button_maybe(t, glyph, t.accent(), hint, press)
    };
    let bar = row![
        withhold(
            text_input("Find", &find.query)
                .id(field(id))
                .on_input(move |query| on(Message::Query(query)))
                .font(widgets::text_font(t))
                .size(t.font_size)
                .padding(t.inline_field_pad())
                .width(Length::Fill)
                .style(style::field_input(t)),
        ),
        toggles,
        status,
        step(
            "↑",
            true,
            format!("previous match · Enter / {}", keys::TERMINAL_FIND_OLDER),
        ),
        step(
            "↓",
            false,
            format!("next match · ⇧Enter / {}", keys::TERMINAL_FIND_NEWER),
        ),
        widgets::icon_button(t, "✕", t.dim, "close find · Esc", on(Message::Close)),
    ]
    .spacing(space::XS)
    .align_y(iced::Alignment::Center);
    let bar = container(bar)
        .padding(t.pad(2.0, 4.0))
        .max_width(t.cols(58))
        .style(style::floating_panel(t, t.border));
    let bar = widgets::press::on_press_first(opaque(bar), Some(on(Message::Focus)));
    Some(
        container(bar)
            .align_right(Length::Fill)
            .padding(iced::Padding {
                top: 2.0,
                // Clear of the scroll position.
                right: 10.0,
                bottom: 0.0,
                left: 4.0,
            })
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(total: usize, current: Option<usize>) -> Find {
        Find {
            open: true,
            query: "x".into(),
            found: Found { total, current },
            ..Find::default()
        }
    }

    #[test]
    fn the_bar_says_which_match_of_how_many() {
        assert_eq!(found(12, Some(2)).status(), ("3 of 12".into(), false));
        assert_eq!(found(12, None).status(), ("? of 12".into(), false));
        assert_eq!(found(0, None).status(), ("No results".into(), true));
        assert_eq!(Find::default().status(), (String::new(), false));
        let invalid = Find {
            invalid: true,
            ..found(0, None)
        };
        assert_eq!(invalid.status(), ("Invalid regex".into(), true));
        // The only match, already current: nowhere to go.
        assert!(!found(1, Some(0)).can_move());
        assert!(found(1, None).can_move());
        assert!(found(2, Some(0)).can_move());
    }

    #[test]
    fn output_recounts_a_few_times_a_second_and_less_when_that_is_slow() {
        let now = Instant::now();
        let after = |took: u64, ms: u64| {
            Find {
                stale: true,
                counted: Some((now, Duration::from_millis(took))),
                ..found(1, None)
            }
            .due(now + Duration::from_millis(ms))
        };
        assert!(!after(1, 100));
        assert!(after(1, 200));
        assert!(!after(50, 900));
        assert!(after(50, 1000));
        assert!(!found(1, None).due(now), "nothing was printed");
    }
}
