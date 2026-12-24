//! Full-file comparison with choices anchored to their conflict.

use std::collections::HashMap;
use std::path::PathBuf;

use gf_git::Side;
use gf_git::conflict::Choice;
use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, text_editor};
use iced::{Color, Element, Length};

use super::model::Resolution;
use super::{EDITOR, LIST, Message, RAILS, State};
use crate::theme::{Tokens, style};
use crate::widgets::withhold::withhold;
use crate::widgets::{self, dim, mono, shift, virtual_list};

const FILES: &str = "conflict-files";
const BASE: &str = "conflict-base";

pub(super) fn row_height(t: &Tokens) -> f32 {
    (t.font_size * 1.6).ceil()
}

fn action<'a>(t: &'a Tokens, label: &str, message: Option<Message>) -> Element<'a, Message> {
    widgets::text_button(t, label, None, message)
}

/// Shared widths of the comparison: line numbers, the action gutter of
/// each column, and each column's code.
#[derive(Debug, Clone, Copy)]
struct Geometry {
    gutter: f32,
    marks: [f32; 3],
    content: [f32; 3],
}

impl Geometry {
    /// Line numbers, actions and padding stay put; only the code pans.
    fn fixed(&self, column: usize) -> f32 {
        self.gutter + self.marks[column] + 3.0 * 2.0 + 8.0
    }

    fn columns(&self, pan: [f32; 3]) -> [shift::Column; 3] {
        [0, 1, 2].map(|i| shift::Column {
            portion: PORTIONS[i],
            fixed: self.fixed(i),
            content: self.content[i],
            offset: pan[i],
        })
    }
}

/// How one code cell is drawn.
struct Line<'a> {
    column: usize,
    gutter: f32,
    content: f32,
    pan: f32,
    background: Option<Color>,
    /// Actions beside the line numbers, on the side facing the result.
    marks: Element<'a, Message>,
    marks_width: f32,
}

fn cell<'a>(
    t: &'a Tokens,
    layout: Line<'a>,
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
                    token = token
                        .underline(true)
                        .background(style::tint(t.bg, t.warning(), 0.16));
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
    let number: Element<'a, Message> = dim(t, number)
        .width(layout.gutter)
        .align_x(iced::alignment::Horizontal::Right)
        .into();
    let code = shift::shift(
        container(code)
            .height(Length::Fill)
            .align_y(iced::Alignment::Center),
        layout.pan,
        0.0,
        Some(layout.content),
    );
    let marks: Element<'a, Message> = container(layout.marks)
        .width(layout.marks_width)
        .height(Length::Fill)
        .align_y(iced::Alignment::Center)
        .into();
    // The actions sit on the side that faces the result.
    let parts = match layout.column {
        0 => row![number, code, marks],
        1 => row![number, marks, code],
        _ => row![marks, number, code],
    };
    let background = layout.background;
    container(parts.spacing(3))
        .padding([0, 4])
        .width(Length::Fill)
        .height(Length::Fill)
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
        Resolution::Side(Choice::Base) | Resolution::Edited(_) => [false, false],
    }
}

/// A one-character button for the action gutters.
fn glyph<'a>(
    t: &'a Tokens,
    glyph: &'a str,
    color: Color,
    hint: String,
    message: Option<Message>,
) -> Element<'a, Message> {
    let color = if message.is_some() { color } else { t.dim };
    widgets::tip(
        t,
        iced::widget::button(widgets::colored(t, glyph, color))
            .padding([0, 1])
            .style(style::glyph_button(t, color))
            .on_press_maybe(message),
        hint,
    )
}

/// Column widths: the result gets a little more room than each side.
pub(super) const PORTIONS: [u16; 3] = [3, 4, 3];
/// Height of each column's horizontal scrollbar.
const RAIL: f32 = 12.0;

fn title<'a>(t: &'a Tokens, content: Element<'a, Message>, portion: u16) -> Element<'a, Message> {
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

fn code_rail() -> iced::widget::scrollable::Scrollbar {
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

impl State {
    pub fn view<'a>(
        &'a self,
        t: &'a Tokens,
        files: &'a [PathBuf],
        drafts: &'a HashMap<PathBuf, Self>,
        completed: &'a [PathBuf],
        snapshot: Option<&'a crate::repo_tab::Snapshot>,
        finish: Option<&'a str>,
    ) -> Element<'a, Message> {
        let head = snapshot.and_then(|snapshot| {
            let head = &snapshot.status.head;
            head.branch
                .as_deref()
                .or_else(|| head.oid.as_ref().map(|oid| oid.short()))
        });
        let rebase = snapshot.and_then(|snapshot| match &snapshot.state {
            gf_git::RepoState::Rebasing { branch, .. } => Some(branch.as_deref()),
            _ => None,
        });
        // Every conflict is staged and an operation waits for it.
        let finish = finish.filter(|_| self.resolved_on_disk && files.is_empty());
        let active = self.active;
        let block_count = self.resolutions.len();
        let another = files.len() > 1 || files.first().is_some_and(|file| *file != self.path);
        let unresolved = self.unresolved().unwrap_or(0);
        let next_unresolved = ((another
            || unresolved
                > usize::from(self.resolutions.get(active).is_some_and(Option::is_none)))
            && self.edit.is_none())
        .then_some(Message::NextUnresolved);
        let have_base = self.file.as_ref().is_some_and(|file| {
            file.original.sources[0].is_some()
                || file.block(active).is_some_and(|block| block.base.is_some())
        });
        let previous_block = active
            .checked_sub(1)
            .filter(|_| self.edit.is_none())
            .map(Message::SelectBlock);
        let next_block = (active + 1 < block_count && self.edit.is_none())
            .then_some(Message::SelectBlock(active + 1));
        let mut header = row![
            action(
                t,
                if self.show_files {
                    "hide files"
                } else {
                    "files"
                },
                Some(Message::ToggleFiles)
            ),
            mono(t, widgets::format::repo_path(&self.path))
                .wrapping(Wrapping::None)
                .width(Length::Fill),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        if block_count > 0 {
            header = header
                .push(widgets::tip(
                    t,
                    action(t, "‹", previous_block),
                    "previous conflict ( [ )".into(),
                ))
                .push(dim(
                    t,
                    format!(
                        "Conflict {} / {}",
                        usize::from(block_count > 0) + active,
                        block_count
                    ),
                ))
                .push(widgets::tip(
                    t,
                    action(t, "›", next_block),
                    "next conflict ( ] )".into(),
                ))
                .push(action(t, "next unresolved", next_unresolved));
        }
        let files_left = widgets::format::count(files.len() as u64, "file");
        let header = header
            .push(dim(t, format!("{files_left} left to stage")))
            .push(widgets::icon_button(
                t,
                "✕",
                t.dim,
                "close resolver",
                Message::Close,
            ));

        let content = if self.loading && self.file.is_none() {
            widgets::empty_hint(t, "reading conflict…")
        } else if let Some(file) = self.file.as_ref().filter(|file| !file.blocks.is_empty()) {
            let names = self.side_names(self.active, head);
            let names = [0, 1].map(|i| {
                let mut label = match (rebase, i) {
                    (Some(_), 0) => format!("Rebased so far · {}", names[i]),
                    (Some(Some(branch)), _) => format!("Replaying {branch} · {}", names[i]),
                    (Some(None), _) => format!("Replaying commit · {}", names[i]),
                    _ => names[i].to_owned(),
                };
                if file.sources[i].projected {
                    label.push_str(" · worktree version");
                }
                label
            });
            let geometry = self.geometry(t, file);
            let columns = geometry.columns(self.pan);
            let list = virtual_list::virtual_column(
                LIST,
                self.layout.rows.len(),
                row_height(t),
                self.scroll,
                move |n| self.code_row(t, n, head, geometry),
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
            let titles = row![
                title(t, mono(t, names[0].clone()).into(), PORTIONS[0]),
                divider(t),
                title(t, self.result_title(t, head), PORTIONS[1]),
                divider(t),
                title(t, mono(t, names[1].clone()).into(), PORTIONS[2]),
            ]
            // The result's title has buttons, taller than a line of code.
            .height(if t.look.neutral_controls {
                t.row(1.9)
            } else {
                row_height(t)
            });
            let mut content = column![titles, column![list, rails].height(Length::Fill)].spacing(2);
            if self.block_actions && self.can_edit_block() {
                let mut options = row![
                    dim(t, format!("Conflict {}", active + 1)),
                    action(t, "edit", Some(Message::Edit)),
                    action(t, "undo", self.has_history(active).then_some(Message::Undo)),
                ];
                if have_base {
                    options = options.push(action(
                        t,
                        if self.show_base {
                            "hide base"
                        } else {
                            "view base"
                        },
                        Some(Message::ToggleBase),
                    ));
                    if file.block(active).is_some_and(|b| b.base.is_some()) {
                        options = options.push(action(
                            t,
                            "use base",
                            Some(Message::Choose(active, Choice::Base)),
                        ));
                    }
                }
                if self
                    .layout
                    .differences
                    .get(active)
                    .is_some_and(|d| d.len() > 1)
                {
                    let last = self.layout.differences[active].len() - 1;
                    options = options
                        .push(action(
                            t,
                            "‹ difference",
                            (self.difference != Some(0)).then_some(Message::Difference(true)),
                        ))
                        .push(action(
                            t,
                            "difference ›",
                            (self.difference != Some(last)).then_some(Message::Difference(false)),
                        ));
                }
                content = content.push(options);
            }
            if self.block_actions && self.show_base && have_base {
                let section = file
                    .blocks
                    .get(active)
                    .filter(|block| !block.base.is_empty());
                let lines = section.map_or(file.base.as_slice(), |block| &block.base);
                let body = virtual_list::virtual_list_with_rail(
                    BASE,
                    lines.len(),
                    row_height(t),
                    t.cols(section.map_or(file.base_width, |block| block.base_width) + 1),
                    self.base_scroll,
                    |i| {
                        widgets::code(t, widgets::format::code_line(&lines[i]))
                            .wrapping(Wrapping::None)
                            .into()
                    },
                    Message::BaseScrolled,
                    code_rail(),
                );
                content = content.push(column![
                    dim(
                        t,
                        if section.is_some() {
                            "BASE · current block"
                        } else {
                            "BASE · full file"
                        }
                    ),
                    container(body).height(Length::Fixed(row_height(t) * 6.0)),
                ]);
            }
            content.height(Length::Fill).into()
        } else {
            widgets::empty_hint(
                t,
                "no editable conflict blocks · choose a whole version or stage an externally resolved file",
            )
        };
        let body: Element<'_, Message> = if self.show_files {
            let list = self.file_list(t, files, drafts, completed);
            row![list, container(content).width(Length::Fill)]
                .spacing(8)
                .height(Length::Fill)
                .into()
        } else {
            container(content).height(Length::Fill).into()
        };
        let note = if let Some(error) = &self.error {
            error.clone()
        } else if let Some(finish) = finish {
            format!("✓ all conflicts resolved · {finish} to finish")
        } else if self.resolved_on_disk {
            "✓ file resolved".into()
        } else if self.saving {
            "saving and staging…".into()
        } else if self.changed {
            "file changed on disk · draft kept".into()
        } else if let Some(error) = &self.refresh_error {
            error.clone()
        } else if self.editing_file {
            "edit the result and remove any remaining conflict markers".into()
        } else if self.edit.is_some() {
            "confirm your edit for this block".into()
        } else if let Some(side) = self.taking() {
            let name = self.side_names(active, head)[usize::from(side == Side::Theirs)];
            format!("{name}'s whole file is the result · saving takes it with Git")
        } else if self.file_edit.is_some() {
            "edited result ready to save and stage".into()
        } else if unresolved > 0 {
            format!(
                "{} left",
                widgets::format::count(unresolved as u64, "unresolved block")
            )
        } else if block_count > 0 {
            "all conflicts chosen · save and stage this file".into()
        } else {
            "resolve the file with the actions below".into()
        };
        let file = self.file.as_ref();
        let take = |side, i| {
            (!self.resolved_on_disk
                && !self.saving
                && file.is_some_and(|f| f.original.present[i])
                && self.edit.is_none())
            .then_some(Message::TakeFile(side))
        };
        let absent = file.and_then(|f| match (f.original.present[1], f.original.present[2]) {
            (false, true) => Some(Side::Ours),
            (true, false) => Some(Side::Theirs),
            _ => None,
        });
        let mut footer = row![].spacing(t.gap(4.0)).align_y(iced::Alignment::Center);
        // Taking a whole file is a shortcut around the choices: at the other
        // end from the button that finishes the file.
        if !self.resolved_on_disk && block_count > 0 {
            let names = self.side_names(active, head);
            for (i, side) in [(1, Side::Ours), (2, Side::Theirs)] {
                let name = names[i - 1];
                let shown = self.taking() == Some(side);
                let position = if i == 1 { "left" } else { "right" };
                let check = if shown { "✓ " } else { "" };
                let label = format!("{check}use entire {position} file");
                let press = take(side, i)
                    .filter(|_| self.can_edit_file() && !shown)
                    .map(|_| Message::AcceptSide(side));
                footer = footer.push(widgets::tip(
                    t,
                    action(t, &label, press),
                    format!("show {name}'s whole file as the result ( ⌘Z undoes )"),
                ));
            }
        }
        footer = footer.push(dim(t, note).width(Length::Fill));
        if self.changed {
            footer = footer.push(action(
                t,
                "discard draft & reload",
                (!self.saving).then_some(Message::Reload),
            ));
        }
        // One main button: saving the file, then going on once all are staged.
        let save = self.can_apply().then_some(Message::Apply);
        footer = match finish {
            None => footer.push(widgets::primary_button(t, "save & stage", None, save)),
            Some(finish) => {
                footer
                    .push(action(t, "save & stage", save))
                    .push(widgets::primary_button(
                        t,
                        finish,
                        Some("⏎"),
                        (!self.saving).then_some(Message::Continue),
                    ))
            }
        };
        let mut body = column![header]
            .push(body)
            .push(footer)
            .spacing(4)
            .height(Length::Fill);
        // Without blocks to choose from (a deletion, a binary file, or one
        // resolved outside gf), the whole-file actions are all there is.
        if !self.resolved_on_disk && block_count == 0 {
            let replaying = rebase
                .flatten()
                .map(|branch| format!("whole file: replaying {branch}"));
            let (ours, theirs) = if rebase.is_some() {
                (
                    "whole file: rebased so far",
                    replaying
                        .as_deref()
                        .unwrap_or("whole file: replayed commit"),
                )
            } else {
                ("whole file: ours", "whole file: theirs")
            };
            let mut actions = row![].spacing(t.gap(4.0));
            for (label, message) in [
                (ours, take(Side::Ours, 1)),
                (theirs, take(Side::Theirs, 2)),
                (
                    "keep deletion",
                    absent.filter(|_| !self.saving).map(Message::TakeFile),
                ),
                (
                    "mark resolved",
                    (self.can_mark_resolved()
                        && !self.saving
                        && !self.changed
                        && !self.has_draft())
                    .then_some(Message::MarkResolved),
                ),
            ] {
                if message.is_some() {
                    actions = actions.push(action(t, label, message));
                }
            }
            body = body.push(actions);
        }

        widgets::accent_panel(t, "RESOLVE CONFLICT".into(), t.warning(), body)
    }

    fn side_names<'a>(&'a self, block: usize, head: Option<&'a str>) -> [&'a str; 2] {
        let source = self.file.as_ref().and_then(|f| f.block(block));
        [
            source
                .map(|b| b.ours_label.as_str())
                .filter(|s| !s.is_empty() && *s != "HEAD")
                .or(head)
                .unwrap_or("Ours"),
            source
                .map(|b| b.theirs_label.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Theirs"),
        ]
    }

    /// Widths shared by every row, measured once per view.
    fn geometry(&self, t: &Tokens, file: &super::Prepared) -> Geometry {
        let mut result_width = self.file_edit.as_ref().map_or_else(
            || file.common_width.max(self.result_width),
            |edit| edit.width,
        );
        if self.edit.is_some() {
            // The result column's scrollbar also moves the editor.
            result_width = result_width.max(self.edit_width + 2);
        }
        let longest = file.sources[0]
            .lines
            .len()
            .max(file.sources[1].lines.len())
            .max(self.layout.numbers.last().map_or(0, |n| n + 1));
        let digits = longest.to_string().len().max(3);
        Geometry {
            gutter: t.cols(digits + 1),
            marks: [t.cols(2), t.cols(5), t.cols(2)],
            content: [file.sources[0].width, result_width, file.sources[1].width]
                .map(|w| t.cols(w + 2)),
        }
    }

    fn rail(&self, column: usize, geometry: shift::Column) -> Element<'_, Message> {
        iced::widget::scrollable(space().width(geometry.fixed + geometry.content).height(1))
            .id(RAILS[column])
            .direction(iced::widget::scrollable::Direction::Horizontal(code_rail()))
            .on_scroll(move |v| Message::RailScrolled(column, v.absolute_offset().x))
            .width(Length::FillPortion(PORTIONS[column]))
            .height(RAIL)
            .into()
    }

    fn result_title<'a>(&'a self, t: &'a Tokens, head: Option<&'a str>) -> Element<'a, Message> {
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
                action(
                    t,
                    "edit result",
                    self.can_edit_file().then_some(Message::EditFile),
                ),
                "edit the entire result ( f )".into(),
            ));
            if self.file_edit.is_some() && !self.resolved_on_disk {
                tools = tools.push(action(
                    t,
                    "undo result edit",
                    self.can_edit_file().then_some(Message::UndoFileEdit),
                ));
            }
            match self.taking() {
                Some(side) => {
                    let names = self.side_names(self.active, head);
                    format!(
                        "Result · {}'s file",
                        names[usize::from(side == Side::Theirs)]
                    )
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
            self.editor_top() as f32 * rh - self.scroll.offset,
            self.edit_rows as f32 * rh,
        );
        let editor = editor
            .padding(0)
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
    /// the row belongs to, green for a change Git merged on its own, and a
    /// fill where the column has no line.
    fn tint(&self, t: &Tokens, n: usize, column: usize, missing: bool) -> Option<Color> {
        let row = self.layout.rows.get(n)?;
        let mix = |color, amount| Some(style::tint(t.bg, color, amount));
        let region = match row.block {
            Some(_) if self.file_edit.is_some() => {
                if column == 1 {
                    mix(t.accent(), 0.08)
                } else {
                    None
                }
            }
            Some(b) => {
                let active = if b == self.active { 0.04 } else { 0.0 };
                match self.resolutions.get(b).and_then(Option::as_ref) {
                    None => mix(t.warning(), 0.10 + active),
                    Some(choice) => {
                        let [ours, theirs] = included(choice);
                        match column {
                            1 => mix(t.accent(), 0.08 + active),
                            0 if ours => mix(t.accent(), 0.16 + active),
                            2 if theirs => mix(t.accent(), 0.16 + active),
                            _ => None,
                        }
                    }
                }
            }
            None if row.change && !missing => mix(t.added(), 0.12),
            None => None,
        };
        if missing {
            Some(style::tint(region.unwrap_or(t.bg), t.dim, 0.10))
        } else {
            region
        }
    }

    /// The choice a side's arrow makes in `block`: that side alone, or that
    /// side after the one already taken. `None` once the side is in.
    fn arrow_choice(&self, block: usize, side: usize) -> Option<Choice> {
        let own = [Choice::Ours, Choice::Theirs][side];
        match self.resolutions.get(block)?.as_ref() {
            Some(choice) if included(choice)[side] => None,
            Some(Resolution::Side(Choice::Ours)) => Some(Choice::Both),
            Some(Resolution::Side(Choice::Theirs)) => Some(Choice::BothTheirsFirst),
            _ => Some(own),
        }
    }

    /// The gutter beside a source line: on a block's first row, the arrow
    /// that takes this side into the result.
    fn source_marks<'a>(
        &'a self,
        t: &'a Tokens,
        n: usize,
        side: usize,
        head: Option<&'a str>,
    ) -> Element<'a, Message> {
        let Some(block) = self
            .layout
            .block_at(n)
            .filter(|b| self.layout.blocks[*b].start == n)
        else {
            return space().into();
        };
        let names = self.side_names(block, head);
        let key = side + 1;
        if self.arrow_choice(block, side).is_none() {
            return glyph(
                t,
                "✓",
                t.accent(),
                format!("{} is in the result", names[side]),
                None,
            );
        }
        let choice = self.arrow_choice(block, side);
        let both = choice.is_some_and(|c| matches!(c, Choice::Both | Choice::BothTheirsFirst));
        let hint = if both {
            format!("add {} after {}", names[side], names[1 - side])
        } else {
            format!("use {} for this block ( {key} )", names[side])
        };
        glyph(
            t,
            ["»", "«"][side],
            t.accent(),
            hint,
            choice
                .filter(|_| self.can_edit_block())
                .map(|choice| Message::Choose(block, choice)),
        )
    }

    /// The result gutter on a block's first row: its state (click to
    /// select it), edit and the rest of the choices.
    fn result_marks<'a>(&'a self, t: &'a Tokens, n: usize) -> Element<'a, Message> {
        let Some(block) = self
            .layout
            .block_at(n)
            .filter(|b| self.layout.blocks[*b].start == n)
        else {
            return space().into();
        };
        let can_edit = self.can_edit_block();
        let done = self.file_edit.is_some() || self.resolutions[block].is_some();
        let state = if done { "✓" } else { "○" };
        let color = if self.active == block {
            t.accent()
        } else if done {
            t.fg
        } else {
            t.warning()
        };
        row![
            glyph(
                t,
                state,
                color,
                format!("conflict {} · select ( [ / ] )", block + 1),
                (self.edit.is_none() && self.active != block)
                    .then_some(Message::SelectBlock(block)),
            ),
            glyph(
                t,
                "✎",
                t.accent(),
                "edit this block ( e )".into(),
                can_edit.then_some(Message::EditBlock(block)),
            ),
            glyph(
                t,
                "⋯",
                t.accent(),
                "more choices: both, base, undo".into(),
                can_edit.then_some(Message::Options(block)),
            ),
        ]
        .spacing(1)
        .align_y(iced::Alignment::Center)
        .into()
    }

    fn code_row<'a>(
        &'a self,
        t: &'a Tokens,
        n: usize,
        head: Option<&'a str>,
        geometry: Geometry,
    ) -> Element<'a, Message> {
        let cells = [0, 1, 2].map(|column| {
            container(self.code_cell(t, n, head, column, geometry))
                .width(Length::FillPortion(PORTIONS[column]))
                .height(Length::Fill)
        });
        let [ours, result, theirs] = cells;
        row![ours, divider(t), result, divider(t), theirs].into()
    }

    fn code_cell<'a>(
        &'a self,
        t: &'a Tokens,
        n: usize,
        head: Option<&'a str>,
        column: usize,
        geometry: Geometry,
    ) -> Element<'a, Message> {
        let Some(file) = &self.file else {
            return space().into();
        };
        let row = self.layout.rows[n];
        let marks = match column {
            1 => self.result_marks(t, n),
            _ => self.source_marks(t, n, column / 2, head),
        };
        let line = |marks, number, text, spans, emphasis, missing| {
            cell(
                t,
                Line {
                    column,
                    gutter: geometry.gutter,
                    content: geometry.content[column],
                    pan: self.pan[column],
                    background: self.tint(t, n, column, missing),
                    marks,
                    marks_width: geometry.marks[column],
                },
                number,
                text,
                spans,
                emphasis,
            )
        };
        if column == 1 {
            let Some(text) = row.result else {
                let open = row.block.is_some_and(|b| {
                    self.file_edit.is_none()
                        && self.resolutions[b].is_none()
                        && self.layout.blocks[b].start == n
                });
                if open {
                    return line(
                        marks,
                        None,
                        "○ choose a side ( 1 / 2 ) or edit it ( e )",
                        None,
                        0..0,
                        false,
                    );
                }
                return line(marks, None, "", None, 0..0, row.block.is_none());
            };
            let number = self.layout.numbers[n];
            return line(
                marks,
                Some(number),
                text.text(&self.layout, file, &self.result),
                self.layout.result_spans.get().and_then(|s| s.get(number)),
                0..0,
                false,
            );
        }
        let source = column / 2;
        let ids = [row.sources.ours, row.sources.theirs];
        let values = [0, 1].map(|i| ids[i].map_or("", |id| file.sources[i].lines[id].as_str()));
        line(
            marks,
            ids[source],
            values[source],
            ids[source].and_then(|id| file.sources[source].spans.get(id)),
            if row.sources.changed {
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
        files: &'a [PathBuf],
        drafts: &'a HashMap<PathBuf, Self>,
        completed: &'a [PathBuf],
    ) -> Element<'a, Message> {
        let current = files.binary_search(&self.path).ok();
        let start = current.map_or(files.len(), |index| index + 1);
        let block_count = current.map_or(0, |_| self.resolutions.len());
        let sections = virtual_list::virtual_list(
            FILES,
            files.len() + block_count + completed.len(),
            row_height(t),
            0.0,
            self.file_scroll,
            move |index| {
                if (start..start + block_count).contains(&index) {
                    let i = index - start;
                    let Some(block) = self.file.as_ref().and_then(|file| file.blocks.get(i)) else {
                        return space().into();
                    };
                    let mark = if self.file_edit.is_some() || self.resolutions[i].is_some() {
                        "✓"
                    } else {
                        "○"
                    };
                    return action(
                        t,
                        &format!("  {mark} line {}", block.line),
                        (self.edit.is_none() && self.active != i)
                            .then_some(Message::SelectBlock(i)),
                    );
                }
                let file_index = if index < start {
                    index
                } else {
                    index - block_count
                };
                if let Some(path) = files.get(file_index) {
                    let selected = Some(file_index) == current;
                    let state = if selected {
                        Some(self)
                    } else {
                        drafts.get(path)
                    };
                    let count = state
                        .and_then(Self::unresolved)
                        .map_or_else(String::new, |n| format!(" · {n}"));
                    return action(
                        t,
                        &format!(
                            "{}{}{}",
                            if selected { "› " } else { "  " },
                            widgets::format::repo_path(path),
                            count
                        ),
                        (!selected && !self.saving).then(|| Message::OpenFile(path.clone())),
                    );
                }
                let path = &completed[file_index - files.len()];
                dim(t, format!("✓ {}", widgets::format::repo_path(path))).into()
            },
            Message::FilesScrolled,
        );
        container(column![dim(t, "CONFLICTED FILES"), sections].spacing(4))
            .width(Length::Fixed(t.cols(29)))
            .height(Length::Fill)
            .into()
    }
}
