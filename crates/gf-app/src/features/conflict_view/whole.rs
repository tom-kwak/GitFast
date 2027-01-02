//! A conflicted file that is resolved whole, for want of blocks to choose
//! from: one side deleted it, it is no text, it is too long, or its markers
//! are gone. Says which, and shows what would be kept.

use crate::theme::space as scale;
use std::path::Path;

use gf_git::{Content, Side};
use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space};
use iced::{Color, Element, Length};

use super::model::{self, Prepared, display_width, highlight_lines, line_hunks};
use super::view::{self, Names};
use super::{LIST, Message, State};
use crate::highlight::Spans;
use crate::theme::{Tokens, style};
use crate::widgets::{self, dim, format, mono, shift, virtual_list};

/// Shared widths of the comparison: line numbers and each column's code.
#[derive(Debug, Clone, Copy)]
struct Geometry {
    gutter: f32,
    content: [f32; 3],
}

/// Room between a line number and its code, and at the sides of a cell.
const GAP: f32 = 8.0;
const EDGE: f32 = 4.0;

impl Geometry {
    /// Line numbers and padding stay put; only the code pans.
    fn fixed(&self) -> f32 {
        EDGE + self.gutter + GAP
    }

    fn columns(&self, pan: [f32; 3]) -> [shift::Column; 3] {
        [0, 1, 2].map(|i| shift::Column {
            portion: view::PORTIONS[i],
            fixed: self.fixed() + EDGE,
            content: self.content[i],
            offset: pan[i],
        })
    }
}

/// How one code cell is drawn.
struct Line {
    gutter: f32,
    content: f32,
    pan: f32,
    background: Option<Color>,
}

fn cell<'a>(
    t: &'a Tokens,
    layout: Line,
    line: Option<usize>,
    text: &'a str,
    spans: Option<&'a crate::highlight::Spans>,
    emphasis: std::ops::Range<usize>,
) -> Element<'a, Message> {
    use iced::widget::{rich_text, span};
    let mut pieces = Vec::new();
    let mut offset = 0;
    let mut push = |tone, part: &'a str| {
        let end = offset + part.len();
        let start_mark = emphasis.start.clamp(offset, end) - offset;
        let end_mark = emphasis.end.clamp(offset, end) - offset;
        for (part, marked) in [
            (&part[..start_mark], false),
            (&part[start_mark..end_mark], true),
            (&part[end_mark..], false),
        ] {
            if !part.is_empty() {
                let mut token =
                    span::<(), iced::Font>(widgets::format::code_text(part)).color(t.tone(tone));
                if marked {
                    // Lighter (or darker) than the row, whatever its tint.
                    token = token.background(t.fg.scale_alpha(0.16));
                }
                pieces.push(token);
            }
        }
        offset = end;
    };
    if let Some(spans) = spans {
        for (tone, part) in spans.iter(text) {
            push(tone, part);
        }
    } else {
        push(crate::highlight::Tone::Plain, text);
    }
    let number = line.map_or_else(String::new, |n| (n + 1).to_string());
    let code = rich_text(pieces)
        .font(crate::platform::mono_font())
        .size(t.font_size)
        .wrapping(Wrapping::None);
    // As large as the code, or the two would not stand on one line.
    let number = container(widgets::code(t, number).color(t.dim))
        .width(layout.gutter)
        .height(Length::Fill)
        .align_x(iced::Alignment::End)
        .align_y(iced::Alignment::Center);
    let code = shift::shift(
        container(code)
            .height(Length::Fill)
            .align_y(iced::Alignment::Center),
        layout.pan,
        0.0,
        Some(layout.content),
    );
    let background = layout.background;
    filled(
        container(row![number, code].spacing(GAP)).padding([0.0, EDGE]),
        background,
    )
}

/// `content` over all the room there is, on `background`.
fn filled<'a>(
    content: container::Container<'a, Message>,
    background: Option<Color>,
) -> Element<'a, Message> {
    content
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(iced::Alignment::Center)
        .clip(true)
        .style(move |_| container::Style {
            background: background.map(Into::into),
            ..container::Style::default()
        })
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Same,
    Added,
    Removed,
}

/// The text a whole-file action keeps, with what it changed.
#[derive(Debug)]
pub(super) struct Listing {
    /// The side it is the file of; `None`: the file on disk.
    pub side: Option<Side>,
    /// The file on disk reads exactly like this.
    pub on_disk: bool,
    /// There was an older version to compare with.
    compared: bool,
    lines: Vec<String>,
    /// For each line, its number in the text (none for a removed one).
    rows: Vec<(Option<usize>, Change)>,
    spans: Vec<Spans>,
    width: usize,
}

impl Listing {
    /// What can be shown of `file`, which has no blocks.
    pub fn of(file: &Prepared, path: &Path) -> Option<Self> {
        let [_, ours, theirs] = file.original.present;
        let disk = file.original.worktree.as_deref();
        let (side, old, text) = match (ours, theirs) {
            (true, false) => (Some(Side::Ours), 0, file.index_text(1)?),
            (false, true) => (Some(Side::Theirs), 0, file.index_text(2)?),
            // Its markers are gone: whoever resolved it left this.
            (true, true) if file.trouble.is_none() => (None, 1, disk?.into()),
            _ => return None,
        };
        let old = file.index_text(old);
        let too_long = |text: &str| model::line_count(text) > model::MAX_LINES;
        if too_long(&text) || old.as_deref().is_some_and(too_long) {
            return None;
        }
        let new: Vec<_> = text.lines().collect();
        let before: Vec<_> = old.iter().flat_map(|old| old.lines()).collect();
        let hunks = if old.is_some() {
            line_hunks(&before, &new)
        } else {
            Vec::new()
        };
        let (mut lines, mut rows) = (Vec::new(), Vec::new());
        let mut next = 0;
        let same = |lines: &mut Vec<_>, rows: &mut Vec<_>, range: std::ops::Range<usize>| {
            lines.extend_from_slice(&new[range.clone()]);
            rows.extend(range.map(|n| (Some(n), Change::Same)));
        };
        for (removed, added) in hunks {
            same(&mut lines, &mut rows, next..added.start);
            rows.extend(removed.clone().map(|_| (None, Change::Removed)));
            lines.extend_from_slice(&before[removed]);
            rows.extend(added.clone().map(|n| (Some(n), Change::Added)));
            next = added.end;
            lines.extend_from_slice(&new[added]);
        }
        same(&mut lines, &mut rows, next..new.len());
        Some(Self {
            side,
            on_disk: disk == Some(&*text),
            compared: old.is_some(),
            spans: highlight_lines(path, &lines),
            width: display_width(lines.iter().copied()),
            lines: lines.into_iter().map(str::to_owned).collect(),
            rows,
        })
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
}

/// Why a file that is there on both sides has no blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trouble {
    Submodule,
    Link,
    /// Lines that look like markers and may be the file's own.
    UnclearMarkers,
    /// So many lines.
    TooLong(usize),
    TooLarge,
    Binary,
    Utf16,
    UnknownEncoding,
    /// Deleted from disk, or something else is in its place.
    Gone,
}

impl Trouble {
    pub fn of(document: &gf_git::ConflictDocument, unclear_markers: bool) -> Option<Self> {
        let versions = [
            &document.contents[1],
            &document.contents[2],
            &document.on_disk,
        ];
        let any = |test: fn(&Content) -> bool| versions.iter().any(|c| test(c));
        let lines = document.worktree.as_deref().map_or(0, model::line_count);
        Some(if any(|c| matches!(c, Content::Submodule(_))) {
            Self::Submodule
        } else if any(|c| matches!(c, Content::Link(_))) {
            Self::Link
        } else if any(|c| matches!(c, Content::Utf16(_))) {
            Self::Utf16
        } else if any(|c| matches!(c, Content::Binary(_))) {
            Self::Binary
        } else if matches!(document.on_disk, Content::TooLarge(_)) {
            Self::TooLarge
        } else if matches!(document.on_disk, Content::UnknownEncoding(_)) {
            Self::UnknownEncoding
        } else if document.worktree.is_none() {
            Self::Gone
        } else if lines > model::MAX_LINES {
            Self::TooLong(lines)
        } else if unclear_markers {
            Self::UnclearMarkers
        } else {
            return None;
        })
    }

    /// What is the matter, and what to do about it.
    fn words(self) -> [String; 2] {
        let text = |a: &str, b: &str| [a.to_owned(), b.to_owned()];
        match self {
            Self::Submodule => text(
                "This is a submodule: the two sides are at different commits",
                "Taking a side stages its commit and leaves the folder as it is. Mark resolved stages the commit checked out in it.",
            ),
            Self::Link => text(
                "This is a symbolic link, which Git does not merge",
                "Keep one side.",
            ),
            Self::UnclearMarkers => text(
                "Some lines of this file look like conflict markers, so its conflicts can't be told apart",
                "Take a whole version, or resolve it in an editor: it can be marked resolved here once no markers are left.",
            ),
            Self::TooLong(lines) => [
                format!(
                    "This file has {} lines: conflicts are shown up to {}",
                    grouped(lines),
                    grouped(model::MAX_LINES)
                ),
                "Take a whole version, or resolve it in an editor: it can be marked resolved here once no markers are left.".into(),
            ],
            Self::TooLarge => [
                format!(
                    "This file is too large: conflicts are shown up to {}",
                    format::bytes(gf_git::FILE_PREVIEW_LIMIT as u64)
                ),
                "Take a whole version, or resolve it in an editor: it can be marked resolved here once no markers are left.".into(),
            ],
            Self::Binary => text(
                "This is a binary file, which Git does not merge",
                "Keep one side, or put the right file in place and mark it resolved.",
            ),
            Self::Utf16 => text(
                "This file is UTF-16 text, which Git merges like a binary file",
                "Keep one side, or merge it in an editor and mark it resolved.",
            ),
            Self::UnknownEncoding => text(
                "The encoding of this text is not known, so its conflicts can't be shown safely",
                "Name it in .gitattributes (`*.txt encoding=euc-kr`) and reopen the file, or take a whole version.",
            ),
            Self::Gone => text(
                "This file is gone from the folder",
                "Take a whole version, bring the conflict back, or mark it resolved to keep it deleted.",
            ),
        }
    }
}

/// `30,000`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let parts: Vec<_> = digits
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect();
    parts.join(",")
}

fn describe(content: &Content, text: Option<&str>) -> String {
    match content {
        Content::Missing => "deleted".into(),
        Content::Text => format::bytes(text.map_or(0, str::len) as u64),
        Content::Binary(size)
        | Content::Utf16(size)
        | Content::UnknownEncoding(size)
        | Content::TooLarge(size) => format::bytes(*size),
        Content::Link(target) => format!("→ {target}"),
        Content::Submodule(commit) => {
            format!("commit {}", commit.get(..7).unwrap_or(commit))
        }
        Content::Other => "not a file".into(),
    }
}

impl State {
    /// The two sentences over the file: what happened, and what to do.
    fn story(&self, file: &Prepared, names: &Names) -> [String; 2] {
        if let Some(trouble) = file.trouble {
            return trouble.words();
        }
        let [base, ours, theirs] = file.original.present;
        let [ours_name, theirs_name] = &names.who;
        let edited = file.listing.as_ref().is_some_and(|l| !l.on_disk);
        let (gone, kept) = match (ours, theirs) {
            (false, true) => (ours_name, theirs_name),
            (true, false) => (theirs_name, ours_name),
            (false, false) => {
                return [
                    "Both sides deleted or renamed this file".into(),
                    "Mark it resolved to go on without it.".into(),
                ];
            }
            (true, true) => {
                return [
                    "No conflict markers are left: this file was resolved outside this window"
                        .into(),
                    "Stage it as it is below, or bring the conflict back.".into(),
                ];
            }
        };
        let what = if base {
            format!("This file was deleted by {gone} and changed by {kept}")
        } else {
            format!("Only {kept} has a file here: {gone} renamed or moved it")
        };
        let then = if edited {
            "The file on disk was edited since: mark it resolved to keep that version."
        } else {
            "Keep the file, or keep it deleted."
        };
        [what, then.into()]
    }

    /// The pane of a file without blocks: what happened, the ways out, and
    /// the text that would be kept.
    pub(super) fn whole<'a>(
        &'a self,
        t: &'a Tokens,
        file: &'a Prepared,
        names: &Names,
    ) -> Element<'a, Message> {
        let [what, then] = self.story(file, names);
        let mut top = column![mono(t, what), dim(t, then)].spacing(t.gap(4.0));
        if file.listing.is_none() {
            // Nothing to read below: at least what the versions are.
            let mut versions = column![].spacing(scale::XXS);
            for (i, name) in [None, Some(0), Some(1)].into_iter().enumerate() {
                let content = &file.original.contents[i];
                if i == 0 && *content == Content::Missing {
                    continue;
                }
                let name = name.map_or("before both changes", |side| &names.long[side]);
                let text = file.original.sources[i].as_deref();
                versions = versions.push(
                    row![
                        dim(t, name.to_owned()).width(t.cols(22)),
                        mono(t, describe(content, text)),
                    ]
                    .spacing(t.gap(8.0)),
                );
            }
            top = top.push(versions);
        }
        let top = top.push(self.whole_actions(t, file, names));
        let mut pane = column![container(top).padding(t.pad(4.0, 6.0))]
            .spacing(t.gap(6.0))
            .height(Length::Fill);
        if let Some(listing) = &file.listing {
            pane = pane.push(self.listing(t, listing, names));
        }
        pane.into()
    }

    fn whole_actions<'a>(
        &'a self,
        t: &'a Tokens,
        file: &'a Prepared,
        names: &Names,
    ) -> Element<'a, Message> {
        let free = !self.saving && !self.changed && !self.resolved_on_disk;
        let mut actions = row![].spacing(t.gap(4.0));
        let one_sided = [Side::Ours, Side::Theirs].map(|side| self.side_missing(side));
        for (i, side) in [Side::Ours, Side::Theirs].into_iter().enumerate() {
            if !file.original.present[i + 1] && !one_sided[i] {
                continue;
            }
            let label = if one_sided[i] {
                "keep the deletion".to_owned()
            } else {
                format!("keep {}", names.file[i])
            };
            let key = ["1", "2"][i];
            actions = actions.push(widgets::text_button(
                t,
                &label,
                Some(key),
                free.then_some(Message::TakeFile(side)),
            ));
        }
        // Pointless while the file on disk is what `keep` would stage.
        let same = file
            .listing
            .as_ref()
            .is_some_and(|listing| listing.side.is_some() && listing.on_disk);
        if !same && self.can_mark_resolved() {
            let shown = file.listing.as_ref().is_some_and(|l| l.side.is_none());
            actions = actions.push(widgets::text_button(
                t,
                if shown {
                    "stage this file"
                } else {
                    "mark resolved"
                },
                None,
                free.then_some(Message::MarkResolved),
            ));
        }
        actions.into()
    }

    fn listing<'a>(
        &'a self,
        t: &'a Tokens,
        listing: &'a Listing,
        names: &Names,
    ) -> Element<'a, Message> {
        let digits = listing.len().to_string().len().max(3);
        let gutter = t.cols(digits + 1);
        let content = t.cols(listing.width + 2);
        let geometry = Geometry {
            gutter,
            content: [content; 3],
        };
        let [_, shape, _] = geometry.columns(self.pan);
        let list = virtual_list::virtual_column(
            LIST,
            listing.len(),
            view::row_height(t),
            virtual_list::ScrollPos {
                offset: self.offset(),
                ..self.scroll
            },
            move |n| {
                let (number, change) = listing.rows[n];
                let background = match change {
                    Change::Same => None,
                    Change::Added => Some(style::tint(t.bg, t.added(), 0.12)),
                    Change::Removed => Some(style::tint(t.bg, t.removed(), 0.12)),
                };
                cell(
                    t,
                    Line {
                        gutter,
                        content,
                        pan: self.pan[1],
                        background,
                    },
                    number,
                    &listing.lines[n],
                    listing.spans.get(n),
                    0..0,
                )
            },
            |pos, _| Message::Scrolled(pos),
            view::code_rail(),
        );
        let list = shift::pan_columns(list, [shape], 0.0, |_, x| Message::Pan(1, x));
        let list = iced::widget::sensor(list)
            .on_show(Message::Resized)
            .on_resize(Message::Resized);
        let label = match listing.side {
            Some(side) => {
                let file = &names.file[usize::from(side == Side::Theirs)];
                if listing.compared {
                    format!("{file} · green: added since both sides split, red: taken out")
                } else {
                    file.clone()
                }
            }
            None => format!("the file on disk · compared with {}", names.file[0]),
        };
        let title = view::title(dim(t, label).into(), 1);
        column![
            view::title_bar(t, title),
            list,
            container(self.rail(1, shape.fixed + shape.content)).width(Length::Fill),
            space().height(0),
        ]
        .height(Length::Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped_in_thousands() {
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(30_000), "30,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
