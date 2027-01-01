//! The text of a [`super::CodeEditor`]: a rope with a cursor, a selection
//! and an undo history. It speaks iced's editor actions and positions
//! (`column` is in bytes), and keeps the line endings the text came with.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use iced::widget::text_editor::{Action, Cursor, Edit, Motion, Position};
use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use crate::widgets::virtual_list;

const MAX_STEPS: usize = 1_000;
/// Changes remembered for [`Buffer::changed_since`].
const MAX_CHANGES: usize = 64;
/// Columns between tab stops, as the text is shaped with.
const TAB_STOP: usize = 8;

/// What a press of the mouse selects, and a drag after it grows by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Letter,
    Word,
    Line,
}

/// One change to the text: `removed` at byte `at` became `inserted`.
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    before: Selection,
    after: Selection,
}

/// Bytes into the text; no selection when both are the same.
#[derive(Debug, Clone, Copy, Default)]
struct Selection {
    anchor: usize,
    head: usize,
}

impl Selection {
    fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

pub struct Buffer {
    /// Tells a widget its text is another one.
    id: u64,
    rope: Rope,
    at: Selection,
    /// What breaks a line that is typed or pasted; `None` when the text
    /// mixes both.
    ending: Option<&'static str>,
    /// The column Up and Down aim for.
    goal: Option<usize>,
    unit: Unit,
    /// What the press selected: a drag keeps it.
    origin: Range<usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The next letter typed joins the last step.
    joins: bool,
    revision: u64,
    /// The first line each of the last changes touched.
    changes: VecDeque<usize>,
}

impl std::fmt::Debug for Buffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Buffer")
            .field("bytes", &self.rope.len_bytes())
            .field("steps", &self.undo.len())
            .finish_non_exhaustive()
    }
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let lines = text.matches('\n').count();
        let ending = match text.matches("\r\n").count() {
            0 => Some("\n"),
            n if n == lines => Some("\r\n"),
            _ => None,
        };
        Self {
            id: ID.fetch_add(1, Ordering::Relaxed),
            rope: Rope::from_str(text),
            at: Selection::default(),
            ending,
            goal: None,
            unit: Unit::Letter,
            origin: 0..0,
            undo: Vec::new(),
            redo: Vec::new(),
            joins: false,
            revision: 0,
            changes: VecDeque::new(),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The first line changed after `revision` (0 when that is forgotten).
    pub fn changed_since(&self, revision: u64) -> usize {
        let behind = usize::try_from(self.revision - revision).unwrap_or(usize::MAX);
        if behind > self.changes.len() {
            return 0;
        }
        let skip = self.changes.len() - behind;
        self.changes.range(skip..).copied().min().unwrap_or(0)
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is(&self, text: &str) -> bool {
        self.rope == text
    }

    /// Lines, counting the empty one after a last line break.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// Line `index` without its line break.
    pub fn line(&self, index: usize) -> Cow<'_, str> {
        if index >= self.line_count() {
            return Cow::Borrowed("");
        }
        let line = self.rope.line(index);
        let mut text = line
            .as_str()
            .map_or_else(|| Cow::Owned(line.to_string()), Cow::Borrowed);
        let end = text.strip_suffix('\n').unwrap_or(&text);
        let len = end.strip_suffix('\r').unwrap_or(end).len();
        match &mut text {
            Cow::Borrowed(s) => *s = &s[..len],
            Cow::Owned(s) => s.truncate(len),
        }
        text
    }

    /// Byte where line `index` starts.
    pub fn line_start(&self, index: usize) -> usize {
        self.rope.line_to_byte(index.min(self.line_count()))
    }

    /// The place at or before `at`, in bytes.
    pub fn offset(&self, at: Position) -> usize {
        let line = at.line.min(self.line_count() - 1);
        self.line_start(line) + self.line(line).floor_char_boundary(at.column)
    }

    pub fn position(&self, at: usize) -> Position {
        let line = self.rope.byte_to_line(at.min(self.len()));
        Position {
            line,
            column: at - self.line_start(line),
        }
    }

    pub fn cursor(&self) -> Cursor {
        Cursor {
            position: self.position(self.at.head),
            selection: (self.at.anchor != self.at.head).then(|| self.position(self.at.anchor)),
        }
    }

    pub fn selection(&self) -> Option<String> {
        let range = self.at.range();
        (!range.is_empty()).then(|| self.slice(range))
    }

    fn slice(&self, range: Range<usize>) -> String {
        let chars = self.rope.byte_to_char(range.start)..self.rope.byte_to_char(range.end);
        self.rope.slice(chars).to_string()
    }

    /// Moves the cursor, or selects.
    pub fn move_to(&mut self, cursor: Cursor) {
        let head = self.offset(cursor.position);
        let anchor = cursor.selection.map_or(head, |at| self.offset(at));
        self.select(Selection { anchor, head });
    }

    fn select(&mut self, at: Selection) {
        self.at = at;
        self.goal = None;
        self.joins = false;
    }

    /// A press at `at`, which selects a `unit`, or up to there (`extend`).
    pub fn press(&mut self, at: Position, unit: Unit, extend: bool) {
        let at = self.offset(at);
        self.unit = unit;
        if extend {
            self.origin = self.at.anchor..self.at.anchor;
            self.drag_to(at);
        } else {
            self.origin = self.unit_at(at);
            let Range { start, end } = self.origin;
            self.select(Selection {
                anchor: start,
                head: end,
            });
        }
    }

    pub fn drag(&mut self, at: Position) {
        let at = self.offset(at);
        self.drag_to(at);
    }

    fn drag_to(&mut self, at: usize) {
        let to = self.unit_at(at);
        let Range { start, end } = self.origin;
        self.select(if to.start < start {
            Selection {
                anchor: end,
                head: to.start,
            }
        } else {
            Selection {
                anchor: start,
                head: to.end.max(end),
            }
        });
    }

    fn unit_at(&self, at: usize) -> Range<usize> {
        let position = self.position(at);
        let start = self.line_start(position.line);
        let line = self.line(position.line);
        match self.unit {
            Unit::Letter => at..at,
            Unit::Word => {
                let mut segments = line.split_word_bound_indices();
                let found = segments.find(|(i, s)| position.column < i + s.len());
                let found = found.or_else(|| line.split_word_bound_indices().next_back());
                found.map_or(at..at, |(i, s)| start + i..start + i + s.len())
            }
            Unit::Line => start..start + line.len(),
        }
    }

    /// Runs an action of iced's editor; whether it changed the text. Those
    /// that name a point on screen are the widget's to make into places.
    pub fn perform(&mut self, action: Action) -> bool {
        match action {
            Action::Move(motion) => self.motion(motion, false),
            Action::Select(motion) => self.motion(motion, true),
            Action::SelectWord | Action::SelectLine => {
                let cursor = self.cursor().position;
                let unit = if matches!(action, Action::SelectWord) {
                    Unit::Word
                } else {
                    Unit::Line
                };
                self.press(cursor, unit, false);
            }
            Action::SelectAll => self.select(Selection {
                anchor: 0,
                head: self.len(),
            }),
            Action::Edit(edit) => return self.edit(edit),
            Action::Click(_) | Action::Drag(_) | Action::Scroll { .. } => {}
        }
        false
    }

    fn edit(&mut self, edit: Edit) -> bool {
        let selected = self.at.range();
        match edit {
            Edit::Insert(c) => self.replace_selection(c.encode_utf8(&mut [0; 4])),
            Edit::Paste(text) => self.replace_selection(&text),
            Edit::Enter => self.replace_selection("\n"),
            Edit::Backspace | Edit::Delete => {
                let range = if !selected.is_empty() {
                    selected
                } else if matches!(edit, Edit::Backspace) {
                    self.left(selected.start)..selected.start
                } else {
                    selected.start..self.right(selected.start)
                };
                let after = Selection::caret(range.start);
                self.change(range, String::new(), after)
            }
            // The owner of the buffer indents: it knows with what.
            Edit::Indent | Edit::Unindent => false,
        }
    }

    fn replace_selection(&mut self, text: &str) -> bool {
        let text = self.with_ending(text);
        let range = self.at.range();
        let after = Selection::caret(range.start + text.len());
        self.change(range, text, after)
    }

    /// `text` with its line breaks made the buffer's.
    pub fn with_ending(&self, text: &str) -> String {
        let plain = text.replace("\r\n", "\n").replace('\r', "\n");
        let ending = self.ending.unwrap_or_else(|| {
            let line = self.cursor().position.line;
            let next = self.line_start(line + 1);
            if next >= 2 && self.slice(next - 2..next) == "\r\n" {
                "\r\n"
            } else {
                "\n"
            }
        });
        if ending == "\n" {
            plain
        } else {
            plain.replace('\n', ending)
        }
    }

    /// Puts `new` in place of `range` and selects `cursor`, as one step of
    /// its own.
    pub fn splice(&mut self, range: Range<usize>, new: String, cursor: Cursor) {
        let before = self.at;
        let removed = self.slice(range.clone());
        self.replace(range.start, removed.len(), &new);
        self.move_to(cursor);
        self.redo.clear();
        self.push(Step {
            at: range.start,
            removed,
            inserted: new,
            before,
            after: self.at,
        });
    }

    fn change(&mut self, range: Range<usize>, new: String, after: Selection) -> bool {
        let removed = self.slice(range.clone());
        if removed == new {
            self.select(after);
            return false;
        }
        let step = Step {
            at: range.start,
            removed,
            inserted: new,
            before: self.at,
            after,
        };
        self.replace(step.at, step.removed.len(), &step.inserted);
        let joins = self.joins;
        // A paste is not: ⌘Z after typing behind it would take it along.
        let letter = |typed: &str, other: &str| other.is_empty() && typed.chars().count() == 1;
        let one_letter =
            letter(&step.inserted, &step.removed) || letter(&step.removed, &step.inserted);
        self.select(after);
        self.redo.clear();
        let last = self.undo.last_mut().filter(|_| joins);
        if !last.is_some_and(|last| join(last, &step)) {
            self.push(step);
        }
        self.joins = one_letter;
        true
    }

    fn replace(&mut self, at: usize, len: usize, new: &str) {
        let line = self.rope.byte_to_line(at);
        let start = self.rope.byte_to_char(at);
        let end = self.rope.byte_to_char(at + len);
        self.rope.remove(start..end);
        self.rope.insert(start, new);
        self.revision += 1;
        if self.changes.len() == MAX_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back(line);
    }

    fn push(&mut self, step: Step) {
        if self.undo.len() == MAX_STEPS {
            self.undo.remove(0);
        }
        self.undo.push(step);
    }

    /// What is typed next is a step of its own.
    pub fn end_step(&mut self) {
        self.joins = false;
    }

    pub fn can_step(&self, redo: bool) -> bool {
        !if redo { &self.redo } else { &self.undo }.is_empty()
    }

    /// The text and cursor before (`redo`: after) the last step; returns the
    /// text that this put in.
    pub fn step(&mut self, redo: bool) -> Option<&str> {
        let from = if redo { &mut self.redo } else { &mut self.undo };
        let step = from.pop()?;
        let (old, new, at) = if redo {
            (&step.removed, &step.inserted, step.after)
        } else {
            (&step.inserted, &step.removed, step.before)
        };
        self.replace(step.at, old.len(), new);
        self.select(at);
        let to = if redo { &mut self.undo } else { &mut self.redo };
        to.push(step);
        let step = to.last()?;
        Some(if redo { &step.inserted } else { &step.removed })
    }

    fn motion(&mut self, motion: Motion, select: bool) {
        let range = self.at.range();
        let from = match motion {
            // Out of a selection by the side the key points to.
            Motion::Left if !select && !range.is_empty() => {
                return self.select(Selection::caret(range.start));
            }
            Motion::Right if !select && !range.is_empty() => {
                return self.select(Selection::caret(range.end));
            }
            _ => self.at.head,
        };
        let position = self.position(from);
        let start = self.line_start(position.line);
        let line = self.line(position.line).into_owned();
        let mut goal = None;
        let to = match motion {
            Motion::Left => self.left(from),
            Motion::Right => self.right(from),
            Motion::Home => start,
            Motion::End => start + line.len(),
            Motion::WordLeft if position.column == 0 => self.left(from),
            Motion::WordRight if position.column >= line.len() => self.right(from),
            Motion::WordLeft => line
                .split_word_bound_indices()
                .rfind(|(i, s)| *i < position.column && !s.trim().is_empty())
                .map_or(start, |(i, _)| start + i),
            Motion::WordRight => line
                .split_word_bound_indices()
                .find(|(i, s)| i + s.len() > position.column && !s.trim().is_empty())
                .map_or(start + line.len(), |(i, s)| start + i + s.len()),
            Motion::Up | Motion::Down => {
                let column = self
                    .goal
                    .unwrap_or_else(|| columns(line.get(..position.column).unwrap_or(&line)));
                goal = Some(column);
                if matches!(motion, Motion::Up) {
                    match position.line {
                        0 => 0,
                        n => self.line_start(n - 1) + byte_at(&self.line(n - 1), column),
                    }
                } else if position.line + 1 < self.line_count() {
                    let next = position.line + 1;
                    self.line_start(next) + byte_at(&self.line(next), column)
                } else {
                    self.len()
                }
            }
            Motion::DocumentStart => 0,
            Motion::DocumentEnd => self.len(),
            // A page is what is in view: the owner moves line by line.
            Motion::PageUp | Motion::PageDown => from,
        };
        let anchor = if select { self.at.anchor } else { to };
        self.select(Selection { anchor, head: to });
        self.goal = goal;
    }

    /// One letter (as seen) before `at`.
    fn left(&self, at: usize) -> usize {
        let position = self.position(at);
        let start = self.line_start(position.line);
        if position.column == 0 {
            return position
                .line
                .checked_sub(1)
                .map_or(0, |n| self.line_start(n) + self.line(n).len());
        }
        let line = self.line(position.line);
        let before = line.get(..position.column).unwrap_or(&line);
        let letter = before.graphemes(true).next_back().map_or(0, str::len);
        start + before.len() - letter
    }

    /// One letter (as seen) after `at`.
    fn right(&self, at: usize) -> usize {
        let position = self.position(at);
        let line = self.line(position.line);
        let Some(after) = line.get(position.column..).filter(|s| !s.is_empty()) else {
            return if position.line + 1 < self.line_count() {
                self.line_start(position.line + 1)
            } else {
                self.len()
            };
        };
        at + after.graphemes(true).next().map_or(0, str::len)
    }
}

/// Columns a line takes in the editor.
pub fn columns(line: &str) -> usize {
    let mut pieces = line.split('\t').map(virtual_list::columns);
    let first = pieces.next().unwrap_or(0);
    pieces.fold(first, |at, piece| (at / TAB_STOP + 1) * TAB_STOP + piece)
}

/// The byte of `line` at screen `column`, or before.
fn byte_at(line: &str, column: usize) -> usize {
    let mut at = 0;
    for (i, c) in line.char_indices() {
        at = if c == '\t' {
            (at / TAB_STOP + 1) * TAB_STOP
        } else {
            at + virtual_list::char_columns(c)
        };
        if at > column {
            return i;
        }
    }
    line.len()
}

/// Joins `step` to `last` when both are one run of typing (up to the next
/// word) or of ⌫, so ⌘Z takes back more than a letter.
fn join(last: &mut Step, step: &Step) -> bool {
    let one = |s: &str| s.chars().count() == 1 && !s.contains('\n');
    if step.removed.is_empty() && one(&step.inserted) {
        let new_word =
            last.inserted.ends_with(char::is_whitespace) && !step.inserted.trim().is_empty();
        if last.removed.is_empty()
            && !last.inserted.contains('\n')
            && last.at + last.inserted.len() == step.at
            && !new_word
        {
            last.inserted.push_str(&step.inserted);
            last.after = step.after;
            return true;
        }
    }
    if step.inserted.is_empty()
        && one(&step.removed)
        && last.inserted.is_empty()
        && step.at + step.removed.len() == last.at
    {
        last.at = step.at;
        last.removed.insert_str(0, &step.removed);
        last.after = step.after;
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn at(line: usize, column: usize) -> Position {
        Position { line, column }
    }

    fn buffer(text: &str, line: usize, column: usize) -> Buffer {
        let mut buffer = Buffer::new(text);
        buffer.move_to(Cursor {
            position: at(line, column),
            selection: None,
        });
        buffer
    }

    fn head(buffer: &Buffer) -> (usize, usize) {
        let at = buffer.cursor().position;
        (at.line, at.column)
    }

    #[test]
    fn undo_after_typing_behind_a_paste_keeps_the_paste() {
        let mut b = buffer("", 0, 0);
        b.perform(Action::Edit(Edit::Paste(Arc::new("foo()".into()))));
        b.perform(Action::Edit(Edit::Insert(';')));
        b.step(false);
        assert_eq!(b.text(), "foo()");
    }

    #[test]
    fn the_cursor_moves_by_letters_words_and_lines() {
        let mut b = buffer("let 한글 = 1;\r\n\tx\n\nlast line", 0, 0);
        let mut go = |motion| {
            b.perform(Action::Move(motion));
            head(&b)
        };
        assert_eq!(go(Motion::WordRight), (0, 3));
        assert_eq!(go(Motion::WordRight), (0, 10));
        assert_eq!(go(Motion::Left), (0, 7), "one syllable");
        assert_eq!(go(Motion::End), (0, 15), "before the \\r\\n");
        assert_eq!(go(Motion::Right), (1, 0), "over it");
        assert_eq!(go(Motion::Left), (0, 15));
        assert_eq!(go(Motion::WordLeft), (0, 14));
        // Column 13 is past the short lines: kept until they are passed.
        assert_eq!(go(Motion::Down), (1, 2));
        assert_eq!(go(Motion::Down), (2, 0));
        assert_eq!(go(Motion::Down), (3, 9));
        assert_eq!(go(Motion::Down), (3, 9));
        assert_eq!(go(Motion::DocumentStart), (0, 0));
        assert_eq!(go(Motion::Up), (0, 0));
    }

    #[test]
    fn a_drag_grows_by_what_the_press_selected() {
        let mut b = buffer("one two three\nfour\n", 0, 0);
        b.press(at(0, 5), Unit::Word, false);
        assert_eq!(b.selection().as_deref(), Some("two"));
        b.drag(at(0, 9));
        assert_eq!(b.selection().as_deref(), Some("two three"));
        b.drag(at(0, 1));
        assert_eq!(b.selection().as_deref(), Some("one two"));
        b.press(at(0, 2), Unit::Line, false);
        b.drag(at(1, 1));
        assert_eq!(b.selection().as_deref(), Some("one two three\nfour"));
        b.press(at(0, 4), Unit::Letter, false);
        assert_eq!(b.selection(), None);
        b.press(at(1, 2), Unit::Letter, true);
        assert_eq!(b.selection().as_deref(), Some("two three\nfo"));
    }

    #[test]
    fn typed_and_pasted_line_breaks_are_the_texts_own() {
        let mut b = buffer("a\r\nb\r\n", 0, 1);
        b.perform(Action::Edit(Edit::Paste(Arc::new("\n1\r\n2\r3".into()))));
        assert_eq!(b.text(), "a\r\n1\r\n2\r\n3\r\nb\r\n");
        let mut mixed = buffer("a\nb\r\nc\n", 1, 1);
        mixed.perform(Action::Edit(Edit::Enter));
        assert_eq!(mixed.text(), "a\nb\r\n\r\nc\n", "as the line typed in");
        assert!(mixed.perform(Action::Edit(Edit::Backspace)));
        assert_eq!(mixed.text(), "a\nb\r\nc\n", "a \\r\\n goes as one");
    }

    #[test]
    fn changes_name_the_first_line_they_touched() {
        let mut b = buffer("a\nb\nc\n", 2, 0);
        let seen = b.revision();
        b.perform(Action::Edit(Edit::Insert('x')));
        b.move_to(Cursor {
            position: at(1, 0),
            selection: None,
        });
        b.perform(Action::Edit(Edit::Insert('y')));
        assert_eq!(b.changed_since(seen), 1);
        assert_eq!(b.changed_since(b.revision() - 1), 1);
        for _ in 0..=MAX_CHANGES {
            b.perform(Action::Edit(Edit::Insert('z')));
        }
        assert_eq!(b.changed_since(seen), 0, "too far back");
    }
}
