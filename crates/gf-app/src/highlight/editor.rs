//! Incremental syntax colors for text being edited (a conflict block, a
//! file in the viewer).

use std::ops::Range;
use std::path::PathBuf;

use iced::Color;
use iced::advanced::text;
use syntect::easy::HighlightLines;
use syntect::highlighting::HighlightState;
use syntect::parsing::ParseState;

use crate::theme::Tokens;

type Colors = Vec<(Range<usize>, Color)>;

/// What the colors depend on.
#[derive(Clone, PartialEq)]
pub(crate) struct Settings {
    pub path: PathBuf,
    pub tokens: Tokens,
    /// Lines to color: those in view. An editor laid out at its full
    /// height asks for every line, and coloring thousands of them (each is
    /// laid out again for it) takes far longer than a frame.
    pub view: Range<usize>,
    /// Lines in the text, to keep the colors of the lines below an edit
    /// with those lines when it adds or removes some.
    pub lines: usize,
}

/// Restart parsing from a nearby checkpoint when the user edits earlier lines.
pub(crate) struct Editor {
    settings: Settings,
    parser: Option<HighlightLines<'static>>,
    checkpoints: Vec<(HighlightState, ParseState)>,
    /// Lines colored from the start of the text as it is now.
    parsed: usize,
    /// The line asked for next.
    line: usize,
    rows: Vec<Row>,
    /// Lines added (or removed) that `rows` does not know of yet.
    grown: isize,
}

/// Colors of a line. Past `Editor::parsed` they may be from before an
/// edit, until the line comes into view.
#[derive(Clone, Default)]
struct Row {
    colors: Colors,
    /// It came into view: the editor has these colors.
    given: bool,
}

const INTERVAL: usize = 32;
/// Lines past this one stay uncolored.
const MAX_LINES: usize = 6000;

impl Editor {
    fn rewind(&mut self, line: usize) {
        let checkpoint = (line / INTERVAL).min(self.checkpoints.len());
        let engine = super::get();
        self.checkpoints.truncate(checkpoint);
        self.parsed = checkpoint * INTERVAL;
        self.parser = if let Some((highlight, parse)) = self.checkpoints.last().cloned() {
            Some(HighlightLines::from_state(&engine.theme, highlight, parse))
        } else {
            engine
                .syntax_for(&self.settings.path)
                .map(|syntax| HighlightLines::new(syntax, &engine.theme))
        };
    }

    /// Moves the colors below `line` along with the lines just added or
    /// removed there.
    fn shift(&mut self, line: usize) {
        let grown = std::mem::take(&mut self.grown);
        let at = (line + 1).min(self.rows.len());
        if grown > 0 {
            let added = std::iter::repeat_with(Row::default).take(grown.unsigned_abs());
            self.rows.splice(at..at, added);
        } else {
            let end = (at + grown.unsigned_abs()).min(self.rows.len());
            self.rows.drain(at..end);
        }
    }

    fn parse(&mut self, line: &str) -> Colors {
        let mut colors = Colors::new();
        let Some(mut parser) = self.parser.take() else {
            return colors;
        };
        let engine = super::get();
        if line.len() <= 8192
            && let Ok(parts) = parser.highlight_line(&format!("{line}\n"), &engine.syntaxes)
        {
            let mut start = 0;
            for (style, part) in parts {
                let end = (start + part.len()).min(line.len());
                if end > start {
                    colors.push((
                        start..end,
                        self.settings.tokens.tone(super::tone_of(style.foreground)),
                    ));
                }
                start = end;
            }
        }
        if (self.parsed + 1).is_multiple_of(INTERVAL) {
            let (highlight, parse) = parser.state();
            self.checkpoints.push((highlight.clone(), parse.clone()));
            parser = HighlightLines::from_state(&engine.theme, highlight, parse);
        }
        self.parser = Some(parser);
        colors
    }
}

impl text::Highlighter for Editor {
    type Settings = Settings;
    type Highlight = Color;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Color)>;

    fn new(settings: &Self::Settings) -> Self {
        let mut editor = Self {
            settings: settings.clone(),
            parser: None,
            checkpoints: Vec::new(),
            parsed: 0,
            line: 0,
            rows: Vec::new(),
            grown: 0,
        };
        editor.rewind(0);
        editor
    }

    fn update(&mut self, settings: &Self::Settings) {
        if self.settings.path != settings.path || self.settings.tokens != settings.tokens {
            *self = Self::new(settings);
            return;
        }
        self.grown += settings.lines.cast_signed() - self.settings.lines.cast_signed();
        self.settings = settings.clone();
        // Lines scrolled into view: go on from the last one parsed, and
        // give the ones that were skipped.
        let view = settings.view.start..settings.view.end.min(self.rows.len());
        if view.end > self.parsed {
            self.line = self.line.min(self.parsed);
        }
        if let Some(new) = view.clone().find(|&line| !self.rows[line].given) {
            self.line = self.line.min(new);
        }
    }

    fn change_line(&mut self, line: usize) {
        self.shift(line);
        if line < self.parsed {
            self.rewind(line);
        }
        self.line = self.line.min(line).min(self.parsed);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let index = self.line;
        self.line += 1;
        if self.rows.len() <= index {
            self.rows.resize_with(index + 1, Row::default);
        }
        if index == self.parsed && index < self.settings.view.end.min(MAX_LINES) {
            self.rows[index].colors = self.parse(line);
            self.parsed += 1;
        }
        let row = &mut self.rows[index];
        row.given |= self.settings.view.contains(&index);
        let mut colors = if row.given {
            row.colors.clone()
        } else {
            Colors::new()
        };
        colors.retain(|(range, _)| line.get(range.clone()).is_some());
        colors.into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::text::Highlighter;

    fn settings(view: Range<usize>, lines: usize) -> Settings {
        Settings {
            path: "retry.rs".into(),
            tokens: crate::theme::preset("dark"),
            view,
            lines,
        }
    }

    /// What the text editor does for a frame: every line from the current.
    fn frame(editor: &mut Editor, lines: &[&str]) -> Vec<(usize, Colors)> {
        (editor.current_line()..lines.len())
            .map(|i| (i, editor.highlight_line(lines[i]).collect()))
            .collect()
    }

    #[test]
    fn editing_after_a_checkpoint_preserves_multiline_comment_colors() {
        let settings = settings(0..usize::MAX, INTERVAL + 2);
        let mut editor = Editor::new(&settings);
        for _ in 1..INTERVAL {
            let _ = editor.highlight_line("fn f() {}").count();
        }
        let _ = editor.highlight_line("/* opening comment").count();
        let before = editor.highlight_line("still a comment").collect::<Vec<_>>();
        let _ = editor.highlight_line("*/").count();
        editor.change_line(INTERVAL);
        assert_eq!(editor.current_line(), INTERVAL);
        assert_eq!(
            editor.highlight_line("still a comment").collect::<Vec<_>>(),
            before
        );
        assert!(
            before
                .iter()
                .any(|(_, color)| *color == settings.tokens.tone(super::super::Tone::Comment))
        );
    }

    #[test]
    fn lines_are_colored_once_they_come_into_view() {
        let lines = vec!["let x = 1;"; 100];
        let mut editor = Editor::new(&settings(0..10, 100));
        let first = frame(&mut editor, &lines);
        assert!(!first[9].1.is_empty());
        assert!(first[10].1.is_empty(), "below the view");
        editor.update(&settings(50..60, 100));
        let more = frame(&mut editor, &lines);
        assert_eq!(more[0].0, 10, "goes on from the last colored line");
        assert_eq!(more[49].1, first[9].1);
        assert!(more[50].1.is_empty());
        assert!(more[0].1.is_empty(), "passed over, not seen");
        editor.update(&settings(8..12, 100));
        let back = frame(&mut editor, &lines);
        assert_eq!(back[0].0, 10, "the first line not given yet");
        assert_eq!(back[1].1, first[9].1);
        assert!(back[2].1.is_empty());
        assert_eq!(back[49].1, first[9].1, "what was seen keeps its colors");
    }

    #[test]
    fn lines_below_an_edit_keep_their_colors() {
        let mut lines = vec!["fn f() {}", "let x = 1;", "// note", "struct A;"];
        let mut editor = Editor::new(&settings(0..4, 4));
        let before = frame(&mut editor, &lines);
        // The view now ends above the last two lines, and one is added.
        lines.insert(1, "use a;");
        editor.update(&settings(0..2, 5));
        editor.change_line(0);
        let after = frame(&mut editor, &lines);
        assert_eq!(after[3].1, before[2].1);
        assert_eq!(after[4].1, before[3].1);
        lines.remove(1);
        editor.update(&settings(0..2, 4));
        editor.change_line(0);
        assert_eq!(frame(&mut editor, &lines), before);
    }
}
