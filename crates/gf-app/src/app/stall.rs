//! Says in the log when the window froze, and at what: a freeze is short
//! and rarely comes back when looked for.
//!
//! [`update`] and [`view`] stand in for the app's own and time them. What
//! else holds the UI thread (layout, drawing, waiting for the GPU, the
//! system) shows in the run loop, where the system lets gf follow it
//! ([`crate::platform::run_loop`]).

use std::cell::{Cell, RefCell};
use std::fmt::{self, Write};
use std::time::{Duration, Instant};

use iced::{Element, Task};

use super::{App, Message};

/// The shortest hold worth a line: three frames at 60 Hz, about where a
/// click stops feeling immediate.
const LIMIT: Duration = Duration::from_millis(50);

std::thread_local! {
    static TURN: RefCell<Turn> = const { RefCell::new(Turn::new()) };
    static LAST: Cell<Name> = const { Cell::new(Name::new()) };
}

pub fn update(app: &mut App, message: Message) -> Task<Message> {
    let name = Name::of(&message);
    LAST.set(name);
    timed("update", name, || app.update(message))
}

pub fn view(app: &App) -> Element<'_, Message> {
    timed("view", LAST.get(), || app.view())
}

/// Follows the UI thread's run loop. Call it once the window is open.
pub(super) fn watch() {
    crate::platform::run_loop::watch(turned);
}

fn timed<T>(what: &'static str, message: Name, run: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let done = run();
    let took = start.elapsed();
    TURN.with_borrow_mut(|turn| turn.add(took));
    if took >= LIMIT {
        tracing::warn!(target: "gf::stall", ms = millis(took), message = message.as_str(), "{what} was slow");
    }
    done
}

/// A turn of the run loop that took `took` is over.
fn turned(took: Duration) {
    let turn = TURN.replace(Turn::new());
    if turn.unexplained(took) {
        tracing::warn!(
            target: "gf::stall",
            ms = millis(took),
            // Of these, in gf's update and view.
            app_ms = millis(turn.app),
            message = LAST.get().as_str(),
            "the UI thread was held"
        );
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// What gf itself did in one turn of the run loop.
struct Turn {
    /// In update and view.
    app: Duration,
    /// The part of it that has a line of its own.
    logged: Duration,
}

impl Turn {
    const fn new() -> Self {
        Self {
            app: Duration::ZERO,
            logged: Duration::ZERO,
        }
    }

    fn add(&mut self, took: Duration) {
        self.app += took;
        if took >= LIMIT {
            self.logged += took;
        }
    }

    /// Whether a turn of `took` was long beyond what was already logged.
    fn unexplained(&self, took: Duration) -> bool {
        took.saturating_sub(self.logged) >= LIMIT
    }
}

/// Which message it was, without what it carries: `Key.RefsMode`. Kept in
/// place, since every message is named and few are ever logged.
#[derive(Clone, Copy)]
struct Name {
    text: [u8; Self::ROOM],
    len: usize,
    depth: usize,
}

impl Name {
    const ROOM: usize = 48;
    /// The feature and its message; further in comes the user's data.
    const DEPTH: usize = 2;

    const fn new() -> Self {
        Self {
            text: [0; Self::ROOM],
            len: 0,
            depth: 1,
        }
    }

    /// Takes the variants' names off the front of the `Debug` text. The
    /// first character that is not part of one stops the formatting, so a
    /// message full of data costs no more than an empty one.
    fn of(message: &impl fmt::Debug) -> Self {
        let mut name = Self::new();
        let _ = write!(name, "{message:?}");
        name
    }

    fn as_str(&self) -> &str {
        let text = std::str::from_utf8(&self.text[..self.len]).unwrap_or_default();
        text.trim_end_matches('.')
    }
}

impl Write for Name {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            let starts = self.len == 0 || self.text[self.len - 1] == b'.';
            let part = if starts {
                b.is_ascii_uppercase()
            } else {
                b.is_ascii_alphanumeric()
            };
            let opens = b == b'(' && !starts;
            if opens {
                self.depth += 1;
            } else if !part {
                return Err(fmt::Error);
            }
            if self.depth > Self::DEPTH || self.len == Self::ROOM {
                return Err(fmt::Error);
            }
            self.text[self.len] = if opens { b'.' } else { b };
            self.len += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::events::Shortcut;
    use crate::features::{sidebar, worktrees};

    fn name(message: &Message) -> String {
        Name::of(message).as_str().to_owned()
    }

    #[test]
    fn a_message_is_named_without_what_it_carries() {
        assert_eq!(name(&Message::WorktreePoll), "WorktreePoll");
        assert_eq!(name(&Message::Key(Shortcut::RefsMode)), "Key.RefsMode");
        let mode = worktrees::RefsMode::Worktrees;
        assert_eq!(name(&Message::RefsMode(mode)), "RefsMode.Worktrees");
        let typed = sidebar::Message::Filter("Secret".into());
        assert_eq!(name(&Message::Sidebar(typed)), "Sidebar.Filter");
        assert_eq!(name(&Message::Open("/Users/me/repo".into())), "Open");
        assert_eq!(name(&Message::WindowFocus(true)), "WindowFocus");
    }

    #[test]
    fn a_turn_is_logged_only_for_what_has_no_line_yet() {
        let ms = Duration::from_millis;
        let mut turn = Turn::new();
        assert!(!turn.unexplained(ms(49)));
        assert!(turn.unexplained(ms(50)), "held outside gf's code");
        // Many short messages add up without one being slow.
        turn.add(ms(30));
        turn.add(ms(30));
        assert!(turn.unexplained(ms(62)));
        // A slow update has its own line.
        turn.add(ms(200));
        assert!(!turn.unexplained(ms(200 + 45)));
        assert!(turn.unexplained(ms(200 + 60)));
    }
}
