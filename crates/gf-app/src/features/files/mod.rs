//! The Files tab: the repository's files as folders on the left, the
//! picked one on the right.
//!
//! ```text
//! ┌ FILES (214) ── find ⌘⇧F ┬ crates/gf-app/src/main.rs       save ⌘S ┐
//! │ ▾ crates/ (190)         │   1  fn main() {                        │
//! │   ▾ gf-app/src/ (120)   │   2      gf_app::run();                 │
//! │       main.rs         ● │   3  }                                  │
//! └─────────────────────────┴─────────────────────────────────────────┘
//! ```
//!
//! The right side is the file viewer ([`code_view::State`]), which reads
//! and edits the file. Every file picked stays open in its own tab ([`tabs`]),
//! with its edits and undo history; ↑/↓ only preview. The app runs the
//! viewers' messages, as it does the ones of the viewer's own window.

mod tabs;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gf_git::{FileList, Repository};
use iced::widget::{column, row, space, text::Wrapping};
use iced::{Element, Length, Task};

use crate::feature::{Cx, Feature, Update};
use crate::features::code_view;
use crate::features::context_menu::{self, Entry, Menu};
use crate::nav::{self, Key, Moved, Nav};
use crate::repo_tab::Touched;
use crate::theme::{TextWidth, Tokens};
use crate::widgets::file_tree::{self, Row, Tree};
use crate::widgets::memo::{Memo, Same};
use crate::widgets::virtual_list::{ScrollPos, virtual_list};
use crate::widgets::{self, colored, dim, format};

const LIST_ID: &str = "gf-files-tree";
/// Columns a folder's arrow and icon take: file names start past them.
const ICON_COLS: usize = 4;

/// The repository's files, in path order, and their folders.
#[derive(Debug)]
pub struct Listing {
    list: Arc<FileList>,
    tree: Tree,
}

impl Listing {
    fn new(list: FileList) -> Self {
        let tree = Tree::new(list.files.iter().map(PathBuf::as_path).enumerate());
        let list = Arc::new(list);
        Self { list, tree }
    }

    fn index(&self, path: &Path) -> Option<usize> {
        self.list
            .files
            .binary_search_by(|file| file.as_path().cmp(path))
            .ok()
    }

    /// Whether `path` is listed, or a folder of listed files. The watcher
    /// names only the folder when one is moved away.
    fn has_any(&self, path: &Path) -> bool {
        let files = &self.list.files;
        let at = files.partition_point(|file| file.as_path() < path);
        files.get(at).is_some_and(|file| file.starts_with(path))
    }

    fn path_of(&self, row: usize) -> &Path {
        match self.tree.row(row) {
            Row::Folder { path, .. } => path,
            Row::File { index, .. } => &self.list.files[*index],
        }
    }
}

/// The rows on screen when nothing is scrolled away, and what the widest
/// of them needs.
type Rows = (Rc<[usize]>, TextWidth);

#[derive(Debug, Default)]
pub struct State {
    /// The tab was opened (`+`) and not closed.
    pub open: bool,
    /// It is the one in front, unless the terminal's is.
    pub shown: bool,
    listing: Option<Arc<Listing>>,
    /// Why it could not be read.
    error: Option<String>,
    /// It is being read.
    reading: bool,
    /// What changed since it was last read.
    touched: Option<Touched>,
    /// Folders start folded: a repository can have thousands.
    unfolded: HashSet<PathBuf>,
    /// Changes with `unfolded`.
    revision: u64,
    /// The file on the right.
    selected: Option<PathBuf>,
    /// The folder the keys are on, when they are not on the file.
    folder: Option<PathBuf>,
    scroll: ScrollPos,
    /// Scroll to the selected file once it is listed.
    reveal: bool,
    rows: Memo<(Same<Listing>, u64), Rows>,
    /// The open files, left to right; `active` is on screen.
    tabs: Vec<tabs::FileTab>,
    active: usize,
    /// The tab only looked at, if any.
    preview: Option<u64>,
    /// Counts showings, to tell which tabs were used last.
    clock: u64,
    /// The shown file may have changed on disk since it was read.
    stale: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// `None`: the same files as before.
    Listed(Result<Option<Arc<Listing>>, String>),
    Scrolled(ScrollPos),
    /// Fold or unfold.
    ToggleFolder(PathBuf),
    /// The keys moved onto it.
    FocusFolder(PathBuf),
    Select(PathBuf),
    /// Look at it: kept only once acted on.
    Preview(PathBuf),
    /// A tab of the strip.
    Show(u64),
    Close(u64),
    /// A tab of the strip was dragged to where another is.
    Move(u64, u64),
    /// Right-click: the file is shown too.
    FileMenu(PathBuf),
    /// `.`: the selected file's menu.
    OpenMenu,
    Find,
    Editor(PathBuf),
    History(PathBuf),
    Reveal(PathBuf),
    CopyPath(PathBuf),
    /// From the file on screen.
    Viewer(code_view::Message),
    /// From the tab opened by this request.
    Of(u64, code_view::Message),
}

#[derive(Debug)]
pub enum Output {
    /// Show this file on the right.
    Show {
        path: PathBuf,
        preview: bool,
    },
    SwitchTo(u64),
    CloseTab(u64),
    /// Open Find in Files.
    Find,
    Menu(Menu<Message>),
    Editor(PathBuf),
    History(PathBuf),
    Reveal(PathBuf),
    CopyPath(PathBuf),
}

impl State {
    /// What the refresh that just ended says may have changed.
    pub fn touch(&mut self, touched: &Touched) {
        if !self.open {
            return;
        }
        if let Some(viewer) = self.viewer() {
            let stale = touched.includes(viewer.path());
            self.stale |= stale;
        }
        match &mut self.touched {
            Some(before) => *before |= touched.clone(),
            None => self.touched = Some(touched.clone()),
        }
    }

    /// Reads the list again when files may have come or gone. `missing`
    /// are the tracked files that may not be on the disk: git lists those too.
    pub fn read_due(
        &mut self,
        repo: &Repository,
        missing: impl FnOnce() -> HashSet<PathBuf>,
    ) -> Task<Message> {
        if self.reading {
            return Task::none();
        }
        let touched = match (self.touched.take(), &self.listing) {
            (touched, Some(_)) => match touched {
                Some(touched) => touched,
                None => return Task::none(),
            },
            // It failed: again only once something changed, or it would be
            // read over and over.
            (None, None) if self.error.is_some() => return Task::none(),
            (_, None) => Touched::all(),
        };
        self.reading = true;
        let read = read(repo.clone(), self.listing.clone(), touched, missing());
        Task::perform(read, Message::Listed)
    }

    /// Every file, when the list is known to be the current one.
    pub fn current_list(&self) -> Option<Arc<FileList>> {
        let listing = self.listing.as_ref()?;
        (!self.reading && self.touched.is_none()).then(|| listing.list.clone())
    }

    /// Whether the shown file has to be read again, once.
    pub fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    /// Whether the file is one of the list; `None`: that is not read yet.
    pub fn lists(&self, path: &Path) -> Option<bool> {
        let listing = self.listing.as_ref()?;
        Some(listing.index(path).is_some())
    }

    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    /// Closes the tab. Which folders are open stays for the next time.
    pub fn close(&mut self) {
        *self = Self {
            unfolded: std::mem::take(&mut self.unfolded),
            reading: self.reading,
            ..Self::default()
        };
    }

    pub fn restore_scroll(&self) -> Task<Message> {
        let viewer = self.viewer();
        Task::batch([
            nav::scroll_y(LIST_ID, self.scroll.offset),
            viewer.map_or_else(Task::none, |v| v.restore_scroll().map(Message::Viewer)),
        ])
    }

    fn unfolded(&self, path: &Path) -> bool {
        self.unfolded.contains(path)
    }

    fn rows(&self, listing: &Arc<Listing>) -> Rows {
        self.rows.get((Same(listing.clone()), self.revision), || {
            let rows: Rc<[usize]> = listing.tree.visible(|path| self.unfolded(path)).collect();
            let width = rows
                .iter()
                .map(|&row| match listing.tree.row(row) {
                    Row::Folder {
                        label,
                        depth,
                        count,
                        ..
                    } => {
                        TextWidth::cols(2 * depth + ICON_COLS + 2)
                            + TextWidth::of(&format!("{}/ ({count})", label.display()))
                    }
                    Row::File { index, depth } => {
                        let name = widgets::file_name_label(&listing.list.files[*index]);
                        TextWidth::cols(2 * depth + ICON_COLS + 2) + TextWidth::of(&name)
                    }
                })
                .fold(TextWidth::default(), TextWidth::max);
            (rows, width)
        })
    }

    /// Scrolls to the selected file, unfolding the folders that hide it.
    pub fn reveal_selected(&mut self, t: &Tokens) -> Task<Message> {
        let Some(listing) = self.listing.clone() else {
            self.reveal = true;
            return Task::none();
        };
        self.reveal = false;
        let found = self.selected.as_deref().and_then(|p| listing.index(p));
        let Some((at, folders)) = found.and_then(|index| listing.tree.locate(index)) else {
            return Task::none();
        };
        for folder in folders {
            self.unfolded.insert(folder.to_path_buf());
        }
        self.revision = self.revision.wrapping_add(1);
        let (rows, _) = self.rows(&listing);
        let Ok(row) = rows.binary_search(&at) else {
            return Task::none();
        };
        // Measured: a list that was not drawn yet has no height to go by.
        widgets::file_search::reveal_row(LIST_ID, row, row_height(t))
    }

    /// The list came: to the file picked before that, if any.
    pub fn reveal_listed(&mut self, t: &Tokens) -> Task<Message> {
        if self.reveal {
            self.reveal_selected(t)
        } else {
            Task::none()
        }
    }

    fn toggle(&mut self, path: PathBuf) {
        if !self.unfolded.remove(&path) {
            self.unfolded.insert(path.clone());
        }
        self.folder = Some(path);
        self.revision = self.revision.wrapping_add(1);
    }

    /// ↑/↓ and the page keys move over files and folders; → and ← unfold
    /// and fold, as in any tree. `None`: not for the list.
    pub fn nav(&self, n: Nav, t: &Tokens) -> Option<Moved<Message>> {
        if n.key == Key::Char('e') && self.viewer().is_some() {
            return Some(Moved::message(Message::Viewer(
                code_view::Message::StartEdit,
            )));
        }
        if n.key == Key::Enter
            && self.folder.is_none()
            && let Some(viewer) = self.viewer()
            && viewer.types_on_enter()
        {
            return Some(Moved::message(Message::Viewer(
                code_view::Message::StartEdit,
            )));
        }
        let listing = self.listing.as_ref()?;
        let (rows, _) = self.rows(listing);
        let on = self.folder.as_deref().or(self.selected.as_deref());
        let current = on.and_then(|on| rows.iter().position(|&row| listing.path_of(row) == on));
        let folder = current.and_then(|i| match listing.tree.row(rows[i]) {
            Row::Folder { path, .. } => Some((path, self.unfolded(path))),
            Row::File { .. } => None,
        });
        let toggle = |path: &Path| Moved::message(Message::ToggleFolder(path.to_path_buf()));
        let go = |i: usize| {
            let path = listing.path_of(rows[i]).to_path_buf();
            let message = match listing.tree.row(rows[i]) {
                Row::Folder { .. } => Message::FocusFolder(path),
                Row::File { .. } => Message::Preview(path),
            };
            let shown = nav::reveal(LIST_ID, self.scroll, i, row_height(t));
            Moved::message(message).with_task(shown)
        };
        match (n.key, folder) {
            (Key::Enter, Some((path, _))) => return Some(toggle(path)),
            (Key::Right, Some((path, false))) => return Some(toggle(path)),
            // Into the folder: its first row is the next one.
            (Key::Right, Some((_, true))) => return current.map(|i| go(i + 1)),
            (Key::Left, Some((path, true))) => return Some(toggle(path)),
            // To the folder around; ← on the top level leaves the list.
            (Key::Left, _) => {
                let around = |row| listing.tree.fold_target(row, |path| self.unfolded(path));
                let (target, _) = around(rows[current?])?;
                return rows.binary_search(&target).ok().map(go);
            }
            (Key::Char('-'), _) => {
                let around = |row| listing.tree.fold_target(row, |path| self.unfolded(path));
                let folded = current.and_then(|i| around(rows[i]));
                return Some(folded.map_or_else(Moved::stay, |(at, path)| {
                    let at = rows.binary_search(&at).unwrap_or_default();
                    let shown = nav::reveal(LIST_ID, self.scroll, at, row_height(t));
                    toggle(path).with_task(shown)
                }));
            }
            (Key::Char('.'), _) => {
                return Some(if self.folder.is_none() && self.selected.is_some() {
                    Moved::message(Message::OpenMenu)
                } else {
                    Moved::stay()
                });
            }
            _ => {}
        }
        let page = nav::page(self.scroll, row_height(t));
        let next = nav::step(current, rows.len(), n.key, page)?;
        Some(if current == Some(next) {
            Moved::stay()
        } else {
            go(next)
        })
    }

    fn menu(&self) -> Option<Menu<Message>> {
        let path = self.selected.clone()?;
        Some(Menu {
            title: format::repo_path(&path),
            entries: vec![
                Entry::item(
                    'x',
                    context_menu::OPEN_IN_EDITOR,
                    "this file in your external editor",
                    Message::Editor(path.clone()),
                ),
                Entry::item(
                    'h',
                    "file history",
                    "the commits that changed this file",
                    Message::History(path.clone()),
                ),
                Entry::item(
                    'f',
                    format!("reveal in {}", crate::platform::FILE_MANAGER),
                    "show the file in its folder",
                    Message::Reveal(path.clone()),
                ),
                Entry::item(
                    'y',
                    "copy path",
                    "the file's path in the repository",
                    Message::CopyPath(path),
                ),
            ],
        })
    }

    /// `change`: its code in the working tree, which colors the name.
    fn file_row<'a>(
        &'a self,
        t: &'a Tokens,
        path: &'a Path,
        depth: usize,
        change: Option<char>,
    ) -> Element<'a, Message> {
        let color = change.map_or(t.fg, |code| widgets::change_color(t, code));
        let mark = self
            .unsaved(path)
            .then(|| colored(t, "●", t.warning()).wrapping(Wrapping::None));
        let line = row![
            space().width(file_tree::indent(t, depth)),
            space().width(Length::Fixed(t.cols(ICON_COLS))),
            colored(t, widgets::file_name_label(path), color).wrapping(Wrapping::None),
            space().width(Length::Fixed(t.cols(1))),
            mark,
        ]
        .align_y(iced::Alignment::Center);
        let on = self.folder.is_none() && self.selected.as_deref() == Some(path);
        let line = widgets::list_row(t, line, on, Message::Select(path.to_path_buf()));
        let line =
            iced::widget::mouse_area(line).on_right_press(Message::FileMenu(path.to_path_buf()));
        // In words too: colors can be hard to tell apart.
        let hint = match change.map(change_word) {
            Some(word) => format!("{} · {word}", format::repo_path(path)),
            None => format::repo_path(path),
        };
        widgets::tip(t, line, hint)
    }
}

fn change_word(code: char) -> &'static str {
    match code {
        'A' | '?' => "new",
        'R' => "renamed",
        'C' => "copied",
        'U' => "conflict",
        _ => "modified",
    }
}

fn row_height(t: &Tokens) -> f32 {
    t.row(1.7)
}

/// The files now, or `None` when they are the ones of `before`.
async fn read(
    repo: Repository,
    before: Option<Arc<Listing>>,
    touched: Touched,
    missing: HashSet<PathBuf>,
) -> Result<Option<Arc<Listing>>, String> {
    let join = |e: tokio::task::JoinError| e.to_string();
    if let (Some(before), Some(paths)) = (before.clone(), touched.listed()) {
        // Most refreshes come from a file being saved: no file is new.
        let (paths, root) = (paths.clone(), repo.cwd().to_path_buf());
        let same = tokio::task::spawn_blocking(move || {
            paths.iter().all(|path| {
                let on_disk = root.join(path).symlink_metadata();
                let ignores = path.file_name().is_some_and(|name| name == ".gitignore");
                !ignores
                    && !on_disk.as_ref().is_ok_and(std::fs::Metadata::is_dir)
                    && if on_disk.is_ok() {
                        before.index(path).is_some()
                    } else {
                        !before.has_any(path)
                    }
            })
        });
        if same.await.map_err(join)? {
            return Ok(None);
        }
    }
    let mut list = repo
        .searched_files(&[], gf_git::CancellationToken::new())
        .await
        .map_err(|e| e.to_string())?;
    let root = repo.cwd().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let gone = |file: &PathBuf| root.join(file).symlink_metadata().is_err();
        list.files
            .retain(|file| !(missing.contains(file) && gone(file)));
        let same = before.is_some_and(|before| *before.list == list);
        (!same).then(|| Arc::new(Listing::new(list)))
    })
    .await
    .map_err(join)
}

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message {
            Message::Listed(result) => {
                self.reading = false;
                self.error = None;
                match result {
                    Ok(Some(listing)) => self.listing = Some(listing),
                    Ok(None) => {}
                    Err(error) => {
                        self.listing = None;
                        self.error = Some(error);
                    }
                }
            }
            Message::Scrolled(scroll) => self.scroll = scroll,
            Message::ToggleFolder(path) => self.toggle(path),
            Message::FocusFolder(path) => self.folder = Some(path),
            Message::Select(path) => {
                // Back from a folder to the file on the right, which is kept
                // now. The list is of the files as they are now: not for
                // another version.
                if let Some(request) = self.shows_current(&path) {
                    self.folder = None;
                    self.pin(request);
                    return Update::none();
                }
                return Update::output(Output::Show {
                    path,
                    preview: false,
                });
            }
            Message::Preview(path) => {
                if self.shows_current(&path).is_some() {
                    self.folder = None;
                    return Update::none();
                }
                return Update::output(Output::Show {
                    path,
                    preview: true,
                });
            }
            Message::Show(request) => return Update::output(Output::SwitchTo(request)),
            Message::Close(request) => return Update::output(Output::CloseTab(request)),
            Message::Move(from, to) => self.move_tab(from, to),
            Message::OpenMenu | Message::FileMenu(_) => {
                if let Some(menu) = self.menu() {
                    return Update::output(Output::Menu(menu));
                }
            }
            Message::Find => return Update::output(Output::Find),
            Message::Editor(path) => return Update::output(Output::Editor(path)),
            Message::History(path) => return Update::output(Output::History(path)),
            Message::Reveal(path) => return Update::output(Output::Reveal(path)),
            Message::CopyPath(path) => return Update::output(Output::CopyPath(path)),
            // The app runs the viewer.
            Message::Viewer(_) | Message::Of(..) => {}
        }
        Update::none()
    }

    /// The list; [`State::file_view`] is the other side.
    fn view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let count = self
            .listing
            .as_ref()
            .map_or(0, |listing| listing.list.files.len());
        let partial = self.listing.as_ref().is_some_and(|l| l.list.truncated);
        let title = if count == 0 {
            "FILES".to_owned()
        } else if partial {
            format!("FILES (first {count})")
        } else {
            format!("FILES ({count})")
        };
        let body: Element<'a, Message> = match &self.listing {
            _ if let Some(error) = &self.error => colored(t, error.as_str(), t.error()).into(),
            None => widgets::empty_hint(t, "loading…"),
            Some(_) if count == 0 => widgets::empty_hint(t, "no files yet"),
            Some(listing) => {
                let (rows, width) = self.rows(listing);
                virtual_list(
                    LIST_ID,
                    rows.len(),
                    row_height(t),
                    t.text_width(width) + 30.0,
                    self.scroll,
                    move |i| match listing.tree.row(rows[i]) {
                        Row::File { index, depth } => {
                            let path = &listing.list.files[*index];
                            let change = cx.snapshot.and_then(|snap| {
                                snap.change_files.code_at(&snap.status.entries, path)
                            });
                            self.file_row(t, path, *depth, change)
                        }
                        Row::Folder {
                            path,
                            label,
                            depth,
                            count,
                            ..
                        } => file_tree::folder(
                            t,
                            label,
                            cx.snapshot
                                .and_then(|snap| snap.change_files.folder_code(path)),
                            *depth,
                            *count,
                            self.unfolded(path),
                            self.folder.as_ref() == Some(path),
                            Message::ToggleFolder(path.clone()),
                        ),
                    },
                    Message::Scrolled,
                )
            }
        };
        let body = if partial {
            let more = "There are more files than are listed here. \
                        `find` with a file mask reaches the others.";
            let more = dim(t, more).wrapping(Wrapping::Word);
            column![more, iced::widget::container(body).height(Length::Fill)]
                .spacing(6)
                .into()
        } else {
            body
        };
        let find = widgets::tip(
            t,
            widgets::text_button(t, "find", Some("⌘⇧F"), Some(Message::Find)),
            "find a file by its name or text".into(),
        );
        widgets::accent_panel_with_action(t, title, t.accent(), find, body)
    }
}

impl State {
    /// The request of the shown tab, if it is `path` as it is now.
    fn shows_current(&self, path: &Path) -> Option<u64> {
        let viewer = self.viewer().filter(|v| !v.other_version)?;
        (viewer.path() == path).then(|| viewer.request())
    }

    pub fn file_view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        match self.viewer() {
            Some(viewer) => {
                let view = viewer
                    .tab_view(cx, self.lists(viewer.path()) == Some(true))
                    .map(Message::Viewer);
                // Each tab has its own widgets: a scroll position or the
                // highlighter's state must not carry over to the next file.
                let keyed = iced::widget::keyed_column([(viewer.request(), view)])
                    .width(Length::Fill)
                    .height(Length::Fill);
                column![self.strip(t), keyed].spacing(4).into()
            }
            None => widgets::panel_with_action(
                t,
                "FILE".into(),
                space(),
                widgets::empty_hint(t, "pick a file on the left, or find one with ⌘⇧F"),
            ),
        }
    }
}
