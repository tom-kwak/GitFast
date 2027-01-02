//! One path per row in the working tree list or directory tree.

use std::collections::BTreeMap;

use iced::widget::row;

use super::*;
use crate::widgets::virtual_list::virtual_list;

/// Space between the staging control and the adjacent status or file name.
pub(super) const ROW_GAP: f32 = 6.0;

/// The stage checkbox, or the one-glyph resolve button of a conflict,
/// aligned across groups.
pub(super) fn action_width(t: &Tokens) -> f32 {
    t.font_size.max(t.glyph_width() + 10.0)
}

pub(super) fn groups(entry: &StatusEntry) -> [Option<Group>; 2] {
    match entry {
        StatusEntry::Conflicted { .. } => [Some(Group::Conflicts), None],
        StatusEntry::Untracked { .. } => [Some(Group::Untracked), None],
        StatusEntry::Ignored { .. } => [None, None],
        StatusEntry::Changed { .. } => [
            entry.is_staged().then_some(Group::Staged),
            entry.has_unstaged_changes().then_some(Group::Unstaged),
        ],
    }
}

pub(super) fn file_group(entry: &StatusEntry) -> Group {
    match entry {
        StatusEntry::Conflicted { .. } => Group::Conflicts,
        StatusEntry::Untracked { .. } => Group::Untracked,
        _ if entry.has_unstaged_changes() => Group::Unstaged,
        _ => Group::Staged,
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct File {
    pub(super) entry: usize,
    pub(super) staged: bool,
    pub(super) unstaged: bool,
}

#[derive(Debug, Default)]
pub struct FileLists {
    files: Vec<File>,
    tree: file_tree::Tree,
    can_stage: bool,
    staged_count: usize,
    has_conflicts: bool,
    /// The code of each folder with changed files somewhere under it.
    folders: HashMap<PathBuf, char>,
}

impl FileLists {
    /// Every listed file, folded or not.
    pub fn paths(&self, entries: &[StatusEntry]) -> BTreeSet<PathBuf> {
        self.files
            .iter()
            .map(|f| entries[f.entry].path().clone())
            .collect()
    }

    /// Index files by path so staging does not move a row. A path may have
    /// separate entries when it was deleted in the index and recreated.
    pub fn new(entries: &[StatusEntry]) -> Self {
        let mut files = BTreeMap::new();
        let mut has_conflicts = false;
        for (i, entry) in entries.iter().enumerate() {
            if matches!(entry, StatusEntry::Ignored { .. }) {
                continue;
            }
            has_conflicts |= matches!(entry, StatusEntry::Conflicted { .. });
            let file = files.entry(entry.path().as_path()).or_insert(File {
                entry: i,
                staged: false,
                unstaged: false,
            });
            if entry.has_unstaged_changes() {
                file.entry = i;
            }
            file.staged |= entry.is_staged();
            file.unstaged |= entry.has_unstaged_changes();
        }
        let tree = file_tree::Tree::new(files.keys().copied().enumerate());
        let can_stage = files.values().any(|file| file.unstaged);
        let staged_count = files.values().filter(|file| file.staged).count();
        let mut lists = Self {
            files: files.into_values().collect(),
            tree,
            can_stage,
            staged_count,
            has_conflicts,
            folders: HashMap::new(),
        };
        lists.folders = lists.folder_codes(entries);
        lists
    }

    fn folder_codes(&self, entries: &[StatusEntry]) -> HashMap<PathBuf, char> {
        let mut folders: HashMap<PathBuf, char> = HashMap::new();
        for file in &self.files {
            let entry = &entries[file.entry];
            let one = match entry_code(entry) {
                // It is not in the folder any more.
                None | Some('D') => continue,
                Some('U') => 'U',
                Some('A' | '?') => '?',
                Some(_) => 'M',
            };
            let around = entry.path().ancestors().skip(1);
            for folder in around.filter(|folder| !folder.as_os_str().is_empty()) {
                if let Some(code) = folders.get_mut(folder) {
                    *code = match (*code, one) {
                        ('U', _) | (_, 'U') => 'U',
                        ('?', '?') => '?',
                        _ => 'M',
                    };
                } else {
                    folders.insert(folder.to_path_buf(), one);
                }
            }
        }
        folders
    }

    /// Count each changed path once, including partially staged files.
    pub fn changed_count(&self) -> usize {
        self.files.len()
    }

    pub fn staged_count(&self) -> usize {
        self.staged_count
    }

    pub(super) fn find(&self, entries: &[StatusEntry], path: &Path) -> Option<File> {
        let i = self
            .files
            .binary_search_by(|file| entries[file.entry].path().as_path().cmp(path))
            .ok()?;
        Some(self.files[i])
    }

    /// The change code of `path` (`M`, `A`, `?`, ...) for a list with one
    /// mark a file; `None`: it is as in HEAD. A new file stays new when it
    /// was edited after it was staged.
    pub fn code_at(&self, entries: &[StatusEntry], path: &Path) -> Option<char> {
        entry_code(&entries[self.find(entries, path)?.entry])
    }

    /// The same for a folder, from the files under it: `U` with a conflict,
    /// `?` when all that changed is new, else `M`. Deleted files do not
    /// count: nothing in the folder would show why it is marked.
    pub fn folder_code(&self, folder: &Path) -> Option<char> {
        self.folders.get(folder).copied()
    }
}

fn entry_code(entry: &StatusEntry) -> Option<char> {
    Some(match entry {
        StatusEntry::Conflicted { .. } => 'U',
        StatusEntry::Untracked { .. } => '?',
        StatusEntry::Ignored { .. } => return None,
        StatusEntry::Changed {
            index, worktree, ..
        } => match (index, worktree) {
            // Staged as new, then deleted from the disk.
            (_, ChangeKind::Deleted) => 'D',
            (ChangeKind::Added, _) | (_, ChangeKind::Unmodified) => code(*index),
            _ => code(*worktree),
        },
    })
}

/// Marked files sorted by what each action would do to them.
#[derive(Debug, Default)]
pub(super) struct Marked {
    pub(super) stage: Vec<PathBuf>,
    pub(super) unstage: Vec<PathBuf>,
    pub(super) stash: Vec<PathBuf>,
    /// Changed files `discard` puts back to HEAD, staged changes too.
    pub(super) files: Vec<PathBuf>,
    /// New files `discard` deletes.
    pub(super) untracked: Vec<PathBuf>,
}

impl Marked {
    pub(super) fn can_discard(&self) -> bool {
        !self.files.is_empty() || !self.untracked.is_empty()
    }

    fn discard(self) -> Output {
        Output::Discard {
            files: self.files,
            untracked: self.untracked,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Row {
    File(usize, Option<usize>),
    Folder(usize),
}

impl State {
    fn visible(&self, snap: &Snapshot, tree: bool) -> Rc<[Row]> {
        let lists = &snap.change_files;
        let key = (memo::Same(lists.clone()), tree, self.folders.revision);
        self.visible.get(key, || {
            if tree {
                lists
                    .tree
                    .visible(|path| self.folders.open((), path))
                    .map(|i| match lists.tree.row(i) {
                        file_tree::Row::Folder { .. } => Row::Folder(i),
                        file_tree::Row::File { index, depth } => Row::File(*index, Some(*depth)),
                    })
                    .collect()
            } else {
                (0..lists.files.len()).map(|i| Row::File(i, None)).collect()
            }
        })
    }

    /// ↑/↓ stop at files and folded folders only; Enter on a folder toggles
    /// it and `-` folds the folder around the current row.
    pub fn nav(&self, n: Nav, snap: &Snapshot, t: &Tokens, tree: bool) -> Option<Moved<Message>> {
        if n.key == Key::Char('t') {
            return Some(Moved::message(Message::SetTree(!tree)));
        }
        let lists = &snap.change_files;
        let entries = &snap.status.entries;
        let visible = self.visible(snap, tree);
        let focused = self.folders.focused.as_ref().filter(|_| tree);
        let current = visible.iter().position(|&row| match row {
            Row::Folder(index) => matches!(lists.tree.row(index),
                file_tree::Row::Folder { path, .. } if focused.is_some_and(|(_, p)| p == path)),
            Row::File(index, _) => {
                focused.is_none() && self.is_selected_path(entries[lists.files[index].entry].path())
            }
        });
        let selected = current.map(|i| visible[i]);
        if let Some(Row::Folder(index)) = selected {
            if n.key == Key::Enter
                && let file_tree::Row::Folder { path, .. } = lists.tree.row(index)
            {
                return Some(Moved::message(Message::ToggleFolder(path.clone())));
            }
            if matches!(n.key, Key::Space | Key::Char('.' | 'd')) {
                return Some(Moved::stay());
            }
        }
        if !self.marks.is_empty() && matches!(n.key, Key::Space | Key::Char('.' | 'd')) {
            let marked = self.marked(snap);
            let message = match n.key {
                Key::Char('.') => Some(Message::OpenActions),
                Key::Space if !marked.stage.is_empty() => {
                    Some(Message::Act(Output::Stage(marked.stage)))
                }
                Key::Space if !marked.unstage.is_empty() => {
                    Some(Message::Act(Output::Unstage(marked.unstage)))
                }
                Key::Char('d') if marked.can_discard() => Some(Message::Act(marked.discard())),
                _ => None,
            };
            return Some(message.map_or_else(Moved::stay, Moved::message));
        }
        if let Some(Row::File(index, _)) = selected {
            let file = lists.files[index];
            let entry = &entries[file.entry];
            let path = entry.path();
            let group = file_group(entry);
            let action = match n.key {
                Key::Space if group == Group::Conflicts => return Some(Moved::stay()),
                Key::Space => Some(self.stage_message(path, file)),
                Key::Char('.') => Some(Message::OpenActions),
                Key::Char('d') => match group {
                    Group::Unstaged | Group::Untracked | Group::Staged => {
                        Some(Message::Discard(path.clone(), group))
                    }
                    Group::Conflicts => return Some(Moved::stay()),
                },
                _ => None,
            };
            if let Some(action) = action {
                return Some(Moved::message(action));
            }
        }
        let h = row_height(t);
        let open = |path: &Path| self.folders.open((), path);
        if tree && n.key == Key::Char('-') {
            let row = selected.and_then(|row| match row {
                Row::Folder(index) => Some(index),
                Row::File(index, _) => lists.tree.file_row(index),
            });
            let moved = row
                .and_then(|row| lists.tree.fold_target(row, open))
                .and_then(|(target, path)| {
                    let at = visible
                        .iter()
                        .position(|&row| matches!(row, Row::Folder(i) if i == target))?;
                    Some(
                        Moved::message(Message::ToggleFolder(path.to_path_buf()))
                            .with_task(nav::reveal(LIST_ID, self.scroll, at, h)),
                    )
                });
            return Some(moved.unwrap_or_else(Moved::stay));
        }
        // ⇧ extends the marked range, so it lands on files only.
        let stop = |i: usize| match visible[i] {
            Row::Folder(index) => !n.shift && lists.tree.is_stop(index, open),
            Row::File(..) => true,
        };
        let row = nav::step_to(
            current,
            visible.len(),
            n.key,
            nav::page(self.scroll, h),
            stop,
        )?;
        if current == Some(row) {
            return Some(Moved::stay());
        }
        let message = match visible[row] {
            Row::File(index, _) => {
                let entry = &entries[lists.files[index].entry];
                let (path, group) = (entry.path().clone(), file_group(entry));
                if n.shift {
                    Message::SelectRange(path, group)
                } else {
                    Message::Select(path, group)
                }
            }
            Row::Folder(index) => {
                let file_tree::Row::Folder { path, .. } = lists.tree.row(index) else {
                    return None;
                };
                Message::FocusFolder(path.clone())
            }
        };
        Some(Moved::message(message).with_task(nav::reveal(LIST_ID, self.scroll, row, h)))
    }

    /// What each action would touch among the marked files. Conflicts are
    /// left out: they are resolved one by one.
    pub(super) fn marked(&self, snap: &Snapshot) -> Marked {
        let lists = &snap.change_files;
        let entries = &snap.status.entries;
        let mut marked = Marked::default();
        for path in &self.marks {
            let Some(file) = lists.find(entries, path) else {
                continue;
            };
            match &entries[file.entry] {
                StatusEntry::Conflicted { .. } | StatusEntry::Ignored { .. } => {}
                StatusEntry::Untracked { .. } => {
                    marked.stage.push(path.clone());
                    marked.untracked.push(path.clone());
                }
                StatusEntry::Changed { .. } => {
                    if file.unstaged {
                        marked.stage.push(path.clone());
                    }
                    if file.staged {
                        marked.unstage.push(path.clone());
                    }
                    marked.stash.push(path.clone());
                    marked.files.push(path.clone());
                }
            }
        }
        marked
    }

    /// The first file on screen that shows a diff.
    pub(super) fn first_file(&self, snap: &Snapshot, tree: bool) -> Option<(PathBuf, Group)> {
        let lists = &snap.change_files;
        self.visible(snap, tree).iter().find_map(|row| match *row {
            Row::File(index, _) => {
                let entry = &snap.status.entries[lists.files[index].entry];
                let group = file_group(entry);
                (group != Group::Conflicts).then(|| (entry.path().clone(), group))
            }
            Row::Folder(_) => None,
        })
    }

    /// Files listed from the anchor (or the selection) to `target`, in the
    /// order shown.
    pub(super) fn range(
        &self,
        snap: &Snapshot,
        tree: bool,
        target: &Path,
    ) -> std::collections::BTreeSet<PathBuf> {
        let lists = &snap.change_files;
        let entries = &snap.status.entries;
        let shown: Vec<&PathBuf> = self
            .visible(snap, tree)
            .iter()
            .filter_map(|row| match *row {
                Row::File(index, _) => Some(entries[lists.files[index].entry].path()),
                Row::Folder(_) => None,
            })
            .collect();
        let anchor = self
            .mark_anchor
            .as_deref()
            .or(self.selected.as_ref().map(|(p, _)| p.as_path()))
            .unwrap_or(target);
        let at = |p: &Path| shown.iter().position(|s| s.as_path() == p);
        let Some(end) = at(target) else {
            return std::iter::once(target.to_path_buf()).collect();
        };
        let start = at(anchor).unwrap_or(end);
        shown[start.min(end)..=start.max(end)]
            .iter()
            .map(|p| (*p).clone())
            .collect()
    }

    /// Actions on every marked file at once.
    pub(super) fn marked_menu(&self, snap: &Snapshot) -> Menu<Message> {
        let marked = self.marked(snap);
        let act = |o: Output| Message::Act(o);
        let mut entries = Vec::new();
        if !marked.stage.is_empty() {
            entries.push(Entry::item(
                's',
                format!("stage ({})", marked.stage.len()),
                "git add -- <files>",
                act(Output::Stage(marked.stage.clone())),
            ));
        }
        if !marked.unstage.is_empty() {
            entries.push(Entry::item(
                'u',
                format!("unstage ({})", marked.unstage.len()),
                "git restore --staged -- <files>",
                act(Output::Unstage(marked.unstage.clone())),
            ));
        }
        if !marked.stash.is_empty() {
            entries.push(Entry::item(
                'z',
                format!("stash these files ({})", marked.stash.len()),
                "git stash push -- <files>",
                act(Output::StashFiles(marked.stash.clone())),
            ));
        }
        if !entries.is_empty() {
            entries.push(Entry::Separator);
        }
        entries.push(
            Entry::item(
                'c',
                "clear selection",
                "unmark the selected files",
                Message::ClearMarks,
            )
            .shortcut("Esc"),
        );
        // Destructive actions go last, on their own.
        if marked.can_discard() {
            let n = marked.files.len() + marked.untracked.len();
            entries.push(Entry::Separator);
            entries.push(Entry::delete(
                'd',
                format!("discard changes… ({n})"),
                "restore changed files, delete new ones",
                act(marked.discard()),
            ));
        }
        Menu {
            title: format!("{} files selected", self.marks.len()),
            entries,
        }
    }

    pub(super) fn files_view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let mode = file_tree::mode_button(t, cx.file_tree, Message::SetTree);
        let Some(snap) = cx.snapshot else {
            return widgets::panel_with_action(
                t,
                "CHANGES".into(),
                mode,
                widgets::empty_hint(t, "loading…"),
            );
        };
        let lists = &snap.change_files;
        let total = lists.changed_count();
        let visible = self.visible(snap, cx.file_tree);
        if total == 0 {
            return widgets::panel_with_action(
                t,
                "CHANGES".into(),
                mode,
                widgets::empty_hint(t, "✓ clean — edit files and they appear here"),
            );
        }
        let key = memo::identity(&snap.status, snap.status.entries.len());
        let width = self.widest.get((key, cx.file_tree), || {
            let entry = |e: &StatusEntry, name: &Path| {
                let extra = match e {
                    StatusEntry::Changed {
                        orig_path: Some(o), ..
                    } => TextWidth::of(&o.display().to_string()) + TextWidth::cols(3),
                    StatusEntry::Conflicted { .. } => TextWidth::cols(16),
                    _ => TextWidth::default(),
                };
                let counts = [Group::Staged, Group::Unstaged, Group::Untracked]
                    .into_iter()
                    .map(|group| entry_counts(&snap.lines, e.path(), group))
                    .map(|counts| widgets::file_entry_width(name, counts))
                    .fold(TextWidth::default(), TextWidth::max);
                counts + extra
            };
            let entries = &snap.status.entries;
            if cx.file_tree {
                lists.tree.text_width(|i| {
                    let e = &entries[lists.files[i].entry];
                    entry(e, Path::new(&widgets::file_name_label(e.path())))
                })
            } else {
                entries
                    .iter()
                    .map(|e| entry(e, e.path()))
                    .fold(TextWidth::default(), TextWidth::max)
            }
        });
        let list = virtual_list(
            LIST_ID,
            visible.len(),
            row_height(t),
            88.0 + t.text_width(width),
            self.scroll,
            move |i| match visible[i] {
                Row::File(index, depth) => {
                    let file = lists.files[index];
                    self.entry_row(
                        t,
                        &snap.status.entries[file.entry],
                        file,
                        snap,
                        depth,
                        cx.staging,
                    )
                }
                Row::Folder(index) => {
                    let file_tree::Row::Folder {
                        path,
                        label,
                        depth,
                        count,
                        ..
                    } = lists.tree.row(index)
                    else {
                        return widgets::empty_hint(t, "");
                    };
                    row![
                        space().width(t.font_size + action_width(t) + 2.0 * ROW_GAP),
                        file_tree::folder(
                            t,
                            label,
                            None,
                            *depth,
                            *count,
                            self.folders.open((), path),
                            self.folders
                                .focused
                                .as_ref()
                                .is_some_and(|(_, p)| p == path),
                            Message::ToggleFolder(path.clone()),
                        ),
                    ]
                    .into()
                }
            },
            Message::Scrolled,
        );
        let busy = cx.staging || !self.pending_stage.is_empty();
        let actions = row![
            widgets::icon_button_maybe(
                t,
                "+",
                t.added(),
                "stage all changes",
                (lists.can_stage && !busy).then_some(Message::StageAll)
            ),
            widgets::icon_button_maybe(
                t,
                "−",
                // Not red: unstaging deletes nothing.
                t.fg,
                "unstage all changes",
                (lists.staged_count > 0 && !busy).then_some(Message::UnstageAll)
            ),
            mode,
        ]
        .align_y(iced::Alignment::Center);
        let hint = (lists.staged_count == 0 && !lists.has_conflicts && !busy)
            .then(|| dim(t, "Check files to commit"));
        // Below the list, so showing or hiding it never moves a row the
        // pointer is aiming at.
        let content = iced::widget::Column::new()
            .push(list)
            .extend(hint.map(Element::from))
            .height(Length::Fill);
        widgets::panel_with_header(
            t,
            widgets::counted_title(t, "CHANGES", total),
            actions,
            content,
        )
    }
}
