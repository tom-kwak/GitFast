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

use crate::theme::space as scale;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gf_git::{FileList, IgnoredFiles, Repository};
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
/// The box a new file's or folder's name is typed in.
pub const NAME_ID: &str = "gf-files-new-name";
/// Columns a folder's arrow and icon take: file names start past them.
const ICON_COLS: usize = 4;

/// What is directly in an ignored folder.
#[derive(Debug, Default, PartialEq, Eq)]
struct Contents {
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
}

/// What a [`Listing`] is made of.
#[derive(Debug, PartialEq, Eq)]
struct Source {
    /// Tracked and untracked files: what Find in Files searches too.
    list: Arc<FileList>,
    ignored: Arc<IgnoredFiles>,
    /// The ignored folders that are unfolded, and what is in them.
    opened: BTreeMap<PathBuf, Contents>,
    /// Folders with no file anywhere in them, in order.
    empty: Vec<PathBuf>,
}

/// The repository's files, ignored ones too, in path order, and their
/// folders.
#[derive(Debug)]
pub struct Listing {
    source: Source,
    files: Vec<PathBuf>,
    /// Of each of `files`, whether it is ignored.
    ignored: Vec<bool>,
    ignored_folders: HashSet<PathBuf>,
    tree: Tree,
}

impl Listing {
    fn new(source: Source) -> Self {
        let mut all: Vec<(PathBuf, bool)> = Vec::new();
        all.extend(source.list.files.iter().map(|file| (file.clone(), false)));
        let opened = source.opened.values();
        let ignored = source.ignored.files.iter();
        let ignored = ignored.chain(opened.clone().flat_map(|c| &c.files));
        all.extend(ignored.map(|file| (file.clone(), true)));
        all.sort();
        all.dedup_by(|next, first| next.0 == first.0);
        let (files, ignored): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        let ignored_folders: HashSet<PathBuf> = (source.ignored.folders.iter())
            .chain(opened.flat_map(|c| &c.folders))
            .cloned()
            .collect();
        let tree = Tree::with_ignored(
            files
                .iter()
                .enumerate()
                .map(|(i, file)| (i, file.as_path(), ignored[i])),
            ignored_folders.iter().map(PathBuf::as_path),
            source.empty.iter().map(PathBuf::as_path),
        );
        Self {
            source,
            files,
            ignored,
            ignored_folders,
            tree,
        }
    }

    fn index(&self, path: &Path) -> Option<usize> {
        self.files
            .binary_search_by(|file| file.as_path().cmp(path))
            .ok()
    }

    /// Whether `path` is listed, or a folder of listed files. The watcher
    /// names only the folder when one is moved away.
    fn has_any(&self, path: &Path) -> bool {
        let at = self.files.partition_point(|file| file.as_path() < path);
        self.files
            .get(at)
            .is_some_and(|file| file.starts_with(path))
    }

    fn path_of(&self, row: usize) -> &Path {
        match self.tree.row(row) {
            Row::Folder { path, .. } => path,
            Row::File { index, .. } => &self.files[*index],
        }
    }
}

/// The rows on screen when nothing is scrolled away, and what the widest
/// of them needs.
type Rows = (Rc<[usize]>, TextWidth);

/// The name being typed for a new file or folder, in a row of the tree.
#[derive(Debug)]
pub struct Naming {
    /// Where it goes (empty: the top).
    pub folder: PathBuf,
    pub is_folder: bool,
    pub name: String,
    /// Why it cannot be made, said under the box.
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct State {
    naming: Option<Naming>,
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
    /// An ignored folder was unfolded since: what is in it is to be read.
    expand: bool,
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
    /// `.`: the menu of the selected file or the focused folder.
    OpenMenu,
    /// Right-click on a folder: its key, and where it is.
    FolderMenu(PathBuf, PathBuf),
    /// Name a new file in this folder (empty: at the top).
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Name(String),
    NameSubmit,
    NameCancel,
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
    /// An ignored folder is to be read.
    Expand,
    SwitchTo(u64),
    CloseTab(u64),
    /// Open Find in Files.
    Find,
    Menu(Menu<Message>),
    Editor(PathBuf),
    History(PathBuf),
    Reveal(PathBuf),
    CopyPath(PathBuf),
    /// A box to name something in this folder was asked for.
    Name {
        folder: PathBuf,
        is_folder: bool,
    },
    /// Make what was named.
    Create {
        path: PathBuf,
        is_folder: bool,
    },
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
        let expand = std::mem::take(&mut self.expand);
        // `None`: the files are the same, only more of them are to be shown.
        let touched = match (self.touched.take(), &self.listing) {
            (touched, Some(_)) => match touched {
                Some(_) if expand => Some(Touched::all()),
                None if !expand => return Task::none(),
                touched => touched,
            },
            // It failed: again only once something changed, or it would be
            // read over and over.
            (None, None) if self.error.is_some() => return Task::none(),
            (_, None) => Some(Touched::all()),
        };
        self.reading = true;
        let unfolded = self.unfolded.clone();
        let read = read(
            repo.clone(),
            self.listing.clone(),
            touched,
            unfolded,
            missing(),
        );
        Task::perform(read, Message::Listed)
    }

    /// Every file, when the list is known to be the current one.
    pub fn current_list(&self) -> Option<Arc<FileList>> {
        let listing = self.listing.as_ref()?;
        (!self.reading && self.touched.is_none()).then(|| listing.source.list.clone())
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

    /// The folder a new file goes to: the one the keys are on, else the
    /// one of the selected file.
    fn target_folder(&self) -> PathBuf {
        if let (Some(on), Some(listing)) = (&self.folder, &self.listing) {
            let (rows, _) = self.rows(listing);
            let found = rows.iter().find_map(|&row| match listing.tree.row(row) {
                Row::Folder { path, label, .. } if path == on => Some(folder_of(path, label)),
                _ => None,
            });
            return found.unwrap_or_else(|| on.clone());
        }
        let parent = self.selected.as_deref().and_then(Path::parent);
        parent.map(Path::to_path_buf).unwrap_or_default()
    }

    /// Puts the keys on a folder.
    pub fn focus_folder(&mut self, path: &Path) {
        self.folder = Some(path.to_path_buf());
    }

    /// Puts the box for a new name in `folder`, unfolded to show it, and
    /// scrolls there.
    pub fn name_in(&mut self, folder: PathBuf, is_folder: bool, t: &Tokens) -> Task<Message> {
        for around in folder.ancestors() {
            if !around.as_os_str().is_empty() {
                self.unfolded.insert(around.to_path_buf());
            }
        }
        let ignored = self.listing.as_ref();
        self.expand |= ignored.is_some_and(|l| l.ignored_folders.contains(&folder));
        self.revision = self.revision.wrapping_add(1);
        self.naming = Some(Naming {
            folder,
            is_folder,
            name: String::new(),
            error: None,
        });
        let scroll = self.listing.clone().map_or_else(Task::none, |listing| {
            let (rows, _) = self.rows(&listing);
            let (at, _) = self.naming_at(&listing, &rows);
            widgets::file_search::reveal_row(LIST_ID, at, row_height(t))
        });
        Task::batch([scroll, iced::widget::operation::focus(NAME_ID)])
    }

    pub fn naming_mut(&mut self) -> Option<&mut Naming> {
        self.naming.as_mut()
    }

    pub fn stop_naming(&mut self) {
        self.naming = None;
    }

    /// The row the box for a new name takes, and how deep it is: first in
    /// its folder for a folder, after the folders there for a file.
    fn naming_at(&self, listing: &Listing, rows: &[usize]) -> (usize, usize) {
        let Some(naming) = &self.naming else {
            return (0, 0);
        };
        let depth_of = |row: usize| match listing.tree.row(row) {
            Row::Folder { depth, .. } | Row::File { depth, .. } => *depth,
        };
        let around = rows.iter().position(|&row| match listing.tree.row(row) {
            Row::Folder { path, label, .. } => folder_of(path, label) == naming.folder,
            Row::File { .. } => false,
        });
        let (mut at, depth) = around.map_or((0, 0), |i| (i + 1, depth_of(rows[i]) + 1));
        if !naming.is_folder {
            while at < rows.len()
                && (depth_of(rows[at]) > depth
                    || depth_of(rows[at]) == depth
                        && matches!(listing.tree.row(rows[at]), Row::Folder { .. }))
            {
                at += 1;
            }
        }
        (at, depth)
    }

    fn name_row<'a>(
        &'a self,
        t: &'a Tokens,
        naming: &'a Naming,
        depth: usize,
    ) -> Element<'a, Message> {
        let hint = if naming.is_folder {
            "folder name"
        } else {
            "file name"
        };
        let input = iced::widget::text_input(hint, &naming.name)
            .id(NAME_ID)
            .on_input(Message::Name)
            .on_submit(Message::NameSubmit)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .padding(t.inline_field_pad())
            .width(Length::Fixed(t.cols(28)))
            .style(crate::theme::style::field_input(t));
        let glyph = if naming.is_folder { "⊞" } else { "⊕" };
        row![
            space().width(file_tree::indent(t, depth)),
            space().width(Length::Fixed(t.cols(1))),
            widgets::glyph(t, glyph, t.dim),
            space().width(Length::Fixed(t.cols(1))),
            input,
        ]
        .height(Length::Fill)
        .align_y(iced::Alignment::Center)
        .into()
    }

    /// Something was just made at `path`: its folders are unfolded, an
    /// ignored one too, and the list is read again.
    pub fn created(&mut self, path: &Path) {
        for folder in path.ancestors().skip(1) {
            if !folder.as_os_str().is_empty() {
                self.unfolded.insert(folder.to_path_buf());
            }
        }
        self.revision = self.revision.wrapping_add(1);
        self.touch(&Touched::all());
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
                        let name = widgets::file_name_label(&listing.files[*index]);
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
        let found = self.selected.as_deref().and_then(|p| listing.index(p));
        // A file just made is in the list that is on its way.
        self.reveal = found.is_none() && (self.reading || self.touched.is_some());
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

    /// Whether what is in the folder has to be read now.
    fn toggle(&mut self, path: PathBuf) -> bool {
        let opened = !self.unfolded.remove(&path);
        if opened {
            self.unfolded.insert(path.clone());
        }
        let listing = self.listing.as_ref();
        let read = opened && listing.is_some_and(|l| l.ignored_folders.contains(&path));
        self.expand |= read;
        self.folder = Some(path);
        self.revision = self.revision.wrapping_add(1);
        read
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
            (Key::Char('n'), _) if self.naming.is_none() => {
                return Some(Moved::message(Message::NewFile(self.target_folder())));
            }
            (Key::Char('.'), _) => {
                return Some(if self.folder.is_some() || self.selected.is_some() {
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

    fn folder_menu(folder: PathBuf) -> Menu<Message> {
        Menu {
            title: format!("{}/", format::repo_path(&folder)),
            entries: vec![
                new_file_entry(folder.clone()),
                new_folder_entry(folder.clone()),
                Entry::item(
                    'f',
                    format!("reveal in {}", crate::platform::FILE_MANAGER),
                    "show the folder",
                    Message::Reveal(folder.clone()),
                ),
                Entry::item(
                    'y',
                    "copy path",
                    "the folder's path in the repository",
                    Message::CopyPath(folder),
                ),
            ],
        }
    }

    fn menu(&self) -> Option<Menu<Message>> {
        if self.folder.is_some() {
            return Some(Self::folder_menu(self.target_folder()));
        }
        let path = self.selected.clone()?;
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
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
                new_file_entry(folder.clone()),
                new_folder_entry(folder),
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
        ignored: bool,
    ) -> Element<'a, Message> {
        let color = change.map_or(t.fg, |code| widgets::change_color(t, code));
        let color = if ignored { t.dim } else { color };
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
        let word = change.map(change_word);
        let hint = match word.or(ignored.then_some("ignored")) {
            Some(word) => format!("{} · {word}", format::repo_path(path)),
            None => format::repo_path(path),
        };
        widgets::tip(t, line, hint)
    }
}

/// Where a folder row is: its label may hold the folders below the key's.
fn folder_of(path: &Path, label: &Path) -> PathBuf {
    path.parent()
        .map_or_else(|| label.to_path_buf(), |parent| parent.join(label))
}

fn new_file_entry(folder: PathBuf) -> Entry<Message> {
    Entry::item(
        'n',
        "New File...",
        "make a file in this folder and edit it",
        Message::NewFile(folder),
    )
}

fn new_folder_entry(folder: PathBuf) -> Entry<Message> {
    Entry::item(
        'd',
        "New Folder...",
        "make a folder in this folder",
        Message::NewFolder(folder),
    )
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

/// A folder's row with its menu on a right click.
fn folder_area<'a>(row: Element<'a, Message>, path: &Path, label: &Path) -> Element<'a, Message> {
    let menu = Message::FolderMenu(path.to_path_buf(), folder_of(path, label));
    iced::widget::mouse_area(row).on_right_press(menu).into()
}

fn row_height(t: &Tokens) -> f32 {
    t.row(1.7)
}

/// What is in the unfolded ones of the ignored `folders`.
fn open_folders(
    root: &Path,
    folders: &[PathBuf],
    unfolded: &HashSet<PathBuf>,
) -> BTreeMap<PathBuf, Contents> {
    let mut opened = BTreeMap::new();
    let mut next: Vec<PathBuf> = folders.to_vec();
    let mut room = gf_git::FILE_LIST_LIMIT;
    while let Some(folder) = next.pop() {
        if !unfolded.contains(&folder) {
            continue;
        }
        let mut contents = Contents::default();
        // Gone or not readable: nothing in it.
        let entries = std::fs::read_dir(root.join(&folder)).into_iter().flatten();
        for entry in entries.flatten().take(room) {
            if entry.file_name() == ".git" {
                continue;
            }
            room -= 1;
            let path = folder.join(entry.file_name());
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                contents.folders.push(path);
            } else {
                contents.files.push(path);
            }
        }
        contents.files.sort();
        contents.folders.sort();
        next.extend(contents.folders.iter().cloned());
        opened.insert(folder, contents);
    }
    opened
}

/// The folders with no file in them: the ones of `untracked` that nothing
/// listed is in, and the folders inside those.
fn empty_folders(
    root: &Path,
    untracked: Vec<PathBuf>,
    files: &[PathBuf],
    ignored: &IgnoredFiles,
) -> Vec<PathBuf> {
    let mut used: HashSet<&Path> = HashSet::new();
    for file in files.iter().chain(&ignored.files).chain(&ignored.folders) {
        used.extend(file.ancestors().skip(1));
    }
    let mut next: Vec<PathBuf> = untracked
        .into_iter()
        .filter(|folder| !used.contains(folder.as_path()))
        .collect();
    let mut empty = Vec::new();
    while let Some(folder) = next.pop() {
        if empty.len() >= gf_git::FILE_LIST_LIMIT {
            break;
        }
        let entries = std::fs::read_dir(root.join(&folder)).into_iter().flatten();
        next.extend(entries.flatten().filter_map(|entry| {
            let inside = entry.file_name() != ".git" && entry.file_type().ok()?.is_dir();
            inside.then(|| folder.join(entry.file_name()))
        }));
        empty.push(folder);
    }
    empty.sort();
    empty
}

/// The files now, or `None` when they are the ones of `before`. Without
/// `touched`, git's lists are those of `before`.
async fn read(
    repo: Repository,
    before: Option<Arc<Listing>>,
    touched: Option<Touched>,
    unfolded: HashSet<PathBuf>,
    missing: HashSet<PathBuf>,
) -> Result<Option<Arc<Listing>>, String> {
    let join = |e: tokio::task::JoinError| e.to_string();
    let root = repo.cwd().to_path_buf();
    if let (Some(before), None) = (before.clone(), &touched) {
        return tokio::task::spawn_blocking(move || {
            let source = &before.source;
            let opened = open_folders(&root, &source.ignored.folders, &unfolded);
            (source.opened != opened).then(|| {
                Arc::new(Listing::new(Source {
                    list: source.list.clone(),
                    ignored: source.ignored.clone(),
                    opened,
                    empty: source.empty.clone(),
                }))
            })
        })
        .await
        .map_err(join);
    }
    let touched = touched.unwrap_or_else(Touched::all);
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
                        !before.has_any(path) && !before.source.empty.contains(path)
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
    let ignored = repo.ignored_files().await.map_err(|e| e.to_string())?;
    let untracked = repo.untracked_folders().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let gone = |file: &PathBuf| root.join(file).symlink_metadata().is_err();
        list.files
            .retain(|file| !(missing.contains(file) && gone(file)));
        let opened = open_folders(&root, &ignored.folders, &unfolded);
        let empty = empty_folders(&root, untracked, &list.files, &ignored);
        let source = Source {
            empty,
            list: Arc::new(list),
            ignored: Arc::new(ignored),
            opened,
        };
        let same = before.is_some_and(|before| before.source == source);
        (!same).then(|| Arc::new(Listing::new(source)))
    })
    .await
    .map_err(join)
}

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        // Anything else done in the tree gives the name up.
        if matches!(
            message,
            Message::Select(_)
                | Message::Preview(_)
                | Message::ToggleFolder(_)
                | Message::FocusFolder(_)
                | Message::Show(_)
                | Message::Find
        ) {
            self.naming = None;
        }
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
            Message::ToggleFolder(path) => {
                if self.toggle(path) {
                    return Update::output(Output::Expand);
                }
            }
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
            Message::FolderMenu(key, folder) => {
                self.folder = Some(key);
                return Update::output(Output::Menu(Self::folder_menu(folder)));
            }
            Message::NewFile(folder) => {
                return Update::output(Output::Name {
                    folder,
                    is_folder: false,
                });
            }
            Message::NewFolder(folder) => {
                return Update::output(Output::Name {
                    folder,
                    is_folder: true,
                });
            }
            Message::Name(name) => {
                if let Some(naming) = &mut self.naming {
                    naming.name = name;
                    naming.error = None;
                }
            }
            Message::NameSubmit => {
                // Nothing typed: given up, as a file explorer does.
                let Some(naming) = self.naming.as_ref() else {
                    return Update::none();
                };
                if naming.name.trim().is_empty() {
                    self.naming = None;
                } else {
                    return Update::output(Output::Create {
                        path: naming.folder.join(naming.name.trim()),
                        is_folder: naming.is_folder,
                    });
                }
            }
            Message::NameCancel => self.naming = None,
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
            .map_or(0, |listing| listing.source.list.files.len());
        let listing = self.listing.as_ref();
        let partial = listing.is_some_and(|l| l.source.list.truncated);
        let empty = self.naming.is_none()
            && listing.is_some_and(|l| {
                l.files.is_empty() && l.ignored_folders.is_empty() && l.source.empty.is_empty()
            });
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
            Some(_) if empty => widgets::empty_hint(t, "no files yet"),
            Some(listing) => {
                let (rows, width) = self.rows(listing);
                // The box for a new name, and what is wrong with it, are
                // rows of their own among the others.
                let naming = self.naming.as_ref().map(|naming| {
                    let (at, depth) = self.naming_at(listing, &rows);
                    (naming, at, depth)
                });
                let more = naming.map_or(0, |(n, ..)| 1 + usize::from(n.error.is_some()));
                virtual_list(
                    LIST_ID,
                    rows.len() + more,
                    row_height(t),
                    t.text_width(width) + 30.0,
                    self.scroll,
                    move |i| {
                        let i = match naming {
                            Some((n, at, depth)) if i == at => return self.name_row(t, n, depth),
                            Some((n, at, depth)) if i == at + 1 && more == 2 => {
                                let why = n.error.as_deref().unwrap_or_default();
                                return row![
                                    space().width(file_tree::indent(t, depth)),
                                    // Under the text of the box above.
                                    space().width(Length::Fixed(t.cols(ICON_COLS))),
                                    colored(t, why, t.error()).wrapping(Wrapping::None),
                                ]
                                .into();
                            }
                            Some((_, at, _)) if i > at => i - more,
                            _ => i,
                        };
                        match listing.tree.row(rows[i]) {
                            Row::File { index, depth } => {
                                let path = &listing.files[*index];
                                let change = cx.snapshot.and_then(|snap| {
                                    snap.change_files.code_at(&snap.status.entries, path)
                                });
                                self.file_row(t, path, *depth, change, listing.ignored[*index])
                            }
                            Row::Folder {
                                path,
                                label,
                                depth,
                                ignored: true,
                                ..
                            } => folder_area(
                                file_tree::ignored_folder(
                                    t,
                                    label,
                                    *depth,
                                    self.unfolded(path),
                                    self.folder.as_ref() == Some(path),
                                    Message::ToggleFolder(path.clone()),
                                ),
                                path,
                                label,
                            ),
                            Row::Folder {
                                path,
                                label,
                                depth,
                                count,
                                ..
                            } => folder_area(
                                file_tree::folder(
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
                                path,
                                label,
                            ),
                        }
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
                .spacing(scale::S)
                .into()
        } else {
            body
        };
        let find = widgets::tip(
            t,
            widgets::text_button(t, "find", Some("⌘⇧F"), Some(Message::Find)),
            "find a file by its name or text".into(),
        );
        // Icons, as a file explorer has: names would fold the title.
        let icon = |glyph, hint: &str, message: Message| {
            widgets::icon_button(t, glyph, t.accent(), hint.to_owned(), message)
        };
        let folder = self.target_folder();
        let actions: Element<'a, Message> = row![
            icon("⊕", "New File... (n)", Message::NewFile(folder.clone())),
            icon("⊞", "New Folder...", Message::NewFolder(folder)),
            find,
        ]
        .spacing(scale::S)
        .align_y(iced::Alignment::Center)
        .into();
        widgets::accent_panel_with_action(t, title, t.accent(), actions, body)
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
                column![self.strip(t), keyed].spacing(scale::XS).into()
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
