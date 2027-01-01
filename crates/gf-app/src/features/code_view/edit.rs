//! Editing the shown work tree file: the text being edited and what saving
//! writes. The text and its undo history are a [`Buffer`], which keeps the
//! file's line endings.

use std::ops::Range;
use std::sync::Arc;

use gf_core::GfError;
use gf_git::merge3;
use iced::widget::text_editor::{Action, Cursor, Edit, Position};
use regex::Regex;

use super::scroll_marks;
use crate::widgets::code_editor::{Buffer, Input, columns};
use crate::widgets::file_search::{self, Options};
use crate::widgets::virtual_list::ScrollPos;

/// Longer files open in the external editor.
pub(super) const MAX_LINES: usize = 5_000;
/// Longer ones open for reading first.
pub(super) const DEFAULT_LINES: usize = 2_000;
const MAX_BYTES: usize = 512 * 1024;

/// How the edited text differs from the committed one, for the gutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    /// Lines are gone before this one (after the last, when at the end).
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineChange {
    /// Empty for [`ChangeKind::Deleted`].
    pub lines: Range<usize>,
    pub kind: ChangeKind,
    /// The first [`PEEK_LINES`] of the committed lines this replaces.
    pub old: Arc<[Box<str>]>,
    /// How many committed lines it replaces.
    pub old_len: usize,
}

/// Lines of each side shown when a change is pointed at.
pub(super) const PEEK_LINES: usize = 8;

/// The changes from `base` to `text`, line endings aside.
fn line_changes(base: &str, text: &str) -> Vec<LineChange> {
    let base: Vec<&str> = base.lines().collect();
    let text: Vec<&str> = text.lines().collect();
    merge3::hunks(&base, &text)
        .into_iter()
        .map(|(before, lines)| {
            let kind = if before.is_empty() {
                ChangeKind::Added
            } else if lines.is_empty() {
                ChangeKind::Deleted
            } else {
                ChangeKind::Modified
            };
            LineChange {
                lines,
                kind,
                old_len: before.len(),
                old: base[before]
                    .iter()
                    .take(PEEK_LINES)
                    .map(|line| Box::from(*line))
                    .collect(),
            }
        })
        .collect()
}

/// `changes` by where they are in a file of `lines` lines.
fn scroll_marks(changes: &[LineChange], lines: usize) -> Arc<[scroll_marks::Mark]> {
    if changes.is_empty() {
        return Arc::default();
    }
    let mut rows = vec![[false; 3]; lines];
    for change in changes {
        match change.kind {
            ChangeKind::Added => rows[change.lines.clone()]
                .iter_mut()
                .for_each(|row| row[0] = true),
            ChangeKind::Modified => rows[change.lines.clone()]
                .iter_mut()
                .for_each(|row| row[2] = true),
            ChangeKind::Deleted => {
                if let Some(row) = rows.get_mut(change.lines.start.min(lines - 1)) {
                    row[1] = true;
                }
            }
        }
    }
    scroll_marks::collect(rows.into_iter())
}

pub struct Draft {
    buffer: Buffer,
    /// What the file holds on disk, as far as is known.
    disk: Arc<str>,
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
    /// The committed text, if git has one to compare with.
    base: Option<Arc<str>>,
    changes: Vec<LineChange>,
    scroll_marks: Arc<[scroll_marks::Mark]>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("bytes", &self.buffer.len())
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
        // The editor splits lines at `\n` only, and shows no other break.
        if text.replace("\r\n", "\n").contains('\r') {
            return Err("its line endings cannot be kept when edited here");
        }
        let mut buffer = Buffer::new(text);
        buffer.move_to(Cursor {
            position: Position { line, column },
            selection: None,
        });
        Ok(Self {
            buffer,
            disk: text.into(),
            indent: indent(text),
            dirty: false,
            saving: false,
            saved: false,
            error: None,
            widest: text.lines().map(columns).max().unwrap_or(0),
            scroll: ScrollPos::default(),
            marked: None,
            wanted: false,
            base: None,
            changes: Vec::new(),
            scroll_marks: Arc::default(),
        })
    }

    pub fn set_base(&mut self, base: Option<Arc<str>>) {
        self.base = base;
        self.mark_changes();
    }

    /// Sorted by line.
    pub fn changes(&self) -> &[LineChange] {
        &self.changes
    }

    fn mark_changes(&mut self) {
        self.changes = self
            .base
            .as_ref()
            .map_or_else(Vec::new, |base| line_changes(base, &self.buffer.text()));
        self.scroll_marks = scroll_marks(&self.changes, self.buffer.line_count());
    }

    pub(super) fn scroll_marks(&self) -> &Arc<[scroll_marks::Mark]> {
        &self.scroll_marks
    }

    /// Whether there is committed text to compare with.
    pub(super) fn compared(&self) -> bool {
        self.base.is_some()
    }

    /// What the editor widget shows.
    pub(super) fn content(&self) -> &Buffer {
        &self.buffer
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// The text as it is to be written.
    pub fn text(&self) -> String {
        self.buffer.text()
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
        self.buffer.end_step();
        self.compare();
    }

    pub fn failed(&mut self, error: GfError) {
        self.saving = false;
        self.error = Some(error);
    }

    fn compare(&mut self) {
        self.dirty = !self.buffer.is(&self.disk);
    }

    /// The cursor's line and its column on screen.
    pub fn cursor(&self) -> (usize, usize) {
        let at = self.buffer.cursor().position;
        let line = self.buffer.line(at.line);
        (at.line, columns(line.get(..at.column).unwrap_or(&line)))
    }

    /// What the user did in the editor widget; whether it changed the text.
    pub fn input(&mut self, input: Input) -> bool {
        match input {
            Input::Act(action) => return self.perform(action),
            Input::Press { at, unit, extend } => self.buffer.press(at, unit, extend),
            Input::Drag(at) => self.buffer.drag(at),
        }
        false
    }

    /// Runs an editor action; whether it changed the text.
    pub fn perform(&mut self, action: Action) -> bool {
        let revision = self.buffer.revision();
        let changed = self.buffer.perform(action);
        if changed {
            self.changed(revision);
        }
        changed
    }

    /// Takes in what changed after `revision`.
    fn changed(&mut self, revision: u64) {
        // From the first line touched to where the cursor ends up.
        let first = self.buffer.changed_since(revision);
        let last = self.buffer.cursor().position.line.max(first);
        let widest = (first..=last).map(|i| columns(&self.buffer.line(i))).max();
        self.widest = self.widest.max(widest.unwrap_or(0));
        self.compare();
        self.mark_changes();
    }

    pub fn can_step(&self, redo: bool) -> bool {
        self.buffer.can_step(redo)
    }

    /// ⌘Z (or ⌘⇧Z): the text and cursor before (after) the last step.
    pub fn step(&mut self, redo: bool) -> bool {
        let revision = self.buffer.revision();
        let Some(put) = self.buffer.step(redo) else {
            return false;
        };
        let widest = put.lines().map(columns).max().unwrap_or_default();
        self.widest = self.widest.max(widest);
        self.changed(revision);
        true
    }

    /// ⏎: a new line indented as this one.
    pub fn enter(&mut self) -> bool {
        let cursor = self.buffer.cursor();
        let from = cursor
            .selection
            .map_or(cursor.position, |other| first(cursor.position, other));
        let line = self.buffer.line(from.line);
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
        let before = self.buffer.cursor();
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
        let start = self.buffer.line_start(from.line);
        let end = self.buffer.line_start(last) + self.buffer.line(last).len();
        let text = self.buffer.text();
        let mut new = String::new();
        // How far the text of the first and the last line moved.
        let mut moved = Vec::new();
        for raw in text[start..end].split_inclusive('\n') {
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
        if new == text[start..end] {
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
        let revision = self.buffer.revision();
        self.buffer.splice(start..end, new, cursor);
        self.changed(revision);
        true
    }

    /// Replaces the match of `pattern` at byte `column` of `line`, as one
    /// step of its own, and puts the cursor after what was put in. `false`
    /// when no match starts there any more.
    pub fn replace_match(
        &mut self,
        pattern: &Regex,
        options: Options,
        replacement: &str,
        line: usize,
        column: usize,
    ) -> bool {
        let text = self.buffer.line(line).into_owned();
        let found = file_search::expanded(pattern, options, replacement, &text, column);
        let Some((range, new)) = found.filter(|(range, _)| range.start == column) else {
            return false;
        };
        let new = self.buffer.with_ending(&new);
        let after = match new.rfind('\n') {
            Some(at) => Position {
                line: line + new.matches('\n').count(),
                column: new.len() - at - 1,
            },
            None => Position {
                line,
                column: column + new.len(),
            },
        };
        let cursor = Cursor {
            position: after,
            selection: None,
        };
        if new == text[range.clone()] {
            self.buffer.move_to(cursor);
            return true;
        }
        let start = self.buffer.line_start(line);
        let revision = self.buffer.revision();
        self.buffer
            .splice(start + range.start..start + range.end, new, cursor);
        self.changed(revision);
        true
    }

    /// Replaces every match of `pattern` as one step; whether the text
    /// changed.
    pub fn replace_all(&mut self, pattern: &Regex, options: Options, replacement: &str) -> bool {
        let old = self.buffer.text();
        let mut new = String::with_capacity(old.len());
        // The bytes of `old` from the first changed line to the last one.
        let mut changed: Option<Range<usize>> = None;
        let mut start = 0;
        for raw in old.split_inclusive('\n') {
            let line = raw.trim_end_matches(['\r', '\n']);
            let mut done = 0;
            let mut from = 0;
            for found in pattern.find_iter(line).filter(|m| !m.is_empty()) {
                let Some((range, text)) =
                    file_search::expanded(pattern, options, replacement, line, found.start())
                else {
                    continue;
                };
                new.push_str(&line[done..range.start]);
                new.push_str(&self.buffer.with_ending(&text));
                done = range.end;
                from += 1;
            }
            new.push_str(&line[done..]);
            new.push_str(&raw[line.len()..]);
            if from > 0 {
                changed = Some(changed.map_or(start, |c| c.start)..start + raw.len());
            }
            start += raw.len();
        }
        let Some(changed) = changed else {
            return false;
        };
        let end = new.len() - (old.len() - changed.end);
        let new = new[changed.start..end].to_owned();
        if new == old[changed.clone()] {
            return false;
        }
        let cursor = Cursor {
            position: self.buffer.cursor().position,
            selection: None,
        };
        let revision = self.buffer.revision();
        self.buffer.splice(changed, new, cursor);
        self.changed(revision);
        // The cursor may be past the lines that changed.
        let last = self.buffer.line_count();
        let widest = (0..last).map(|i| columns(&self.buffer.line(i))).max();
        self.widest = self.widest.max(widest.unwrap_or(0));
        true
    }

    /// Selects bytes `range` of `line` (a search match).
    pub fn select(&mut self, line: usize, range: std::ops::Range<usize>) {
        let at = |column| Position { line, column };
        self.buffer.move_to(Cursor {
            position: at(range.end),
            selection: Some(at(range.start)),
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
    fn changed_lines_are_marked_against_the_committed_text() {
        let mut d = draft("one\r\ntwo\r\nthree\r\nfour\r\n", 0, 0);
        let marks = |d: &Draft| -> Vec<_> {
            d.changes()
                .iter()
                .map(|c| (c.lines.clone(), c.kind))
                .collect()
        };
        d.set_base(Some("one\ntwo\nthree\nfour\n".into()));
        assert_eq!(marks(&d), [], "line endings aside");
        // A new line, a changed one and a removed one.
        d.set_base(Some("two!\nthree\nfour\nfive\n".into()));
        assert_eq!(
            marks(&d),
            [(0..2, ChangeKind::Modified), (4..4, ChangeKind::Deleted)]
        );
        assert_eq!(d.changes()[0].old.as_ref(), [Box::from("two!")]);
        assert_eq!(d.changes()[1].old.as_ref(), [Box::from("five")]);
        d.set_base(Some("one\nthree\nfour\n".into()));
        assert_eq!(marks(&d), [(1..2, ChangeKind::Added)]);
        assert!(d.changes()[0].old.is_empty());
        assert!(!d.scroll_marks().is_empty());
        type_in(&mut d, "x");
        assert_eq!(
            marks(&d),
            [(0..2, ChangeKind::Modified)],
            "kept up while typing"
        );
        // Removed past the last line: still somewhere on the track.
        d.set_base(Some("xone\ntwo\nthree\nfour\ngone\n".into()));
        assert_eq!(marks(&d), [(4..4, ChangeKind::Deleted)]);
        assert!(!d.scroll_marks().is_empty());
        // Only the start of a long removal is kept.
        d.set_base(Some("gone\n".repeat(20).into()));
        assert_eq!(d.changes()[0].old.len(), PEEK_LINES);
        assert_eq!(d.changes()[0].old_len, 20);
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
            assert_eq!(d.text(), text, "{text:?}");
            assert!(!d.dirty());
            type_in(&mut d, "X");
            assert_eq!(d.text(), format!("X{text}"), "{text:?}");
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
        assert_eq!(d.text(), "one\r\n  two\r\n  x\r\n");
        assert!(d.perform(Action::Edit(Edit::Paste(Arc::new("\na\nb".into())))));
        assert_eq!(d.text(), "one\r\n  two\r\n  x\r\na\r\nb\r\n");
        while d.step(false) {}
        assert_eq!(d.text(), "one\r\n  two\r\n");
        assert!(!d.dirty());
        while d.step(true) {}
        assert_eq!(d.text(), "one\r\n  two\r\n  x\r\na\r\nb\r\n");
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
    }

    #[test]
    fn replacing_all_is_one_step_and_keeps_the_line_endings() {
        let options = Options {
            regex: true,
            ..Options::default()
        };
        let pattern = file_search::pattern(r"(\w)=(\w)", options).expect("pattern");
        let mut d = draft("a=1\r\nkeep\r\nb=2\r\n", 0, 0);
        assert!(d.replace_all(&pattern, options, r"$2=$1$&\n"));
        assert_eq!(d.text(), "1=aa=1\r\n\r\nkeep\r\n2=bb=2\r\n\r\n");
        assert!(d.step(false));
        assert_eq!(d.text(), "a=1\r\nkeep\r\nb=2\r\n");
    }

    #[test]
    fn replacing_one_match_leaves_the_others() {
        let options = Options::default();
        let pattern = file_search::pattern("aa", options).expect("pattern");
        let mut d = draft("AA aa\n", 0, 0);
        assert!(
            !d.replace_match(&pattern, options, "$1", 0, 1),
            "no match there"
        );
        assert!(d.replace_match(&pattern, options, "$1", 0, 3));
        assert_eq!(d.text(), "AA $1\n", "not a regular expression");
    }

    #[test]
    fn the_widest_line_of_a_paste_is_taken_in() {
        let mut d = draft("a\nb\n", 0, 0);
        d.perform(Action::Edit(Edit::Paste(Arc::new(
            "x\n123456789\ny".into(),
        ))));
        assert_eq!(d.widest, 9);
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
        let text: Arc<str> = d.text().into();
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
