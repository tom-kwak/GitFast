//! Full-file comparison with choices anchored to their conflict.

use std::collections::HashMap;
use std::path::PathBuf;

use gf_git::Side;
use gf_git::conflict::Choice;
use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, text_editor};
use iced::{Element, Length};

use super::model::{Resolution, Row};
use super::{EDITOR, LIST, Message, RIGHT_LIST, State};
use crate::theme::{Tokens, style};
use crate::widgets::{self, dim, mono, virtual_list};

const FILES: &str = "conflict-files";
const BASE: &str = "conflict-base";

pub(super) fn row_height(t: &Tokens) -> f32 {
    (t.font_size * 1.6).ceil()
}

fn action<'a>(t: &'a Tokens, label: &str, message: Option<Message>) -> Element<'a, Message> {
    widgets::text_button(t, label, None, message)
}

fn cell<'a>(
    t: &'a Tokens,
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
        for (tone, text) in spans {
            push(*tone, text);
        }
    } else {
        push(crate::highlight::Tone::Plain, text);
    }
    let number = line.map_or_else(String::new, |n| (n + 1).to_string());
    let code = rich_text(pieces)
        .font(crate::platform::mono_font())
        .size(t.font_size)
        .wrapping(Wrapping::None);
    container(row![dim(t, number).width(t.cols(5)), code].spacing(3))
        .padding([0, 4])
        .width(Length::Fill)
        .clip(true)
        .into()
}

fn changed_range(a: &str, b: &str) -> std::ops::Range<usize> {
    let prefix = a
        .chars()
        .zip(b.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = a[prefix..]
        .chars()
        .rev()
        .zip(b[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    prefix..a.len() - suffix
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
        head: Option<&'a str>,
    ) -> Element<'a, Message> {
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
        let header = row![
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
            dim(
                t,
                format!(
                    "{} · {}",
                    widgets::format::count(files.len() as u64, "file"),
                    widgets::format::count(unresolved as u64, "unresolved block")
                )
            ),
            widgets::icon_button(t, "✕", t.dim, "close resolver", Message::Close),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        let previous_block = active
            .checked_sub(1)
            .filter(|_| self.edit.is_none())
            .map(Message::SelectBlock);
        let next_block = (active + 1 < block_count && self.edit.is_none())
            .then_some(Message::SelectBlock(active + 1));
        let navigation = row![
            action(
                t,
                "Full comparison",
                (self.preview && self.edit.is_none()).then_some(Message::Preview(false))
            ),
            action(
                t,
                "Result",
                (!self.preview && self.edit.is_none() && block_count > 0)
                    .then_some(Message::Preview(true))
            ),
            space().width(Length::Fill),
            widgets::tip(
                t,
                action(t, "‹", previous_block),
                "previous conflict ( [ )".into()
            ),
            dim(
                t,
                format!(
                    "Conflict {} / {}",
                    usize::from(block_count > 0) + active,
                    block_count
                )
            ),
            widgets::tip(t, action(t, "›", next_block), "next conflict ( ] )".into()),
            action(t, "next unresolved", next_unresolved),
        ]
        .spacing(4)
        .align_y(iced::Alignment::Center);

        let content = if self.loading && self.file.is_none() {
            widgets::empty_hint(t, "reading conflict…")
        } else if let Some(file) = self.file.as_ref().filter(|file| !file.blocks.is_empty()) {
            let columns = if self.preview {
                row![mono(t, "Merged file")]
            } else {
                let names = self.side_names(self.active, head);
                let names = [0, 1].map(|i| {
                    if file.sources[i].projected {
                        format!("{} · worktree version", names[i])
                    } else {
                        names[i].to_owned()
                    }
                });
                row![
                    mono(t, names[0].clone()).width(Length::Fill),
                    divider(t),
                    mono(t, names[1].clone()).width(Length::Fill)
                ]
            }
            .height(row_height(t));
            let width = t.cols(
                file.width
                    .max(if self.preview { self.result_width } else { 0 })
                    + 8,
            );
            let pane = |side| {
                virtual_list::virtual_list(
                    if side == 0 { LIST } else { RIGHT_LIST },
                    self.layout.rows.len(),
                    row_height(t),
                    width,
                    self.scroll,
                    move |i| self.code_row(t, i, head, side),
                    move |pos| Message::Scrolled(side, pos),
                )
            };
            let rows = if self.preview {
                pane(0)
            } else {
                row![pane(0), divider(t), pane(1)]
                    .height(Length::Fill)
                    .into()
            };
            let mut content = column![columns, rows].spacing(4);
            if let Some(editor) = &self.edit {
                content = content.push(column![
                    mono(t, format!("Edit conflict {}", self.active + 1)),
                    text_editor(editor)
                        .id(EDITOR)
                        .font(crate::platform::mono_font())
                        .size(t.font_size)
                        .height(row_height(t) * 6.0)
                        .wrapping(Wrapping::None)
                        .on_action(Message::EditAction)
                        .style(style::text_area(t))
                        .highlight_with::<crate::highlight::editor::Editor>(
                            (self.path.clone(), t.clone()),
                            |color, _| iced::advanced::text::highlighter::Format {
                                color: Some(*color),
                                font: None
                            }
                        ),
                    row![
                        action(t, "use edited block", Some(Message::AcceptEdit)),
                        action(t, "cancel", Some(Message::CancelEdit))
                    ]
                ]);
            }
            if self.block_actions
                && self.edit.is_none()
                && !self.changed
                && !self.resolved_on_disk
                && !self.saving
            {
                let mut options = row![
                    dim(t, format!("Conflict {}", active + 1)),
                    action(
                        t,
                        "ours + theirs",
                        Some(Message::Choose(active, Choice::Both))
                    ),
                    action(
                        t,
                        "theirs + ours",
                        Some(Message::Choose(active, Choice::BothTheirsFirst))
                    )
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
                if !self.preview
                    && self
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
                let body = virtual_list::virtual_list(
                    BASE,
                    lines.len(),
                    row_height(t),
                    0.0,
                    self.base_scroll,
                    |i| mono(t, lines[i].as_str()).into(),
                    Message::BaseScrolled,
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
        } else if self.resolved_on_disk {
            "✓ file resolved".into()
        } else if self.saving {
            "saving and staging…".into()
        } else if self.changed {
            "file changed on disk · draft kept".into()
        } else if let Some(error) = &self.refresh_error {
            error.clone()
        } else if self.edit.is_some() {
            "confirm your edit for this block".into()
        } else if unresolved > 0 {
            format!(
                "{} left",
                widgets::format::count(unresolved as u64, "unresolved block")
            )
        } else if block_count > 0 {
            "all conflicts chosen · save and stage this file".into()
        } else {
            "resolve the file using the available file actions".into()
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
        let mut footer = row![
            dim(t, note).width(Length::Fill),
            action(
                t,
                "save & stage",
                self.can_apply().then_some(Message::Apply)
            ),
        ]
        .spacing(4)
        .align_y(iced::Alignment::Center);
        if self.changed {
            footer = footer.push(action(
                t,
                "discard draft & reload",
                (!self.saving).then_some(Message::Reload),
            ));
        }
        if !self.resolved_on_disk && block_count > 0 {
            footer = footer.push(action(
                t,
                if self.file_actions {
                    "hide file actions"
                } else {
                    "file actions"
                },
                Some(Message::ToggleFileActions),
            ));
        }
        let mut frame = column![header];
        if block_count > 0 {
            frame = frame.push(navigation);
        }
        let mut body = frame
            .push(body)
            .push(footer)
            .spacing(4)
            .height(Length::Fill);
        if !self.resolved_on_disk && (self.file_actions || block_count == 0) {
            let mut actions = row![].spacing(4);
            for (label, message) in [
                ("whole file: ours", take(Side::Ours, 1)),
                ("whole file: theirs", take(Side::Theirs, 2)),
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

    fn code_row<'a>(
        &'a self,
        t: &'a Tokens,
        n: usize,
        head: Option<&'a str>,
        i: usize,
    ) -> Element<'a, Message> {
        let Some(file) = &self.file else {
            return space().into();
        };
        let can_edit =
            self.edit.is_none() && !self.saving && !self.changed && !self.resolved_on_disk;
        match &self.layout.rows[n] {
            Row::Source(pair) => {
                let ids = [pair.ours, pair.theirs];
                let values =
                    [0, 1].map(|i| ids[i].map_or("", |id| file.sources[i].lines[id].as_str()));

                cell(
                    t,
                    ids[i],
                    values[i],
                    ids[i].and_then(|id| file.sources[i].spans.get(id)),
                    if pair.changed {
                        changed_range(values[i], values[1 - i])
                    } else {
                        0..0
                    },
                )
            }
            Row::Heading(block) => {
                let block = *block;
                let names = self.side_names(block, head);
                let label = match self.resolutions[block].as_ref() {
                    None => "○ unresolved",
                    Some(Resolution::Side(Choice::Ours)) => names[0],
                    Some(Resolution::Side(Choice::Theirs)) => names[1],
                    Some(Resolution::Edited(_)) => "✓ edited",
                    Some(Resolution::Side(Choice::Both)) => "ours + theirs",
                    Some(Resolution::Side(Choice::BothTheirsFirst)) => "theirs + ours",
                    Some(Resolution::Side(Choice::Base)) => "base",
                };
                let marker = if self.active == block { "› " } else { "" };
                let heading = format!("{marker}Conflict {} · {label}", block + 1);
                if !self.preview && i == 0 {
                    return if self.active == block {
                        widgets::colored(t, heading, t.accent()).into()
                    } else {
                        action(
                            t,
                            &heading,
                            self.edit.is_none().then_some(Message::SelectBlock(block)),
                        )
                    };
                }
                let mut tools = row![].spacing(4);
                if self.preview {
                    tools = tools.push(mono(t, heading));
                }
                tools
                    .push(
                        row![
                            action(t, "edit", can_edit.then_some(Message::EditBlock(block))),
                            action(
                                t,
                                "undo",
                                (can_edit && !self.history[block].is_empty())
                                    .then_some(Message::UndoBlock(block))
                            ),
                            action(t, "options", can_edit.then_some(Message::Options(block)))
                        ]
                        .spacing(4),
                    )
                    .into()
            }
            Row::Actions(block) => {
                let block = *block;
                if self.preview {
                    return dim(
                        t,
                        if self.resolutions[block].is_none() {
                            "Choose a version in Full comparison or edit here"
                        } else if self.result[block].is_empty() {
                            "Block removed"
                        } else {
                            ""
                        },
                    )
                    .into();
                }
                let names = self.side_names(block, head);

                let choice = [Choice::Ours, Choice::Theirs][i];
                let selected = self.resolutions[block] == Some(Resolution::Side(choice));
                let label = if selected {
                    format!("✓ {}", names[i])
                } else {
                    format!("Use {}", names[i])
                };
                container(action(
                    t,
                    &label,
                    (can_edit && !selected).then_some(Message::Choose(block, choice)),
                ))
                .width(Length::Fill)
                .into()
            }
            Row::Common { segment, line } => cell(
                t,
                Some(self.layout.numbers[n]),
                &file.common[*segment][*line],
                self.layout
                    .result_spans
                    .get()
                    .and_then(|s| s.get(self.layout.numbers[n])),
                0..0,
            ),
            Row::Result { block, line } => cell(
                t,
                Some(self.layout.numbers[n]),
                &self.result[*block][*line],
                self.layout
                    .result_spans
                    .get()
                    .and_then(|s| s.get(self.layout.numbers[n])),
                0..0,
            ),
        }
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
                    let mark = if self.resolutions[i].is_some() {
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

#[cfg(test)]
mod tests {
    use super::changed_range;

    #[test]
    fn inline_change_ranges_respect_utf8_and_empty_sides() {
        let before = "let 한도 = 이전값;";
        let after = "let 한도 = 새값;";
        assert_eq!(&before[changed_range(before, after)], "이전");
        assert_eq!(&after[changed_range(after, before)], "새");
        assert_eq!(changed_range("", "removed"), 0..0);
    }
}
