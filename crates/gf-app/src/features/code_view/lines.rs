//! Maps the visible file rows to their text, markers, and selection positions.

use std::ops::Range;

use gf_core::model::LineKind;
use unicode_segmentation::UnicodeSegmentation;

use super::{Code, Pane, PreviewRow, State};
use crate::highlight::Spans;

/// Display row and caret column, including the marker slot at column zero.
pub(super) type Position = (usize, usize);

pub(super) struct Line<'a> {
    pub kind: LineKind,
    pub version: Pane,
    pub index: usize,
    pub text: &'a str,
    pub spans: Option<&'a Spans>,
    clipboard_marker: Option<char>,
    ending: &'a str,
}

impl Line<'_> {
    pub fn first_column(&self) -> usize {
        usize::from(self.clipboard_marker.is_none())
    }

    pub fn last_column(&self) -> usize {
        1 + self.text.chars().count()
    }

    pub fn word(&self, hit: usize, caret: usize) -> Range<usize> {
        let hit = hit.max(self.first_column());
        if hit == 0 {
            return 0..1;
        }
        let mut start = 1;
        for segment in self.text.split_word_bounds() {
            let end = start + segment.chars().count();
            if hit < end {
                return start..end;
            }
            start = end;
        }
        caret..caret
    }

    pub fn selected(&self, row: usize, range: &Range<Position>) -> Option<(usize, usize, bool)> {
        let (first, start) = range.start;
        let (last, end) = range.end;
        if range.is_empty() || row < first || row > last {
            return None;
        }
        let start = if row == first {
            start.max(self.first_column())
        } else {
            self.first_column()
        };
        let end = if row == last { end } else { self.last_column() };
        let newline = row < last && !self.ending.is_empty();
        (start < end || newline).then_some((start, end, newline))
    }

    fn copy_selected(&self, out: &mut String, row: usize, range: &Range<Position>) {
        let Some((start, end, newline)) = self.selected(row, range) else {
            return;
        };
        if start == 0
            && end > 0
            && let Some(marker) = self.clipboard_marker
        {
            out.push(marker);
        }
        let start = start.saturating_sub(1);
        let end = end.saturating_sub(1);
        out.extend(
            self.text
                .chars()
                .skip(start)
                .take(end.saturating_sub(start)),
        );
        if newline {
            out.push_str(self.ending);
        }
    }
}

impl Code {
    pub(super) fn inline_len(&self) -> usize {
        self.preview_rows
            .as_ref()
            .map_or(self.lines.len(), Vec::len)
    }

    pub(super) fn inline_line(&self, row: usize) -> Option<Line<'_>> {
        let mut line = match &self.preview_rows {
            None => self.source_line(row, LineKind::Context, Pane::After)?,
            Some(rows) => match rows.get(row)? {
                PreviewRow::File(index, kind) => self.source_line(*index, *kind, Pane::After)?,
                PreviewRow::Removed {
                    number,
                    text,
                    newline,
                } => {
                    let index = *number as usize - 1;
                    let content = text.strip_suffix('\r').unwrap_or(text);
                    Line {
                        kind: LineKind::Removed,
                        version: Pane::Before,
                        index,
                        text: content,
                        spans: self
                            .compared_code(Pane::Before)
                            .and_then(|code| code.spans_at(index)),
                        clipboard_marker: None,
                        ending: match (content.len() != text.len(), newline) {
                            (true, true) => "\r\n",
                            (true, false) => "\r",
                            (false, true) => "\n",
                            (false, false) => "",
                        },
                    }
                }
            },
        };
        line.clipboard_marker = match line.kind {
            LineKind::Added => Some('+'),
            LineKind::Removed => Some('-'),
            LineKind::Context => None,
        };
        // A replacement may show the old EOF line immediately above a new row.
        if row + 1 < self.inline_len() && !line.ending.ends_with('\n') {
            line.ending = if line.ending.is_empty() { "\n" } else { "\r\n" };
        }
        Some(line)
    }

    pub(super) fn compared_code(&self, side: Pane) -> Option<&Code> {
        let comparison = self.comparison.as_ref()?;
        match side {
            Pane::Before if comparison.deleted => Some(self),
            Pane::Before => comparison.before.as_deref(),
            Pane::After if comparison.deleted => None,
            Pane::After => Some(self),
        }
    }

    pub(super) fn compared_line(&self, row: usize, side: Pane) -> Option<Line<'_>> {
        let comparison = self.comparison.as_ref()?;
        let (index, kind) = comparison.rows.get(row)?.line(side)?;
        self.compared_code(side)?.source_line(index, kind, side)
    }

    fn spans_at(&self, index: usize) -> Option<&Spans> {
        self.spans.as_ref()?.get(index)
    }

    fn source_line(&self, index: usize, kind: LineKind, version: Pane) -> Option<Line<'_>> {
        let range = self.lines.get(index)?;
        let next = self
            .lines
            .get(index + 1)
            .map_or(self.text.len(), |line| line.start);
        Some(Line {
            kind,
            version,
            index,
            text: &self.text[range.clone()],
            spans: self.spans_at(index),
            clipboard_marker: None,
            ending: &self.text[range.end..next],
        })
    }
}

impl State {
    pub(super) fn line_at(&self, side: Pane, row: usize) -> Option<Line<'_>> {
        let code = self.code()?;
        if self.split {
            code.compared_line(row, side)
        } else {
            code.inline_line(row)
        }
    }

    pub(super) fn copy_selection(&self) -> Option<String> {
        let range = self.selection();
        if range.is_empty() {
            return None;
        }
        let mut text = String::new();
        for row in range.start.0..=range.end.0 {
            if let Some(line) = self.line_at(self.active_pane, row) {
                line.copy_selected(&mut text, row, &range);
            }
        }
        (!text.is_empty()).then_some(text)
    }
}
