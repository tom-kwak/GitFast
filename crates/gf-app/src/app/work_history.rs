//! A branch's work history: only the commits a local branch made after it
//! left its base, in History, and the files they changed, combined, in the
//! commit changes view. Asked for from a branch's or a worktree's menu.

use iced::Task;

use super::ops::load_history;
use super::{App, Message, RepoId};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::{DiffSource, Role};
use crate::features::history::Work;

impl App {
    /// Finds where `branch` left its base; [`Self::work_loaded`] shows it.
    pub(super) fn show_work_history(&mut self, branch: String) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.clone();
        let id = repo.id();
        Task::perform(
            {
                let branch = branch.clone();
                async move { repo.branch_work(&branch).await.map_err(|e| e.to_string()) }
            },
            move |result| Message::WorkLoaded(id, branch.clone(), result),
        )
    }

    pub(super) fn work_loaded(
        &mut self,
        id: RepoId,
        branch: String,
        result: Result<Option<gf_git::BranchWork>, String>,
    ) -> Task<Message> {
        let found = match result {
            Ok(Some(found)) if found.commits > 0 => found,
            Ok(Some(found)) => {
                self.flash(
                    NoteKind::Info,
                    format!("{branch} has no commits since it left {}", found.base),
                );
                return Task::none();
            }
            Ok(None) => {
                self.flash(
                    NoteKind::Info,
                    format!("{branch} has no base to tell its own work from"),
                );
                return Task::none();
            }
            Err(e) => {
                self.log.note(
                    NoteKind::Error,
                    format!("work history of {branch}"),
                    vec![e],
                );
                return Task::none();
            }
        };
        // Another tab came to the front meanwhile: not where it was asked.
        let Some(tab) = self.active_tab_mut().filter(|t| t.repo.id() == id) else {
            return Task::none();
        };
        let work = Work {
            branch,
            base: found.base,
            base_guessed: found.base_guessed,
            fork: found.fork,
            tip: found.tip,
            commits: found.commits,
        };
        tab.show_code_view(Role::Commit);
        let revision = tab.history.set_work(work.clone());
        let load = load_history(tab, revision);
        self.expand_history();
        Task::batch([load, self.show_work_files(&work)])
    }

    /// Everything `work` changed, its commits combined.
    pub(super) fn show_work_files(&mut self, work: &Work) -> Task<Message> {
        self.show_diff(DiffSource::Range {
            from: work.fork.to_string(),
            to: work.tip.clone(),
            count: usize::try_from(work.commits).unwrap_or(usize::MAX),
            contiguous: true,
        })
    }
}
