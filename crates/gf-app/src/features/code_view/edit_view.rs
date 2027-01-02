//! The file being edited: line numbers beside gf's code editor, as large as
//! the file, in one scrollable, and what its keys do.

use crate::theme::space as scale;
use crate::widgets::text_area;
use std::sync::Arc;

use gf_core::GfError;
use gf_git::{FileVersion, Repository};
use iced::widget::operation;
use iced::widget::text_editor::{self, Action, Binding, Motion};
use iced::widget::{Column, Stack, column, container, responsive, row, scrollable, space, text};
use iced::{Element, Length, Size, Task};

use super::edit::{self, ChangeKind, Draft, LineChange};
use super::scroll_marks;
use super::{EDIT_AFTER, Message, Output, Pane, Place, Reveal, State, blame, load, row_height};
use crate::feature::Update;
use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::code_editor::{CodeEditor, Input, columns};
use crate::widgets::file_search;
use crate::widgets::shift;
use crate::widgets::virtual_list::{SCROLLBAR, ScrollPos};
use crate::widgets::{self, colored, dim};

/// What an unsaved edit is in the way of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leave {
    /// Back to viewing the file.
    View,
    /// Close the viewer (in the Files tab: that tab).
    Close,
    /// Close the Files tab with all its files. `save_rest`: the other files
    /// with edits are saved one by one before.
    CloseFiles { save_rest: bool },
    /// Read the file again.
    Reload,
    /// Find in Files, for this text.
    FindInFiles(Option<String>),
    /// The resolver, for the conflicts of this file.
    Resolve,
}

impl State {
    /// The file on screen is one that can be changed: a regular text file
    /// of the work tree, in UTF-8, not a comparison.
    pub fn can_edit(&self) -> bool {
        self.is_work_file() && self.code().is_some_and(|code| code.encoding.is_utf8())
    }

    /// Why it cannot, when that is the encoding: its name.
    pub(super) fn other_encoding(&self) -> Option<&'static str> {
        let encoding = self.code().filter(|_| self.is_work_file())?.encoding;
        (!encoding.is_utf8()).then(|| encoding.name())
    }

    fn is_work_file(&self) -> bool {
        self.version == FileVersion::WorkTree
            && self.comparison_labels.is_none()
            && self.code().is_some_and(|code| code.regular)
    }

    /// Files of the Files tab are edited without being asked, unless they
    /// are pictures or so long that the editor takes a while to open.
    pub(super) fn edits_by_default(&self) -> bool {
        self.place == Place::Tab
            && self.can_edit()
            && self.picture().is_none()
            && self
                .code()
                .is_some_and(|code| code.lines.len() <= edit::DEFAULT_LINES)
    }

    pub(super) fn too_large_to_edit(&self) -> bool {
        self.code()
            .is_some_and(|code| edit::too_large(code.text.len(), code.lines.len()))
    }

    /// Opens the editor in a moment, if the file is still shown then.
    pub fn edit_soon(&self) -> Task<Message> {
        if !self.edits_by_default() {
            return Task::none();
        }
        let request = self.request;
        Task::perform(tokio::time::sleep(EDIT_AFTER), move |()| {
            Message::EditByDefault(request)
        })
    }

    /// The user wants to type: the editor opens, or gets the keys.
    pub(super) fn ask_edit(&mut self) -> Update<Message, Output> {
        if self.editing() {
            return Update::task(self.focus_editor());
        }
        // What can be edited is the file as it is now.
        if self.other_version {
            return Update::output(Output::ShowCurrent);
        }
        if !self.can_edit() {
            return Update::none();
        }
        // Of an SVG file its text, also when that cannot be edited.
        self.source = true;
        // The text shown is about to be replaced by what was saved.
        if self.reading_again || self.saving.is_some() {
            self.edit_next = true;
            return Update::none();
        }
        Update::output(Output::StartEdit { asked: true })
    }

    /// ⏎ on the file in the list types in it (a picture is only gone to).
    pub fn types_on_enter(&self) -> bool {
        self.can_edit() && self.picture().is_none()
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
    /// click, match or selection in view (else on the first line in view).
    /// `asked`: it gets the keys. Else the search beside it stays as well.
    pub fn start_edit(&mut self, t: &Tokens, asked: bool) -> Result<Task<Message>, &'static str> {
        let clicked = std::mem::take(&mut self.clicked);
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
        // Columns count letters from 1, the editor's bytes from 0.
        let caret = (self.anchor != self.head || self.last_click.is_some()).then(|| {
            let (row, column) = self.selection().start;
            let line = code.lines.get(row).map_or("", |_| code.line(row));
            let letters = line.chars().take(column.saturating_sub(1));
            (row, letters.map(char::len_utf8).sum())
        });
        // A line without a text to find is shown as selected, but an empty
        // one has nothing to select.
        let line_only =
            |reveal: &&Reveal| reveal.find.as_ref().is_none_or(|query| query.is_empty());
        let asked_for = self.reveal.as_ref().filter(line_only);
        let asked_for = asked_for.map(|reveal| reveal.line.saturating_sub(1) as usize);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let top = (self.scroll.offset / rh).ceil() as usize;
        let (line, column) = [caret, asked_for.map(|line| (line, 0)), hit]
            .into_iter()
            .flatten()
            // A line cut off by the edge can be clicked too.
            .find(|(line, _)| clicked || in_view(*line))
            .unwrap_or((top, 0));
        let mut draft = Draft::new(&code.text, line, column)?;
        draft.set_base(self.base.clone());
        draft.scroll = ScrollPos {
            across: 0.0,
            ..self.scroll
        };
        if asked_for.is_some() {
            self.reveal = None;
            draft.marked = asked_for.filter(|_| !asked);
        }
        draft.wanted = asked;
        let offset = self.scroll.offset;
        self.edit = Some(Box::new(draft));
        self.blame = blame::Blame::default();
        let shown = nav::scroll_y(self.place.edit_list(), offset);
        let replace = std::mem::take(&mut self.replace_next);
        if !asked {
            return Ok(shown);
        }
        if replace {
            self.reveal = None;
            // The matches so far are places in the file as it was shown.
            let field = if self.find.query().is_empty() {
                self.place.find_field()
            } else {
                self.place.replace_field()
            };
            let search = self.search();
            return Ok(Task::batch([shown, search, file_search::focus(field)]));
        }
        self.find.close();
        self.reveal = None;
        let shown = if clicked {
            shown.chain(self.reveal_cursor(t))
        } else {
            shown
        };
        Ok(Task::batch([shown, operation::focus(self.place.editor())]))
    }

    /// The file has conflicts now, which are not for this editor: back to
    /// viewing it, unless that loses edits.
    pub fn close_unedited(&mut self) -> Task<Message> {
        if self.editing() && self.follows_disk() {
            self.stop_edit(None, false)
        } else {
            Task::none()
        }
    }

    /// Whether ⌘Z (`redo`: ⌘⇧Z) has a step to take in the editor.
    pub fn can_step(&self, redo: bool) -> bool {
        self.edit.as_ref().is_some_and(|draft| draft.can_step(redo))
    }

    /// The file changed on disk under an editor without edits: it goes on
    /// with the new text, at the same place.
    pub(super) fn reload_edit(&mut self) -> Task<Message> {
        let old = self.edit.take();
        let scroll = old.as_ref().map(|old| old.scroll);
        if let Some(old) = old
            && self.can_edit()
            && let Some(code) = self.code()
        {
            if old.content().is(&code.text) {
                self.edit = Some(old);
                return Task::none();
            }
            let at = old.content().cursor().position;
            if let Ok(mut draft) = Draft::new(&code.text, at.line, at.column) {
                draft.set_base(self.base.clone());
                draft.scroll = old.scroll;
                draft.wanted = old.wanted;
                self.edit = Some(Box::new(draft));
            }
        }
        self.clear_selection();
        if self.editing() {
            return self.search_again();
        }
        // It cannot be edited any more (or is gone): read on from there.
        if let Some(scroll) = scroll {
            self.scroll = ScrollPos {
                across: 0.0,
                ..scroll
            };
        }
        Task::batch([self.restore_scroll(), self.search_again()])
    }

    /// Back to viewing the file, read again when it was written (or
    /// `reload`: it changed on disk).
    pub fn stop_edit(&mut self, repo: Option<Repository>, reload: bool) -> Task<Message> {
        self.source = false;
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
        let all = draft.content().is(text);
        if all {
            self.leave_next = Some(leave.clone());
        }
        all
    }

    /// Goes to `leave` once the save about to start is done.
    pub fn leave_after_save(&mut self, leave: Leave) {
        self.leave_next = Some(leave);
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

    /// The keys to an editor the user has typed in or asked for. One that
    /// only opened by itself would take the ⇥ that goes on to the next
    /// panel as an indent.
    pub fn focus_wanted_editor(&self) -> Task<Message> {
        if self.edit.as_ref().is_some_and(|draft| draft.wanted) {
            self.focus_editor()
        } else {
            Task::none()
        }
    }

    /// The last click in the text no longer opens the editor: the user went
    /// on to something else.
    pub fn cancel_click(&mut self) {
        self.clicks = self.clicks.wrapping_add(1);
        self.last_click = None;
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
            Key::Home => nav::scroll_y(self.place.edit_list(), 0.0),
            Key::End => operation::snap_to_end(self.place.edit_list()),
            _ => Task::none(),
        }
    }

    pub(super) fn update_edit(&mut self, message: EditMessage) -> Update<Message, Output> {
        let Some(draft) = self.edit.as_mut() else {
            return Update::none();
        };
        if !matches!(message, EditMessage::Scrolled(_)) {
            draft.marked = None;
            draft.wanted = true;
        }
        let changed = match message {
            EditMessage::Act(action) => draft.perform(action),
            EditMessage::Mouse(input) => draft.input(input),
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
            EditMessage::Save => {
                if !draft.dirty() || self.saving.is_some() {
                    return Update::none();
                }
                let text: Arc<str> = draft.text().into();
                draft.saving = true;
                draft.error = None;
                let expected = draft.disk().clone();
                self.saving = Some(text.clone());
                self.reads = self.reads.wrapping_add(1);
                return Update::output(Output::Save { expected, text });
            }
            EditMessage::CopyAll => {
                return Update::output(Output::Copy(draft.text()));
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
        let in_tab = self.place == Place::Tab;
        let state = if draft.saving {
            dim(t, "saving…")
        } else if draft.dirty() {
            colored(t, "● unsaved", t.warning())
        } else if draft.saved {
            dim(t, "saved")
        } else if in_tab {
            // Every file is in an editor there: nothing to tell.
            dim(t, "")
        } else {
            dim(t, "no changes")
        };
        let save = (draft.dirty() && !draft.saving).then_some(Message::Edit(EditMessage::Save));
        let save = save_button(t, save);
        let leave = if self.has_drawing() {
            Some(self.preview_button(t))
        } else if in_tab {
            let discard = Some(Message::Leave(Leave::Reload));
            draft.dirty().then(|| {
                widgets::icon_button_maybe(
                    t,
                    "↺",
                    t.dim,
                    "discard: back to the file as it is on disk",
                    discard,
                )
            })
        } else {
            let done = Some(Message::Leave(Leave::View));
            Some(widgets::tip(
                t,
                widgets::ghost_button(t, "done", Some("Esc"), done),
                "back to viewing the file".into(),
            ))
        };
        Some(
            row![state, save, leave]
                .spacing(scale::M)
                .align_y(iced::Alignment::Center)
                .into(),
        )
    }

    /// From the text of an SVG file back to its drawing.
    pub(super) fn preview_button<'a>(&self, t: &'a Tokens) -> Element<'a, Message> {
        widgets::tip(
            t,
            widgets::ghost_button(t, "preview", None, Some(Message::Leave(Leave::View))),
            "show the picture this file draws".into(),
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
        .spacing(scale::M)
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
        let lines = draft.content().line_count();
        let digits = lines.to_string().len().max(3);
        let gutter = t.cols(digits + 3);
        let body = responsive(move |size| {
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
                .push(self.code_editor(t, draft, Size::new(width, height)));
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
        });
        // Always a row: the track comes with the committed text, and a change
        // of the tree would take the focus from the editor.
        let track = if draft.compared() {
            scroll_marks::view(t, draft.scroll_marks())
        } else {
            space().width(0).into()
        };
        row![body, track].into()
    }

    fn code_editor<'a>(
        &'a self,
        t: &'a Tokens,
        draft: &'a Draft,
        size: Size,
    ) -> Element<'a, Message> {
        let rh = row_height(t);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let page = ((draft.scroll.height / rh) as usize).max(2) - 1;
        let selected = draft.content().cursor().selection.is_some();
        CodeEditor::new(
            draft.content(),
            self.place.editor(),
            &self.path,
            t,
            rh,
            size,
            |input| {
                Message::Edit(match input {
                    Input::Act(action) => EditMessage::Act(action),
                    mouse => EditMessage::Mouse(mouse),
                })
            },
            move |key| binding(key, page, selected),
        )
        .into()
    }

    /// The search matches in view and the line that was asked for, drawn
    /// under the text.
    fn marks<'a>(&'a self, t: &'a Tokens, draft: &'a Draft) -> Element<'a, Message> {
        let rh = row_height(t);
        if !self.find.has_matches() && draft.marked.is_none() {
            return space().into();
        }
        let visible = draft.scroll.visible(draft.content().line_count(), rh);
        #[allow(clippy::cast_precision_loss)]
        let mut rows = Column::new().push(space().height(Length::Fixed(visible.start as f32 * rh)));
        for index in visible {
            let mut cells = row![].height(Length::Fixed(rh));
            let line = draft.content().line(index);
            let mut at = 0;
            for (range, active) in self.find.row_hits(index, Pane::After) {
                let column = |byte| line.get(..byte).map(columns);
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
            let marked = draft.marked == Some(index);
            rows = rows.push(container(cells).width(Length::Fill).style(move |_| {
                if marked {
                    container::Style::default().background(t.selection)
                } else {
                    container::Style::default()
                }
            }));
        }
        rows.into()
    }
}

pub(super) fn save_button<'a>(t: &'a Tokens, save: Option<Message>) -> Element<'a, Message> {
    widgets::icon_button_maybe(
        t,
        "↧",
        t.accent(),
        "save: write the file to disk, without staging it · ⌘S",
        save,
    )
}

/// What the editor asks for.
#[derive(Debug, Clone)]
pub enum EditMessage {
    Act(Action),
    /// A press or a drag of the mouse on the text.
    Mouse(Input),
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
        let number = container(
            widgets::code(t, format!("{:>digits$}", index + 1))
                .size(t.small())
                .color(color),
        )
        .height(Length::Fixed(rh))
        .align_y(iced::Alignment::Center);
        let change = change_at(draft.changes(), index, lines);
        let line = row![
            number,
            space().width(Length::Fill),
            change_mark(t, change),
            space().width(Length::Fixed(CHANGE_GAP)),
        ]
        .height(Length::Fixed(rh));
        match change {
            // Added lines replace nothing: all of it is already in the editor.
            Some((change, _)) if change.kind != ChangeKind::Added => {
                widgets::details_right(t, line, peek(t, draft, change))
            }
            _ => line.into(),
        }
    }));
    container(shift::shift_tall(rows, top, height))
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .into()
}

const CHANGE_BAR: f32 = 3.0;
/// A deletion's stub, wider than a bar so it is seen.
const DELETED_MARK: f32 = 7.0;
const CHANGE_GAP: f32 = 4.0;
/// Longer lines wrap in the details of a change.
const PEEK_COLUMNS: usize = 80;
/// Where even a wrapped line is cut, so a minified one stays on screen.
const PEEK_CHARS: usize = 1000;

/// The change marked beside line `index`, and whether it is below it.
fn change_at(changes: &[LineChange], index: usize, lines: usize) -> Option<(&LineChange, bool)> {
    // Changes do not overlap: only the last one starting by here can apply.
    let after = changes.partition_point(|c| c.lines.start <= index);
    let here = changes[..after]
        .last()
        .filter(|c| {
            c.lines.contains(&index) || (c.kind == ChangeKind::Deleted && c.lines.start == index)
        })
        .map(|c| (c, false));
    // Lines gone from the end have no line of their own to sit on.
    here.or_else(|| {
        changes
            .last()
            .filter(|c| {
                c.kind == ChangeKind::Deleted && c.lines.start >= lines && index + 1 == lines
            })
            .map(|c| (c, true))
    })
}

/// What a change replaced (`-`) and what is there now (`+`), its start only.
fn peek<'a>(t: &'a Tokens, draft: &'a Draft, change: &LineChange) -> Element<'a, Message> {
    let shown = |sign: &'static str, line: &str, color| -> Element<'a, Message> {
        let line = line.trim_end_matches(['\r', '\n']).replace('\t', "    ");
        let mut chars = line.chars();
        let start: String = chars.by_ref().take(PEEK_CHARS).collect();
        let cut = if chars.next().is_some() { "…" } else { "" };
        let code = |s: String| widgets::code(t, s).size(t.small()).color(color);
        // The sign apart, so a wrapped line goes on under its text.
        row![
            code(sign.to_owned()),
            code(format!("{start}{cut}")).wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(t.cols(1))
        .into()
    };
    let more = |count: usize| {
        (count > edit::PEEK_LINES)
            .then(|| dim(t, format!("… {} more lines", count - edit::PEEK_LINES)))
    };
    let new = change.lines.clone().take(edit::PEEK_LINES);
    Column::new()
        .extend(change.old.iter().map(|line| shown("-", line, t.removed())))
        .push(more(change.old_len))
        .extend(new.map(|i| shown("+", &draft.content().line(i), t.added())))
        .push(more(change.lines.len()))
        .max_width(t.cols(PEEK_COLUMNS))
        .into()
}

/// The committed-vs-edited mark beside a line: a bar for added and changed
/// lines, a stub where lines are gone.
fn change_mark<'a>(t: &'a Tokens, change: Option<(&LineChange, bool)>) -> Element<'a, Message> {
    let rh = row_height(t);
    let Some((change, below)) = change else {
        return space().width(Length::Fixed(DELETED_MARK)).into();
    };
    let (color, width, height) = match change.kind {
        ChangeKind::Added => (t.added(), CHANGE_BAR, rh),
        ChangeKind::Modified => (t.modified(), CHANGE_BAR, rh),
        ChangeKind::Deleted => (t.removed(), DELETED_MARK, CHANGE_BAR),
    };
    let mark = container(space())
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .style(move |_| container::Style::default().background(color));
    container(mark)
        .width(Length::Fixed(DELETED_MARK))
        .height(Length::Fixed(rh))
        .align_x(iced::Alignment::End)
        .align_y(if below {
            iced::Alignment::End
        } else {
            iced::Alignment::Start
        })
        .into()
}

fn binding(key: text_editor::KeyPress, page: usize, selected: bool) -> Option<Binding<Message>> {
    use iced::keyboard::{Key, key::Named};
    if !matches!(key.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    let edit = |message| Some(Binding::Custom(Message::Edit(message)));
    let m = key.modifiers;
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
        _ => {}
    }
    // ⌘⌥←/→ switches the file tabs; the cursor stays put.
    if matches!(
        crate::platform::keys::terminal_key(&key.key, m, key.physical_key),
        Some(crate::platform::keys::TerminalKey::Pane { .. })
    ) {
        return None;
    }
    // ⌘S, ⌘Z and the like are the app's.
    text_area::binding(key, selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::Feature;
    use crate::widgets::selectable_line::TextPointer;

    /// A file of `lines` lines in view from its top, half a line at the end.
    fn viewed(lines: usize, t: &Tokens) -> State {
        let mut state = super::super::tests::state();
        let text = (0..lines)
            .map(|i| format!("line {i}\n"))
            .collect::<String>();
        let mut document = super::super::Document::from_bytes(&state.path, text.into_bytes());
        if let super::super::Document::Text(code) = &mut document {
            code.regular = true;
        }
        let _ = state.update(Message::Loaded(2, Ok(Arc::new(document))));
        state.scroll.height = row_height(t) * 10.5;
        state
    }

    fn press_at(state: &mut State, row: usize) {
        let pointer = TextPointer {
            button: iced::mouse::Button::Left,
            caret: 3,
            hit: 3,
            point: iced::Point::ORIGIN,
        };
        let _ = state.update(Message::Pressed(Pane::After, row, pointer));
        let _ = state.update(Message::DragEnd);
    }

    #[test]
    fn a_click_on_a_line_cut_off_by_the_edge_types_in_that_line() {
        let t = crate::theme::preset("dark");
        let mut state = viewed(40, &t);
        press_at(&mut state, 10);
        let clicked = state.update(Message::EditAtClick(2, state.clicks));
        assert!(matches!(
            clicked.output,
            Some(Output::StartEdit { asked: true })
        ));
        let _ = state.start_edit(&t, true).expect("editable");
        let cursor = state.edit.as_ref().expect("editor").content().cursor();
        assert_eq!((cursor.position.line, cursor.position.column), (10, 2));
    }

    /// The document `text` makes, as a file on the disk.
    fn read(state: &State, text: String) -> Arc<super::super::Document> {
        let mut document = super::super::Document::from_bytes(&state.path, text.into_bytes());
        if let super::super::Document::Text(code) = &mut document {
            code.regular = true;
        }
        Arc::new(document)
    }

    #[test]
    fn an_empty_line_that_was_asked_for_is_the_one_marked() {
        let t = crate::theme::preset("dark");
        for asked in [false, true] {
            let mut state = viewed(0, &t);
            let text = "line\n".repeat(20) + "\n" + &"line\n".repeat(20);
            state.reveal_on_load(Reveal {
                line: 21,
                column: 1,
                find: None,
            });
            let loaded = read(&state, text);
            let _ = state.update(Message::Loaded(2, Ok(loaded)));
            state.scroll.offset = row_height(&t) * 15.0;
            let _ = state.start_edit(&t, asked).expect("editable");
            let draft = state.edit.as_ref().expect("editor");
            assert_eq!(draft.content().cursor().position.line, 20);
            assert_eq!(draft.marked, (!asked).then_some(20));
        }
    }

    #[test]
    fn a_click_is_dropped_once_something_else_is_done() {
        let t = crate::theme::preset("dark");
        for other in [Message::FindOpen, Message::ToggleBlame] {
            let mut state = viewed(40, &t);
            press_at(&mut state, 3);
            let clicked = Message::EditAtClick(2, state.clicks);
            let _ = state.update(other);
            assert!(state.update(clicked).output.is_none());
        }
    }

    #[test]
    fn a_click_before_the_editor_opens_by_itself_gets_the_keys() {
        let t = crate::theme::preset("dark");
        let mut state = viewed(40, &t);
        press_at(&mut state, 10);
        state.place = Place::Tab;
        let opened = state.update(Message::EditByDefault(2));
        assert!(matches!(
            opened.output,
            Some(Output::StartEdit { asked: false })
        ));
        let _ = state.start_edit(&t, false).expect("editable");
        let cursor = state.edit.as_ref().expect("editor").content().cursor();
        assert_eq!(cursor.position.line, 10, "cut off by the edge");
        assert_eq!(state.focus_wanted_editor().units(), 0);
        let clicked = state.update(Message::EditAtClick(2, state.clicks));
        assert_eq!(clicked.task.units(), 1, "the editor gets the keys");
        assert_eq!(state.focus_wanted_editor().units(), 1);
    }

    #[test]
    fn a_file_that_grows_too_large_to_edit_stays_where_it_was() {
        let t = crate::theme::preset("dark");
        let mut state = viewed(40, &t);
        let _ = state.start_edit(&t, false).expect("editable");
        state.edit.as_mut().expect("editor").scroll.offset = 300.0;
        state.loaded = Some(Ok(read(&state, "line\n".repeat(5_001))));
        let _ = state.reload_edit();
        assert!(!state.editing());
        assert!((state.scroll.offset - 300.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_double_click_selects_a_word_and_opens_no_editor() {
        let t = crate::theme::preset("dark");
        let mut state = viewed(40, &t);
        press_at(&mut state, 3);
        let first = state.clicks;
        press_at(&mut state, 3);
        for clicks in [first, state.clicks] {
            assert!(
                state
                    .update(Message::EditAtClick(2, clicks))
                    .output
                    .is_none()
            );
        }
        assert!(matches!(
            state.update(Message::Copy).output,
            Some(Output::Copy(text)) if text == "line"
        ));
    }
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
