//! The conflicted file as read, and the aligned rows of its comparison.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use gf_git::ConflictDocument;
use gf_git::conflict::{self, Choice, Segment};
use gf_git::merge3::{self, Chunk, Origin};
use gix_imara_diff::{Algorithm, Diff, InternedInput};

use super::draft::{Draft, Resolution, Text};
use super::whole::{Listing, Trouble};
use crate::highlight::{self, Spans};
use crate::widgets::{format::code_line, virtual_list::columns};

/// Most lines the comparison lays out. A choice relays all rows on the UI
/// thread: about 1 ms at this size, more than a frame at twice as many.
pub(super) const MAX_LINES: usize = 100_000;

pub(super) fn line_count(text: &str) -> usize {
    text.lines().count()
}

#[derive(Debug)]
pub(super) struct Block {
    pub segment: usize,
    /// What both sides changed: the block's own base section, or else the
    /// lines of the index version behind it. Empty when both added lines.
    pub base: Option<Text>,
}

/// What a source line says about its side since the base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mark {
    Same,
    /// This side added or changed the line.
    New,
    /// The other side removed or changed the line.
    Old,
    /// Not known: no base, or both sides changed it.
    Unknown,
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
    /// Per line; empty when the versions could not be compared.
    marks: Vec<Mark>,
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
        if let Some(text) = original.filter(|s| line_count(s) <= MAX_LINES) {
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
            marks: Vec::new(),
        }
    }

    pub fn mark(&self, line: usize) -> Mark {
        self.marks.get(line).copied().unwrap_or(Mark::Unknown)
    }

    fn set_marks(&mut self, chunks: &[Chunk], side: Origin) {
        self.marks = chunks
            .iter()
            .flat_map(|chunk| {
                let lines = if side == Origin::Ours {
                    &chunk.ours
                } else {
                    &chunk.theirs
                };
                let mark = match chunk.origin {
                    Origin::Unchanged | Origin::Both => Mark::Same,
                    Origin::Conflict => Mark::Unknown,
                    origin if origin == side => Mark::New,
                    Origin::Ours | Origin::Theirs => Mark::Old,
                };
                std::iter::repeat_n(mark, lines.len())
            })
            .collect();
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
    /// Why a file that is there on both sides has no blocks.
    pub(super) trouble: Option<Trouble>,
    /// The text shown of a file without blocks.
    pub(super) listing: Option<Listing>,
    pub(super) blocks: Vec<Block>,
    pub(super) sources: [Source; 2],
    /// Where every draft of this file starts.
    pub(super) draft: Draft,
    /// How the work tree file ends its lines.
    pub(super) line_end: &'static str,
}

impl Prepared {
    pub fn new(document: ConflictDocument, path: &Path) -> Self {
        let segments = document
            .worktree
            .as_deref()
            .filter(|text| line_count(text) <= MAX_LINES)
            .and_then(|text| {
                conflict::parse_with_sources(
                    text,
                    document.marker_width,
                    document.sources.each_ref().map(Option::as_deref),
                )
            });
        let unclear_markers = segments.is_none()
            && document.worktree.as_deref().is_some_and(|text| {
                line_count(text) <= MAX_LINES && conflict::has_markers(text, document.marker_width)
            });
        let crlf = document
            .worktree
            .as_deref()
            .and_then(|text| text.split_inclusive('\n').next())
            .is_some_and(|line| line.ends_with("\r\n"));
        let mut blocks: Vec<Block> = Vec::new();
        let mut gaps = Vec::new();
        for (segment, entry) in segments.iter().flatten().enumerate() {
            match entry {
                Segment::Common(text) => {
                    gaps.push(Arc::new(Text::new(text.clone())));
                }
                Segment::Conflict(block) => {
                    // Between two blocks, or at an end of the file.
                    if gaps.len() == blocks.len() {
                        gaps.push(Arc::default());
                    }
                    blocks.push(Block {
                        segment,
                        base: block.base.clone().map(Text::new),
                    });
                }
            }
        }
        if gaps.len() == blocks.len() {
            gaps.push(Arc::default());
        }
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
        let mut file = Self {
            original: Arc::new(document),
            segments,
            trouble: None,
            listing: None,
            blocks,
            sources,
            draft: Draft::default(),
            line_end: if crlf { "\r\n" } else { "\n" },
        };
        if !file.blocks.is_empty() {
            file.compare_with_base();
            let comparison = Layout::compare(&file.sources, &gaps);
            let context: Vec<_> = gaps
                .iter()
                .flat_map(|gap| &gap.lines)
                .map(String::as_str)
                .collect();
            let _ = comparison.result_spans.set(highlight_lines(path, &context));
            file.draft = Draft::new(gaps, Arc::new(comparison));
        } else {
            if file.original.present[1] && file.original.present[2] {
                file.trouble = Trouble::of(&file.original, unclear_markers);
            }
            file.listing = Listing::of(&file, path);
        }
        file
    }

    /// Finds out which side changed what, and what each block was before.
    /// Only explains the file: Git's merge in the work tree stays as it is.
    fn compare_with_base(&mut self) {
        let Some(base) = self
            .index_text(0)
            .map(Cow::into_owned)
            .filter(|base| line_count(base) <= MAX_LINES)
            .filter(|_| !self.sources.iter().any(|source| source.projected))
        else {
            return;
        };
        let lines: Vec<_> = base.lines().collect();
        let [ours, theirs] = self
            .sources
            .each_ref()
            .map(|source| source.lines.iter().map(String::as_str).collect::<Vec<_>>());
        let chunks = merge3::compare(&lines, &ours, &theirs);
        self.sources[0].set_marks(&chunks, Origin::Ours);
        self.sources[1].set_marks(&chunks, Origin::Theirs);
        let whole: Vec<_> = base.split_inclusive('\n').collect();
        for (n, block) in self.blocks.iter_mut().enumerate() {
            if block.base.is_none() {
                let [ours, theirs] = self.sources.each_ref().map(|s| s.regions[n].clone());
                block.base = merge3::base_of(&chunks, ours, theirs)
                    .and_then(|lines| whole.get(lines))
                    .map(|lines| Text::new(lines.concat()));
            }
        }
    }

    /// A version from the index (base, ours, theirs) with the line ends it
    /// has in the work tree.
    pub(super) fn index_text(&self, stage: usize) -> Option<Cow<'_, str>> {
        let text = self.original.sources[stage].as_deref()?;
        // Git turned the line ends of the whole file on checkout, unless a
        // side has some of its own.
        let converted = self.line_end == "\r\n"
            && !self.original.sources[1..]
                .iter()
                .flatten()
                .any(|side| side.contains("\r\n"));
        Some(if converted {
            text.replace('\n', "\r\n").into()
        } else {
            text.into()
        })
    }

    /// Block `n` as the file has it, markers included.
    pub(super) fn raw(&self, n: usize) -> &str {
        self.block(n).map_or("", conflict::Block::raw)
    }

    pub(super) fn block(&self, n: usize) -> Option<&conflict::Block> {
        match self.segments.as_ref()?.get(self.blocks.get(n)?.segment)? {
            Segment::Conflict(block) => Some(block),
            Segment::Common(_) => None,
        }
    }

    /// `=======` lines the sides of block `n` have of their own.
    pub(super) fn own_separators(&self, n: usize) -> usize {
        let count = |text: &str| conflict::separator_count(text, self.original.marker_width);
        self.block(n)
            .map_or(0, |block| count(&block.ours) + count(&block.theirs))
    }

    /// The choice that makes block `n` read `text`, if one does. At the
    /// `end` of the file its last line may lack its end.
    pub(super) fn choice_of(&self, n: usize, text: &str, end: bool) -> Option<Choice> {
        let block = self.block(n)?;
        [
            Choice::Ours,
            Choice::Theirs,
            Choice::Both,
            Choice::BothTheirsFirst,
        ]
        .into_iter()
        .find(|choice| {
            let whole = block.resolve(*choice);
            whole == text || (end && !text.is_empty() && without_line_end(&whole) == Some(text))
        })
    }

    /// What `choice` puts in block `n`. `None` without a base to use.
    pub(super) fn choice_text(&self, n: usize, choice: Choice, followed: bool) -> Option<String> {
        let mut text = match choice {
            Choice::Base => self.blocks.get(n)?.base.as_ref()?.text.clone(),
            _ => self.block(n)?.resolve(choice),
        };
        if followed {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push_str(self.line_end);
            }
            return Some(text);
        }
        // Markers stand on lines of their own, so a last line without its
        // end got one there. Give it back as the version has it.
        let stage = match choice {
            Choice::Ours | Choice::BothTheirsFirst => 1,
            Choice::Theirs | Choice::Both => 2,
            Choice::Base => 0,
        };
        if let Some(source) = self.original.sources[stage]
            .as_deref()
            .filter(|source| !source.ends_with('\n'))
            && let Some(tail) = text.lines().next_back()
            && !tail.is_empty()
            && source.ends_with(tail)
            && let Some(end) = without_line_end(&text).map(str::len)
        {
            text.truncate(end);
        }
        Some(text)
    }
}

fn without_line_end(text: &str) -> Option<&str> {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
}

/// The stretches where `new` differs from `old`.
pub(super) fn line_hunks(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut input = InternedInput::default();
    input.update_before(old.iter().copied());
    input.update_after(new.iter().copied());
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let range = |r: Range<u32>| r.start as usize..r.end as usize;
    diff.hunks()
        .map(|hunk| (range(hunk.before), range(hunk.after)))
        .collect()
}

fn align_lines<'a>(
    ours: impl Iterator<Item = &'a str>,
    theirs: impl Iterator<Item = &'a str>,
) -> Vec<Pair> {
    let (ours, theirs): (Vec<_>, Vec<_>) = (ours.collect(), theirs.collect());
    let mut pairs = Vec::new();
    let (mut before, mut after) = (0, 0);
    for (left, right) in line_hunks(&ours, &theirs) {
        append(&mut pairs, before..left.start, after..right.start, false);
        before = left.end;
        after = right.end;
        append(&mut pairs, left, right, true);
    }
    append(&mut pairs, before..ours.len(), after..theirs.len(), false);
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

#[derive(Debug, Clone, Copy)]
pub(super) enum ResultLine {
    Gap { gap: usize, line: usize },
    Block { block: usize, line: usize },
}

impl ResultLine {
    pub fn text(self, draft: &Draft) -> &str {
        match self {
            Self::Gap { gap, line } => &draft.gap(gap).lines[line],
            Self::Block { block, line } => draft
                .chosen(block)
                .map_or("", |chosen| &chosen.text.lines[line]),
        }
    }
}

/// Where a result line outside the conflicts comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Author {
    #[default]
    Both,
    /// One side's change.
    Side,
    /// Neither side: written by hand, or by a merge tool.
    Hand,
}

/// What a row of the comparison is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Role {
    /// A line of the files.
    #[default]
    Line,
    /// The actions of a conflict block, above its lines.
    Bar(usize),
    /// Line `line` of what block `block` was in the base, under its bar.
    Base { block: usize, line: usize },
}

/// One line of the comparison: what each side and the result show there.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Row {
    pub sources: Pair,
    pub result: Option<ResultLine>,
    /// Outside the conflicts, a line only one side has.
    pub change: bool,
    pub author: Author,
    /// The conflict block the line belongs to. Not set for its bar and its
    /// base, which are no lines of the files.
    pub block: Option<usize>,
    pub role: Role,
}

impl Row {
    fn of(role: Role) -> Self {
        Self {
            role,
            ..Self::default()
        }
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
    /// Rows of each conflict block; never empty.
    pub blocks: Vec<Range<usize>>,
    /// The row of each block's bar.
    pub bars: Vec<usize>,
    pub differences: Vec<Vec<usize>>,
}

impl Layout {
    pub fn compare(sources: &[Source; 2], gaps: &[Arc<Text>]) -> Self {
        let mut layout = Self::default();
        let mut start = [0, 0];
        for (n, gap) in gaps.iter().enumerate().take(sources[0].regions.len()) {
            let ranges = sources.each_ref().map(|s| s.regions[n].clone());
            let end = ranges.each_ref().map(|r| r.start);
            layout.context(sources, start, end, n, &gap.lines);
            layout.rows.push(Row::of(Role::Bar(n)));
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
        if let Some(gap) = gaps.last() {
            let end = sources.each_ref().map(|s| s.lines.len());
            layout.context(sources, start, end, gaps.len() - 1, &gap.lines);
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
        gap_index: usize,
        lines: &[String],
    ) {
        if lines.is_empty() {
            self.source_rows(sources, start, end, None);
            return;
        }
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
                let texts = [0, 1].map(|side| matches[side].map(|i| &sources[side].lines[i]));
                let holds = [0, 1].map(|side| texts[side] == Some(&lines[line]));
                let author = match holds {
                    [false, false] => Author::Hand,
                    [true, true] => Author::Both,
                    [ours_only, _] => {
                        // The other side's old text is no change.
                        let side = usize::from(!ours_only);
                        match matches[side].map(|i| sources[side].mark(i)) {
                            Some(Mark::New | Mark::Unknown) => Author::Side,
                            _ => Author::Both,
                        }
                    }
                };
                self.rows.push(Row {
                    sources: Pair {
                        ours,
                        theirs,
                        changed: texts[0] != texts[1],
                    },
                    result: Some(ResultLine::Gap {
                        gap: gap_index,
                        line,
                    }),
                    change: ours.is_none() || theirs.is_none(),
                    author,
                    ..Row::default()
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
                ..Row::default()
            });
        }
        differences
    }

    /// The comparison with the results of the blocks in it, and `base(n)`
    /// rows for the base of block `n`.
    pub fn with_results(&self, draft: &Draft, base: impl Fn(usize) -> usize) -> Self {
        let count = |n: usize| draft.chosen(n).map_or(0, |c| c.text.lines.len());
        let mut layout = Self {
            differences: vec![Vec::new(); self.blocks.len()],
            ..Self::default()
        };
        // Result lines a block has beyond its rows follow its last row.
        let flush = |layout: &mut Self, block: Option<usize>, next: usize| {
            if let Some(n) = block {
                layout.rows.extend((next..count(n)).map(|line| Row {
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
                if let Role::Bar(block) = row.role {
                    let lines = 0..base(block);
                    let lines = lines.map(|line| Row::of(Role::Base { block, line }));
                    layout.rows.extend(lines);
                }
                continue;
            };
            let sources = row.sources;
            let belongs = match draft.resolution(n) {
                Some(Resolution::Side(Choice::Ours)) => sources.ours.is_some(),
                Some(Resolution::Side(Choice::Theirs)) => sources.theirs.is_some(),
                _ => true,
            };
            let line = (belongs && next < count(n)).then_some(ResultLine::Block {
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

    /// Numbers the result lines and indexes blocks.
    fn finish(&mut self) {
        let mut number = 0;
        self.numbers = Vec::with_capacity(self.rows.len());
        self.blocks.clear();
        self.bars.clear();
        for (i, row) in self.rows.iter().enumerate() {
            self.numbers.push(number);
            number += usize::from(row.result.is_some());
            if let Role::Bar(_) = row.role {
                self.bars.push(i);
            }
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
        }
        if self.differences.len() < self.blocks.len() {
            self.differences.resize(self.blocks.len(), Vec::new());
        }
    }

    /// All rows of `block`, from its bar.
    pub fn span(&self, block: usize) -> Option<Range<usize>> {
        Some(*self.bars.get(block)?..self.blocks.get(block)?.end)
    }

    /// The block row `row` belongs to.
    #[cfg(test)]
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

#[cfg(test)]
mod tests {
    use super::*;

    fn gaps(texts: [&str; 2]) -> Vec<Arc<Text>> {
        texts.map(|text| Arc::new(Text::new(text.into()))).into()
    }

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
        let gaps = gaps(["start\nadded on right\n", "end\n"]);
        let comparison = Arc::new(Layout::compare(&sources, &gaps));
        let draft = Draft::new(gaps, comparison.clone()).with_edit(0, "b\nextra\n".into());
        let layout = comparison.with_results(&draft, |_| 0);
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
            Some(ResultLine::Gap { line: 1, .. })
        ));
        assert!(row(2).change);
        // The block: the edited result runs one line past its sources.
        assert_eq!(layout.blocks.len(), 1);
        assert_eq!((layout.bars[0], layout.blocks[0].clone()), (3, 4..6));
        assert!(matches!(
            row(5),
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
        assert!(row(6).block.is_none() && !row(6).change);
        assert_eq!(layout.differences[0], [4]);
        assert_eq!(layout.numbers[6], 4);

        // Its base goes between the bar and the lines, and moves the rest.
        let based = comparison.with_results(&draft, |_| 2);
        assert_eq!((based.bars[0], based.blocks[0].clone()), (3, 6..8));
        assert_eq!(based.span(0), Some(3..8));
        assert_eq!(based.rows[5].role, Role::Base { block: 0, line: 1 });
        assert_eq!(based.differences[0], [6]);
        assert_eq!(
            based.numbers[8], layout.numbers[6],
            "no lines of the result"
        );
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
        let layout = Layout::compare(&sources, &gaps(["a\n", "b\n"]));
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
