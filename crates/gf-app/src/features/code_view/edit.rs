//! Editing the shown work tree file: the text being edited and what saving
//! writes. The undo history is [`TextArea`]'s.
//!
//! The editor is as tall as the whole file and sits in a scrollable
//! (see `edit_view`): iced does not tell where an editor scrolled itself
//! to, which the line numbers need. So every line is laid out when editing
//! starts, and [`MAX_LINES`] keeps that short.

use std::borrow::Cow;
use std::sync::Arc;

use gf_core::GfError;
use iced::widget::text_editor::{Action, Content, Cursor, Edit, Position};

use crate::widgets::text_area::{TextArea, line, offset};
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

pub struct Draft {
    area: TextArea,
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
            .field("bytes", &self.text().len())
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
            area: content.into(),
            disk: text.into(),
            ending: ending(text),
            indent: indent(text),
            dirty: false,
            saving: false,
            saved: false,
            error: None,
            widest: text.lines().map(columns).max().unwrap_or(0),
            scroll: ScrollPos::default(),
            marked: None,
            wanted: false,
        })
    }

    /// What the editor widget shows.
    pub(super) fn content(&self) -> &Content {
        self.area.content()
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn text(&self) -> &str {
        self.area.text()
    }

    /// The text to write: with the file's line ending on every line.
    pub fn result(&self) -> Cow<'_, str> {
        with_ending(self.text(), self.ending)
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
        self.area.end_step();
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
        let at = self.content().cursor().position;
        let line = line(self.text(), at.line);
        (at.line, columns(line.get(..at.column).unwrap_or(line)))
    }

    /// Runs an editor action; whether it changed the text.
    pub fn perform(&mut self, action: Action) -> bool {
        let changed = self.area.act(action);
        if changed {
            self.changed();
        }
        changed
    }

    fn changed(&mut self) {
        let at = self.content().cursor().position.line;
        self.widest = self.widest.max(columns(line(self.text(), at)));
        self.compare();
    }

    pub fn can_step(&self, redo: bool) -> bool {
        self.area.can_step(redo)
    }

    /// ⌘Z (or ⌘⇧Z): the text and cursor before (after) the last step.
    pub fn step(&mut self, redo: bool) -> bool {
        let Some(put) = self.area.step(redo) else {
            return false;
        };
        let widest = put.lines().map(columns).max().unwrap_or_default();
        self.widest = self.widest.max(widest);
        self.changed();
        true
    }

    /// ⏎: a new line indented as this one.
    pub fn enter(&mut self) -> bool {
        let cursor = self.content().cursor();
        let from = cursor
            .selection
            .map_or(cursor.position, |other| first(cursor.position, other));
        let line = line(self.text(), from.line);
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
        let before = self.content().cursor();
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
        let start = offset(self.text(), from.line);
        let end = offset(self.text(), last) + line(self.text(), last).len();
        let mut new = String::new();
        // How far the text of the first and the last line moved.
        let mut moved = Vec::new();
        for raw in self.text()[start..end].split_inclusive('\n') {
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
        if new == self.text()[start..end] {
            return false;
        }
        let shifted = |p: Position| Position {
            line: p.line,
            column: moved
                .iter()
                .find(|(line, _)| *line == p.line)
                .map_or(p.column, |(_, by)| p.column.saturating_add_signed(*by)),
        };
        let cursor = Cursor {
            position: shifted(before.position),
            selection: before.selection.map(shifted),
        };
        self.area.splice(start, end - start, new, cursor);
        self.changed();
        true
    }

    /// Selects bytes `range` of `line` (a search match).
    pub fn select(&mut self, line: usize, range: std::ops::Range<usize>) {
        let cursor = Cursor {
            position: clamp(self.text(), line, range.end),
            selection: Some(clamp(self.text(), line, range.start)),
        };
        self.area.move_to(cursor);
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
        d.perform(Action::SelectAll);
        assert!(d.perform(Action::Edit(Edit::Paste(Arc::new("z".into())))));
        assert_eq!(d.text(), "z");
        assert!(d.step(false));
        assert_eq!(d.text(), "aa bb\ncc\ndd\n");
        assert_eq!(d.content().text(), d.text());
    }

    #[test]
    fn tab_uses_the_files_indentation_and_moves_selected_lines() {
        let mut d = draft("a:\n  b\n\nc\n", 3, 0);
        assert!(d.tab(false));
        assert_eq!(d.text(), "a:\n  b\n\n  c\n");
        assert!(d.tab(true));
        assert_eq!(d.text(), "a:\n  b\n\nc\n");
        d.perform(Action::SelectAll);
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
}
