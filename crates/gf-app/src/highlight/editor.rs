//! Incremental syntax colors for the conflict block being edited.

use std::ops::Range;
use std::path::PathBuf;

use iced::Color;
use iced::advanced::text;
use syntect::easy::HighlightLines;
use syntect::highlighting::HighlightState;
use syntect::parsing::ParseState;

use crate::theme::Tokens;

/// Restart parsing from a nearby checkpoint when the user edits earlier lines.
pub(crate) struct Editor {
    settings: (PathBuf, Tokens),
    parser: Option<HighlightLines<'static>>,
    checkpoints: Vec<(HighlightState, ParseState)>,
    line: usize,
}

const INTERVAL: usize = 32;

impl text::Highlighter for Editor {
    type Settings = (PathBuf, Tokens);
    type Highlight = Color;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Color)>;

    fn new(settings: &Self::Settings) -> Self {
        let engine = super::get();
        Self {
            parser: engine
                .syntax_for(&settings.0)
                .map(|syntax| HighlightLines::new(syntax, &engine.theme)),
            settings: settings.clone(),
            checkpoints: Vec::new(),
            line: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        *self = Self::new(settings);
    }

    fn change_line(&mut self, line: usize) {
        if line >= self.line {
            return;
        }
        let checkpoint = line / INTERVAL;
        if checkpoint == 0 || checkpoint > self.checkpoints.len() {
            *self = Self::new(&self.settings);
            return;
        }
        self.checkpoints.truncate(checkpoint);
        let (highlight, parse) = self.checkpoints[checkpoint - 1].clone();
        self.parser = Some(HighlightLines::from_state(
            &super::get().theme,
            highlight,
            parse,
        ));
        self.line = checkpoint * INTERVAL;
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let mut spans = Vec::new();
        self.line += 1;
        if let Some(mut parser) = self.parser.take() {
            let engine = super::get();
            if line.len() <= 8192 && self.line <= 6000 {
                let input = format!("{line}\n");
                if let Ok(parts) = parser.highlight_line(&input, &engine.syntaxes) {
                    let mut start = 0;
                    for (style, part) in parts {
                        let end = (start + part.len()).min(line.len());
                        if end > start {
                            spans.push((
                                start..end,
                                self.settings.1.tone(super::tone_of(style.foreground)),
                            ));
                        }
                        start = end;
                    }
                }
            }
            if self.line.is_multiple_of(INTERVAL) && self.line <= 6000 {
                let (highlight, parse) = parser.state();
                self.checkpoints.push((highlight.clone(), parse.clone()));
                parser = HighlightLines::from_state(&engine.theme, highlight, parse);
            }
            self.parser = Some(parser);
        }
        spans.into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::text::Highlighter;

    #[test]
    fn editing_after_a_checkpoint_preserves_multiline_comment_colors() {
        let settings = (PathBuf::from("retry.rs"), crate::theme::preset("gf-dark"));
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
                .any(|(_, color)| *color == settings.1.tone(super::super::Tone::Comment))
        );
    }
}
