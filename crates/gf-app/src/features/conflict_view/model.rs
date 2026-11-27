//! The worktree draft and the aligned rows of each conflicted region.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use gf_git::ConflictDocument;
use gf_git::conflict::{self, Choice, Segment};
use gix_imara_diff::{Algorithm, Diff, InternedInput};

use crate::highlight::{self, Spans};
use crate::widgets::{format::code_line, virtual_list::columns};

const MAX_LINES: usize = 30_000;

#[derive(Debug)]
pub(super) struct Block {
    pub segment: usize,
    pub line: usize,
    pub base: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Pair {
    pub ours: Option<usize>,
    pub theirs: Option<usize>,
    pub changed: bool,
}

#[derive(Debug, Default)]
pub(super) struct Source {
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
            lines: lines.into_iter().map(str::to_owned).collect(),
            spans,
            regions,
            projected: !from_index,
        }
    }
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
    pub(super) width: usize,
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
        let base = document.sources[0]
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
        let width = sources
            .iter()
            .flat_map(|s| &s.lines)
            .chain(common.iter().flatten())
            .map(|s| columns(&code_line(s)))
            .max()
            .unwrap_or(0);
        let comparison = Arc::new(Layout::compare(&sources));
        Self {
            original: Arc::new(document),
            segments,
            blocks,
            common,
            sources,
            comparison,
            width,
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

#[derive(Debug)]
pub(super) enum Row {
    Source(Pair),
    Common { segment: usize, line: usize },
    Result { block: usize, line: usize },
    Heading(usize),
    Actions(usize),
}

#[derive(Debug, Default)]
pub(super) struct Layout {
    pub(super) rows: Vec<Row>,
    pub result_spans: std::sync::OnceLock<Vec<Spans>>,
    pub numbers: Vec<usize>,
    pub headings: Vec<usize>,
    pub differences: Vec<Vec<usize>>,
}

impl Layout {
    fn compare(sources: &[Source; 2]) -> Self {
        let mut layout = Self::default();
        let mut start = [0, 0];
        for n in 0..sources[0].regions.len() {
            let ranges = sources.each_ref().map(|s| s.regions[n].clone());
            layout.source_rows(sources, start, ranges.each_ref().map(|r| r.start));
            layout.headings.push(layout.rows.len());
            layout.rows.push(Row::Heading(n));
            let differences = layout.source_rows(
                sources,
                ranges.each_ref().map(|r| r.start),
                ranges.each_ref().map(|r| r.end),
            );
            layout.differences.push(differences);
            layout.rows.push(Row::Actions(n));
            start = ranges.map(|r| r.end);
        }
        layout.source_rows(sources, start, sources.each_ref().map(|s| s.lines.len()));
        layout
    }

    fn source_rows(
        &mut self,
        sources: &[Source; 2],
        start: [usize; 2],
        end: [usize; 2],
    ) -> Vec<usize> {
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
            self.rows.push(Row::Source(pair));
        }
        differences
    }

    pub fn result(file: &Prepared, result: &[Arc<Vec<String>>]) -> Self {
        let mut layout = Self::default();
        let mut block = 0;
        for (segment, entry) in file.segments.iter().flatten().enumerate() {
            match entry {
                Segment::Common(_) => layout.rows.extend(
                    (0..file.common[segment].len()).map(|line| Row::Common { segment, line }),
                ),
                Segment::Conflict(_) => {
                    layout.headings.push(layout.rows.len());
                    layout.rows.push(Row::Heading(block));
                    layout
                        .rows
                        .extend((0..result[block].len()).map(|line| Row::Result { block, line }));
                    layout.rows.push(Row::Actions(block));
                    block += 1;
                }
            }
        }
        let mut number = 0;
        layout.numbers = layout
            .rows
            .iter()
            .map(|row| {
                let n = number;
                number += usize::from(matches!(row, Row::Result { .. } | Row::Common { .. }));
                n
            })
            .collect();
        layout
    }
}

pub(super) fn candidate(file: &Prepared, resolutions: &[Option<Resolution>]) -> Option<String> {
    let mut text = String::new();
    let mut next = resolutions.iter().enumerate();
    for segment in file.segments.as_ref()? {
        match segment {
            Segment::Common(common) => text.push_str(common),
            Segment::Conflict(_) => {
                let (n, choice) = next.next()?;
                text.push_str(&file.resolved_text(n, choice.as_ref()?)?);
            }
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_preserves_source_only_context_and_anchors_each_choice() {
        let segments = conflict::parse_with_width(
            "start\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> topic\nend\n",
            7,
        )
        .expect("conflict");
        let sources = [
            Source::new(
                Path::new("x.txt"),
                &segments,
                Some("removed elsewhere\nstart\na\nend\n"),
                false,
            ),
            Source::new(Path::new("x.txt"), &segments, Some("start\nb\nend\n"), true),
        ];
        let layout = Layout::compare(&sources);
        assert!(matches!(
            layout.rows[0],
            Row::Source(Pair {
                ours: Some(0),
                theirs: None,
                ..
            })
        ));
        assert!(matches!(layout.rows[2], Row::Heading(0)));
        assert!(matches!(
            layout.rows[3],
            Row::Source(Pair {
                ours: Some(2),
                theirs: Some(1),
                ..
            })
        ));
        assert!(matches!(layout.rows[4], Row::Actions(0)));
        assert_eq!(layout.differences[0], [3]);
    }
}
