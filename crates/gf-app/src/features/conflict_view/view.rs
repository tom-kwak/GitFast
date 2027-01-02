//! The three texts side by side, what can be done with each conflict beside
//! its lines, and the files around the open one.

use crate::theme::space as scale;
use std::collections::HashMap;
use std::path::PathBuf;

use gf_git::Side;
use iced::widget::text::Wrapping;
use iced::widget::{canvas, column, container, row, space};
use iced::{Color, Element, Length, Point, Rectangle};

use super::draft::{Kind, Link};
use super::pane::{self, Fill, Icon, Pane, Shape};
use super::{EDITOR, FILES, FIND, LIST, Message, RAILS, State};
use crate::features::changes::Sides;
use crate::theme::{Tokens, style};
use crate::widgets::{self, dim, mono, virtual_list};

/// Height drawn before the first layout tells the real one.
const UNKNOWN_HEIGHT: f32 = 1400.0;
/// A branch or commit name on a button, in characters.
const NAME: usize = 20;

pub(super) fn row_height(t: &Tokens) -> f32 {
    (t.font_size * 1.6).ceil()
}

fn action<'a>(t: &'a Tokens, label: &str, message: Option<Message>) -> Element<'a, Message> {
    widgets::ghost_button(t, label, None, message)
}

/// [`action`] with its key beside the label.
fn keyed<'a>(
    t: &'a Tokens,
    label: &str,
    key: &str,
    message: Option<Message>,
) -> Element<'a, Message> {
    widgets::ghost_button(t, label, Some(key), message)
}

/// What the two sides are called on this screen.
pub(super) struct Names {
    /// As the one who did something: `main`, `the replayed commit`.
    pub who: [String; 2],
    /// Over the columns, with the commit.
    pub long: [String; 2],
    /// `main's file`.
    pub file: [String; 2],
}

/// Column widths: the result gets a little more room than each side.
pub(super) const PORTIONS: [u16; 3] = [3, 4, 3];
/// Height of each column's horizontal scrollbar, width of the vertical one.
const RAIL: f32 = 12.0;

/// Room between two columns, where what belongs together is joined.
fn band(row_height: f32) -> f32 {
    (row_height * 1.4).round()
}

/// Widths shared by all three columns.
#[derive(Debug, Clone, Copy)]
pub(super) struct Geometry {
    row_height: f32,
    numbers: f32,
    pub content: [f32; 3],
}

impl Geometry {
    pub fn of(state: &State, t: &Tokens) -> Self {
        let sides = state.file.as_ref().map(|file| file.sources.each_ref());
        let sides = sides.map(|sides| sides.map(|side| (side.lines.len(), side.width)));
        let [ours, theirs] = sides.unwrap_or_default();
        let longest = ours.0.max(theirs.0).max(state.draft.text.rows());
        Self {
            row_height: row_height(t),
            numbers: t.cols(longest.to_string().len().max(3)),
            content: [ours.1, state.width, theirs.1].map(|width| t.cols(width + 2)),
        }
    }

    fn shape(self, column: usize) -> Shape {
        Shape {
            column,
            row_height: self.row_height,
            numbers: self.numbers,
        }
    }

    /// Room for the code of `column` when all three are `width` wide.
    pub fn code(self, column: usize, width: f32) -> f32 {
        let all = f32::from(PORTIONS.iter().sum::<u16>());
        let share = (width - 2.0 * band(self.row_height)) * f32::from(PORTIONS[column]) / all;
        (share - self.shape(column).fixed()).max(0.0)
    }
}

pub(super) fn title(content: Element<'_, Message>, portion: u16) -> Element<'_, Message> {
    container(content)
        .padding([0.0, scale::XS])
        .width(Length::FillPortion(portion))
        .height(Length::Fill)
        .align_y(iced::Alignment::Center)
        .clip(true)
        .into()
}

/// The titles over the code, parted from it by one line across all columns.
pub(super) fn title_bar<'a>(
    t: &'a Tokens,
    titles: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let line = container(space())
        .width(Length::Fill)
        .height(1)
        .style(style::rule(t));
    column![container(titles).height(row_height(t) + t.gap(4.0)), line]
        .spacing(scale::XXS)
        .into()
}

pub(super) fn code_rail() -> iced::widget::scrollable::Scrollbar {
    iced::widget::scrollable::Scrollbar::new()
        .width(10)
        .scroller_width(10)
}

/// Files the dropped down list shows at once.
const MOST_FILES: usize = 16;

pub(super) fn file_height(t: &Tokens) -> f32 {
    t.row(1.6)
}

/// The conflicted files around the open one.
#[derive(Clone, Copy)]
pub struct Files<'a> {
    pub left: &'a [PathBuf],
    pub drafts: &'a HashMap<PathBuf, State>,
    pub completed: &'a [PathBuf],
    /// The staged file ⌘Z would take back from here.
    pub undoable: Option<&'a std::path::Path>,
    /// Whether ⌘Z and ⌘⇧Z go on to a step of gf's own.
    pub steps: [bool; 2],
}

impl State {
    pub fn view<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
        finish: Option<&'a str>,
    ) -> Element<'a, Message> {
        container(self.screen(t, around, snapshot, finish))
            .padding(t.look.panel_padding)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::accent_panel(t, t.warning()))
            .into()
    }

    fn screen<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
        finish: Option<&'a str>,
    ) -> Element<'a, Message> {
        let names = self.names(t, self.active, snapshot);
        // Every conflict is staged and an operation waits for it.
        let finish = finish.filter(|_| self.resolved_on_disk && around.left.is_empty());
        let content = if self.loading && self.file.is_none() {
            widgets::empty_hint(t, "reading conflict…")
        } else if let Some(file) = self.file.as_ref().filter(|file| !file.blocks.is_empty()) {
            self.comparison(t, file, &names)
        } else if let Some(file) = self.file.as_ref().filter(|_| !self.resolved_on_disk) {
            self.whole(t, file, &names)
        } else {
            space().into()
        };
        // The same children in every case, so the result keeps the keyboard
        // when the search comes and goes.
        let find: Element<'_, Message> = if self.find.is_open() {
            let bar = self.find.view(
                t,
                FIND,
                Message::FindQuery,
                |back| Message::FindMove { back },
                Message::FindToggle,
                None,
                Message::FindClose,
            );
            container(container(bar).max_width(t.cols(60)))
                .align_right(Length::Fill)
                .padding(iced::Padding::ZERO.bottom(4.0))
                .into()
        } else {
            space().into()
        };
        let body = column![find, container(content).height(Length::Fill)].height(Length::Fill);
        column![
            self.header(t, around, snapshot),
            self.toolbar(t, around),
            body,
            self.footer(t, around, &names, finish),
        ]
        .spacing(t.gap(4.0))
        .height(Length::Fill)
        .into()
    }

    /// The file and what is left in it, the other files, and the way out of
    /// the whole operation.
    fn header<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
    ) -> Element<'a, Message> {
        let files = action(
            t,
            &format!("files · {} ▾", around.progress()),
            Some(Message::ShowFiles(!self.show_files)),
        );
        // The hint would lie over the first rows of the open list.
        let files = if self.show_files {
            files
        } else {
            widgets::tip(t, files, "the conflicted files ( f )".into())
        };
        let files = widgets::dropdown::dropdown_wide(
            files,
            self.show_files.then(|| self.file_list(t, around)),
            t.cols(72),
            Message::ShowFiles(false),
        );
        let path = mono(t, widgets::format::repo_path(&self.path))
            .font(widgets::title_font(t))
            .wrapping(Wrapping::None);
        let mut header = row![files, container(path).width(Length::Fill).clip(true)]
            .height(t.row(1.9))
            .spacing(t.gap(4.0))
            .align_y(iced::Alignment::Center);
        let encoding = self.file.as_ref().map(|file| file.original.encoding);
        if let Some(encoding) = encoding.filter(|encoding| !encoding.is_utf8()) {
            header = header.push(widgets::tip(
                t,
                dim(t, encoding.name()),
                "read and saved in this encoding · set `encoding` in .gitattributes if it is wrong"
                    .into(),
            ));
        }
        if !self.draft.is_empty() {
            let unresolved = self.unresolved().unwrap_or(0);
            header = header.push(if unresolved > 0 {
                let left = widgets::format::count(unresolved as u64, "conflict");
                widgets::label(t, &format!("○ {left} left"), t.warning())
            } else {
                widgets::label(t, "✓ all conflicts resolved", t.success())
            });
        }
        if let Some(operation) = snapshot.and_then(|snapshot| snapshot.state.operation()) {
            header = header.push(widgets::tip(
                t,
                widgets::danger_button(
                    t,
                    &format!("abort {operation}"),
                    (!self.saving).then_some(Message::Abort),
                ),
                format!("back to how things were before the {operation} ( asks first )"),
            ));
        }
        header
            .push(widgets::icon_button(
                t,
                "✕",
                t.dim,
                "close resolver ( Esc )",
                Message::Close,
            ))
            .into()
    }

    /// The way through the conflicts, and what acts on all of them.
    fn toolbar<'a>(&'a self, t: &'a Tokens, around: Files<'a>) -> Element<'a, Message> {
        let count = self.draft.len();
        let unresolved = self.unresolved().unwrap_or(0);
        let another = around.left.iter().any(|file| *file != self.path);
        let free = self.can_edit();
        // Past this file's own steps: the file staged before it.
        let undo = self.can_undo() || around.steps[0];
        let redo = self.can_redo() || around.steps[1];
        let history = |glyph, hint: &str, can: bool, message| {
            widgets::tip(t, action(t, glyph, can.then_some(message)), hint.into())
        };
        let mut bar = row![].spacing(t.gap(4.0)).align_y(iced::Alignment::Center);
        if count > 0 {
            let previous = self.active.checked_sub(1);
            let next = Some(self.active + 1).filter(|next| *next < count);
            bar = bar
                .push(widgets::tip(
                    t,
                    action(t, "‹", previous.map(Message::SelectBlock)),
                    "previous conflict ( [ )".into(),
                ))
                .push(dim(t, format!("{} of {count}", self.active + 1)))
                .push(widgets::tip(
                    t,
                    action(t, "›", next.map(Message::SelectBlock)),
                    "next conflict ( ] )".into(),
                ));
        }
        if count > 0 || another {
            let label = if unresolved == 0 && another {
                "next file"
            } else {
                "next unresolved"
            };
            let onward = (unresolved > 0 || another).then_some(Message::NextUnresolved);
            bar = bar.push(keyed(t, label, "j", onward));
        }
        if count > 0 {
            let simple = self.file.as_ref().map_or(0, |file| {
                let blocks = 0..count;
                blocks.filter(|n| self.draft.can_combine(file, *n)).count()
            });
            let combine = (simple > 0 && free).then_some(Message::Combine(None));
            let restart = (self.draft.is_touched() && free).then_some(Message::StartOver);
            bar = bar
                .push(widgets::tip(
                    t,
                    keyed(t, "resolve simple", "s", combine),
                    match simple {
                        0 => "no conflict left whose sides changed different words".into(),
                        n => format!(
                            "put both changes together where they are to different words: {}",
                            widgets::format::count(n as u64, "conflict")
                        ),
                    },
                ))
                .push(history("↶", "undo ( ⌘Z )", undo, Message::UndoLast))
                .push(history("↷", "redo ( ⌘⇧Z )", redo, Message::Redo))
                .push(widgets::tip(
                    t,
                    action(t, "start over", restart),
                    "take back what you did here, in every conflict ( asks first )".into(),
                ));
        } else if undo || redo {
            // A file taken whole, and staged.
            bar = bar
                .push(history("↶", "undo ( ⌘Z )", undo, Message::UndoLast))
                .push(history("↷", "redo ( ⌘⇧Z )", redo, Message::Redo));
        }
        let restore = !self.saving && self.file.is_some();
        bar = bar.push(widgets::tip(
            t,
            action(
                t,
                "restore conflict",
                restore.then(|| Message::Restore(self.path.clone())),
            ),
            "replace the file on disk with the conflict as Git left it ( asks first )".into(),
        ));
        bar.wrap().vertical_spacing(t.gap(4.0)).into()
    }

    /// The three texts, joined where they belong together.
    fn comparison<'a>(
        &'a self,
        t: &'a Tokens,
        file: &'a super::Prepared,
        names: &Names,
    ) -> Element<'a, Message> {
        let geometry = Geometry::of(self, t);
        let rh = geometry.row_height;
        let offsets = self.offsets(self.offset(), rh);
        let pane = |column: usize| {
            container(self.pane(t, file, names, geometry, column, offsets[column]))
                .width(Length::FillPortion(PORTIONS[column]))
                .height(Length::Fill)
        };
        let panes = row![
            pane(0),
            self.bands(t, 0, offsets, rh),
            pane(1),
            self.bands(t, 1, offsets, rh),
            pane(2),
        ];
        let panes = iced::widget::sensor(panes)
            .on_show(Message::Resized)
            .on_resize(Message::Resized);
        #[allow(clippy::cast_precision_loss)]
        let height = self.length() as f32 * rh;
        let scrollbar = iced::widget::scrollable(space().width(1).height(height))
            .id(LIST)
            .direction(iced::widget::scrollable::Direction::Vertical(code_rail()))
            .on_scroll(|v| Message::Scrolled(virtual_list::ScrollPos::from_viewport(v)))
            .width(RAIL)
            .height(Length::Fill);
        let gap = || space().width(band(rh));
        let rail = |column: usize| {
            self.rail(
                column,
                geometry.shape(column).fixed() + geometry.content[column],
            )
        };
        let rails = row![rail(0), gap(), rail(1), gap(), rail(2), space().width(RAIL)];
        let side = |i: usize| {
            let mut label = names.long[i].clone();
            if file.sources[i].projected {
                label.push_str(" · worktree version");
            }
            let which = [Side::Ours, Side::Theirs][i];
            let used = self.draft.take() == Some(which);
            let button = if used {
                "✓ using whole file"
            } else {
                "use whole file"
            };
            let share = f32::from(PORTIONS[2 * i]) / f32::from(PORTIONS.iter().sum::<u16>());
            // The brackets or the padding of the button, and the gaps.
            let taken = t.cols(button.chars().count() + 5) + 8.0;
            let room = (self.view_width - 2.0 * band(rh)) * share - taken;
            let shown = if self.view_width > 0.0 {
                let room = room.max(0.0) / t.char_width();
                widgets::format::truncate_measured(&label, room, |c| t.letter_cols(c))
            } else {
                label.clone()
            };
            let cut = shown != label;
            let text = mono(t, shown)
                .font(widgets::title_font(t))
                .wrapping(Wrapping::None);
            let text = if cut {
                widgets::tip(t, text, label)
            } else {
                text.into()
            };
            let button: Element<'_, Message> = if self.resolved_on_disk {
                space().into()
            } else if used {
                mono(t, button)
                    .color(t.success())
                    .wrapping(Wrapping::None)
                    .into()
            } else {
                let press =
                    (self.can_edit() && self.present(which)).then_some(Message::AcceptSide(which));
                widgets::tip(
                    t,
                    widgets::inline_button_maybe(t, button, None, t.accent(), press),
                    format!("make {} the whole result ( ⌘Z undoes )", names.file[i]),
                )
            };
            let content =
                row![text, space().width(Length::Fill), button].align_y(iced::Alignment::Center);
            title(content.into(), PORTIONS[2 * i])
        };
        let result = match self.draft.take() {
            Some(side) => {
                format!("Result · {}", names.file[usize::from(side == Side::Theirs)])
            }
            None => "Result".to_owned(),
        };
        let result = mono(t, result)
            .font(widgets::title_font(t))
            .wrapping(Wrapping::None);
        let titles = row![
            side(0),
            gap(),
            title(result.into(), PORTIONS[1]),
            gap(),
            side(1),
            space().width(RAIL),
        ];
        column![
            title_bar(t, titles),
            column![row![panes, scrollbar].height(Length::Fill), rails].height(Length::Fill)
        ]
        .spacing(scale::XXS)
        .height(Length::Fill)
        .into()
    }

    /// One of the three texts, as far as it is in view.
    fn pane<'a>(
        &'a self,
        t: &'a Tokens,
        file: &'a super::Prepared,
        names: &Names,
        geometry: Geometry,
        column: usize,
        offset: f32,
    ) -> Element<'a, Message> {
        let rh = geometry.row_height;
        let total = match side_of(column) {
            Some(side) => file.sources[side].lines.len(),
            None => self.draft.text.rows(),
        };
        let height = if self.scroll.height > 0.0 {
            self.scroll.height
        } else {
            UNKNOWN_HEIGHT
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let row = |y: f32| (y / rh) as usize;
        let first = row(offset).min(total);
        let last = (row(offset + height) + 1).min(total);
        let links = self.draft.links();
        let from = links.partition_point(|link| lines_of(link, column).end < first);
        let links = links[from..]
            .iter()
            .take_while(|link| lines_of(link, column).start <= last);
        let mut marked: Vec<(std::ops::Range<usize>, usize)> = Vec::new();
        let mut fills = Vec::new();
        let mut icons: Vec<Icon<'a>> = Vec::new();
        // The first line that is whole in view: buttons stay there while
        // the lines they are for scroll past.
        let whole = first + usize::from(offset > first as f32 * rh + 1.0);
        for link in links {
            let rows = lines_of(link, column);
            if let Some(fill) = self.fill(t, link, column) {
                fills.push(fill);
            }
            let Kind::Conflict(block) = link.kind else {
                continue;
            };
            if side_of(column).is_some_and(|side| self.is_waiting(block, side)) {
                marked.push((rows.clone(), block));
            }
            let row = rows.start.max(whole.min(rows.end.saturating_sub(1)));
            if icons.last().is_none_or(|icon| icon.row != row) {
                icons.extend(self.buttons(t, file, names, block, column, row));
            }
        }
        let rows = (first..last)
            .map(|n| match side_of(column) {
                Some(side) => {
                    let source = &file.sources[side];
                    let block = marked.iter().find(|(rows, _)| rows.contains(&n));
                    pane::Row {
                        text: &source.lines[n],
                        spans: source.spans.get(n),
                        marked: block.map_or(&[], |(rows, block)| {
                            file.changed(*block, side, n - rows.start)
                        }),
                        hits: Vec::new(),
                    }
                }
                None => pane::Row {
                    text: self.draft.text.row(n),
                    spans: self.draft.spans.get(n),
                    marked: &[],
                    hits: self.find.row_hits(n, ()).collect(),
                },
            })
            .collect();
        let mut pane = Pane::new(t, geometry.shape(column), first, rows).icons(icons);
        pane.offset = offset;
        pane.pan = self.pan[column];
        pane.fills = fills;
        if column == 1 && self.can_edit() {
            pane = pane.editable(EDITOR, &self.draft.text);
        }
        pane.into()
    }

    /// Whether nothing was decided yet about the lines of `side`.
    fn is_waiting(&self, block: usize, side: usize) -> bool {
        let conflict = self.draft.conflict(block).unwrap_or_default();
        conflict.is_open() && !conflict.done[side]
    }

    /// How the lines of `link` are set apart in `column`. Yellow waits for a
    /// decision; dashes are around what is settled: green went into the
    /// result, red was taken out of it. Grey was written by hand.
    fn fill(&self, t: &Tokens, link: &Link, column: usize) -> Option<Fill> {
        let tint = |color, amount| style::tint(t.bg, color, amount);
        let rows = lines_of(link, column);
        let settled = |color| Fill {
            rows: rows.clone(),
            code: tint(color, 0.05),
            gutter: tint(color, 0.08),
            outline: Some(color),
        };
        match link.kind {
            Kind::Conflict(block) => {
                let conflict = self.draft.conflict(block)?;
                let waits = match side_of(column) {
                    Some(side) => self.is_waiting(block, side),
                    None => conflict.is_open(),
                };
                if waits {
                    let active = if block == self.active { 0.06 } else { 0.0 };
                    return Some(Fill {
                        rows,
                        code: tint(t.warning(), 0.12 + active),
                        gutter: tint(t.warning(), 0.26 + 2.0 * active),
                        outline: None,
                    });
                }
                let kept = side_of(column).is_none_or(|side| conflict.taken[side]);
                Some(settled(if kept { t.success() } else { t.dim }))
            }
            Kind::Side(side) if side_of(column).is_none_or(|s| s == side) => {
                let color = if link.result.is_empty() {
                    t.removed()
                } else {
                    t.added()
                };
                Some(settled(color))
            }
            Kind::Side(_) => None,
            Kind::Hand => (column == 1).then(|| Fill {
                rows,
                code: tint(t.fg, 0.06),
                gutter: tint(t.fg, 0.10),
                outline: None,
            }),
        }
    }

    /// What can be done with `block` from `column`, on line `row`.
    fn buttons<'a>(
        &self,
        t: &'a Tokens,
        file: &super::Prepared,
        names: &Names,
        block: usize,
        column: usize,
        row: usize,
    ) -> Vec<Icon<'a>> {
        let Some(conflict) = self.draft.conflict(block) else {
            return Vec::new();
        };
        let free = self.can_edit();
        let rh = row_height(t);
        let icon = |slot: u8, glyph: &'static str, color: Color, hint: String, message: Message| {
            let color = if free { t.control(color) } else { t.dim };
            let mark = container(widgets::glyph_for(t, glyph, "take", color)).center(Length::Fill);
            let button = iced::widget::button(mark)
                .padding(0)
                .width(rh)
                .height(rh)
                .style(style::glyph_button(t, color))
                .on_press_maybe(free.then_some(message));
            Icon {
                slot,
                row,
                button: widgets::tip(t, button, hint),
            }
        };
        let Some(side) = side_of(column) else {
            if !conflict.is_open() {
                let hint = "open this conflict again, as it was ( r )".to_owned();
                return vec![icon(0, "↺", t.dim, hint, Message::Reopen(block))];
            }
            let hint = if conflict.typed {
                "done editing: resolved as it reads here ( k )"
            } else {
                "resolved as it reads here ( k )"
            };
            let mut icons = vec![icon(
                0,
                "✓",
                t.success(),
                hint.to_owned(),
                Message::Keep(block),
            )];
            if self.draft.can_combine(file, block) {
                let hint = "put both changes together: they are to different words";
                let combine = Message::Combine(Some(block));
                icons.push(icon(1, "✦", t.accent(), hint.to_owned(), combine));
            }
            return icons;
        };
        if !self.is_waiting(block, side) {
            return Vec::new();
        }
        let name = &names.who[side];
        let other = &names.who[1 - side];
        let below = conflict.taken[1 - side];
        let glyph = if below { "↓" } else { ["»", "«"][side] };
        let (take, leave) = (side + 1, side + 3);
        let hint = if below {
            format!("add the lines of {name} below those of {other} ( {take} )")
        } else {
            format!("take the lines of {name} ( {take} ) · ⌘click: and leave out {other}")
        };
        let which = [Side::Ours, Side::Theirs][side];
        // The one that takes the lines is next to where they go.
        let slots = [[1, 0], [0, 1]][side];
        vec![
            icon(
                slots[0],
                glyph,
                t.accent(),
                hint,
                Message::Accept(block, which),
            ),
            icon(
                slots[1],
                "✕",
                t.dim,
                format!("leave out the lines of {name} ( {leave} )"),
                Message::Ignore(block, which),
            ),
        ]
    }

    /// Joins the lines of side `side` with those in their place in the
    /// result, across the gap between the two.
    fn bands<'a>(
        &self,
        t: &Tokens,
        side: usize,
        offsets: [f32; 3],
        rh: f32,
    ) -> Element<'a, Message> {
        let height = if self.scroll.height > 0.0 {
            self.scroll.height
        } else {
            UNKNOWN_HEIGHT
        };
        let ends = [side, side + 1];
        let mut bands = Vec::new();
        #[allow(clippy::cast_precision_loss)]
        let at = |row: usize, column: usize| row as f32 * rh - offsets[column];
        let links = self.draft.links();
        let from = links.partition_point(|link| {
            ends.iter()
                .all(|column| at(lines_of(link, *column).end, *column) < 0.0)
        });
        for link in &links[from..] {
            let edges = ends.map(|column| {
                let rows = lines_of(link, column);
                [at(rows.start, column), at(rows.end, column)]
            });
            if edges.iter().all(|[top, _]| *top > height) {
                break;
            }
            // As the side's end is painted, where it has one.
            let column = 2 * side;
            let Some(fill) = self.fill(t, link, column) else {
                continue;
            };
            bands.push(Band {
                edges,
                color: fill.outline.unwrap_or(fill.gutter),
                filled: fill.outline.is_none(),
            });
        }
        iced::widget::canvas(Bands(bands))
            .width(band(rh))
            .height(Length::Fill)
            .into()
    }

    /// What is left to do in this file, or why it cannot be saved. The flag:
    /// something went wrong.
    fn note(&self, around: Files<'_>, names: &Names, finish: Option<&str>) -> (String, bool) {
        let unresolved = self.unresolved().unwrap_or(0);
        let text = if let Some(error) = self.error.as_ref().or(self.refresh_error.as_ref()) {
            return (error.clone(), true);
        } else if let Some(finish) = finish {
            format!("✓ all conflicts resolved · {finish} to finish")
        } else if self.resolved_on_disk {
            "✓ file resolved".into()
        } else if self.saving {
            "saving and staging…".into()
        } else if self.changed {
            return ("file changed on disk · draft kept".into(), true);
        } else if let Some(hint) = self.hint {
            hint.into()
        } else if let Some(side) = self.draft.take() {
            let file = &names.file[usize::from(side == Side::Theirs)];
            format!("the result is {file} · ready to save and stage")
        } else if unresolved > 0 {
            let typed = |conflict: &super::draft::Conflict| conflict.typed && conflict.is_open();
            let left = if self.draft.conflicts().iter().any(typed) {
                "✓ beside a conflict you edited resolves it".to_owned()
            } else {
                "» « take a side, ✕ leaves it out, ✓ keeps the middle as it is".to_owned()
            };
            match around.undoable {
                Some(path) => {
                    let path = widgets::format::repo_path(path);
                    format!("{left} · {path} is staged ( ⌘Z takes it back )")
                }
                None => left,
            }
        } else if self.draft.is_empty() {
            "this file is resolved as a whole".into()
        } else {
            "all conflicts resolved · ready to save and stage".into()
        };
        (text, false)
    }

    fn footer<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        names: &Names,
        finish: Option<&'a str>,
    ) -> Element<'a, Message> {
        // Without blocks to choose from (a deletion, a binary file, or one
        // resolved outside gf), the whole-file actions are all there is.
        let whole = !self.resolved_on_disk && self.file.is_some() && self.draft.is_empty();
        let mut footer = row![].spacing(t.gap(4.0)).align_y(iced::Alignment::Center);
        // Next to the button it explains.
        let (note, wrong) = self.note(around, names, finish);
        let note = dim(t, note)
            .color(if wrong { t.error() } else { t.dim })
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Right);
        footer = footer.push(note);
        if self.changed {
            footer = footer.push(widgets::text_button(
                t,
                "discard draft & reload",
                None,
                (!self.saving).then_some(Message::Reload),
            ));
        }
        if whole {
            return footer.into();
        }
        footer = footer.push(widgets::tip_top(
            t,
            widgets::text_button(t, "close", Some("Esc"), Some(Message::Close)),
            "back to the changes · what you did here is kept".into(),
        ));
        // One main button: saving the file, then going on once all are staged.
        footer
            .push(match finish {
                None => widgets::primary_button(
                    t,
                    "save & stage",
                    None,
                    self.can_apply().then_some(Message::Apply),
                ),
                Some(finish) => widgets::primary_button(
                    t,
                    finish,
                    Some("⏎"),
                    (!self.saving).then_some(Message::Continue),
                ),
            })
            .into()
    }

    /// Whether `side` has the file at all.
    fn present(&self, side: Side) -> bool {
        let slot = 1 + usize::from(side == Side::Theirs);
        self.file
            .as_ref()
            .is_some_and(|file| file.original.present[slot])
    }

    /// What the sides of `block` are called: git's labels in the markers,
    /// or what the operation says of them.
    /// The columns are too narrow for a bar with everything on it.
    fn tight(&self, t: &Tokens) -> bool {
        self.view_width > 0.0 && self.view_width < t.cols(110)
    }

    fn names(
        &self,
        t: &Tokens,
        block: usize,
        snapshot: Option<&crate::repo_tab::Snapshot>,
    ) -> Names {
        let head = snapshot.and_then(|snapshot| {
            let head = &snapshot.status.head;
            head.branch
                .as_deref()
                .or_else(|| head.oid.as_ref().map(|oid| oid.short()))
        });
        let source = self.file.as_ref().and_then(|f| f.block(block));
        // Without blocks there are no labels, and a conflict brought back
        // (`checkout -m`) has only these words.
        let sides = snapshot.map(Sides::of).unwrap_or_default();
        let incoming = sides.label(Side::Theirs);
        let labels = [
            source
                .map(|b| b.ours_label.as_str())
                .filter(|s| !s.is_empty() && !matches!(*s, "HEAD" | "ours"))
                .or(head)
                .unwrap_or("the current side"),
            source
                .map(|b| b.theirs_label.as_str())
                .filter(|s| !s.is_empty() && *s != "theirs")
                .unwrap_or(&incoming),
        ];
        let rebase = snapshot.and_then(|snapshot| match &snapshot.state {
            gf_git::RepoState::Rebasing { branch, .. } => Some(branch.as_deref()),
            _ => None,
        });
        let Some(branch) = rebase else {
            let room = if self.tight(t) { NAME / 2 } else { NAME };
            let short = labels.map(|name| widgets::format::truncate(name, room));
            return Names {
                file: short.each_ref().map(|name| format!("{name}'s file")),
                who: short,
                long: labels.map(str::to_owned),
            };
        };
        Names {
            who: [
                "what is rebased so far".into(),
                "the replayed commit".into(),
            ],
            long: [
                format!("Rebased so far · {}", labels[0]),
                format!("Replaying {} · {}", branch.unwrap_or("commit"), labels[1]),
            ],
            file: ["the rebased file".into(), "the replayed file".into()],
        }
    }

    pub(super) fn rail(&self, column: usize, width: f32) -> Element<'_, Message> {
        iced::widget::scrollable(space().width(width).height(1))
            .id(RAILS[column])
            .direction(iced::widget::scrollable::Direction::Horizontal(code_rail()))
            .on_scroll(move |v| Message::RailScrolled(column, v.absolute_offset().x))
            .width(Length::FillPortion(PORTIONS[column]))
            .height(RAIL)
            .into()
    }

    fn file_list<'a>(&'a self, t: &'a Tokens, around: Files<'a>) -> Element<'a, Message> {
        let Files {
            left: files,
            drafts,
            completed,
            ..
        } = around;
        let current = files.binary_search(&self.path).ok();
        let count = files.len() + completed.len();
        let height = file_height(t);
        let list = virtual_list::virtual_list(
            FILES,
            count,
            height,
            0.0,
            self.file_scroll,
            move |index| {
                let Some(path) = files.get(index) else {
                    let path = &completed[index - files.len()];
                    let shown = *path == self.path;
                    let state = (("✓", t.success()), String::new());
                    let restore = widgets::inline_button_maybe(
                        t,
                        "restore",
                        None,
                        t.accent(),
                        (!self.saving).then(|| Message::Restore(path.clone())),
                    );
                    let restore = widgets::tip_right(
                        t,
                        restore,
                        "staged · bring its conflict back ( asks first )".into(),
                    );
                    let selected = shown && self.pointed.is_none();
                    return file_entry(t, path, state, selected, None, Some(restore));
                };
                let shown = Some(index) == current;
                let state = if shown { Some(self) } else { drafts.get(path) };
                let waiting = ("○", t.warning());
                let state = match state {
                    Some(state) if state.draft.is_empty() => (waiting, "whole file".into()),
                    Some(state) => match state.unresolved() {
                        Some(0) => (("●", t.success()), "ready".into()),
                        Some(left) => (waiting, format!("{left} left")),
                        None => (waiting, String::new()),
                    },
                    None => (waiting, String::new()),
                };
                let press = if shown {
                    Some(Message::ShowFiles(false))
                } else {
                    (!self.saving).then(|| Message::OpenFile(path.clone()))
                };
                let selected = self.pointed.map_or(shown, |pointed| pointed == index);
                file_entry(t, path, state, selected, press, None)
            },
            Message::FilesScrolled,
        );
        #[allow(clippy::cast_precision_loss)]
        let height = count.min(MOST_FILES) as f32 * height;
        let list = container(list)
            .padding(scale::XS)
            .height(height + 8.0)
            .style(style::floating_panel(t, t.border));
        // Presses on it are not for the code behind.
        iced::widget::opaque(list)
    }
}

impl Files<'_> {
    /// `1 of 3 staged`.
    fn progress(&self) -> String {
        let staged = self.completed.len();
        format!("{staged} of {} staged", staged + self.left.len())
    }
}

/// Which side `column` shows; `None` for the result.
fn side_of(column: usize) -> Option<usize> {
    [Some(0), None, Some(1)][column]
}

fn lines_of(link: &Link, column: usize) -> std::ops::Range<usize> {
    side_of(column)
        .map_or(&link.result, |side| &link.sides[side])
        .clone()
}

/// Two stretches of lines that belong together.
struct Band {
    /// Top and bottom at the left end, and at the right.
    edges: [[f32; 2]; 2],
    color: Color,
    filled: bool,
}

struct Bands(Vec<Band>);

impl canvas::Program<Message> for Bands {
    type State = ();

    fn draw(
        &self,
        (): &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let width = bounds.width;
        // Far above or below is as good as just out of view.
        let point = |x: f32, y: f32| Point::new(x, y.clamp(-50.0, bounds.height + 50.0));
        for band in &self.0 {
            let [[a, b], [c, d]] = band.edges;
            let curve = |path: &mut canvas::path::Builder, from: Point, to: Point| {
                let half = f32::midpoint(from.x, to.x);
                path.bezier_curve_to(Point::new(half, from.y), Point::new(half, to.y), to);
            };
            if band.filled {
                // A place without lines is drawn two pixels high.
                let thick = |top: f32, end: f32| {
                    if end - top < 2.0 {
                        [top - 1.0, top + 1.0]
                    } else {
                        [top, end]
                    }
                };
                let ([a, b], [c, d]) = (thick(a, b), thick(c, d));
                let shape = canvas::Path::new(|path| {
                    path.move_to(point(0.0, a));
                    curve(path, point(0.0, a), point(width, c));
                    path.line_to(point(width, d));
                    curve(path, point(width, d), point(0.0, b));
                    path.close();
                });
                frame.fill(&shape, band.color);
                continue;
            }
            let dash = canvas::LineDash {
                segments: &[5.0, 4.0],
                offset: 0,
            };
            for (from, to) in [(a, c), (b, d)] {
                let line = canvas::Path::new(|path| {
                    path.move_to(point(0.0, from));
                    curve(path, point(0.0, from), point(width, to));
                });
                let stroke = canvas::Stroke {
                    line_dash: dash,
                    ..canvas::Stroke::default()
                };
                frame.stroke(&line, stroke.with_color(band.color).with_width(1.0));
            }
        }
        vec![frame.into_geometry()]
    }
}

/// A row of the file list.
fn entry<'a>(
    t: &'a Tokens,
    label: impl Into<Element<'a, Message>>,
    selected: bool,
    press: Option<Message>,
) -> Element<'a, Message> {
    let label = container(label)
        .height(Length::Fill)
        .align_y(iced::Alignment::Center);
    iced::widget::button(label)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(t.pad_x(6.0))
        .style(style::row_button(t, selected))
        .on_press_maybe(press)
        .into()
}

/// A file of the list: its state as a mark and in words.
fn file_entry<'a>(
    t: &'a Tokens,
    path: &'a std::path::Path,
    ((mark, color), state): ((&'a str, Color), String),
    selected: bool,
    press: Option<Message>,
    end: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let name = path.file_name().unwrap_or(path.as_os_str());
    let mut names = row![mono(t, name.to_string_lossy().into_owned()).wrapping(Wrapping::None)]
        .spacing(scale::S)
        .align_y(iced::Alignment::Center);
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        names = names.push(dim(t, widgets::format::repo_path(folder)).wrapping(Wrapping::None));
    }
    let label = row![
        container(widgets::glyph(t, mark, color)).width(t.glyph_width()),
        container(names).width(Length::Fill).clip(true),
        end.unwrap_or_else(|| dim(t, state).wrapping(Wrapping::None).into()),
    ]
    .spacing(scale::S)
    .align_y(iced::Alignment::Center);
    entry(t, label, selected, press)
}
