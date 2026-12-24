//! Runs History's search and reveals the commits it finds in their original graph scope.

use std::time::Duration;

use gf_core::model::{Oid, RepoId};
use iced::Task;

use super::{App, Message, dialogs::Purpose, reveal::ASK_OVER};
use crate::features::dialog::{Dialog, Severity};
use crate::features::history::{
    commit_search::{self, Hit, Scope},
    search::{self, Row, Section},
};
use crate::repo_tab::RepoTab;

fn scope(tab: &RepoTab) -> Scope {
    Scope {
        revision: tab.history.revision().map(str::to_owned),
        all_branches: tab.history.revision().is_none() && tab.all_branches,
        own_line: tab.history.work().is_some(),
        refs_key: tab.snapshot.as_ref().map(|snap| snap.history_key),
    }
}

impl App {
    /// Keeps the search open across branch, tag and ref changes. It does not
    /// take the keyboard: the change can come from the refs panel, a shell
    /// or a fetch in the background.
    pub(super) fn sync_history_search(&mut self) -> Task<Message> {
        let Some(tab) = self
            .active_tab_mut()
            .filter(|tab| tab.history.search_is_open())
        else {
            return Task::none();
        };
        let current = scope(tab);
        if tab.history.search_scope.as_ref() == Some(&current) {
            return Task::none();
        }
        tab.history.search_scope = Some(current);
        self.restart_history_search()
    }

    /// The search is on screen again after another view was: it takes the
    /// keyboard, and its list, drawn anew at the top, goes back to where it
    /// was.
    pub(super) fn history_search_reshown(&mut self) -> Task<Message> {
        let focus = self.focus_shown_history_search();
        let scroll = self
            .active_tab()
            .filter(|_| self.history_search_shown())
            .and_then(|tab| tab.history.search_state())
            .map_or_else(Task::none, search::State::restore_scroll);
        Task::batch([scroll, focus])
    }

    /// The user turned to the search (a button of its panel took the
    /// keyboard from the field): its field has it again.
    pub(super) fn focus_shown_history_search(&mut self) -> Task<Message> {
        if !self.history_search_shown() {
            return Task::none();
        }
        self.focus_pane(crate::nav::Pane::History);
        self.restore_focus()
    }

    pub(super) fn restart_history_search(&mut self) -> Task<Message> {
        let Some(tab) = self
            .active_tab_mut()
            .filter(|tab| tab.history.search_is_open())
        else {
            return Task::none();
        };
        tab.history.reset_search_results();
        Task::batch([self.run_commit_search(), self.restart_file_search()])
    }

    /// Looks one section up again after it failed.
    pub(super) fn retry_history_search(&mut self, section: Section) -> Task<Message> {
        self.focus_pane(crate::nav::Pane::History);
        let retry = match section {
            Section::Commits => self.run_commit_search(),
            Section::Files => self.restart_file_search(),
        };
        Task::batch([retry, self.restore_focus()])
    }

    pub(super) fn query_history_search(&mut self, query: String) -> Task<Message> {
        if !self
            .active_tab()
            .is_some_and(|tab| tab.history.search_is_open())
        {
            return Task::none();
        }
        // The files first: they take the query for both.
        let files = self.query_file_search(query);
        Task::batch([files, self.run_commit_search()])
    }

    fn run_commit_search(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let Some(search) = tab.history.search_state_mut() else {
            return Task::none();
        };
        let term = search.query().trim().to_owned();
        if term.is_empty() {
            tab.history.commit_search.clear();
            return Task::none();
        }
        search.pending(Section::Commits);
        let repo = tab.repo.clone();
        let id = repo.id();
        let query = scope(tab).query();
        let state = &mut tab.history.commit_search;
        state.invalidate();
        let generation = state.generation;
        let cancel = gf_git::CancellationToken::new();
        state.cancel = Some(cancel.clone());
        Task::perform(
            async move {
                tokio::select! {
                    () = cancel.cancelled() => return Err("Search cancelled".into()),
                    () = tokio::time::sleep(Duration::from_millis(150)) => {}
                }
                let commits = repo
                    .search_commits(&query, &term, cancel)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(commit_search::prepare(commits, &term))
            },
            move |result| Message::CommitSearchFinished(id, generation, result),
        )
    }

    pub(super) fn commit_search_finished(
        &mut self,
        id: RepoId,
        generation: u64,
        result: Result<Vec<Hit>, String>,
    ) -> Task<Message> {
        let row_height = search::row_height(&self.tokens);
        let Some(tab) = self.current_commit_search(id, generation) else {
            return Task::none();
        };
        let state = &mut tab.history.commit_search;
        state.cancel = None;
        let excerpts = match result {
            Ok(mut hits) => {
                state.truncated = hits.len() > gf_git::COMMIT_SEARCH_LIMIT;
                hits.truncate(gf_git::COMMIT_SEARCH_LIMIT);
                state.set_hits(hits);
                Some(state.excerpts())
            }
            Err(error) => {
                state.error = Some(error);
                None
            }
        };
        let Some(search) = tab.history.search_state_mut() else {
            return Task::none();
        };
        match excerpts {
            Some(excerpts) => search.commits_found(excerpts),
            None => search.failed(Section::Commits),
        }
        search.scroll_to_results(row_height)
    }

    fn current_commit_search(&mut self, id: RepoId, generation: u64) -> Option<&mut RepoTab> {
        self.active_tab_mut().filter(|tab| {
            tab.repo.id() == id
                && tab.history.search_is_open()
                && tab.history.search_scope.as_ref() == Some(&scope(tab))
                && tab.history.commit_search.generation == generation
        })
    }

    /// Mouse and ⏎ both land here.
    pub(super) fn activate_history_search(&mut self, row: Row) -> Task<Message> {
        let row_height = search::row_height(&self.tokens);
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        if tab.history.commit_search.locating {
            return Task::none();
        }
        let Some(search) = tab.history.search_state_mut() else {
            return Task::none();
        };
        match search.activate(row) {
            Some(Row::Commit(index)) => self.activate_found_commit(index),
            Some(Row::File(index)) => self.activate_file_search(index),
            Some(Row::Notice(section)) => self.retry_history_search(section),
            Some(Row::More(_)) => {
                let scroll = search.scroll_to_selected(row_height);
                self.focus_pane(crate::nav::Pane::History);
                Task::batch([scroll, self.restore_focus()])
            }
            Some(Row::Header(_) | Row::Excerpt(_)) | None => Task::none(),
        }
    }

    fn activate_found_commit(&mut self, index: usize) -> Task<Message> {
        let tokens = self.tokens.clone();
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let Some(hit) = tab.history.commit_search.hits.get(index) else {
            return Task::none();
        };
        let oid = hit.id.clone();
        // The snapshot can still show the previous graph during a range switch.
        if let Some(snap) = tab.snapshot.clone()
            && (tab.history.revision().is_some() || snap.history_all_branches == tab.all_branches)
            && let Some(scroll) = tab.history.reveal(&oid, &snap, &tokens)
        {
            let scroll = if scroll.units() == 0 {
                tab.history.restore_graph_scroll()
            } else {
                scroll
            };
            return self.finish_commit_search(oid, scroll);
        }
        let repo = tab.repo.clone();
        let id = repo.id();
        let query = scope(tab).query();
        let state = &mut tab.history.commit_search;
        state.locating = true;
        let generation = state.generation;
        let cancel = gf_git::CancellationToken::new();
        state.cancel = Some(cancel.clone());
        Task::perform(
            {
                let oid = oid.clone();
                async move {
                    repo.log_position_cancellable(&query, &oid, cancel)
                        .await
                        .map_err(|e| e.to_string())
                }
            },
            move |result| Message::CommitSearchLocated(id, generation, oid.clone(), result),
        )
    }

    pub(super) fn commit_search_located(
        &mut self,
        id: RepoId,
        generation: u64,
        oid: Oid,
        result: Result<Option<usize>, String>,
    ) -> Task<Message> {
        let Some(tab) = self.current_commit_search(id, generation) else {
            return Task::none();
        };
        tab.history.commit_search.locating = false;
        tab.history.commit_search.cancel = None;
        let rows = match result {
            Ok(Some(row)) => row + 1,
            other => {
                tab.history.commit_search.error =
                    Some(other.err().unwrap_or_else(|| {
                        format!("{} is no longer in this history", oid.short())
                    }));
                if let Some(search) = tab.history.search_state_mut() {
                    search.failed(Section::Commits);
                }
                return Task::none();
            }
        };
        if rows > ASK_OVER {
            return self.open_dialog(
                Dialog::confirm(
                    "Load history",
                    vec![
                        format!("{} is commit #{} in this history.", oid.short(), rows),
                        "Load the history down to it? It may take a moment.".into(),
                    ],
                    "Load",
                    Purpose::RevealSearchCommit {
                        id,
                        generation,
                        oid,
                        rows,
                    },
                )
                .severity(Severity::Normal),
            );
        }
        self.load_search_commit(id, generation, oid, rows)
    }

    pub(super) fn load_search_commit(
        &mut self,
        id: RepoId,
        generation: u64,
        oid: Oid,
        rows: usize,
    ) -> Task<Message> {
        let Some(tab) = self.current_commit_search(id, generation) else {
            return Task::none();
        };
        tab.history.close_search();
        tab.history.reveal_search_after_load(oid.clone(), rows);
        let scroll = tab.history.restore_graph_scroll();
        self.focus_pane(crate::nav::Pane::History);
        Task::batch([
            scroll,
            self.on_history(crate::features::history::Output::LoadMore),
            self.show_history_commit(oid),
        ])
    }

    fn finish_commit_search(
        &mut self,
        oid: Oid,
        scroll: Task<crate::features::history::Message>,
    ) -> Task<Message> {
        if let Some(tab) = self.active_tab_mut() {
            tab.history.close_search();
        }
        self.focus_pane(crate::nav::Pane::History);
        Task::batch([scroll.map(Message::History), self.show_history_commit(oid)])
    }
}
