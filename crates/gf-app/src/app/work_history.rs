//! A branch's work history: only the commits a branch made on its own line
//! (first parents, merges left out) before it meets its base's, in History.
//! Asked for from a branch's or a worktree's menu.

use iced::Task;

use super::ops::load_history;
use super::{App, Message, RepoId};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::Role;
use crate::features::history::Work;
use crate::repo_tab::RepoTab;

/// Who asked for a branch's work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The menu, while History showed this revision, as the tab's
    /// `request`th work request: the answer counts only if nothing else was
    /// picked or asked for meanwhile, whichever answer arrives first.
    First { shown: Option<String>, request: u64 },
    /// A refresh, the work being shown: it counts while it still is.
    Again,
}

/// Finds the work of the branch `full` (full ref name) for `asked`.
pub(super) fn find_work(tab: &RepoTab, full: String, asked: Asked) -> Task<Message> {
    let repo = tab.repo.clone();
    let id = repo.id();
    Task::perform(
        {
            let full = full.clone();
            async move { repo.branch_work(&full).await.map_err(|e| e.to_string()) }
        },
        move |result| Message::WorkLoaded(id, full.clone(), asked.clone(), result),
    )
}

/// The branches' tips the work shown was found with: it is found again only
/// once they move (see `App::on_loaded`). Any branch counts, as a guessed
/// base may be any usual one, local or remote.
pub(super) fn branch_tips(tab: &RepoTab) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    if let Some(snap) = &tab.snapshot {
        for branch in snap.branches.iter() {
            branch.name.as_str().hash(&mut hasher);
            branch.target.as_str().hash(&mut hasher);
        }
    }
    hasher.finish()
}

impl App {
    /// Shows the work of the branch `full` once it is found
    /// ([`Self::work_loaded`]).
    pub(super) fn show_work_history(&mut self, full: String) -> Task<Message> {
        self.active_tab_mut().map_or_else(Task::none, |tab| {
            tab.work_request += 1;
            tab.work_tips = Some(branch_tips(tab));
            let request = tab.work_request;
            let shown = tab.history.revision().map(str::to_owned);
            find_work(tab, full, Asked::First { shown, request })
        })
    }

    pub(super) fn work_loaded(
        &mut self,
        id: RepoId,
        full: String,
        asked: Asked,
        result: Result<Option<gf_git::BranchWork>, String>,
    ) -> Task<Message> {
        let short = full
            .strip_prefix("refs/heads/")
            .or_else(|| full.strip_prefix("refs/remotes/"))
            .unwrap_or(&full)
            .to_owned();
        let again = asked == Asked::Again;
        let tab = match &asked {
            // Another tab came to the front, or another revision was picked
            // meanwhile: what the user turned to stays.
            Asked::First { shown, request } => self.active_tab_mut().filter(|t| {
                t.repo.id() == id
                    && t.work_request == *request
                    && t.history.revision() == shown.as_deref()
            }),
            Asked::Again => self
                .tab_mut(id)
                .filter(|t| t.history.work().map(|w| w.branch.as_str()) == Some(full.as_str())),
        };
        let Some(tab) = tab else {
            return Task::none();
        };
        let found = match result {
            Ok(Some(found)) => found,
            Ok(None) => {
                let note = if again {
                    tab.history.set_revision(None);
                    format!("{short} is not a branch any more")
                } else {
                    format!("{short} is not a branch")
                };
                self.flash(NoteKind::Info, note);
                return Task::none();
            }
            Err(e) => {
                // Asked again at the next refresh.
                tab.work_tips = None;
                // A refresh keeps the lines it had.
                let reload = match tab.history.revision().map(str::to_owned) {
                    Some(revision) if again => load_history(tab, revision),
                    _ => Task::none(),
                };
                self.log.note(
                    NoteKind::Error,
                    format!("branch work history of {short}"),
                    vec![e],
                );
                return reload;
            }
        };
        let revision = found.revision(&full);
        let work = Work {
            branch: full,
            base: found.base,
            base_guessed: found.base_guessed,
        };
        if again {
            tab.history.update_work(work, revision.clone());
            return load_history(tab, revision);
        }
        tab.show_code_view(Role::Commit);
        tab.history.set_work(work, revision.clone());
        let load = load_history(tab, revision);
        self.expand_history();
        load
    }
}
