//! Full-file conflict comparison and merged draft. Changes
//! reach Git only when the user saves and stages the file.

mod draft;
mod model;
mod view;
mod whole;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use gf_git::conflict::{self, Choice};
use gf_git::{ConflictDocument, Side};
use iced::Task;
use iced::widget::text_editor;

use draft::Draft;
use model::Layout;
pub use model::Prepared;
pub use view::Files;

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

/// One entry of the undo (or redo) history.
#[derive(Debug)]
struct Step {
    draft: Draft,
    /// The conflict to show when this comes back.
    block: usize,
}

/// Most lines the editor of the whole result opens. Laying out its text and
/// lining it up with the sides again happens on the UI thread; choosing for a
/// block costs far less and goes on past this.
const MAX_WHOLE_LINES: usize = 30_000;
const TOO_LONG_TO_EDIT: &str =
    "the whole result opens in the editor up to 30,000 lines · edit single conflicts instead ( e )";
/// What a file can start with to say that it is UTF-8. Not part of its text.
const BOM: char = '\u{feff}';

/// Whether `text` is too much to handle whole on the UI thread.
fn too_large_whole(text: &str) -> bool {
    text.len() > gf_git::FILE_PREVIEW_LIMIT || model::line_count(text) > MAX_WHOLE_LINES
}

#[derive(Debug)]
pub struct State {
    pub path: PathBuf,
    pub request: u64,
    file: Option<Arc<Prepared>>,
    /// The result as it stands.
    draft: Draft,
    /// Drafts before each change, for ⌘Z, and the ones it took back.
    undo: Vec<Step>,
    redo: Vec<Step>,
    layout: Arc<Layout>,
    result_width: usize,
    active: usize,
    difference: Option<usize>,
    scroll: ScrollPos,
    /// Height of a row, from the last message (the theme can change it).
    row_height: f32,
    /// Horizontal offset of each column, in pixels.
    pan: [f32; 3],
    file_scroll: ScrollPos,
    edit: Option<text_editor::Content>,
    /// The editor's text when it opened, to tell whether closing it loses
    /// anything.
    edit_opened: String,
    /// Rows the open editor spans: its lines and one spare. The comparison
    /// makes room for them, so the editor never scrolls on its own.
    edit_rows: usize,
    /// Widest line seen in the open editor, in columns.
    edit_width: usize,
    /// Width of the comparison, from its last scroll.
    view_width: f32,
    editing_file: bool,
    loading: bool,
    error: Option<String>,
    changed: bool,
    saving: bool,
    resolved_on_disk: bool,
    refresh_error: Option<String>,
    /// The file list, where the window is too narrow to always show it.
    show_files: bool,
    /// The block whose bar shows the less common choices.
    more: Option<usize>,
    /// The blocks that show their base.
    bases: BTreeSet<usize>,
    focused_row: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum Message {
    HighlightReady,
    Choose(usize, Choice),
    /// Open a block again.
    Clear(usize),
    /// ⌘Z: undo the last change to this file's result.
    UndoLast,
    /// ⌘⇧Z: make an undone change again.
    Redo,
    Apply,
    Edit,
    EditFile,
    /// Show one side's whole file as the result, to take it on saving.
    AcceptSide(Side),
    EditAction(text_editor::Action),
    AcceptEdit,
    /// Close the editor; asks first when that loses typed text.
    CancelEdit,
    DiscardEdit,
    SelectBlock(usize),
    Difference(bool),
    NextUnresolved,
    Scrolled(ScrollPos, f32),
    /// The comparison's size: a list with nothing to scroll never reports
    /// one through `Scrolled`.
    Resized(iced::Size),
    /// The wheel over the editor: it moves the comparison underneath.
    EditorWheel(iced::mouse::ScrollDelta),
    /// Sideways wheel over a column: its new offset.
    Pan(usize, f32),
    /// A column's horizontal scrollbar moved.
    RailScrolled(usize, f32),
    Scroll(nav::Key),
    FilesScrolled(ScrollPos),
    ToggleFiles,
    /// Show what a block was before both changes, or hide it.
    ToggleBase(usize),
    EditBlock(usize),
    /// Turn a block's bar to the less common choices, or back.
    More(usize),
    OpenFile(PathBuf),
    Reload,
    TakeFile(Side),
    MarkResolved,
    /// Bring the conflict of a file (open or staged) back; asks first.
    Restore(PathBuf),
    /// Give up the merge, rebase or pick; asks first.
    Abort,
    /// Every conflict is staged: go on with the merge, rebase or pick.
    Continue,
    Close,
}

#[derive(Debug)]
pub enum Output {
    Apply(PathBuf, Arc<ConflictDocument>, String),
    /// The open editor holds text that closing it would lose.
    ConfirmDiscardEdit,
    OpenFile(PathBuf),
    NextFile,
    Reload(PathBuf),
    TakeFile(PathBuf, Side),
    MarkResolved(PathBuf),
    /// Take a side's whole file the user has seen as the result.
    Take(PathBuf, Side),
    Restore(PathBuf),
    Abort,
    Continue,
    Close,
}

impl State {
    pub fn loading(path: PathBuf) -> Self {
        Self {
            path,
            request: 0,
            file: None,
            draft: Draft::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            layout: Arc::default(),
            result_width: 0,
            active: 0,
            difference: None,
            scroll: ScrollPos::default(),
            row_height: 0.0,
            pan: [0.0; 3],
            file_scroll: ScrollPos::default(),
            edit: None,
            edit_opened: String::new(),
            edit_rows: 0,
            edit_width: 0,
            view_width: 0.0,
            editing_file: false,
            loading: true,
            error: None,
            changed: false,
            saving: false,
            resolved_on_disk: false,
            refresh_error: None,
            show_files: false,
            more: None,
            bases: BTreeSet::new(),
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
        // Staged from here and taken back (⌘Z): the choices still fit.
        if self.resolved_on_disk
            && self
                .file
                .as_ref()
                .is_some_and(|old| old.original == file.original)
        {
            self.resolved_on_disk = false;
        }
        if self.resolved_on_disk {
            self.file = None;
            self.edit = None;
            self.editing_file = false;
            self.draft = Draft::default();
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
        self.draft = file.draft.clone();
        self.undo.clear();
        self.redo.clear();
        self.result_width = self.draft.width();
        self.layout = self.draft.comparison.clone();
        self.file = Some(file);
        self.more = None;
        self.bases.clear();
        self.changed = false;
        self.active = 0;
        self.pan = [0.0; 3];
        true
    }

    pub fn has_draft(&self) -> bool {
        !self.resolved_on_disk && self.worth_keeping()
    }

    /// Whether leaving this file must keep its state: a draft, or the
    /// choices behind a staged result, which ⌘Z may bring back.
    pub fn worth_keeping(&self) -> bool {
        self.editing()
            || self
                .file
                .as_ref()
                .is_some_and(|file| self.draft.is_touched(file))
    }

    /// The text written by hand here and saved nowhere else: what is in the
    /// open editor, or the result with the edits accepted so far.
    pub fn typed(&self) -> Option<String> {
        if let Some(edit) = &self.edit {
            let text = edit.text();
            if text != self.edit_opened {
                return Some(text);
            }
        }
        let file = self.file.as_ref()?;
        let by_hand = self.draft.gaps_edited(file) && self.draft.take.is_none()
            || (0..self.draft.len())
                .any(|n| self.draft.resolution(n) == Some(&draft::Resolution::Edited));
        (by_hand && !self.resolved_on_disk).then(|| self.draft.text(file))
    }

    /// Whether ⌘Z (or ⌘⇧Z) has nothing of its own to do in this file.
    pub fn out_of_steps(&self, redo: bool) -> bool {
        !self.loading
            && !self.saving
            && !self.editing()
            && if redo {
                self.redo.is_empty()
            } else {
                self.undo.is_empty()
            }
    }

    pub fn unresolved(&self) -> Option<usize> {
        if self.resolved_on_disk {
            return Some(0);
        }
        let file = self.file.as_ref()?;
        file.segments.as_ref()?;
        Some(self.draft.unresolved())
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

    #[cfg(test)]
    pub fn active(&self) -> usize {
        self.active
    }

    /// Where the open editor starts, in rows from the top of the screen.
    #[cfg(test)]
    pub fn editor_row(&self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let top = self.editor_top() as f32;
        top - self.offset() / self.row_height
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
        if self.editing() {
            return None;
        }
        if self.draft.is_empty() {
            // No blocks: the keys take a whole side, or its deletion.
            let file = self.file.as_ref()?;
            let side = match key {
                nav::Key::Char('1') => Side::Ours,
                nav::Key::Char('2') => Side::Theirs,
                nav::Key::Char('j') => return Some(Message::NextUnresolved),
                nav::Key::Up
                | nav::Key::Down
                | nav::Key::PageUp
                | nav::Key::PageDown
                | nav::Key::Home
                | nav::Key::End => return Some(Message::Scroll(key)),
                _ => return None,
            };
            let there = file.original.present[1 + usize::from(side == Side::Theirs)];
            return (there || self.side_missing(side)).then_some(Message::TakeFile(side));
        }
        // A key acts on the active block: one scrolled out of view is shown
        // first, so nothing changes out of sight.
        if matches!(key, nav::Key::Char('1' | '2' | '3' | 'e' | 'b')) && !self.active_in_view() {
            return Some(Message::SelectBlock(self.active));
        }
        match key {
            nav::Key::Char('1') => Some(Message::Choose(self.active, Choice::Ours)),
            nav::Key::Char('2') => Some(Message::Choose(self.active, Choice::Theirs)),
            nav::Key::Char('3') => Some(Message::Choose(self.active, Choice::Both)),
            nav::Key::Char('[') => self.active.checked_sub(1).map(Message::SelectBlock),
            nav::Key::Char(']') if self.active + 1 < self.draft.len() => {
                Some(Message::SelectBlock(self.active + 1))
            }
            nav::Key::Char('p') => Some(Message::Difference(true)),
            nav::Key::Char('n') => Some(Message::Difference(false)),
            nav::Key::Char('j') => Some(Message::NextUnresolved),
            nav::Key::Char('e') => Some(Message::Edit),
            nav::Key::Char('f') => Some(Message::EditFile),
            nav::Key::Char('b') => self
                .base(self.active)
                .map(|_| Message::ToggleBase(self.active)),
            nav::Key::Up
            | nav::Key::Down
            | nav::Key::PageUp
            | nav::Key::PageDown
            | nav::Key::Home
            | nav::Key::End => Some(Message::Scroll(key)),
            _ => None,
        }
    }

    /// What `block` was before both changes. There is none when both sides
    /// added the file.
    fn base(&self, block: usize) -> Option<&draft::Text> {
        self.file.as_ref()?.blocks.get(block)?.base.as_ref()
    }

    /// Rows the base of `block` takes now. An empty one says so in a row.
    fn base_rows(&self, block: usize) -> usize {
        if !self.bases.contains(&block) {
            return 0;
        }
        self.base(block).map_or(0, |base| base.lines.len().max(1))
    }

    /// Rows on screen, or `None` before the list reported its size.
    fn rows_in_view(&self) -> Option<std::ops::Range<usize>> {
        let rh = self.row_height;
        if self.scroll.height <= 0.0 || rh <= 0.0 {
            return None;
        }
        let offset = self.offset();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let row = |y: f32| y.max(0.0) as usize;
        Some(row((offset / rh).ceil())..row(((offset + self.scroll.height) / rh).floor()))
    }

    fn block_in_view(&self, block: usize) -> bool {
        let Some(view) = self.rows_in_view() else {
            return true;
        };
        self.layout
            .span(block)
            .is_none_or(|rows| rows.start < view.end && view.start < rows.end)
    }

    fn active_in_view(&self) -> bool {
        self.block_in_view(self.active)
    }

    /// Makes the first block on screen active once the active one has been
    /// scrolled away.
    fn follow_scroll(&mut self) {
        if self.editing() || self.active_in_view() {
            return;
        }
        if let Some(block) = (0..self.layout.blocks.len()).find(|b| self.block_in_view(*b)) {
            self.active = block;
            self.difference = None;
            self.focused_row = None;
        }
    }

    /// How far the list is really scrolled: `scroll.offset` can be past the
    /// end after a jump, and a list that fits its height never corrects it.
    fn offset(&self) -> f32 {
        if self.scroll.height <= 0.0 || self.row_height <= 0.0 {
            return self.scroll.offset;
        }
        let listing = self.file.as_ref().and_then(|file| file.listing.as_ref());
        let rows = listing.map_or(self.layout.rows.len(), whole::Listing::len);
        #[allow(clippy::cast_precision_loss)]
        let content = rows as f32 * self.row_height;
        self.scroll
            .offset
            .clamp(0.0, (content - self.scroll.height).max(0.0))
    }

    /// The result, once every conflict is resolved.
    fn candidate(&self) -> Option<String> {
        let file = self.file.as_ref()?;
        (!self.draft.is_empty() && self.draft.unresolved() == 0).then(|| self.draft.text(file))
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
            && !self.draft.is_empty()
    }

    fn rebuild(&mut self) {
        let mut layout = self
            .draft
            .comparison
            .with_results(&self.draft, |block| self.base_rows(block));
        if self.edit.is_some() {
            layout = if self.editing_file {
                layout.with_tail(self.edit_rows)
            } else {
                layout.with_room(self.active, self.edit_rows)
            };
        }
        self.layout = Arc::new(layout);
    }

    /// Makes `draft` the result, with the one it replaces on the history.
    fn change(&mut self, draft: Draft) {
        if draft.same(&self.draft) {
            return;
        }
        let draft = std::mem::replace(&mut self.draft, draft);
        let block = self.active;
        self.undo.push(Step { draft, block });
        self.redo.clear();
        self.result_width = self.result_width.max(self.draft.width());
        self.rebuild();
    }

    /// Goes one step back, or forward again, and shows where.
    fn step(&mut self, redo: bool, t: &Tokens) -> Task<Message> {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(Step { draft, block }) = from.pop() else {
            return Task::none();
        };
        let draft = std::mem::replace(&mut self.draft, draft);
        to.push(Step { draft, block });
        self.rebuild();
        self.active = block;
        self.difference = None;
        self.focused_row = None;
        Task::batch([self.reveal(t), self.color_result()])
    }

    /// Opens the editor on `text`, over the active block or (`file`) the
    /// whole result, with the rows it needs.
    fn open_editor(&mut self, text: &str, file: bool) {
        let content = text_editor::Content::with_text(text);
        self.edit_width = model::display_width(text.lines());
        self.edit_opened = content.text();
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

    /// Width the editor is laid out at: its widest line, after the room of
    /// the line numbers.
    fn editor_content_width(&self, t: &Tokens) -> f32 {
        self.editor_indent(t) + t.cols(self.edit_width + 4)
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
            let offset = self.offset();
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
        let width = self.editor_view_width() - self.editor_indent(t);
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
        if self.file.is_none() {
            return Task::none();
        }
        let layout = self.layout.clone();
        let path = self.path.clone();
        let draft = self.draft.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let lines: Vec<_> = layout
                        .rows
                        .iter()
                        .filter_map(|row| row.result.map(|line| line.text(&draft)))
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
        if let Some(model::ResultLine::Block { block, line }) = self.layout.rows.get(row)?.result
            && block == self.active
        {
            return Some(line);
        }
        let sources = self.layout.rows.get(row)?.sources;
        let region = self.file.as_ref()?.sources[0].regions.get(self.active)?;
        let line = sources.ours?;
        // An open block without a choice starts with its `<<<<<<<` line.
        let marker = usize::from(self.draft.is_open(self.active));
        region.contains(&line).then(|| line - region.start + marker)
    }

    pub fn reveal(&mut self, t: &Tokens) -> Task<Message> {
        if let Some((rows, span)) = self
            .layout
            .blocks
            .get(self.active)
            .cloned()
            .zip(self.layout.span(self.active))
        {
            let lines = self.jump(rows.start, t);
            // Its bar too, unless a long base stands between the two.
            #[allow(clippy::cast_precision_loss)]
            let above = (rows.start + 1 - span.start) as f32 * view::row_height(t);
            if rows.start - span.start < 2 || above > self.scroll.height / 2.0 {
                return lines;
            }
            #[allow(clippy::cast_precision_loss)]
            let offset = span.start.saturating_sub(1) as f32 * view::row_height(t);
            self.scroll.offset = offset;
            self.scroll_lists(offset)
        } else {
            self.scroll.offset = 0.0;
            self.scroll_lists(0.0)
        }
    }

    /// Makes `block` the active one, where it is.
    fn activate(&mut self, block: usize) {
        self.active = block;
        self.difference = None;
        self.focused_row = None;
        self.more = None;
    }

    fn more_open(&self, block: usize) -> bool {
        self.more == Some(block) && self.active == block
    }

    fn select(&mut self, block: usize, t: &Tokens) -> Task<Message> {
        if block >= self.draft.len() || self.edit.is_some() {
            return Task::none();
        }
        self.activate(block);
        // The list over the code (a narrow window) has done its part.
        self.show_files = false;
        self.reveal(t)
    }

    /// Closes the editor and puts its text in the result, or says why not.
    fn accept_edit(&mut self) -> Task<Message> {
        let (Some(file), Some(edit)) = (&self.file, &self.edit) else {
            return Task::none();
        };
        let mut text = edit.text();
        let draft = if self.editing_file {
            if too_large_whole(&text) {
                Err("the edited result is too large to preview".to_owned())
            } else {
                if self.draft.gap(0).text.starts_with(BOM) && !text.starts_with(BOM) {
                    text.insert(0, BOM);
                }
                self.draft.with_text(file, &text).ok_or_else(|| {
                    "remove the remaining conflict markers, or leave that conflict whole to resolve it later".to_owned()
                })
            }
        } else {
            let width = file.original.marker_width;
            if conflict::has_markers(&text, width)
                || conflict::separator_count(&text, width)
                    > self.draft.own_separators(file, self.active)
            {
                Err("remove the remaining conflict markers from this block".to_owned())
            } else {
                // A block must not run into the line after it. An empty one
                // is a deletion and stays so.
                if self.draft.followed(self.active) && !text.is_empty() && !text.ends_with('\n') {
                    text.push_str(file.line_end);
                }
                Ok(self.draft.with_edit(self.active, text))
            }
        };
        // Said while the text is still open, not when the file is saved.
        let written = file.original.check_encoding(&edit.text());
        match draft.and_then(|draft| written.map(|()| draft).map_err(|e| e.to_string())) {
            Ok(draft) => {
                self.refresh_error = None;
                self.edit = None;
                self.editing_file = false;
                self.change(draft);
                // Also without a change: the editor's room goes.
                self.rebuild();
                Task::batch([self.restore_scroll(), self.color_result()])
            }
            Err(error) => {
                self.refresh_error = Some(error);
                Task::none()
            }
        }
    }

    pub fn update(&mut self, m: Message, t: &Tokens) -> (Task<Message>, Option<Output>) {
        let previous_layout = self.layout.clone();
        self.row_height = view::row_height(t);
        let output = match m {
            Message::EditBlock(block) if block < self.draft.len() && self.can_edit_file() => {
                self.activate(block);
                return self.update(Message::Edit, t);
            }
            Message::More(block) if block < self.draft.len() && self.can_edit_file() => {
                let open = self.more_open(block);
                self.activate(block);
                self.more = (!open).then_some(block);
                None
            }
            Message::ToggleBase(block) if !self.editing() && self.base(block).is_some() => {
                self.activate(block);
                if !self.bases.remove(&block) {
                    self.bases.insert(block);
                }
                self.rebuild();
                // The result itself is the same: so are its colors.
                if let Some(spans) = previous_layout.result_spans.get() {
                    let _ = self.layout.result_spans.set(spans.clone());
                    return (Task::none(), None);
                }
                None
            }
            Message::Choose(block, choice) if self.can_edit_file() => {
                if block >= self.draft.len() {
                    return (Task::none(), None);
                }
                self.activate(block);
                if let Some(draft) = self
                    .file
                    .as_ref()
                    .and_then(|file| self.draft.with_choice(file, block, choice))
                    // The block of a side taken whole already reads so.
                    .filter(|draft| !draft.same_choice(&self.draft, block))
                {
                    self.change(draft);
                }
                None
            }
            Message::Clear(block) if self.can_edit_file() && self.draft.chosen(block).is_some() => {
                self.activate(block);
                self.change(self.draft.reopened(block));
                None
            }
            Message::UndoLast if self.can_edit_file() => return (self.step(false, t), None),
            Message::Redo if self.can_edit_file() => return (self.step(true, t), None),
            Message::Apply if self.can_apply() => {
                if let Some(side) = self.draft.take {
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
                if self.draft.take == Some(side) {
                    return (Task::none(), None);
                }
                // Nothing to show (a deletion), or too large to lay out
                // beside the sources: take it as it is, after asking.
                let draft = self.file.as_ref().and_then(|file| {
                    let text = file.index_text(if side == Side::Ours { 1 } else { 2 })?;
                    if too_large_whole(&text) {
                        return None;
                    }
                    self.draft.with_side(file, side)
                });
                let Some(draft) = draft else {
                    return (
                        Task::none(),
                        Some(Output::TakeFile(self.path.clone(), side)),
                    );
                };
                self.change(draft);
                return (Task::batch([self.reveal(t), self.color_result()]), None);
            }
            Message::EditFile if self.can_edit_file() => {
                let text = self.file.as_ref().map(|file| self.draft.text(file));
                if text.as_deref().is_some_and(too_large_whole) {
                    self.refresh_error = Some(TOO_LONG_TO_EDIT.into());
                    return (Task::none(), None);
                }
                if let Some(text) = text {
                    let text = text.strip_prefix(BOM).unwrap_or(&text);
                    self.bases.clear();
                    self.open_editor(text, true);
                    return (
                        Task::batch([iced::widget::operation::focus(EDITOR), self.color_result()]),
                        None,
                    );
                }
                None
            }
            Message::Edit if self.can_edit_file() => {
                if let Some(file) = &self.file
                    && self.active < self.draft.len()
                {
                    // Both sides, marked: starting from one of them would
                    // drop the other without a word.
                    let text = self
                        .draft
                        .chosen(self.active)
                        .map_or(file.raw(self.active), |chosen| &chosen.text.text)
                        .to_owned();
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
                let offset = self.offset() - dy;
                let offset = if self.scroll.content > 0.0 {
                    offset.clamp(0.0, (self.scroll.content - self.scroll.height).max(0.0))
                } else {
                    offset.max(0.0)
                };
                self.scroll.offset = offset;
                return (self.scroll_lists(offset), None);
            }
            Message::AcceptEdit if !self.saving && !self.changed && !self.resolved_on_disk => {
                return (self.accept_edit(), None);
            }
            Message::CancelEdit
                if self
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.text() != self.edit_opened) =>
            {
                Some(Output::ConfirmDiscardEdit)
            }
            Message::CancelEdit | Message::DiscardEdit => {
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
                // Around the file, and last the active one itself.
                let count = self.draft.len();
                let next = (1..=count)
                    .map(|i| (self.active + i) % count)
                    .find(|block| self.draft.is_open(*block));
                if let Some(next) = next {
                    return (self.select(next, t), None);
                }
                Some(Output::NextFile)
            }
            Message::Scrolled(pos, width) => {
                self.scroll = pos;
                self.view_width = width;
                self.follow_scroll();
                None
            }
            Message::Resized(size) => {
                self.scroll.height = size.height;
                self.view_width = size.width;
                self.scroll.offset = self.offset();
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
            Message::FilesScrolled(pos) => {
                self.file_scroll = pos;
                None
            }
            Message::ToggleFiles => {
                self.show_files = !self.show_files;
                None
            }
            Message::OpenFile(path) => Some(Output::OpenFile(path)),
            Message::Reload if self.changed && !self.saving => {
                Some(Output::Reload(self.path.clone()))
            }
            Message::TakeFile(side) if !self.saving && !self.changed && !self.resolved_on_disk => {
                // On screen, and all there is on disk: nothing goes unseen.
                let seen = self
                    .file
                    .as_ref()
                    .and_then(|file| file.listing.as_ref())
                    .is_some_and(|shown| shown.side == Some(side) && shown.on_disk);
                Some(if seen {
                    Output::Take(self.path.clone(), side)
                } else {
                    Output::TakeFile(self.path.clone(), side)
                })
            }
            Message::MarkResolved if !self.saving && !self.changed && !self.resolved_on_disk => {
                // Shown as it is on disk: saved like a result, which checks
                // that it still is.
                let shown = self.file.as_ref().and_then(|file| {
                    file.listing.as_ref().filter(|shown| shown.side.is_none())?;
                    Some((file.original.clone(), file.original.worktree.clone()?))
                });
                Some(match shown {
                    Some((original, text)) => Output::Apply(self.path.clone(), original, text),
                    None => Output::MarkResolved(self.path.clone()),
                })
            }
            Message::Restore(path) if !self.saving => Some(Output::Restore(path)),
            Message::Abort if !self.saving => Some(Output::Abort),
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
            let text = f.original.worktree.as_deref();
            !text.map_or(f.original.marked, |text| {
                conflict::has_markers(text, f.original.marker_width)
            })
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
        assert!(!too_large_whole("a\nb\n"));
        assert!(too_large_whole(&"x\n".repeat(MAX_WHOLE_LINES + 1)));
        assert!(!too_large_whole(&"x\n".repeat(MAX_WHOLE_LINES)));
        assert!(too_large_whole(&"x".repeat(gf_git::FILE_PREVIEW_LIMIT + 1)));
    }
}
