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

/// The three columns (ours, result, theirs) share this vertical scroll.
const LIST: &str = "conflict-rows";
/// Each column's horizontal scrollbar, under the list.
const RAILS: [&str; 3] = [
    "conflict-left-rail",
    "conflict-result-rail",
    "conflict-right-rail",
];
const EDITOR: &str = "conflict-result-editor";
/// Rows an editor over one block takes at least.
const EDITOR_ROWS: usize = 3;

/// A result that replaces the block choices: the whole file edited by
/// hand, or one side's whole file shown before it is taken.
#[derive(Debug)]
struct FileEdit {
    text: String,
    width: usize,
    /// The side whose file this is (`accept …`). Saving takes that side
    /// with Git, so the file comes out exactly as checking it out would.
    take: Option<Side>,
}

/// Something ⌘Z took back, for ⌘⇧Z to do again.
#[derive(Debug)]
enum Redo {
    /// A block and the choice it held.
    Choice(usize, Option<Resolution>),
    /// The result edit that was in place (`None`: the block choices).
    File(Option<FileEdit>),
}

/// Whether `text` is past what the comparison lays out (on the UI thread)
/// as a whole-file result.
fn too_large_to_preview(text: &str) -> bool {
    text.len() > gf_git::FILE_PREVIEW_LIMIT
        || text.lines().take(model::MAX_LINES + 1).count() > model::MAX_LINES
}

#[derive(Debug)]
pub struct State {
    pub path: PathBuf,
    pub request: u64,
    file: Option<Arc<Prepared>>,
    resolutions: Vec<Option<Resolution>>,
    remaining: usize,
    /// Choices in the order they were made: the block and what it held
    /// before. ⌘Z walks back through it.
    history: Vec<(usize, Option<Resolution>)>,
    /// What ⌘Z took back, newest last, for ⌘⇧Z.
    redo: Vec<Redo>,
    result: Vec<Arc<Vec<String>>>,
    layout: Arc<Layout>,
    result_width: usize,
    active: usize,
    difference: Option<usize>,
    scroll: ScrollPos,
    /// Horizontal offset of each column, in pixels.
    pan: [f32; 3],
    base_scroll: ScrollPos,
    file_scroll: ScrollPos,
    edit: Option<text_editor::Content>,
    /// Rows the open editor spans: its lines and one spare. The comparison
    /// makes room for them, so the editor never scrolls on its own.
    edit_rows: usize,
    /// Widest line seen in the open editor, in columns.
    edit_width: usize,
    /// Width of the comparison, from its last scroll.
    view_width: f32,
    editing_file: bool,
    file_edit: Option<FileEdit>,
    /// Results `file_edit` replaced, for undoing back through them.
    file_edits: Vec<Option<FileEdit>>,
    loading: bool,
    error: Option<String>,
    changed: bool,
    saving: bool,
    resolved_on_disk: bool,
    refresh_error: Option<String>,
    show_files: bool,
    block_actions: bool,
    show_base: bool,
    focused_row: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum Message {
    HighlightReady,
    Choose(usize, Choice),
    ReplaceChoice(usize, Choice),
    /// Undo the active block's last choice (its options row).
    Undo,
    /// ⌘Z: undo the last choice made in this file.
    UndoLast,
    /// ⌘⇧Z: make an undone choice again.
    Redo,
    Apply,
    Edit,
    EditFile,
    UndoFileEdit,
    /// Show one side's whole file as the result, to take it on saving.
    AcceptSide(Side),
    EditAction(text_editor::Action),
    AcceptEdit,
    CancelEdit,
    SelectBlock(usize),
    Difference(bool),
    NextUnresolved,
    Scrolled(ScrollPos, f32),
    /// The wheel over the editor: it moves the comparison underneath.
    EditorWheel(iced::mouse::ScrollDelta),
    /// Sideways wheel over a column: its new offset.
    Pan(usize, f32),
    /// A column's horizontal scrollbar moved.
    RailScrolled(usize, f32),
    Scroll(nav::Key),
    BaseScrolled(ScrollPos),
    FilesScrolled(ScrollPos),
    ToggleFiles,
    ToggleBase,
    EditBlock(usize),
    Options(usize),
    OpenFile(PathBuf),
    Reload,
    TakeFile(Side),
    MarkResolved,
    /// Every conflict is staged: go on with the merge, rebase or pick.
    Continue,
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
    /// Take a side's whole file the user has seen as the result.
    Take(PathBuf, Side),
    Continue,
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
            redo: Vec::new(),
            result: Vec::new(),
            layout: Arc::default(),
            result_width: 0,
            active: 0,
            difference: None,
            scroll: ScrollPos::default(),
            pan: [0.0; 3],
            base_scroll: ScrollPos::default(),
            file_scroll: ScrollPos::default(),
            edit: None,
            edit_rows: 0,
            edit_width: 0,
            view_width: 0.0,
            editing_file: false,
            file_edit: None,
            file_edits: Vec::new(),
            loading: true,
            error: None,
            changed: false,
            saving: false,
            resolved_on_disk: false,
            refresh_error: None,
            show_files: false,
            block_actions: false,
            show_base: false,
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
            self.editing_file = false;
            self.file_edit = None;
            self.file_edits.clear();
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
        self.history.clear();
        self.redo.clear();
        self.result_width = 0;
        self.result = vec![Arc::default(); file.blocks.len()];
        self.layout = file.comparison.clone();
        self.file = Some(file);
        self.changed = false;
        self.active = 0;
        self.pan = [0.0; 3];
        true
    }

    pub fn has_draft(&self) -> bool {
        !self.resolved_on_disk
            && (self.editing()
                || self.file_edit.is_some()
                || self.remaining < self.resolutions.len())
    }

    pub fn unresolved(&self) -> Option<usize> {
        if self.resolved_on_disk {
            return Some(0);
        }
        let file = self.file.as_ref()?;
        file.segments.as_ref()?;
        Some(if self.file_edit.is_some() {
            0
        } else {
            self.remaining
        })
    }

    pub fn saving(&mut self, saving: bool) {
        self.saving = saving;
        if saving {
            self.refresh_error = None;
        }
    }

    /// This file is staged: nothing is left to choose in it.
    pub fn is_resolved(&self) -> bool {
        self.resolved_on_disk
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
        self.editing_file = false;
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
        Task::batch(
            std::iter::once(self.scroll_lists(self.scroll.offset))
                .chain((0..3).map(|i| self.sync_rail(i))),
        )
    }

    fn scroll_lists(&self, offset: f32) -> Task<Message> {
        nav::scroll_y(LIST, offset)
    }

    fn sync_rail(&self, column: usize) -> Task<Message> {
        iced::widget::operation::scroll_to(
            RAILS[column],
            iced::widget::scrollable::AbsoluteOffset {
                x: Some(self.pan[column]),
                y: None,
            },
        )
    }

    #[cfg(test)]
    pub fn pan(&self) -> [f32; 3] {
        self.pan
    }

    #[cfg(test)]
    pub fn scroll_offset(&self) -> f32 {
        self.scroll.offset
    }

    /// Rows the active block spans now (with room for an open editor).
    #[cfg(test)]
    pub fn active_rows(&self) -> usize {
        self.layout
            .blocks
            .get(self.active)
            .map_or(0, ExactSizeIterator::len)
    }

    pub fn key(&self, key: nav::Key) -> Option<Message> {
        if self.editing() || self.resolutions.is_empty() {
            return None;
        }
        match key {
            nav::Key::Char('1') => Some(Message::Choose(self.active, Choice::Ours)),
            nav::Key::Char('2') => Some(Message::Choose(self.active, Choice::Theirs)),
            nav::Key::Char('[') => self.active.checked_sub(1).map(Message::SelectBlock),
            nav::Key::Char(']') if self.active + 1 < self.resolutions.len() => {
                Some(Message::SelectBlock(self.active + 1))
            }
            nav::Key::Char('p') => Some(Message::Difference(true)),
            nav::Key::Char('n') => Some(Message::Difference(false)),
            nav::Key::Char('j') => Some(Message::NextUnresolved),
            nav::Key::Char('e') => Some(Message::Edit),
            nav::Key::Char('f') => Some(Message::EditFile),
            nav::Key::Up
            | nav::Key::Down
            | nav::Key::PageUp
            | nav::Key::PageDown
            | nav::Key::Home
            | nav::Key::End => Some(Message::Scroll(key)),
            _ => None,
        }
    }

    fn candidate(&self) -> Option<String> {
        if let Some(edit) = &self.file_edit {
            return Some(edit.text.clone());
        }
        model::draft(self.file.as_ref()?, &self.resolutions, false)
    }

    fn can_apply(&self) -> bool {
        self.can_edit_file() && self.unresolved() == Some(0)
    }

    fn can_edit_file(&self) -> bool {
        !self.loading
            && !self.saving
            && !self.changed
            && !self.resolved_on_disk
            && self.error.is_none()
            && !self.editing()
            && !self.resolutions.is_empty()
    }

    fn can_edit_block(&self) -> bool {
        self.can_edit_file() && self.file_edit.is_none()
    }

    fn rebuild(&mut self) {
        if let Some(file) = &self.file {
            let mut layout = file
                .comparison
                .with_results(&self.result, &self.resolutions);
            if let Some(edit) = &self.file_edit {
                layout = layout.with_file_edit(file, &self.result, &self.resolutions, &edit.text);
            }
            if self.edit.is_some() {
                layout = if self.editing_file {
                    layout.with_tail(self.edit_rows)
                } else {
                    layout.with_room(self.active, self.edit_rows)
                };
            }
            self.layout = Arc::new(layout);
        }
    }

    fn record(&mut self, block: usize, choice: Option<Resolution>) {
        if self
            .resolutions
            .get(block)
            .is_some_and(|slot| *slot != choice)
        {
            let previous = self.set(block, choice);
            self.history.push((block, previous));
            self.redo.clear();
        }
    }

    /// Puts `choice` in `block` and returns what it held.
    fn set(&mut self, block: usize, choice: Option<Resolution>) -> Option<Resolution> {
        let slot = &mut self.resolutions[block];
        self.remaining += usize::from(choice.is_none());
        self.remaining -= usize::from(slot.is_none());
        let previous = std::mem::replace(slot, choice);
        self.refresh_result(block);
        previous
    }

    /// Takes back the last choice: in `block`, or anywhere. Returns the
    /// block it changed.
    fn undo(&mut self, block: Option<usize>) -> Option<usize> {
        let at = match block {
            Some(block) => self.history.iter().rposition(|(b, _)| *b == block)?,
            None => self.history.len().checked_sub(1)?,
        };
        let (block, previous) = self.history.remove(at);
        let current = self.set(block, previous);
        self.redo.push(Redo::Choice(block, current));
        Some(block)
    }

    /// Does again what ⌘Z took back last. Returns the block it changed,
    /// or `None` when it put back an edit of the whole result.
    fn redo(&mut self) -> Option<usize> {
        match self.redo.pop()? {
            Redo::Choice(block, next) => {
                let current = self.set(block, next);
                self.history.push((block, current));
                Some(block)
            }
            Redo::File(edit) => {
                let previous = std::mem::replace(&mut self.file_edit, edit);
                self.file_edits.push(previous);
                self.rebuild();
                None
            }
        }
    }

    /// Takes back the last edit of the whole result.
    fn undo_file_edit(&mut self) {
        let previous = self.file_edits.pop().flatten();
        let current = std::mem::replace(&mut self.file_edit, previous);
        self.redo.push(Redo::File(current));
        self.rebuild();
    }

    /// Whether ⌘⇧Z has something to do again in this file.
    fn can_redo(&self) -> bool {
        self.can_edit_file()
            && match self.redo.last() {
                // Block choices wait while a whole-file result is shown.
                Some(Redo::Choice(..)) => self.file_edit.is_none(),
                Some(Redo::File(_)) => true,
                None => false,
            }
    }

    /// Whether `block` has a choice to take back.
    fn has_history(&self, block: usize) -> bool {
        self.history.iter().any(|(b, _)| *b == block)
    }

    /// Shows the block an undo or redo changed.
    fn changed_block(&mut self, block: Option<usize>, t: &Tokens) -> Task<Message> {
        let Some(block) = block else {
            return Task::none();
        };
        self.active = block;
        self.difference = None;
        self.focused_row = None;
        Task::batch([self.reveal(t), self.color_result()])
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
        self.rebuild();
    }

    /// Puts `edit` in place of the result, keeping the one it replaces for
    /// undo.
    fn replace_file_edit(&mut self, edit: Option<FileEdit>) {
        let previous = std::mem::replace(&mut self.file_edit, edit);
        self.file_edits.push(previous);
        self.redo.clear();
        self.rebuild();
    }

    /// The side whose whole file the result shows, before it is taken.
    fn taking(&self) -> Option<Side> {
        self.file_edit.as_ref().and_then(|edit| edit.take)
    }

    /// Opens the editor on `text`, over the active block or (`file`) the
    /// whole result, with the rows it needs.
    fn open_editor(&mut self, text: &str, file: bool) {
        let content = text_editor::Content::with_text(text);
        self.edit_width = model::display_width(text.lines());
        self.edit = Some(content);
        self.editing_file = file;
        self.edit_rows = self.editor_rows();
        self.refresh_error = None;
        self.rebuild();
    }

    /// Rows the open editor needs: its lines and one spare to type into.
    fn editor_rows(&self) -> usize {
        let lines = self
            .edit
            .as_ref()
            .map_or(0, text_editor::Content::line_count)
            + 1;
        if self.editing_file {
            lines
        } else {
            lines.max(EDITOR_ROWS)
        }
    }

    /// First row of the comparison the editor covers.
    fn editor_top(&self) -> usize {
        if self.editing_file {
            0
        } else {
            self.layout
                .blocks
                .get(self.active)
                .map_or(0, |rows| rows.start)
        }
    }

    /// Width of the result column, where the editor lies.
    fn editor_view_width(&self) -> f32 {
        let columns = view::PORTIONS.map(|portion| crate::widgets::shift::Column {
            portion,
            fixed: 0.0,
            content: 0.0,
            offset: 0.0,
        });
        crate::widgets::shift::column_spans(&columns, self.view_width, 1.0)[1].1
    }

    /// Width the editor is laid out at: its widest line.
    fn editor_content_width(&self, t: &Tokens) -> f32 {
        t.cols(self.edit_width + 4)
    }

    /// Scrolls the comparison and pans the result column so the editor's
    /// cursor stays in view.
    fn follow_cursor(&mut self, t: &Tokens) -> Task<Message> {
        let Some(edit) = &self.edit else {
            return Task::none();
        };
        let cursor = edit.cursor().position;
        let line = edit
            .line(cursor.line)
            .map(|line| line.text.into_owned())
            .unwrap_or_default();
        let prefix = if line.is_char_boundary(cursor.column.min(line.len())) {
            &line[..cursor.column.min(line.len())]
        } else {
            &line
        };
        let x = t.cols(crate::widgets::virtual_list::columns(
            &crate::widgets::format::code_line(prefix),
        ));
        let mut tasks = Vec::new();
        let rh = view::row_height(t);
        #[allow(clippy::cast_precision_loss)]
        let y = (self.editor_top() + cursor.line) as f32 * rh;
        if self.scroll.height > 0.0 {
            let offset = self.scroll.offset;
            let next = if y < offset {
                y
            } else if y + rh > offset + self.scroll.height {
                y + rh - self.scroll.height
            } else {
                offset
            };
            if (next - offset).abs() > 0.5 {
                self.scroll.offset = next;
                tasks.push(self.scroll_lists(next));
            }
        }
        let width = self.editor_view_width();
        if width > 0.0 {
            let margin = t.cols(4).min(width / 3.0);
            let pan = self.pan[1];
            let next = if x < pan + margin {
                (x - margin).max(0.0)
            } else if x > pan + width - margin {
                x - width + margin
            } else {
                pan
            };
            if (next - pan).abs() > 0.5 {
                self.pan[1] = next;
                tasks.push(self.sync_rail(1));
            }
        }
        Task::batch(tasks)
    }

    fn color_result(&self) -> Task<Message> {
        let Some(file) = self.file.clone() else {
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
                        .filter_map(|row| {
                            row.result().map(|line| line.text(&layout, &file, &result))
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
        if let Some(model::ResultLine::Block { block, line }) = self.layout.rows.get(row)?.result()
            && block == self.active
        {
            return Some(line);
        }
        let sources = self.layout.rows.get(row)?.sources;
        let region = self.file.as_ref()?.sources[0].regions.get(self.active)?;
        let line = sources.ours?;
        region.contains(&line).then(|| line - region.start)
    }

    pub fn reveal(&mut self, t: &Tokens) -> Task<Message> {
        if let Some(row) = self.layout.blocks.get(self.active).map(|r| r.start) {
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
            Message::EditBlock(block) | Message::Options(block)
                if block < self.resolutions.len() && self.can_edit_block() =>
            {
                let toggle = self.active != block || !self.block_actions;
                self.active = block;
                self.difference = None;
                self.focused_row = None;
                match m {
                    Message::EditBlock(_) => return self.update(Message::Edit, t),
                    _ => {
                        self.block_actions = toggle;
                        None
                    }
                }
            }
            Message::Choose(block, choice) if self.can_edit_block() => {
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
            Message::ReplaceChoice(block, choice) if self.can_edit_block() => {
                self.record(block, Some(Resolution::Side(choice)));
                None
            }
            Message::Undo if self.can_edit_block() => {
                let _ = self.undo(Some(self.active));
                None
            }
            // An edit of the whole result is the last thing done: it goes first.
            Message::UndoLast if self.file_edit.is_some() => {
                return self.update(Message::UndoFileEdit, t);
            }
            Message::UndoLast if self.can_edit_block() => {
                let block = self.undo(None);
                return (self.changed_block(block, t), None);
            }
            Message::Redo if self.can_redo() => {
                return match self.redo() {
                    Some(block) => (self.changed_block(Some(block), t), None),
                    None => (Task::batch([self.reveal(t), self.color_result()]), None),
                };
            }
            Message::Apply if self.can_apply() => {
                if let Some(side) = self.file_edit.as_ref().and_then(|edit| edit.take) {
                    Some(Output::Take(self.path.clone(), side))
                } else {
                    self.file
                        .as_ref()
                        .zip(self.candidate())
                        .map(|(file, text)| {
                            Output::Apply(self.path.clone(), file.original.clone(), text)
                        })
                }
            }
            Message::AcceptSide(side) if self.can_edit_file() => {
                let slot = if side == Side::Ours { 1 } else { 2 };
                let text = self
                    .file
                    .as_ref()
                    .and_then(|file| file.original.sources[slot].clone());
                // Nothing to show (a deletion), or too large to lay out
                // beside the sources: take it as it is, after asking.
                let Some(text) = text.filter(|text| !too_large_to_preview(text)) else {
                    return (
                        Task::none(),
                        Some(Output::TakeFile(self.path.clone(), side)),
                    );
                };
                if self
                    .file_edit
                    .as_ref()
                    .is_some_and(|edit| edit.take == Some(side))
                {
                    return (Task::none(), None);
                }
                self.replace_file_edit(Some(FileEdit {
                    width: model::display_width(text.lines()),
                    text,
                    take: Some(side),
                }));
                return (Task::batch([self.reveal(t), self.color_result()]), None);
            }
            Message::EditFile if self.can_edit_file() => {
                let draft = self
                    .file_edit
                    .as_ref()
                    .map(|edit| edit.text.clone())
                    .or_else(|| model::draft(self.file.as_ref()?, &self.resolutions, true));
                if let Some(text) = draft {
                    self.open_editor(&text, true);
                    self.show_base = false;
                    return (
                        Task::batch([iced::widget::operation::focus(EDITOR), self.color_result()]),
                        None,
                    );
                }
                None
            }
            Message::UndoFileEdit if self.can_edit_file() && self.file_edit.is_some() => {
                self.undo_file_edit();
                None
            }
            Message::Edit if self.can_edit_block() => {
                if let Some(file) = &self.file
                    && let Some(block) = file.block(self.active)
                {
                    let text = self.resolutions[self.active]
                        .as_ref()
                        .and_then(|choice| file.resolved_text(self.active, choice))
                        .unwrap_or_else(|| block.ours.clone());
                    self.open_editor(&text, false);
                    let scroll = if let Some(row) = self.focused_row {
                        self.jump(row, t)
                    } else {
                        self.reveal(t)
                    };
                    return (
                        Task::batch([
                            iced::widget::operation::focus(EDITOR),
                            scroll,
                            self.color_result(),
                        ]),
                        None,
                    );
                }
                None
            }
            Message::EditAction(action) => {
                let Some(edit) = &mut self.edit else {
                    return (Task::none(), None);
                };
                edit.perform(action);
                let cursor = edit.cursor().position;
                let width = edit
                    .line(cursor.line)
                    .map_or(0, |line| model::display_width(std::iter::once(&*line.text)));
                let rows = self.editor_rows();
                self.edit_width = self.edit_width.max(width);
                if rows != self.edit_rows {
                    self.edit_rows = rows;
                    self.rebuild();
                }
                // Falls through so a new layout gets its highlighting.
                let follow = self.follow_cursor(t);
                let color = if Arc::ptr_eq(&previous_layout, &self.layout) {
                    Task::none()
                } else {
                    self.color_result()
                };
                return (Task::batch([follow, color]), None);
            }
            Message::EditorWheel(delta) => {
                let (dx, dy) = crate::widgets::shift::pixels(delta);
                if dx.abs() > dy.abs() {
                    let width = self.editor_view_width();
                    let max = (self.editor_content_width(t) - width).max(0.0);
                    self.pan[1] = (self.pan[1] - dx).clamp(0.0, max);
                    return (self.sync_rail(1), None);
                }
                let offset = self.scroll.offset - dy;
                let offset = if self.scroll.content > 0.0 {
                    offset.clamp(0.0, (self.scroll.content - self.scroll.height).max(0.0))
                } else {
                    offset.max(0.0)
                };
                self.scroll.offset = offset;
                return (self.scroll_lists(offset), None);
            }
            Message::AcceptEdit if !self.saving && !self.changed && !self.resolved_on_disk => {
                if let Some(edit) = self.edit.take() {
                    let mut text = edit.text();
                    if self.editing_file && too_large_to_preview(&text) {
                        self.edit = Some(edit);
                        self.refresh_error =
                            Some("the edited result is too large to preview".into());
                        return (Task::none(), None);
                    }
                    if self.file.as_ref().is_some_and(|file| {
                        conflict::has_markers(&text, file.original.marker_width)
                    }) {
                        self.edit = Some(edit);
                        self.refresh_error = Some(if self.editing_file {
                            "remove the remaining conflict markers from the result".into()
                        } else {
                            "remove the remaining conflict markers from this block".into()
                        });
                        return (Task::none(), None);
                    }
                    self.refresh_error = None;
                    if self.editing_file {
                        self.editing_file = false;
                        self.replace_file_edit(Some(FileEdit {
                            width: model::display_width(text.lines()),
                            text,
                            take: None,
                        }));
                        return (
                            Task::batch([self.restore_scroll(), self.color_result()]),
                            None,
                        );
                    }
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
                    self.rebuild();
                    return (
                        Task::batch([self.restore_scroll(), self.color_result()]),
                        None,
                    );
                }
                None
            }
            Message::CancelEdit => {
                let open = self.edit.is_some();
                self.edit = None;
                self.editing_file = false;
                self.refresh_error = None;
                if open {
                    self.rebuild();
                    return (
                        Task::batch([self.restore_scroll(), self.color_result()]),
                        None,
                    );
                }
                return (self.restore_scroll(), None);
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
                if self.file_edit.is_some() {
                    return (Task::none(), Some(Output::NextFile));
                }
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
            Message::Scrolled(pos, width) => {
                self.scroll = pos;
                self.view_width = width;
                None
            }
            Message::Pan(column, x) if column < 3 => {
                self.pan[column] = x;
                return (self.sync_rail(column), None);
            }
            Message::RailScrolled(column, x) if column < 3 => {
                self.pan[column] = x;
                None
            }
            Message::Scroll(key) => {
                let row = view::row_height(t);
                let page = (self.scroll.height - row * 2.0).max(row);
                let end = (self.scroll.content - self.scroll.height).max(0.0);
                let offset = match key {
                    nav::Key::Up => self.scroll.offset - row * 3.0,
                    nav::Key::Down => self.scroll.offset + row * 3.0,
                    nav::Key::PageUp => self.scroll.offset - page,
                    nav::Key::PageDown => self.scroll.offset + page,
                    nav::Key::Home => 0.0,
                    nav::Key::End => end,
                    _ => self.scroll.offset,
                };
                // Before the first scroll the list's size is unknown.
                let offset = if self.scroll.content > 0.0 {
                    offset.clamp(0.0, end)
                } else {
                    offset.max(0.0)
                };
                self.scroll.offset = offset;
                return (self.scroll_lists(offset), None);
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
            Message::Continue if self.resolved_on_disk && !self.saving => Some(Output::Continue),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_past_the_preview_limits_is_not_laid_out() {
        assert!(!too_large_to_preview("a\nb\n"));
        assert!(too_large_to_preview(&"x\n".repeat(model::MAX_LINES + 1)));
        assert!(!too_large_to_preview(&"x\n".repeat(model::MAX_LINES)));
        assert!(too_large_to_preview(
            &"x".repeat(gf_git::FILE_PREVIEW_LIMIT + 1)
        ));
    }
}
