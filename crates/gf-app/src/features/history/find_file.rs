//! The files of History's search: which commit's tree they come from, how a
//! picked one opens its history, and how its row is drawn. The state lives in
//! [`State`]; this is its glue to [`search`] and [`file_search`].

use std::sync::Arc;

use gf_core::model::Oid;
use iced::Element;
use iced::widget::responsive;

use super::{State, file_search, search};
use crate::repo_tab::Snapshot;
use crate::theme::Tokens;
use crate::widgets;

impl State {
    /// A branch or tag resolves to its tip as of the snapshot (no git call);
    /// the whole history uses the snapshot's `HEAD`.
    pub fn file_search_base(&self, snap: &Snapshot) -> Option<Oid> {
        if self.file_revision.is_some() {
            return None;
        }
        let Some(revision) = self.revision.as_deref() else {
            return snap.status.head.oid.clone();
        };
        snap.branches
            .iter()
            .find(|b| b.name.as_str() == revision)
            .map(|b| b.target.clone())
            .or_else(|| {
                snap.tags
                    .iter()
                    .find(|t| t.name.as_str() == revision)
                    .map(|t| t.target.clone())
            })
            .or_else(|| {
                self.data
                    .as_ref()?
                    .commits
                    .first()
                    .map(|commit| commit.id.clone())
            })
    }

    /// The path picked in the search, while its history is shown: the commit
    /// diff opens on this file first.
    pub fn searched_file(&self) -> Option<&std::path::Path> {
        self.file_history_origin.as_ref()?;
        self.file_revision.as_ref().map(|(path, _)| path.as_path())
    }

    pub fn start_search(&mut self) {
        self.search = Some(search::State::default());
    }

    pub fn restart_file_search(&mut self, oid: Option<Oid>) -> Option<file_search::Work> {
        let search = self.search.as_mut()?;
        search.pending(search::Section::Files);
        let query = search.query().to_owned();
        let work = self.file_search.open_with_query(oid, query);
        self.sync_file_section();
        work
    }

    /// Without a list of files there is nothing to wait for: tells the
    /// search why.
    fn sync_file_section(&mut self) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        if self.file_search.error().is_some() {
            search.failed(search::Section::Files);
        } else if self.file_search.current_oid().is_none() {
            search.files_found(0);
        }
    }

    pub fn close_search(&mut self) {
        self.search = None;
        self.search_scope = None;
        self.file_search.close();
        self.commit_search.clear();
    }

    pub fn reset_search_results(&mut self) {
        if let Some(search) = &mut self.search {
            search.reset_results();
        }
        self.file_search.close();
        self.commit_search.clear();
    }

    pub fn search_is_open(&self) -> bool {
        self.search.is_some()
    }

    pub fn file_search_query(&mut self, query: String) -> Option<file_search::FilterJob> {
        self.search.as_mut()?.query_changed(query.clone());
        let job = self.file_search.query_changed(query);
        self.sync_file_section();
        job
    }

    pub fn file_search_paths_loaded(
        &mut self,
        request: u64,
        oid: &Oid,
        result: Result<Arc<file_search::Index>, String>,
    ) -> Option<file_search::FilterJob> {
        let job = self.file_search.paths_loaded(request, oid, result);
        if self.file_search.error().is_some() {
            self.sync_file_section();
        }
        job
    }

    pub fn found_file(&self, row: usize) -> Option<(std::path::PathBuf, Oid)> {
        Some((
            self.file_search.path_for_hit(row)?.to_path_buf(),
            self.file_search.current_oid()?.clone(),
        ))
    }

    pub fn file_search_filter_finished(
        &mut self,
        request: u64,
        generation: u64,
        oid: &Oid,
        hits: Vec<file_search::Hit>,
    ) -> file_search::FilterCompletion {
        let completion = self
            .file_search
            .filter_finished(request, generation, oid, hits);
        if completion.accepted
            && let Some(search) = self.search.as_mut()
        {
            search.files_found(completion.result_count);
        }
        completion
    }

    pub fn search_state(&self) -> Option<&search::State> {
        self.search.as_ref()
    }

    #[cfg(test)]
    pub fn file_search_state(&self) -> &file_search::State {
        &self.file_search
    }

    /// Commits of the loaded revision (not the snapshot's).
    #[cfg(test)]
    pub fn loaded_commits(&self) -> Option<&crate::paged::Paged<gf_core::model::Commit>> {
        self.data.as_ref().map(|d| &d.commits)
    }

    pub fn search_state_mut(&mut self) -> Option<&mut search::State> {
        self.search.as_mut()
    }
}

impl file_search::State {
    pub(super) fn row_view<'a>(
        &'a self,
        t: &'a Tokens,
        index: usize,
        ready: bool,
    ) -> Element<'a, search::Message> {
        let label = self.label_for_hit(index).unwrap_or_default();
        let marks = self.marks_for_hit(index).unwrap_or_default();
        let base = if ready { t.fg } else { t.dim };
        responsive(move |size| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let columns = (size.width / t.cols(1)).floor() as usize;
            // A long path loses folders at the front: the file name (and
            // what matched in it) stays in view.
            let (shown, skipped) = truncate_front(label, columns);
            let marks: Vec<usize> = marks
                .iter()
                .filter(|_| ready)
                .filter_map(|&mark| mark.checked_sub(skipped))
                .filter(|&mark| skipped == 0 || mark > 0)
                .collect();
            let line = widgets::marked_name(t, &shown, &marks, base);
            if skipped == 0 {
                line.into()
            } else {
                widgets::tip(t, line, label.to_owned())
            }
        })
        .into()
    }
}

/// `s` cut to `max` columns by dropping characters at the front (shown as
/// `…`), and how many characters of `s` the `…` replaced beyond itself:
/// character `i` of the result is character `i + skipped` of `s`.
fn truncate_front(s: &str, max: usize) -> (std::borrow::Cow<'_, str>, usize) {
    use crate::widgets::virtual_list::{char_columns, columns};
    if columns(s) <= max {
        return (s.into(), 0);
    }
    let chars: Vec<char> = s.chars().collect();
    let mut used = 1; // the `…`
    let mut keep = chars.len();
    while keep > 0 && used + char_columns(chars[keep - 1]) <= max {
        used += char_columns(chars[keep - 1]);
        keep -= 1;
    }
    let mut out = String::from("…");
    out.extend(&chars[keep..]);
    (out.into(), keep - 1)
}

#[cfg(test)]
mod truncate_tests {
    use super::truncate_front;

    #[test]
    fn long_paths_keep_the_file_name_and_map_marks() {
        let (shown, skipped) = truncate_front("abcdef/name.rs", 8);
        assert_eq!(shown, "…name.rs");
        // `n` is char 1 of the result and char 7 of the path.
        assert_eq!(skipped + 1, 7);
        assert_eq!(truncate_front("short.rs", 8), ("short.rs".into(), 0));
    }
}
