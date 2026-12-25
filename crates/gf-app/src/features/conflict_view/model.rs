//! The conflicted file as read: its conflicts, and how the text around them
//! lines up with the two sides.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use gf_git::ConflictDocument;
use gf_git::conflict::{self, Choice, Segment};
use gf_git::merge3::{self, Origin};
use gix_imara_diff::{Algorithm, Diff, InternedInput};

use super::draft::{Kind, Link};
use super::text::{bare, split};
use super::whole::{Listing, Trouble};
use super::words;
use crate::highlight::{self, Spans};
use crate::widgets::{format::code_line, virtual_list::columns};

/// Most lines of a file whose conflicts are shown.
pub(super) const MAX_LINES: usize = 100_000;

/// Most lines of a text that gets syntax colors.
pub(super) const MAX_COLORED: usize = 6000;

pub(super) fn line_count(text: &str) -> usize {
    text.lines().count()
}

#[derive(Debug)]
pub(super) struct Block {
    pub segment: usize,
    /// What both sides changed: the block's own base section, or else the
    /// lines of the index version behind it. Empty when both added lines.
    pub base: Option<String>,
    /// Both changes together, when they are to different words.
    pub merged: Option<String>,
    /// Changed bytes of each line of ours and of theirs.
    changed: OnceLock<[Vec<Vec<Range<usize>>>; 2]>,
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
        if let Some(text) = original.filter(|s| line_count(s) <= MAX_LINES) {
            let source: Vec<_> = text.lines().collect();
            let mut positions: Vec<usize> = Vec::with_capacity(projected.len() + 1);
            let mut from = 0;
            for (old, new) in line_hunks(&source, &projected) {
                positions.extend(from..old.start);
                positions.extend((0..new.len()).map(|i| (old.start + i).min(old.end)));
                from = old.end;
            }
            positions.extend(from..=source.len());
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
    if lines.len() > MAX_COLORED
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
    /// The result every draft of this file starts from: the work tree file
    /// with the base in place of each conflict.
    pub(super) start: Vec<String>,
    pub(super) links: Vec<Link>,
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
                Segment::Common(text) => gaps.push(split(text)),
                Segment::Conflict(block) => {
                    // Between two blocks, or at an end of the file.
                    if gaps.len() == blocks.len() {
                        gaps.push(Vec::new());
                    }
                    blocks.push(Block {
                        segment,
                        base: block.base.clone(),
                        merged: None,
                        changed: OnceLock::new(),
                    });
                }
            }
        }
        if gaps.len() == blocks.len() {
            gaps.push(Vec::new());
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
            start: Vec::new(),
            links: Vec::new(),
            line_end: if crlf { "\r\n" } else { "\n" },
        };
        if !file.blocks.is_empty() {
            file.compare_with_base();
            file.link(gaps);
        } else {
            if file.original.present[1] && file.original.present[2] {
                file.trouble = Trouble::of(&file.original, unclear_markers);
            }
            file.listing = Listing::of(&file, path);
        }
        file
    }

    /// Finds out what each block was before.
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
        let whole: Vec<_> = base.split_inclusive('\n').collect();
        for (n, block) in self.blocks.iter_mut().enumerate() {
            if block.base.is_none() {
                let [ours, theirs] = self.sources.each_ref().map(|s| s.regions[n].clone());
                block.base = merge3::base_of(&chunks, ours, theirs)
                    .and_then(|lines| whole.get(lines))
                    .map(<[_]>::concat);
            }
        }
    }

    /// Lines the text between the conflicts (`gaps`) and the base of each
    /// up with the two sides.
    fn link(&mut self, gaps: Vec<Vec<String>>) {
        let mut at = [0, 0];
        let count = gaps.len();
        for (n, gap) in gaps.into_iter().enumerate() {
            let block = (n + 1 < count).then_some(n);
            let ends = self
                .sources
                .each_ref()
                .map(|source| block.map_or(source.lines.len(), |n| source.regions[n].start));
            let lines: Vec<_> = gap.iter().map(|line| bare(line)).collect();
            let [ours, theirs] = [0, 1].map(|s| {
                let lines = &self.sources[s].lines[at[s]..ends[s]];
                lines.iter().map(String::as_str).collect::<Vec<_>>()
            });
            let shift = |range: Range<usize>, by: usize| range.start + by..range.end + by;
            for chunk in merge3::compare(&lines, &ours, &theirs) {
                // The side that reads otherwise is not the one it is from.
                let kind = match chunk.origin {
                    Origin::Unchanged => continue,
                    Origin::Ours => Kind::Side(1),
                    Origin::Theirs => Kind::Side(0),
                    Origin::Both | Origin::Conflict => Kind::Hand,
                };
                self.links.push(Link {
                    kind,
                    result: shift(chunk.base, self.start.len()),
                    sides: [shift(chunk.ours, at[0]), shift(chunk.theirs, at[1])],
                });
            }
            self.start.extend(gap);
            let Some(n) = block else {
                return;
            };
            let sides = self.sources.each_ref().map(|s| s.regions[n].clone());
            at = sides.each_ref().map(|side| side.end);
            let followed = !matches!(
                self.segments.as_deref(),
                Some([.., Segment::Conflict(_)]) if n + 1 == self.blocks.len()
            );
            let base = self.choice_text(n, Choice::Base, followed);
            let start = self.start.len();
            self.start.extend(split(&base.unwrap_or_default()));
            self.links.push(Link {
                kind: Kind::Conflict(n),
                result: start..self.start.len(),
                sides,
            });
            self.blocks[n].merged = self.combined(n, followed);
        }
    }

    /// Both changes of block `n` in one text, if they are to different words.
    fn combined(&self, n: usize, followed: bool) -> Option<String> {
        let block = self.block(n)?;
        let base = self.blocks[n].base.as_ref()?;
        let mut text = words::merged(base, &block.ours, &block.theirs)?;
        let ended = |choice| {
            self.choice_text(n, choice, followed)
                .is_some_and(|text| text.ends_with('\n'))
        };
        if !ended(Choice::Ours)
            && !ended(Choice::Theirs)
            && let Some(end) = without_line_end(&text).map(str::len)
        {
            text.truncate(end);
        }
        Some(text)
    }

    /// The changed bytes of line `line` of block `n` on side `side`: since
    /// the base, or without one from the other side.
    pub(super) fn changed(&self, n: usize, side: usize, line: usize) -> &[Range<usize>] {
        let changed = self.blocks[n].changed.get_or_init(|| {
            let [ours, theirs] = [0, 1].map(|s| {
                let source = &self.sources[s];
                let lines = &source.lines[source.regions[n].clone()];
                lines.iter().map(String::as_str).collect::<Vec<_>>()
            });
            match self.blocks[n]
                .base
                .as_deref()
                .filter(|base| !base.is_empty())
            {
                Some(base) => {
                    let base: Vec<_> = base.lines().collect();
                    [ours, theirs].map(|side| {
                        let [_, changed] = words::differences(&base, &side);
                        changed
                    })
                }
                None => words::differences(&ours, &theirs),
            }
        });
        changed[side].get(line).map_or(&[], Vec::as_slice)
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
            // The base can have some that both sides did away with.
            text.replace("\r\n", "\n").replace('\n', "\r\n").into()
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

    /// What `choice` puts in block `n`. `None` without a base to use.
    pub(super) fn choice_text(&self, n: usize, choice: Choice, followed: bool) -> Option<String> {
        let mut text = match choice {
            Choice::Base => self.blocks.get(n)?.base.clone()?,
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
