//! The worktree draft and the aligned rows of each conflicted region.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use gf_git::ConflictDocument;
use gf_git::conflict::{self, Choice, Segment};
use gix_imara_diff::{Algorithm, Diff, InternedInput};

use crate::highlight::{self, Spans};
use crate::widgets::{format::code_line, virtual_list::columns};

pub(super) const MAX_LINES: usize = 30_000;

#[derive(Debug)]
pub(super) struct Block {
    pub segment: usize,
    pub line: usize,
    pub base_width: usize,
    pub base: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pair {
    pub ours: Option<usize>,
    pub theirs: Option<usize>,
    pub changed: bool,
}

#[derive(Debug, Default)]
pub(super) struct Source {
    pub width: usize,
    pub lines: Vec<String>,
    pub spans: Vec<Spans>,
    pub regions: Vec<Range<usize>>,
    pub projected: bool,
}

// Locate the marker blocks in the index version. Keep every source-only
// context line, including deletions outside the conflict. If someone edited
// the markers, show the exact text the side buttons will actually accept.
impl Source {
    fn new(path: &Path, segments: &[Segment], original: Option<&str>, right: bool) -> Self {
        let mut projected = Vec::new();
        let mut regions = Vec::new();
        for segment in segments {
            match segment {
                Segment::Common(s) => projected.extend(s.lines()),
                Segment::Conflict(b) => {
                    let start = projected.len();
                    projected.extend(if right {
                        b.theirs.lines()
                    } else {
                        b.ours.lines()
                    });
                    regions.push(start..projected.len());
                }
            }
        }
        let mut from_index = false;
        let mut lines = projected.clone();
        if let Some(text) = original.filter(|s| s.lines().take(MAX_LINES + 1).count() <= MAX_LINES)
        {
            let source: Vec<_> = text.lines().collect();
            let pairs = align_lines(source.iter().copied(), projected.iter().copied());
            let mut positions = vec![0; projected.len() + 1];
            let mut consumed = 0;
            for pair in pairs {
                if let Some(to) = pair.theirs {
                    positions[to] = consumed;
                }
                consumed += usize::from(pair.ours.is_some());
            }
            positions[projected.len()] = source.len();
            let mapped: Vec<_> = regions
                .iter()
                .map(|r| {
                    let start = positions[r.start];
                    start..start + r.len()
                })
                .collect();
            if mapped
                .iter()
                .zip(&regions)
                .all(|(m, r)| source.get(m.clone()) == Some(&projected[r.clone()]))
                && mapped.windows(2).all(|w| w[0].end <= w[1].start)
            {
                from_index = true;
                lines = source;
                regions = mapped;
            }
        }
        let spans = highlight_lines(path, &lines);
        Self {
            width: display_width(lines.iter().copied()),
            lines: lines.into_iter().map(str::to_owned).collect(),
            spans,
            regions,
            projected: !from_index,
        }
    }
}

pub(super) fn display_width<'a>(lines: impl Iterator<Item = &'a str>) -> usize {
    lines.map(|s| columns(&code_line(s))).max().unwrap_or(0)
}

pub(super) fn highlight_lines(path: &Path, lines: &[&str]) -> Vec<Spans> {
    if lines.len() > 6000
        || lines.iter().any(|s| s.len() > 8192)
        || lines.iter().map(|s| s.len()).sum::<usize>() > 512 * 1024
    {
        return Vec::new();
    }
    highlight::get().highlight(path, lines).unwrap_or_default()
}

#[derive(Debug)]
pub struct Prepared {
    pub(super) original: Arc<ConflictDocument>,
    pub(super) segments: Option<Vec<Segment>>,
    pub(super) blocks: Vec<Block>,
    pub(super) common: Vec<Vec<String>>,
    pub(super) sources: [Source; 2],
    pub(super) comparison: Arc<Layout>,
    pub(super) common_width: usize,
    pub(super) base_width: usize,
    pub(super) base: Vec<String>,
}

impl Prepared {
    pub fn new(document: ConflictDocument, path: &Path) -> Self {
        let segments = document
            .worktree
            .as_deref()
            .filter(|text| text.lines().take(MAX_LINES + 1).count() <= MAX_LINES)
            .and_then(|text| conflict::parse_with_width(text, document.marker_width));
        let mut blocks = Vec::new();
        let mut common = Vec::new();
        let mut line = 1;
        for (segment, entry) in segments.iter().flatten().enumerate() {
            match entry {
                Segment::Common(text) => {
                    let lines: Vec<_> = text.lines().map(str::to_owned).collect();
                    line += lines.len();
                    common.push(lines);
                }
                Segment::Conflict(block) => {
                    blocks.push(Block {
                        segment,
                        line,
                        base_width: display_width(
                            block.base.as_deref().unwrap_or_default().lines(),
                        ),
                        base: block
                            .base
                            .as_deref()
                            .unwrap_or_default()
                            .lines()
                            .map(str::to_owned)
                            .collect(),
                    });
                    line += 3
                        + block.ours.lines().count()
                        + block.theirs.lines().count()
                        + block
                            .base
                            .as_ref()
                            .map_or(0, |base| 1 + base.lines().count());
                    common.push(Vec::new());
                }
            }
        }
        let base: Vec<String> = document.sources[0]
            .as_deref()
            .unwrap_or_default()
            .lines()
            .take(MAX_LINES)
            .map(str::to_owned)
            .collect();
        let sources = [false, true].map(|right| {
            if blocks.is_empty() {
                return Source::default();
            }
            Source::new(
                path,
                segments.as_deref().unwrap_or_default(),
                document.sources[1 + usize::from(right)].as_deref(),
                right,
            )
        });
        let common_width = display_width(common.iter().flatten().map(String::as_str));
        let base_width = display_width(base.iter().map(String::as_str));
        let comparison = Layout::compare(&sources, &blocks, &common);
        let context: Vec<_> = common.iter().flatten().map(String::as_str).collect();
        let _ = comparison.result_spans.set(highlight_lines(path, &context));
        let comparison = Arc::new(comparison);
        Self {
            original: Arc::new(document),
            segments,
            blocks,
            common,
            sources,
            comparison,
            common_width,
            base_width,
            base,
        }
    }

    pub(super) fn block(&self, n: usize) -> Option<&conflict::Block> {
        match self.segments.as_ref()?.get(self.blocks.get(n)?.segment)? {
            Segment::Conflict(block) => Some(block),
            Segment::Common(_) => None,
        }
    }

    pub(super) fn has_following_content(&self, n: usize) -> bool {
        self.segments
            .as_ref()
            .zip(self.blocks.get(n))
            .is_some_and(|(segments, block)| block.segment + 1 < segments.len())
    }

    pub(super) fn resolved_text(&self, n: usize, resolution: &Resolution) -> Option<String> {
        let text = match resolution {
            Resolution::Edited(text) => return Some(text.clone()),
            Resolution::Side(choice) => {
                let mut text = self.block(n)?.resolve(*choice);
                let stage = match choice {
                    Choice::Ours | Choice::BothTheirsFirst => 1,
                    Choice::Theirs | Choice::Both => 2,
                    Choice::Base => 0,
                };
                let source = self.original.sources[stage].as_deref();
                if !self.has_following_content(n)
                    && let Some(source) = source.filter(|src| !src.ends_with('\n'))
                    && let Some(tail) = text.lines().next_back()
                    && !tail.is_empty()
                    && source.ends_with(tail)
                {
                    let end = text
                        .strip_suffix("\r\n")
                        .or_else(|| text.strip_suffix('\n'))
                        .map(str::len);
                    if let Some(end) = end {
                        text.truncate(end);
                    }
                }
                text
            }
        };
        Some(text)
    }
}

fn align_lines<'a>(
    ours: impl Iterator<Item = &'a str>,
    theirs: impl Iterator<Item = &'a str>,
) -> Vec<Pair> {
    let mut input = InternedInput::default();
    input.update_before(ours);
    input.update_after(theirs);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let mut pairs = Vec::new();
    let (mut before, mut after) = (0, 0);
    for hunk in diff.hunks() {
        let left = hunk.before.start as usize..hunk.before.end as usize;
        let right = hunk.after.start as usize..hunk.after.end as usize;
        append(&mut pairs, before..left.start, after..right.start, false);
        before = left.end;
        after = right.end;
        append(&mut pairs, left, right, true);
    }
    append(
        &mut pairs,
        before..input.before.len(),
        after..input.after.len(),
        false,
    );
    pairs
}

fn append(out: &mut Vec<Pair>, ours: Range<usize>, theirs: Range<usize>, changed: bool) {
    for i in 0..ours.len().max(theirs.len()) {
        out.push(Pair {
            ours: ours.clone().nth(i),
            theirs: theirs.clone().nth(i),
            changed,
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Resolution {
    Side(Choice),
    Edited(String),
}

#[derive(Debug, Clone, Copy)]
pub(super) enum ResultLine {
    Common { segment: usize, line: usize },
    Block { block: usize, line: usize },
    Edited(usize),
}

impl ResultLine {
    pub fn text<'a>(
        self,
        layout: &'a Layout,
        file: &'a Prepared,
        blocks: &'a [Arc<Vec<String>>],
    ) -> &'a str {
        match self {
            Self::Common { segment, line } => &file.common[segment][line],
            Self::Block { block, line } => &blocks[block][line],
            Self::Edited(line) => &layout.edited_lines[line],
        }
    }
}

/// One line of the comparison: what each side and the result show there.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Row {
    pub sources: Pair,
    pub result: Option<ResultLine>,
    /// A change only one side made, which Git merged without a conflict.
    pub change: bool,
    /// The conflict block the line belongs to.
    pub block: Option<usize>,
}

impl Row {
    pub fn result(self) -> Option<ResultLine> {
        self.result
    }

    fn blank(block: Option<usize>) -> Self {
        Self {
            block,
            ..Self::default()
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Layout {
    pub rows: Vec<Row>,
    pub result_spans: std::sync::OnceLock<Vec<Spans>>,
    pub numbers: Vec<usize>,
    edited_lines: Vec<String>,
    /// Rows of each conflict block; never empty.
    pub blocks: Vec<Range<usize>>,
    pub differences: Vec<Vec<usize>>,
    /// First row of each run of non-conflicting changes.
    pub changes: Vec<usize>,
}

impl Layout {
    fn compare(sources: &[Source; 2], blocks: &[Block], common: &[Vec<String>]) -> Self {
        let mut layout = Self::default();
        let mut start = [0, 0];
        for (n, block) in blocks.iter().enumerate() {
            let ranges = sources.each_ref().map(|s| s.regions[n].clone());
            let end = ranges.each_ref().map(|r| r.start);
            let segment = block.segment.checked_sub(1);
            layout.context(
                sources,
                start,
                end,
                segment.map(|i| (i, common[i].as_slice())),
            );
            let first = layout.rows.len();
            let differences = layout.source_rows(
                sources,
                ranges.each_ref().map(|r| r.start),
                ranges.each_ref().map(|r| r.end),
                Some(n),
            );
            if layout.rows.len() == first {
                layout.rows.push(Row::blank(Some(n)));
            }
            layout.differences.push(differences);
            start = ranges.map(|r| r.end);
        }
        if let Some(block) = blocks.last() {
            let end = sources.each_ref().map(|s| s.lines.len());
            let segment = block.segment + 1;
            layout.context(
                sources,
                start,
                end,
                common.get(segment).map(|lines| (segment, lines.as_slice())),
            );
        }
        layout.finish();
        layout
    }

    // Use the merged context as the anchor. Matching each source independently
    // keeps a one-sided insertion lined up with its counterpart in the result.
    fn context(
        &mut self,
        sources: &[Source; 2],
        start: [usize; 2],
        end: [usize; 2],
        context: Option<(usize, &[String])>,
    ) {
        let Some((segment, lines)) = context.filter(|(_, lines)| !lines.is_empty()) else {
            self.source_rows(sources, start, end, None);
            return;
        };
        let mut positions = start;
        let mut alignments = [0, 1].map(|side| {
            align_lines(
                sources[side].lines[start[side]..end[side]]
                    .iter()
                    .map(String::as_str),
                lines.iter().map(String::as_str),
            )
            .into_iter()
            .peekable()
        });
        for line in 0..=lines.len() {
            let gap = positions;
            let matches = [0, 1].map(|side| {
                let alignment = &mut alignments[side];
                while alignment.peek().is_some_and(|pair| pair.theirs.is_none()) {
                    alignment.next();
                    positions[side] += 1;
                }
                alignment
                    .next()
                    .and_then(|pair| pair.ours)
                    .map(|i| i + start[side])
            });
            self.source_rows(sources, gap, positions, None);
            if line < lines.len() {
                let [ours, theirs] = matches;
                let changed =
                    ours.map(|i| &sources[0].lines[i]) != theirs.map(|i| &sources[1].lines[i]);
                self.rows.push(Row {
                    sources: Pair {
                        ours,
                        theirs,
                        changed,
                    },
                    result: Some(ResultLine::Common { segment, line }),
                    // A merged line one side lacks: the other side added it.
                    change: ours.is_none() || theirs.is_none(),
                    block: None,
                });
                for side in 0..2 {
                    positions[side] += usize::from(matches[side].is_some());
                }
            }
        }
    }

    /// Source lines side by side. Outside a block they are not in the
    /// merged result: one side removed or rewrote them.
    fn source_rows(
        &mut self,
        sources: &[Source; 2],
        start: [usize; 2],
        end: [usize; 2],
        block: Option<usize>,
    ) -> Vec<usize> {
        if start == end {
            return Vec::new();
        }
        let [a, b] = [0, 1].map(|i| {
            sources[i].lines[start[i]..end[i]]
                .iter()
                .map(String::as_str)
        });
        let mut changed = false;
        let mut differences = Vec::new();
        for mut pair in align_lines(a, b) {
            if pair.changed && !changed {
                differences.push(self.rows.len());
            }
            changed = pair.changed;
            pair.ours = pair.ours.map(|i| i + start[0]);
            pair.theirs = pair.theirs.map(|i| i + start[1]);
            self.rows.push(Row {
                sources: pair,
                result: None,
                change: block.is_none(),
                block,
            });
        }
        differences
    }

    pub fn with_results(
        &self,
        result: &[Arc<Vec<String>>],
        choices: &[Option<Resolution>],
    ) -> Self {
        let mut layout = Self {
            differences: vec![Vec::new(); self.blocks.len()],
            ..Self::default()
        };
        // Result lines a block has beyond its rows follow its last row.
        let flush = |layout: &mut Self, block: Option<usize>, next: usize| {
            if let Some(n) = block {
                layout.rows.extend((next..result[n].len()).map(|line| Row {
                    result: Some(ResultLine::Block { block: n, line }),
                    ..Row::blank(Some(n))
                }));
            }
        };
        let mut current = None;
        let mut next = 0;
        for (i, row) in self.rows.iter().copied().enumerate() {
            if row.block != current {
                flush(&mut layout, current, next);
                current = row.block;
                next = 0;
            }
            let Some(n) = row.block else {
                layout.rows.push(row);
                continue;
            };
            let sources = row.sources;
            let belongs = match choices[n] {
                Some(Resolution::Side(Choice::Ours)) => sources.ours.is_some(),
                Some(Resolution::Side(Choice::Theirs)) => sources.theirs.is_some(),
                _ => true,
            };
            let line = (belongs && next < result[n].len()).then_some(ResultLine::Block {
                block: n,
                line: next,
            });
            next += usize::from(line.is_some());
            if self.differences[n].binary_search(&i).is_ok() {
                layout.differences[n].push(layout.rows.len());
            }
            layout.rows.push(Row {
                result: line,
                ..row
            });
        }
        flush(&mut layout, current, next);
        layout.finish();
        layout
    }

    pub fn with_file_edit(
        &self,
        file: &Prepared,
        blocks: &[Arc<Vec<String>>],
        choices: &[Option<Resolution>],
        text: &str,
    ) -> Self {
        let mut layout = Self {
            edited_lines: text.lines().map(str::to_owned).collect(),
            differences: vec![Vec::new(); self.blocks.len()],
            ..Self::default()
        };
        // The preview has empty result cells for unresolved blocks. Their
        // source text lets handwritten replacements align with those rows.
        let anchors: Vec<_> = self
            .rows
            .iter()
            .map(|row| match row.result {
                Some(line) => Some(line.text(self, file, blocks)),
                None if row.block.is_some_and(|n| choices[n].is_none()) => row
                    .sources
                    .ours
                    .map(|i| file.sources[0].lines[i].as_str())
                    .or_else(|| {
                        row.sources
                            .theirs
                            .map(|i| file.sources[1].lines[i].as_str())
                    }),
                None => None,
            })
            .collect();
        let mut pairs = align_lines(
            anchors.iter().copied().flatten(),
            layout.edited_lines.iter().map(String::as_str),
        )
        .into_iter()
        .peekable();
        let last_anchor = anchors.iter().rposition(Option::is_some);
        for (i, row) in self.rows.iter().copied().enumerate() {
            let anchored = anchors[i].is_some();
            if anchored {
                while pairs.peek().is_some_and(|pair| pair.ours.is_none()) {
                    layout.push_edited_line(pairs.next().and_then(|pair| pair.theirs), row.block);
                }
            }
            if let Some(n) = row.block
                && self.differences[n].binary_search(&i).is_ok()
            {
                layout.differences[n].push(layout.rows.len());
            }
            let result = anchored
                .then(|| pairs.next())
                .flatten()
                .and_then(|pair| pair.theirs)
                .map(ResultLine::Edited);
            layout.rows.push(Row { result, ..row });
            if last_anchor == Some(i) {
                for pair in pairs.by_ref() {
                    layout.push_edited_line(pair.theirs, row.block);
                }
            }
        }
        for pair in pairs {
            layout.push_edited_line(pair.theirs, None);
        }
        layout.finish();
        layout
    }

    fn push_edited_line(&mut self, line: Option<usize>, block: Option<usize>) {
        self.rows.push(Row {
            result: line.map(ResultLine::Edited),
            ..Row::blank(block)
        });
    }

    /// Numbers the result lines and indexes blocks and changes.
    fn finish(&mut self) {
        let mut number = 0;
        self.numbers = Vec::with_capacity(self.rows.len());
        self.blocks.clear();
        self.changes.clear();
        let mut in_change = false;
        for (i, row) in self.rows.iter().enumerate() {
            self.numbers.push(number);
            number += usize::from(row.result.is_some());
            if let Some(n) = row.block {
                if self.blocks.len() <= n {
                    self.blocks.resize(n + 1, i..i);
                }
                let range = &mut self.blocks[n];
                if range.start == range.end {
                    *range = i..i + 1;
                } else {
                    range.end = i + 1;
                }
            }
            if row.change && !in_change {
                self.changes.push(i);
            }
            in_change = row.change;
        }
        if self.differences.len() < self.blocks.len() {
            self.differences.resize(self.blocks.len(), Vec::new());
        }
    }

    /// The block row `row` belongs to.
    pub fn block_at(&self, row: usize) -> Option<usize> {
        self.rows.get(row)?.block
    }

    /// Adds blank rows to the end of `block` so it spans at least `rows`
    /// lines: room for an editor laid over it.
    pub fn with_room(&self, block: usize, rows: usize) -> Self {
        let Some(range) = self.blocks.get(block) else {
            return self.copy_with(Vec::new(), 0);
        };
        let extra = rows.saturating_sub(range.len());
        self.copy_with(vec![Row::blank(Some(block)); extra], range.end)
    }

    /// Adds blank rows at the end so the layout spans at least `rows`
    /// lines: room for an editor of the whole result.
    pub fn with_tail(&self, rows: usize) -> Self {
        let extra = rows.saturating_sub(self.rows.len());
        self.copy_with(vec![Row::blank(None); extra], self.rows.len())
    }

    fn copy_with(&self, insert: Vec<Row>, at: usize) -> Self {
        let extra = insert.len();
        let shift = |i: usize| if i >= at { i + extra } else { i };
        let mut rows = self.rows.clone();
        rows.splice(at..at, insert);
        let mut layout = Self {
            rows,
            edited_lines: self.edited_lines.clone(),
            differences: self
                .differences
                .iter()
                .map(|rows| rows.iter().copied().map(shift).collect())
                .collect(),
            ..Self::default()
        };
        layout.finish();
        // Blank rows carry no result line, so the result numbering and
        // its highlighting stay valid.
        if let Some(spans) = self.result_spans.get() {
            let _ = layout.result_spans.set(spans.clone());
        }
        layout
    }
}

pub(super) fn draft(
    file: &Prepared,
    resolutions: &[Option<Resolution>],
    keep_markers: bool,
) -> Option<String> {
    let mut text = String::new();
    let mut next = resolutions.iter().enumerate();
    for segment in file.segments.as_ref()? {
        match segment {
            Segment::Common(common) => text.push_str(common),
            Segment::Conflict(_) => {
                let (n, choice) = next.next()?;
                if let Some(choice) = choice {
                    text.push_str(&file.resolved_text(n, choice)?);
                } else if keep_markers {
                    text.push_str(&conflict::render(std::slice::from_ref(segment), &[]));
                } else {
                    return None;
                }
            }
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_aligns_with_source_only_context_and_keeps_choices_anchored() {
        let path = Path::new("x.txt");
        let segments = conflict::parse_with_width(
            "start\nadded on right\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> topic\nend\n",
            7,
        )
        .expect("conflict");
        let sources = [
            Source::new(
                path,
                &segments,
                Some("removed elsewhere\nstart\na\nend\n"),
                false,
            ),
            Source::new(
                path,
                &segments,
                Some("start\nadded on right\nb\nend\n"),
                true,
            ),
        ];
        let blocks = [Block {
            segment: 1,
            line: 3,
            base_width: 0,
            base: Vec::new(),
        }];
        let common = [
            vec!["start".into(), "added on right".into()],
            Vec::new(),
            vec!["end".into()],
        ];
        let layout = Layout::compare(&sources, &blocks, &common).with_results(
            &[Arc::new(vec!["b".into(), "extra".into()])],
            &[Some(Resolution::Edited("b\nextra\n".into()))],
        );
        let row = |n: usize| layout.rows[n];
        // Only main has it: feature removed it, a change Git merged.
        assert!(matches!(
            row(0).sources,
            Pair {
                ours: Some(0),
                theirs: None,
                ..
            }
        ));
        assert!(row(0).result.is_none() && row(0).change && row(0).block.is_none());
        assert!(!row(1).change, "both sides agree on the context");
        // Feature added it, and the merged result holds it.
        assert!(matches!(
            row(2).sources,
            Pair {
                ours: None,
                theirs: Some(1),
                ..
            }
        ));
        assert!(matches!(
            row(2).result,
            Some(ResultLine::Common { line: 1, .. })
        ));
        assert!(row(2).change);
        assert_eq!(layout.changes, [0, 2]);
        // The block: the edited result runs one line past its sources.
        assert_eq!(layout.blocks.len(), 1);
        assert_eq!(layout.blocks[0], 3..5);
        assert!(matches!(
            row(4),
            Row {
                sources: Pair {
                    ours: None,
                    theirs: None,
                    ..
                },
                result: Some(ResultLine::Block { block: 0, line: 1 }),
                block: Some(0),
                ..
            }
        ));
        assert!(row(5).block.is_none() && !row(5).change);
        assert_eq!(layout.differences[0], [3]);
        assert_eq!(layout.numbers[5], 4);
    }

    #[test]
    fn room_for_an_editor_extends_only_its_block() {
        let segments =
            conflict::parse_with_width("a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> t\nb\n", 7)
                .expect("conflict");
        let sources = [
            Source::new(Path::new("x.txt"), &segments, Some("a\nx\nb\n"), false),
            Source::new(Path::new("x.txt"), &segments, Some("a\ny\nb\n"), true),
        ];
        let blocks = [Block {
            segment: 1,
            line: 2,
            base_width: 0,
            base: Vec::new(),
        }];
        let common = [vec!["a".into()], Vec::new(), vec!["b".into()]];
        let layout = Layout::compare(&sources, &blocks, &common);
        let block = layout.blocks[0].clone();
        assert_eq!(block.len(), 1);
        assert_eq!(layout.block_at(block.start), Some(0));
        assert_eq!(layout.block_at(block.start - 1), None);
        assert_eq!(layout.block_at(block.end), None);

        let roomy = layout.with_room(0, 6);
        assert_eq!(roomy.blocks[0].len(), 6);
        assert_eq!(roomy.rows.len(), layout.rows.len() + 5);
        assert_eq!(roomy.differences, layout.differences);
        // The common line after the block keeps its result number.
        assert_eq!(roomy.numbers.last(), layout.numbers.last());
        assert_eq!(layout.with_room(0, 1).rows.len(), layout.rows.len());
        let tall = layout.with_tail(layout.rows.len() + 4);
        assert_eq!(tall.rows.len(), layout.rows.len() + 4);
        assert_eq!(tall.blocks, layout.blocks);
        assert_eq!(layout.with_tail(1).rows.len(), layout.rows.len());
    }
}
