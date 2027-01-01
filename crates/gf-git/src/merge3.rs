//! Three-way comparison of a file's versions: which side changed which
//! lines since the base.
//!
//! This is presentation data for the conflict resolver (where a change
//! came from, what a block looked like before). It never decides what is
//! saved: that is Git's own merge in the work tree plus the user's choices.
//! Pure, and linear in the lines once the two diffs are done.

use std::ops::Range;

use gix_imara_diff::{Algorithm, Diff, InternedInput};

/// Who changed a stretch of lines since the base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Unchanged,
    Ours,
    Theirs,
    /// The same change on both sides.
    Both,
    /// Different changes to the same lines.
    Conflict,
}

/// Line ranges of one stretch in each version. Consecutive chunks tile all
/// three versions completely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub origin: Origin,
    pub base: Range<usize>,
    pub ours: Range<usize>,
    pub theirs: Range<usize>,
}

/// Changed line ranges, base to side.
pub fn hunks(base: &[&str], side: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let mut input = InternedInput::default();
    input.update_before(base.iter().copied());
    input.update_after(side.iter().copied());
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let range = |r: Range<u32>| r.start as usize..r.end as usize;
    diff.hunks()
        .map(|hunk| (range(hunk.before), range(hunk.after)))
        .collect()
}

/// Splits the three versions into chunks. Changes that overlap or touch in
/// the base form one chunk, as in Git's merge.
pub fn compare(base: &[&str], ours: &[&str], theirs: &[&str]) -> Vec<Chunk> {
    let sides = [hunks(base, ours), hunks(base, theirs)];
    let mut next = [0, 0];
    // End of the last chunk in base, ours and theirs.
    let (mut base_at, mut side_at) = (0, [0, 0]);
    let mut chunks = Vec::new();
    loop {
        let starts = [0, 1].map(|i| sides[i].get(next[i]).map(|(b, _)| b.start));
        let start = starts.into_iter().flatten().min().unwrap_or(base.len());
        // Up to here nothing changed: every version moves by the same count.
        let same = start - base_at;
        if same > 0 {
            chunks.push(Chunk {
                origin: Origin::Unchanged,
                base: base_at..start,
                ours: side_at[0]..side_at[0] + same,
                theirs: side_at[1]..side_at[1] + same,
            });
            side_at = side_at.map(|at| at + same);
        }
        if starts == [None, None] {
            return chunks;
        }
        let mut end = start;
        // Lines each side has more (or fewer) than the base in this chunk.
        let (mut added, mut removed) = ([0, 0], [0, 0]);
        let mut touched = [false, false];
        loop {
            let before = next;
            for i in 0..2 {
                while let Some((b, s)) = sides[i].get(next[i]).filter(|(b, _)| b.start <= end) {
                    end = end.max(b.end);
                    added[i] += s.len();
                    removed[i] += b.len();
                    touched[i] = true;
                    next[i] += 1;
                }
            }
            if next == before {
                break;
            }
        }
        let [a, b] = [0, 1].map(|i| {
            let len = end - start + added[i] - removed[i];
            side_at[i]..side_at[i] + len
        });
        side_at = [a.end, b.end];
        let origin = match touched {
            [true, false] => Origin::Ours,
            [false, true] => Origin::Theirs,
            _ if ours[a.clone()] == theirs[b.clone()] => Origin::Both,
            _ => Origin::Conflict,
        };
        chunks.push(Chunk {
            origin,
            base: start..end,
            ours: a,
            theirs: b,
        });
        base_at = end;
    }
}

/// The base lines behind a conflict block that covers these ours and theirs
/// lines: all of each change either range touches, and just the covered
/// lines of an unchanged stretch. `None` when the ranges and chunks do not
/// line up (the block was edited, or belongs to other versions).
pub fn base_of(chunks: &[Chunk], ours: Range<usize>, theirs: Range<usize>) -> Option<Range<usize>> {
    let block = [ours, theirs];
    let lines = |chunk: &Chunk, side: usize| match side {
        0 => chunk.ours.clone(),
        _ => chunk.theirs.clone(),
    };
    if block.iter().all(Range::is_empty) {
        return base_of_nothing(chunks, block[0].start, block[1].start);
    }
    // The base lines and the chunks each side's range spans.
    let mut span: Option<(Range<usize>, usize, usize)> = None;
    for (side, range) in block.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
        let touches = |chunk: &Chunk| {
            let own = lines(chunk, side);
            own.start < range.end && range.start < own.end
        };
        let first = chunks.iter().position(touches)?;
        let last = chunks.iter().rposition(touches)?;
        let at = |chunk: &Chunk, line: usize| chunk.base.start + line - lines(chunk, side).start;
        let start = match &chunks[first] {
            c if c.origin == Origin::Unchanged => at(c, range.start.max(lines(c, side).start)),
            c => c.base.start,
        };
        let end = match &chunks[last] {
            c if c.origin == Origin::Unchanged => at(c, range.end.min(lines(c, side).end)),
            c => c.base.end,
        };
        span = Some(match span {
            None => (start..end, first, last),
            Some((base, a, b)) => (
                base.start.min(start)..base.end.max(end),
                a.min(first),
                b.max(last),
            ),
        });
    }
    let (base, first, last) = span?;
    // Each side must hold everything between the outer chunks, and lie
    // within them.
    let fits = (0..2).all(|side| {
        let range = &block[side];
        let inner = chunks.get(first + 1..last).unwrap_or_default();
        lines(&chunks[first], side).start <= range.start
            && range.end <= lines(&chunks[last], side).end
            && inner
                .iter()
                .map(|c| lines(c, side))
                .all(|own| own.is_empty() || (range.start <= own.start && own.end <= range.end))
    });
    fits.then_some(base)
}

/// [`base_of`] for a block without lines on either side: what both removed
/// there, or the empty place between two lines.
fn base_of_nothing(chunks: &[Chunk], ours: usize, theirs: usize) -> Option<Range<usize>> {
    if chunks.is_empty() {
        return (ours == 0 && theirs == 0).then_some(0..0);
    }
    let removed = chunks.iter().find(|c| {
        c.origin != Origin::Unchanged && c.ours == (ours..ours) && c.theirs == (theirs..theirs)
    });
    if let Some(chunk) = removed {
        return Some(chunk.base.clone());
    }
    chunks
        .iter()
        .filter(|c| c.origin == Origin::Unchanged)
        .find_map(|c| {
            let offset = ours.checked_sub(c.ours.start)?;
            let place = c.base.start + offset;
            (offset <= c.ours.len() && theirs.checked_sub(c.theirs.start) == Some(offset))
                .then_some(place..place)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Origin::{Both, Conflict, Ours, Theirs, Unchanged};

    fn chunks(base: &str, ours: &str, theirs: &str) -> Vec<Chunk> {
        let [base, ours, theirs] =
            [base, ours, theirs].map(|s| s.split_whitespace().collect::<Vec<_>>());
        compare(&base, &ours, &theirs)
    }

    fn origins(base: &str, ours: &str, theirs: &str) -> Vec<Origin> {
        chunks(base, ours, theirs)
            .iter()
            .map(|c| c.origin)
            .collect()
    }

    #[test]
    fn one_sided_changes_name_their_side() {
        assert_eq!(
            origins("a b c", "a x b c", "a b c"),
            [Unchanged, Ours, Unchanged]
        );
        assert_eq!(
            chunks("a b c", "a b c", "a c"),
            [
                Chunk {
                    origin: Unchanged,
                    base: 0..1,
                    ours: 0..1,
                    theirs: 0..1
                },
                Chunk {
                    origin: Theirs,
                    base: 1..2,
                    ours: 1..2,
                    theirs: 1..1
                },
                Chunk {
                    origin: Unchanged,
                    base: 2..3,
                    ours: 2..3,
                    theirs: 1..2
                },
            ]
        );
        assert_eq!(
            origins("a b c d e", "a X c d e", "a b c Y e"),
            [Unchanged, Ours, Unchanged, Theirs, Unchanged]
        );
    }

    #[test]
    fn changes_to_the_same_lines_agree_or_conflict() {
        assert_eq!(
            origins("a b c", "a X c", "a X c"),
            [Unchanged, Both, Unchanged]
        );
        assert_eq!(origins("a b c", "a c", "a c"), [Unchanged, Both, Unchanged]);
        assert_eq!(
            origins("a b c", "a X c", "a Y c"),
            [Unchanged, Conflict, Unchanged]
        );
        // Neighbouring lines: Git does not merge these on its own either.
        assert_eq!(
            origins("a b c d", "a X c d", "a b Y d"),
            [Unchanged, Conflict, Unchanged]
        );
    }

    #[test]
    fn empty_versions_are_whole_changes() {
        assert_eq!(chunks("", "", ""), []);
        assert_eq!(origins("", "a", "b"), [Conflict]);
        assert_eq!(origins("", "a", ""), [Ours]);
        assert_eq!(origins("a b", "", "a b"), [Ours]);
        assert_eq!(origins("a b", "", ""), [Both]);
        assert_eq!(origins("a", "a", "a"), [Unchanged]);
    }

    /// Versions of up to six lines out of three, from a fixed sequence.
    #[test]
    fn chunks_tile_every_version_and_mean_what_they_say() {
        let mut seed = 7_u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % below
        };
        for _ in 0..3000 {
            let [base, ours, theirs] = [(); 3].map(|()| {
                (0..random(7))
                    .map(|_| ["a", "b", "c"][random(3) as usize])
                    .collect::<Vec<_>>()
            });
            let found = compare(&base, &ours, &theirs);
            let mut at = [0; 3];
            for c in &found {
                assert_eq!(at, [c.base.start, c.ours.start, c.theirs.start]);
                at = [c.base.end, c.ours.end, c.theirs.end];
                let (b, o, t) = (
                    &base[c.base.clone()],
                    &ours[c.ours.clone()],
                    &theirs[c.theirs.clone()],
                );
                let holds = match c.origin {
                    Unchanged => b == o && b == t && !b.is_empty(),
                    Ours => b == t && b != o,
                    Theirs => b == o && b != t,
                    Both => o == t && b != o,
                    Conflict => o != t,
                };
                assert!(holds, "{base:?} {ours:?} {theirs:?}: {c:?}");
                assert_eq!(
                    base_of(&found, c.ours.clone(), c.theirs.clone()),
                    Some(c.base.clone()),
                    "{base:?} {ours:?} {theirs:?}: {c:?}"
                );
            }
            assert_eq!(at, [base.len(), ours.len(), theirs.len()]);
        }
    }

    #[test]
    fn a_block_finds_the_lines_it_came_from() {
        let modified = chunks("a b c", "a X c", "a Y Z c");
        assert_eq!(base_of(&modified, 1..2, 1..3), Some(1..2));
        // Part of a change stands for all of it: Git moves lines both sides
        // share out of the block.
        assert_eq!(base_of(&modified, 1..2, 2..3), Some(1..2));
        // Lines of the context around it are counted exactly.
        assert_eq!(base_of(&modified, 0..2, 0..3), Some(0..2));

        let deleted = chunks("a b c d", "a d", "a b X d");
        assert_eq!(base_of(&deleted, 1..1, 1..3), Some(1..3));

        let inserted = chunks("a b", "a X b", "a Y b");
        assert_eq!(base_of(&inserted, 1..2, 1..2), Some(1..1));
    }

    #[test]
    fn a_block_that_does_not_line_up_has_no_base() {
        let far = chunks("a b c d e", "a X c d e", "a b c Y e");
        assert_eq!(base_of(&far, 1..2, 3..4), None);
        // Past the end, or empty at another place.
        assert_eq!(base_of(&far, 7..9, 7..9), None);
        let deleted = chunks("a b c d", "a d", "a b X d");
        assert_eq!(base_of(&deleted, 2..2, 1..3), None);
        // Between two unchanged lines there is nothing to show.
        assert_eq!(
            base_of(&chunks("a b", "a b", "a b"), 1..1, 1..1),
            Some(1..1)
        );
    }
}
