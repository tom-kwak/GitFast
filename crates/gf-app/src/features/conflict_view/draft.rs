//! The result being put together: the text between the conflicts and what
//! each conflict becomes.
//!
//! There is one model for every way to change the result (a choice, a block
//! or the whole file edited by hand, a side's whole file), so conflicts stay
//! conflicts whatever was done before. It starts from the work tree file,
//! never from a merge of our own: what rerere, a merge driver or the user
//! already put there must survive. `gf_git::merge3` only explains lines.

use std::ops::Range;
use std::sync::Arc;

use gf_git::Side;
use gf_git::conflict::{self, Choice};

use super::model::{Layout, Prepared, display_width, line_hunks};

/// Some lines of the result, as written to the file and as drawn.
#[derive(Debug, Default)]
pub(super) struct Text {
    pub text: String,
    pub lines: Vec<String>,
    pub width: usize,
}

impl Text {
    pub fn new(text: String) -> Self {
        let lines: Vec<_> = text.lines().map(str::to_owned).collect();
        Self {
            width: display_width(lines.iter().map(String::as_str)),
            lines,
            text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Resolution {
    Side(Choice),
    Edited,
}

/// What a conflict became.
#[derive(Debug)]
pub(super) struct Chosen {
    pub resolution: Resolution,
    pub text: Text,
}

/// Cheap to clone: the undo history is a stack of these.
#[derive(Debug, Clone, Default)]
pub(super) struct Draft {
    /// The text before each block, and after the last one. Kept even when
    /// empty: a side taken whole can have lines there.
    gaps: Arc<Vec<Arc<Text>>>,
    blocks: Vec<Option<Arc<Chosen>>>,
    /// The sides lined up with `gaps`; block results are added per choice.
    pub comparison: Arc<Layout>,
    /// The draft is exactly this side's file. Saving takes that side with
    /// Git, so it comes out as checking it out would.
    pub take: Option<Side>,
}

impl Draft {
    /// The work tree file, with every conflict open.
    pub fn new(gaps: Vec<Arc<Text>>, comparison: Arc<Layout>) -> Self {
        Self {
            blocks: vec![None; gaps.len().saturating_sub(1)],
            gaps: Arc::new(gaps),
            comparison,
            take: None,
        }
    }

    /// Number of conflicts, open or not.
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn unresolved(&self) -> usize {
        self.blocks.iter().filter(|b| b.is_none()).count()
    }

    pub fn is_open(&self, block: usize) -> bool {
        self.blocks.get(block).is_some_and(Option::is_none)
    }

    pub fn chosen(&self, block: usize) -> Option<&Chosen> {
        self.blocks.get(block)?.as_deref()
    }

    pub fn resolution(&self, block: usize) -> Option<&Resolution> {
        self.chosen(block).map(|chosen| &chosen.resolution)
    }

    pub fn gap(&self, gap: usize) -> &Text {
        &self.gaps[gap]
    }

    /// Widest line, in columns.
    pub fn width(&self) -> usize {
        let blocks = self.blocks.iter().flatten().map(|chosen| chosen.text.width);
        let gaps = self.gaps.iter().map(|gap| gap.width);
        blocks.chain(gaps).max().unwrap_or(0)
    }

    /// The text around the conflicts is not the work tree's any more.
    pub fn gaps_edited(&self, file: &Prepared) -> bool {
        !Arc::ptr_eq(&self.gaps, &file.draft.gaps)
    }

    pub fn is_touched(&self, file: &Prepared) -> bool {
        self.take.is_some() || self.gaps_edited(file) || self.blocks.iter().any(Option::is_some)
    }

    /// Nothing distinguishes the two for the user.
    pub fn same(&self, other: &Self) -> bool {
        self.take == other.take
            && self.blocks.len() == other.blocks.len()
            && (0..self.len()).all(|n| self.same_choice(other, n))
            && (Arc::ptr_eq(&self.gaps, &other.gaps)
                || self
                    .gaps
                    .iter()
                    .zip(other.gaps.iter())
                    .all(|(a, b)| Arc::ptr_eq(a, b) || a.text == b.text))
    }

    /// Whether `block` reads and is labelled the same in both.
    pub fn same_choice(&self, other: &Self, block: usize) -> bool {
        match (self.chosen(block), other.chosen(block)) {
            (Some(a), Some(b)) => a.resolution == b.resolution && a.text.text == b.text.text,
            (None, None) => true,
            _ => false,
        }
    }

    /// Whether the result goes on after `block`.
    pub fn followed(&self, block: usize) -> bool {
        block + 1 < self.blocks.len() || self.gaps.last().is_some_and(|gap| !gap.text.is_empty())
    }

    pub fn with_choice(&self, file: &Prepared, block: usize, choice: Choice) -> Option<Self> {
        let text = file.choice_text(block, choice, self.followed(block))?;
        Some(self.with_block(block, Some((Resolution::Side(choice), text))))
    }

    pub fn with_edit(&self, block: usize, text: String) -> Self {
        self.with_block(block, Some((Resolution::Edited, text)))
    }

    /// `block` open again.
    pub fn reopened(&self, block: usize) -> Self {
        self.with_block(block, None)
    }

    fn with_block(&self, block: usize, chosen: Option<(Resolution, String)>) -> Self {
        let mut draft = self.clone();
        draft.take = None;
        draft.blocks[block] = chosen.map(|(resolution, text)| {
            Arc::new(Chosen {
                resolution,
                text: Text::new(text),
            })
        });
        draft
    }

    /// The file this draft stands for, open conflicts with their markers.
    pub fn text(&self, file: &Prepared) -> String {
        let mut out = String::new();
        let mut push = |text: &str| {
            // A last line without its end can come to stand before others
            // once a conflict behind it is given lines again.
            if !out.is_empty() && !out.ends_with('\n') && !text.is_empty() {
                out.push_str(file.line_end);
            }
            out.push_str(text);
        };
        for (n, gap) in self.gaps.iter().enumerate() {
            push(&gap.text);
            match self.blocks.get(n) {
                Some(Some(chosen)) => push(&chosen.text.text),
                Some(None) => push(file.raw(n)),
                None => {}
            }
        }
        out
    }

    /// The draft as `side`'s whole file. `None` when there is none.
    pub fn with_side(&self, file: &Prepared, side: Side) -> Option<Self> {
        let slot = usize::from(side == Side::Theirs);
        let choice = [Choice::Ours, Choice::Theirs][slot];
        let text = file.index_text(slot + 1)?;
        let source = &file.sources[slot];
        let mut draft = if source.projected {
            // The conflicts cannot be found in the side's own file: line
            // them up like an edit of the whole result.
            let mut all = file.draft.clone();
            for block in 0..all.len() {
                all = all.with_choice(file, block, choice)?;
            }
            all.remapped(file, &text)
        } else {
            let lines: Vec<_> = text.split_inclusive('\n').collect();
            let mut gaps = Vec::with_capacity(self.gaps.len());
            let mut blocks = Vec::with_capacity(self.blocks.len());
            let mut at = 0;
            for region in &source.regions {
                gaps.push(lines[at..region.start].concat());
                blocks.push(Some(Arc::new(Chosen {
                    resolution: Resolution::Side(choice),
                    text: Text::new(lines[region.clone()].concat()),
                })));
                at = region.end;
            }
            gaps.push(lines[at..].concat());
            self.with_parts(file, gaps, blocks)
        };
        draft.take = Some(side);
        Some(draft)
    }

    /// The draft after its whole text ([`Draft::text`]) was edited into
    /// `text`. Conflicts left with their markers stay open. `None` when
    /// other markers are left.
    pub fn with_text(&self, file: &Prepared, text: &str) -> Option<Self> {
        let draft = self.remapped(file, text);
        let width = file.original.marker_width;
        let count = |text: &str| conflict::separator_count(text, width);
        let (mut separators, mut own) = (0, 0);
        for (n, gap) in draft.gaps.iter().enumerate() {
            if conflict::has_markers(&gap.text, width) {
                return None;
            }
            separators += count(&gap.text);
            own += count(&self.gaps[n].text).max(count(&file.draft.gaps[n].text));
            if let Some(chosen) = draft.chosen(n) {
                if conflict::has_markers(&chosen.text.text, width) {
                    return None;
                }
                separators += count(&chosen.text.text);
                own += self.own_separators(file, n);
            }
        }
        (separators <= own).then_some(draft)
    }

    /// `=======` lines block `n` has of its own. An edit with more has a
    /// marker left.
    pub fn own_separators(&self, file: &Prepared, n: usize) -> usize {
        let now = self.chosen(n).map_or(0, |chosen| {
            conflict::separator_count(&chosen.text.text, file.original.marker_width)
        });
        file.own_separators(n).max(now)
    }

    /// Divides `text` among the gaps and blocks by lining its lines up with
    /// the current ones. Every line lands in exactly one of them, in order,
    /// so the result is `text` to the byte wherever the cuts fall.
    fn remapped(&self, file: &Prepared, text: &str) -> Self {
        let new: Vec<_> = text.split_inclusive('\n').collect();
        let bare: Vec<_> = new
            .iter()
            .map(|line| line.lines().next().unwrap_or_default())
            .collect();
        // Gaps and blocks in turn; block `n` spans bounds 2n+1 to 2n+2.
        let mut old: Vec<&str> = Vec::new();
        let mut bounds = vec![0];
        for (n, gap) in self.gaps.iter().enumerate() {
            old.extend(gap.lines.iter().map(String::as_str));
            bounds.push(old.len());
            if n < self.blocks.len() {
                match self.chosen(n) {
                    Some(chosen) => old.extend(chosen.text.lines.iter().map(String::as_str)),
                    None => old.extend(file.raw(n).lines()),
                }
                bounds.push(old.len());
            }
        }
        let intact = self.intact(&old, &bounds, &bare);
        let mut cuts = vec![0; bounds.len()];
        let mut from = 0;
        let ends = intact
            .iter()
            .map(|&(block, at)| (2 * block + 1, at))
            .chain([(bounds.len() - 1, bare.len())]);
        for (to, at) in ends {
            place(&old, &bounds, &bare, &mut cuts, from..to, at);
            if to + 1 < bounds.len() {
                cuts[to + 1] = at + bounds[to + 1] - bounds[to];
            }
            from = to + 1;
        }
        let part = |i: usize| new[cuts[i]..cuts[i + 1]].concat();
        let gaps = (0..self.gaps.len()).map(|n| part(2 * n)).collect();
        let blocks = (0..self.blocks.len())
            .map(|n| {
                if intact.binary_search_by_key(&n, |(block, _)| *block).is_ok() {
                    return None;
                }
                let text = part(2 * n + 1);
                if let Some(Some(old)) = self.blocks.get(n)
                    && old.text.text == text
                {
                    return Some(old.clone());
                }
                let end = cuts[2 * n + 2] == new.len();
                let resolution = file.choice_of(n, &text, end);
                Some(Arc::new(Chosen {
                    resolution: resolution.map_or(Resolution::Edited, Resolution::Side),
                    text: Text::new(text),
                }))
            })
            .collect();
        self.with_parts(file, gaps, blocks)
    }

    /// The open blocks whose marked text is still whole in `new`, and the
    /// line each one starts at. In order.
    fn intact(&self, old: &[&str], bounds: &[usize], new: &[&str]) -> Vec<(usize, usize)> {
        let raw = |n: usize| &old[bounds[2 * n + 1]..bounds[2 * n + 2]];
        let open: Vec<_> = (0..self.len()).filter(|n| self.is_open(*n)).collect();
        let find = |hint: Option<&[usize]>| {
            let (mut found, mut next, mut at) = (Vec::new(), 0, 0);
            while at < new.len() && next < open.len() {
                let fits = |i: &usize| new[at..].starts_with(raw(open[*i]));
                // Every marked text opens with this marker.
                if !new[at].starts_with('<') {
                    at += 1;
                    continue;
                }
                let first = (next..open.len()).find(fits);
                let hinted = hint
                    .and_then(|starts| (next..open.len()).find(|i| starts[*i] == at && fits(i)));
                if let Some(i) = hinted.or(first) {
                    found.push((open[i], at));
                    at += raw(open[i]).len();
                    next = i + 1;
                } else {
                    at += 1;
                }
            }
            found
        };
        let found = find(None);
        if found.is_empty() || found.len() == open.len() {
            return found;
        }
        // Conflicts can read the same, and not all are left: the lines
        // around them tell which.
        let hunks = line_hunks(old, new);
        let starts: Vec<_> = open
            .iter()
            .map(|n| moved(&hunks, bounds[2 * n + 1], true))
            .collect();
        let hinted = find(Some(&starts));
        if hinted.len() == found.len() {
            hinted
        } else {
            found
        }
    }

    /// Reuses what did not change, the alignment with the sides included.
    fn with_parts(
        &self,
        file: &Prepared,
        gaps: Vec<String>,
        blocks: Vec<Option<Arc<Chosen>>>,
    ) -> Self {
        let gaps: Vec<_> = gaps
            .into_iter()
            .enumerate()
            .map(|(n, text)| {
                [&file.draft.gaps[n], &self.gaps[n]]
                    .into_iter()
                    .find(|gap| gap.text == text)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(Text::new(text)))
            })
            .collect();
        let known = [&file.draft, self]
            .into_iter()
            .find(|draft| draft.gaps.iter().zip(&gaps).all(|(a, b)| Arc::ptr_eq(a, b)));
        let (gaps, comparison) = match known {
            Some(draft) => (draft.gaps.clone(), draft.comparison.clone()),
            None => {
                let layout = Layout::compare(&file.sources, &gaps);
                (Arc::new(gaps), Arc::new(layout))
            }
        };
        Self {
            gaps,
            blocks,
            comparison,
            take: None,
        }
    }
}

/// Finds the cuts for the bounds in `range`, whose lines became the ones
/// from the first of these cuts to `end`.
fn place(
    old: &[&str],
    bounds: &[usize],
    new: &[&str],
    cuts: &mut [usize],
    range: Range<usize>,
    end: usize,
) {
    let (start, base) = (cuts[range.start], bounds[range.start]);
    let hunks = line_hunks(&old[base..bounds[range.end]], &new[start..end]);
    for i in range.start + 1..range.end {
        let cut = start + moved(&hunks, bounds[i] - base, i % 2 == 1);
        cuts[i] = cut.clamp(cuts[i - 1], end);
    }
    cuts[range.end] = end;
}

/// Where the place before old line `line` is among the new lines. Lines
/// added right at a block's edge belong to the text around it.
fn moved(hunks: &[(Range<usize>, Range<usize>)], line: usize, block_start: bool) -> usize {
    let before = hunks.partition_point(|(old, _)| old.start <= line);
    let Some((old, new)) = before.checked_sub(1).map(|i| &hunks[i]) else {
        return line;
    };
    if old.is_empty() && old.start == line {
        if block_start { new.end } else { new.start }
    } else if line >= old.end {
        new.end + line - old.end
    } else if line == old.start || block_start {
        (new.start + line - old.start).min(new.end)
    } else {
        // A block was rewritten together with text around it: that text
        // keeps its number of lines, the block has what is between.
        new.end.saturating_sub(old.end - line).max(new.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A file in conflict, read as the app reads it.
    fn prepared(worktree: &str, sources: [Option<&str>; 3]) -> Prepared {
        let repo = gf_test_support::TestRepo::new();
        repo.write("x.txt", "base\n");
        repo.commit_all("base");
        repo.git(&["switch", "-qc", "topic"]);
        repo.write("x.txt", "theirs\n");
        repo.commit_all("theirs");
        repo.git(&["switch", "-q", "-"]);
        repo.write("x.txt", "ours\n");
        repo.commit_all("ours");
        let _ = repo.git_output(&["merge", "topic"]);
        let path = Path::new("x.txt");
        let mut document = tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(async {
                let repo = gf_git::Repository::open(repo.path(), gf_git::GitRunner::default())
                    .await
                    .expect("repo");
                repo.conflict_document(path).await.expect("document")
            });
        document.worktree = Some(worktree.into());
        document.present = sources.map(|s| s.is_some());
        document.sources = sources.map(|s| s.map(str::to_owned));
        Prepared::new(document, path)
    }

    const TWO: &str = "\
top
<<<<<<< HEAD
let a = 1;
let shared = 0;
=======
let a = 2;
>>>>>>> topic
middle
added by topic

<<<<<<< HEAD
=======
kept by topic
>>>>>>> topic
end
";

    fn two() -> Prepared {
        prepared(
            TWO,
            [
                Some("top\nlet a = 0;\nmiddle\nremoved by topic\n\nkept\nend\n"),
                Some("top\nlet a = 1;\nlet shared = 0;\nmiddle\nremoved by topic\n\nend\n"),
                Some("top\nlet a = 2;\nmiddle\nadded by topic\n\nkept by topic\nend\n"),
            ],
        )
    }

    /// Every line of the result is in the comparison once, in order.
    fn assert_layout(draft: &Draft, file: &Prepared) {
        let layout = draft.comparison.with_results(draft, |_| 0);
        let shown: Vec<_> = layout
            .rows
            .iter()
            .filter_map(|row| row.result.map(|line| line.text(draft)))
            .collect();
        let mut resolved = draft.clone();
        for n in (0..draft.len()).filter(|n| draft.is_open(*n)) {
            resolved = resolved.with_edit(n, String::new());
        }
        assert_eq!(shown, resolved.text(file).lines().collect::<Vec<_>>());
        for (side, source) in file.sources.iter().enumerate() {
            let ids: Vec<_> = layout
                .rows
                .iter()
                .filter_map(|row| [row.sources.ours, row.sources.theirs][side])
                .collect();
            assert_eq!(ids, (0..source.lines.len()).collect::<Vec<_>>());
        }
    }

    fn starts(file: &Prepared) -> Vec<Draft> {
        let open = &file.draft;
        let pick = |draft: &Draft, n, choice| draft.with_choice(file, n, choice).expect("choice");
        let mut all = vec![
            open.clone(),
            pick(open, 0, Choice::Theirs),
            pick(open, open.len() - 1, Choice::Both),
            open.with_side(file, Side::Ours).expect("ours"),
            open.with_side(file, Side::Theirs).expect("theirs"),
        ];
        for choice in [Choice::Ours, Choice::BothTheirsFirst] {
            all.push((0..open.len()).fold(open.clone(), |d, n| pick(&d, n, choice)));
        }
        all.push(all[4].with_edit(0, "by hand\nand more\n".into()));
        all
    }

    #[test]
    fn an_edit_of_the_whole_result_comes_out_to_the_byte() {
        let crlf = |text: &str| text.replace('\n', "\r\n");
        let twice = "<<<<<<< HEAD\nv1\n=======\nv2\n>>>>>>> topic\n";
        let files = [
            two(),
            prepared(
                &crlf(TWO),
                [
                    None,
                    Some(&crlf("top\nlet a = 1;\nlet shared = 0;\nmiddle\n\nend\n")),
                    Some(&crlf(
                        "top\nlet a = 2;\nmiddle\nadded by topic\n\nkept by topic\nend\n",
                    )),
                ],
            ),
            // No line end at the end, a conflict at both ends of the file,
            // and conflicts that read the same.
            prepared(
                &format!("{twice}x\n{twice}x\n{twice}"),
                [
                    Some("v0\nx\nv0\nx\nv0"),
                    Some("v1\nx\nv1\nx\nv1"),
                    Some("v2\nx\nv2\nx\nv2"),
                ],
            ),
            // A heading that looks like the marker between the sides.
            prepared(
                "Title\n=======\n<<<<<<< HEAD\nInstall\n=======\nours\n=======\ntheirs\n>>>>>>> topic\n",
                [
                    Some("Title\n=======\nbase\n"),
                    Some("Title\n=======\nInstall\n=======\nours\n"),
                    Some("Title\n=======\ntheirs\n"),
                ],
            ),
        ];
        let mut seed = 11_u32;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % below
        };
        let mut accepted = 0;
        for file in &files {
            for start in starts(file) {
                let text = start.text(file);
                let same = start.with_text(file, &text).expect("unchanged");
                assert!(
                    same.same(&Draft {
                        take: None,
                        ..start.clone()
                    }),
                    "{text:?}"
                );
                for _ in 0..150 {
                    let mut lines: Vec<_> = text.split_inclusive('\n').collect();
                    for _ in 0..=random(3) {
                        let at = random(lines.len() + 1);
                        let to = (at + random(3)).min(lines.len());
                        let new = ["new\n", "x\r\n", "\n", "end\n", "let a = 2;\n"];
                        let count = random(3);
                        lines.splice(at..to, (0..count).map(|_| new[random(new.len())]));
                    }
                    let mut edited = lines.concat();
                    if random(4) == 0 {
                        edited.truncate(edited.trim_end().len());
                    }
                    if let Some(draft) = start.with_text(file, &edited) {
                        accepted += 1;
                        let text = draft.text(file);
                        if draft.unresolved() == 0 {
                            assert_eq!(text, edited);
                        } else {
                            // An open conflict has the line ends of the file.
                            let lines = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
                            assert_eq!(lines(&text), lines(&edited));
                        }
                        assert_layout(&draft, file);
                    }
                }
                let empty = start.with_text(file, "").expect("all deleted");
                assert_eq!((empty.text(file).as_str(), empty.unresolved()), ("", 0));
            }
        }
        assert!(accepted > 2000, "{accepted}");
    }

    #[test]
    fn conflicts_stay_conflicts_after_an_edit_of_the_whole_result() {
        let file = two();
        let text = file.draft.text(&file);
        // Resolved one by hand, left the other, and changed the context.
        let edited = text
            .replace(
                "<<<<<<< HEAD\nlet a = 1;\nlet shared = 0;\n=======\nlet a = 2;\n>>>>>>> topic\n",
                "let a = 3;\n",
            )
            .replace("middle\n", "centre\n");
        let draft = file.draft.with_text(&file, &edited).expect("edit");
        assert_eq!(draft.resolution(0), Some(&Resolution::Edited));
        assert_eq!(draft.chosen(0).expect("chosen").text.text, "let a = 3;\n");
        assert!(draft.is_open(1));
        // Both are still blocks to choose for.
        let chosen = draft
            .with_choice(&file, 0, Choice::Ours)
            .and_then(|d| d.with_choice(&file, 1, Choice::Theirs))
            .expect("choices");
        assert_eq!(
            chosen.text(&file),
            "top\nlet a = 1;\nlet shared = 0;\ncentre\nadded by topic\n\nkept by topic\nend\n"
        );
        // One side of a block left by hand is that side.
        let ours = "let a = 1;\nlet shared = 0;\n";
        let edited = text.replace(
            "<<<<<<< HEAD\nlet a = 1;\nlet shared = 0;\n=======\nlet a = 2;\n>>>>>>> topic\n",
            ours,
        );
        let draft = file.draft.with_text(&file, &edited).expect("edit");
        assert_eq!(draft.resolution(0), Some(&Resolution::Side(Choice::Ours)));
        assert!(!draft.gaps_edited(&file));
    }

    #[test]
    fn a_broken_marker_is_not_taken_for_text() {
        let file = two();
        let text = file.draft.text(&file);
        for broken in ["<<<<<<< HEAD\n", "=======\n", ">>>>>>> topic\n"] {
            assert!(
                file.draft
                    .with_text(&file, &text.replacen(broken, "", 1))
                    .is_none(),
                "{broken:?} missing"
            );
        }
        assert!(
            file.draft
                .with_text(&file, &text.replace("let shared = 0;\n", ""))
                .is_none(),
            "a conflict changed inside its markers"
        );
    }

    #[test]
    fn of_conflicts_that_read_the_same_the_one_left_stays_open() {
        let same = "<<<<<<< HEAD\nv1\n=======\nv2\n>>>>>>> topic\n";
        let file = prepared(
            &format!("one\n{same}two\n{same}three\n"),
            [
                Some("one\nv0\ntwo\nv0\nthree\n"),
                Some("one\nv1\ntwo\nv1\nthree\n"),
                Some("one\nv2\ntwo\nv2\nthree\n"),
            ],
        );
        for (edited, open) in [
            (format!("one\nv2\ntwo\n{same}three\n"), 1),
            (format!("one\n{same}two\nv2\nthree\n"), 0),
        ] {
            let draft = file.draft.with_text(&file, &edited).expect("edit");
            assert!(draft.is_open(open) && !draft.is_open(1 - open), "{edited}");
            assert_eq!(
                draft.resolution(1 - open),
                Some(&Resolution::Side(Choice::Theirs))
            );
        }
    }

    #[test]
    fn a_side_taken_whole_is_its_file_and_its_blocks() {
        let file = two();
        for (side, choice, slot) in [
            (Side::Ours, Choice::Ours, 1),
            (Side::Theirs, Choice::Theirs, 2),
        ] {
            let draft = file.draft.with_side(&file, side).expect("side");
            assert_eq!(
                Some(draft.text(&file).as_str()),
                file.original.sources[slot].as_deref()
            );
            assert_eq!(draft.take, Some(side));
            for n in 0..2 {
                assert_eq!(draft.resolution(n), Some(&Resolution::Side(choice)));
            }
            // The result stands beside the side it is.
            let layout = draft.comparison.with_results(&draft, |_| 0);
            for row in &layout.rows {
                let own = [row.sources.ours, row.sources.theirs][slot - 1];
                assert_eq!(own.is_some(), row.result.is_some());
                if let (Some(own), Some(line)) = (own, row.result) {
                    assert_eq!(file.sources[slot - 1].lines[own], line.text(&draft));
                }
            }
            // Any change makes it a draft like the others.
            let changed = draft.with_edit(0, "mine\n".into());
            assert_eq!(changed.take, None);
            assert_layout(&changed, &file);
        }
    }

    #[test]
    fn a_side_whose_markers_were_edited_is_still_taken_whole() {
        let file = prepared(
            "top\n<<<<<<< HEAD\nchanged here\n=======\nb\n>>>>>>> topic\nend\n",
            [
                Some("top\nend\n"),
                Some("top\na\nend\n"),
                Some("top\nb\nend"),
            ],
        );
        assert!(file.sources[0].projected && !file.sources[1].projected);
        for (side, text) in [(Side::Ours, "top\na\nend\n"), (Side::Theirs, "top\nb\nend")] {
            let draft = file.draft.with_side(&file, side).expect("side");
            assert_eq!((draft.text(&file).as_str(), draft.unresolved()), (text, 0));
        }
    }

    #[test]
    fn a_block_shows_and_takes_the_base_lines_behind_it() {
        let file = two();
        let base = |n: usize| file.blocks[n].base.as_ref().map(|base| base.text.as_str());
        assert_eq!((base(0), base(1)), (Some("let a = 0;\n"), Some("kept\n")));
        let draft = file
            .draft
            .with_choice(&file, 0, Choice::Base)
            .expect("base");
        assert_eq!(draft.chosen(0).expect("chosen").text.text, "let a = 0;\n");

        // The section diff3 wrote wins over what the index says.
        let diff3 = "<<<<<<< HEAD\na\n||||||| old\nown section\n=======\nb\n>>>>>>> topic\n";
        let file = prepared(diff3, [Some("z\n"), Some("a\n"), Some("b\n")]);
        assert_eq!(
            file.blocks[0].base.as_ref().map(|b| b.text.as_str()),
            Some("own section\n")
        );
        // Added on both sides: no base.
        let added = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> topic\n";
        let file = prepared(added, [None, Some("a\n"), Some("b\n")]);
        assert!(file.blocks[0].base.is_none());
        assert!(file.draft.with_choice(&file, 0, Choice::Base).is_none());
        // Line ends as in the work tree, also when the index has others.
        let file = prepared(
            &format!("{added}end\n").replace('\n', "\r\n"),
            [Some("z\nend\n"), Some("a\nend\n"), Some("b\nend\n")],
        );
        let draft = file
            .draft
            .with_choice(&file, 0, Choice::Base)
            .expect("base");
        assert_eq!(draft.text(&file), "z\r\nend\r\n");
        let draft = file.draft.with_side(&file, Side::Ours).expect("side");
        assert_eq!(draft.text(&file), "a\r\nend\r\n");
    }

    #[test]
    fn lines_say_which_side_changed_them() {
        use super::super::model::Mark;
        let file = two();
        let mark = |side: usize, text: &str| {
            let source = &file.sources[side];
            let line = source.lines.iter().position(|l| l == text).expect("line");
            source.mark(line)
        };
        assert_eq!(mark(0, "removed by topic"), Mark::Old);
        assert_eq!(mark(1, "added by topic"), Mark::New);
        assert_eq!(mark(0, "top"), Mark::Same);
    }
}
