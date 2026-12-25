//! The text of the result as lines, with a cursor: what the keys and the
//! mouse do to it. Knows nothing of conflicts (see `draft`).

use std::ops::Range;

use iced::widget::text_editor::Motion;
use unicode_segmentation::UnicodeSegmentation;

use crate::widgets::{format::code_text, virtual_list::columns};

/// A place in the text: a line, and a byte in it before its line end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub line: usize,
    pub column: usize,
}

impl Place {
    pub fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

/// What was typed, pressed or dragged in the result.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A press; `extend` keeps the other end of the selection (⇧).
    Press {
        at: Place,
        extend: bool,
    },
    Drag(Place),
    SelectWord,
    SelectLine,
    SelectAll,
    Move(Motion),
    Select(Motion),
    /// PgUp / PgDn by `rows`, as many as are in view.
    Page {
        rows: usize,
        back: bool,
        select: bool,
    },
    Type(String),
    Paste(String),
    Enter,
    Tab {
        back: bool,
    },
    Backspace,
    Delete,
    /// ⌘⌫: what is before the cursor on its line, or the line end there.
    DeleteToStart,
    /// ⌘D: the line once more below it, or what is selected behind it.
    Duplicate,
    /// ⌥⇧↑ / ⌥⇧↓: the lines of the selection change places with the next.
    MoveLines {
        back: bool,
    },
}

/// Lines `range` become `lines`, typed on line `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Edit {
    pub range: Range<usize>,
    pub lines: Vec<String>,
    pub at: usize,
}

/// The cursor and the other end of the selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Cursor {
    pub at: Place,
    pub anchor: Option<Place>,
    /// The column ↑ and ↓ keep to, past shorter lines.
    goal: Option<usize>,
}

impl Cursor {
    pub fn selection(&self) -> Option<Range<Place>> {
        let anchor = self.anchor.filter(|anchor| *anchor != self.at)?;
        Some(anchor.min(self.at)..anchor.max(self.at))
    }
}

/// Every line with its line end; only the last can lack one.
#[derive(Debug, Clone, Default)]
pub(super) struct Text {
    pub lines: Vec<String>,
    pub cursor: Cursor,
}

pub(super) fn split(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_owned).collect()
}

/// A line without its line end.
pub(super) fn bare(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(line)
}

#[derive(PartialEq, Clone, Copy)]
enum Class {
    Word,
    Blank,
    Sign,
}

fn class(c: char) -> Class {
    match c {
        c if c.is_alphanumeric() || c == '_' => Class::Word,
        c if c.is_whitespace() => Class::Blank,
        _ => Class::Sign,
    }
}

impl Text {
    pub fn new(lines: Vec<String>) -> Self {
        Self {
            lines,
            cursor: Cursor::default(),
        }
    }

    /// Rows on screen: after a last line end there is one more, empty.
    pub fn rows(&self) -> usize {
        let open = self.lines.last().is_none_or(|line| line.ends_with('\n'));
        self.lines.len() + usize::from(open)
    }

    pub fn row(&self, row: usize) -> &str {
        self.lines.get(row).map_or("", |line| bare(line))
    }

    /// The nearest place that exists.
    pub fn clamp(&self, place: Place) -> Place {
        let line = place.line.min(self.rows() - 1);
        Place::new(line, self.row(line).floor_char_boundary(place.column))
    }

    /// What ⌘C takes: the selection, else the line of the cursor.
    pub fn copied(&self) -> Option<String> {
        let line = || self.lines.get(self.cursor.at.line).cloned();
        self.selected().or_else(line)
    }

    pub fn selected(&self) -> Option<String> {
        let Range { start, end } = self.cursor.selection()?;
        if start.line == end.line {
            return Some(self.row(start.line)[start.column..end.column].to_owned());
        }
        let mut out = self.lines[start.line][start.column..].to_owned();
        out.extend(self.lines[start.line + 1..end.line].iter().cloned());
        out.push_str(&self.row(end.line)[..end.column]);
        Some(out)
    }

    /// Moves or selects. `None`: the action edits (see [`Text::edit`]).
    pub fn steer(&mut self, action: &Action) -> bool {
        let at = self.cursor.at;
        let (to, select) = match action {
            Action::Press { at, extend } => (self.clamp(*at), *extend),
            Action::Drag(to) => (self.clamp(*to), true),
            Action::Move(motion) => {
                if let Some(range) = self.cursor.selection() {
                    // ← and → stop at the end of what was selected.
                    match motion {
                        Motion::Left => return self.place(range.start, false),
                        Motion::Right => return self.place(range.end, false),
                        _ => {}
                    }
                }
                return self.walk(*motion, 1, false);
            }
            Action::Select(motion) => return self.walk(*motion, 1, true),
            Action::Page { rows, back, select } => {
                let motion = if *back { Motion::Up } else { Motion::Down };
                return self.walk(motion, *rows, *select);
            }
            Action::SelectAll => {
                let last = self.rows() - 1;
                self.cursor = Cursor {
                    at: Place::new(last, self.row(last).len()),
                    anchor: Some(Place::default()),
                    goal: None,
                };
                return true;
            }
            Action::SelectWord => {
                let row = self.row(at.line);
                let after = row[at.column..].chars().next();
                let Some(kind) = after.or(row[..at.column].chars().next_back()).map(class) else {
                    return true;
                };
                let same = |c: &char| class(*c) == kind;
                let len = |chars: &mut dyn Iterator<Item = char>| {
                    chars.take_while(same).map(char::len_utf8).sum::<usize>()
                };
                let start = at.column - len(&mut row[..at.column].chars().rev());
                let end = at.column + len(&mut row[at.column..].chars());
                self.cursor = Cursor {
                    at: Place::new(at.line, end),
                    anchor: Some(Place::new(at.line, start)),
                    goal: None,
                };
                return true;
            }
            Action::SelectLine => {
                let end = if at.line + 1 < self.rows() {
                    Place::new(at.line + 1, 0)
                } else {
                    Place::new(at.line, self.row(at.line).len())
                };
                self.cursor = Cursor {
                    at: end,
                    anchor: Some(Place::new(at.line, 0)),
                    goal: None,
                };
                return true;
            }
            _ => return false,
        };
        self.place(to, select)
    }

    fn place(&mut self, to: Place, select: bool) -> bool {
        self.cursor = Cursor {
            at: to,
            anchor: select.then(|| self.cursor.anchor.unwrap_or(self.cursor.at)),
            goal: None,
        };
        true
    }

    fn walk(&mut self, motion: Motion, count: usize, select: bool) -> bool {
        let goal = self.cursor.goal;
        let at = self.cursor.at;
        let last = self.rows() - 1;
        let vertical = match motion {
            Motion::Up => Some(at.line.checked_sub(count)),
            Motion::Down => Some(Some(at.line + count).filter(|line| *line <= last)),
            _ => None,
        };
        let Some(line) = vertical else {
            return self.place(self.after(at, motion), select);
        };
        let goal = goal.unwrap_or_else(|| shown_columns(&self.row(at.line)[..at.column]));
        let to = match line {
            Some(line) => Place::new(line, byte_at(self.row(line), goal)),
            // Past the first or last line: to its very end.
            None if motion == Motion::Up => Place::default(),
            None => Place::new(last, self.row(last).len()),
        };
        self.place(to, select);
        self.cursor.goal = Some(goal);
        true
    }

    fn after(&self, at: Place, motion: Motion) -> Place {
        let row = self.row(at.line);
        let last = self.rows() - 1;
        let before = || match at.line.checked_sub(1) {
            Some(line) => Place::new(line, self.row(line).len()),
            None => at,
        };
        let next = || {
            if at.line < last {
                Place::new(at.line + 1, 0)
            } else {
                at
            }
        };
        let to = |column| Place::new(at.line, column);
        match motion {
            Motion::Left if at.column == 0 => before(),
            Motion::Left => to(row[..at.column]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(start, _)| start)),
            Motion::Right if at.column == row.len() => next(),
            Motion::Right => {
                to(at.column + row[at.column..].graphemes(true).next().map_or(0, str::len))
            }
            Motion::WordLeft if at.column == 0 => before(),
            Motion::WordLeft => {
                let head = row[..at.column].trim_end();
                let kind = head.chars().next_back().map(class);
                let len: usize = head
                    .chars()
                    .rev()
                    .take_while(|c| Some(class(*c)) == kind)
                    .map(char::len_utf8)
                    .sum();
                to(head.len() - len)
            }
            Motion::WordRight if at.column == row.len() => next(),
            Motion::WordRight => {
                let tail = &row[at.column..];
                let word = tail.trim_start();
                let kind = word.chars().next().map(class);
                let len: usize = word
                    .chars()
                    .take_while(|c| Some(class(*c)) == kind)
                    .map(char::len_utf8)
                    .sum();
                to(at.column + tail.len() - word.len() + len)
            }
            Motion::Home => {
                // First to the code, then to the very start.
                let code = row.len() - row.trim_start().len();
                to(if at.column == code { 0 } else { code })
            }
            Motion::End => to(row.len()),
            Motion::DocumentStart | Motion::PageUp => Place::default(),
            Motion::DocumentEnd | Motion::PageDown => Place::new(last, self.row(last).len()),
            Motion::Up | Motion::Down => at,
        }
    }

    /// What an editing action does to the lines, and where it leaves the
    /// cursor. New lines end in `line_end`; ⇥ puts in `indent`.
    pub fn edit(&self, action: &Action, line_end: &str, indent: &str) -> Option<(Edit, Cursor)> {
        let at = self.cursor.at;
        let selected = self.cursor.selection();
        let here = selected.clone().unwrap_or(at..at);
        match action {
            Action::Type(text) | Action::Paste(text) => Some(self.replace(here, text, line_end)),
            Action::Enter => {
                let row = &self.row(here.start.line)[..here.start.column];
                let blank = &row[..row.len() - row.trim_start_matches([' ', '\t']).len()];
                Some(self.replace(here, &format!("\n{blank}"), line_end))
            }
            Action::Backspace | Action::Delete => {
                let range = selected.unwrap_or_else(|| {
                    if *action == Action::Backspace {
                        self.after(at, Motion::Left)..at
                    } else {
                        at..self.after(at, Motion::Right)
                    }
                });
                (range.start != range.end).then(|| self.replace(range, "", line_end))
            }
            Action::DeleteToStart => {
                let range = selected.unwrap_or_else(|| match at.column {
                    0 => self.after(at, Motion::Left)..at,
                    _ => Place::new(at.line, 0)..at,
                });
                (range.start != range.end).then(|| self.replace(range, "", line_end))
            }
            Action::Tab { back: false } if here.start.line == here.end.line => {
                Some(self.replace(here, indent, line_end))
            }
            Action::Tab { back } => self.indent(here, *back, indent),
            Action::Duplicate => self.duplicate(selected, line_end),
            Action::MoveLines { back } => self.move_lines(&here, *back, line_end),
            _ => None,
        }
    }

    fn replace(&self, range: Range<Place>, with: &str, line_end: &str) -> (Edit, Cursor) {
        let Range { start, end } = range;
        let raw = |line: usize| self.lines.get(line).map_or("", String::as_str);
        let with = with.replace("\r\n", "\n").replace('\r', "\n");
        let with = if line_end == "\n" {
            with
        } else {
            with.replace('\n', line_end)
        };
        let head = &raw(start.line)[..start.column];
        let cursor = match with.rfind('\n') {
            Some(end) => Place::new(
                start.line + with.matches('\n').count(),
                with.len() - end - 1,
            ),
            None => Place::new(start.line, start.column + with.len()),
        };
        let lines = split(&format!("{head}{with}{}", &raw(end.line)[end.column..]));
        let range = start.line..(end.line + 1).min(self.lines.len());
        let edit = self.trimmed(range.start.min(range.end)..range.end, lines, start.line);
        let cursor = Cursor {
            at: cursor,
            ..Cursor::default()
        };
        (edit, cursor)
    }

    /// Without the lines at either end that stay as they are, which may
    /// belong to something else than what is edited.
    fn trimmed(&self, mut range: Range<usize>, mut lines: Vec<String>, at: usize) -> Edit {
        while !range.is_empty() && lines.last() == Some(&self.lines[range.end - 1]) {
            lines.pop();
            range.end -= 1;
        }
        let same = range
            .clone()
            .zip(&lines)
            .take_while(|(old, new)| self.lines[*old] == **new)
            .count();
        lines.drain(..same);
        range.start += same;
        Edit { range, lines, at }
    }

    fn duplicate(&self, selected: Option<Range<Place>>, line_end: &str) -> Option<(Edit, Cursor)> {
        if let Some(range) = selected {
            let text = self.selected()?;
            let (edit, cursor) = self.replace(range.end..range.end, &text, line_end);
            let anchor = Some(range.end);
            return Some((edit, Cursor { anchor, ..cursor }));
        }
        let at = self.cursor.at;
        let line = self.lines.get(at.line)?.clone();
        let edit = Edit {
            range: at.line + 1..at.line + 1,
            lines: vec![line],
            at: at.line,
        };
        let cursor = Cursor {
            at: Place::new(at.line + 1, at.column),
            anchor: None,
            goal: self.cursor.goal,
        };
        Some((edit, cursor))
    }

    /// The lines of the text `over` covers. One that ends before a line's
    /// first letter leaves that line out.
    fn covered(&self, over: &Range<Place>) -> Range<usize> {
        let last = if over.end.line > over.start.line && over.end.column == 0 {
            over.end.line - 1
        } else {
            over.end.line
        };
        over.start.line..(last + 1).min(self.lines.len())
    }

    fn move_lines(
        &self,
        over: &Range<Place>,
        back: bool,
        line_end: &str,
    ) -> Option<(Edit, Cursor)> {
        let block = self.covered(over);
        if block.is_empty() {
            return None;
        }
        let range = if back {
            block.start.checked_sub(1)?..block.end
        } else {
            block.start..block.end + 1
        };
        let mut lines = self.lines.get(range.clone())?.to_vec();
        let ended = lines.last()?.ends_with('\n');
        if back {
            lines.rotate_left(1);
        } else {
            lines.rotate_right(1);
        }
        if !ended {
            // The line that is last now is the one without a line end.
            for line in &mut lines {
                if !line.ends_with('\n') {
                    line.push_str(line_end);
                }
            }
            let last = lines.last_mut()?;
            last.truncate(bare(last).len());
        }
        let by = if back { -1 } else { 1 };
        let shift = |place: Place| Place {
            line: place.line.saturating_add_signed(by),
            ..place
        };
        let cursor = Cursor {
            at: shift(self.cursor.at),
            anchor: self.cursor.anchor.map(shift),
            goal: None,
        };
        let at = range.start;
        Some((Edit { range, lines, at }, cursor))
    }

    fn indent(&self, over: Range<Place>, back: bool, indent: &str) -> Option<(Edit, Cursor)> {
        let range = self.covered(&over);
        let mut moved = Vec::with_capacity(range.len());
        let lines: Vec<_> = self.lines[range.clone()]
            .iter()
            .map(|line| {
                if back {
                    let off = outdent(line, indent);
                    moved.push(-off.cast_signed());
                    line[off..].to_owned()
                } else if bare(line).is_empty() {
                    moved.push(0);
                    line.clone()
                } else {
                    moved.push(indent.len().cast_signed());
                    format!("{indent}{line}")
                }
            })
            .collect();
        if moved.iter().all(|by| *by == 0) {
            return None;
        }
        let shift = |place: Place| {
            let by = place
                .line
                .checked_sub(range.start)
                .and_then(|i| moved.get(i));
            let column = place.column.saturating_add_signed(by.copied().unwrap_or(0));
            Place::new(place.line, column)
        };
        let cursor = Cursor {
            at: shift(self.cursor.at),
            anchor: self.cursor.anchor.map(shift),
            goal: None,
        };
        let at = range.start;
        Some((Edit { range, lines, at }, cursor))
    }
}

/// Columns `text` takes as it is drawn.
pub(super) fn shown_columns(text: &str) -> usize {
    columns(&code_text(text))
}

/// The byte of `row` drawn at `column`, or its end.
fn byte_at(row: &str, column: usize) -> usize {
    let mut seen = 0;
    for (at, cluster) in row.grapheme_indices(true) {
        let width = shown_columns(cluster);
        if seen + width > column {
            return if (column - seen) * 2 >= width && column > seen {
                at + cluster.len()
            } else {
                at
            };
        }
        seen += width;
    }
    row.len()
}

/// What the file indents with: a tab, or its narrowest step of spaces.
pub(super) fn indent_of(lines: &[String]) -> String {
    let mut spaces = 0;
    for line in lines {
        if line.starts_with('\t') {
            return "\t".into();
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if (2..=8).contains(&n) && n < bare(line).len() && (spaces == 0 || n < spaces) {
            spaces = n;
        }
    }
    " ".repeat(if spaces == 0 { 4 } else { spaces })
}

fn outdent(line: &str, indent: &str) -> usize {
    if line.starts_with('\t') {
        return 1;
    }
    let most = if indent == "\t" { 4 } else { indent.len() };
    line.bytes().take(most).take_while(|b| *b == b' ').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(content: &str, line: usize, column: usize) -> Text {
        let mut text = Text::new(split(content));
        text.cursor.at = Place::new(line, column);
        text
    }

    /// Runs the actions and returns the text and the cursor.
    fn run(mut text: Text, actions: &[Action], line_end: &str) -> (String, Place) {
        for action in actions {
            if text.steer(action) {
                continue;
            }
            if let Some((edit, cursor)) = text.edit(action, line_end, "  ") {
                text.lines.splice(edit.range, edit.lines);
                text.cursor = cursor;
            }
        }
        (text.lines.concat(), text.cursor.at)
    }

    #[test]
    fn typing_and_deleting_across_lines() {
        let t = || text("one\ntwo\n", 0, 3);
        let typed = |s: &str| Action::Type(s.into());
        assert_eq!(
            run(t(), &[typed("!")], "\n"),
            ("one!\ntwo\n".into(), Place::new(0, 4))
        );
        assert_eq!(
            run(t(), &[Action::Delete], "\n"),
            ("onetwo\n".into(), Place::new(0, 3))
        );
        assert_eq!(
            run(text("one\ntwo\n", 1, 0), &[Action::Backspace], "\n").0,
            "onetwo\n"
        );
        assert_eq!(
            run(text("one\n", 1, 0), &[typed("x")], "\n"),
            ("one\nx".into(), Place::new(1, 1)),
            "after the last line end"
        );
        assert_eq!(
            run(text("one\n", 1, 0), &[Action::Backspace], "\n").0,
            "one"
        );
        assert_eq!(run(t(), &[Action::SelectAll, Action::Delete], "\n").0, "");
        assert_eq!(run(Text::default(), &[typed("a")], "\n").0, "a");
    }

    #[test]
    fn new_lines_get_the_files_end_and_the_lines_indentation() {
        let (lines, at) = run(text("  a\r\nb\r\n", 0, 3), &[Action::Enter], "\r\n");
        assert_eq!((&*lines, at), ("  a\r\n  \r\nb\r\n", Place::new(1, 2)));
        let (lines, at) = run(
            text("a\r\n", 0, 1),
            &[Action::Paste("1\n2\r\n3".into())],
            "\r\n",
        );
        assert_eq!((&*lines, at), ("a1\r\n2\r\n3\r\n", Place::new(2, 1)));
    }

    #[test]
    fn an_edit_leaves_out_the_lines_it_does_not_change() {
        let mut t = text("a\nb\nc\n", 1, 0);
        assert!(t.steer(&Action::SelectLine));
        let (edit, cursor) = t.edit(&Action::Delete, "\n", " ").expect("edit");
        assert_eq!((edit.range, edit.lines.len()), (1..2, 0));
        assert_eq!(cursor.at, Place::new(1, 0));
    }

    #[test]
    fn the_cursor_keeps_to_characters_words_and_columns() {
        let moves = |start: (usize, usize), motions: &[Motion]| {
            let mut t = text("가나 fn_x(1)\n\n\tab\n", start.0, start.1);
            for motion in motions {
                t.steer(&Action::Move(*motion));
            }
            (t.cursor.at.line, t.cursor.at.column)
        };
        assert_eq!(moves((0, 0), &[Motion::Right]), (0, 3));
        assert_eq!(moves((0, 0), &[Motion::WordRight; 2]), (0, 11));
        assert_eq!(moves((0, 11), &[Motion::WordLeft]), (0, 7));
        assert_eq!(moves((1, 0), &[Motion::Left]), (0, 14));
        // Two wide letters are four columns: a tab.
        assert_eq!(moves((0, 6), &[Motion::Down, Motion::Down]), (2, 1));
        assert_eq!(moves((2, 3), &[Motion::Home]), (2, 1));
        assert_eq!(moves((2, 1), &[Motion::Home]), (2, 0));
        assert_eq!(moves((2, 1), &[Motion::Down]), (3, 0));
    }

    #[test]
    fn selections_copy_move_and_indent() {
        let mut t = text("one\n  two\nthree", 0, 1);
        for _ in 0..2 {
            t.steer(&Action::Select(Motion::Down));
        }
        assert_eq!(t.selected().as_deref(), Some("ne\n  two\nt"));
        let (edit, cursor) = t
            .edit(&Action::Tab { back: false }, "\n", "  ")
            .expect("in");
        assert_eq!(edit.lines, ["  one\n", "    two\n", "  three"]);
        assert_eq!(cursor.at, Place::new(2, 3));
        let (edit, _) = t
            .edit(&Action::Tab { back: true }, "\n", "  ")
            .expect("out");
        assert_eq!(edit.lines, ["one\n", "two\n", "three"]);
        t.steer(&Action::Move(Motion::Left));
        assert_eq!(t.cursor.at, Place::new(0, 1), "to the selection's start");
        t.steer(&Action::SelectWord);
        assert_eq!(t.selected().as_deref(), Some("one"));
    }

    #[test]
    fn a_line_is_copied_and_duplicated_without_a_selection() {
        let t = || text("one\ntwo", 1, 1);
        assert_eq!(t().copied().as_deref(), Some("two"));
        let (lines, at) = run(text("one\ntwo\n", 0, 1), &[Action::Duplicate], "\n");
        assert_eq!((&*lines, at), ("one\none\ntwo\n", Place::new(1, 1)));
        let (lines, at) = run(
            text("one\n", 0, 0),
            &[Action::SelectWord, Action::Duplicate],
            "\n",
        );
        assert_eq!((&*lines, at), ("oneone\n", Place::new(0, 6)));
    }

    #[test]
    fn deleting_to_the_start_takes_nothing_after_the_cursor() {
        let delete = |line, column| {
            let to_start = [Action::DeleteToStart];
            run(text("a\n    foo();\n", line, column), &to_start, "\n").0
        };
        assert_eq!(delete(1, 0), "a    foo();\n", "joins the line above");
        assert_eq!(delete(1, 2), "a\n  foo();\n");
        assert_eq!(delete(1, 7), "a\n();\n");
        assert_eq!(delete(0, 0), "a\n    foo();\n");
    }

    #[test]
    fn a_duplicated_line_leaves_nothing_selected() {
        // A selection taken back to where it began.
        let there_and_back = [
            Action::Select(Motion::Right),
            Action::Select(Motion::Left),
            Action::Duplicate,
            Action::Type("x".into()),
        ];
        let (lines, _) = run(text("one\n", 0, 1), &there_and_back, "\n");
        assert_eq!(lines, "one\noxne\n");
    }

    #[test]
    fn lines_move_past_the_next_and_stop_at_the_ends() {
        let moved = |back| [Action::MoveLines { back }];
        let (lines, at) = run(text("a\nb\nc", 2, 1), &moved(true), "\n");
        assert_eq!((&*lines, at), ("a\nc\nb", Place::new(1, 1)));
        let (lines, at) = run(text("a\nb\nc", 1, 0), &moved(false), "\n");
        assert_eq!((&*lines, at), ("a\nc\nb", Place::new(2, 0)));
        let edit = |t: &Text, back| t.edit(&Action::MoveLines { back }, "\n", " ");
        assert!(edit(&text("a\nb\n", 0, 0), true).is_none());
        assert!(edit(&text("a\nb\n", 1, 0), false).is_none());
        assert!(edit(&text("a\n", 1, 0), true).is_none(), "the open end");
    }
}
