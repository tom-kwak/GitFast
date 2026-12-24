//! Full-file comparison with choices anchored to their conflict.

use std::collections::HashMap;
use std::path::PathBuf;

use gf_git::Side;
use gf_git::conflict::Choice;
use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, text_editor};
use iced::{Color, Element, Length};

use super::draft::Resolution;
use super::model::{Author, Mark, Role};
use super::{EDITOR, LIST, Message, RAILS, State};
use crate::features::changes::Sides;
use crate::theme::{Tokens, style};
use crate::widgets::withhold::withhold;
use crate::widgets::{self, dim, mono, shift, virtual_list};

const FILES: &str = "conflict-files";
/// Narrower than this (in columns), the file list gives its room to the code.
const WIDE: usize = 130;
/// A branch or commit name on a button, in characters.
const NAME: usize = 20;

pub(super) fn row_height(t: &Tokens) -> f32 {
    (t.font_size * 1.6).ceil()
}

fn action<'a>(t: &'a Tokens, label: &str, message: Option<Message>) -> Element<'a, Message> {
    widgets::text_button(t, label, None, message)
}

/// [`action`] with its key beside the label.
fn keyed<'a>(
    t: &'a Tokens,
    label: &str,
    key: &str,
    message: Option<Message>,
) -> Element<'a, Message> {
    widgets::text_button(t, label, Some(key), message)
}

/// Shared widths of the comparison: line numbers and each column's code.
#[derive(Debug, Clone, Copy)]
pub(super) struct Geometry {
    pub gutter: f32,
    pub content: [f32; 3],
}

/// Room between a line number and its code, and at the sides of a cell.
const GAP: f32 = 8.0;
const EDGE: f32 = 4.0;

impl Geometry {
    /// Line numbers and padding stay put; only the code pans.
    fn fixed(&self) -> f32 {
        EDGE + self.gutter + GAP
    }

    pub fn columns(&self, pan: [f32; 3]) -> [shift::Column; 3] {
        [0, 1, 2].map(|i| shift::Column {
            portion: PORTIONS[i],
            fixed: self.fixed() + EDGE,
            content: self.content[i],
            offset: pan[i],
        })
    }
}

/// How one code cell is drawn.
pub(super) struct Line {
    pub gutter: f32,
    pub content: f32,
    pub pan: f32,
    pub background: Option<Color>,
}

pub(super) fn cell<'a>(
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

/// Whether a resolution keeps the ours and theirs lines.
fn included(choice: &Resolution) -> [bool; 2] {
    match choice {
        Resolution::Side(Choice::Ours) => [true, false],
        Resolution::Side(Choice::Theirs) => [false, true],
        Resolution::Side(Choice::Both | Choice::BothTheirsFirst) => [true, true],
        Resolution::Side(Choice::Base) | Resolution::Edited => [false, false],
    }
}

/// What the two sides are called on this screen.
pub(super) struct Names {
    /// On buttons: `main`, `rebased so far`.
    pub short: [String; 2],
    /// As the one who did something: `main`, `the replayed commit`.
    pub who: [String; 2],
    /// Over the columns, with the commit.
    pub long: [String; 2],
    /// `main's file`.
    pub file: [String; 2],
}

/// Column widths: the result gets a little more room than each side.
pub(super) const PORTIONS: [u16; 3] = [3, 4, 3];
/// Height of each column's horizontal scrollbar.
const RAIL: f32 = 12.0;

pub(super) fn title<'a>(
    t: &'a Tokens,
    content: Element<'a, Message>,
    portion: u16,
) -> Element<'a, Message> {
    container(content)
        .padding([0, 4])
        .width(Length::FillPortion(portion))
        .height(Length::Fill)
        .align_y(iced::Alignment::Center)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(t.surface.into()),
            ..container::Style::default()
        })
        .into()
}

pub(super) fn code_rail() -> iced::widget::scrollable::Scrollbar {
    iced::widget::scrollable::Scrollbar::new()
        .width(10)
        .scroller_width(10)
}

fn divider(t: &Tokens) -> Element<'_, Message> {
    container(space())
        .width(1)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(t.border.into()),
            ..container::Style::default()
        })
        .into()
}

/// The conflicted files around the open one.
#[derive(Clone, Copy)]
pub struct Files<'a> {
    pub left: &'a [PathBuf],
    pub drafts: &'a HashMap<PathBuf, State>,
    pub completed: &'a [PathBuf],
    /// The staged file ⌘Z would take back from here.
    pub undoable: Option<&'a std::path::Path>,
}

impl State {
    pub fn view<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
        finish: Option<&'a str>,
    ) -> Element<'a, Message> {
        let screen = iced::widget::responsive(move |size| {
            let narrow = size.width < t.cols(WIDE);
            self.screen(t, around, snapshot, finish, narrow)
        });
        container(screen)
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
        narrow: bool,
    ) -> Element<'a, Message> {
        let names = self.names(t, self.active, snapshot);
        // Every conflict is staged and an operation waits for it.
        let finish = finish.filter(|_| self.resolved_on_disk && around.left.is_empty());
        let content = if self.loading && self.file.is_none() {
            widgets::empty_hint(t, "reading conflict…")
        } else if let Some(file) = self.file.as_ref().filter(|file| !file.blocks.is_empty()) {
            self.comparison(t, file, snapshot, &names)
        } else if let Some(file) = self.file.as_ref().filter(|_| !self.resolved_on_disk) {
            self.whole(t, file, &names)
        } else {
            space().into()
        };
        // In a narrow window the list lies over the code, which would get too
        // narrow for its bars. The same children in every case, so an open
        // editor keeps its cursor when the list comes or goes.
        let none = || -> Element<'_, Message> { space().into() };
        let (beside, over) = if !narrow {
            (self.file_list(t, around, snapshot), none())
        } else if self.show_files {
            let list = container(self.file_list(t, around, snapshot))
                .padding(t.window_pad())
                .style(style::floating_panel(t, t.border));
            // Presses on it are not for the code behind.
            (none(), iced::widget::opaque(list))
        } else {
            (none(), none())
        };
        let body = iced::widget::stack![
            row![beside, container(content).width(Length::Fill)].height(Length::Fill),
            over,
        ]
        .height(Length::Fill);
        column![
            self.header(t, around, narrow),
            body,
            self.footer(t, around, &names, finish),
        ]
        .spacing(t.gap(4.0))
        .height(Length::Fill)
        .into()
    }

    /// The file, how far it is, and the way through its conflicts.
    fn header<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        narrow: bool,
    ) -> Element<'a, Message> {
        let files = around.left;
        let count = self.draft.len();
        let free = self.edit.is_none();
        let files_button: Element<'_, Message> = if narrow {
            let label = if self.show_files {
                "hide files".to_owned()
            } else {
                format!("files · {}", around.progress())
            };
            action(t, &label, Some(Message::ToggleFiles))
        } else {
            space().into()
        };
        let path = mono(t, widgets::format::repo_path(&self.path))
            .font(widgets::title_font(t))
            .wrapping(Wrapping::None);
        let mut header = row![files_button, container(path).width(Length::Fill).clip(true)]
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
        let another = files.iter().any(|file| *file != self.path);
        if count == 0 && another {
            header = header.push(keyed(t, "next file", "j", Some(Message::NextUnresolved)));
        }
        if count > 0 {
            let unresolved = self.unresolved().unwrap_or(0);
            let state = if unresolved > 0 {
                widgets::label(t, &format!("○ {unresolved} unresolved"), t.warning())
            } else {
                widgets::label(t, "✓ none unresolved", t.success())
            };
            let previous = self.active.checked_sub(1).filter(|_| free);
            let next = Some(self.active + 1).filter(|next| *next < count && free);
            let onward = ((unresolved > 0 || another) && free).then_some(Message::NextUnresolved);
            let label = if unresolved == 0 && another {
                "next file"
            } else {
                "next unresolved"
            };
            header = header
                .push(state)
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
                ))
                .push(keyed(t, label, "j", onward));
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

    /// The three columns, with the editor over the result while one is open.
    fn comparison<'a>(
        &'a self,
        t: &'a Tokens,
        file: &'a super::Prepared,
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
        names: &Names,
    ) -> Element<'a, Message> {
        let geometry = self.geometry(t, file);
        let columns = geometry.columns(self.pan);
        let list = virtual_list::virtual_column(
            LIST,
            self.layout.rows.len(),
            row_height(t),
            virtual_list::ScrollPos {
                offset: self.offset(),
                ..self.scroll
            },
            move |n| match self.layout.rows[n].role {
                Role::Bar(block) => self.bar(t, block, &self.names(t, block, snapshot)),
                _ => self.code_row(t, n, geometry),
            },
            Message::Scrolled,
            code_rail(),
        );
        let list = shift::pan_columns(list, columns, 1.0, Message::Pan);
        let list: Element<'_, Message> = match self.editor(t) {
            Some(editor) => iced::widget::stack![
                list,
                row![
                    space().width(Length::FillPortion(PORTIONS[0])),
                    space().width(1),
                    container(editor)
                        .width(Length::FillPortion(PORTIONS[1]))
                        .height(Length::Fill),
                    space().width(1),
                    space().width(Length::FillPortion(PORTIONS[2])),
                ]
            ]
            .into(),
            None => list,
        };
        let rails = row![
            self.rail(0, columns[0]),
            space().width(1),
            self.rail(1, columns[1]),
            space().width(1),
            self.rail(2, columns[2]),
        ];
        let side = |i: usize| {
            let mut label = names.long[i].clone();
            if file.sources[i].projected {
                label.push_str(" · worktree version");
            }
            let share = f32::from(PORTIONS[2 * i]) / f32::from(PORTIONS.iter().sum::<u16>());
            let room = (self.view_width * share - 12.0) / t.char_width();
            let shown = if self.view_width > 0.0 {
                widgets::format::truncate_measured(&label, room, |c| t.letter_cols(c))
            } else {
                label.clone()
            };
            let cut = shown != label;
            let text = mono(t, shown).wrapping(Wrapping::None);
            title(
                t,
                if cut {
                    widgets::tip(t, text, label)
                } else {
                    text.into()
                },
                PORTIONS[2 * i],
            )
        };
        let titles = row![
            side(0),
            divider(t),
            title(t, self.result_title(t, names), PORTIONS[1]),
            divider(t),
            side(1),
        ]
        // The result's title has buttons, taller than a line of code.
        .height(if t.look.neutral_controls {
            t.row(1.9)
        } else {
            row_height(t)
        });
        let list = iced::widget::sensor(list)
            .on_show(Message::Resized)
            .on_resize(Message::Resized);
        column![titles, column![list, rails].height(Length::Fill)]
            .spacing(2)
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
        } else if self.editing_file {
            "edit the result · a conflict left with its markers stays open".into()
        } else if self.edit.is_some() {
            "edit the block and remove its conflict markers".into()
        } else if let Some(side) = self.draft.take {
            let file = &names.file[usize::from(side == Side::Theirs)];
            format!("the result is {file} · ready to save and stage")
        } else if unresolved > 0 {
            let left = widgets::format::count(unresolved as u64, "conflict");
            let left = format!("{left} left to resolve before saving");
            match around.undoable {
                Some(path) => {
                    let path = widgets::format::repo_path(path);
                    format!("{left} · {path} is staged ( ⌘Z takes it back )")
                }
                None => left,
            }
        } else if self.draft.is_empty() {
            "this file is resolved as a whole".into()
        } else if self
            .file
            .as_ref()
            .is_some_and(|file| self.draft.gaps_edited(file))
        {
            "all conflicts resolved, text around them changed · ready to save and stage".into()
        } else {
            "all conflicts chosen · ready to save and stage".into()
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
        // Taking a whole file is a shortcut around the choices: at the other
        // end from the button that finishes the file.
        if !self.resolved_on_disk && !self.draft.is_empty() {
            for (i, side) in [Side::Ours, Side::Theirs].into_iter().enumerate() {
                let file = &names.file[i];
                if self.draft.take == Some(side) {
                    let label = format!("✓ using {file}");
                    footer = footer.push(widgets::label(t, &label, t.success()));
                    continue;
                }
                let press = (self.can_edit_file() && self.present(side))
                    .then_some(Message::AcceptSide(side));
                footer = footer.push(widgets::tip_top(
                    t,
                    action(t, &format!("use {file}"), press),
                    format!("make {file} the whole result ( ⌘Z undoes )"),
                ));
            }
        }
        // Next to the button it explains.
        let (note, wrong) = self.note(around, names, finish);
        let note = dim(t, note)
            .color(if wrong { t.error() } else { t.dim })
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Right);
        footer = footer.push(note);
        if self.changed {
            footer = footer.push(action(
                t,
                "discard draft & reload",
                (!self.saving).then_some(Message::Reload),
            ));
        }
        if whole {
            return footer.into();
        }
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
                who: short.clone(),
                short,
                long: labels.map(str::to_owned),
            };
        };
        Names {
            short: ["rebased so far".into(), "replayed commit".into()],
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

    /// Widths shared by every row, measured once per view.
    fn geometry(&self, t: &Tokens, file: &super::Prepared) -> Geometry {
        let mut result_width = self.result_width;
        if self.edit.is_some() {
            // The result column's scrollbar also moves the editor.
            result_width = result_width.max(self.edit_width + 2);
        }
        for block in &self.bases {
            result_width = result_width.max(self.base(*block).map_or(0, |base| base.width));
        }
        let longest = file.sources[0]
            .lines
            .len()
            .max(file.sources[1].lines.len())
            .max(self.layout.numbers.last().map_or(0, |n| n + 1));
        let digits = longest.to_string().len().max(3);
        Geometry {
            gutter: t.cols(digits + 1),
            content: [file.sources[0].width, result_width, file.sources[1].width]
                .map(|w| t.cols(w + 2)),
        }
    }

    /// Where the code of the result column starts: the open editor's too.
    pub(super) fn editor_indent(&self, t: &Tokens) -> f32 {
        self.file
            .as_ref()
            .map_or(0.0, |file| self.geometry(t, file).fixed())
    }

    pub(super) fn rail(&self, column: usize, geometry: shift::Column) -> Element<'_, Message> {
        iced::widget::scrollable(space().width(geometry.fixed + geometry.content).height(1))
            .id(RAILS[column])
            .direction(iced::widget::scrollable::Direction::Horizontal(code_rail()))
            .on_scroll(move |v| Message::RailScrolled(column, v.absolute_offset().x))
            .width(Length::FillPortion(PORTIONS[column]))
            .height(RAIL)
            .into()
    }

    fn result_title<'a>(&'a self, t: &'a Tokens, names: &Names) -> Element<'a, Message> {
        let mut tools = row![].spacing(t.gap(4.0)).align_y(iced::Alignment::Center);
        let label = if self.edit.is_some() {
            tools = tools
                .push(action(
                    t,
                    if self.editing_file {
                        "use edited result"
                    } else {
                        "use edited block"
                    },
                    (!self.changed).then_some(Message::AcceptEdit),
                ))
                .push(action(t, "cancel", Some(Message::CancelEdit)));
            if self.editing_file {
                "Result · whole file".to_owned()
            } else {
                format!("Result · Conflict {}", self.active + 1)
            }
        } else {
            tools = tools.push(widgets::tip(
                t,
                keyed(
                    t,
                    "edit result",
                    "f",
                    self.can_edit_file().then_some(Message::EditFile),
                ),
                "edit the entire result by hand".into(),
            ));
            tools = tools.push(widgets::tip(
                t,
                keyed(
                    t,
                    "undo",
                    "⌘Z",
                    (self.can_edit_file() && !self.undo.is_empty()).then_some(Message::UndoLast),
                ),
                "undo the last change to the result ( ⌘⇧Z makes it again )".into(),
            ));
            match self.draft.take {
                Some(side) => {
                    format!("Result · {}", names.file[usize::from(side == Side::Theirs)])
                }
                None => "Result".to_owned(),
            }
        };
        row![
            container(mono(t, label).wrapping(Wrapping::None))
                .width(Length::Fill)
                .clip(true),
            tools
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center)
        .into()
    }

    /// The editor laid over the result column: over the whole column for
    /// the entire file, or over the rows of the block being edited so its
    /// neighbors stay in view.
    fn editor<'a>(&'a self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        let content = self.edit.as_ref()?;
        let editor = text_editor(content)
            .id(EDITOR)
            .font(crate::platform::mono_font())
            .size(t.font_size)
            .wrapping(Wrapping::None)
            .on_action(Message::EditAction)
            .style(style::text_area(t))
            .highlight_with::<crate::highlight::editor::Editor>(
                crate::highlight::editor::Settings {
                    path: self.path.clone(),
                    tokens: t.clone(),
                    view: 0..usize::MAX,
                    lines: content.line_count(),
                },
                |color, _| iced::advanced::text::highlighter::Format {
                    color: Some(*color),
                    font: None,
                },
            );
        // One editor line per comparison row; the comparison scrolls it.
        let rh = row_height(t);
        #[allow(clippy::cast_precision_loss)]
        let (top, height) = (
            self.editor_top() as f32 * rh - self.offset(),
            self.edit_rows as f32 * rh,
        );
        let editor = editor
            .padding(iced::Padding {
                left: self.editor_indent(t),
                ..iced::Padding::ZERO
            })
            .line_height(iced::widget::text::LineHeight::Absolute(rh.into()))
            .height(Length::Fixed(height));
        Some(shift::wheel(
            shift::shift(
                withhold(editor),
                self.pan[1],
                top,
                Some(self.editor_content_width(t)),
            ),
            Message::EditorWheel,
        ))
    }

    /// Background of column `column` on row `n`: the state of the conflict
    /// the row belongs to; outside of one, what a side added, changed or took
    /// out, and what was written by hand; a fill where there is no line.
    /// Yellow waits for a choice, green goes into the result, red was taken
    /// out. The bar over a block says the same in words.
    fn tint(&self, t: &Tokens, n: usize, column: usize, missing: bool) -> Option<Color> {
        let row = self.layout.rows.get(n)?;
        let mix = |color, amount| Some(style::tint(t.bg, color, amount));
        let region = match row.block {
            Some(b) => {
                let active = if b == self.active { 0.04 } else { 0.0 };
                match self.draft.resolution(b) {
                    None => mix(t.warning(), 0.09 + active),
                    Some(choice) => {
                        let [ours, theirs] = included(choice);
                        [ours, true, theirs][column]
                            .then(|| style::tint(t.bg, t.success(), 0.08 + active))
                    }
                }
            }
            None if missing => None,
            None if column == 1 => match row.author {
                Author::Both => None,
                Author::Side => mix(t.added(), 0.12),
                Author::Hand => mix(t.fg, 0.07),
            },
            None => {
                let sources = [row.sources.ours, row.sources.theirs];
                let side = column / 2;
                let file = self.file.as_ref()?;
                match file.sources[side].mark(sources[side]?) {
                    Mark::New => mix(t.added(), 0.12),
                    Mark::Unknown if row.change => mix(t.added(), 0.12),
                    // The other side has no line here: it took this one out.
                    Mark::Old if sources[1 - side].is_none() => mix(t.removed(), 0.12),
                    _ => None,
                }
            }
        };
        if missing {
            Some(style::tint(region.unwrap_or(t.bg), t.dim, 0.10))
        } else {
            region
        }
    }

    /// What can be done with `block`, over its lines and as wide as all
    /// three columns.
    fn bar<'a>(&'a self, t: &'a Tokens, block: usize, names: &Names) -> Element<'a, Message> {
        let active = block == self.active;
        let tight = self.tight(t);
        let resolution = self.draft.resolution(block);
        let [ours, theirs] = &names.short;
        let state = if active && self.edit.is_some() && !self.editing_file {
            "editing"
        } else {
            match resolution {
                None => "unresolved",
                Some(Resolution::Edited) => "edited",
                Some(Resolution::Side(Choice::Base)) => "base",
                Some(Resolution::Side(Choice::BothTheirsFirst)) => "both, swapped",
                Some(_) => "resolved",
            }
        };
        let (mark, color) = if resolution.is_some() {
            ("✓", t.success())
        } else {
            ("○", t.warning())
        };
        let state = row![
            widgets::glyph(t, mark, color),
            mono(t, format!("Conflict {} of {}", block + 1, self.draft.len()))
                .color(if active { t.fg } else { t.dim })
                .wrapping(Wrapping::None),
            // The mark and the colour say it too.
            (!tight).then(|| dim(t, state).wrapping(Wrapping::None)),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        // As wide on every bar, so the buttons stand in columns.
        let mut bar = row![
            container(state)
                .width(t.cols(if tight { 20 } else { 28 }))
                .clip(true)
        ]
        .spacing(t.gap(2.0))
        .align_y(iced::Alignment::Center);
        if self.edit.is_none() && !self.resolved_on_disk {
            let free = self.can_edit_file();
            let choose = |label: &str, key: Option<&str>, choice, hint: String| {
                if resolution == Some(&Resolution::Side(choice)) {
                    return widgets::inline_chosen(t, label, t.success());
                }
                let press = free.then_some(Message::Choose(block, choice));
                let button = widgets::inline_button_maybe(
                    t,
                    label,
                    key.filter(|_| active),
                    t.accent(),
                    press,
                );
                widgets::tip(t, button, hint)
            };
            let plain = |label: &str, key: Option<&str>, press: Option<Message>, hint: &str| {
                let button = widgets::inline_button_maybe(
                    t,
                    label,
                    key.filter(|_| active),
                    t.accent(),
                    press.filter(|_| free),
                );
                widgets::tip(t, button, hint.to_owned())
            };
            let base = self.base(block).is_some();
            if self.more_open(block) {
                bar = bar.push(plain(
                    "‹ back",
                    None,
                    Some(Message::More(block)),
                    "the usual choices",
                ));
                bar = bar.push(choose(
                    &format!("both, {theirs} first"),
                    None,
                    Choice::BothTheirsFirst,
                    format!("the lines of {theirs}, then those of {ours}"),
                ));
                if base {
                    bar = bar.push(choose(
                        "use base",
                        None,
                        Choice::Base,
                        "drop both changes: the lines from before them".into(),
                    ));
                }
                bar = bar.push(plain(
                    "clear",
                    None,
                    resolution.map(|_| Message::Clear(block)),
                    "open this conflict again",
                ));
                let differences = self.layout.differences.get(block).map_or(0, Vec::len);
                if differences > 1 {
                    let last = Some(differences - 1);
                    let back = (self.difference != Some(0)).then_some(Message::Difference(true));
                    let on = (self.difference != last).then_some(Message::Difference(false));
                    bar = bar
                        .push(plain(
                            "‹ difference",
                            Some("p"),
                            back,
                            "previous difference",
                        ))
                        .push(plain("difference ›", Some("n"), on, "next difference"));
                }
            } else {
                let sides = [(ours, "1", Choice::Ours), (theirs, "2", Choice::Theirs)];
                for (name, key, choice) in sides {
                    bar = bar.push(choose(
                        &format!("use {name}"),
                        Some(key),
                        choice,
                        format!("the lines of {name} for this conflict ( {key} )"),
                    ));
                }
                bar = bar
                    .push(choose(
                        "both",
                        Some("3"),
                        Choice::Both,
                        format!("the lines of {ours}, then those of {theirs} ( 3 )"),
                    ))
                    .push(plain(
                        "edit",
                        Some("e"),
                        Some(Message::EditBlock(block)),
                        "write the result of this conflict by hand ( e )",
                    ));
                if base {
                    let shown = self.bases.contains(&block);
                    bar = bar.push(plain(
                        if shown { "hide base" } else { "show base" },
                        Some("b"),
                        Some(Message::ToggleBase(block)),
                        "the lines from before both changes ( b )",
                    ));
                }
                bar = bar.push(plain(
                    "more",
                    None,
                    Some(Message::More(block)),
                    "both in the other order, the base, clear",
                ));
            }
        }
        let strength = if active { 0.24 } else { 0.15 };
        let background = style::tint(t.bg, color, strength);
        filled(container(bar).padding([0.0, EDGE]), Some(background))
    }

    fn code_row<'a>(&'a self, t: &'a Tokens, n: usize, geometry: Geometry) -> Element<'a, Message> {
        let cells = [0, 1, 2].map(|column| {
            let cell = match self.layout.rows[n].role {
                Role::Base { block, line } => self.base_cell(t, block, line, column, geometry),
                _ => self.code_cell(t, n, column, geometry),
            };
            container(cell)
                .width(Length::FillPortion(PORTIONS[column]))
                .height(Length::Fill)
        });
        let [ours, result, theirs] = cells;
        row![ours, divider(t), result, divider(t), theirs].into()
    }

    /// The base stands in the result's column, where its lines meet those
    /// that replace them; it has no line numbers, being no part of a file
    /// shown here.
    fn base_cell<'a>(
        &'a self,
        t: &'a Tokens,
        block: usize,
        line: usize,
        column: usize,
        geometry: Geometry,
    ) -> Element<'a, Message> {
        let text = self.base(block).and_then(|base| base.lines.get(line));
        let words = match column {
            0 if line == 0 => "base · before both changes",
            1 if text.is_none() => "nothing was here",
            1 => {
                return cell(
                    t,
                    Line {
                        gutter: geometry.gutter,
                        content: geometry.content[1],
                        pan: self.pan[1],
                        background: Some(t.surface),
                    },
                    None,
                    text.map_or("", String::as_str),
                    None,
                    0..0,
                );
            }
            _ => "",
        };
        note_cell(t, words, geometry, t.surface)
    }

    fn code_cell<'a>(
        &'a self,
        t: &'a Tokens,
        n: usize,
        column: usize,
        geometry: Geometry,
    ) -> Element<'a, Message> {
        let Some(file) = &self.file else {
            return space().into();
        };
        let row = self.layout.rows[n];
        let line = |number, text, spans, emphasis, missing| {
            cell(
                t,
                Line {
                    gutter: geometry.gutter,
                    content: geometry.content[column],
                    pan: self.pan[column],
                    background: self.tint(t, n, column, missing),
                },
                number,
                text,
                spans,
                emphasis,
            )
        };
        if column == 1 {
            let Some(text) = row.result else {
                let open = row
                    .block
                    .is_some_and(|b| self.draft.is_open(b) && self.layout.blocks[b].start == n);
                if open && let Some(background) = self.tint(t, n, column, false) {
                    return note_cell(t, "nothing chosen yet", geometry, background);
                }
                return line(None, "", None, 0..0, row.block.is_none());
            };
            let number = self.layout.numbers[n];
            return line(
                Some(number),
                text.text(&self.draft),
                self.layout.result_spans.get().and_then(|s| s.get(number)),
                0..0,
                false,
            );
        }
        let source = column / 2;
        let ids = [row.sources.ours, row.sources.theirs];
        let values = [0, 1].map(|i| ids[i].map_or("", |id| file.sources[i].lines[id].as_str()));
        line(
            ids[source],
            values[source],
            ids[source].and_then(|id| file.sources[source].spans.get(id)),
            // A line with no counterpart is all different: its row says so.
            if row.sources.changed && ids.iter().all(Option::is_some) {
                widgets::format::changed_range(values[source], values[1 - source])
            } else {
                0..0
            },
            ids[source].is_none(),
        )
    }

    fn file_list<'a>(
        &'a self,
        t: &'a Tokens,
        around: Files<'a>,
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
    ) -> Element<'a, Message> {
        let Files {
            left: files,
            drafts,
            completed,
            ..
        } = around;
        let current = files.binary_search(&self.path).ok();
        let start = current.map_or(files.len(), |index| index + 1);
        // One conflict needs no list of its own.
        let block_count = current
            .map(|_| self.draft.len())
            .filter(|count| *count > 1)
            .unwrap_or(0);
        let list = virtual_list::virtual_list(
            FILES,
            files.len() + block_count + completed.len(),
            t.row(1.6),
            0.0,
            self.file_scroll,
            move |index| {
                if (start..start + block_count).contains(&index) {
                    return self.block_entry(t, index - start);
                }
                let index = if index < start {
                    index
                } else {
                    index - block_count
                };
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
                    return file_entry(t, path, state, shown, None, Some(restore));
                };
                let shown = Some(index) == current;
                let state = if shown { Some(self) } else { drafts.get(path) };
                let waiting = ("○", t.warning());
                let state = match state {
                    Some(state) if state.editing() => (waiting, "editing".into()),
                    Some(state) if state.draft.is_empty() => (waiting, "whole file".into()),
                    Some(state) => match state.unresolved() {
                        Some(0) => (("●", t.success()), "ready".into()),
                        Some(left) => (waiting, format!("{left} left")),
                        None => (waiting, String::new()),
                    },
                    None => (waiting, String::new()),
                };
                let press = (!shown && !self.saving).then(|| Message::OpenFile(path.clone()));
                file_entry(t, path, state, shown, press, None)
            },
            Message::FilesScrolled,
        );
        let heading = row![
            dim(t, t.title("CONFLICTED FILES")).width(Length::Fill),
            dim(t, around.progress()),
        ]
        .padding(t.pad_x(6.0));
        // Ways back, away from the button that goes on, and the one that
        // drops everything not next to those under the list.
        let mut back = column![].spacing(t.gap(4.0));
        let free = !self.saving && self.edit.is_none() && self.file.is_some();
        if let Some(operation) = snapshot.and_then(|snapshot| snapshot.state.operation()) {
            back = back.push(widgets::tip_top(
                t,
                widgets::danger_button(
                    t,
                    &format!("abort {operation}"),
                    (!self.saving).then_some(Message::Abort),
                ),
                format!("back to how things were before the {operation} ( asks first )"),
            ));
        }
        back = back.push(widgets::tip_top(
            t,
            action(
                t,
                "restore conflict",
                free.then(|| Message::Restore(self.path.clone())),
            ),
            "bring the conflict of the open file back as Git left it ( asks first )".into(),
        ));
        container(column![heading, list, back].spacing(4))
            .width(t.cols(30))
            .height(Length::Fill)
            .padding(iced::Padding {
                right: t.gap(4.0),
                ..iced::Padding::ZERO
            })
            .into()
    }

    /// A conflict of the open file, under it in the list.
    fn block_entry<'a>(&'a self, t: &'a Tokens, block: usize) -> Element<'a, Message> {
        let (mark, color) = if self.draft.is_open(block) {
            ("○", t.warning())
        } else {
            ("✓", t.success())
        };
        let row = self.layout.blocks.get(block).map_or(0, |rows| rows.start);
        let line = self.layout.numbers.get(row).map_or(0, |line| line + 1);
        let active = block == self.active;
        let label = row![
            space().width(t.cols(2)),
            widgets::glyph(t, mark, color),
            mono(t, format!("line {line}")).color(if active { t.fg } else { t.dim }),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let press = (self.edit.is_none() && !active).then_some(Message::SelectBlock(block));
        entry(t, label, false, press)
    }
}

impl Files<'_> {
    /// `1 of 3 staged`.
    fn progress(&self) -> String {
        let staged = self.completed.len();
        format!("{staged} of {} staged", staged + self.left.len())
    }
}

/// Words in place of code, where the code would start.
fn note_cell<'a>(
    t: &'a Tokens,
    words: &'a str,
    geometry: Geometry,
    background: Color,
) -> Element<'a, Message> {
    let words = dim(t, words).wrapping(Wrapping::None);
    let padding = iced::Padding {
        left: geometry.fixed(),
        ..iced::Padding::ZERO
    };
    filled(container(words).padding(padding), Some(background))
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
        .spacing(6)
        .align_y(iced::Alignment::Center);
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        names = names.push(dim(t, widgets::format::repo_path(folder)).wrapping(Wrapping::None));
    }
    let label = row![
        container(widgets::glyph(t, mark, color)).width(t.glyph_width()),
        container(names).width(Length::Fill).clip(true),
        end.unwrap_or_else(|| dim(t, state).wrapping(Wrapping::None).into()),
    ]
    .spacing(6)
    .align_y(iced::Alignment::Center);
    entry(t, label, selected, press)
}
