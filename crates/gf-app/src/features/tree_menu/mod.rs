//! The worktrees of a project, under its tab in the tab bar (`⎇ main ▾`): all
//! of them, whether a tab shows them yet or not.
//!
//! ```text
//! ┌─────────────────────────────────────┐
//! │ ●  ⎇ main            main worktree × │
//! │    ⎇ feature/a    ? needs approval   │
//! │    ⎇ feature/b                       │
//! │ ↑↓ move · ⏎ switch · ⌘W close · esc  │
//! └─────────────────────────────────────┘
//! ```
//!
//! The order is the WORKTREES panel's, so a worktree keeps its place when it
//! is opened, closed or used. Only an open one has a `×`. What to make, remove or merge is left to the WORKTREES panel.

use crate::theme::space;
use std::path::{Path, PathBuf};

use iced::widget::{Column, button, container, row, scrollable, text};
use iced::{Element, Length, Padding};

use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, format, trailing};

/// Id of the scrollable list.
pub const LIST_ID: &str = "gf-tree-menu";

/// Rows shown at once; more scroll.
const ROWS: u8 = 14;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its branch, or the commit it is on.
    pub label: String,
    pub path: PathBuf,
    /// Its index among the open worktrees; `None`: no tab shows it.
    pub tab: Option<usize>,
    pub note: Note,
}

/// What a row says beside the name: the most pressing thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    None,
    /// An agent waits for the user.
    Asking,
    /// Its folder was removed outside gf; the tab holds unsaved work.
    Gone,
    Main,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Goes to the worktree at this path, opening it when no tab shows it.
    Pick(PathBuf),
    /// Closes the tab of the worktree at this path.
    Close(PathBuf),
    Dismiss,
}

#[derive(Debug, Clone)]
pub struct State {
    /// The project's repository ([`gf_git::Repository::common_dir`]).
    pub repo: PathBuf,
    /// The highlighted worktree, by path: rows come and go meanwhile.
    on: PathBuf,
}

impl State {
    /// Opened on the worktree at `on`.
    pub fn new(repo: PathBuf, on: PathBuf) -> Self {
        Self { repo, on }
    }

    fn position(&self, rows: &[Row]) -> usize {
        rows.iter().position(|r| r.path == self.on).unwrap_or(0)
    }

    pub fn selected<'r>(&self, rows: &'r [Row]) -> Option<&'r Row> {
        rows.get(self.position(rows))
    }

    pub fn move_by(&mut self, rows: &[Row], by: isize) {
        let to = self.position(rows).saturating_add_signed(by);
        self.select(rows, to);
    }

    /// Highlights row `i`, or the last one.
    fn select(&mut self, rows: &[Row], i: usize) {
        if let Some(row) = rows.get(i.min(rows.len().saturating_sub(1))) {
            self.on.clone_from(&row.path);
        }
    }

    /// The worktree at `closed` lost its tab: the highlight stays on that row,
    /// which git may spell another way, or on what took the place of one that
    /// is gone.
    pub fn closed(&mut self, closed: &Path, before: &[Row], after: &[Row]) {
        if self.on == closed {
            let i = self.position(before);
            self.select(after, i);
        }
    }

    /// Scrolls the highlighted row into view.
    pub fn reveal<M: Send + 'static>(&self, t: &Tokens, rows: &[Row]) -> iced::Task<M> {
        let i = self.position(rows);
        crate::nav::reveal_row(LIST_ID, i, row_height(t))
    }

    pub fn view<'a>(&self, t: &'a Tokens, rows: &[Row], active: usize) -> Element<'a, Message> {
        let selected = self.position(rows);
        let mut list = Column::new();
        for (i, row) in rows.iter().enumerate() {
            let here = row.tab == Some(active);
            list = list.push(line(t, row, i == selected, here));
        }
        let list = scrollable(list)
            .id(LIST_ID)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(4).scroller_width(4),
            ));
        let list = container(list).max_height(f32::from(ROWS) * row_height(t));
        let footer = container(dim(t, "↑↓ move · ⏎ switch · ⌘W close · esc")).padding(t.pad_x(4.0));
        container(Column::with_children([list.into(), footer.into()]).spacing(space::S))
            .padding(Padding::from([t.gap(4.0), t.gap(4.0)]))
            .width(Length::Fill)
            .style(style::tooltip(t))
            .into()
    }
}

/// How wide the menu is.
pub fn width(t: &Tokens) -> f32 {
    t.cols(50)
}

fn row_height(t: &Tokens) -> f32 {
    t.row_height()
}

fn line<'a>(t: &'a Tokens, row: &Row, selected: bool, here: bool) -> Element<'a, Message> {
    let open = row.tab.is_some();
    let icon = if open { t.branch() } else { t.dim };
    let label = format!("⎇ {}", format::truncate(&row.label, 30));
    let note = match row.note {
        Note::None => None,
        Note::Asking => Some(colored(t, "? needs approval", t.warning())),
        Note::Gone => Some(colored(t, "folder removed", t.error())),
        Note::Main => Some(dim(t, "main worktree")),
    };
    let content = row![
        widgets::pointer_mark(t, selected),
        container(colored(t, if here { "●" } else { " " }, t.accent()))
            .width(Length::Fixed(t.glyph_width())),
        container(widgets::icon_text(t, &label, t.font_size, icon, Some(t.fg)))
            .width(Length::Fill)
            .clip(true),
        note.map(|note| note.wrapping(text::Wrapping::None)),
        trailing::close_room(t),
    ]
    .spacing(space::S)
    .height(Length::Fill)
    .align_y(iced::Alignment::Center);
    let pick = button(content)
        .width(Length::Fill)
        .height(row_height(t))
        .padding(t.pad_x(4.0))
        .style(style::row_button(t, selected))
        .on_press(Message::Pick(row.path.clone()));
    if !open {
        return pick.into();
    }
    let hint = "close its tab · the folder and the branch stay";
    let close = Message::Close(row.path.clone());
    trailing::closable(t, pick, selected, hint, close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(names: &[(&str, Option<usize>)]) -> Vec<Row> {
        let row = |(name, tab): &(&str, Option<usize>)| Row {
            label: (*name).into(),
            path: name.into(),
            tab: *tab,
            note: Note::None,
        };
        names.iter().map(row).collect()
    }

    fn on(state: &State, rows: &[Row]) -> String {
        state.selected(rows).expect("a row").label.clone()
    }

    #[test]
    fn the_highlight_moves_within_the_rows() {
        let r = rows(&[("main", Some(0)), ("a", Some(1)), ("b", None)]);
        let mut s = State::new("repo".into(), "a".into());
        assert_eq!(on(&s, &r), "a");
        s.move_by(&r, 5);
        assert_eq!(on(&s, &r), "b");
        s.move_by(&r, -5);
        assert_eq!(on(&s, &r), "main");
    }

    #[test]
    fn the_highlight_stays_on_its_worktree_when_one_is_opened_above() {
        let mut s = State::new("repo".into(), "b".into());
        let r = rows(&[("main", Some(0)), ("new", Some(1)), ("b", None)]);
        assert_eq!(on(&s, &r), "b");
        s.move_by(&r, 0);
        assert_eq!(on(&s, &r), "b");
    }

    #[test]
    fn closing_a_removed_one_highlights_what_moves_into_its_place() {
        let before = rows(&[("main", Some(0)), ("a", Some(1)), ("b", Some(2))]);
        let after = rows(&[("main", Some(0)), ("b", Some(1))]);
        let mut s = State::new("repo".into(), "a".into());
        s.closed(Path::new("a"), &before, &after);
        assert_eq!(on(&s, &after), "b");
        // Another one closed: nothing moves.
        s.closed(Path::new("main"), &after, &before);
        assert_eq!(on(&s, &before), "b");
    }
}
