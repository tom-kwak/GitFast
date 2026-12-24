//! The code a comment on lines is about, shown with it.

use std::path::{Path, PathBuf};

use gf_core::model::{FileDiff, Hunk, LineKind};
use gf_hosting::model::{Anchor, DiffLine};

use crate::features::diff_view::LineKey;
use crate::widgets::format;

/// Of a long range only the end is shown.
const MOST_LINES: usize = 8;
/// A short one gets lines before it, to recognize the place.
const LEAST_LINES: usize = 4;
/// Longer lines are cut: only their start fits anyway.
const LINE_CHARS: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLine {
    pub kind: LineKind,
    /// On the new side, or on the old one of a removed line.
    pub number: u32,
    pub text: String,
    /// The comment is on it; the others only lead up to it.
    pub meant: bool,
}

/// The end of the lines a comment is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    pub lines: Vec<CodeLine>,
    /// Lines of the range above these.
    pub hidden: usize,
}

/// Lines of one hunk of a diff, by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    file: usize,
    hunk: usize,
    first: usize,
    last: usize,
}

impl Spot {
    /// The line the comment hangs on: the last.
    pub fn key(self) -> LineKey {
        (self.file, self.hunk, self.last)
    }

    /// The first line, and the last one of the same hunk.
    pub fn lines(self) -> (LineKey, usize) {
        ((self.file, self.hunk, self.first), self.last)
    }
}

/// Where `anchor` is in `files`; `None` when the diff does not have it (a
/// comment on an unchanged line far from any change).
pub fn locate(files: &[FileDiff], anchor: &Anchor) -> Option<Spot> {
    let is = |path: &Option<PathBuf>, name: &str| {
        path.as_deref().is_some_and(|path| path == Path::new(name))
    };
    let old = |f: &FileDiff| is(&f.old_path, &anchor.old_path);
    let new = |f: &FileDiff| is(&f.new_path, &anchor.new_path);
    let find = |is: &dyn Fn(&FileDiff) -> bool| files.iter().position(is);
    let file = match anchor.line {
        // GitHub names a renamed file by its new path on both sides, and
        // that may be the old path of another file.
        DiffLine::Removed { .. } => find(&|f| old(f) && new(f))
            .or_else(|| find(&new))
            .or_else(|| find(&old)),
        _ => find(&new),
    }?;
    let diff = &files[file];
    diff.hunks.iter().enumerate().find_map(|(hunk, h)| {
        let last = index_of(h, anchor.line)?;
        let first = anchor
            .start
            .and_then(|start| index_of(h, start))
            .filter(|first| *first <= last)
            .unwrap_or(last);
        Some(Spot {
            file,
            hunk,
            first,
            last,
        })
    })
}

/// A server may call an unchanged line an added one: the number on the
/// new side decides.
fn index_of(hunk: &Hunk, wanted: DiffLine) -> Option<usize> {
    hunk.lines.iter().position(|line| match wanted {
        DiffLine::Removed { old } => {
            line.kind == LineKind::Removed && line.old_lineno() == Some(old)
        }
        DiffLine::Added { new } | DiffLine::Context { new, .. } => line.new_lineno() == Some(new),
    })
}

impl Excerpt {
    pub fn of(files: &[FileDiff], spot: Spot) -> Option<Self> {
        let hunk = files.get(spot.file)?.hunks.get(spot.hunk)?;
        let lines = hunk.lines.get(..=spot.last)?.iter().map(|line| {
            let number = line.new_lineno().or(line.old_lineno()).unwrap_or_default();
            (line.kind, number, hunk.content(line))
        });
        Self::ending(lines, spot.first)
    }

    /// From the hunk a server keeps with a comment, which ends with the
    /// line the comment is on. `anchor` tells how many lines it is about.
    pub fn from_hunk(hunk: &str, anchor: Option<&Anchor>) -> Option<Self> {
        let mut rows = hunk.lines();
        // `@@ -12,7 +14,9 @@ fn name()`
        let mut starts = rows.next()?.strip_prefix("@@ -")?.split(" +");
        let mut start = || {
            let digits = starts.next()?.split([',', ' ']).next()?;
            digits.parse::<u32>().ok()
        };
        let (mut old, mut new) = (start()?, start()?);
        let mut lines = Vec::new();
        for row in rows {
            let kind = match row.as_bytes().first() {
                Some(b'+') => LineKind::Added,
                Some(b'-') => LineKind::Removed,
                Some(b'\\') => continue,
                _ => LineKind::Context,
            };
            let number = if kind == LineKind::Removed { old } else { new };
            old += u32::from(kind != LineKind::Added);
            new += u32::from(kind != LineKind::Removed);
            lines.push((kind, number, row.get(1..).unwrap_or_default()));
        }
        let last = lines.len().checked_sub(1)?;
        let first = anchor
            .and_then(|anchor| anchor.start)
            .and_then(|start| {
                lines.iter().position(|(kind, number, _)| match start {
                    DiffLine::Removed { old } => *kind == LineKind::Removed && *number == old,
                    DiffLine::Added { new } | DiffLine::Context { new, .. } => {
                        *kind != LineKind::Removed && *number == new
                    }
                })
            })
            .unwrap_or(last);
        Self::ending(lines.into_iter(), first)
    }

    /// The end of `lines`, of which those from `first` on are meant.
    fn ending<'a>(
        lines: impl ExactSizeIterator<Item = (LineKind, u32, &'a str)>,
        first: usize,
    ) -> Option<Self> {
        let total = lines.len();
        let meant = total.checked_sub(first).filter(|meant| *meant > 0)?;
        let skip = total.saturating_sub(meant.clamp(LEAST_LINES, MOST_LINES));
        let lines = lines
            .enumerate()
            .skip(skip)
            .map(|(i, (kind, number, text))| CodeLine {
                kind,
                number,
                text: format::code_line(text).chars().take(LINE_CHARS).collect(),
                meant: i >= first,
            })
            .collect();
        Some(Self {
            lines,
            hidden: skip.saturating_sub(first),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_git::cli::parse::diff::parse_diff;

    const DIFF: &str = "\
diff --git a/f.rs b/f.rs
index 1111111..2222222 100644
--- a/f.rs
+++ b/f.rs
@@ -10,6 +10,7 @@ fn f()
 a
 b
-c
+C
+D
 e
 f
 g
";

    fn anchor(start: Option<DiffLine>, line: DiffLine) -> Anchor {
        Anchor {
            old_path: "f.rs".into(),
            new_path: "f.rs".into(),
            start,
            line,
        }
    }

    fn shown(excerpt: &Excerpt) -> Vec<(u32, &str, bool)> {
        let lines = excerpt.lines.iter();
        lines
            .map(|line| (line.number, line.text.as_str(), line.meant))
            .collect()
    }

    #[test]
    fn a_line_is_shown_with_what_is_above_it() {
        let files = parse_diff(DIFF.as_bytes()).expect("a diff");
        let one = anchor(None, DiffLine::Added { new: 13 });
        let spot = locate(&files, &one).expect("in the diff");
        assert_eq!(spot.key(), (0, 0, 4));
        let excerpt = Excerpt::of(&files, spot).expect("its lines");
        assert_eq!(
            shown(&excerpt),
            [
                (11, "b", false),
                (12, "c", false),
                (12, "C", false),
                (13, "D", true)
            ]
        );
    }

    #[test]
    fn each_side_has_its_own_numbers() {
        let files = parse_diff(DIFF.as_bytes()).expect("a diff");
        let at = |line| locate(&files, &anchor(None, line)).map(|spot| spot.key().2);
        assert_eq!(at(DiffLine::Removed { old: 12 }), Some(2));
        assert_eq!(at(DiffLine::Added { new: 12 }), Some(3));
        // GitHub calls an unchanged line added.
        assert_eq!(at(DiffLine::Added { new: 14 }), Some(5));
        assert_eq!(at(DiffLine::Context { old: 13, new: 14 }), Some(5));
        assert_eq!(at(DiffLine::Added { new: 90 }), None);
    }

    #[test]
    fn a_removed_line_of_a_renamed_file_is_found_by_its_new_name() {
        // The new name is what another file was called before.
        let renamed = |from: &str, to: &str| {
            format!(
                "diff --git a/{from} b/{to}\nsimilarity index 80%\nrename from {from}\n\
                 rename to {to}\nindex 1111111..2222222 100644\n--- a/{from}\n+++ b/{to}\n\
                 @@ -1,2 +1,1 @@\n a\n-b\n"
            )
        };
        let diff = renamed("b.rs", "c.rs") + &renamed("a.rs", "b.rs");
        let files = parse_diff(diff.as_bytes()).expect("a diff");
        let at = |old: &str, new: &str| {
            let anchor = Anchor {
                old_path: old.into(),
                new_path: new.into(),
                start: None,
                line: DiffLine::Removed { old: 2 },
            };
            locate(&files, &anchor).map(|spot| spot.key().0)
        };
        assert_eq!(at("b.rs", "b.rs"), Some(1), "GitHub");
        assert_eq!(at("a.rs", "b.rs"), Some(1), "GitLab");
        assert_eq!(at("b.rs", "c.rs"), Some(0));
        assert_eq!(at("x.rs", "x.rs"), None);
    }

    #[test]
    fn a_server_s_hunk_shows_the_same_as_the_diff() {
        let files = parse_diff(DIFF.as_bytes()).expect("a diff");
        let range = anchor(
            Some(DiffLine::Removed { old: 12 }),
            DiffLine::Added { new: 13 },
        );
        let spot = locate(&files, &range).expect("in the diff");
        let hunk = "@@ -10,6 +10,7 @@ fn f()\n a\n b\n-c\n+C\n+D";
        assert_eq!(
            Excerpt::from_hunk(hunk, Some(&range)),
            Excerpt::of(&files, spot)
        );
        assert_eq!(Excerpt::from_hunk("no hunk", None), None);
        assert_eq!(Excerpt::from_hunk("@@ -1 +1 @@", None), None);
    }

    #[test]
    fn a_long_range_shows_its_end() {
        let lines: String = (1..=20).map(|n| format!("+{n}\n")).collect();
        let hunk = format!("@@ -0,0 +1,20 @@\n{lines}");
        let range = anchor(
            Some(DiffLine::Added { new: 3 }),
            DiffLine::Added { new: 20 },
        );
        let excerpt = Excerpt::from_hunk(&hunk, Some(&range)).expect("lines");
        assert_eq!(excerpt.lines.len(), MOST_LINES);
        assert_eq!(excerpt.hidden, 10);
        assert!(excerpt.lines.iter().all(|line| line.meant));
    }
}
