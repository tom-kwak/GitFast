//! The file being edited: line numbers beside an editor as tall as the
//! file, in one scrollable (see `edit` for why), and what its keys do.

use std::sync::Arc;

use gf_core::GfError;
use gf_git::{FileVersion, Repository};
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::text_editor::{self, Action, Binding, Motion};
use iced::widget::{Column, Stack, column, container, responsive, row, scrollable, space};
use iced::{Color, Element, Length, Task};

use super::edit::{self, Draft};
use super::{Message, Output, Pane, State, blame, load, row_height};
use crate::feature::Update;
use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::file_search;
use crate::widgets::shift;
use crate::widgets::virtual_list::{SCROLLBAR, ScrollPos};
use crate::widgets::withhold::withhold;
use crate::widgets::{self, colored, dim};

/// What an unsaved edit is in the way of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leave {
    /// Back to viewing the file.
    View,
    /// Close the viewer.
    Close,
    /// Read the file again.
    Reload,
    /// Find in Files, for this text.
    FindInFiles(Option<String>),
}

impl State {
    /// The file on screen is one that can be changed: a regular text file
    /// of the work tree, not a comparison.
    pub fn can_edit(&self) -> bool {
        self.version == FileVersion::WorkTree
            && self.comparison_labels.is_none()
            && self.code().is_some_and(|code| code.regular)
    }

    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Edits that are not in the file yet.
    pub fn unsaved(&self) -> bool {
        self.edit.as_ref().is_some_and(|draft| draft.dirty())
    }

    pub fn request(&self) -> u64 {
        self.request
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Opens the editor where the file is scrolled to, the cursor at the
    /// match or selection in view (else on the first line in view).
    pub fn start_edit(&mut self, t: &Tokens) -> Result<Task<Message>, &'static str> {
        if self.edit.is_some() || !self.can_edit() {
            return Ok(Task::none());
        }
        let Some(code) = self.code() else {
            return Ok(Task::none());
        };
        let rh = row_height(t);
        #[allow(clippy::cast_precision_loss)]
        let in_view = |line: usize| {
            let y = line as f32 * rh;
            y >= self.scroll.offset
                && (self.scroll.height <= 0.0 || y + rh <= self.scroll.offset + self.scroll.height)
        };
        let hit = self
            .find
            .active_match()
            .map(|hit| (hit.row as usize, hit.range().start));
        let selected = (self.anchor != self.head).then(|| self.selection().start);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let top = (self.scroll.offset / rh).ceil() as usize;
        let (line, column) = [selected, hit]
            .into_iter()
            .flatten()
            .find(|(line, _)| in_view(*line))
            .unwrap_or((top, 0));
        let mut draft = Draft::new(&code.text, line, column)?;
        draft.scroll = ScrollPos {
            across: 0.0,
            ..self.scroll
        };
        let offset = self.scroll.offset;
        self.edit = Some(Box::new(draft));
        self.find.close();
        self.reveal = None;
        self.blame = blame::Blame::default();
        Ok(Task::batch([
            nav::scroll_y(self.place.edit_list(), offset),
            operation::focus(self.place.editor()),
        ]))
    }

    /// Back to viewing the file, read again when it was written (or
    /// `reload`: it changed on disk).
    pub fn stop_edit(&mut self, repo: Option<Repository>, reload: bool) -> Task<Message> {
        let Some(draft) = self.edit.take() else {
            return Task::none();
        };
        self.find.close();
        self.clear_selection();
        self.leave_next = None;
        self.scroll = ScrollPos {
            across: 0.0,
            ..draft.scroll
        };
        let shown = nav::scroll_y(self.place.list(), draft.scroll.offset);
        // What is being written is read once it is (`read_again`).
        let due = (draft.saved || reload) && self.saving.is_none();
        let Some(repo) = repo.filter(|_| due) else {
            return shown;
        };
        Task::batch([shown, self.read_again(repo)])
    }

    /// Reads the file once more after its editor was left.
    pub fn read_again(&mut self, repo: Repository) -> Task<Message> {
        self.reading_again = true;
        let request = self.request;
        Task::perform(
            load(repo, self.path.clone(), self.version.clone(), None),
            move |result| Message::Loaded(request, result),
        )
    }

    /// What was being saved is written (or not). Returns where to go now,
    /// if that waited for it.
    pub fn saved(&mut self, result: Result<(), GfError>) -> Option<Leave> {
        let next = self.leave_next.take();
        // Also with the editor left: the next save would wait for it.
        let saving = self.saving.take();
        let draft = self.edit.as_mut()?;
        match (result, saving) {
            (Ok(()), Some(text)) => {
                draft.written(&text);
                next
            }
            (Ok(()), None) => None,
            (Err(error), _) => {
                draft.failed(error);
                None
            }
        }
    }

    /// Whether leaving can wait for the save under way, which writes
    /// everything typed.
    pub fn leave_once_saved(&mut self, leave: &Leave) -> bool {
        let (Some(draft), Some(text)) = (&self.edit, &self.saving) else {
            return false;
        };
        let all = *draft.result() == **text;
        if all {
            self.leave_next = Some(leave.clone());
        }
        all
    }

    pub(super) fn restore_edit_scroll(&self) -> Task<Message> {
        let offset = self.edit.as_ref().map_or(0.0, |draft| draft.scroll.offset);
        nav::scroll_y(self.place.edit_list(), offset)
    }

    pub fn focus_editor(&self) -> Task<Message> {
        if self.edit.is_some() {
            operation::focus(self.place.editor())
        } else {
            Task::none()
        }
    }

    /// The keys to what had them: the search while it is open.
    pub fn focus_field(&self) -> Task<Message> {
        if self.find_is_open() {
            operation::focus(self.place.find_field())
        } else {
            self.focus_editor()
        }
    }

    /// Scrolls just enough to show the cursor.
    pub fn reveal_cursor(&self, t: &Tokens) -> Task<Message> {
        let Some(draft) = &self.edit else {
            return Task::none();
        };
        let (line, column) = draft.cursor();
        file_search::reveal_place(
            self.place.edit_list(),
            t.cols(column.saturating_sub(4))..t.cols(column + 4),
            line,
            row_height(t),
        )
    }

    /// The search match picked while editing: selected and in view.
    pub fn pick_match(&mut self, t: &Tokens) -> Task<Message> {
        let Some(hit) = self.find.active_match().copied() else {
            return Task::none();
        };
        if let Some(draft) = &mut self.edit {
            draft.select(hit.row as usize, hit.range());
        }
        self.reveal_cursor(t)
    }

    /// Scroll keys while the editor does not have the keys.
    pub(super) fn edit_scroll_key(&self, key: Key, t: &Tokens) -> Task<Message> {
        let line = row_height(t);
        let page = self
            .edit
            .as_ref()
            .map_or(line, |draft| (draft.scroll.height - line).max(line));
        match key {
            Key::Up => nav::scroll_by(self.place.edit_list(), -line),
            Key::Down => nav::scroll_by(self.place.edit_list(), line),
            Key::PageUp => nav::scroll_by(self.place.edit_list(), -page),
            Key::PageDown => nav::scroll_by(self.place.edit_list(), page),
            _ => Task::none(),
        }
    }

    pub(super) fn update_edit(&mut self, message: EditMessage) -> Update<Message, Output> {
        let Some(draft) = self.edit.as_mut() else {
            return Update::none();
        };
        let changed = match message {
            EditMessage::Act(action) => draft.perform(action),
            EditMessage::Enter => draft.enter(),
            EditMessage::Tab { back } => draft.tab(back),
            EditMessage::Undo => draft.step(false),
            EditMessage::Redo => draft.step(true),
            EditMessage::Page { back, select, rows } => {
                let motion = if back { Motion::Up } else { Motion::Down };
                for _ in 0..rows {
                    draft.perform(if select {
                        Action::Select(motion)
                    } else {
                        Action::Move(motion)
                    });
                }
                false
            }
            EditMessage::Scrolled(scroll) => {
                draft.scroll = scroll;
                return Update::none();
            }
            EditMessage::Wheel(delta) => {
                let (dx, dy) = shift::pixels(delta);
                return Update::task(operation::scroll_by(
                    self.place.edit_list(),
                    AbsoluteOffset { x: -dx, y: -dy },
                ));
            }
            EditMessage::Save => {
                if !draft.dirty() || self.saving.is_some() {
                    return Update::none();
                }
                let text: Arc<str> = draft.result().into();
                draft.saving = true;
                draft.error = None;
                let expected = draft.disk().clone();
                self.saving = Some(text.clone());
                return Update::output(Output::Save { expected, text });
            }
            EditMessage::CopyAll => {
                return Update::output(Output::Copy(draft.result().into_owned()));
            }
        };
        let search = if changed && self.find.is_open() {
            self.search_again()
        } else {
            Task::none()
        };
        Update {
            task: search,
            output: Some(Output::RevealCursor),
        }
    }

    pub(super) fn edit_actions<'a>(&'a self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        let draft = self.edit.as_ref()?;
        let state = if draft.saving {
            dim(t, "saving…")
        } else if draft.dirty() {
            colored(t, "● unsaved", t.warning())
        } else if draft.saved {
            dim(t, "saved")
        } else {
            dim(t, "no changes")
        };
        let save = (draft.dirty() && !draft.saving).then_some(Message::Edit(EditMessage::Save));
        Some(
            row![
                state,
                widgets::tip(
                    t,
                    widgets::primary_button(t, "save", Some("⌘S"), save),
                    "write the file; it is not staged".into(),
                ),
                widgets::tip(
                    t,
                    widgets::text_button(t, "done", Some("Esc"), Some(Message::Leave(Leave::View))),
                    "back to viewing the file".into(),
                ),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center)
            .into(),
        )
    }

    /// Why the last save failed and what to do.
    pub(super) fn edit_error<'a>(&'a self, t: &'a Tokens) -> Option<Element<'a, Message>> {
        let draft = self.edit.as_ref()?;
        let error = draft.error.as_ref()?;
        let mut line = row![
            colored(t, format!("not saved: {error}"), t.error()).width(Length::Fill),
            widgets::text_button(
                t,
                "copy my text",
                None,
                Some(Message::Edit(EditMessage::CopyAll))
            ),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center);
        if matches!(error, GfError::ChangedOnDisk) {
            line = line.push(widgets::text_button(
                t,
                "reload",
                None,
                Some(Message::Leave(Leave::Reload)),
            ));
        }
        Some(line.into())
    }

    pub(super) fn editor<'a>(&'a self, t: &'a Tokens, draft: &'a Draft) -> Element<'a, Message> {
        let rh = row_height(t);
        let lines = draft.content.line_count();
        let digits = lines.to_string().len().max(3);
        let gutter = t.cols(digits + 3);
        responsive(move |size| {
            // One spare line, so the last one is not against the edge.
            #[allow(clippy::cast_precision_loss)]
            let height = ((lines + 1) as f32 * rh).max(size.height - SCROLLBAR);
            let width = t
                .cols(draft.widest + 4)
                .max(size.width - gutter - SCROLLBAR);
            let text = Stack::new()
                .width(Length::Fixed(width))
                .height(Length::Fixed(height))
                .push(self.marks(t, draft))
                .push(shift::wheel(self.text_editor(t, draft, height), |delta| {
                    Message::Edit(EditMessage::Wheel(delta))
                }));
            row![
                numbers(t, draft, lines, digits, gutter),
                scrollable(text)
                    .id(self.place.edit_list())
                    .direction(scrollable::Direction::Both {
                        vertical: scrollable::Scrollbar::new().width(6).scroller_width(6),
                        horizontal: scrollable::Scrollbar::new().width(6).scroller_width(6),
                    })
                    .on_scroll(|v| {
                        Message::Edit(EditMessage::Scrolled(ScrollPos::from_viewport(v)))
                    })
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .into()
        })
        .into()
    }

    fn text_editor<'a>(
        &'a self,
        t: &'a Tokens,
        draft: &'a Draft,
        height: f32,
    ) -> Element<'a, Message> {
        let rh = row_height(t);
        let lines = draft.content.line_count();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let page = ((draft.scroll.height / rh) as usize).max(2) - 1;
        let selected = draft.content.cursor().selection.is_some();
        let editor = text_editor::TextEditor::new(&draft.content)
            .id(self.place.editor())
            .font(crate::platform::mono_font())
            .size(t.font_size)
            .line_height(LineHeight::Absolute(rh.into()))
            .wrapping(Wrapping::None)
            .padding(0)
            .height(Length::Fixed(height))
            .on_action(|action| Message::Edit(EditMessage::Act(action)))
            .key_binding(move |key| binding(key, page, selected))
            .style(move |theme, status| text_editor::Style {
                // The search matches are drawn under the text.
                background: Color::TRANSPARENT.into(),
                border: iced::Border::default(),
                ..style::text_area(t)(theme, status)
            })
            .highlight_with::<crate::highlight::editor::Editor>(
                crate::highlight::editor::Settings {
                    path: self.path.clone(),
                    tokens: t.clone(),
                    view: draft.scroll.visible(lines, rh),
                    lines,
                },
                |color, _| iced::advanced::text::highlighter::Format {
                    color: Some(*color),
                    font: None,
                },
            );
        withhold(editor)
    }

    /// The search matches in view, drawn under the text.
    fn marks<'a>(&'a self, t: &'a Tokens, draft: &'a Draft) -> Element<'a, Message> {
        let rh = row_height(t);
        if !self.find.has_matches() {
            return space().into();
        }
        let visible = draft.scroll.visible(draft.content.line_count(), rh);
        #[allow(clippy::cast_precision_loss)]
        let mut rows = Column::new().push(space().height(Length::Fixed(visible.start as f32 * rh)));
        for index in visible {
            let mut cells = row![].height(Length::Fixed(rh));
            if let Some(line) = draft.content.line(index) {
                let mut at = 0;
                for (range, active) in self.find.row_hits(index, Pane::After) {
                    let column = |byte| line.text.get(..byte).map(edit::columns);
                    let (Some(from), Some(to)) = (column(range.start), column(range.end)) else {
                        continue;
                    };
                    let (color, _) = t.find_match(active);
                    let strength = if active { 0.75 } else { 0.35 };
                    cells = cells
                        .push(space().width(Length::Fixed(t.cols(from.saturating_sub(at)))))
                        .push(
                            container(space())
                                .width(Length::Fixed(t.cols(to.saturating_sub(from))))
                                .height(Length::Fill)
                                .style(move |_| {
                                    container::Style::default()
                                        .background(style::tint(t.bg, color, strength))
                                }),
                        );
                    at = to;
                }
            }
            rows = rows.push(cells);
        }
        rows.into()
    }
}

/// What the editor asks for.
#[derive(Debug, Clone)]
pub enum EditMessage {
    Act(Action),
    /// ⏎: a new line with this one's indentation.
    Enter,
    Tab {
        back: bool,
    },
    /// PgUp / PgDn: a page is what is in view, not the editor's height.
    Page {
        back: bool,
        select: bool,
        rows: usize,
    },
    Undo,
    Redo,
    Scrolled(ScrollPos),
    Wheel(iced::mouse::ScrollDelta),
    Save,
    /// All of the edited text, to keep it when it cannot be saved.
    CopyAll,
}

/// The line numbers, moved along with the text beside them.
fn numbers<'a>(
    t: &'a Tokens,
    draft: &'a Draft,
    lines: usize,
    digits: usize,
    width: f32,
) -> Element<'a, Message> {
    let rh = row_height(t);
    let current = draft.cursor().0;
    let visible = draft.scroll.visible(lines, rh);
    #[allow(clippy::cast_precision_loss)]
    let (top, height) = (
        visible.start as f32 * rh - draft.scroll.offset,
        visible.len() as f32 * rh,
    );
    let rows = column(visible.map(|index| {
        let color = if index == current { t.fg } else { t.dim };
        container(
            widgets::code(t, format!("{:>digits$}", index + 1))
                .size(t.small())
                .color(color),
        )
        .height(Length::Fixed(rh))
        .align_y(iced::Alignment::Center)
        .into()
    }));
    container(shift::shift_tall(rows, top, height))
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .into()
}

fn binding(key: text_editor::KeyPress, page: usize, selected: bool) -> Option<Binding<Message>> {
    use iced::keyboard::{Key, key::Named};
    if !matches!(key.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    let edit = |message| Some(Binding::Custom(Message::Edit(message)));
    let m = key.modifiers;
    // Removes what `motion` passes, or what is selected.
    let remove = |motion| {
        Some(if selected {
            Binding::Backspace
        } else {
            Binding::Sequence(vec![Binding::Select(motion), Binding::Backspace])
        })
    };
    match key.key.as_ref() {
        // The app closes the search, or the editor, itself.
        Key::Named(Named::Escape) => return None,
        Key::Named(Named::Enter) if m.command() => return None,
        Key::Named(Named::Enter) => return edit(EditMessage::Enter),
        Key::Named(Named::Tab) if m.control() || m.command() || m.alt() => return None,
        Key::Named(Named::Tab) => return edit(EditMessage::Tab { back: m.shift() }),
        Key::Named(page_key @ (Named::PageUp | Named::PageDown)) => {
            return edit(EditMessage::Page {
                back: page_key == Named::PageUp,
                select: m.shift(),
                rows: page,
            });
        }
        Key::Named(Named::Backspace) if m.macos_command() => return remove(Motion::Home),
        Key::Named(Named::Backspace) if m.jump() => return remove(Motion::WordLeft),
        _ => {}
    }
    // ⌘S, ⌘Z and the like are the app's; they must not type their letter.
    if m.command()
        && !m.alt()
        && let Some(letter) = key.key.to_latin(key.physical_key)
        && !matches!(letter, 'a' | 'c' | 'v' | 'x')
    {
        return None;
    }
    Binding::from_key_press(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::key::{Code, Named, Physical};
    use iced::keyboard::{Key as Pressed, Modifiers};

    fn press(key: Pressed, code: Code, modifiers: Modifiers) -> Option<Binding<Message>> {
        let text = match &key {
            Pressed::Character(c) => Some(c.clone()),
            _ => None,
        };
        let key = text_editor::KeyPress {
            modified_key: key.clone(),
            key,
            physical_key: Physical::Code(code),
            modifiers,
            text,
            status: text_editor::Status::Focused { is_hovered: false },
        };
        binding(key, 20, false)
    }

    #[test]
    fn the_apps_shortcuts_type_nothing_with_any_input_method() {
        let cmd = Modifiers::COMMAND;
        for (letter, code) in [("s", Code::KeyS), ("ㄴ", Code::KeyS), ("ㅋ", Code::KeyZ)] {
            assert!(press(Pressed::Character(letter.into()), code, cmd).is_none());
        }
        let escape = Pressed::Named(Named::Escape);
        assert!(press(escape, Code::Escape, Modifiers::empty()).is_none());
        assert!(matches!(
            press(Pressed::Character("ㅊ".into()), Code::KeyC, cmd),
            Some(Binding::Copy)
        ));
        assert!(matches!(
            press(
                Pressed::Character("s".into()),
                Code::KeyS,
                Modifiers::empty()
            ),
            Some(Binding::Insert('s'))
        ));
    }

    #[test]
    fn tab_and_page_keys_are_the_viewers_own() {
        let tab = press(Pressed::Named(Named::Tab), Code::Tab, Modifiers::SHIFT);
        assert!(matches!(
            tab,
            Some(Binding::Custom(Message::Edit(EditMessage::Tab {
                back: true
            })))
        ));
        let page = press(
            Pressed::Named(Named::PageDown),
            Code::PageDown,
            Modifiers::empty(),
        );
        assert!(matches!(
            page,
            Some(Binding::Custom(Message::Edit(EditMessage::Page {
                back: false,
                select: false,
                rows: 20
            })))
        ));
    }
}
