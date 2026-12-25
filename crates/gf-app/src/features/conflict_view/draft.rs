//! The result being put together: one text, edited like any other, and the
//! stretches of it that belong to a conflict or differ from a side.
//!
//! It starts from the work tree file, never from a merge of our own: what
//! rerere, a merge driver or the user already put there must survive.
//! `gf_git::merge3` only explains lines.
//!
//! Between two [`Link`]s the result and both sides have the same lines, one
//! for one. Every change keeps that true, which is what keeps the three
//! panes lined up whatever is typed where.

use std::ops::Range;
use std::sync::Arc;

use gf_git::Side;
use gf_git::conflict::Choice;

use super::model::{Prepared, line_hunks};
use super::text::{Action, Cursor, Place, Text, bare, indent_of, split};
use crate::highlight::Spans;

/// What a file can start with to say that it is UTF-8.
const BOM: char = '\u{feff}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Conflict(usize),
    /// The change of one side (0: ours, 1: theirs), merged by Git.
    Side(usize),
    /// Written by hand, or by a merge tool: neither side reads so.
    Hand,
}

/// Lines of the result, and what stands in their place on the two sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Link {
    pub kind: Kind,
    pub result: Range<usize>,
    pub sides: [Range<usize>; 2],
}

/// What was decided for a conflict, per side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Conflict {
    /// The side was taken or left out.
    pub done: [bool; 2],
    pub taken: [bool; 2],
    /// Something was typed in it.
    pub typed: bool,
}

impl Conflict {
    pub fn is_open(self) -> bool {
        self.done != [true; 2]
    }

    /// As Git left it.
    fn is_untouched(self) -> bool {
        self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Marks {
    links: Vec<Link>,
    conflicts: Vec<Conflict>,
    /// The result is exactly this side's file. Saving takes that side with
    /// Git, so it comes out as checking it out would.
    take: Option<Side>,
}

/// Lines from `at` on, before and after.
#[derive(Debug)]
struct Splice {
    at: usize,
    old: Vec<String>,
    new: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Typing {
    Letters { blank: bool },
    Backspace,
    Delete,
    Other,
}

/// One entry of the undo (or redo) history.
#[derive(Debug)]
struct Step {
    splices: Vec<Splice>,
    before: (Arc<Marks>, Cursor),
    after: (Arc<Marks>, Cursor),
    typing: Option<Typing>,
}

/// Where the panes stand along the way through the file: a stretch is as
/// long as the longest of the three makes it.
#[derive(Debug, Default)]
pub(super) struct Axis {
    /// Lines along the way, then in ours, the result and theirs, at the
    /// start and the end of each link.
    stops: Vec<[usize; 4]>,
    pub len: usize,
}

impl Axis {
    fn new(links: &[Link], ends: [usize; 3]) -> Self {
        let mut stops = Vec::with_capacity(links.len() * 2);
        let mut last = [0; 4];
        for link in links {
            let same = link.result.start - last[2];
            let [ours, theirs] = &link.sides;
            stops.push([last[0] + same, ours.start, link.result.start, theirs.start]);
            let longest = ours.len().max(theirs.len()).max(link.result.len());
            last = [
                last[0] + same + longest,
                ours.end,
                link.result.end,
                theirs.end,
            ];
            stops.push(last);
        }
        let rest = (0..3).map(|i| ends[i].saturating_sub(last[i + 1]));
        Self {
            len: last[0] + rest.max().unwrap_or(0),
            stops,
        }
    }

    /// The line of each pane at `at` lines along the way.
    #[allow(clippy::cast_precision_loss)]
    pub fn lines(&self, at: f64) -> [f64; 3] {
        let after = self.stops.partition_point(|stop| stop[0] as f64 <= at);
        let from = after.checked_sub(1).map_or([0; 4], |i| self.stops[i]);
        let gone = at - from[0] as f64;
        let to = self.stops.get(after);
        [1, 2, 3].map(|pane| {
            let slope = to.map_or(1.0, |to| {
                (to[pane] - from[pane]) as f64 / (to[0] - from[0]) as f64
            });
            from[pane] as f64 + gone * slope
        })
    }

    /// Where link `n` starts along the way.
    pub fn start(&self, n: usize) -> usize {
        self.stops.get(2 * n).map_or(0, |stop| stop[0])
    }
}

#[derive(Debug, Default)]
pub(super) struct Draft {
    pub text: Text,
    marks: Arc<Marks>,
    /// The link of each conflict.
    at: Vec<usize>,
    pub axis: Axis,
    side_lines: [usize; 2],
    line_end: &'static str,
    indent: String,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// What the change being made has put in so far.
    pending: Vec<Splice>,
    /// Syntax colors of the lines, moved along with them; empty without any.
    pub spans: Vec<Spans>,
    /// Goes up with every change of the text.
    pub revision: u64,
}

fn slot(side: Side) -> usize {
    usize::from(side == Side::Theirs)
}

impl Draft {
    /// The work tree file, every conflict open and reading like its base.
    pub fn new(file: &Prepared) -> Self {
        let mut draft = Self {
            text: Text::new(file.start.clone()),
            marks: Arc::new(Marks {
                links: file.links.clone(),
                conflicts: vec![Conflict::default(); file.blocks.len()],
                take: None,
            }),
            side_lines: file.sources.each_ref().map(|s| s.lines.len()),
            line_end: file.line_end,
            indent: indent_of(&file.start),
            ..Self::default()
        };
        draft.index();
        draft
    }

    /// Number of conflicts, open or not.
    pub fn len(&self) -> usize {
        self.marks.conflicts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.marks.conflicts.is_empty()
    }

    pub fn unresolved(&self) -> usize {
        self.marks.conflicts.iter().filter(|c| c.is_open()).count()
    }

    pub fn is_open(&self, block: usize) -> bool {
        self.conflict(block).is_some_and(Conflict::is_open)
    }

    pub fn conflict(&self, block: usize) -> Option<Conflict> {
        self.marks.conflicts.get(block).copied()
    }

    pub fn conflicts(&self) -> &[Conflict] {
        &self.marks.conflicts
    }

    pub fn links(&self) -> &[Link] {
        &self.marks.links
    }

    pub fn link(&self, block: usize) -> Option<&Link> {
        self.marks.links.get(*self.at.get(block)?)
    }

    /// Where `block` starts along the way through the file.
    pub fn along(&self, block: usize) -> usize {
        self.at.get(block).map_or(0, |at| self.axis.start(*at))
    }

    pub fn take(&self) -> Option<Side> {
        self.marks.take
    }

    /// Something was changed, and can be taken back.
    pub fn is_touched(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Something in it was typed, and is saved nowhere else.
    pub fn has_typed(&self) -> bool {
        self.marks.take.is_none() && self.undo.iter().any(|step| step.typing.is_some())
    }

    /// The conflict result line `line` is in.
    pub fn conflict_at(&self, line: usize) -> Option<usize> {
        let after = self.at.partition_point(|at| {
            let link = &self.marks.links[*at];
            link.result.start <= line
        });
        let block = after.checked_sub(1)?;
        self.link(block)?.result.contains(&line).then_some(block)
    }

    /// The file this draft stands for, untouched conflicts with their
    /// markers.
    pub fn text(&self, file: &Prepared) -> String {
        let mut out = String::new();
        let mut from = 0;
        for (block, conflict) in self.marks.conflicts.iter().enumerate() {
            if let Some(link) = self.link(block).filter(|_| conflict.is_untouched()) {
                out.extend(self.text.lines[from..link.result.start].iter().cloned());
                out.push_str(file.raw(block));
                from = link.result.end;
            }
        }
        out.extend(self.text.lines[from..].iter().cloned());
        // Invisible, so whoever retyped the first line did not mean it.
        let marked = |text: &str| text.starts_with(BOM);
        if self.has_typed() && file.start.first().is_some_and(|line| marked(line)) && !marked(&out)
        {
            out.insert(0, BOM);
        }
        out
    }

    fn index(&mut self) {
        let links = &self.marks.links;
        self.at = (0..links.len())
            .filter(|at| matches!(links[*at].kind, Kind::Conflict(_)))
            .collect();
        let [ours, theirs] = self.side_lines;
        self.axis = Axis::new(links, [ours, self.text.lines.len(), theirs]);
    }

    fn state(&self) -> (Arc<Marks>, Cursor) {
        (self.marks.clone(), self.text.cursor)
    }

    /// Records what was done since `before` as one step. Whether there was
    /// anything.
    fn commit(&mut self, before: (Arc<Marks>, Cursor), typing: Option<Typing>) -> bool {
        let splices = std::mem::take(&mut self.pending);
        if splices.is_empty() && *before.0 == *self.marks {
            return false;
        }
        self.text.cursor.at = self.text.clamp(self.text.cursor.at);
        self.redo.clear();
        self.index();
        let after = self.state();
        if let (Some(last), [splice]) = (self.undo.last_mut(), &splices[..])
            && continues(last.typing, typing)
            && last.after.1 == before.1
            && let [previous] = &mut last.splices[..]
            && previous.at == splice.at
            && [&previous.new, &splice.old, &splice.new].map(Vec::len) == [1; 3]
        {
            previous.new.clone_from(&splice.new);
            last.after = after;
            last.typing = typing;
            return true;
        }
        self.undo.push(Step {
            splices,
            before,
            after,
            typing,
        });
        true
    }

    /// Goes one step back, or forward again.
    pub fn step(&mut self, redo: bool) -> bool {
        let from = if redo { &mut self.redo } else { &mut self.undo };
        let Some(step) = from.pop() else {
            return false;
        };
        if redo {
            for splice in &step.splices {
                let range = splice.at..splice.at + splice.old.len();
                self.swap(range, &splice.new);
            }
        } else {
            for splice in step.splices.iter().rev() {
                let range = splice.at..splice.at + splice.new.len();
                self.swap(range, &splice.old);
            }
        }
        let (marks, cursor) = if redo { &step.after } else { &step.before };
        self.marks = marks.clone();
        self.text.cursor = *cursor;
        let to = if redo { &mut self.undo } else { &mut self.redo };
        to.push(step);
        self.index();
        true
    }

    /// The lines `range` give way to `lines`; returns them. A line keeps the
    /// colors of the one it replaces until the text is colored again.
    fn swap(&mut self, range: Range<usize>, lines: &[String]) -> Vec<String> {
        self.revision += 1;
        if range.end <= self.spans.len() {
            let kept = range.start + range.len().min(lines.len());
            let plain = lines.len().saturating_sub(range.len());
            let plain = std::iter::repeat_with(|| Spans::from_iter([])).take(plain);
            self.spans.splice(kept..range.end, plain);
        }
        self.text
            .lines
            .splice(range, lines.iter().cloned())
            .collect()
    }

    /// Puts `lines` in place of the lines `range`. Every line but the last
    /// of the file gets a line end. Links are the caller's to move.
    fn splice(&mut self, range: Range<usize>, mut lines: Vec<String>) {
        let last = range.end == self.text.lines.len();
        if !last
            && let Some(line) = lines.last_mut()
            && !line.ends_with('\n')
        {
            line.push_str(self.line_end);
        }
        let before = range.start.checked_sub(1).filter(|_| !lines.is_empty());
        if let Some(before) = before.filter(|at| !self.text.lines[*at].ends_with('\n')) {
            let new = vec![format!("{}{}", self.text.lines[before], self.line_end)];
            let old = self.swap(before..range.start, &new);
            self.pending.push(Splice {
                at: before,
                old,
                new,
            });
        }
        if self.text.lines[range.clone()] == lines[..] {
            return;
        }
        // The cursor stays with its line.
        let cursor = &mut self.text.cursor;
        if cursor.at.line >= range.end {
            cursor.at.line = cursor.at.line + lines.len() - range.len();
        } else if cursor.at.line >= range.start {
            cursor.at.line = cursor.at.line.min(range.start + lines.len());
        }
        cursor.anchor = None;
        let at = range.start;
        let old = self.swap(range, &lines);
        self.pending.push(Splice {
            at,
            old,
            new: lines,
        });
    }

    /// Puts `lines` in `range`, which is in conflict `block` or at its end.
    fn put(&mut self, block: usize, range: Range<usize>, lines: Vec<String>) {
        let Some(at) = self.at.get(block).copied() else {
            return;
        };
        let (removed, added) = (range.len(), lines.len());
        let marks = Arc::make_mut(&mut self.marks);
        marks.take = None;
        grow(&mut marks.links, at, removed, added);
        self.splice(range, lines);
    }

    /// Takes the lines of `side` for `block`: in place of what is there, or
    /// below the other side's once those were taken. `only`: leaves the
    /// other side out.
    pub fn accept(&mut self, file: &Prepared, block: usize, side: Side, only: bool) -> bool {
        let before = self.state();
        self.accept_lines(file, block, side, only);
        self.commit(before, None)
    }

    fn accept_lines(&mut self, file: &Prepared, block: usize, side: Side, only: bool) {
        let side = slot(side);
        let (Some(conflict), Some(link)) = (self.conflict(block), self.link(block)) else {
            return;
        };
        if conflict.done[side] {
            return;
        }
        let nothing_else = link.sides[1 - side].is_empty();
        let mut range = link.result.clone();
        if conflict.taken[1 - side] {
            range.start = range.end;
        }
        let followed = range.end < self.text.lines.len();
        let choice = [Choice::Ours, Choice::Theirs][side];
        let Some(text) = file.choice_text(block, choice, followed) else {
            return;
        };
        self.put(block, range, split(&text));
        let conflict = &mut Arc::make_mut(&mut self.marks).conflicts[block];
        conflict.done[side] = true;
        conflict.taken[side] = true;
        if only || nothing_else {
            conflict.done = [true; 2];
        }
    }

    /// Changes what is decided for `block`, not its lines.
    fn decide(&mut self, block: usize, change: impl FnOnce(&mut Conflict)) -> bool {
        if block >= self.len() {
            return false;
        }
        let before = self.state();
        change(&mut Arc::make_mut(&mut self.marks).conflicts[block]);
        self.commit(before, None)
    }

    /// Leaves the lines of `side` out of `block`.
    pub fn ignore(&mut self, block: usize, side: Side) -> bool {
        self.decide(block, |conflict| conflict.done[slot(side)] = true)
    }

    /// Gives `block`, which has no lines, an empty one to type in: any
    /// place there is belongs to the lines around it.
    pub fn open_line(&mut self, block: usize) -> bool {
        let Some(range) = self.link(block).map(|link| link.result.clone()) else {
            return false;
        };
        if !range.is_empty() {
            return false;
        }
        let before = self.state();
        let line = range.start;
        self.put(block, range, vec![self.line_end.to_owned()]);
        Arc::make_mut(&mut self.marks).conflicts[block].typed = true;
        self.text.steer(&Action::Press {
            at: Place::new(line, 0),
            extend: false,
        });
        self.commit(before, Some(Typing::Other))
    }

    /// `block` is resolved as it reads now.
    pub fn keep(&mut self, block: usize) -> bool {
        self.decide(block, |conflict| conflict.done = [true; 2])
    }

    /// `block` as it was at the start.
    pub fn reopen(&mut self, file: &Prepared, block: usize) -> bool {
        let Some(range) = self.link(block).map(|link| link.result.clone()) else {
            return false;
        };
        let before = self.state();
        let followed = range.end < self.text.lines.len();
        let text = file
            .choice_text(block, Choice::Base, followed)
            .unwrap_or_default();
        self.put(block, range, split(&text));
        Arc::make_mut(&mut self.marks).conflicts[block] = Conflict::default();
        self.commit(before, None)
    }

    /// Whether both changes of `block` can be put together by themselves.
    pub fn can_combine(&self, file: &Prepared, block: usize) -> bool {
        self.conflict(block).is_some_and(Conflict::is_untouched)
            && file.blocks[block].merged.is_some()
    }

    /// Puts both changes together in the untouched conflicts that allow it
    /// (or in `only` that one).
    pub fn combine(&mut self, file: &Prepared, only: Option<usize>) -> bool {
        let before = self.state();
        for block in 0..self.len() {
            if only.is_some_and(|only| only != block) || !self.can_combine(file, block) {
                continue;
            }
            let (Some(text), Some(link)) = (&file.blocks[block].merged, self.link(block)) else {
                continue;
            };
            let range = link.result.clone();
            self.put(block, range, split(text));
            Arc::make_mut(&mut self.marks).conflicts[block] = Conflict {
                done: [true; 2],
                taken: [true; 2],
                typed: false,
            };
        }
        self.commit(before, None)
    }

    /// Everything as it was at the start; undone like any other step.
    pub fn start_over(&mut self, file: &Prepared) -> bool {
        let before = self.state();
        self.replace_all(&file.start);
        let start = Self::new(file);
        self.marks = start.marks;
        self.commit(before, None)
    }

    /// All lines, as one change of those that differ.
    fn replace_all(&mut self, lines: &[String]) {
        let old = &self.text.lines;
        let both =
            |a: &mut dyn Iterator<Item = (&String, &String)>| a.take_while(|(a, b)| a == b).count();
        let head = both(&mut old.iter().zip(lines));
        let tail = both(&mut old[head..].iter().rev().zip(lines[head..].iter().rev()));
        let new = lines[head..lines.len() - tail].to_vec();
        self.splice(head..old.len() - tail, new);
    }

    /// Makes the result `side`'s whole file. `false`: there is none.
    pub fn take_side(&mut self, file: &Prepared, side: Side) -> bool {
        let s = slot(side);
        let Some(text) = file.index_text(s + 1) else {
            return false;
        };
        let lines = split(&text);
        let before = self.state();
        let source = &file.sources[s];
        let mut marks = Marks::clone(&self.marks);
        for link in &mut marks.links {
            link.result = link.sides[s].clone();
        }
        if source.projected {
            // The conflicts cannot be found in the side's own file: what is
            // shown of the side turns into it by hand, so to speak.
            let new: Vec<_> = lines.iter().map(|line| bare(line)).collect();
            let old: Vec<_> = source.lines.iter().map(String::as_str).collect();
            for (cut, put) in line_hunks(&old, &new).into_iter().rev() {
                match owner(&marks, &cut, cut.start) {
                    Some(at) => grow(&mut marks.links, at, cut.len(), put.len()),
                    None => rewrite(&mut marks.links, cut, put.len()),
                }
            }
        }
        let mut taken = [false; 2];
        taken[s] = true;
        marks.conflicts.fill(Conflict {
            done: [true; 2],
            taken,
            typed: false,
        });
        marks.take = Some(side);
        self.replace_all(&lines);
        self.marks = Arc::new(marks);
        self.commit(before, None);
        true
    }

    /// Moves the cursor, selects or edits. Whether the text changed.
    pub fn act(&mut self, action: &Action) -> bool {
        if self.text.steer(action) {
            return false;
        }
        let Some((edit, cursor)) = self.text.edit(action, self.line_end, &self.indent) else {
            return false;
        };
        let before = self.state();
        let (cut, added) = (edit.range.clone(), edit.lines.len());
        let marks = Arc::make_mut(&mut self.marks);
        marks.take = None;
        match owner(marks, &cut, edit.at) {
            Some(at) => {
                grow(&mut marks.links, at, cut.len(), added);
                match marks.links[at].kind {
                    Kind::Conflict(block) => marks.conflicts[block].typed = true,
                    _ => marks.links[at].kind = Kind::Hand,
                }
            }
            None => {
                for link in &marks.links {
                    if let Kind::Conflict(block) = link.kind
                        && link.result.start < cut.end
                        && cut.start < link.result.end
                    {
                        marks.conflicts[block].typed = true;
                    }
                }
                rewrite(&mut marks.links, cut, added);
            }
        }
        self.splice(edit.range, edit.lines);
        self.text.cursor = cursor;
        let typing = match action {
            Action::Type(text) => Typing::Letters {
                blank: text.chars().all(char::is_whitespace),
            },
            Action::Backspace => Typing::Backspace,
            Action::Delete => Typing::Delete,
            _ => Typing::Other,
        };
        self.commit(before, Some(typing))
    }
}

/// Typing goes on in the same undo step: a word and the blanks after it.
fn continues(last: Option<Typing>, now: Option<Typing>) -> bool {
    match (last, now) {
        (Some(Typing::Letters { blank: a }), Some(Typing::Letters { blank: b })) => b || !a,
        (Some(a), Some(b)) => a == b && a != Typing::Other,
        _ => false,
    }
}

/// The link all of the change at `cut` belongs to. Lines added at the edge
/// of one are its own when they were typed `at` one of its lines, or when it
/// is a conflict with no lines, which could get none otherwise.
fn owner(marks: &Marks, cut: &Range<usize>, at: usize) -> Option<usize> {
    let links = &marks.links;
    let first = links.partition_point(|link| link.result.end < cut.start);
    let near = || {
        links
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, link)| link.result.start <= cut.end)
    };
    if !cut.is_empty() {
        return near()
            .find(|(_, link)| link.result.start <= cut.start && cut.end <= link.result.end)
            .map(|(n, _)| n);
    }
    let holds = |link: &Link| {
        link.result.start < cut.start && cut.start < link.result.end || link.result.contains(&at)
    };
    let waits = |link: &Link| {
        let open = |n: usize| marks.conflicts[n].is_open();
        link.result.is_empty() && matches!(link.kind, Kind::Conflict(n) if open(n))
    };
    near()
        .find(|(_, link)| holds(link))
        .or_else(|| near().find(|(_, link)| waits(link)))
        .map(|(n, _)| n)
}

/// Link `at` has `added` lines in place of `removed` of its own.
fn grow(links: &mut [Link], at: usize, removed: usize, added: usize) {
    links[at].result.end = links[at].result.end + added - removed;
    for link in &mut links[at + 1..] {
        link.result = link.result.start + added - removed..link.result.end + added - removed;
    }
}

/// `added` lines stand in place of the result lines `cut`, which are not
/// all in one link: a stretch of its own, written by hand. A conflict keeps
/// what is left of it.
fn rewrite(links: &mut Vec<Link>, cut: Range<usize>, added: usize) {
    let first = links.partition_point(|link| {
        link.result.end < cut.start || link.result.end == cut.start && !link.result.is_empty()
    });
    let count = links[first..]
        .iter()
        .take_while(|link| link.result.start < cut.end)
        .count();
    // Where a line outside the links is on the two sides.
    let mut last = first.checked_sub(1).map_or(([0; 2], 0), |n| {
        let link = &links[n];
        (link.sides.each_ref().map(|side| side.end), link.result.end)
    });
    let mut out: Vec<Link> = Vec::with_capacity(count * 2 + 1);
    let mut left = Some(added);
    // Lines up to here in the result as it was, and as it will be.
    let (mut old, mut new) = (cut.start, cut.start);
    let hand = |last: ([usize; 2], usize), range: Range<usize>, new: &mut usize, lines: usize| {
        let side = |s: usize| {
            let at = |line: usize| last.0[s] + line - last.1;
            at(range.start)..at(range.end)
        };
        let result = *new..*new + lines;
        *new = result.end;
        Link {
            kind: Kind::Hand,
            sides: [side(0), side(1)],
            result,
        }
    };
    for link in links[first..first + count].iter().cloned() {
        let upto = link.result.start.min(cut.end);
        if upto > old {
            let lines = left.take().unwrap_or(0);
            out.push(hand(last, old..upto, &mut new, lines));
        }
        let head = cut.start.saturating_sub(link.result.start);
        let tail = link.result.end.saturating_sub(cut.end);
        let (kind, more) = match link.kind {
            Kind::Conflict(_) => (link.kind, 0),
            _ => (Kind::Hand, left.take().unwrap_or(0)),
        };
        let start = if head > 0 { link.result.start } else { new };
        let result = start..start + head + more + tail;
        new = result.end;
        old = link.result.end.max(old);
        last = (link.sides.each_ref().map(|side| side.end), link.result.end);
        out.push(Link {
            kind,
            result,
            sides: link.sides,
        });
    }
    if old < cut.end || out.is_empty() {
        let lines = left.take().unwrap_or(0);
        out.push(hand(last, old..cut.end, &mut new, lines));
    }
    // Nothing but conflicts was there: the first has the new lines.
    if let Some(more) = left.take().filter(|more| *more > 0) {
        grow(&mut out, 0, 0, more);
    }
    for link in &mut links[first + count..] {
        let shift = |line: usize| line + added - cut.len();
        link.result = shift(link.result.start)..shift(link.result.end);
    }
    links.splice(first..first + count, out);
    links.dedup_by(|next, link| {
        let joined = link.kind == Kind::Hand
            && next.kind == Kind::Hand
            && link.result.end == next.result.start
            && (0..2).all(|s| link.sides[s].end == next.sides[s].start);
        if joined {
            link.result.end = next.result.end;
            for (side, next) in link.sides.iter_mut().zip(&next.sides) {
                side.end = next.end;
            }
        }
        joined
    });
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::text::Place;
    use super::*;
    use iced::widget::text_editor::Motion;
    use std::path::Path;

    /// A file in conflict, read as the app reads it.
    pub(in super::super) fn prepared(worktree: &str, sources: [Option<&str>; 3]) -> Prepared {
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

    fn lines(draft: &Draft) -> String {
        draft.text.lines.concat()
    }

    /// Outside the links the three texts are the same, line for line, and
    /// every conflict is there once.
    fn assert_links(draft: &Draft, file: &Prepared) {
        let ours = &file.sources[0].lines;
        let theirs = &file.sources[1].lines;
        let mut last = ([0; 2], 0);
        let mut blocks = 0;
        let end = Link {
            kind: Kind::Hand,
            result: draft.text.lines.len()..draft.text.lines.len(),
            sides: [ours.len()..ours.len(), theirs.len()..theirs.len()],
        };
        for link in draft.links().iter().chain([&end]) {
            let result = &draft.text.lines[last.1..link.result.start];
            let result: Vec<_> = result.iter().map(|line| bare(line)).collect();
            assert_eq!(ours[last.0[0]..link.sides[0].start], result[..]);
            assert_eq!(theirs[last.0[1]..link.sides[1].start], result[..]);
            last = (link.sides.each_ref().map(|s| s.end), link.result.end);
            if let Kind::Conflict(n) = link.kind {
                assert_eq!(n, blocks);
                assert_eq!(draft.link(n), Some(link));
                blocks += 1;
            }
        }
        assert_eq!(blocks, draft.len());
        for line in draft.text.lines.iter().rev().skip(1) {
            assert!(line.ends_with('\n'), "{line:?}");
        }
    }

    #[test]
    fn a_conflict_opens_on_its_base_with_what_git_merged_around_it() {
        let file = two();
        let draft = Draft::new(&file);
        assert_eq!(
            lines(&draft),
            "top\nlet a = 0;\nmiddle\nadded by topic\n\nkept\nend\n"
        );
        let kinds: Vec<_> = draft.links().iter().map(|link| link.kind).collect();
        assert_eq!(
            kinds,
            [Kind::Conflict(0), Kind::Side(1), Kind::Conflict(1)],
            "topic's change around them"
        );
        assert_links(&draft, &file);
        assert_eq!(draft.text(&file), TWO, "still in conflict");
    }

    #[test]
    fn the_first_side_replaces_and_the_second_goes_below() {
        let file = two();
        let mut draft = Draft::new(&file);
        assert!(draft.accept(&file, 0, Side::Theirs, false));
        assert!(lines(&draft).starts_with("top\nlet a = 2;\nmiddle\n"));
        assert!(draft.is_open(0));
        assert!(draft.accept(&file, 0, Side::Ours, false));
        assert!(
            lines(&draft).starts_with("top\nlet a = 2;\nlet a = 1;\nlet shared = 0;\nmiddle\n")
        );
        assert!(!draft.is_open(0));
        assert!(!draft.accept(&file, 0, Side::Ours, false), "only once");
        assert_links(&draft, &file);
        // Nothing is left to add once the other side has no lines.
        assert!(draft.accept(&file, 1, Side::Theirs, false));
        assert_eq!(draft.unresolved(), 0);
        for _ in 0..3 {
            assert!(draft.step(false));
        }
        assert_eq!(draft.text(&file), TWO);
        assert!(!draft.step(false) && draft.can_redo());
    }

    #[test]
    fn a_side_left_out_makes_way_for_the_other() {
        let file = two();
        let mut draft = Draft::new(&file);
        assert!(draft.ignore(0, Side::Ours));
        assert!(draft.accept(&file, 0, Side::Theirs, false));
        assert!(!draft.is_open(0));
        assert!(lines(&draft).starts_with("top\nlet a = 2;\nmiddle\n"));
        assert!(draft.reopen(&file, 0));
        assert!(draft.is_open(0));
        assert!(draft.accept(&file, 0, Side::Ours, true), "and only that");
        assert!(!draft.is_open(0));
        assert!(draft.keep(1));
        assert_eq!(
            draft.text(&file),
            "top\nlet a = 1;\nlet shared = 0;\nmiddle\nadded by topic\n\nkept\nend\n"
        );
    }

    #[test]
    fn typing_never_resolves_a_conflict_and_is_taken_back_by_the_word() {
        let file = two();
        let mut draft = Draft::new(&file);
        draft.act(&Action::Press {
            at: Place::new(1, 10),
            extend: false,
        });
        for c in " // no".chars() {
            assert!(draft.act(&Action::Type(c.into())));
        }
        assert_eq!(draft.text.row(1), "let a = 0; // no");
        assert!(draft.is_open(0) && draft.has_typed());
        draft.act(&Action::Enter);
        draft.act(&Action::Type("more".into()));
        assert_eq!(draft.link(0).expect("link").result, 1..3);
        assert_links(&draft, &file);
        assert!(draft.keep(0));
        assert!(!draft.is_open(0));
        for _ in 0..3 {
            draft.step(false);
        }
        assert_eq!(draft.text.row(1), "let a = 0; // no");
        assert!(draft.is_open(0));
        while draft.step(false) {}
        assert_eq!(draft.text(&file), TWO);
        assert!(!draft.has_typed());
    }

    #[test]
    fn lines_typed_where_a_conflict_has_none_are_its_own() {
        let file = prepared(
            "a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> t\nb\n",
            [Some("a\nb\n"), Some("a\nx\nb\n"), Some("a\ny\nb\n")],
        );
        let mut draft = Draft::new(&file);
        assert_eq!(lines(&draft), "a\nb\n");
        draft.act(&Action::Press {
            at: Place::new(0, 1),
            extend: false,
        });
        draft.act(&Action::Enter);
        draft.act(&Action::Type("both".into()));
        assert_eq!(draft.link(0).expect("link").result, 1..2);
        assert_eq!(lines(&draft), "a\nboth\nb\n");
        assert_links(&draft, &file);
    }

    #[test]
    fn changes_to_different_words_are_put_together() {
        let file = prepared(
            "<<<<<<< HEAD\nlog(\"finished\", 1)\n=======\nlog(\"done\", 2)\n>>>>>>> t\n-\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> t\n",
            [
                Some("log(\"done\", 1)\n-\na\n"),
                Some("log(\"finished\", 1)\n-\nb\n"),
                Some("log(\"done\", 2)\n-\nc\n"),
            ],
        );
        let mut draft = Draft::new(&file);
        assert!(draft.can_combine(&file, 0) && !draft.can_combine(&file, 1));
        assert!(draft.combine(&file, None));
        assert_eq!(lines(&draft), "log(\"finished\", 2)\n-\na\n");
        assert_eq!(draft.unresolved(), 1);
        assert!(!draft.combine(&file, None));
        assert_eq!(file.changed(0, 0, 0), std::slice::from_ref(&(5..13)));
        assert_eq!(file.changed(0, 1, 0), std::slice::from_ref(&(12..13)));
    }

    #[test]
    fn a_side_taken_whole_is_its_file() {
        // As Git left it, and with a side that is not found in the file.
        let edited = prepared(
            "top\n<<<<<<< HEAD\nchanged here\n=======\nb\n>>>>>>> topic\nend\n",
            [
                Some("top\nend\n"),
                Some("top\na\nend\n"),
                Some("top\nb\nend"),
            ],
        );
        assert!(edited.sources[0].projected);
        for file in [two(), edited] {
            for (side, slot) in [(Side::Ours, 1), (Side::Theirs, 2)] {
                let mut draft = Draft::new(&file);
                assert!(draft.take_side(&file, side));
                let whole = file.original.sources[slot].as_deref();
                assert_eq!(Some(&*draft.text(&file)), whole);
                assert_eq!((draft.take(), draft.unresolved()), (Some(side), 0));
                assert_links(&draft, &file);
                draft.act(&Action::Type("x".into()));
                assert_eq!(draft.take(), None);
                assert_links(&draft, &file);
                assert!(draft.start_over(&file));
                assert_eq!(draft.unresolved(), draft.len());
                draft.step(false);
                draft.step(false);
                assert_eq!(Some(&*draft.text(&file)), whole);
            }
        }
    }

    #[test]
    fn a_base_with_line_ends_of_its_own_gets_no_second_ones() {
        let file = prepared(
            "<<<<<<< HEAD\r\na\r\n=======\r\nb\r\n>>>>>>> topic\r\nend\r\n",
            [Some("z\r\nend\r\n"), Some("a\nend\n"), Some("b\nend\n")],
        );
        assert_eq!(lines(&Draft::new(&file)), "z\r\nend\r\n");
    }

    #[test]
    fn line_ends_are_those_of_the_file() {
        let added = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> topic\n";
        // Without an end at the end of the file, on both sides.
        let file = prepared(&format!("t\n{added}"), [None, Some("t\na"), Some("t\nb")]);
        let mut draft = Draft::new(&file);
        draft.accept(&file, 0, Side::Ours, false);
        assert_eq!(lines(&draft), "t\na");
        draft.accept(&file, 0, Side::Theirs, false);
        assert_eq!(lines(&draft), "t\na\nb");
        draft.step(false);
        assert_eq!(lines(&draft), "t\na");
        // Those of the work tree, also when the index has others.
        let file = prepared(
            &format!("{added}end\n").replace('\n', "\r\n"),
            [Some("z\nend\n"), Some("a\nend\n"), Some("b\nend\n")],
        );
        let mut draft = Draft::new(&file);
        assert_eq!(lines(&draft), "z\r\nend\r\n");
        draft.act(&Action::Enter);
        draft.accept(&file, 0, Side::Theirs, true);
        assert_eq!(draft.text(&file), "b\r\nend\r\n");
        draft.take_side(&file, Side::Ours);
        assert_eq!(draft.text(&file), "a\r\nend\r\n");
    }

    #[test]
    fn a_block_shows_the_section_diff3_wrote_or_the_base_behind_it() {
        let base = |file: &Prepared| file.blocks[0].base.clone();
        assert_eq!(base(&two()).as_deref(), Some("let a = 0;\n"));
        let diff3 = "<<<<<<< HEAD\na\n||||||| old\nown section\n=======\nb\n>>>>>>> topic\n";
        let file = prepared(diff3, [Some("z\n"), Some("a\n"), Some("b\n")]);
        assert_eq!(base(&file).as_deref(), Some("own section\n"));
    }

    #[test]
    fn the_panes_meet_at_every_link() {
        let file = two();
        let draft = Draft::new(&file);
        #[allow(clippy::cast_precision_loss)]
        for (n, link) in draft.links().iter().enumerate() {
            let at = draft.axis.lines(draft.axis.start(n) as f64);
            let [ours, theirs] = link.sides.each_ref().map(|side| side.start as f64);
            assert_eq!(at, [ours, link.result.start as f64, theirs]);
        }
        #[allow(clippy::cast_precision_loss)]
        let end = draft.axis.lines(draft.axis.len as f64);
        assert_eq!(end, [7.0, 7.0, 7.0]);
        assert_eq!(draft.axis.len, 8, "each as long as its longest side");
    }

    #[test]
    fn any_edit_keeps_the_panes_lined_up_and_is_undone_whole() {
        let mut seed = 7_u32;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % below
        };
        let twice = "<<<<<<< HEAD\nv1\n=======\nv2\n>>>>>>> topic\n";
        let files = [
            two(),
            prepared(
                &format!("{twice}x\n{twice}x\ny\n{twice}"),
                [
                    Some("v0\nx\nv0\nx\nv0"),
                    Some("v1\nx\nv1\nx\nv1"),
                    Some("v2\nx\nv2\nx\nv2"),
                ],
            ),
        ];
        for round in 0..400 {
            let file = &files[round % files.len()];
            let mut draft = Draft::new(file);
            let start = lines(&draft);
            let mut seen = Vec::new();
            for _ in 0..12 {
                let at = Place::new(random(draft.text.rows()), random(8));
                draft.act(&Action::Press {
                    at: draft.text.clamp(at),
                    extend: random(2) == 0,
                });
                let block = random(draft.len());
                let side = [Side::Ours, Side::Theirs][random(2)];
                match random(14) {
                    0 => draft.act(&Action::Enter),
                    1 => draft.act(&Action::Paste("p\nq\n".into())),
                    2 => draft.act(&Action::Backspace),
                    3 => draft.act(&Action::Delete),
                    4 => draft.act(&Action::Type("z".into())),
                    5 => draft.act(&Action::Select(Motion::Down)),
                    6 => draft.accept(file, block, side, random(2) == 0),
                    7 => draft.reopen(file, block),
                    8 => draft.act(&Action::Duplicate),
                    9 => draft.act(&Action::MoveLines { back: true }),
                    10 => draft.act(&Action::MoveLines { back: false }),
                    11 => draft.act(&Action::DeleteToStart),
                    12 => draft.open_line(block),
                    _ => draft.act(&Action::Tab {
                        back: random(2) == 0,
                    }),
                };
                assert_links(&draft, file);
                seen.push(lines(&draft));
            }
            let last = lines(&draft);
            while draft.step(false) {
                assert_links(&draft, file);
                let now = lines(&draft);
                assert!(now == start || seen.contains(&now) || draft.has_typed());
            }
            assert_eq!(lines(&draft), start);
            assert_eq!(*draft.marks, *Draft::new(file).marks);
            while draft.step(true) {}
            assert_eq!(lines(&draft), last);
        }
    }
}
