//! The conflicted file as three texts: both sides, and between them the
//! result, which is edited in place. Changes reach Git only when the user
//! saves and stages the file.

#[cfg(test)]
mod benchmark;
mod draft;
mod model;
mod pane;
mod text;
mod view;
mod whole;
mod words;

use std::path::PathBuf;
use std::sync::Arc;

use gf_git::conflict;
use gf_git::{ConflictDocument, Side};
use iced::Task;

use draft::Draft;
pub use model::Prepared;
pub use text::Action;
#[cfg(test)]
pub use text::Place;
pub use view::Files;

use crate::features::context_menu::{Entry, Menu};
use crate::highlight::Spans;
use crate::nav;
use crate::theme::Tokens;
use crate::widgets::file_search::{self, Hit, Search};
use crate::widgets::virtual_list::ScrollPos;

/// The vertical scrollbar all three texts share.
const LIST: &str = "conflict-rows";
/// Each column's horizontal scrollbar, under it.
const RAILS: [&str; 3] = [
    "conflict-left-rail",
    "conflict-result-rail",
    "conflict-right-rail",
];
/// The result, as a text field.
pub const EDITOR: &str = "conflict-result-editor";

/// The field of the search in the result.
pub const FIND: &str = "conflict-find";
/// The files dropped down from the header.
const FILES: &str = "conflict-files";

/// Whether `text` is too much to take whole beside the sources.
fn too_large_whole(text: &str) -> bool {
    text.len() > gf_git::FILE_PREVIEW_LIMIT || model::line_count(text) > model::MAX_LINES
}

#[derive(Debug)]
pub struct State {
    pub path: PathBuf,
    pub request: u64,
    file: Option<Arc<Prepared>>,
    /// The result as it stands, with its undo history.
    draft: Draft,
    /// Widest line seen in the result, in columns.
    width: usize,
    /// The conflict the keys act on.
    active: usize,
    /// `offset` counts along the way through all three texts, where each
    /// stretch is as long as in the text that has the most of it.
    scroll: ScrollPos,
    /// Height of a row, from the last message (the theme can change it).
    row_height: f32,
    /// Horizontal offset of each column, in pixels.
    pan: [f32; 3],
    file_scroll: ScrollPos,
    /// Width of the comparison.
    view_width: f32,
    /// The colors of the result are being worked out.
    coloring: bool,
    loading: bool,
    error: Option<String>,
    changed: bool,
    saving: bool,
    resolved_on_disk: bool,
    refresh_error: Option<String>,
    /// Why the last key did nothing.
    hint: Option<&'static str>,
    /// The list of files is dropped down.
    show_files: bool,
    /// The file the keys are at in it, once they moved.
    pointed: Option<usize>,
    /// ⌘F in the result.
    find: Search<()>,
    /// The search runs again for a changed text: the view stays put.
    finding_again: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Take a side's lines for a conflict, below the other side's if those
    /// were taken before.
    Accept(usize, Side),
    /// Take a side's lines and leave the other's out.
    AcceptOnly(usize, Side),
    /// Leave a side's lines out.
    Ignore(usize, Side),
    /// The conflict is resolved as it reads now.
    Keep(usize),
    /// Bring a conflict back as it was at the start.
    Reopen(usize),
    /// Put both changes together where they are to different words: in one
    /// conflict, or in all of them.
    Combine(Option<usize>),
    /// Bring every conflict back; asks first.
    StartOver,
    StartOverNow,
    /// ⌘Z: undo the last change to this file's result.
    UndoLast,
    /// ⌘⇧Z: make an undone change again.
    Redo,
    /// Something done in the result with the keyboard or the mouse.
    Act(Action),
    /// Put the keyboard in the result.
    Edit,
    /// Colors of the result, for the text of this revision.
    Colored(PathBuf, u64, Vec<Spans>),
    Apply,
    /// Show one side's whole file as the result, to take it on saving.
    AcceptSide(Side),
    SelectBlock(usize),
    NextUnresolved,
    Scrolled(ScrollPos),
    /// The comparison's size: a list with nothing to scroll never reports
    /// one through `Scrolled`.
    Resized(iced::Size),
    /// The wheel over a column: pixels sideways and down.
    Wheel(usize, f32, f32),
    /// Sideways wheel over a column: its new offset.
    Pan(usize, f32),
    /// A column's horizontal scrollbar moved.
    RailScrolled(usize, f32),
    Scroll(nav::Key),
    FilesScrolled(ScrollPos),
    /// Drops the list of files down, or closes it.
    ShowFiles(bool),
    /// ↑ / ↓ in that list.
    PointFile(usize),
    /// A right-click in the result: what can be done there.
    Menu,
    /// Picked in that menu, which had the keyboard.
    FromMenu(Box<Message>),
    Copy {
        cut: bool,
    },
    Paste,
    FindOpen,
    FindClose,
    FindQuery(String),
    FindMove {
        back: bool,
    },
    FindResults(u64, Arc<[Hit<()>]>),
    FindToggle(file_search::Toggle),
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
    /// Bring every conflict of the file back?
    ConfirmStartOver,
    Menu(Menu<Message>),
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
            width: 0,
            active: 0,
            scroll: ScrollPos::default(),
            row_height: 0.0,
            pan: [0.0; 3],
            file_scroll: ScrollPos::default(),
            view_width: 0.0,
            coloring: false,
            loading: true,
            error: None,
            changed: false,
            saving: false,
            resolved_on_disk: false,
            refresh_error: None,
            hint: None,
            show_files: false,
            pointed: None,
            find: Search::default(),
            finding_again: false,
        }
    }

    pub fn reload(&mut self, request: u64, waiting: bool) {
        self.request = request;
        // Colors on their way when the file was left never came.
        self.coloring = false;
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
        self.find.close();
        let revision = self.draft.revision + 1;
        self.draft = if file.blocks.is_empty() {
            Draft::default()
        } else {
            Draft::new(&file)
        };
        self.draft.revision = revision;
        self.width = model::display_width(file.start.iter().map(|line| text::bare(line)));
        self.file = Some(file);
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
        self.draft.is_touched()
    }

    /// The result, when some of it was typed here and is saved nowhere else.
    pub fn typed(&self) -> Option<String> {
        let file = self.file.as_ref()?;
        (self.draft.has_typed() && !self.resolved_on_disk).then(|| self.draft.text(file))
    }

    /// Whether ⌘Z (or ⌘⇧Z) has nothing of its own to do in this file.
    pub fn out_of_steps(&self, redo: bool) -> bool {
        !self.loading
            && !self.saving
            && if redo {
                !self.draft.can_redo()
            } else {
                !self.draft.is_touched()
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

    pub fn resolved_on_disk(&mut self) {
        self.resolved_on_disk = true;
        self.loading = false;
        self.error = None;
        self.refresh_error = None;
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

    /// The result as it is on screen.
    #[cfg(test)]
    pub fn result(&self) -> String {
        self.draft.text.lines.concat()
    }

    /// The first line of each text on screen.
    #[cfg(test)]
    pub fn tops(&self) -> [f32; 3] {
        self.offsets(self.offset(), self.row_height)
            .map(|y| y / self.row_height)
    }

    pub fn key(&self, key: nav::Key) -> Option<Message> {
        use nav::Key;
        let scrolls = matches!(
            key,
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End
        );
        if scrolls {
            return Some(Message::Scroll(key));
        }
        if key == Key::Char('f') {
            return Some(Message::ShowFiles(true));
        }
        if key == Key::Char('j') {
            return Some(Message::NextUnresolved);
        }
        if self.draft.is_empty() {
            // No blocks: the keys take a whole side, or its deletion.
            let file = self.file.as_ref()?;
            let side = match key {
                Key::Char('1') => Side::Ours,
                Key::Char('2') => Side::Theirs,
                _ => return None,
            };
            let there = file.original.present[1 + usize::from(side == Side::Theirs)];
            return (there || self.side_missing(side)).then_some(Message::TakeFile(side));
        }
        let active = self.active;
        let action = match key {
            Key::Char('1') => Message::Accept(active, Side::Ours),
            Key::Char('2') => Message::Accept(active, Side::Theirs),
            Key::Char('3') => Message::Ignore(active, Side::Ours),
            Key::Char('4') => Message::Ignore(active, Side::Theirs),
            Key::Char('k') => Message::Keep(active),
            Key::Char('r') => Message::Reopen(active),
            Key::Char('e') => return Some(Message::Edit),
            Key::Char('s') => return Some(Message::Combine(None)),
            Key::Char('[') => return active.checked_sub(1).map(Message::SelectBlock),
            Key::Char(']') => {
                let next = active + 1;
                return (next < self.draft.len()).then_some(Message::SelectBlock(next));
            }
            _ => return None,
        };
        // A key acts on the active block: one scrolled out of view is shown
        // first, so nothing changes out of sight.
        Some(if self.in_view(active) {
            action
        } else {
            Message::SelectBlock(active)
        })
    }

    /// Rows there are to scroll through, with one to spare at the end.
    fn length(&self) -> usize {
        let listing = self.file.as_ref().and_then(|file| file.listing.as_ref());
        listing.map_or(self.draft.axis.len + 1, whole::Listing::len)
    }

    /// The furthest the lists scroll; `None` while their size is unknown.
    fn end(&self) -> Option<f32> {
        if self.scroll.height <= 0.0 || self.row_height <= 0.0 {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let content = self.length() as f32 * self.row_height;
        Some((content - self.scroll.height).max(0.0))
    }

    /// How far the lists are really scrolled: `scroll.offset` can be past
    /// the end after a jump, and what fits its height never corrects it.
    fn offset(&self) -> f32 {
        let offset = self.scroll.offset.max(0.0);
        self.end().map_or(offset, |end| offset.min(end))
    }

    /// How far each text is scrolled with the lists at `offset`: they meet
    /// a third down the view, where jumps bring a conflict.
    fn offsets(&self, offset: f32, row_height: f32) -> [f32; 3] {
        let meet = f64::from(self.scroll.height / 3.0);
        let row = f64::from(row_height);
        let lines = self.draft.axis.lines((f64::from(offset) + meet) / row);
        #[allow(clippy::cast_possible_truncation)]
        lines.map(|line| (line * row - meet).max(0.0) as f32)
    }

    /// Scrolls the lists to `offset`, or as near as they go.
    fn scroll_to(&mut self, offset: f32) -> Task<Message> {
        self.scroll.offset = offset;
        self.scroll.offset = self.offset();
        self.scroll_lists(self.scroll.offset)
    }

    fn in_view(&self, block: usize) -> bool {
        let Some(link) = self.draft.link(block).filter(|_| self.end().is_some()) else {
            return true;
        };
        let top = self.offsets(self.offset(), self.row_height)[1];
        #[allow(clippy::cast_precision_loss)]
        let [start, end] = [
            link.result.start,
            link.result.end.max(link.result.start + 1),
        ]
        .map(|row| row as f32 * self.row_height - top);
        end > self.row_height * 0.5 && start < self.scroll.height - self.row_height * 0.5
    }

    /// Makes the first conflict on screen active once the active one has
    /// been scrolled away.
    fn follow_scroll(&mut self) {
        if !self.in_view(self.active)
            && let Some(block) = (0..self.draft.len()).find(|block| self.in_view(*block))
        {
            self.active = block;
        }
    }

    /// The result, once every conflict is resolved.
    fn candidate(&self) -> Option<String> {
        let file = self.file.as_ref()?;
        (!self.draft.is_empty() && self.draft.unresolved() == 0).then(|| self.draft.text(file))
    }

    fn can_apply(&self) -> bool {
        self.can_edit() && self.unresolved() == Some(0)
    }

    fn can_edit(&self) -> bool {
        !self.loading
            && !self.saving
            && !self.changed
            && !self.resolved_on_disk
            && self.error.is_none()
            && !self.draft.is_empty()
    }

    /// Why `text` must not be saved: a marker was left in it, or it cannot
    /// be written in the file's encoding.
    fn trouble_in(&self, file: &Prepared, text: &str) -> Option<String> {
        let width = file.original.marker_width;
        let own = file.original.sources.iter().flatten();
        let markers = conflict::has_markers(text, width)
            && !own.clone().any(|own| conflict::has_markers(own, width));
        let count = |text: &str| conflict::separator_count(text, width);
        if markers || count(text) > own.map(|own| count(own)).sum::<usize>() {
            return Some("remove the conflict markers from the result first".into());
        }
        let written = file.original.check_encoding(text);
        written.err().map(|error| error.to_string())
    }

    /// Works out the colors of the result again, off the UI thread.
    fn color(&mut self) -> Task<Message> {
        if self.coloring
            || self.draft.is_empty()
            || self.draft.text.lines.len() > model::MAX_COLORED
        {
            return Task::none();
        }
        self.coloring = true;
        let lines = self.draft.text.lines.clone();
        let (path, revision) = (self.path.clone(), self.draft.revision);
        let of = path.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let lines: Vec<_> = lines.iter().map(|line| text::bare(line)).collect();
                    model::highlight_lines(&path, &lines)
                })
                .await
                .unwrap_or_default()
            },
            move |spans| Message::Colored(of.clone(), revision, spans),
        )
    }

    /// Shows a loaded file: its first conflict, and its colors.
    pub fn reveal(&mut self, t: &Tokens) -> Task<Message> {
        self.row_height = view::row_height(t);
        Task::batch([self.show(), self.color()])
    }

    /// Brings the active conflict where the three texts meet.
    fn show(&mut self) -> Task<Message> {
        #[allow(clippy::cast_precision_loss)]
        let along = self.draft.along(self.active) as f32 * self.row_height;
        let above = if self.scroll.height > 0.0 {
            self.scroll.height / 3.0
        } else {
            self.row_height * 2.0
        };
        self.scroll_to(along - above)
    }

    fn select(&mut self, block: usize) -> Task<Message> {
        if block >= self.draft.len() {
            return Task::none();
        }
        self.active = block;
        // The list over the code has done its part.
        self.show_files = false;
        self.show()
    }

    /// Scrolls just enough to have the cursor of the result in view.
    fn follow_cursor(&mut self, t: &Tokens) -> Task<Message> {
        let text = &self.draft.text;
        let cursor = text.cursor.at;
        let row = text.row(cursor.line);
        self.width = self.width.max(text::shown_columns(row));
        let x = t.cols(text::shown_columns(&row[..cursor.column]));
        let mut tasks = Vec::new();
        if let Some(end) = self.end() {
            let (rh, height) = (self.row_height, self.scroll.height);
            #[allow(clippy::cast_precision_loss)]
            let y = cursor.line as f32 * rh;
            let top = self.offsets(self.offset(), rh)[1];
            let wanted = if y < top { y } else { y + rh - height };
            if y < top || y + rh > top + height {
                // The lists go further than the result where a side is
                // longer: look for the place that puts it there.
                let (mut low, mut high) = (0.0, end);
                for _ in 0..40 {
                    let middle = f32::midpoint(low, high);
                    if self.offsets(middle, rh)[1] < wanted {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                tasks.push(self.scroll_to(high));
            }
        }
        let width = view::Geometry::of(self, t).code(1, self.view_width);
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

    /// Goes one step back, or forward again, and shows where.
    fn step(&mut self, redo: bool, t: &Tokens) -> Task<Message> {
        let before = self.draft.conflicts().to_vec();
        let revision = self.draft.revision;
        if !self.draft.step(redo) {
            return Task::none();
        }
        let decided =
            |a: &draft::Conflict, b: &draft::Conflict| (a.done, a.taken) != (b.done, b.taken);
        let changed = before
            .iter()
            .zip(self.draft.conflicts())
            .position(|(a, b)| decided(a, b));
        let place = match changed {
            Some(block) => {
                self.active = block;
                if self.in_view(block) {
                    Task::none()
                } else {
                    self.show()
                }
            }
            None => self.follow_cursor(t),
        };
        let color = if self.draft.revision == revision {
            Task::none()
        } else {
            self.color()
        };
        Task::batch([place, color])
    }

    /// Changes the result with `change`, for conflict `block`; `sorry` says
    /// why nothing changed.
    fn decide(
        &mut self,
        block: usize,
        sorry: &'static str,
        change: impl FnOnce(&mut Draft, &Prepared) -> bool,
    ) -> Task<Message> {
        let Some(file) = self.file.clone().filter(|_| self.can_edit()) else {
            return Task::none();
        };
        if block < self.draft.len() {
            self.active = block;
        }
        if !change(&mut self.draft, &file) {
            self.hint = Some(sorry);
            return Task::none();
        }
        self.refresh_error = None;
        let lines = self.draft.link(block).map(|link| link.result.clone());
        for row in lines.unwrap_or(0..self.draft.text.lines.len()) {
            let columns = text::shown_columns(self.draft.text.row(row));
            self.width = self.width.max(columns);
        }
        self.color()
    }

    pub fn update(&mut self, m: Message, t: &Tokens) -> (Task<Message>, Option<Output>) {
        let revision = self.draft.revision;
        let (task, output) = self.apply(m, t);
        if self.draft.revision == revision || !self.find.is_open() {
            return (task, output);
        }
        (Task::batch([task, self.search(true)]), output)
    }

    /// Whether the list of files has the keys.
    pub fn lists_files(&self) -> bool {
        self.show_files
    }

    /// Scrolls the list of files to the one at `index`.
    pub fn reveal_file(index: usize, t: &Tokens) -> Task<Message> {
        file_search::reveal_row(FILES, index, view::file_height(t))
    }

    /// The file the keys are at in the list, once they moved.
    pub fn pointed_file(&self) -> Option<usize> {
        self.pointed
    }

    pub fn find_is_open(&self) -> bool {
        self.find.is_open()
    }

    fn can_find(&self) -> bool {
        !self.draft.is_empty() && !self.resolved_on_disk
    }

    /// Looks for the query in the result; `again` because the text changed.
    fn search(&mut self, again: bool) -> Task<Message> {
        self.finding_again = again;
        let Some((generation, query)) = self.find.restart() else {
            return Task::none();
        };
        let lines = self.draft.text.lines.clone();
        let options = self.find.options();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let rows = lines.iter().map(|line| text::bare(line)).enumerate();
                    file_search::matches(&query, options, rows.map(|(row, line)| (row, (), line)))
                })
                .await
                .unwrap_or_default()
            },
            move |hits| Message::FindResults(generation, hits),
        )
    }

    /// Selects the match the search is at, and shows it.
    fn go_to_match(&mut self, t: &Tokens) -> Task<Message> {
        let Some(hit) = self.find.active_match() else {
            return Task::none();
        };
        let (line, range) = (hit.row as usize, hit.range());
        for (column, extend) in [(range.start, false), (range.end, true)] {
            let at = text::Place::new(line, column);
            self.draft.act(&Action::Press { at, extend });
        }
        if let Some(block) = self.draft.conflict_at(line) {
            self.active = block;
        }
        self.follow_cursor(t)
    }

    /// What a right-click in the result offers.
    fn menu(&self) -> Menu<Message> {
        let item = |key, label: &str, shortcut: &str, hint: &str, message| {
            Entry::item(key, label, hint, Message::FromMenu(Box::new(message))).shortcut(shortcut)
        };
        let mut entries = Vec::new();
        if self.can_undo() {
            entries.push(item('u', "undo", "⌘Z", "", Message::UndoLast));
        }
        if self.can_redo() {
            entries.push(item('r', "redo", "⌘⇧Z", "", Message::Redo));
        }
        if !entries.is_empty() {
            entries.push(Entry::Separator);
        }
        let what = if self.draft.text.cursor.selection().is_some() {
            ""
        } else {
            "this line"
        };
        entries.extend([
            item('x', "cut", "⌘X", what, Message::Copy { cut: true }),
            item('c', "copy", "⌘C", what, Message::Copy { cut: false }),
            item('v', "paste", "⌘V", "", Message::Paste),
            item(
                'd',
                "duplicate",
                "⌘D",
                what,
                Message::Act(Action::Duplicate),
            ),
            Entry::Separator,
            item('a', "select all", "⌘A", "", Message::Act(Action::SelectAll)),
            Entry::item('f', "find", "", Message::FindOpen).shortcut("⌘F"),
        ]);
        Menu {
            title: "Result".into(),
            entries,
        }
    }

    fn can_undo(&self) -> bool {
        self.can_edit() && self.draft.is_touched()
    }

    fn can_redo(&self) -> bool {
        self.can_edit() && self.draft.can_redo()
    }

    fn apply(&mut self, m: Message, t: &Tokens) -> (Task<Message>, Option<Output>) {
        const RESOLVED: &str = "this conflict is resolved · r opens it again";
        const DECIDED: &str = "that side is settled already · r opens the conflict again";
        self.row_height = view::row_height(t);
        if !matches!(
            m,
            Message::Scrolled(_)
                | Message::Resized(_)
                | Message::RailScrolled(..)
                | Message::Colored(..)
                | Message::FindResults(..)
        ) {
            self.hint = None;
        }
        let task = match m {
            Message::Accept(block, side) => self.decide(block, DECIDED, |draft, file| {
                draft.accept(file, block, side, false)
            }),
            Message::AcceptOnly(block, side) => self.decide(block, DECIDED, |draft, file| {
                draft.accept(file, block, side, true)
            }),
            Message::Ignore(block, side) => {
                self.decide(block, DECIDED, |draft, _| draft.ignore(block, side))
            }
            Message::Keep(block) => self.decide(block, RESOLVED, |draft, _| draft.keep(block)),
            Message::Reopen(block) => self.decide(block, "this conflict is open", |draft, file| {
                draft.reopen(file, block)
            }),
            Message::Combine(block) => self.decide(
                block.unwrap_or(usize::MAX),
                "no conflict here is simple: each has the same words changed on both sides",
                |draft, file| draft.combine(file, block),
            ),
            Message::StartOver if self.can_edit() && self.draft.is_touched() => {
                return (Task::none(), Some(Output::ConfirmStartOver));
            }
            Message::StartOverNow => {
                self.decide(usize::MAX, "nothing was changed", Draft::start_over)
            }
            Message::UndoLast if self.can_edit() => self.step(false, t),
            Message::Redo if self.can_edit() => self.step(true, t),
            Message::Act(action) if self.can_edit() => {
                let revision = self.draft.revision;
                self.draft.act(&action);
                if let Some(block) = self.draft.conflict_at(self.draft.text.cursor.at.line) {
                    self.active = block;
                }
                // The whole text selected: there is nowhere to go.
                let follow = if action == Action::SelectAll {
                    Task::none()
                } else {
                    self.follow_cursor(t)
                };
                if self.draft.revision == revision {
                    follow
                } else {
                    self.refresh_error = None;
                    Task::batch([follow, self.color()])
                }
            }
            Message::Edit if self.can_edit() => {
                let link = self.draft.link(self.active).map(|link| link.result.clone());
                let mut tasks = vec![iced::widget::operation::focus(EDITOR)];
                if self.draft.open_line(self.active) {
                    self.refresh_error = None;
                    tasks.extend([self.follow_cursor(t), self.color()]);
                } else if let Some(rows) = link {
                    let cursor = self.draft.text.cursor.at.line;
                    if !rows.contains(&cursor) {
                        let at = text::Place::new(rows.start, 0);
                        self.draft.act(&Action::Press { at, extend: false });
                    }
                    if !self.in_view(self.active) {
                        tasks.push(self.show());
                    }
                }
                Task::batch(tasks)
            }
            Message::Colored(path, revision, spans) if path == self.path => {
                self.coloring = false;
                if revision == self.draft.revision {
                    self.draft.spans = spans;
                    Task::none()
                } else {
                    self.color()
                }
            }
            Message::AcceptSide(side) if self.can_edit() => {
                if self.draft.take() == Some(side) {
                    return (Task::none(), None);
                }
                // Nothing to show (a deletion), or too large to lay out
                // beside the sources: take it as it is, after asking.
                let shown = self.file.clone().is_some_and(|file| {
                    let stage = if side == Side::Ours { 1 } else { 2 };
                    let text = file.index_text(stage);
                    text.is_some_and(|text| !too_large_whole(&text))
                        && self.draft.take_side(&file, side)
                });
                if !shown {
                    let ask = Output::TakeFile(self.path.clone(), side);
                    return (Task::none(), Some(ask));
                }
                let source = self
                    .file
                    .as_ref()
                    .map(|file| file.sources[usize::from(side == Side::Theirs)].width);
                self.width = self.width.max(source.unwrap_or(0));
                Task::batch([self.show(), self.color()])
            }
            Message::SelectBlock(block) => self.select(block),
            Message::NextUnresolved => {
                // Around the file, and last the active one itself.
                let count = self.draft.len();
                let next = (1..=count)
                    .map(|i| (self.active + i) % count)
                    .find(|block| self.draft.is_open(*block));
                match next {
                    Some(next) => self.select(next),
                    None => return (Task::none(), Some(Output::NextFile)),
                }
            }
            Message::Scrolled(pos) => {
                self.scroll = pos;
                self.follow_scroll();
                Task::none()
            }
            Message::Resized(size) => {
                self.scroll.height = size.height;
                self.view_width = size.width;
                self.scroll.offset = self.offset();
                Task::none()
            }
            Message::Wheel(column, x, _) if column < 3 && x != 0.0 => {
                let geometry = view::Geometry::of(self, t);
                let end = geometry.content[column] - geometry.code(column, self.view_width);
                self.pan[column] = (self.pan[column] - x).clamp(0.0, end.max(0.0));
                self.sync_rail(column)
            }
            Message::Wheel(_, _, y) => {
                let scroll = self.scroll_to(self.offset() - y);
                self.follow_scroll();
                scroll
            }
            Message::Pan(column, x) if column < 3 => {
                self.pan[column] = x;
                self.sync_rail(column)
            }
            Message::RailScrolled(column, x) if column < 3 => {
                self.pan[column] = x;
                Task::none()
            }
            Message::Scroll(key) => {
                let row = self.row_height;
                let page = (self.scroll.height - row * 2.0).max(row);
                let offset = self.offset();
                let to = match key {
                    nav::Key::Up => offset - row * 3.0,
                    nav::Key::Down => offset + row * 3.0,
                    nav::Key::PageUp => offset - page,
                    nav::Key::PageDown => offset + page,
                    nav::Key::Home => 0.0,
                    nav::Key::End => self.end().unwrap_or(offset),
                    _ => offset,
                };
                let scroll = self.scroll_to(to);
                self.follow_scroll();
                scroll
            }
            Message::FilesScrolled(pos) => {
                self.file_scroll = pos;
                Task::none()
            }
            Message::ShowFiles(show) => {
                self.show_files = show;
                self.pointed = None;
                self.file_scroll = ScrollPos::default();
                Task::none()
            }
            Message::PointFile(index) => {
                self.pointed = Some(index);
                Self::reveal_file(index, t)
            }
            Message::Menu => return (Task::none(), Some(Output::Menu(self.menu()))),
            Message::FromMenu(message) => {
                let (task, output) = self.update(*message, t);
                let keys = iced::widget::operation::focus(EDITOR);
                return (Task::batch([task, keys]), output);
            }
            Message::Copy { cut } => {
                let Some(copied) = self.draft.text.copied() else {
                    return (Task::none(), None);
                };
                let write = iced::clipboard::write(copied);
                if !cut || !self.can_edit() {
                    return (write, None);
                }
                if self.draft.text.cursor.selection().is_none() {
                    self.draft.act(&Action::SelectLine);
                }
                let (task, _) = self.update(Message::Act(Action::Delete), t);
                Task::batch([write, task])
            }
            Message::Paste if self.can_edit() => iced::clipboard::read()
                .and_then(|text| Task::done(Message::Act(Action::Paste(text)))),
            Message::FindOpen if self.can_find() => {
                self.find.open();
                // What is selected is what to look for.
                let word = self.draft.text.selected();
                if let Some(word) = word.filter(|word| !word.contains('\n')) {
                    self.find.set_query(word);
                }
                Task::batch([self.search(false), file_search::focus(FIND)])
            }
            Message::FindClose => {
                self.find.close();
                iced::widget::operation::focus(EDITOR)
            }
            Message::FindQuery(query) => {
                self.find.set_query(query);
                self.search(false)
            }
            Message::FindToggle(toggle) => {
                self.find.flip(toggle);
                self.search(false)
            }
            Message::FindMove { back } => {
                self.find.move_match(back);
                self.go_to_match(t)
            }
            Message::FindResults(generation, hits) => {
                if self.find.accept(generation, hits) {
                    let cursor = self.draft.text.cursor;
                    let from = cursor.selection().map_or(cursor.at, |range| range.start);
                    let row = u32::try_from(from.line).unwrap_or(u32::MAX);
                    self.find.select_near(row, from.column);
                    if !self.finding_again {
                        return (self.go_to_match(t), None);
                    }
                }
                Task::none()
            }
            m => return (Task::none(), self.output(m)),
        };
        (task, None)
    }

    /// The messages that are for the app to carry out.
    fn output(&mut self, m: Message) -> Option<Output> {
        match m {
            Message::Apply if self.can_apply() => {
                if let Some(side) = self.draft.take() {
                    return Some(Output::Take(self.path.clone(), side));
                }
                let file = self.file.clone()?;
                let text = self.candidate()?;
                self.refresh_error = self.trouble_in(&file, &text);
                self.refresh_error
                    .is_none()
                    .then(|| Output::Apply(self.path.clone(), file.original.clone(), text))
            }
            // A save that fails has to say so in the file it is for.
            Message::OpenFile(path) if !self.saving => {
                self.show_files = false;
                Some(Output::OpenFile(path))
            }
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
        }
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
        assert!(too_large_whole(&"x\n".repeat(model::MAX_LINES + 1)));
        assert!(!too_large_whole(&"x\n".repeat(model::MAX_LINES)));
        assert!(too_large_whole(&"x".repeat(gf_git::FILE_PREVIEW_LIMIT + 1)));
    }
}
