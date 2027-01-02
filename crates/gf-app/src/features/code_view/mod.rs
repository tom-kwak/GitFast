//! Shared code dialog. Callers supply a path and a file version; this
//! feature owns the loaded text (or `picture`), its viewport and its selection, and edits
//! work tree files (`edit`, `edit_view`).

#[cfg(test)]
mod benchmark;
mod blame;
mod comparison;
mod edit;
mod edit_view;
pub(crate) mod find;
mod lines;
mod picture;
mod render;
mod scroll_marks;

use crate::theme::space;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
pub use self::edit::ChangeKind;
use self::edit_view::save_button;
pub use self::edit_view::{EditMessage, Leave};
use self::lines::Position;
use self::picture::Picture;
use gf_core::GfError;
use gf_core::model::{FileChange, FileDiff, LineKind, Oid};
use gf_git::encoding::TextEncoding;
use gf_git::{BlameLine, FILE_PREVIEW_LIMIT, FileVersion, IMAGE_PREVIEW_LIMIT, Repository};
use iced::advanced::mouse::{Click, click};
use iced::mouse::Button;
use iced::widget::{Column, Row, button, column, container, responsive, row};
use iced::{Element, Length, Padding, Size, Task};

use crate::feature::{Cx, Feature, Update};
use crate::features::context_menu::{Entry, Menu};
use crate::highlight::{self, Spans};
use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::file_search::{self, Hit, Search, Toggle, line_width};
use crate::widgets::selectable_line::TextPointer;
use crate::widgets::virtual_list::ScrollPos;
use crate::widgets::{self, colored, dim, mono};

#[cfg(test)]
const WINDOW_LIST: &str = Place::Window.list();
const BEFORE_LIST: &str = "gf-code-before";
const AFTER_LIST: &str = "gf-code-after";
const COMPARE_GUTTER: &str = "gf-code-compare-gutter";
const COMPARE_LISTS: [&str; 3] = [BEFORE_LIST, COMPARE_GUTTER, AFTER_LIST];
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
const MAX_HIGHLIGHT_LINES: usize = 20_000;
/// How long a file is shown before its editor opens by itself: moving
/// through the list with the arrow keys must not wait for each editor.
const EDIT_AFTER: std::time::Duration = std::time::Duration::from_millis(150);
/// How long a click waits for a second one, which selects a word, before
/// it opens the editor. As long as iced takes two clicks for a double one.
const CLICK_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

// Always in an `Arc`, one per viewer: a box would only add a step.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Document {
    Text(Code),
    Image(Picture),
    /// An image that cannot be decoded, and why.
    BrokenImage(String),
    Binary,
    TooLarge,
    LongLine,
}

#[derive(Debug)]
pub struct Code {
    text: String,
    lines: Vec<Range<usize>>,
    widest: usize,
    max_line_number: usize,
    spans: Option<Vec<Spans>>,
    preview_rows: Option<Vec<PreviewRow>>,
    scroll_marks: Arc<[scroll_marks::Mark]>,
    comparison: Option<comparison::Comparison>,
    /// What the file is in. The editor writes UTF-8 only, and one that is
    /// guessed is good for reading.
    encoding: TextEncoding,
    /// Read from a regular file, not from git or a link.
    regular: bool,
    /// What an SVG file draws.
    drawing: Option<Picture>,
}

type PrepareComparison = Box<dyn FnOnce(&mut Document, Option<Code>) + Send>;

/// The old file to read and the diff already loaded by the caller.
pub struct ComparisonRequest {
    pub before: Option<(PathBuf, FileVersion)>,
    pub labels: [&'static str; 2],
    pub prepare: PrepareComparison,
}

#[derive(Debug, PartialEq, Eq)]
enum PreviewRow {
    File(usize, LineKind),
    Removed {
        number: u32,
        text: String,
        newline: bool,
    },
}

impl Document {
    /// Decorate the full file with the diff already shown by the caller.
    pub fn show_changes(&mut self, diff: &FileDiff, before: Option<Code>) {
        let Self::Text(code) = self else { return };
        code.comparison = comparison::Comparison::new(code, before, diff);
        let Some(rows) = code.preview_rows(diff) else {
            return;
        };
        for row in &rows {
            if let PreviewRow::Removed { number, text, .. } = row {
                code.widest = code
                    .widest
                    .max(line_width(text.strip_suffix('\r').unwrap_or(text)));
                code.max_line_number = code.max_line_number.max(*number as usize);
            }
        }
        code.scroll_marks = scroll_marks::collect(rows.iter().map(|row| match row {
            PreviewRow::File(_, kind) => [*kind == LineKind::Added, *kind == LineKind::Removed],
            PreviewRow::Removed { .. } => [false, true],
        }));
        code.preview_rows = Some(rows);
    }

    fn from_bytes(path: &Path, bytes: Vec<u8>) -> Self {
        if bytes.contains(&0) {
            return Self::Binary;
        }
        let (text, encoding) = match String::from_utf8(bytes) {
            Ok(text) => (text, TextEncoding::default()),
            Err(error) => {
                let bytes = error.as_bytes();
                let encoding = TextEncoding::of(&[bytes], None);
                match encoding.and_then(|e| Some((e.decode(bytes)?, e))) {
                    Some(read) => read,
                    None => return Self::Binary,
                }
            }
        };
        if text.split('\n').any(|line| line.len() > MAX_LINE_BYTES) {
            return Self::LongLine;
        }
        let mut offset = 0;
        let mut widest = 0;
        let lines: Vec<_> = text
            .split_inclusive('\n')
            .map(|raw| {
                let start = offset;
                offset += raw.len();
                let line = raw.strip_suffix('\n').unwrap_or(raw);
                let line = line.strip_suffix('\r').unwrap_or(line);
                widest = widest.max(line_width(line));
                start..start + line.len()
            })
            .collect();
        let spans = if !lines.is_empty()
            && text.len() <= MAX_HIGHLIGHT_BYTES
            && lines.len() <= MAX_HIGHLIGHT_LINES
        {
            let source: Vec<_> = lines.iter().map(|line| &text[line.clone()]).collect();
            highlight::get().highlight(path, &source)
        } else {
            None
        };
        Self::Text(Code {
            text,
            max_line_number: lines.len(),
            lines,
            widest,
            spans,
            preview_rows: None,
            scroll_marks: Arc::default(),
            comparison: None,
            encoding,
            regular: false,
            drawing: None,
        })
    }
}

impl Code {
    fn preview_rows(&self, diff: &FileDiff) -> Option<Vec<PreviewRow>> {
        if diff.is_binary || diff.hunks.is_empty() {
            return None;
        }
        // A deleted file is opened at its previous version. Its real
        // lines are still selectable and copyable in the preview.
        if diff.change == FileChange::Deleted {
            return Some(
                (0..self.lines.len())
                    .map(|i| PreviewRow::File(i, LineKind::Removed))
                    .collect(),
            );
        }
        let mut rows = Vec::with_capacity(self.lines.len());
        let mut next = 0;
        for hunk in &diff.hunks {
            // With zero new lines, Git gives the preceding line number.
            let start = if hunk.new_lines == 0 {
                hunk.new_start
            } else {
                hunk.new_start.checked_sub(1)?
            } as usize;
            if !(next..=self.lines.len()).contains(&start) {
                return None;
            }
            rows.extend((next..start).map(|i| PreviewRow::File(i, LineKind::Context)));
            next = start;
            for (line, content) in hunk.iter() {
                if line.kind == LineKind::Removed {
                    rows.push(PreviewRow::Removed {
                        number: line.old_lineno()?,
                        text: content.to_owned(),
                        newline: !line.no_newline_at_eof,
                    });
                } else {
                    if next >= self.lines.len()
                        || (line.kind == LineKind::Added
                            && self.line(next) != content.trim_end_matches('\r'))
                    {
                        return None;
                    }
                    rows.push(PreviewRow::File(next, line.kind));
                    next += 1;
                }
            }
        }
        rows.extend((next..self.lines.len()).map(|i| PreviewRow::File(i, LineKind::Context)));
        Some(rows)
    }

    fn line(&self, index: usize) -> &str {
        &self.text[self.lines[index].clone()]
    }
}

/// A line to show once the file is loaded (picked in Find in Files).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reveal {
    /// 1-based.
    pub line: u32,
    /// 1-based byte offset of the first match in the line.
    pub column: u32,
    /// Text to search for in the file; its match on the line is selected.
    pub find: Option<String>,
}

/// Where a file is shown. A window can open over the Files tab, so each
/// has widget ids of its own.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    #[default]
    Window,
    /// The right side of the Files tab.
    Tab,
}

impl Place {
    const fn list(self) -> &'static str {
        match self {
            Self::Window => "gf-code-view",
            Self::Tab => "gf-file-view",
        }
    }

    const fn edit_list(self) -> &'static str {
        match self {
            Self::Window => "gf-code-edit",
            Self::Tab => "gf-file-edit",
        }
    }

    pub const fn editor(self) -> &'static str {
        match self {
            Self::Window => "gf-code-editor",
            Self::Tab => "gf-file-editor",
        }
    }

    pub const fn find_field(self) -> &'static str {
        match self {
            Self::Window => "gf-code-find",
            Self::Tab => "gf-file-find",
        }
    }

    pub const fn replace_field(self) -> &'static str {
        match self {
            Self::Window => "gf-code-replace",
            Self::Tab => "gf-file-replace",
        }
    }
}

/// State for a single opening of the dialog, identified by its request ID.
#[derive(Debug)]
pub struct State {
    request: u64,
    pub place: Place,
    /// Not the version the Files tab lists, but one from the index or a
    /// commit, shown there.
    pub other_version: bool,
    path: PathBuf,
    version: FileVersion,
    loaded: Option<Result<Arc<Document>, String>>,
    scroll: ScrollPos,
    anchor: Position,
    head: Position,
    dragging: bool,
    last_click: Option<(usize, Click)>,
    comparison_labels: Option<[&'static str; 2]>,
    split: bool,
    active_pane: Pane,
    find: Search<Pane>,
    /// The line to show: set until the file is loaded and shown there.
    reveal: Option<Reveal>,
    blame: blame::Blame,
    /// The file is being edited.
    edit: Option<Box<edit::Draft>>,
    /// The text being written.
    saving: Option<Arc<str>>,
    /// Where to go once it is.
    leave_next: Option<Leave>,
    /// The file is read again after its editor was left: what is loaded is
    /// from before the save.
    reading_again: bool,
    /// Edit once that is read.
    edit_next: bool,
    /// The search runs again because the text changed: its result must not
    /// move the cursor or the view.
    searching_again: bool,
    /// A match was just replaced: the next one is picked, past the end the
    /// first.
    replaced: bool,
    /// The editor opens to replace in it.
    replace_next: bool,
    /// The text of an SVG file is shown instead of its drawing.
    source: bool,
    /// Counts presses in the text: a click waits to see if another follows.
    clicks: u64,
    /// The editor opens for a click: the cursor goes there.
    clicked: bool,
    /// Counts reads of the changed file and saves: what was read before a
    /// save must not replace what was saved.
    reads: u64,
    /// The text was given up while another file was on screen.
    unloaded: bool,
    /// The committed text the editor marks changes against.
    base: Option<Arc<str>>,
    /// HEAD and whether git knows the file, as `base` was read for.
    base_key: Option<(Option<Oid>, bool)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Before,
    #[default]
    After,
}

impl Pane {
    fn list_id(self) -> &'static str {
        match self {
            Self::Before => BEFORE_LIST,
            Self::After => AFTER_LIST,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(u64, Result<Arc<Document>, String>),
    /// The file read again because it may have changed on disk, with the
    /// request and the count of reads it was for.
    Reloaded(u64, u64, Result<Arc<Document>, String>),
    /// The committed text, with the request and the HEAD it was read for.
    BaseLoaded(u64, (Option<Oid>, bool), Option<Arc<str>>),
    Scrolled(ScrollPos),
    CompareScrolled(&'static str, ScrollPos),
    SetSplit(bool),
    FindOpen,
    FindClose,
    FindQuery(String),
    FindMove {
        back: bool,
    },
    FindResults(u64, u64, Arc<[Hit<Pane>]>),
    FindToggle(Toggle),
    /// ⌥⌘F: the search with its replace row.
    ReplaceOpen,
    /// The button that shows or hides the replace row.
    ReplaceToggle,
    ReplaceQuery(String),
    Replace,
    ReplaceAll,
    /// ⇥ between the search bar's two fields.
    FocusField {
        replace: bool,
    },
    Pressed(Pane, usize, TextPointer),
    Extend(Pane, usize, TextPointer),
    Dragged(Pane, usize, TextPointer),
    DragEnd,
    SelectAll,
    Copy,
    /// ⌘C on text selected in the path above the file.
    CopyText(String),
    /// A selection started in the path: the lines' selection goes.
    PathSelected,
    /// Shows or hides the blame column (⌥⌘B).
    ToggleBlame,
    BlameLoaded(u64, Result<Arc<Vec<BlameLine>>, String>),
    /// A blamed line's commit, to find in the history.
    BlameSelect(Oid),
    /// Start editing the file (`e`).
    StartEdit,
    /// The file opened by this request was on screen for a moment: edit it
    /// without being asked.
    EditByDefault(u64),
    /// No other click followed the one of this request and count.
    EditAtClick(u64, u64),
    /// Open the conflict resolver on this file.
    Resolve,
    /// From another version of the file to the one there is now.
    ShowCurrent,
    /// Show the text of an SVG file.
    ShowSource,
    Edit(EditMessage),
    /// Leave the editor; asks first when that loses edits.
    Leave(Leave),
    Close,
}

#[derive(Debug)]
pub enum Output {
    RevealMatch,
    Copy(String),
    /// Text selected in the file's path.
    CopyPath(String),
    Menu(Menu<Message>),
    /// Run [`State::load_blame`] with the tab's repository.
    LoadBlame,
    /// Find this commit in the history (the viewer closes).
    ShowCommit(Oid),
    /// Run [`State::start_edit`]. `asked`: by the user, so the editor gets
    /// the keys and a file that cannot be edited says why.
    StartEdit {
        asked: bool,
    },
    /// Run [`State::reveal_cursor`].
    RevealCursor,
    /// Write `text` over the file if it still holds `expected`.
    Save {
        expected: Arc<str>,
        text: Arc<str>,
    },
    Leave(Leave),
    /// Open the conflict resolver on this file.
    Resolve,
    /// Show the file as it is now instead of another version of it.
    ShowCurrent,
}

impl State {
    /// Starts loading a file without blocking the app or publishing its contents to the log.
    pub fn open(
        request: u64,
        repo: Repository,
        path: PathBuf,
        version: FileVersion,
        comparison: Option<ComparisonRequest>,
    ) -> (Self, Task<Message>) {
        let comparison_labels = comparison.as_ref().map(|request| request.labels);
        let task = Task::perform(
            load(repo, path.clone(), version.clone(), comparison),
            move |result| Message::Loaded(request, result),
        );
        let state = Self {
            request,
            place: Place::Window,
            other_version: false,
            path,
            version,
            loaded: None,
            scroll: ScrollPos::default(),
            anchor: (0, 0),
            head: (0, 0),
            dragging: false,
            last_click: None,
            comparison_labels,
            split: false,
            active_pane: Pane::After,
            find: Search::default(),
            reveal: None,
            blame: blame::Blame::default(),
            edit: None,
            saving: None,
            leave_next: None,
            reading_again: false,
            edit_next: false,
            searching_again: false,
            replaced: false,
            replace_next: false,
            source: false,
            clicks: 0,
            clicked: false,
            reads: 0,
            unloaded: false,
            base: None,
            base_key: None,
        };
        (state, task)
    }

    /// Reads the committed text again once `head` or the file's tracking
    /// changed, for the editor's change marks.
    pub fn base_due(
        &mut self,
        repo: Repository,
        head: Option<Oid>,
        untracked: bool,
    ) -> Task<Message> {
        let key = (head, untracked);
        if !self.editing()
            || self.version != FileVersion::WorkTree
            || self.base_key.as_ref() == Some(&key)
        {
            return Task::none();
        }
        self.base_key = Some(key.clone());
        let (request, path) = (self.request, self.path.clone());
        Task::perform(load_base(repo, path), move |base| {
            Message::BaseLoaded(request, key.clone(), base)
        })
    }

    pub fn version(&self) -> &FileVersion {
        &self.version
    }

    /// Gives up the text of a file kept behind others: it is read again when
    /// shown. Its undo history goes too; one with edits keeps everything.
    pub fn unload(&mut self) {
        if !self.follows_disk() || self.loaded.is_none() {
            return;
        }
        if let Some(draft) = self.edit.take() {
            self.scroll = ScrollPos {
                across: 0.0,
                ..draft.scroll
            };
        }
        self.loaded = None;
        self.unloaded = true;
        self.source = false;
        self.clear_selection();
    }

    /// Back on screen after another file was. What came for it meanwhile
    /// was dropped, and the disk may have changed. The flag: blame is to be
    /// loaded.
    pub fn come_back(&mut self, repo: Repository) -> (Task<Message>, bool) {
        // A comparison does not follow the disk.
        if self.loaded.is_none() && !self.unloaded {
            return (self.read_again(repo), false);
        }
        if !self.follows_disk() {
            let task = Task::batch([self.restore_scroll(), self.search_again()]);
            return (task, self.blame_again());
        }
        self.reading_again = false;
        // An unloaded file is blamed once it is read.
        let blame = self.loaded.is_some() && self.blame_again();
        let task = Task::batch([
            self.restore_scroll(),
            self.reload(repo),
            self.search_again(),
            self.edit_soon(),
        ]);
        (task, blame)
    }

    /// Reads the file again, for one that stays on screen while it changes
    /// on disk ([`Message::Reloaded`]).
    pub fn reload(&mut self, repo: Repository) -> Task<Message> {
        self.reads = self.reads.wrapping_add(1);
        let (request, reads) = (self.request, self.reads);
        Task::perform(
            load(repo, self.path.clone(), self.version.clone(), None),
            move |result| Message::Reloaded(request, reads, result),
        )
    }

    /// Keeps the place in the file, and the selection too when the text is
    /// still the same.
    fn reloaded(&mut self, result: Result<Arc<Document>, String>) -> Update<Message, Output> {
        let same = match (&self.loaded, &result) {
            (Some(Ok(old)), Ok(new)) => match (old.as_ref(), new.as_ref()) {
                (Document::Text(old), Document::Text(new)) => {
                    old.text == new.text
                        && old.regular == new.regular
                        && old.encoding == new.encoding
                }
                _ => false,
            },
            _ => false,
        };
        // Edits stay; the disk is compared again when they are saved.
        if same || !self.follows_disk() {
            return Update::none();
        }
        self.loaded = Some(result);
        self.unloaded = false;
        if self.editing() {
            return Update::task(self.reload_edit());
        }
        self.clear_selection();
        Update {
            // Back after it was gone, say: edited again.
            task: Task::batch([self.restore_scroll(), self.search_again(), self.edit_soon()]),
            output: self.blame_again().then_some(Output::LoadBlame),
        }
    }

    /// Whether the file is shown as it is on disk, with no edits of its own.
    pub fn follows_disk(&self) -> bool {
        !self.unsaved() && self.saving.is_none()
    }

    /// The picture on screen, when it is not text that is shown.
    fn picture(&self) -> Option<&Picture> {
        match self.loaded.as_ref()?.as_ref().ok()?.as_ref() {
            Document::Image(picture) => Some(picture),
            Document::Text(code) if !self.source && self.edit.is_none() => code.drawing.as_ref(),
            _ => None,
        }
    }

    /// Whether this is an SVG file, which has both text and a picture.
    fn has_drawing(&self) -> bool {
        self.code().is_some_and(|code| code.drawing.is_some())
    }

    /// Back on screen: its widgets start over at the top.
    pub fn restore_scroll(&self) -> Task<Message> {
        match &self.edit {
            Some(_) => self.restore_edit_scroll(),
            None if self.split => {
                Task::batch(COMPARE_LISTS.map(|id| nav::scroll_y(id, self.scroll.offset)))
            }
            None => nav::scroll_y(self.place.list(), self.scroll.offset),
        }
    }

    pub fn has_text(&self) -> bool {
        self.code().is_some() && self.picture().is_none()
    }

    fn code(&self) -> Option<&Code> {
        match self.loaded.as_ref()?.as_ref().ok()?.as_ref() {
            Document::Text(code) => Some(code),
            _ => None,
        }
    }

    fn selection(&self) -> Range<Position> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn clear_selection(&mut self) {
        self.anchor = (0, 0);
        self.head = (0, 0);
        self.dragging = false;
        self.last_click = None;
    }

    fn activate_pane(&mut self, pane: Pane) {
        if self.active_pane != pane {
            self.clear_selection();
            self.active_pane = pane;
        }
    }

    fn press(&mut self, pane: Pane, row: usize, pointer: TextPointer, extend: bool) {
        let extend = extend && self.active_pane == pane;
        self.activate_pane(pane);
        self.clicks = self.clicks.wrapping_add(1);
        let Some(line) = self.line_at(pane, row) else {
            return;
        };
        let previous = self
            .last_click
            .filter(|(index, _)| *index == row)
            .map(|(_, click)| click);
        let click = Click::new(pointer.point, pointer.button, previous);
        let caret = pointer.caret.max(line.first_column());
        let (anchor, head) = if extend {
            (self.anchor, (row, caret))
        } else {
            let span = match click.kind() {
                click::Kind::Single => caret..caret,
                click::Kind::Double => line.word(pointer.hit, caret),
                click::Kind::Triple => line.first_column()..line.last_column(),
            };
            ((row, span.start), (row, span.end))
        };
        self.anchor = anchor;
        self.head = head;
        self.last_click = (!extend).then_some((row, click));
        self.dragging = true;
    }

    /// Scroll keys apply to the dialog while it is open.
    pub fn scroll_key(&self, key: Key, t: &Tokens) -> Task<Message> {
        if self.editing() {
            return self.edit_scroll_key(key, t);
        }
        let id = if self.split {
            self.active_pane.list_id()
        } else {
            self.place.list()
        };
        let line = row_height(t);
        let page = (self.scroll.height - line).max(line);
        match key {
            Key::Up => nav::scroll_by(id, -line),
            Key::Down => nav::scroll_by(id, line),
            Key::PageUp => nav::scroll_by(id, -page),
            Key::PageDown => nav::scroll_by(id, page),
            Key::Home => nav::scroll_y(id, 0.0),
            Key::End if self.split => iced::widget::operation::snap_to(
                id,
                iced::widget::operation::RelativeOffset {
                    x: None,
                    y: Some(1.0),
                },
            ),
            Key::End => iced::widget::operation::snap_to_end(id),
            Key::Left | Key::Right => iced::widget::operation::scroll_by(
                id,
                iced::widget::scrollable::AbsoluteOffset {
                    x: if key == Key::Left {
                        -t.cols(4)
                    } else {
                        t.cols(4)
                    },
                    y: 0.0,
                },
            ),
            _ => Task::none(),
        }
    }
}

/// The window's title: it has no `┌─` before it, unlike the dialogs.
fn code_title<'a>(t: &Tokens, title: &'static str) -> iced::widget::Text<'a> {
    if t.look.neutral_controls {
        widgets::window_title(t, &t.title(title), t.accent())
    } else {
        colored(t, title, t.accent())
    }
}

/// A revision as people read it: a commit id cut to 7 letters, `^` for its
/// first parent.
fn short_revision(rev: &str) -> String {
    let id = rev.find(|c: char| !c.is_ascii_hexdigit());
    let (id, rest) = rev.split_at(id.unwrap_or(rev.len()));
    if id.len() < 40 {
        return rev.to_owned();
    }
    let rest = if rest == "^1" { "^" } else { rest };
    format!("{}{rest}", &id[..7])
}

fn row_height(t: &Tokens) -> f32 {
    (t.font_size * 1.6).round()
}

fn rescale_scroll(mut scroll: ScrollPos, from: usize, to: usize) -> ScrollPos {
    let position = (scroll.offset / (scroll.content - scroll.height).max(1.0)).clamp(0.0, 1.0);
    #[allow(clippy::cast_precision_loss)] // Scroll dimensions are pixel estimates.
    let scale = to as f32 / from.max(1) as f32;
    scroll.content *= scale;
    scroll.offset = position * (scroll.content - scroll.height).max(0.0);
    scroll
}

/// How large a file may be to be shown.
fn preview_limit(path: &Path) -> usize {
    if picture::is_image(path) {
        IMAGE_PREVIEW_LIMIT
    } else {
        FILE_PREVIEW_LIMIT
    }
}

/// What the editor compares with: the file at HEAD, or nothing (all added)
/// for one git knows but has not committed. `None`: no marks.
async fn load_base(repo: Repository, path: PathBuf) -> Option<Arc<str>> {
    let head = FileVersion::Revision("HEAD".into());
    let bytes = match repo
        .file_bytes_within(&path, &head, FILE_PREVIEW_LIMIT)
        .await
    {
        Ok(bytes) => bytes,
        Err(GfError::FilePreviewTooLarge) => return None,
        Err(_) => {
            // Untracked and ignored files are not changes to mark.
            repo.file_bytes_within(&path, &FileVersion::Index, FILE_PREVIEW_LIMIT)
                .await
                .ok()?;
            return Some("".into());
        }
    };
    tokio::task::spawn_blocking(move || match Document::from_bytes(&path, bytes) {
        Document::Text(code) => Some(code.text.as_str().into()),
        _ => None,
    })
    .await
    .ok()
    .flatten()
}

async fn load(
    repo: Repository,
    path: PathBuf,
    version: FileVersion,
    comparison: Option<ComparisonRequest>,
) -> Result<Arc<Document>, String> {
    let before = comparison
        .as_ref()
        .and_then(|request| request.before.clone());
    let limit = preview_limit(&path);
    let (bytes, before) = tokio::join!(repo.file_bytes_within(&path, &version, limit), async {
        let (path, version) = before?;
        let limit = preview_limit(&path);
        let bytes = repo.file_bytes_within(&path, &version, limit).await;
        Some((path, bytes))
    });
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(GfError::FilePreviewTooLarge) => return Ok(Arc::new(Document::TooLarge)),
        Err(error) => return Err(error.to_string()),
    };
    if matches!(before, Some((_, Err(GfError::FilePreviewTooLarge)))) {
        return Ok(Arc::new(Document::TooLarge));
    }
    let on_disk = (version == FileVersion::WorkTree).then(|| repo.cwd().join(&path));
    tokio::task::spawn_blocking(move || {
        // A comparison is about the text.
        let drawing = comparison
            .is_none()
            .then(|| picture::drawing(&path, std::str::from_utf8(&bytes).ok()?))
            .flatten();
        let mut document = match picture::decode(&path, &bytes) {
            Some(Ok(picture)) => Document::Image(picture),
            Some(Err(why)) => Document::BrokenImage(why),
            None if bytes.len() > FILE_PREVIEW_LIMIT => Document::TooLarge,
            None => Document::from_bytes(&path, bytes),
        };
        // Minified drawings are one long line: only their text is not shown.
        if matches!(document, Document::LongLine)
            && let Some(drawing) = drawing
        {
            return Arc::new(Document::Image(drawing));
        }
        if let Document::Text(code) = &mut document {
            code.drawing = drawing;
            code.regular = on_disk
                .is_some_and(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_file()));
        }
        if let Some(request) = comparison {
            let before = match before {
                Some((path, Ok(bytes))) => match Document::from_bytes(&path, bytes) {
                    Document::Text(code) => Some(code),
                    Document::LongLine => return Arc::new(Document::LongLine),
                    _ => None,
                },
                _ => None,
            };
            (request.prepare)(&mut document, before);
        }
        Arc::new(document)
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
impl State {
    pub fn changes(&self) -> &[edit::LineChange] {
        self.edit.as_ref().map_or(&[], |draft| draft.changes())
    }
}

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message {
            Message::Loaded(request, result) if request == self.request => {
                self.loaded = Some(result);
                self.clear_selection();
                self.reading_again = false;
                if std::mem::take(&mut self.edit_next) && self.can_edit() {
                    return Update::output(Output::StartEdit { asked: true });
                }
                // A line to show is one of the text.
                self.source |= self.reveal.is_some();
                let by_default = self.edit_soon();
                let shown = self.loaded_reveal();
                let blame = self.blame_again().then_some(Output::LoadBlame);
                return Update {
                    task: Task::batch([shown.task, by_default]),
                    output: shown.output.or(blame),
                };
            }
            Message::Loaded(..) => {}
            Message::Reloaded(request, reads, result)
                if request == self.request && reads == self.reads =>
            {
                return self.reloaded(result);
            }
            Message::Reloaded(..) => {}
            Message::BaseLoaded(request, key, base)
                if request == self.request && self.base_key.as_ref() == Some(&key) =>
            {
                self.base = base.clone();
                if let Some(draft) = &mut self.edit {
                    draft.set_base(base);
                }
            }
            Message::BaseLoaded(..) => {}
            Message::FindOpen => {
                self.cancel_click();
                return self.open_find();
            }
            Message::FindClose => {
                self.reveal = None;
                self.find.close();
                return Update::task(self.focus_editor());
            }
            Message::FindQuery(query) => {
                self.reveal = None;
                self.find.set_query(query);
                return Update::task(self.search());
            }
            Message::FindMove { back } => {
                if self.find.move_match(back) {
                    return Update::output(Output::RevealMatch);
                }
            }
            Message::FindResults(request, generation, hits) => {
                return self.find_results(request, generation, hits);
            }
            Message::FindToggle(toggle) => {
                self.reveal = None;
                self.find.flip(toggle);
                return Update::task(self.search());
            }
            Message::ReplaceOpen => {
                self.cancel_click();
                return self.open_replace();
            }
            Message::ReplaceToggle if self.find.replacing() && self.editing() => {
                self.find.set_replacing(false);
                return Update::task(file_search::focus(self.place.find_field()));
            }
            Message::ReplaceToggle => return self.open_replace(),
            Message::ReplaceQuery(replacement) => self.find.set_replacement(replacement),
            Message::Replace => return self.replace_one(),
            Message::ReplaceAll => return self.replace_all(),
            Message::FocusField { replace } => {
                let field = if replace {
                    self.place.replace_field()
                } else {
                    self.place.find_field()
                };
                return Update::task(file_search::focus(field));
            }
            Message::Scrolled(scroll) if !self.split => self.scroll = scroll,
            Message::CompareScrolled(source, scroll) if self.split => {
                let moved = (scroll.offset - self.scroll.offset).abs() >= 0.5;
                self.scroll = scroll;
                if moved {
                    return Update::task(Task::batch(
                        COMPARE_LISTS
                            .into_iter()
                            .filter(|id| *id != source)
                            .map(|id| nav::scroll_y(id, scroll.offset)),
                    ));
                }
            }
            Message::Scrolled(_) | Message::CompareScrolled(..) => {}
            Message::SetSplit(split) if self.split != split => {
                let Some(code) = self.code() else {
                    return Update::none();
                };
                let Some(comparison) = code.comparison.as_ref() else {
                    return Update::none();
                };
                let pane = if split && comparison.deleted {
                    Pane::Before
                } else {
                    Pane::After
                };
                let inline_rows = code.inline_len();
                let split_rows = comparison.rows.len();
                let (from, to) = if split {
                    (inline_rows, split_rows)
                } else {
                    (split_rows, inline_rows)
                };
                self.scroll = rescale_scroll(self.scroll, from, to);
                self.active_pane = pane;
                self.split = split;
                self.clear_selection();
                let offset = self.scroll.offset;
                let task = if split {
                    Task::batch(COMPARE_LISTS.map(|id| nav::scroll_y(id, offset)))
                } else {
                    nav::scroll_y(self.place.list(), offset)
                };
                return Update::task(Task::batch([task, self.search()]));
            }
            Message::SetSplit(_) => {}
            Message::Pressed(pane, row, pointer) if pointer.button == Button::Right => {
                self.activate_pane(pane);
                let Some(line) = self.line_at(pane, row) else {
                    return Update::none();
                };
                let hit = (row, pointer.hit.max(line.first_column()));
                if !self.selection().contains(&hit) {
                    self.anchor = hit;
                    self.head = hit;
                }
                self.last_click = None;
                self.dragging = false;
                let mut entries = Vec::new();
                if !self.selection().is_empty() {
                    entries.push(
                        Entry::item('c', "copy", "copy the selected text", Message::Copy)
                            .shortcut("⌘C"),
                    );
                }
                entries.push(
                    Entry::item(
                        'a',
                        "select all",
                        "select the whole file",
                        Message::SelectAll,
                    )
                    .shortcut("⌘A"),
                );
                return Update::output(Output::Menu(Menu {
                    title: "File contents".into(),
                    entries,
                }));
            }
            Message::Pressed(pane, line, pointer) => self.press(pane, line, pointer, false),
            Message::Extend(pane, line, pointer) => self.press(pane, line, pointer, true),
            Message::Dragged(pane, row, pointer) if self.dragging && self.active_pane == pane => {
                if let Some(line) = self.line_at(pane, row) {
                    let head = (row, pointer.caret.max(line.first_column()));
                    if head != self.head {
                        self.head = head;
                        self.last_click = None;
                    }
                }
            }
            Message::Dragged(..) => {}
            Message::DragEnd => {
                let click = std::mem::take(&mut self.dragging)
                    && self.selection().is_empty()
                    && self.last_click.is_some();
                // A click in the text puts the cursor there, to type. Not
                // beside blame, which the editor has no room for.
                if click
                    && self.shown_blame().is_none()
                    && self.can_edit()
                    && !self.too_large_to_edit()
                {
                    let (request, clicks) = (self.request, self.clicks);
                    return Update::task(Task::perform(
                        async { tokio::time::sleep(CLICK_AFTER).await },
                        move |()| Message::EditAtClick(request, clicks),
                    ));
                }
            }
            Message::SelectAll if let Some(draft) = &mut self.edit => {
                draft.perform(iced::widget::text_editor::Action::SelectAll);
                // A selection only shows where the keys are.
                return Update::task(self.focus_editor());
            }
            Message::SelectAll => {
                let rows = self.code().map_or(0, |code| {
                    if self.split {
                        code.comparison.as_ref().map_or(0, |c| c.rows.len())
                    } else {
                        code.inline_len()
                    }
                });
                self.clear_selection();
                self.head = (rows, 0);
            }
            Message::Copy if let Some(draft) = &self.edit => {
                if let Some(text) = draft.content().selection().filter(|text| !text.is_empty()) {
                    return Update::output(Output::Copy(text));
                }
            }
            Message::Copy => {
                if let Some(text) = self.copy_selection() {
                    return Update::output(Output::Copy(text));
                }
            }
            Message::CopyText(text) => return Update::output(Output::CopyPath(text)),
            Message::PathSelected => self.clear_selection(),
            Message::ToggleBlame => {
                self.cancel_click();
                return self.toggle_blame();
            }
            Message::BlameLoaded(request, result) if request == self.request => {
                self.blame_loaded(result);
            }
            Message::BlameLoaded(..) => {}
            Message::BlameSelect(oid) => return Update::output(Output::ShowCommit(oid)),
            Message::StartEdit => return self.ask_edit(),
            Message::EditByDefault(request)
                if request == self.request
                    && self.edits_by_default()
                    && !self.editing()
                    // Text is being selected, or was.
                    && !self.dragging
                    && (self.selection().is_empty() || self.reveal.is_some())
                    && self.saving.is_none()
                    && !self.reading_again =>
            {
                // A click meanwhile says where, and gets the keys after it.
                self.clicked = self.last_click.is_some();
                return Update::output(Output::StartEdit { asked: false });
            }
            Message::EditByDefault(_) => {}
            Message::EditAtClick(request, clicks) => {
                if request == self.request
                    && clicks == self.clicks
                    && self.last_click.is_some()
                    && !self.dragging
                    && self.selection().is_empty()
                {
                    // It may have opened by itself since.
                    self.clicked = !self.editing();
                    if let Some(draft) = &mut self.edit {
                        draft.wanted = true;
                    }
                    return self.ask_edit();
                }
            }
            Message::Resolve => return Update::output(Output::Resolve),
            Message::ShowCurrent => return Update::output(Output::ShowCurrent),
            Message::ShowSource => {
                self.source = true;
                return Update::task(self.edit_soon());
            }
            Message::Edit(message) => return self.update_edit(message),
            Message::Leave(leave) => return Update::output(Output::Leave(leave)),
            Message::Close => return Update::output(Output::Leave(Leave::Close)),
        }
        Update::none()
    }

    fn view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        responsive(move |size| container(self.dialog(cx, size)).center(Length::Fill).into()).into()
    }
}

impl State {
    fn dialog<'a>(&'a self, cx: Cx<'a>, size: Size) -> Element<'a, Message> {
        let t = cx.tokens;
        let version = match &self.version {
            FileVersion::WorkTree => "Working tree",
            FileVersion::Index => "Staged",
            FileVersion::Revision(rev) => rev,
        };
        let title = if self.editing() {
            "EDIT FILE"
        } else if self.comparison_labels.is_some() {
            "DIFF VIEW"
        } else if self.blame_shown() {
            "BLAME"
        } else {
            "FILE CONTENTS"
        };
        let header = row![code_title(t, title), dim(t, version).width(Length::Fill)];
        let header = self.actions(cx, header).push(widgets::icon_button(
            t,
            "✕",
            t.dim,
            "Close · Esc",
            Message::Close,
        ));
        let content = self.contents(t, column![header, self.path_line(t)].spacing(space::M));
        let width_ratio = if self.comparison_labels.is_some() {
            0.96
        } else {
            0.94
        };
        container(content)
            .width(size.width * width_ratio)
            .height(size.height * 0.94)
            .padding(Padding::from([space::M, space::L]))
            .style(crate::theme::style::modal(t, t.accent()))
            .into()
    }

    /// The file as the right side of the Files tab: no window of its own,
    /// so its name is the title and there is nothing to close. `listed`:
    /// the tab lists the file, so there is a current version to go to.
    pub fn tab_view<'a>(&'a self, cx: Cx<'a>, listed: bool) -> Element<'a, Message> {
        let t = cx.tokens;
        let mut header = row![self.path_line(t)];
        if self.other_version {
            header = header.push(self.version_tag(t)).push(listed.then(|| {
                widgets::tip(
                    t,
                    widgets::ghost_button(t, "current", Some("e"), Some(Message::ShowCurrent)),
                    "go to the file as it is now, to edit it".into(),
                )
            }));
        }
        let header = self.actions(cx, header);
        container(self.contents(t, column![header].spacing(space::XS)))
            .padding(t.look.panel_padding)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(crate::theme::style::panel(t))
            .into()
    }

    /// Which version of the file this is, short: `at 1a2b3c4`.
    fn version_tag<'a>(&self, t: &'a Tokens) -> Element<'a, Message> {
        let (tag, hint) = match &self.version {
            FileVersion::WorkTree => return iced::widget::space().into(),
            FileVersion::Index => ("staged".to_owned(), "the staged version, read only".into()),
            FileVersion::Revision(rev) => (
                format!("at {}", short_revision(rev)),
                format!("the version at {rev}, read only"),
            ),
        };
        widgets::tip(t, widgets::name_tag(t, tag, None, t.warning()), hint)
    }

    /// Whether two versions of the file are compared.
    fn compares(&self) -> bool {
        self.code().is_some_and(|code| code.comparison.is_some())
    }

    /// The key that shows a comparison the other way.
    pub fn other_layout(&self) -> Option<Message> {
        self.compares().then_some(Message::SetSplit(!self.split))
    }

    /// `inline` and `side by side`, the one in use lit. The key, which goes
    /// to the other, comes after both: they stay in place when it is used.
    fn layout_switch<'a>(&self, t: &'a Tokens) -> Element<'a, Message> {
        let layout = |split: bool, name: &str, hint: &str| {
            let current = self.split == split;
            widgets::tip(
                t,
                button(mono(t, t.action(name)))
                    .padding(t.pad(2.0, 8.0))
                    .style(style::segment_button(t, t.accent(), current))
                    .on_press_maybe((!current).then_some(Message::SetSplit(split))),
                hint.into(),
            )
        };
        row![
            widgets::segmented(
                t,
                [
                    layout(false, "inline", "removed and added lines in one column"),
                    layout(true, "side by side", "the old file beside the new one"),
                ]
            ),
            dim(t, "s").size(t.small()),
        ]
        .spacing(space::XS)
        .align_y(iced::Alignment::Center)
        .into()
    }

    /// Whether the file on screen is one of `conflicts` (sorted).
    pub fn conflicted(&self, conflicts: &[PathBuf]) -> bool {
        self.version == FileVersion::WorkTree
            && self.comparison_labels.is_none()
            && conflicts.binary_search(&self.path).is_ok()
    }

    /// What can be done with the file, at the end of its title line.
    fn actions<'a>(&'a self, cx: Cx<'a>, mut header: Row<'a, Message>) -> Row<'a, Message> {
        let t = cx.tokens;
        let conflicted = self.conflicted(cx.conflicts);
        if conflicted {
            // A letter typed in the editor stays there.
            let key = (!self.editing()).then_some("r");
            header = header
                .push(widgets::colored(t, "● conflicts", t.error()))
                .push(widgets::tip(
                    t,
                    widgets::primary_button(t, "resolve", key, Some(Message::Resolve)),
                    "open the conflict resolver on this file".into(),
                ));
        }
        if self.compares() {
            header = header.push(self.layout_switch(t));
        }
        if let Some(actions) = self.edit_actions(t) {
            header = header.push(actions);
        } else {
            if self.has_drawing() && !self.source {
                // The window shows it for reading first, as any file, and
                // blame beside it.
                let (key, message) = if self.can_edit() && self.place == Place::Tab {
                    (Some("e"), Message::StartEdit)
                } else {
                    (None, Message::ShowSource)
                };
                header = header.push(widgets::tip(
                    t,
                    widgets::ghost_button(t, "source", key, Some(message)),
                    "show the text of this file".into(),
                ));
            } else if self.can_edit() && !conflicted {
                // As in the editor, which a click in the text opens.
                header = header.push(if self.too_large_to_edit() {
                    dim(t, "read only: over 5000 lines or 512 KiB").into()
                } else {
                    save_button(t, None)
                });
            } else if let Some(name) = self.other_encoding() {
                header = header.push(dim(t, format!("read only: {name}")));
            }
            if self.has_drawing() && self.source {
                header = header.push(self.preview_button(t));
            }
        }
        if self.can_blame() && !self.editing() {
            header = header.push(self.blame_button(t));
        }
        if self.has_text() && !self.find_is_open() {
            header = header.push(widgets::icon_button(
                t,
                "⌕",
                t.dim,
                "find in file · ⌘F",
                Message::FindOpen,
            ));
        }
        header.spacing(space::M).align_y(iced::Alignment::Center)
    }

    /// The path can be drag-selected and copied with ⌘C. Too long for its
    /// line, it starts with `…` and keeps the file name.
    fn path_line<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        container(widgets::selectable_text::selectable_text(
            self.path.display().to_string(),
            t.font_size,
            None,
            t.diff_selection,
            Message::CopyText,
            Message::PathSelected,
        ))
        .width(Length::Fill)
        .into()
    }

    /// The file under `content`, its title lines.
    fn contents<'a>(
        &'a self,
        t: &'a Tokens,
        mut content: Column<'a, Message>,
    ) -> Column<'a, Message> {
        let body = match &self.loaded {
            _ if let Some(draft) = &self.edit => self.editor(t, draft),
            None => widgets::empty_hint(t, "Loading file…"),
            Some(Err(error)) => colored(t, error.as_str(), t.error()).into(),
            Some(Ok(_)) if let Some(picture) = self.picture() => picture.view(t),
            Some(Ok(doc)) => match doc.as_ref() {
                // Shown just above.
                Document::Image(_) => widgets::empty_hint(t, ""),
                Document::BrokenImage(why) => {
                    widgets::empty_hint(t, format!("This image cannot be shown: {why}"))
                }
                Document::Binary => widgets::empty_hint(
                    t,
                    "Preview is available for text files and images \
                     (PNG, JPEG, GIF, WebP, BMP, ICO, SVG)",
                ),
                Document::TooLarge => widgets::empty_hint(
                    t,
                    format!(
                        "File exceeds the {} MiB preview limit",
                        preview_limit(&self.path) / (1024 * 1024)
                    ),
                ),
                Document::LongLine => widgets::empty_hint(
                    t,
                    format!(
                        "A line exceeds the {} KiB preview limit",
                        MAX_LINE_BYTES / 1024
                    ),
                ),
                Document::Text(code)
                    if self.split
                        && let Some(comparison) = &code.comparison
                        && let Some(labels) = self.comparison_labels =>
                {
                    self.comparison_view(t, code, comparison, labels)
                }
                Document::Text(code) if code.lines.is_empty() && code.preview_rows.is_none() => {
                    widgets::empty_hint(t, "Empty file")
                }
                Document::Text(code) => self.lines(t, code),
            },
        };
        if self.find_is_open() {
            let replace = self.can_replace().then(|| file_search::Replace {
                field: self.place.replace_field(),
                on_input: Box::new(Message::ReplaceQuery),
                shown: self.find.replacing() && self.editing(),
                toggle: Message::ReplaceToggle,
                one: Message::Replace,
                all: Message::ReplaceAll,
            });
            content = content.push(self.find.view(
                t,
                self.place.find_field(),
                Message::FindQuery,
                |back| Message::FindMove { back },
                Message::FindToggle,
                replace,
                Message::FindClose,
            ));
        }
        if let Some(error) = self.edit_error(t) {
            content = content.push(error);
        }
        if let Some(status) = self.blame_status(t) {
            content = content.push(status);
        }
        content.push(
            container(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(1)
                .style(crate::theme::style::panel(t)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn state() -> State {
        State {
            request: 2,
            place: Place::Window,
            other_version: false,
            path: "notes.txt".into(),
            version: FileVersion::WorkTree,
            loaded: None,
            scroll: ScrollPos::default(),
            anchor: (0, 0),
            head: (0, 0),
            dragging: false,
            last_click: None,
            comparison_labels: None,
            split: false,
            active_pane: Pane::After,
            find: Search::default(),
            reveal: None,
            blame: blame::Blame::default(),
            edit: None,
            saving: None,
            leave_next: None,
            reading_again: false,
            edit_next: false,
            searching_again: false,
            replaced: false,
            replace_next: false,
            source: false,
            clicks: 0,
            clicked: false,
            reads: 0,
            unloaded: false,
            base: None,
            base_key: None,
        }
    }

    #[test]
    fn revisions_are_shortened_only_when_they_are_ids() {
        let id = "c956bdcabe00fc3430c440c570037b38a77d8676";
        assert_eq!(short_revision(id), "c956bdc");
        assert_eq!(short_revision(&format!("{id}^1")), "c956bdc^");
        assert_eq!(short_revision("HEAD"), "HEAD");
        assert_eq!(short_revision("feature/x"), "feature/x");
    }

    #[test]
    fn avoids_shaping_oversized_lines() {
        let path = Path::new("notes.txt");
        let line = vec![b'x'; MAX_LINE_BYTES];
        assert!(matches!(
            Document::from_bytes(path, line.clone()),
            Document::Text(_)
        ));
        let mut long_line = line;
        long_line.push(b'x');
        assert!(matches!(
            Document::from_bytes(path, long_line),
            Document::LongLine
        ));
    }

    #[test]
    fn selection_copies_unicode_and_original_line_endings() {
        let mut state = state();
        let original = "a 한글\r\n\tfinal\n";
        let document = Document::from_bytes(&state.path, original.as_bytes().to_vec());
        let _ = state.update(Message::Loaded(2, Ok(Arc::new(document))));
        let pointer = TextPointer {
            button: Button::Left,
            caret: 3,
            hit: 3,
            point: iced::Point::ORIGIN,
        };
        let _ = state.update(Message::Pressed(Pane::After, 0, pointer));
        let _ = state.update(Message::DragEnd);
        let _ = state.update(Message::Pressed(Pane::After, 0, pointer));
        assert!(
            matches!(state.update(Message::Copy).output, Some(Output::Copy(text)) if text == "한글")
        );
        let _ = state.update(Message::Dragged(Pane::After, 1, pointer));
        assert!(
            matches!(state.update(Message::Copy).output, Some(Output::Copy(text)) if text == "한글\r\n\tf")
        );
        let _ = state.update(Message::SelectAll);
        assert!(
            matches!(state.update(Message::Copy).output, Some(Output::Copy(text)) if text == original)
        );
    }

    #[test]
    fn text_selected_in_the_path_is_copied_as_a_path() {
        let mut state = state();
        assert!(matches!(
            state.update(Message::CopyText("src".into())).output,
            Some(Output::CopyPath(text)) if text == "src"
        ));
    }

    #[test]
    fn a_selection_started_in_the_path_drops_the_lines_selection() {
        let mut state = state();
        state.head = (3, 0);
        assert!(!state.selection().is_empty());
        let _ = state.update(Message::PathSelected);
        assert!(state.selection().is_empty(), "one selection at a time");
    }

    #[test]
    fn inline_copy_keeps_markers_and_separates_an_old_eof_line_from_its_replacement() {
        let mut state = state();
        let mut document = Document::from_bytes(&state.path, "anchor\r\n새 값".as_bytes().to_vec());
        let Document::Text(code) = &mut document else {
            panic!("text file")
        };
        code.preview_rows = Some(vec![
            PreviewRow::File(0, LineKind::Context),
            PreviewRow::Removed {
                number: 2,
                text: "이전\t값".into(),
                newline: false,
            },
            PreviewRow::File(1, LineKind::Added),
        ]);
        let _ = state.update(Message::Loaded(2, Ok(Arc::new(document))));
        let _ = state.update(Message::SelectAll);
        assert_eq!(
            state.copy_selection().as_deref(),
            Some("anchor\r\n-이전\t값\n+새 값")
        );

        state.anchor = (2, 1);
        state.head = (1, 1);
        assert_eq!(state.copy_selection().as_deref(), Some("이전\t값\n+"));
    }

    #[test]
    fn a_previous_open_cannot_replace_the_current_document() {
        let mut state = state();
        let _ = state.update(Message::Loaded(1, Ok(Arc::new(Document::Binary))));
        assert!(state.loaded.is_none());
        let _ = state.update(Message::Loaded(2, Err("current".into())));
        let _ = state.update(Message::Loaded(1, Ok(Arc::new(Document::Binary))));
        assert!(matches!(state.loaded, Some(Err(ref error)) if error == "current"));
    }

    #[test]
    fn recognizes_binary_and_empty_files() {
        // No encoding has the second one's bytes.
        for bytes in [vec![0], vec![0xff, 0xfe, 0x80, 0x81]] {
            assert!(matches!(
                Document::from_bytes(Path::new("file"), bytes),
                Document::Binary
            ));
        }
        assert!(
            matches!(Document::from_bytes(Path::new("file"), Vec::new()), Document::Text(code) if code.lines.is_empty())
        );
    }
}
