//! Branch switching, including linked worktree checks and what to do with local changes.

use std::path::PathBuf;

use gf_core::model::{Branch, RefKind, RepoId};
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::{App, CheckoutPhase, Message};
use crate::features::command_log::NoteKind;
use crate::features::sidebar;
use crate::repo_tab::Snapshot;
use crate::undo;

/// "Don't ask again" key for leaving the branch a worktree was made for.
/// Apart from `checkout`, so skipping that one does not skip this.
pub(super) const WORKTREE_CHECKOUT: &str = "worktree-checkout";

impl App {
    /// What to say before the active tab leaves its branch, when it is a
    /// linked worktree on one: the folder was set apart for that branch.
    /// `None` in the main tree and on a detached HEAD.
    pub(super) fn leaves_worktree_branch(&self) -> Option<String> {
        let tab = self.active_tab()?;
        if !tab.repo.is_linked_worktree() {
            return None;
        }
        let branch = tab.snapshot.as_ref()?.status.head.branch.as_deref()?;
        let folder = tab.repo.handle().workdir.as_deref()?;
        Some(format!(
            "{branch} is checked out in its own worktree, {}.",
            crate::widgets::format::tilde(folder)
        ))
    }

    /// Creates `name` and switches to it. A linked worktree asks first, as
    /// that takes its folder off the branch it was made for.
    pub(super) fn start_branch(&mut self, name: String, from: Option<String>) -> Task<Message> {
        let Some(leaves) = self.leaves_worktree_branch() else {
            return self.create_branch(name, from, true);
        };
        self.confirm(
            Confirm::change(
                WORKTREE_CHECKOUT,
                "Switch this worktree to a new branch",
                vec![leaves, format!("This folder will be on {name} instead.")],
                "Create and switch",
                Purpose::StartBranch { name, from },
            )
            .check("create it without switching", false)
            // Skipped, it would switch even for someone who ticked the box.
            .always()
            .undoable(),
        )
    }

    /// Starts the branch switch or offers the worktree already holding it.
    pub(super) fn checkout(&mut self, b: Branch) -> Task<Message> {
        if self.checkout_pending() {
            return Task::none();
        }
        let target = b.name.as_str().to_owned();
        // Held by another worktree: git would refuse, so offer its tab.
        if let Some(snap) = self.active_tab().and_then(|t| t.snapshot.clone())
            && let Some(w) = snap.worktree_for_checkout(&b)
            && let Some(name) = w.branch.clone()
        {
            return self.ask_worktree_tab(&name, w.path.clone());
        }
        let tokens = &self.tokens;
        if b.name.kind() == RefKind::RemoteBranch
            && let Some(tab) = self.tabs.get_mut(self.active)
            && let Some(snap) = tab.snapshot.clone()
            && let Some(local) = snap.local_for_remote(&b)
        {
            if !local.is_head {
                return self.checkout_branch(target, local.name.short().to_owned(), false);
            }
            let select = tab.sidebar.select_local_branch(local, &snap, tokens);
            return Task::batch([
                select.map(Message::Sidebar),
                self.on_sidebar(sidebar::Output::ShowRevision(Some(
                    local.name.as_str().to_owned(),
                ))),
            ]);
        }
        self.checkout_branch(
            target,
            b.name.short().to_owned(),
            b.name.kind() == RefKind::RemoteBranch,
        )
    }

    /// "Go to that worktree's tab?" for a branch another worktree holds.
    pub(super) fn ask_worktree_tab(&mut self, branch: &str, path: PathBuf) -> Task<Message> {
        self.confirm(Confirm::change(
            "worktree-tab",
            "Branch in another worktree",
            vec![format!(
                "{branch} is already checked out in {}.",
                crate::widgets::format::tilde(&path)
            )],
            "Open that worktree",
            Purpose::OpenWorktreeTab(path),
        ))
    }

    fn checkout_branch(&mut self, target: String, name: String, remote: bool) -> Task<Message> {
        match self.active_tab() {
            Some(tab) if tab.repo.is_linked_worktree() => self.guard_base(target, name, remote),
            _ => self.switch_branch_asked(target, name, remote),
        }
    }

    /// A linked tree reads its base first: switching to it would hold the
    /// branch the work goes back into, and the tree that merges it could
    /// no longer check it out ([`Self::on_work_base`]).
    fn guard_base(&mut self, target: String, name: String, remote: bool) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let (repo, r) = (tab.repo.id(), tab.repo.clone());
        if self
            .begin_checkout(target, CheckoutPhase::Guarding(repo))
            .is_none()
        {
            return Task::none();
        }
        Task::perform(
            async move { r.work_base().await.ok().flatten() },
            move |base| Message::WorkBaseRead {
                repo,
                name: name.clone(),
                remote,
                base,
            },
        )
    }

    /// The base is read: switching to it is offered as a detached look (or
    /// the main tree's tab); any other branch switches as usual. A base
    /// that cannot be read for sure guards nothing (git still refuses a
    /// branch another tree has).
    pub(super) fn on_work_base(
        &mut self,
        repo: RepoId,
        name: String,
        remote: bool,
        base: Option<String>,
    ) -> Task<Message> {
        let Some(tab) = self.tabs.iter().find(|tab| tab.repo.id() == repo) else {
            return Task::none();
        };
        let git_dir = tab.repo.handle().git_dir.clone();
        let Some(target) = self
            .checkouts
            .get(&git_dir)
            .filter(|c| c.phase == CheckoutPhase::Guarding(repo))
            .map(|c| c.target.clone())
        else {
            return Task::none();
        };
        self.checkouts.remove(&git_dir);
        if self.active_tab().map(|t| t.repo.id()) != Some(repo) || self.dialog.is_some() {
            return Task::none();
        }
        let local = if remote {
            name.split_once('/').map_or(name.as_str(), |(_, b)| b)
        } else {
            name.as_str()
        };
        if base.as_deref() != Some(local) {
            return self.switch_branch_asked(target, name, remote);
        }
        let snap = self.active_tab().and_then(|t| t.snapshot.clone());
        let rev = snap
            .as_deref()
            .and_then(|s| s.branches.iter().find(|b| b.name.as_str() == target))
            .map_or_else(|| target.clone(), |b| b.target.to_string());
        // `git worktree list` puts the main tree first.
        let main = snap
            .as_deref()
            .and_then(|s| s.worktrees.first())
            .filter(|w| !w.bare && !w.prunable)
            .map(|w| w.path.clone());
        let mut confirm = Confirm::change(
            "linked-base",
            "Switch to the base branch",
            vec![
                format!("{local} is the branch this worktree merges into."),
                "Checking it out here blocks it for every other worktree.".into(),
            ],
            "View detached",
            Purpose::LinkedBase {
                rev,
                main: main.clone(),
            },
        )
        .always()
        .undoable();
        if let Some(main) = &main {
            confirm = confirm.check(
                format!("open {} instead", crate::widgets::format::tilde(main)),
                false,
            );
        }
        self.confirm(confirm)
    }

    fn switch_branch_asked(&mut self, target: String, name: String, remote: bool) -> Task<Message> {
        // Changes, a branch to leave them on and nothing in progress: ask
        // whether to leave them there (stash) or carry them over, after
        // checking which files would keep them from coming along.
        let leave = self
            .active_tab()
            .and_then(|t| t.snapshot.as_deref())
            .filter(|s| s.state.is_clean())
            .and_then(|s| {
                let from = s.status.head.branch.clone()?;
                let changed = undo::changed_paths(&s.status);
                (!changed.is_empty()).then_some((from, changed))
            });
        if let Some((from, changed)) = leave {
            return self.measure_switch(target, name, remote, from, changed);
        }
        let leaves = self.leaves_worktree_branch();
        let mut body = if remote {
            let local = name.split_once('/').map_or(name.as_str(), |(_, b)| b);
            vec![format!("{name} → new local branch {local}")]
        } else {
            vec![format!(
                "→ {name} · changes come along (git refuses on conflict)"
            )]
        };
        // Nothing to bring along or to leave behind: just switch (⌘Z goes
        // back). A remote branch also creates a local one, so it asks, and
        // so does a worktree set apart for the branch it is on.
        let quiet = !remote
            && leaves.is_none()
            && self
                .active_tab()
                .and_then(|t| t.snapshot.as_deref())
                .is_some_and(Snapshot::can_switch_quietly);
        let (key, title) = match leaves {
            Some(leaves) => {
                if !remote {
                    body = vec![format!("This folder will be on {name} instead.")];
                }
                body.insert(0, leaves);
                (WORKTREE_CHECKOUT, "Switch this worktree's branch")
            }
            None => ("checkout", "Switch branch"),
        };
        self.confirm(
            Confirm::change(
                key,
                title,
                body,
                "Switch",
                Purpose::Checkout {
                    target,
                    name,
                    remote,
                    leave_from: None,
                    blocked: Vec::new(),
                },
            )
            .undoable()
            .skip_if(quiet),
        )
    }

    fn measure_switch(
        &mut self,
        target: String,
        name: String,
        remote: bool,
        from: String,
        changed: Vec<PathBuf>,
    ) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let (repo, r) = (tab.repo.id(), tab.repo.clone());
        if self
            .begin_checkout(target, CheckoutPhase::Measuring(repo))
            .is_none()
        {
            return Task::none();
        }
        let switch_name = name.clone();
        let count = changed.len();
        Task::perform(
            async move {
                r.switch_blockers(&switch_name, &changed)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |blocked| Message::SwitchMeasured {
                repo,
                name: name.clone(),
                remote,
                from: from.clone(),
                changed: count,
                blocked,
            },
        )
    }

    /// Asks what to do with the changes when switching branch: leave them
    /// here (stash) or carry them over, each with the git commands it runs.
    pub(super) fn show_switch(
        &mut self,
        repo: RepoId,
        name: String,
        remote: bool,
        from: String,
        changed: usize,
        blocked: Result<Vec<PathBuf>, String>,
    ) -> Task<Message> {
        use crate::features::dialog::{Dialog, Opt, Severity, Tone};
        let Some(tab) = self.tabs.iter().find(|tab| tab.repo.id() == repo) else {
            return Task::none();
        };
        let git_dir = &tab.repo.handle().git_dir;
        let Some(checkout) = self
            .checkouts
            .get(git_dir)
            .filter(|c| c.phase == CheckoutPhase::Measuring(repo))
        else {
            return Task::none();
        };
        let target = checkout.target.clone();
        self.checkouts.remove(git_dir);
        if self.active_tab().map(|t| t.repo.id()) != Some(repo)
            || self.dialog.is_some()
            || self.code_dialog.is_some()
            || self.rebase_editor().is_some()
        {
            return Task::none();
        }
        let leave = Opt::new("stash & switch").key('s').line(
            format!("offered back when you return to {from} · ⌘Z undoes both"),
            Tone::Hint,
        );
        let mut carry = Opt::new("bring changes")
            .key('c')
            .line(format!("your changes move to {name}"), Tone::Hint);
        let blocked = match blocked {
            Ok(b) if b.is_empty() => b,
            Ok(b) => {
                carry = carry
                    .line(
                        format!(
                            "✗ {} file(s) in the way ({}) · l lists them",
                            b.len(),
                            blocker_summary(&b)
                        ),
                        Tone::Problem,
                    )
                    .disabled(true);
                b
            }
            Err(e) => {
                carry = carry.line(
                    format!("could not check what is in the way: {e}"),
                    Tone::Hint,
                );
                Vec::new()
            }
        };
        let to = if remote {
            format!("{name} (new tracking branch)")
        } else {
            name.clone()
        };
        let body = self.leaves_worktree_branch().into_iter().collect();
        self.menu = None;
        self.open_dialog(
            Dialog::confirm(
                format!("{from} → {to} · {changed} changed"),
                body,
                "Switch",
                Purpose::Checkout {
                    target,
                    name,
                    remote,
                    leave_from: Some(from),
                    blocked,
                },
            )
            .severity(Severity::Change)
            .actions(vec![leave, carry], 0)
            .undoable(),
        )
    }

    /// `l` in the switch dialog: every blocking file, in the command log.
    pub(super) fn list_switch_blockers(&mut self) -> bool {
        let Some(crate::features::dialog::Dialog {
            purpose: Purpose::Checkout { name, blocked, .. },
            ..
        }) = self.dialog.as_ref()
        else {
            return false;
        };
        if blocked.is_empty() {
            return false;
        }
        let title = format!(
            "{} file(s) keep changes from coming to {name}",
            blocked.len()
        );
        let lines = blocked.iter().map(|p| p.display().to_string()).collect();
        self.log.note(NoteKind::Info, title, lines);
        if !self.settings.appearance.show_command_log {
            self.flash(NoteKind::Info, "listed in the command log (⌘J to show it)");
        }
        true
    }
}

/// `a.rs, b.rs, c.rs  +11 more  [l] list`: the first few blocking files.
fn blocker_summary(blocked: &[PathBuf]) -> String {
    const SHOWN: usize = 2;
    let names: Vec<String> = blocked
        .iter()
        .take(SHOWN)
        .map(|p| p.display().to_string())
        .collect();
    let mut s = names.join(", ");
    if blocked.len() > SHOWN {
        s.push_str(&format!(" +{} more", blocked.len() - SHOWN));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_blockers_show_two_and_a_count() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(blocker_summary(&[p("a.rs")]), "a.rs");
        let many: Vec<_> = ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"].map(p).into();
        assert_eq!(blocker_summary(&many), "a.rs, b.rs +3 more");
    }
}
