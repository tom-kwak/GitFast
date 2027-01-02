//! Directory rows shared by the working tree and commit file list.

use crate::theme::space as scale;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use std::cell::RefCell;

use iced::widget::canvas::{self, Geometry, LineJoin, Path as CanvasPath, Stroke};
use iced::widget::{row, space, text::Wrapping};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Theme, mouse};

use crate::theme::{TextWidth, Tokens, style};
use crate::widgets;

#[derive(Debug, Default)]
pub struct Tree(Vec<Row>);

#[derive(Debug)]
pub enum Row {
    Folder {
        /// The first directory is the fold key even if the label grows or shrinks.
        path: PathBuf,
        label: PathBuf,
        depth: usize,
        count: usize,
        end: usize,
        ignored: bool,
    },
    File {
        index: usize,
        depth: usize,
    },
}

#[derive(Default)]
struct Directory {
    folders: BTreeMap<OsString, Self>,
    files: BTreeMap<OsString, Vec<usize>>,
    count: usize,
    ignored: bool,
}

impl Directory {
    fn flatten(self, parent: &Path, depth: usize, rows: &mut Vec<Row>) {
        for (name, mut directory) in self.folders {
            let path = parent.join(&name);
            let mut label = PathBuf::from(name);
            // Consecutive folders with no file rows or branches share one row.
            // An ignored folder keeps its own row: it is read when unfolded.
            while directory.files.is_empty()
                && directory.folders.len() == 1
                && !directory.ignored
                && !directory.folders.values().any(|child| child.ignored)
            {
                let Some((child, nested)) = directory.folders.pop_first() else {
                    break;
                };
                label.push(child);
                directory = nested;
            }
            let start = rows.len();
            let child_parent = parent.join(&label);
            rows.push(Row::Folder {
                path,
                label,
                depth,
                count: directory.count,
                end: 0,
                ignored: directory.ignored,
            });
            directory.flatten(&child_parent, depth + 1, rows);
            let end = rows.len();
            if let Row::Folder { end: next, .. } = &mut rows[start] {
                *next = end;
            }
        }
        rows.extend(
            self.files
                .into_values()
                .flatten()
                .map(|index| Row::File { index, depth }),
        );
    }
}

impl Tree {
    /// File indices still refer to the original list, even after sorting.
    pub fn new<'a>(files: impl IntoIterator<Item = (usize, &'a Path)>) -> Self {
        let files = files.into_iter().map(|(index, path)| (index, path, false));
        Self::with_ignored(files, [], [])
    }

    /// `files` say whether they are ignored: folders count the others.
    /// `folders` are ignored ones, shown even with nothing in them, as the
    /// `empty` ones are.
    pub fn with_ignored<'a>(
        files: impl IntoIterator<Item = (usize, &'a Path, bool)>,
        folders: impl IntoIterator<Item = &'a Path>,
        empty: impl IntoIterator<Item = &'a Path>,
    ) -> Self {
        let mut root = Directory::default();
        for folder in empty {
            let mut dir = &mut root;
            for part in folder.components() {
                dir = dir.folders.entry(part.as_os_str().into()).or_default();
            }
        }
        for folder in folders {
            let mut dir = &mut root;
            for part in folder.components() {
                dir = dir.folders.entry(part.as_os_str().into()).or_default();
            }
            dir.ignored = true;
        }
        for (index, path, ignored) in files {
            let mut dir = &mut root;
            if let Some(parent) = path.parent() {
                for part in parent.components() {
                    dir = dir.folders.entry(part.as_os_str().into()).or_default();
                    dir.count += usize::from(!ignored);
                }
            }
            let name = path.file_name().unwrap_or(path.as_os_str());
            dir.files.entry(name.into()).or_default().push(index);
        }
        let mut rows = Vec::new();
        root.flatten(Path::new(""), 0, &mut rows);
        Self(rows)
    }

    /// Row of file `index` and the folder paths above it, outermost first.
    pub fn locate(&self, index: usize) -> Option<(usize, Vec<&Path>)> {
        let at = self
            .0
            .iter()
            .position(|row| matches!(row, Row::File { index: i, .. } if *i == index))?;
        let folders = self.0[..at]
            .iter()
            .enumerate()
            .filter_map(|(i, row)| match row {
                Row::Folder { path, end, .. } if i < at && at < *end => Some(path.as_path()),
                _ => None,
            })
            .collect();
        Some((at, folders))
    }

    /// What the widest row needs, `file` being the text of a file's row
    /// (by its index in the list) after its indent.
    pub fn text_width(&self, file: impl Fn(usize) -> TextWidth) -> TextWidth {
        self.0
            .iter()
            .map(|row| match row {
                Row::Folder {
                    label,
                    depth,
                    count,
                    ..
                } => {
                    TextWidth::cols(2 * depth + 6)
                        + TextWidth::of(&format!("{}/ ({count})", label.display()))
                }
                Row::File { index, depth } => TextWidth::cols(2 * depth) + file(*index),
            })
            .fold(TextWidth::default(), TextWidth::max)
    }

    pub fn row(&self, index: usize) -> &Row {
        &self.0[index]
    }

    /// Row of file `index`.
    pub fn file_row(&self, index: usize) -> Option<usize> {
        self.0
            .iter()
            .position(|row| matches!(row, Row::File { index: i, .. } if *i == index))
    }

    /// Rows that ↑/↓ land on: files, and folded folders so ↵ can unfold them.
    pub fn is_stop(&self, row: usize, open: impl Fn(&Path) -> bool) -> bool {
        match &self.0[row] {
            Row::Folder { path, .. } => !open(path),
            Row::File { .. } => true,
        }
    }

    /// Tree row and path of the folder that `-` folds from `row`:
    /// the open folder itself or the innermost folder holding the row.
    pub fn fold_target(&self, row: usize, open: impl Fn(&Path) -> bool) -> Option<(usize, &Path)> {
        if let Row::Folder { path, .. } = self.row(row)
            && open(path)
        {
            return Some((row, path));
        }
        self.0[..row]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, candidate)| match candidate {
                Row::Folder { path, end, .. } if row < *end => Some((i, path.as_path())),
                _ => None,
            })
    }

    /// Skip whole subtrees when folded, keeping only rows the list can show.
    pub fn visible(&self, mut open: impl FnMut(&Path) -> bool) -> impl Iterator<Item = usize> {
        let mut index = 0;
        std::iter::from_fn(move || {
            let current = index;
            index = match self.0.get(index)? {
                Row::Folder { path, end, .. } if !open(path) => *end,
                _ => index + 1,
            };
            Some(current)
        })
    }
}

/// Fold and keyboard focus are independent for each pane and group.
#[derive(Debug)]
pub struct Folders<G> {
    collapsed: HashMap<G, HashSet<PathBuf>>,
    pub focused: Option<(G, PathBuf)>,
    pub revision: u64,
}

impl<G> Default for Folders<G> {
    fn default() -> Self {
        Self {
            collapsed: HashMap::new(),
            focused: None,
            revision: 0,
        }
    }
}

impl<G: Copy + Eq + Hash> Folders<G> {
    pub fn open(&self, group: G, path: &Path) -> bool {
        !self
            .collapsed
            .get(&group)
            .is_some_and(|paths| paths.contains(path))
    }

    /// Unfolds `path` (no focus change). Returns whether it was folded.
    pub fn expand(&mut self, group: G, path: &Path) -> bool {
        let removed = self
            .collapsed
            .get_mut(&group)
            .is_some_and(|paths| paths.remove(path));
        if removed {
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    pub fn toggle(&mut self, group: G, path: PathBuf) {
        let paths = self.collapsed.entry(group).or_default();
        if !paths.remove(&path) {
            paths.insert(path.clone());
        }
        self.focused = Some((group, path));
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Two character cells per nesting level.
pub fn indent(t: &Tokens, depth: usize) -> Length {
    Length::Fixed(t.cols(2 * depth))
}

/// Line-drawn folder glyph, one text cell high so it sits among the
/// monospace text: a closed folder, or one whose front tilts open.
struct FolderIcon {
    open: bool,
    color: Color,
}

/// What the cached geometry was drawn from; the virtual list reuses row
/// widgets for other folders as it scrolls.
#[derive(Default)]
struct IconCache {
    cache: canvas::Cache,
    drawn: RefCell<Option<(bool, Color)>>,
}

impl<M> canvas::Program<M> for FolderIcon {
    type State = IconCache;

    fn draw(
        &self,
        state: &IconCache,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let key = (self.open, self.color);
        if *state.drawn.borrow() != Some(key) {
            state.cache.clear();
            *state.drawn.borrow_mut() = Some(key);
        }
        vec![state.cache.draw(renderer, bounds.size(), |frame| {
            // Drawn on a 12×10 grid, centered and scaled to the bounds.
            let s = (bounds.width / 12.0).min(bounds.height / 10.0);
            let (ox, oy) = (
                (bounds.width - 12.0 * s) / 2.0,
                (bounds.height - 10.0 * s) / 2.0,
            );
            let p = |x: f32, y: f32| Point::new(ox + x * s, oy + y * s);
            let stroke = Stroke::default()
                .with_color(self.color)
                .with_width(1.1_f32.max(s * 0.9))
                .with_line_join(LineJoin::Round);
            if self.open {
                let back = CanvasPath::new(|b| {
                    b.move_to(p(0.6, 9.2));
                    b.line_to(p(0.6, 1.4));
                    b.line_to(p(4.2, 1.4));
                    b.line_to(p(5.4, 2.8));
                    b.line_to(p(10.0, 2.8));
                    b.line_to(p(10.0, 4.4));
                });
                let front = CanvasPath::new(|b| {
                    b.move_to(p(0.6, 9.2));
                    b.line_to(p(2.4, 4.4));
                    b.line_to(p(11.6, 4.4));
                    b.line_to(p(9.8, 9.2));
                    b.close();
                });
                frame.stroke(&back, stroke);
                frame.stroke(&front, stroke);
            } else {
                let closed = CanvasPath::new(|b| {
                    b.move_to(p(0.6, 1.4));
                    b.line_to(p(4.2, 1.4));
                    b.line_to(p(5.4, 2.8));
                    b.line_to(p(11.2, 2.8));
                    b.line_to(p(11.2, 9.2));
                    b.line_to(p(0.6, 9.2));
                    b.close();
                });
                frame.stroke(&closed, stroke);
            }
        })]
    }
}

/// Folder glyph sized to the font, in the folder color.
fn folder_icon<'a, M: 'a>(t: &Tokens, open: bool) -> Element<'a, M> {
    canvas::Canvas::new(FolderIcon {
        open,
        color: t.folder(),
    })
    .width(Length::Fixed(t.font_size.round()))
    .height(Length::Fixed((t.font_size * 0.85).round()))
    .into()
}

/// A folder's row. `change`: the code its name is colored by, in a list
/// that marks changes.
#[allow(clippy::too_many_arguments)]
pub fn folder<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &Path,
    change: Option<char>,
    depth: usize,
    count: usize,
    open: bool,
    focused: bool,
    message: M,
) -> Element<'a, M> {
    let name = change.map_or(t.folder(), |code| widgets::change_color(t, code));
    let keys = "expand or collapse folder ↵ · fold from inside -";
    let hint = match change {
        Some('U') => format!("has conflicts · {keys}"),
        Some('?') => format!("has new files · {keys}"),
        Some(_) => format!("has changed files · {keys}"),
        None => keys.to_owned(),
    };
    let count = Some(count);
    folder_row(t, label, name, depth, count, open, focused, hint, message)
}

/// The row of a folder the ignore rules leave out: dim, and without a
/// count of what is not read.
pub fn ignored_folder<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &Path,
    depth: usize,
    open: bool,
    focused: bool,
    message: M,
) -> Element<'a, M> {
    let hint = "ignored · expand or collapse folder ↵ · fold from inside -".to_owned();
    folder_row(t, label, t.dim, depth, None, open, focused, hint, message)
}

#[allow(clippy::too_many_arguments)]
fn folder_row<'a, M: Clone + 'a>(
    t: &'a Tokens,
    label: &Path,
    name: Color,
    depth: usize,
    count: Option<usize>,
    open: bool,
    focused: bool,
    hint: String,
    message: M,
) -> Element<'a, M> {
    let arrow = if t.look.line_icons {
        widgets::glyph(t, if open { "▾" } else { "▸" }, t.folder())
    } else {
        widgets::colored(t, if open { "▾ " } else { "▸ " }, t.folder()).into()
    };
    // Beside a line icon the folder needs a gap of its own; `▾ ` has one.
    let gap = if t.look.line_icons { 4.0 } else { 0.0 };
    let line = row![
        space().width(indent(t, depth)),
        arrow,
        space().width(gap),
        folder_icon(t, open),
        space().width(Length::Fixed(t.cols(1) * 0.6)),
        // The trailing slash marks a folder even where colors are hard to tell apart.
        widgets::colored(t, format!("{}/", widgets::format::repo_path(label)), name)
            .wrapping(Wrapping::None),
        count.map(|count| widgets::dim(t, format!(" ({count})")).wrapping(Wrapping::None)),
    ]
    .align_y(iced::Alignment::Center);
    widgets::tip(t, widgets::list_row(t, line, focused, message), hint)
}

/// List view toggle for the narrow file panes: one `≡` glyph, lit for the
/// flat list, dim while folders are shown. `on(tree)` sets the mode.
pub fn mode_button<'a, M: Clone + 'a>(
    t: &'a Tokens,
    tree: bool,
    on: impl Fn(bool) -> M,
) -> Element<'a, M> {
    let hint = if tree {
        "flat list: off — click to list files without folders (T)"
    } else {
        "flat list: on — click to group files by folder (T)"
    };
    widgets::tip(
        t,
        iced::widget::button(widgets::glyph(
            t,
            MODE_GLYPH,
            match (tree, t.look.neutral_controls) {
                (true, _) => t.dim,
                (false, true) => t.fg,
                (false, false) => t.accent(),
            },
        ))
        .padding(iced::Padding::from([1.0, scale::S]))
        .style(style::mode_toggle(t, !tree))
        .on_press(on(!tree)),
        hint.into(),
    )
}

/// Glyph of [`mode_button`].
pub const MODE_GLYPH: &str = "≡";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_subtrees_skip_nested_rows_and_preserve_file_indices() {
        let paths = ["z.md", "src/nested/a.rs", "src/b.rs", "a/a.txt"];
        let tree = Tree::new(paths.into_iter().map(Path::new).enumerate());
        let rows: Vec<_> = tree
            .visible(|path| path != Path::new("src"))
            .map(|index| tree.row(index))
            .collect();
        assert!(matches!(
            rows.as_slice(),
            [
                Row::Folder {
                    depth: 0,
                    count: 1,
                    ..
                },
                Row::File { index: 3, depth: 1 },
                Row::Folder {
                    depth: 0,
                    count: 2,
                    ..
                },
                Row::File { index: 0, depth: 0 },
            ]
        ));
        assert_eq!(tree.visible(|_| true).count(), 7);
    }

    #[test]
    fn compacts_only_unbranched_folders_without_files() {
        let paths = [
            "a/b/c/hello.world",
            "a/b/c/sub/other.txt",
            "root/x/first",
            "root/y/second",
        ];
        let tree = Tree::new(paths.into_iter().map(Path::new).enumerate());
        assert!(
            matches!(tree.row(0), Row::Folder { path, label, depth: 0, count: 2, .. }
            if path == Path::new("a") && label == Path::new("a/b/c"))
        );
        assert!(
            matches!(tree.row(1), Row::Folder { path, label, depth: 1, .. }
            if path == Path::new("a/b/c/sub") && label == Path::new("sub"))
        );
        assert!(matches!(tree.row(3), Row::File { index: 0, depth: 1 }));
        assert!(
            matches!(tree.row(4), Row::Folder { label, depth: 0, .. } if label == Path::new("root"))
        );
        assert_eq!(
            tree.visible(|path| path != Path::new("a"))
                .collect::<Vec<_>>(),
            [0, 4, 5, 6, 7, 8]
        );
    }

    #[test]
    fn stops_are_files_and_folded_folders_and_fold_targets_the_enclosing_folder() {
        // Rows: 0 a/b/c/, 1 sub/, 2 other.txt, 3 hello.world, 4 z/, 5 last.txt
        let paths = ["a/b/c/hello.world", "a/b/c/sub/other.txt", "z/last.txt"];
        let tree = Tree::new(paths.into_iter().map(Path::new).enumerate());
        let open = |path: &Path| path != Path::new("z");
        let stops: Vec<_> = (0..6).filter(|&r| tree.is_stop(r, open)).collect();
        assert_eq!(stops, [2, 3, 4, 5]);
        assert_eq!(tree.file_row(1), Some(2));
        let fold = |row| tree.fold_target(row, open);
        assert_eq!(
            fold(2),
            Some((1, Path::new("a/b/c/sub"))),
            "file → its folder"
        );
        assert_eq!(
            fold(3),
            Some((0, Path::new("a"))),
            "skips the sibling folder"
        );
        assert_eq!(
            fold(1),
            Some((1, Path::new("a/b/c/sub"))),
            "open folder folds itself"
        );
        assert_eq!(fold(4), None, "folded top-level folder");
        assert_eq!(fold(5), Some((4, Path::new("z"))));
    }

    #[test]
    fn locate_lists_the_folders_above_a_file_and_expand_unfolds_them() {
        let paths = ["a/b/c/hello.world", "a/b/c/sub/other.txt", "z/last.txt"];
        let tree = Tree::new(paths.into_iter().map(Path::new).enumerate());
        let (row, folders) = tree.locate(1).expect("file 1");
        assert!(matches!(tree.row(row), Row::File { index: 1, .. }));
        assert_eq!(folders, [Path::new("a"), Path::new("a/b/c/sub")]);
        assert_eq!(tree.locate(2).expect("file 2").1, [Path::new("z")]);
        assert!(tree.locate(9).is_none());

        let mut open: Folders<()> = Folders::default();
        open.toggle((), PathBuf::from("a"));
        assert!(!open.open((), Path::new("a")));
        let before = open.revision;
        assert!(open.expand((), Path::new("a")));
        assert!(open.open((), Path::new("a")));
        assert_ne!(open.revision, before, "the visible rows are recomputed");
        assert!(!open.expand((), Path::new("a")), "already open");
    }
}
