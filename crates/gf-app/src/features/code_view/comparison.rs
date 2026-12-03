//! Build aligned rows for a full-file comparison from the loaded Git diff.

use std::{ops::Range, sync::Arc};

use gf_core::model::{FileDiff, LineKind};

use super::{Code, Pane, scroll_marks};
use crate::widgets::format::changed_range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Row {
    pub before: Option<usize>,
    pub after: Option<usize>,
    pub changed: bool,
}

impl Row {
    pub(super) fn line(self, side: Pane) -> Option<(usize, LineKind)> {
        let (index, changed) = match side {
            Pane::Before => (self.before?, LineKind::Removed),
            Pane::After => (self.after?, LineKind::Added),
        };
        Some((
            index,
            if self.changed {
                changed
            } else {
                LineKind::Context
            },
        ))
    }
}

#[derive(Debug)]
pub(super) struct Comparison {
    pub before: Option<Box<Code>>,
    pub deleted: bool,
    pub rows: Vec<Row>,
    pub marks: Arc<[scroll_marks::Mark]>,
    replacements: Box<[Replacement]>,
}

#[derive(Debug)]
struct Replacement {
    lines: [usize; 2],
    ranges: [Range<usize>; 2],
}

impl Comparison {
    pub fn new(file: &Code, before: Option<Code>, diff: &FileDiff) -> Option<Self> {
        let deleted = diff.new_path.is_none();
        let old = if deleted { Some(file) } else { before.as_ref() };
        if diff.is_binary || diff.old_path.is_some() != old.is_some() {
            return None;
        }
        let new = (!deleted).then_some(file);
        let rows = aligned_rows(old, new, diff)?;
        let replacements = old.zip(new).map_or_else(Vec::new, |(old, new)| {
            rows.iter()
                .filter(|row| row.changed)
                .filter_map(|row| {
                    let (before, after) = row.before.zip(row.after)?;
                    let a = old.line(before);
                    let b = new.line(after);
                    Some(Replacement {
                        lines: [before, after],
                        ranges: [changed_range(a, b), changed_range(b, a)],
                    })
                })
                .collect()
        });
        let marks = scroll_marks::collect(rows.iter().map(|row| {
            if row.changed {
                [row.after.is_some(), row.before.is_some()]
            } else {
                [false; 2]
            }
        }));
        Some(Self {
            before: before.map(Box::new),
            deleted,
            rows,
            marks,
            replacements: replacements.into_boxed_slice(),
        })
    }

    /// Replacements are in source order in both panes.
    pub(super) fn changed_bytes(&self, pane: Pane, line: usize) -> Option<Range<usize>> {
        let side = usize::from(pane == Pane::After);
        let index = self
            .replacements
            .binary_search_by_key(&line, |change| change.lines[side])
            .ok()?;
        let range = &self.replacements[index].ranges[side];
        (!range.is_empty()).then(|| range.clone())
    }
}

fn start(line: u32, count: u32) -> Option<usize> {
    Some(if count == 0 {
        line
    } else {
        line.checked_sub(1)?
    } as usize)
}

fn unchanged(
    rows: &mut Vec<Row>,
    old: std::ops::Range<usize>,
    new: std::ops::Range<usize>,
) -> Option<()> {
    if old.len() != new.len() {
        return None;
    }
    rows.extend(old.zip(new).map(|(before, after)| Row {
        before: Some(before),
        after: Some(after),
        changed: false,
    }));
    Some(())
}

fn changed(rows: &mut Vec<Row>, old: std::ops::Range<usize>, new: std::ops::Range<usize>) {
    let count = old.len().max(new.len());
    let mut old = old;
    let mut new = new;
    rows.extend((0..count).map(|_| Row {
        before: old.next(),
        after: new.next(),
        changed: true,
    }));
}

fn aligned_rows(old: Option<&Code>, new: Option<&Code>, diff: &FileDiff) -> Option<Vec<Row>> {
    let old_len = old.map_or(0, |code| code.lines.len());
    let new_len = new.map_or(0, |code| code.lines.len());
    let mut rows = Vec::with_capacity(old_len.max(new_len));
    let (mut old_at, mut new_at) = (0, 0);
    for hunk in &diff.hunks {
        let old_start = start(hunk.old_start, hunk.old_lines)?;
        let new_start = start(hunk.new_start, hunk.new_lines)?;
        if !(old_at..=old_len).contains(&old_start) || !(new_at..=new_len).contains(&new_start) {
            return None;
        }
        unchanged(&mut rows, old_at..old_start, new_at..new_start)?;
        (old_at, new_at) = (old_start, new_start);
        let (mut block_old, mut block_new) = (old_at, new_at);
        for (line, content) in hunk.iter() {
            match line.kind {
                LineKind::Removed => {
                    let code = old?;
                    if old_at >= old_len || code.line(old_at) != content.trim_end_matches('\r') {
                        return None;
                    }
                    old_at += 1;
                }
                LineKind::Added => {
                    let code = new?;
                    if new_at >= new_len || code.line(new_at) != content.trim_end_matches('\r') {
                        return None;
                    }
                    new_at += 1;
                }
                LineKind::Context => {
                    if old_at >= old_len || new_at >= new_len {
                        return None;
                    }
                    changed(&mut rows, block_old..old_at, block_new..new_at);
                    unchanged(&mut rows, old_at..old_at + 1, new_at..new_at + 1)?;
                    old_at += 1;
                    new_at += 1;
                    (block_old, block_new) = (old_at, new_at);
                }
            }
        }
        changed(&mut rows, block_old..old_at, block_new..new_at);
    }
    unchanged(&mut rows, old_at..old_len, new_at..new_len)?;
    Some(rows)
}
