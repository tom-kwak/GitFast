//! Editing the shown work tree file: the text being edited, its undo
//! history (iced's editor has none) and what saving writes.
//!
//! The editor is as tall as the whole file and sits in a scrollable
//! (see `edit_view`): iced does not tell where an editor scrolled itself
//! to, which the line numbers need. So every line is laid out when editing
//! starts, and [`MAX_LINES`] keeps that short.

use std::borrow::Cow;
use std::sync::Arc;

use gf_core::GfError;
use iced::widget::text_editor::{Action, Content, Cursor, Edit, Position};

use crate::widgets::virtual_list::ScrollPos;

/// Longer files open in the external editor: laying out 6000 lines takes
/// half a second (`bench_editing`).
pub(super) const MAX_LINES: usize = 5_000;
/// Longer ones open for reading first: up to here the editor opens in
/// about 0.2 seconds (`bench_editing`).
pub(super) const DEFAULT_LINES: usize = 2_000;
const MAX_BYTES: usize = 512 * 1024;
/// Columns between tab stops in iced's editor.
const TAB_STOP: usize = 8;
const MAX_STEPS: usize = 1_000;

/// One change to the text: `removed` at byte `at` became `inserted`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    before: Place,
    after: Place,
}

/// A cursor and its selection. (`Cursor` is not `Eq`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    at: (usize, usize),
    selection: Option<(usize, usize)>,
}

impl From<Cursor> for Place {
    fn from(cursor: Cursor) -> Self {
        let pair = |p: Position| (p.line, p.column);
        Self {
            at: pair(cursor.position),
            selection: cursor.selection.map(pair),
        }
    }
}

impl From<Place> for Cursor {
    fn from(place: Place) -> Self {
        let position = |(line, column)| Position { line, column };
        Self {
            position: position(place.at),
            selection: place.selection.map(position),
        }
    }
}

pub struct Draft {
    pub(super) content: Content,
    /// `content` as text, to tell what an edit changed.
    text: String,
    /// What the file holds on disk, as far as is known.
    disk: Arc<str>,
    /// The line ending all of the file uses: new lines get it too. `None`
    /// when they are mixed, and each is kept as it is.
    ending: Option<&'static str>,
    /// One level of indentation, as in the rest of the file.
    indent: String,
    dirty: bool,
    pub(super) saving: bool,
    /// The file was written: what is shown under the editor is old.
    pub(super) saved: bool,
    pub(super) error: Option<GfError>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The next letter typed joins the last step.
    joins: bool,
    /// Widest line, in columns (only grows).
    pub(super) widest: usize,
    pub(super) scroll: ScrollPos,
    /// The line the file was opened for, until something is done here.
    pub(super) marked: Option<usize>,
    /// The user went to type here; it did not only open by itself.
    pub(super) wanted: bool,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("bytes", &self.text.len())
            .field("dirty", &self.dirty)
            .field("saving", &self.saving)
            .finish_non_exhaustive()
    }
}

impl Draft {
    /// Starts editing `text` with the cursor at `line` and byte `column`,
    /// or says why it cannot.
    pub fn new(text: &str, line: usize, column: usize) -> Result<Self, &'static str> {
        if too_large(text.len(), text.lines().count()) {
            return Err("too large to edit here (over 5000 lines or 512 KiB)");
        }
        let mut content = Content::with_text(text);
        // The editor splits lines at a `\r` of its own, the viewer does not.
        let lone_return = text.replace("\r\n", "\n").contains('\r');
        if lone_return || content.text() != text {
            return Err("its line endings cannot be kept when edited here");
        }
        content.move_to(Cursor {
            position: clamp(text, line, column),
            selection: None,
        });
        Ok(Self {
            content,
            text: text.to_owned(),
            disk: text.into(),
            ending: ending(text),
            indent: indent(text),
            dirty: false,
            saving: false,
            saved: false,
            error: None,
            undo: Vec::new(),
            redo: Vec::new(),
            joins: false,
            widest: text.lines().map(columns).max().unwrap_or(0),
            scroll: ScrollPos::default(),
            marked: None,
            wanted: false,
        })
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text to write: with the file's line ending on every line.
    pub fn result(&self) -> Cow<'_, str> {
        with_ending(&self.text, self.ending)
    }

    pub fn disk(&self) -> &Arc<str> {
        &self.disk
    }

    /// `text` was written to the file.
    pub fn written(&mut self, text: &Arc<str>) {
        self.disk = text.clone();
        self.saving = false;
        self.saved = true;
        self.error = None;
        self.joins = false;
        self.compare();
    }

    pub fn failed(&mut self, error: GfError) {
        self.saving = false;
        self.error = Some(error);
    }

    fn compare(&mut self) {
        self.dirty = *self.result() != *self.disk;
    }

    /// The cursor's line and its column on screen.
    pub fn cursor(&self) -> (usize, usize) {
        let at = self.content.cursor().position;
        let line = line(&self.text, at.line);
        (at.line, columns(line.get(..at.column).unwrap_or(line)))
    }

    /// Runs an editor action; whether it changed the text.
    pub fn perform(&mut self, action: Action) -> bool {
        if !action.is_edit() {
            self.joins = false;
            self.content.perform(action);
            return false;
        }
        let before = self.content.cursor().into();
        self.content.perform(action);
        self.changed(before)
    }

    /// Records what the content's last change did.
    fn changed(&mut self, before: Place) -> bool {
        let text = self.content.text();
        let Some((at, removed, inserted)) = difference(&self.text, &text) else {
            return false;
        };
        let step = Step {
            at,
            removed: removed.to_owned(),
            inserted: inserted.to_owned(),
            before,
            after: self.content.cursor().into(),
        };
        self.redo.clear();
        let last = self.undo.last_mut().filter(|_| self.joins);
        if !last.is_some_and(|last| join(last, &step)) {
            if self.undo.len() == MAX_STEPS {
                self.undo.remove(0);
            }
            self.undo.push(step);
        }
        self.joins = true;
        self.replaced(text);
        true
    }

    fn replaced(&mut self, text: String) {
        self.text = text;
        let cursor = self.content.cursor().position.line;
        self.widest = self.widest.max(columns(line(&self.text, cursor)));
        self.compare();
    }

    pub fn can_step(&self, redo: bool) -> bool {
        !if redo { &self.redo } else { &self.undo }.is_empty()
    }

    /// ⌘Z (or ⌘⇧Z): the text and cursor before (after) the last step.
    pub fn step(&mut self, redo: bool) -> bool {
        let from = if redo { &mut self.redo } else { &mut self.undo };
        let Some(step) = from.pop() else {
            return false;
        };
        let (old, new, place) = if redo {
            (&step.removed, &step.inserted, step.after)
        } else {
            (&step.inserted, &step.removed, step.before)
        };
        self.replace(step.at, old.len(), new);
        self.content.move_to(place.into());
        self.widest = self
            .widest
            .max(new.lines().map(columns).max().unwrap_or_default());
        let to = if redo { &mut self.undo } else { &mut self.redo };
        to.push(step);
        self.joins = false;
        true
    }

    /// Puts `new` in place of `len` bytes at `at`.
    fn replace(&mut self, at: usize, len: usize, new: &str) {
        let mut text = self.text.clone();
        text.replace_range(at..at + len, new);
        self.content.move_to(Cursor {
            position: position(&self.text, at + len),
            selection: (len > 0).then(|| position(&self.text, at)),
        });
        self.content.perform(Action::Edit(if new.is_empty() {
            Edit::Delete
        } else {
            Edit::Paste(Arc::new(new.to_owned()))
        }));
        // An edit that starts inside a `\r\n` cannot be pointed at.
        if self.content.text() != text {
            self.content = Content::with_text(&text);
        }
        self.replaced(text);
    }

    /// ⏎: a new line indented as this one.
    pub fn enter(&mut self) -> bool {
        let cursor = self.content.cursor();
        let from = cursor
            .selection
            .map_or(cursor.position, |other| first(cursor.position, other));
        let line = line(&self.text, from.line);
        let blank = line.len() - line.trim_start_matches([' ', '\t']).len();
        let indent = line[..blank.min(from.column)].to_owned();
        self.perform(Action::Edit(if indent.is_empty() {
            Edit::Enter
        } else {
            Edit::Paste(Arc::new(format!("\n{indent}")))
        }))
    }

    /// ⇥ inserts one level of indentation, or indents the selected lines;
    /// ⇧⇥ (`back`) takes one level off them.
    pub fn tab(&mut self, back: bool) -> bool {
        let before = self.content.cursor();
        let (from, to) = before
            .selection
            .map_or((before.position, before.position), |other| {
                let from = first(before.position, other);
                let to = if from == other {
                    before.position
                } else {
                    other
                };
                (from, to)
            });
        if !back && from.line == to.line {
            let indent = Arc::new(self.indent.clone());
            return self.perform(Action::Edit(Edit::Paste(indent)));
        }
        // A selection that ends before a line's first letter leaves it out.
        let last = if to.line > from.line && to.column == 0 {
            to.line - 1
        } else {
            to.line
        };
        let start = offset(&self.text, from.line);
        let end = offset(&self.text, last) + line(&self.text, last).len();
        let mut new = String::new();
        // How far the text of the first and the last line moved.
        let mut moved = Vec::new();
        for raw in self.text[start..end].split_inclusive('\n') {
            let blank = raw.trim_end_matches(['\r', '\n']).is_empty();
            if back {
                let off = outdent(raw, &self.indent);
                moved.push((from.line + moved.len(), -off.cast_signed()));
                new.push_str(&raw[off..]);
            } else {
                let indent = if blank { "" } else { self.indent.as_str() };
                moved.push((from.line + moved.len(), indent.len().cast_signed()));
                new.push_str(indent);
                new.push_str(raw);
            }
        }
        if new == self.text[start..end] {
            return false;
        }
        let removed = self.text[start..end].to_owned();
        self.replace(start, removed.len(), &new);
        let shifted = |p: Position| Position {
            line: p.line,
            column: moved
                .iter()
                .find(|(line, _)| *line == p.line)
                .map_or(p.column, |(_, by)| p.column.saturating_add_signed(*by)),
        };
        self.content.move_to(Cursor {
            position: shifted(before.position),
            selection: before.selection.map(shifted),
        });
        self.redo.clear();
        self.undo.push(Step {
            at: start,
            removed,
            inserted: new,
            before: before.into(),
            after: self.content.cursor().into(),
        });
        self.joins = false;
        true
    }

    /// Selects bytes `range` of `line` (a search match).
    pub fn select(&mut self, line: usize, range: std::ops::Range<usize>) {
        self.joins = false;
        self.content.move_to(Cursor {
            position: clamp(&self.text, line, range.end),
            selection: Some(clamp(&self.text, line, range.start)),
        });
    }
}

pub(super) fn too_large(bytes: usize, lines: usize) -> bool {
    bytes > MAX_BYTES || lines >= MAX_LINES
}

fn first(a: Position, b: Position) -> Position {
    if (a.line, a.column) <= (b.line, b.column) {
        a
    } else {
        b
    }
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

/// Where `old` and `new` differ, and what each has there.
fn difference<'a>(old: &'a str, new: &'a str) -> Option<(usize, &'a str, &'a str)> {
    if old == new {
        return None;
    }
    let same = |a: &mut dyn Iterator<Item = (u8, u8)>| a.take_while(|(a, b)| a == b).count();
    let mut start = same(&mut old.bytes().zip(new.bytes()));
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    // Never between `\r` and `\n`: the editor has no such place.
    if old[..start].ends_with('\r') {
        start -= 1;
    }
    let mut tail = same(&mut old[start..].bytes().rev().zip(new[start..].bytes().rev()));
    while !old.is_char_boundary(old.len() - tail)
        || !new.is_char_boundary(new.len() - tail)
        || (old[old.len() - tail..].starts_with('\n')
            && (old[..old.len() - tail].ends_with('\r') || new[..new.len() - tail].ends_with('\r')))
    {
        tail -= 1;
    }
    Some((
        start,
        &old[start..old.len() - tail],
        &new[start..new.len() - tail],
    ))
}

/// Byte where line `index` starts.
fn offset(text: &str, index: usize) -> usize {
    if index == 0 {
        return 0;
    }
    text.match_indices('\n')
        .nth(index - 1)
        .map_or(text.len(), |(at, _)| at + 1)
}

fn line(text: &str, index: usize) -> &str {
    let rest = &text[offset(text, index)..];
    let line = rest.split('\n').next().unwrap_or_default();
    line.strip_suffix('\r').unwrap_or(line)
}

fn position(text: &str, at: usize) -> Position {
    let before = &text[..at];
    Position {
        line: before.matches('\n').count(),
        column: at - before.rfind('\n').map_or(0, |n| n + 1),
    }
}

/// A place that exists in `text`: `column` bytes into `index`, or before.
fn clamp(text: &str, index: usize, column: usize) -> Position {
    let index = index.min(text.matches('\n').count());
    let line = line(text, index);
    Position {
        line: index,
        column: line.floor_char_boundary(column),
    }
}

/// Columns a line takes in the editor.
pub(super) fn columns(line: &str) -> usize {
    let mut pieces = line.split('\t').map(crate::widgets::virtual_list::columns);
    let first = pieces.next().unwrap_or(0);
    pieces.fold(first, |at, piece| (at / TAB_STOP + 1) * TAB_STOP + piece)
}

/// The line ending every line has, if it is one and the same.
fn ending(text: &str) -> Option<&'static str> {
    let lines = text.matches('\n').count();
    match text.matches("\r\n").count() {
        0 => Some("\n"),
        n if n == lines => Some("\r\n"),
        _ => None,
    }
}

fn with_ending<'a>(text: &'a str, ending: Option<&'static str>) -> Cow<'a, str> {
    match ending {
        Some("\n") if text.contains("\r\n") => text.replace("\r\n", "\n").into(),
        Some("\r\n") if text.matches('\n').count() != text.matches("\r\n").count() => {
            text.replace("\r\n", "\n").replace('\n', "\r\n").into()
        }
        _ => text.into(),
    }
}

/// What the file indents with: a tab, or its narrowest step of spaces.
fn indent(text: &str) -> String {
    let mut spaces = 0;
    for line in text.lines() {
        if line.starts_with('\t') {
            return "\t".into();
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if (2..=8).contains(&n) && n < line.len() && (spaces == 0 || n < spaces) {
            spaces = n;
        }
    }
    " ".repeat(if spaces == 0 { 4 } else { spaces })
}

/// Bytes ⇧⇥ takes off the start of `line`.
fn outdent(line: &str, indent: &str) -> usize {
    if line.starts_with('\t') {
        return 1;
    }
    let most = if indent == "\t" { 4 } else { indent.len() };
    line.bytes().take(most).take_while(|&b| b == b' ').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str, line: usize, column: usize) -> Draft {
        Draft::new(text, line, column).expect("editable")
    }

    fn type_in(d: &mut Draft, text: &str) {
        for c in text.chars() {
            assert!(d.perform(Action::Edit(Edit::Insert(c))));
        }
    }

    #[test]
    fn an_edit_leaves_every_other_byte_alone() {
        for text in [
            "one\ntwo\nthree\n",
            "one\ntwo\nthree",
            "one\r\ntwo\r\nthree\r\n",
            "\u{feff}one\r\ntwo\nthree\r\n\n",
            "",
        ] {
            let mut d = draft(text, 0, 0);
            assert_eq!(d.result(), text, "{text:?}");
            assert!(!d.dirty());
            type_in(&mut d, "X");
            assert_eq!(d.result(), format!("X{text}"), "{text:?}");
            assert!(d.dirty());
            assert!(d.perform(Action::Edit(Edit::Backspace)));
            assert!(!d.dirty(), "back to what the file holds");
        }
    }

    #[test]
    fn new_lines_get_the_files_ending() {
        let mut d = draft("one\r\n  two\r\n", 1, 5);
        assert!(d.enter());
        type_in(&mut d, "x");
        assert_eq!(d.result(), "one\r\n  two\r\n  x\r\n");
        assert!(d.perform(Action::Edit(Edit::Paste(Arc::new("\na\nb".into())))));
        assert_eq!(d.result(), "one\r\n  two\r\n  x\r\na\r\nb\r\n");
        while d.step(false) {}
        assert_eq!(d.text(), "one\r\n  two\r\n");
        assert!(!d.dirty());
        while d.step(true) {}
        assert_eq!(d.result(), "one\r\n  two\r\n  x\r\na\r\nb\r\n");
    }

    #[test]
    fn undo_takes_back_words_and_puts_the_cursor_back() {
        let mut d = draft("let x;\n", 0, 6);
        type_in(&mut d, " // 한글 note");
        assert_eq!(d.text(), "let x; // 한글 note\n");
        assert!(d.step(false));
        assert_eq!(d.text(), "let x; // 한글 \n");
        assert!(d.step(false));
        assert_eq!(d.text(), "let x; // \n");
        assert!(d.step(true));
        assert_eq!(d.text(), "let x; // 한글 \n");
        // A new edit drops what could be redone.
        type_in(&mut d, "!");
        assert!(!d.step(true));
        while d.step(false) {}
        assert_eq!(d.text(), "let x;\n");
        assert_eq!(d.cursor(), (0, 6));
        assert!(!d.dirty());
    }

    #[test]
    fn a_replaced_selection_comes_back_in_one_step() {
        let mut d = draft("aa bb\ncc\ndd\n", 0, 0);
        d.content.perform(Action::SelectAll);
        assert!(d.perform(Action::Edit(Edit::Paste(Arc::new("z".into())))));
        assert_eq!(d.text(), "z");
        assert!(d.step(false));
        assert_eq!(d.text(), "aa bb\ncc\ndd\n");
        assert_eq!(d.content.text(), d.text());
    }

    #[test]
    fn tab_uses_the_files_indentation_and_moves_selected_lines() {
        let mut d = draft("a:\n  b\n\nc\n", 3, 0);
        assert!(d.tab(false));
        assert_eq!(d.text(), "a:\n  b\n\n  c\n");
        assert!(d.tab(true));
        assert_eq!(d.text(), "a:\n  b\n\nc\n");
        d.content.perform(Action::SelectAll);
        assert!(d.tab(false));
        assert_eq!(d.text(), "  a:\n    b\n\n  c\n", "blank lines stay blank");
        assert!(d.tab(true));
        assert_eq!(d.text(), "a:\n  b\n\nc\n");
        while d.step(false) {}
        assert_eq!(d.text(), "a:\n  b\n\nc\n");
        assert_eq!(draft("a\n\tb\n", 0, 0).indent, "\t");
        assert_eq!(draft("a\nb\n", 0, 0).indent, "    ");
    }

    #[test]
    fn saving_makes_the_text_the_files() {
        let mut d = draft("one\n", 0, 3);
        type_in(&mut d, "!");
        let text: Arc<str> = d.result().into();
        d.saving = true;
        type_in(&mut d, "?");
        d.written(&text);
        assert!(d.dirty(), "typed while it was saved");
        assert!(d.step(false));
        assert_eq!(d.text(), "one\n");
        assert!(d.dirty(), "the file has the saved text now");
    }

    #[test]
    fn files_that_cannot_be_kept_or_are_long_are_refused() {
        assert!(Draft::new("a\rb\n", 0, 0).is_err());
        assert!(Draft::new(&"x\n".repeat(MAX_LINES), 0, 0).is_err());
        assert!(Draft::new(&"x\n".repeat(MAX_LINES - 1), 0, 0).is_ok());
    }

    #[test]
    fn differences_stay_on_letters_and_line_endings() {
        assert_eq!(difference("가", "각"), Some((0, "가", "각")));
        assert_eq!(difference("a\r\nb", "a\nb"), Some((1, "\r\n", "\n")));
        assert_eq!(difference("a\r\nb", "ab"), Some((1, "\r\n", "")));
        assert_eq!(difference("aa", "aaa"), Some((2, "", "a")));
        assert_eq!(difference("a", "a"), None);
    }
}
