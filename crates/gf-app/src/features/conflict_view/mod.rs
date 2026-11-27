//! Full-file conflict comparison and merged draft. Changes
//! reach Git only when the user saves and stages the file.

mod model;
mod view;

use std::path::PathBuf;
use std::sync::Arc;

use gf_git::conflict::{self, Choice};
use gf_git::{ConflictDocument, Side};
use iced::Task;
use iced::widget::text_editor;

pub use model::Prepared;
use model::{Layout, Resolution};

use crate::nav;
use crate::theme::Tokens;
use crate::widgets::virtual_list::ScrollPos;

const LIST: &str = "conflict-aligned-rows";
const RIGHT_LIST: &str = "conflict-right-source";
const EDITOR: &str = "conflict-result-editor";

#[derive(Debug)]
pub struct State {
    pub path: PathBuf,
    pub request: u64,
    file: Option<Arc<Prepared>>,
    resolutions: Vec<Option<Resolution>>,
    remaining: usize,
    history: Vec<Vec<Option<Resolution>>>,
    result: Vec<Arc<Vec<String>>>,
    layout: Arc<Layout>,
    result_width: usize,
    active: usize,
    difference: Option<usize>,
    scroll: ScrollPos,
    base_scroll: ScrollPos,
    file_scroll: ScrollPos,
    edit: Option<text_editor::Content>,
    loading: bool,
    error: Option<String>,
    changed: bool,
    saving: bool,
    resolved_on_disk: bool,
    refresh_error: Option<String>,
    show_files: bool,
    file_actions: bool,
    block_actions: bool,
    show_base: bool,
    preview: bool,
    focused_row: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum Message {
    HighlightReady,
    Choose(usize, Choice),
    ReplaceChoice(usize, Choice),
    Undo,
    Apply,
    Edit,
    EditAction(text_editor::Action),
    AcceptEdit,
    CancelEdit,
    SelectBlock(usize),
    Difference(bool),
    NextUnresolved,
    Scrolled(usize, ScrollPos),
    BaseScrolled(ScrollPos),
    FilesScrolled(ScrollPos),
    ToggleFiles,
    ToggleFileActions,
    ToggleBase,
    Preview(bool),
    EditBlock(usize),
    UndoBlock(usize),
    Options(usize),
    OpenFile(PathBuf),
    Reload,
    TakeFile(Side),
    MarkResolved,
    Close,
}

#[derive(Debug)]
pub enum Output {
    Apply(PathBuf, Arc<ConflictDocument>, String),
    OpenFile(PathBuf),
    NextFile,
    ReplaceChoice(usize, Choice),
    Reload(PathBuf),
    TakeFile(PathBuf, Side),
    MarkResolved(PathBuf),
    Close,
}

impl State {
    pub fn loading(path: PathBuf) -> Self {
        Self {
            path,
            request: 0,
            file: None,
            resolutions: Vec::new(),
            remaining: 0,
            history: Vec::new(),
            result: Vec::new(),
            layout: Arc::default(),
            result_width: 0,
            active: 0,
            difference: None,
            scroll: ScrollPos::default(),
            base_scroll: ScrollPos::default(),
            file_scroll: ScrollPos::default(),
            edit: None,
            loading: true,
            error: None,
            changed: false,
            saving: false,
            resolved_on_disk: false,
            refresh_error: None,
            show_files: false,
            file_actions: false,
            block_actions: false,
            show_base: false,
            preview: false,
            focused_row: None,
        }
    }

    pub fn reload(&mut self, request: u64, waiting: bool) {
        self.request = request;
        self.loading = waiting || self.file.is_none();
    }

    pub fn loaded(&mut self, incoming: Result<Arc<Prepared>, String>) -> bool {
        self.loading = false;
        let file = match incoming {
            Ok(file) => file,
            Err(error) => {
                self.error = Some(error);
                return false;
            }
        };
        self.error = None;
        if self.resolved_on_disk {
            self.file = None;
            self.edit = None;
            self.resolutions.clear();
            self.resolved_on_disk = false;
        }
        if self
            .file
            .as_ref()
            .is_some_and(|old| old.original == file.original)
        {
            self.changed = false;
            return false;
        }
        if self
            .file
            .as_ref()
            .is_some_and(|old| old.original.same_index(&file.original))
            && self
                .candidate()
                .as_deref()
                .is_some_and(|text| file.original.worktree.as_deref() == Some(text))
        {
            // A failed git add can leave the prepared result on disk. Keep
            // the draft and allow the same operation to retry staging it.
            return false;
        }
        if self.file.is_some() && self.has_draft() {
            self.changed = true;
            return false;
        }
        self.resolutions = vec![None; file.blocks.len()];
        self.remaining = file.blocks.len();
        self.history = vec![Vec::new(); file.blocks.len()];
        self.result_width = 0;
        self.result = vec![Arc::default(); file.blocks.len()];
        self.file = Some(file);
        self.changed = false;
        self.active = 0;
        self.preview = false;
        self.rebuild();
        true
    }

    pub fn has_draft(&self) -> bool {
        !self.resolved_on_disk && (self.edit.is_some() || self.remaining < self.resolutions.len())
    }

    pub fn unresolved(&self) -> Option<usize> {
        if self.resolved_on_disk {
            return Some(0);
        }
        let file = self.file.as_ref()?;
        file.segments.as_ref()?;
        Some(self.remaining)
    }

    pub fn saving(&mut self, saving: bool) {
        self.saving = saving;
        if saving {
            self.refresh_error = None;
        }
    }

    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }

    pub fn resolved_on_disk(&mut self) {
        self.resolved_on_disk = true;
        self.loading = false;
        self.error = None;
        self.refresh_error = None;
        self.edit = None;
        self.changed = false;
    }

    pub fn resolved_outside_app(&mut self) {
        if self.has_draft() {
            self.changed = true;
        } else {
            self.resolved_on_disk();
        }
    }

    pub fn operation_failed(&mut self, error: &str) {
        self.refresh_error = Some(error.into());
    }

    pub fn restore_scroll(&self) -> Task<Message> {
        self.scroll_lists(self.scroll.offset)
    }

    fn scroll_lists(&self, offset: f32) -> Task<Message> {
        if self.preview {
            nav::scroll_y(LIST, offset)
        } else {
            Task::batch([
                nav::scroll_y(LIST, offset),
                nav::scroll_y(RIGHT_LIST, offset),
            ])
        }
    }

    pub fn key(&self, key: nav::Key) -> Option<Message> {
        if self.editing() || self.resolutions.is_empty() {
            return None;
        }
        match key {
            nav::Key::Char('v') => Some(Message::Preview(!self.preview)),
            nav::Key::Char('1') => Some(Message::Choose(self.active, Choice::Ours)),
            nav::Key::Char('2') => Some(Message::Choose(self.active, Choice::Theirs)),
            nav::Key::Char('[') => self.active.checked_sub(1).map(Message::SelectBlock),
            nav::Key::Char(']') if self.active + 1 < self.resolutions.len() => {
                Some(Message::SelectBlock(self.active + 1))
            }
            nav::Key::Char('p') if !self.preview => Some(Message::Difference(true)),
            nav::Key::Char('n') if !self.preview => Some(Message::Difference(false)),
            nav::Key::Char('j') => Some(Message::NextUnresolved),
            nav::Key::Char('e') => Some(Message::Edit),
            _ => None,
        }
    }

    fn candidate(&self) -> Option<String> {
        model::candidate(self.file.as_ref()?, &self.resolutions)
    }

    fn can_apply(&self) -> bool {
        !self.loading
            && !self.saving
            && !self.resolved_on_disk
            && !self.changed
            && self.error.is_none()
            && self.edit.is_none()
            && !self.resolutions.is_empty()
            && self.unresolved() == Some(0)
    }

    fn rebuild(&mut self) {
        if let Some(file) = &self.file {
            self.layout = if self.preview {
                Arc::new(Layout::result(file, &self.result))
            } else {
                file.comparison.clone()
            };
        }
    }

    fn record(&mut self, block: usize, choice: Option<Resolution>) {
        if let Some(slot) = self.resolutions.get_mut(block)
            && *slot != choice
        {
            self.remaining += usize::from(choice.is_none());
            self.remaining -= usize::from(slot.is_none());
            self.history[block].push(slot.take());
            *slot = choice;
            self.refresh_result(block);
        }
    }

    fn refresh_result(&mut self, block: usize) {
        let text = self
            .file
            .as_ref()
            .zip(self.resolutions[block].as_ref())
            .and_then(|(file, choice)| file.resolved_text(block, choice))
            .unwrap_or_default();
        self.result[block] = Arc::new(text.lines().map(str::to_owned).collect());
        self.result_width = self.result_width.max(
            self.result[block]
                .iter()
                .map(|s| {
                    crate::widgets::virtual_list::columns(&crate::widgets::format::code_line(s))
                })
                .max()
                .unwrap_or(0),
        );
        if self.preview {
            self.rebuild();
        }
    }

    fn color_result(&self) -> Task<Message> {
        let Some(file) = self.file.clone().filter(|_| self.preview) else {
            return Task::none();
        };
        let layout = self.layout.clone();
        let path = self.path.clone();
        let result = self.result.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let lines: Vec<_> = layout
                        .rows
                        .iter()
                        .filter_map(|row| match row {
                            model::Row::Common { segment, line } => {
                                Some(file.common[*segment][*line].as_str())
                            }
                            model::Row::Result { block, line } => {
                                Some(result[*block][*line].as_str())
                            }
                            _ => None,
                        })
                        .collect();
                    let _ = layout
                        .result_spans
                        .set(model::highlight_lines(&path, &lines));
                })
                .await
                .ok()
            },
            |_| Message::HighlightReady,
        )
    }

    fn jump(&mut self, row: usize, t: &Tokens) -> Task<Message> {
        let line = self.edit_line(row);
        if let Some(editor) = self.edit.as_mut()
            && let Some(line) = line
        {
            editor.move_to(text_editor::Cursor {
                position: text_editor::Position {
                    line: line.min(editor.line_count().saturating_sub(1)),
                    column: 0,
                },
                selection: None,
            });
        }
        self.focused_row = Some(row);
        #[allow(clippy::cast_precision_loss)]
        let offset = row.saturating_sub(2) as f32 * view::row_height(t);
        self.scroll.offset = offset;
        self.scroll_lists(offset)
    }

    fn edit_line(&self, row: usize) -> Option<usize> {
        match self.layout.rows.get(row)? {
            model::Row::Result { block, line } if *block == self.active => Some(*line),
            model::Row::Source(pair) => {
                let side = usize::from(matches!(
                    self.resolutions.get(self.active)?,
                    Some(Resolution::Side(Choice::Theirs))
                ));
                let region = self.file.as_ref()?.sources[side].regions.get(self.active)?;
                let line = [pair.ours, pair.theirs][side]?;
                region.contains(&line).then(|| line - region.start)
            }
            _ => None,
        }
    }

    pub fn reveal(&mut self, t: &Tokens) -> Task<Message> {
        if let Some(row) = self.layout.headings.get(self.active).copied() {
            self.jump(row, t)
        } else {
            self.scroll.offset = 0.0;
            self.scroll_lists(0.0)
        }
    }

    fn select(&mut self, block: usize, t: &Tokens) -> Task<Message> {
        if block >= self.resolutions.len() || self.edit.is_some() {
            return Task::none();
        }
        self.active = block;
        self.difference = None;
        self.reveal(t)
    }

    pub fn update(&mut self, m: Message, t: &Tokens) -> (Task<Message>, Option<Output>) {
        let previous_layout = self.layout.clone();
        let output = match m {
            Message::EditBlock(block) | Message::UndoBlock(block) | Message::Options(block)
                if block < self.resolutions.len()
                    && self.edit.is_none()
                    && !self.saving
                    && !self.changed
                    && !self.resolved_on_disk =>
            {
                let toggle = self.active != block || !self.block_actions;
                self.active = block;
                self.difference = None;
                self.focused_row = None;
                match m {
                    Message::EditBlock(_) => return self.update(Message::Edit, t),
                    Message::UndoBlock(_) => return self.update(Message::Undo, t),
                    _ => {
                        self.block_actions = toggle;
                        None
                    }
                }
            }
            Message::Preview(preview) if self.edit.is_none() && self.preview != preview => {
                self.preview = preview;
                self.difference = None;
                self.rebuild();
                return (Task::batch([self.reveal(t), self.color_result()]), None);
            }
            Message::Choose(block, choice)
                if !self.resolved_on_disk
                    && !self.changed
                    && self.edit.is_none()
                    && !self.saving =>
            {
                if block >= self.resolutions.len() {
                    return (Task::none(), None);
                }
                self.active = block;
                self.difference = None;
                self.focused_row = None;
                if matches!(
                    self.resolutions.get(block),
                    Some(Some(Resolution::Edited(_)))
                ) {
                    Some(Output::ReplaceChoice(block, choice))
                } else {
                    self.record(block, Some(Resolution::Side(choice)));
                    None
                }
            }
            Message::ReplaceChoice(block, choice)
                if !self.resolved_on_disk
                    && !self.changed
                    && self.edit.is_none()
                    && !self.saving =>
            {
                self.record(block, Some(Resolution::Side(choice)));
                None
            }
            Message::Undo if self.edit.is_none() && !self.saving => {
                if let Some(previous) = self.history.get_mut(self.active).and_then(Vec::pop) {
                    let slot = &mut self.resolutions[self.active];
                    self.remaining += usize::from(previous.is_none());
                    self.remaining -= usize::from(slot.is_none());
                    *slot = previous;
                    self.refresh_result(self.active);
                }
                None
            }
            Message::Apply if self.can_apply() => self
                .file
                .as_ref()
                .zip(self.candidate())
                .map(|(file, text)| Output::Apply(self.path.clone(), file.original.clone(), text)),
            Message::Edit if !self.resolved_on_disk && !self.changed && !self.saving => {
                if let Some(file) = &self.file
                    && let Some(block) = file.block(self.active)
                {
                    let text = self.resolutions[self.active]
                        .as_ref()
                        .and_then(|choice| file.resolved_text(self.active, choice))
                        .unwrap_or_else(|| block.ours.clone());
                    self.edit = Some(text_editor::Content::with_text(&text));
                    self.refresh_error = None;
                    let mut tasks = vec![iced::widget::operation::focus(EDITOR)];
                    if let Some(row) = self.focused_row {
                        tasks.push(self.jump(row, t));
                    }
                    return (Task::batch(tasks), None);
                }
                None
            }
            Message::EditAction(action) => {
                if let Some(edit) = &mut self.edit {
                    edit.perform(action);
                }
                None
            }
            Message::AcceptEdit if !self.saving => {
                if let Some(edit) = self.edit.take() {
                    let mut text = edit.text();
                    if self.file.as_ref().is_some_and(|file| {
                        conflict::has_markers(&text, file.original.marker_width)
                    }) {
                        self.edit = Some(edit);
                        self.refresh_error =
                            Some("remove the remaining conflict markers from this block".into());
                        return (Task::none(), None);
                    }
                    self.refresh_error = None;
                    // A manually edited block must not consume the next
                    // unchanged line. Preserve the user's empty deletion.
                    let followed = self
                        .file
                        .as_ref()
                        .is_some_and(|file| file.has_following_content(self.active));
                    if followed && !text.is_empty() && !text.ends_with('\n') {
                        let crlf = self
                            .file
                            .as_ref()
                            .and_then(|file| file.original.worktree.as_deref())
                            .and_then(|worktree| worktree.split_inclusive('\n').next())
                            .is_some_and(|line| line.ends_with("\r\n"));
                        text.push_str(if crlf { "\r\n" } else { "\n" });
                    }
                    self.record(self.active, Some(Resolution::Edited(text)));
                }
                None
            }
            Message::CancelEdit => {
                self.edit = None;
                None
            }
            Message::SelectBlock(block) => return (self.select(block, t), None),
            Message::Difference(back) => {
                if let Some(rows) = self
                    .layout
                    .differences
                    .get(self.active)
                    .filter(|r| !r.is_empty())
                {
                    let next = self.difference.map_or_else(
                        || if back { rows.len() - 1 } else { 0 },
                        |i| {
                            if back {
                                i.saturating_sub(1).min(rows.len() - 1)
                            } else {
                                (i + 1).min(rows.len() - 1)
                            }
                        },
                    );
                    self.difference = Some(next);
                    return (self.jump(rows[next], t), None);
                }
                None
            }
            Message::NextUnresolved if self.edit.is_none() => {
                let next = self
                    .resolutions
                    .iter()
                    .enumerate()
                    .skip(self.active + 1)
                    .chain(self.resolutions.iter().enumerate().take(self.active))
                    .find_map(|(i, choice)| choice.is_none().then_some(i));
                if let Some(next) = next {
                    return (self.select(next, t), None);
                }
                Some(Output::NextFile)
            }
            Message::Scrolled(side, pos) => {
                let moved = (self.scroll.offset - pos.offset).abs() > 0.5;
                self.scroll = pos;
                if moved && !self.preview {
                    return (
                        nav::scroll_y(if side == 0 { RIGHT_LIST } else { LIST }, pos.offset),
                        None,
                    );
                }
                None
            }
            Message::BaseScrolled(pos) => {
                self.base_scroll = pos;
                None
            }
            Message::FilesScrolled(pos) => {
                self.file_scroll = pos;
                None
            }
            Message::ToggleFiles => {
                self.show_files = !self.show_files;
                None
            }
            Message::ToggleFileActions => {
                self.file_actions = !self.file_actions;
                None
            }
            Message::ToggleBase => {
                self.show_base = !self.show_base;
                None
            }
            Message::OpenFile(path) => Some(Output::OpenFile(path)),
            Message::Reload if self.changed && !self.saving => {
                Some(Output::Reload(self.path.clone()))
            }
            Message::TakeFile(side) if !self.saving => {
                Some(Output::TakeFile(self.path.clone(), side))
            }
            Message::MarkResolved if !self.saving && !self.changed => {
                Some(Output::MarkResolved(self.path.clone()))
            }
            Message::Close => Some(Output::Close),
            _ => None,
        };
        let task = if !Arc::ptr_eq(&previous_layout, &self.layout) {
            self.color_result()
        } else {
            Task::none()
        };
        (task, output)
    }

    pub fn can_mark_resolved(&self) -> bool {
        self.file.as_ref().is_none_or(|f| {
            f.original
                .worktree
                .as_deref()
                .is_none_or(|text| !conflict::has_markers(text, f.original.marker_width))
        })
    }

    pub fn side_missing(&self, side: Side) -> bool {
        let slot = if side == Side::Ours { 1 } else { 2 };
        self.file
            .as_ref()
            .is_some_and(|file| !file.original.present[slot] && file.original.present[3 - slot])
    }
}
