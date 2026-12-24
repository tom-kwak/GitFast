//! A panel owns the order of its reads. Highlights belong to the exact
//! displayed diff, including while its replacement is still loading.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gf_git::{DiffOptions, Repository};
use iced::Task;

use super::{DiffSource, FileSpans, LoadedDiff, Notes, Pos, ScrollPos, State, highlight_file};
use crate::nav;

#[derive(Debug, Clone)]
pub enum Completion {
    Loaded(u64, Result<Arc<LoadedDiff>, String>),
    Highlighted(Arc<LoadedDiff>, usize, Arc<FileSpans>),
}

impl State {
    pub fn request(&mut self, repo: Repository, source: DiffSource) -> Task<Completion> {
        let generation = self.show(source.clone());
        Task::perform(load(repo, source, self.ignore_whitespace), move |result| {
            Completion::Loaded(generation, result)
        })
    }

    pub fn highlight_file(&self, file: usize) -> Task<Completion> {
        let diff = self.diff.clone();
        let input = diff.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || Arc::new(highlight_file(&input.files[file])))
                    .await
                    .unwrap_or_default()
            },
            move |spans| Completion::Highlighted(diff.clone(), file, spans),
        )
    }

    pub fn finish(&mut self, completion: Completion) -> Task<Completion> {
        match completion {
            Completion::Loaded(generation, result) => return self.loaded(generation, result),
            Completion::Highlighted(diff, file, spans) if Arc::ptr_eq(&self.diff, &diff) => {
                self.spans.insert(file, spans);
            }
            Completion::Highlighted(..) => {}
        }
        Task::none()
    }

    /// Shows the file whose old or new path is exactly `path`: now when the
    /// diff is already here (no git call), else once the loading one
    /// arrives. No such file keeps the default.
    pub fn prefer_file(&mut self, path: PathBuf) -> Task<Completion> {
        if self.loading {
            self.preferred = Some(path);
            return Task::none();
        }
        self.preferred = None;
        match self.file_at(&path) {
            Some(file) => self.pick_file(file),
            None => Task::none(),
        }
    }

    fn file_at(&self, path: &Path) -> Option<usize> {
        self.diff.files.iter().position(|f| {
            f.new_path.as_deref() == Some(path) || f.old_path.as_deref() == Some(path)
        })
    }

    fn pick_file(&mut self, file: usize) -> Task<Completion> {
        self.pick_file_then(file, Task::none())
    }

    /// Shows `file`, then scrolls with `next`: what that measures must not
    /// be where the file before was left.
    pub(super) fn pick_file_then(
        &mut self,
        file: usize,
        next: Task<Completion>,
    ) -> Task<Completion> {
        self.reveal_pending = true;
        if file == self.file {
            return next;
        }
        self.file = file;
        self.clear_selection();
        self.folders.focused = None;
        let highlight = if self.spans.contains_key(&file) {
            Task::none()
        } else {
            self.highlight_file(file)
        };
        self.scroll_to_top().chain(Task::batch([highlight, next]))
    }

    /// Another file is shown from its first line. The list keeps its own
    /// offset, so it is told too: rows built for the top would be out of
    /// view where a long file was left.
    pub(super) fn scroll_to_top<M: Send + 'static>(&mut self) -> Task<M> {
        self.scroll = ScrollPos::default();
        nav::scroll_y(self.role.list_id(), 0.0)
    }

    /// Starts showing `source`; the app loads it and calls [`Self::loaded`].
    pub(super) fn show(&mut self, source: DiffSource) -> u64 {
        self.preferred = None;
        if self.source.as_ref() != Some(&source) {
            self.clear_selection();
            self.diff = Arc::default();
            self.notes = Notes::default();
            self.spans.clear();
            self.shown_large.clear();
            self.file = 0;
            self.scroll = ScrollPos::default();
            self.files_scroll = ScrollPos::default();
            self.folders.focused = None;
        }
        self.source = Some(source);
        self.loading = true;
        self.error = None;
        self.generation += 1;
        self.generation
    }

    pub fn close(&mut self) {
        let mut folders = std::mem::take(&mut self.folders);
        folders.focused = None;
        *self = Self {
            generation: self.generation,
            ignore_whitespace: self.ignore_whitespace,
            folders,
            ..Self::new(self.role)
        };
    }

    pub(super) fn loaded(
        &mut self,
        generation: u64,
        result: Result<Arc<LoadedDiff>, String>,
    ) -> Task<Completion> {
        if self.source.is_none() || generation != self.generation {
            return Task::none(); // the user moved on
        }
        self.loading = false;
        match result {
            Ok(diff) => {
                // Keep the selection while its lines are still there (the
                // file was saved again, say).
                let exists = |((f, h, l), _): Pos| {
                    diff.files
                        .get(f)
                        .and_then(|f| f.hunks.get(h))
                        .is_some_and(|h| l < h.lines.len())
                };
                self.ranges.retain(|r| exists(r.anchor) && exists(r.head));
                self.caret = self.caret.filter(|p| exists(*p));
                self.dragging = false;
                self.drag_unit = None;
                self.last_click = None;
                if self.file >= diff.files.len() {
                    self.file = 0;
                }
                self.spans.clear();
                if let Some(s) = &diff.first_spans {
                    self.spans.insert(0, s.clone());
                }
                self.diff = diff;
                self.error = None;
                if let Some(file) = self.preferred.take().and_then(|p| self.file_at(&p)) {
                    return self.pick_file(file);
                }
                if self.file != 0 {
                    return self.highlight_file(self.file);
                }
            }
            Err(e) => {
                self.preferred = None;
                self.error = Some(e);
            }
        }
        Task::none()
    }
}

/// Loads the diff for `source` and highlights its first file off the UI thread.
async fn load(
    repo: Repository,
    source: DiffSource,
    ignore_whitespace: bool,
) -> Result<Arc<LoadedDiff>, String> {
    let (target, paths) = source.target();
    let opts = DiffOptions {
        ignore_whitespace,
        paths,
        ..DiffOptions::default()
    };
    let files = repo.diff(&target, &opts).await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || Arc::new(LoadedDiff::new(files, true)))
        .await
        .map_err(|e| e.to_string())
}
