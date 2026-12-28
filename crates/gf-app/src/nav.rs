//! Keyboard navigation between and inside panels.
//!
//! The app keeps one active [`Pane`]. While no text field has focus, the
//! arrow keys and friends go to that pane: each feature turns a [`Nav`]
//! into its own message (select the next commit, stage a file, ...) plus a
//! scroll that keeps the selection in view. Keys a pane does not use fall
//! back to the app (←/→ move between panes).

use iced::advanced::widget::operation::{Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::widget::operation;
use iced::widget::scrollable::AbsoluteOffset;
use iced::{Rectangle, Task, Vector};

use crate::widgets::virtual_list::ScrollPos;

/// Panels that take keyboard focus, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pane {
    Sidebar,
    #[default]
    History,
    /// Files of the commit shown in the history mode.
    Files,
    /// Working tree list.
    Changes,
    /// Pull or merge requests.
    Requests,
    /// The text of the picked one.
    Request,
    /// The diff (or blame / conflict view) under the list.
    Diff,
    /// The files of the Files tab, as folders.
    Tree,
    /// The file picked there.
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Left,
    Right,
    Enter,
    Space,
    Tab,
    /// A plain letter or symbol (by physical key, so it works with the
    /// Korean input method).
    Char(char),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nav {
    pub key: Key,
    pub shift: bool,
}

impl Nav {
    #[cfg(test)]
    pub fn plain(key: Key) -> Self {
        Self { key, shift: false }
    }
}

/// What a pane did with a key: a message for itself and/or a scroll.
pub struct Moved<M> {
    pub message: Option<M>,
    pub task: Task<M>,
}

impl<M> Moved<M> {
    /// The key was used but nothing needs to happen (e.g. ↑ on the first row).
    pub fn stay() -> Self {
        Self {
            message: None,
            task: Task::none(),
        }
    }

    pub fn message(message: M) -> Self {
        Self {
            message: Some(message),
            task: Task::none(),
        }
    }

    pub fn with_task(mut self, task: Task<M>) -> Self {
        self.task = task;
        self
    }

    pub fn map<N>(self, f: impl Fn(M) -> N + Send + Clone + 'static) -> Moved<N>
    where
        M: Send + 'static,
        N: Send + 'static,
    {
        Moved {
            message: self.message.map(f.clone()),
            task: self.task.map(f),
        }
    }
}

/// Index after a movement key in a list of `len` rows; `page` rows fit on
/// screen. With nothing selected, ↓/PgDn/Home start at the top and
/// ↑/PgUp/End at the bottom. `None` for keys that do not move.
pub fn step(current: Option<usize>, len: usize, key: Key, page: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    let page = page.max(1);
    Some(match (current.map(|c| c.min(last)), key) {
        (_, Key::Home) => 0,
        (_, Key::End) => last,
        (None, Key::Down | Key::PageDown) => 0,
        (None, Key::Up | Key::PageUp) => last,
        (Some(c), Key::Up) => c.saturating_sub(1),
        (Some(c), Key::Down) => (c + 1).min(last),
        (Some(c), Key::PageUp) => c.saturating_sub(page),
        (Some(c), Key::PageDown) => (c + page).min(last),
        _ => return None,
    })
}

/// Like [`step`], but lands only on rows where `stop` holds: it keeps going
/// the way the key moves and falls back the other way at the list's end.
/// Stays on `current` when no other row can be a stop.
pub fn step_to(
    current: Option<usize>,
    len: usize,
    key: Key,
    page: usize,
    stop: impl Fn(usize) -> bool,
) -> Option<usize> {
    let target = step(current, len, key, page)?;
    let forward = match (current, key) {
        (_, Key::Home) => true,
        (_, Key::End) => false,
        (Some(c), _) => target >= c,
        (None, _) => matches!(key, Key::Down | Key::PageDown),
    };
    let ahead = |from: usize| (from..len).find(|&i| stop(i));
    let behind = |from: usize| (0..=from).rev().find(|&i| stop(i));
    let found = if forward {
        ahead(target).or_else(|| behind(target))
    } else {
        behind(target).or_else(|| ahead(target))
    };
    found.or(current)
}

/// Rows that fit in the list's viewport.
pub fn page(pos: ScrollPos, row_height: f32) -> usize {
    if row_height <= 0.0 || pos.height <= 0.0 {
        return 10;
    }
    // Truncation is intended: whole rows.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rows = (pos.height / row_height) as usize;
    rows.saturating_sub(1).max(1)
}

/// Offset that brings row `index` into view, or `None` if it is visible.
pub fn reveal_offset(pos: ScrollPos, index: usize, row_height: f32) -> Option<f32> {
    #[allow(clippy::cast_precision_loss)]
    let top = index as f32 * row_height;
    reveal_span(pos, top, row_height)
}

/// [`reveal_offset`] for what begins at `top` and is `height` tall; of what
/// is taller than the view, its beginning.
pub fn reveal_span(pos: ScrollPos, top: f32, height: f32) -> Option<f32> {
    let bottom = top + height;
    if top < pos.offset {
        Some(top)
    } else if pos.height > 0.0 && bottom > pos.offset + pos.height {
        Some((bottom - pos.height).min(top)).filter(|y| *y > pos.offset)
    } else {
        None
    }
}

/// Scrolls list `id` so row `index` is visible.
pub fn reveal<M: Send + 'static>(
    id: &'static str,
    pos: ScrollPos,
    index: usize,
    row_height: f32,
) -> Task<M> {
    match reveal_offset(pos, index, row_height) {
        Some(y) => scroll_y(id, y),
        None => Task::none(),
    }
}

/// [`reveal`] for a list whose owner cannot tell how much of it is in view
/// (it just opened, or a small window cuts it): the list is measured.
pub fn reveal_row<M: Send + 'static>(id: &'static str, index: usize, row_height: f32) -> Task<M> {
    iced::advanced::widget::operate(FindRow {
        list: Id::new(id),
        index,
        row_height,
        found: None,
    })
    .then(move |y| scroll_y(id, y))
}

struct FindRow {
    list: Id,
    index: usize,
    row_height: f32,
    /// Where to scroll, when the row is out of view.
    found: Option<f32>,
}

impl Operation<f32> for FindRow {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<f32>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(&self.list) {
            let pos = ScrollPos {
                offset: translation.y,
                height: bounds.height,
                ..ScrollPos::default()
            };
            self.found = reveal_offset(pos, self.index, self.row_height);
        }
    }

    fn finish(&self) -> Outcome<f32> {
        self.found.map_or(Outcome::None, Outcome::Some)
    }
}

/// Scrolls list `id` vertically to `y`, keeping the sideways position.
pub fn scroll_y<M: Send + 'static>(id: &'static str, y: f32) -> Task<M> {
    operation::scroll_to(
        id,
        AbsoluteOffset {
            x: None,
            y: Some(y.max(0.0)),
        },
    )
}

/// Shows the container `piece` of list `id` with `above` pixels over it,
/// wherever the layout has put it. One that is in view stays where it is.
pub fn reveal_piece<M: Send + 'static>(id: &'static str, piece: Id, above: f32) -> Task<M> {
    iced::advanced::widget::operate(FindPiece {
        list: Id::new(id),
        piece,
        above,
        view: None,
        found: None,
    })
    .then(move |y| scroll_y(id, y))
}

struct FindPiece {
    list: Id,
    piece: Id,
    above: f32,
    /// Top of the list's content, its offset and the height in view.
    view: Option<(f32, f32, f32)>,
    /// Top and bottom of the piece in the content.
    found: Option<(f32, f32)>,
}

/// Where to scroll for `top..bottom`, which starts `above` pixels under what
/// is to be seen with it; `None` when all of it is in view.
fn piece_offset((top, bottom): (f32, f32), above: f32, offset: f32, height: f32) -> Option<f32> {
    let start = top - above;
    if start < offset {
        // A few lines before it, too.
        Some((start - height / 4.0).max(0.0))
    } else if bottom > offset + height {
        // The start matters more than the end.
        Some((bottom - height).min(start))
    } else {
        None
    }
}

impl Operation<f32> for FindPiece {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<f32>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(&self.list) {
            self.view = Some((content.y, translation.y, bounds.height));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.piece)
            && let Some((top, ..)) = self.view
        {
            self.found = Some((bounds.y - top, bounds.y + bounds.height - top));
        }
    }

    fn finish(&self) -> Outcome<f32> {
        self.found
            .zip(self.view)
            .and_then(|(piece, (_, offset, height))| {
                piece_offset(piece, self.above, offset, height)
            })
            .map_or(Outcome::None, Outcome::Some)
    }
}

/// Scrolls list `id` vertically by `dy`.
pub fn scroll_by<M: Send + 'static>(id: &'static str, dy: f32) -> Task<M> {
    operation::scroll_by(id, AbsoluteOffset { x: 0.0, y: dy })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_scrolled_to_only_when_it_is_out_of_view() {
        // 100 pixels in view from 200 on; the line above it takes 10.
        let at = |piece| piece_offset(piece, 10.0, 200.0, 100.0);
        assert_eq!(at((220.0, 260.0)), None);
        assert_eq!(at((280.0, 330.0)), Some(230.0), "just far enough");
        assert_eq!(at((400.0, 700.0)), Some(390.0), "its start, when too tall");
        assert_eq!(at((120.0, 160.0)), Some(85.0), "with a little above it");
        assert_eq!(at((10.0, 20.0)), Some(0.0));
    }

    #[test]
    fn step_to_skips_rows_that_are_not_stops() {
        // Rows 0 and 3 are open folders; the rest are files.
        let stop = |i: usize| i != 0 && i != 3;
        assert_eq!(step_to(Some(2), 6, Key::Down, 3, stop), Some(4));
        assert_eq!(step_to(Some(4), 6, Key::Up, 3, stop), Some(2));
        assert_eq!(step_to(Some(1), 6, Key::Up, 3, stop), Some(1), "stays");
        assert_eq!(step_to(None, 6, Key::Down, 3, stop), Some(1));
        assert_eq!(step_to(Some(5), 6, Key::Home, 3, stop), Some(1));
        assert_eq!(step_to(Some(1), 6, Key::PageDown, 2, stop), Some(4));
        assert_eq!(step_to(Some(0), 6, Key::Down, 3, stop), Some(1));
        assert_eq!(step_to(Some(0), 1, Key::Down, 3, |_| false), Some(0));
        assert_eq!(step_to(Some(1), 6, Key::Char('x'), 3, stop), None);
    }

    #[test]
    fn steps_clamp_and_start_at_the_ends() {
        assert_eq!(step(None, 5, Key::Down, 3), Some(0));
        assert_eq!(step(None, 5, Key::Up, 3), Some(4));
        assert_eq!(step(Some(0), 5, Key::Up, 3), Some(0));
        assert_eq!(step(Some(4), 5, Key::Down, 3), Some(4));
        assert_eq!(step(Some(1), 5, Key::PageDown, 3), Some(4));
        assert_eq!(step(Some(4), 5, Key::PageUp, 3), Some(1));
        assert_eq!(step(Some(2), 5, Key::End, 3), Some(4));
        assert_eq!(step(Some(9), 5, Key::Up, 3), Some(3), "stale index clamped");
        assert_eq!(step(Some(1), 5, Key::Enter, 3), None);
        assert_eq!(step(None, 0, Key::Down, 3), None);
    }

    #[test]
    fn reveals_rows_outside_the_viewport() {
        let pos = ScrollPos {
            offset: 100.0,
            height: 50.0,
            ..ScrollPos::default()
        };
        // Rows of 10px: 10..15 are visible.
        assert_eq!(reveal_offset(pos, 12, 10.0), None);
        assert_eq!(reveal_offset(pos, 5, 10.0), Some(50.0));
        assert_eq!(reveal_offset(pos, 20, 10.0), Some(160.0));
        assert_eq!(page(pos, 10.0), 4);
    }
}
