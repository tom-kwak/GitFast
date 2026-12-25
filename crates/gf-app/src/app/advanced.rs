//! M4 operations in the app: merge / rebase / cherry-pick / revert (with
//! conflict handling), the in-progress banner and bisect.
//!
//! Every action here that changes the repository goes through the shared
//! confirmation (`App::confirm`), per the confirmation policy.

use std::future::Future;

use gf_core::model::{Branch, Commit, Oid, RepoId};
use gf_git::{BisectProgress, HeadMode, Integration, MergeStyle, Repository, Scope};
use iced::Task;

use super::conflict_session::Continuing;
use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::{self, DiffSource, Role};
use crate::features::history::{BatchAction, CommitAction};
use crate::features::op_banner;
use crate::features::status_line::Offer;
use crate::widgets::format::truncate;

/// What an integration recorded for undo: a finished step, or the state
/// before it when it stopped on conflicts (recorded once continued).
#[derive(Debug, Clone)]
pub enum Recorded {
    Step(Box<crate::undo::Step>),
    Pending(Box<crate::undo::Pending>),
}

impl App {
    /// Runs merge / rebase / cherry-pick / revert / continue. Conflicts are
    /// reported as an outcome and lead the user to the working tree.
    /// `undoable` starts an undo step; continuing one that stopped on
    /// conflicts finishes the step it started.
    pub(super) fn integrate_op<F, Fut>(
        &mut self,
        label: impl Into<String>,
        undoable: bool,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<Integration>> + Send + 'static,
    {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        Self::integrate_in(tab, label, undoable, f)
    }

    fn integrate_in<F, Fut>(
        tab: &crate::repo_tab::RepoTab,
        label: impl Into<String>,
        undoable: bool,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<Integration>> + Send + 'static,
    {
        let label = label.into();
        let pending = if undoable {
            None
        } else {
            tab.undo.pending.clone()
        };
        let repo = tab.repo.clone();
        let id = repo.id();
        let fut = f(repo.clone());
        let step_label = label.clone();
        Task::perform(
            async move {
                let scope = Scope::head();
                let started = if undoable {
                    repo.capture(&scope)
                        .await
                        .ok()
                        .map(|before| crate::undo::Pending {
                            label: step_label,
                            scope,
                            before,
                            mode: HeadMode::Keep,
                        })
                } else {
                    pending
                };
                let result = fut.await.map_err(|e| e.to_string());
                let record = match (&result, started) {
                    (Ok(Integration::Done), Some(p)) => repo
                        .capture(&p.scope)
                        .await
                        .ok()
                        .filter(|a| *a != p.before)
                        .map(|after| {
                            Box::new(Recorded::Step(Box::new(crate::undo::Step::new(
                                p.label, p.scope, p.before, after, p.mode,
                            ))))
                        }),
                    (Ok(Integration::Conflicts(_)), Some(p)) => {
                        Some(Box::new(Recorded::Pending(Box::new(p))))
                    }
                    _ => None,
                };
                (result, record)
            },
            move |(result, record)| Message::IntegrateDone {
                repo: id,
                label: label.clone(),
                result,
                record,
            },
        )
    }

    pub(super) fn on_integrate_done(
        &mut self,
        id: RepoId,
        label: String,
        result: Result<Integration, String>,
        record: Option<Box<Recorded>>,
    ) -> Task<Message> {
        let clean = self.clean_after_merge(id, &result);
        let refresh = Task::batch([self.request_refresh(id), clean]);
        let recorded = matches!(record.as_deref(), Some(Recorded::Step(_)));
        let mut pin = Task::none();
        match record.map(|r| *r) {
            Some(Recorded::Step(step)) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.undo.set_pending(None, &tab.repo.handle().git_dir);
                }
                pin = self.record_step(id, *step);
            }
            Some(Recorded::Pending(p)) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.undo.set_pending(Some(*p), &tab.repo.handle().git_dir);
                }
            }
            None => {}
        }
        let refresh = Task::batch([refresh, pin]);
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        if let Some(tab) = self.tab_mut(id) {
            if result.is_err() {
                tab.conflict_session.stay();
            }
            // The resolver stays for the next conflicts, which the refresh
            // finds (see `follow_operation`).
            if let Some(Continuing::Running(from)) = tab.conflict_session.continuing.take()
                && active
                && matches!(result, Ok(Integration::Conflicts(_)))
            {
                tab.conflict_session.continuing = Some(Continuing::Stopped(from));
                return refresh;
            }
        }
        if self.close_resolved_conflict(id, result.is_ok()) && active {
            self.focus_pane(crate::nav::Pane::Changes);
        }
        match result {
            Ok(Integration::Done) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.undo.set_pending(None, &tab.repo.handle().git_dir);
                }
                if active {
                    self.flash_offer(
                        NoteKind::Info,
                        format!("✓ {}", truncate(&label, 60)),
                        recorded.then_some(Offer::Undo),
                    );
                }
            }
            Ok(Integration::Conflicts(n)) => {
                // Resolving happens in the working tree view.
                if let Some(tab) = self.tab_mut(id) {
                    tab.show_code_view(Role::Local);
                }
                if active {
                    self.flash(
                        NoteKind::Error,
                        format!(
                            "{label}: {n} conflict(s) — resolve them, then continue (or abort)"
                        ),
                    );
                }
            }
            Err(e) => {
                self.log
                    .note(NoteKind::Error, format!("{label} failed"), vec![e.clone()]);
                if !active {
                    return refresh;
                }
                self.flash(
                    NoteKind::Error,
                    format!("✗ {} — see log", truncate(&label, 40)),
                );
                return Task::batch([refresh, self.show_failure(&label, &e)]);
            }
        }
        refresh
    }

    /// After a continue: closes the resolver of a staged file once the
    /// operation went on (`ok`), or lets ⏎ try again. Returns whether it closed.
    fn close_resolved_conflict(&mut self, id: RepoId, ok: bool) -> bool {
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        if !ok {
            // Those put aside in the meantime as well.
            let aside = tab.conflict_drafts.values_mut();
            for conflict in aside.filter(|c| c.is_resolved()) {
                conflict.saving(false);
            }
        }
        let Some(conflict) = tab.conflict.as_mut().filter(|c| c.is_resolved()) else {
            return false;
        };
        if ok {
            tab.conflict = None;
        } else {
            conflict.saving(false);
        }
        ok
    }

    pub(super) fn current_branch(&self) -> String {
        self.active_tab()
            .and_then(|t| t.snapshot.as_ref())
            .and_then(|s| s.status.head.branch.clone())
            .unwrap_or_else(|| "HEAD".into())
    }

    /// Shows what differs between the checked-out commit and `branch`.
    pub(super) fn show_compare(&mut self, branch: &Branch) -> Task<Message> {
        let Some(from) = self
            .active_tab()
            .and_then(|t| t.snapshot.as_ref())
            .and_then(|s| s.status.head.oid.clone())
        else {
            self.flash(NoteKind::Info, "nothing to compare: no commits yet");
            return Task::none();
        };
        let base = self.current_branch();
        self.show_diff(DiffSource::Compare {
            base,
            other: branch.name.short().to_owned(),
            from,
            to: branch.target.clone(),
        })
    }

    pub(super) fn ask_merge(&mut self, branch: String) -> Task<Message> {
        let current = self.current_branch();
        self.confirm(
            Confirm::change(
                "merge",
                "Merge",
                vec![
                    format!("Merge `{branch}` into `{current}`?"),
                    "Fast-forwards when possible; conflicts stop for you to resolve.".into(),
                ],
                "Merge",
                Purpose::Merge { branch },
            )
            .check("always create a merge commit (--no-ff)", false),
        )
    }

    pub(super) fn ask_rebase_onto(&mut self, onto: String) -> Task<Message> {
        let current = self.current_branch();
        let mut body = vec![
            format!("Replay the commits of `{current}` on top of `{onto}`?"),
            "This rewrites those commits (new ids).".into(),
        ];
        if self.has_remote() {
            body.push(format!(
                "If `{current}` was already pushed, publishing the result needs a force push."
            ));
        }
        self.confirm(Confirm::change(
            "rebase",
            "Rebase",
            body,
            "Rebase",
            Purpose::RebaseOnto { onto },
        ))
    }

    pub(super) fn on_commit_action(&mut self, action: CommitAction, oid: Oid) -> Task<Message> {
        // The commit may come from a branch's or file's history, not only
        // the default one.
        let summary = self
            .active_tab()
            .and_then(|t| t.history.find(&oid, t.snapshot.as_deref()))
            .map(|c| format!(" \"{}\"", c.summary))
            .unwrap_or_default();
        let short = oid.short().to_owned();
        match action {
            CommitAction::CherryPick => {
                let current = self.current_branch();
                self.confirm(Confirm::change(
                    "cherry-pick",
                    "Cherry-pick",
                    vec![format!(
                        "Apply {short}{summary} on top of `{current}` as a new commit?"
                    )],
                    "Cherry-pick",
                    Purpose::CherryPick(vec![oid]),
                ))
            }
            CommitAction::Revert => self.confirm(Confirm::change(
                "revert",
                "Revert",
                vec![
                    format!("Add a new commit that undoes {short}{summary}?"),
                    "History is not rewritten; safe for pushed commits.".into(),
                ],
                "Revert",
                Purpose::Revert(vec![oid]),
            )),
            CommitAction::RebaseFrom => self.open_rebase_editor(oid),
            CommitAction::Reset => {
                let current = self.current_branch();
                let modes = super::dialogs::RESET_MODES
                    .iter()
                    .map(|(_, label, danger)| ((*label).to_owned(), *danger))
                    .collect();
                // Always a dialog (never skipped): the mode is chosen here.
                self.open_dialog(
                    crate::features::dialog::Dialog::confirm(
                        "Reset",
                        vec![
                            format!("Move `{current}` to {short}{summary}?"),
                            "Commits after it leave the branch; undo brings them back.".into(),
                        ],
                        "Reset",
                        Purpose::Reset {
                            to: oid,
                            mode: gf_git::ResetMode::Soft,
                        },
                    )
                    .severity(crate::features::dialog::Severity::Change)
                    .choice("what happens to their changes:", modes, 0)
                    .undoable(),
                )
            }
            CommitAction::SquashIntoPrevious => {
                let commit = self
                    .active_tab()
                    .and_then(|t| t.history.find(&oid, t.snapshot.as_deref()));
                match commit.map(|c| c.parents.as_slice()) {
                    Some([parent]) => self.ask_squash(vec![oid, parent.clone()], 2),
                    Some([]) => self.squash_unavailable(
                        "The first commit has no previous commit.\nTo include it, select it together with the commits after it and use “squash into one”.",
                    ),
                    Some(_) => self.squash_unavailable(
                        "A merge commit has more than one parent.\nSelect a range of commits after the merge to squash.",
                    ),
                    None => self.squash_unavailable(
                        "The selected commit is no longer in the history view. Select it again.",
                    ),
                }
            }
            CommitAction::BisectFrom => self.confirm(Confirm::change(
                "bisect",
                "Start bisect",
                vec![
                    format!("Search between {short} (good) and HEAD (bad)?"),
                    "gf checks out commits one by one; mark each good or bad in the".into(),
                    "banner until the first bad commit is found.".into(),
                ],
                "Start",
                Purpose::BisectStart { good: oid },
            )),
        }
    }

    pub(super) fn run_merge(&mut self, branch: String, no_ff: bool) -> Task<Message> {
        self.run_merge_recorded(branch, no_ff, true)
    }

    /// [`Self::run_merge`]; `undoable`: recorded for ⌘Z.
    pub(super) fn run_merge_recorded(
        &mut self,
        branch: String,
        no_ff: bool,
        undoable: bool,
    ) -> Task<Message> {
        let style = if no_ff {
            MergeStyle::NoFastForward
        } else {
            MergeStyle::Default
        };
        self.integrate_op(format!("merge {branch}"), undoable, move |r| async move {
            r.merge(&branch, style).await
        })
    }

    pub(super) fn run_rebase_onto(&mut self, onto: String) -> Task<Message> {
        self.integrate_op(format!("rebase onto {onto}"), true, move |r| async move {
            r.rebase(&onto).await
        })
    }

    /// Cherry-picks `oids` in the given order (pass oldest first).
    pub(super) fn run_cherry_pick(&mut self, oids: Vec<Oid>) -> Task<Message> {
        let revs: Vec<String> = oids.iter().map(Oid::to_string).collect();
        self.integrate_op(
            format!("cherry-pick {}", short_list(&oids)),
            true,
            move |r| async move { r.cherry_pick(&revs).await },
        )
    }

    /// Reverts `oids` in the given order (pass newest first).
    pub(super) fn run_revert(&mut self, oids: Vec<Oid>) -> Task<Message> {
        let revs: Vec<String> = oids.iter().map(Oid::to_string).collect();
        self.integrate_op(
            format!("revert {}", short_list(&oids)),
            true,
            move |r| async move { r.revert_many(&revs).await },
        )
    }

    // ------------------------------------------------- several commits

    /// Combined diff of the selected commits (newest first).
    pub(super) fn show_range(&mut self, commits: Vec<Commit>) -> Task<Message> {
        let (Some(newest), Some(oldest)) = (commits.first(), commits.last()) else {
            return Task::none();
        };
        let from = oldest
            .parents
            .first()
            .map_or_else(|| diff_view::EMPTY_TREE.to_owned(), Oid::to_string);
        self.show_diff(DiffSource::Range {
            from,
            to: newest.id.clone(),
            count: commits.len(),
            contiguous: is_chain(&commits),
        })
    }

    pub(super) fn on_batch(&mut self, action: BatchAction, commits: Vec<Commit>) -> Task<Message> {
        let n = commits.len();
        let newest_first: Vec<Oid> = commits.iter().map(|c| c.id.clone()).collect();
        let oldest_first: Vec<Oid> = newest_first.iter().rev().cloned().collect();
        let lines = |verb: &str| -> Vec<String> {
            let mut v: Vec<String> = commits
                .iter()
                .take(8)
                .map(|c| format!("  {} {}", c.id.short(), c.summary))
                .collect();
            if n > 8 {
                v.push(format!("  … and {} more", n - 8));
            }
            v.insert(0, format!("{verb} these {n} commits?"));
            v
        };
        match action {
            BatchAction::CherryPick => {
                let current = self.current_branch();
                let mut body = lines(&format!("Apply on top of `{current}`, oldest first,"));
                body.push("Stops on the first conflict; continue or abort from the banner.".into());
                self.confirm(Confirm::change(
                    "cherry-pick",
                    "Cherry-pick commits",
                    body,
                    format!("Cherry-pick {n}"),
                    Purpose::CherryPick(oldest_first),
                ))
            }
            BatchAction::Revert => {
                let mut body = lines("Add commits that undo, newest first,");
                body.push("History is not rewritten; safe for pushed commits.".into());
                self.confirm(Confirm::change(
                    "revert",
                    "Revert commits",
                    body,
                    format!("Revert {n}"),
                    Purpose::Revert(newest_first),
                ))
            }
            BatchAction::Squash => match self.fill_gaps(&commits) {
                Ok(ids) => self.ask_squash(ids, n),
                Err(e) => self.squash_unavailable(&e),
            },
            BatchAction::SquashInEditor => {
                if !is_chain(&commits) {
                    return self.squash_unavailable(
                        "The rebase editor needs a continuous range. Shift-click to select one.",
                    );
                }
                let Some(base) = commits.last().and_then(|c| c.parents.first()).cloned() else {
                    return self.squash_unavailable(
                        "The rebase editor needs a commit before the selected range.\nTo include the first commit, use “squash into one” in the selection menu.",
                    );
                };
                // The editor shows the plan and the combined message; nothing
                // is rewritten until it is started (with its own confirm).
                self.load_rebase_plan(base, Some(newest_first))
            }
            BatchAction::BranchAtNewest => {
                self.new_branch_dialog(Some(newest_first[0].to_string()), true)
            }
            BatchAction::CopyIds => {
                self.flash(NoteKind::Info, format!("copied {n} commit ids"));
                let text = newest_first
                    .iter()
                    .map(Oid::to_string)
                    .collect::<Vec<_>>()
                    .join("\n");
                iced::clipboard::write(text)
            }
            BatchAction::Clear => Task::none(),
        }
    }

    // ------------------------------------------------------------- banner

    pub(super) fn on_banner(&mut self, m: op_banner::Message) -> Task<Message> {
        match m {
            op_banner::Message::Continue => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.conflict_session.leave();
                }
                self.integrate_op("continue", false, |r| async move {
                    r.continue_operation().await
                })
            }
            op_banner::Message::Skip => self.confirm(Confirm::delete(
                "Skip commit",
                vec![
                    "Leave out the commit that stopped here?".into(),
                    "Its changes will not be in the result.".into(),
                ],
                "Skip",
                Purpose::SkipOperation,
            )),
            op_banner::Message::Abort => self.confirm(Confirm::delete(
                "Abort",
                vec![
                    "Stop and return to how things were before it started?".into(),
                    "Conflict resolutions made so far are thrown away.".into(),
                ],
                "Abort",
                Purpose::AbortOperation,
            )),
            // Opens the next conflicted file in the resolver (the first, or
            // the one after the file open), in the working tree.
            op_banner::Message::ShowConflicts => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                tab.show_code_view(Role::Local);
                let conflicted = &tab.conflict_files;
                let open = tab.conflict.as_ref().map(|c| c.path.clone());
                let next = match open
                    .as_ref()
                    .and_then(|o| conflicted.iter().position(|p| p == o))
                {
                    Some(i) => conflicted.get((i + 1) % conflicted.len()),
                    None => conflicted.first(),
                }
                .cloned();
                self.focus_pane(crate::nav::Pane::Changes);
                match next {
                    Some(path) if Some(&path) != open.as_ref() => {
                        self.update(Message::Changes(crate::features::changes::Message::Select(
                            path,
                            crate::features::changes::Group::Conflicts,
                        )))
                    }
                    Some(path) => {
                        self.flash(
                            NoteKind::Info,
                            format!("{} is the only conflict left", path.display()),
                        );
                        Task::none()
                    }
                    None => Task::none(),
                }
            }
            // Same as popping it from the sidebar (same confirmation).
            op_banner::Message::PopLeft(i) => {
                self.on_sidebar(crate::features::sidebar::Output::StashPop(i))
            }
            op_banner::Message::DismissLeft(id) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.left_dismissed.push(id);
                }
                Task::none()
            }
            op_banner::Message::Bisect(v) => {
                self.bisect_step(move |r| async move { r.bisect_mark(v).await })
            }
            op_banner::Message::BisectReset => self.confirm(Confirm::change(
                "bisect-reset",
                "End bisect",
                vec!["Stop bisecting and go back to the branch you started from?".into()],
                "End",
                Purpose::BisectReset,
            )),
        }
    }

    pub(super) fn bisect_step<F, Fut>(&mut self, f: F) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<BisectProgress>> + Send + 'static,
    {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.clone();
        let id = repo.id();
        let fut = f(repo);
        Task::perform(
            async move { fut.await.map_err(|e| e.to_string()) },
            move |result| Message::BisectDone(id, result),
        )
    }

    pub(super) fn on_bisect_done(
        &mut self,
        id: RepoId,
        result: Result<BisectProgress, String>,
    ) -> Task<Message> {
        match result {
            Ok(p) => {
                if let Some(first) = &p.first_bad {
                    self.flash(
                        NoteKind::Info,
                        format!(
                            "found it: {} is the first bad commit — end bisect to go back",
                            first.short()
                        ),
                    );
                }
                if let Some(tab) = self.tab_mut(id) {
                    tab.bisect = Some(p);
                }
            }
            Err(e) => {
                self.log
                    .note(NoteKind::Error, "bisect failed", vec![e.clone()]);
                self.flash(NoteKind::Error, "✗ bisect — see log");
                let report = self.show_failure("bisect", &e);
                return Task::batch([self.request_refresh(id), report]);
            }
        }
        self.request_refresh(id)
    }

    // ---------------------------------------------------- interactive rebase

    pub(super) fn open_rebase_editor(&mut self, base: Oid) -> Task<Message> {
        self.load_rebase_plan(base, None)
    }

    fn load_rebase_plan(&mut self, base: Oid, squash: Option<Vec<Oid>>) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.clone();
        let id = repo.id();
        Task::perform(
            {
                let base = base.clone();
                async move {
                    repo.rebase_plan(Some(&base))
                        .await
                        .map_err(|e| e.to_string())
                }
            },
            move |plan| Message::RebasePlanLoaded(id, base.clone(), plan, squash.clone()),
        )
    }

    pub(super) fn on_rebase_plan(
        &mut self,
        id: RepoId,
        base: Oid,
        plan: Result<Vec<gf_git::TodoItem>, String>,
        squash: Option<Vec<Oid>>,
    ) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let for_squash = squash.is_some();
        if !for_squash && plan.as_ref().is_ok_and(Vec::is_empty) {
            self.flash(
                NoteKind::Info,
                "no commits after this one on the current branch",
            );
            return Task::none();
        }
        let editor = plan.and_then(|items| {
            let editor = crate::features::rebase_editor::State::new(base, items);
            match squash {
                Some(ids) => editor.squash(&ids),
                None => Ok(editor),
            }
        });
        match editor {
            Ok(editor) => tab.rebase_editor = Some(editor),
            Err(e) if for_squash && active => return self.squash_unavailable(&e),
            Err(e) => {
                let label = if for_squash {
                    "Cannot squash"
                } else {
                    "interactive rebase"
                };
                self.log.note(NoteKind::Error, label, vec![e]);
            }
        }
        Task::none()
    }

    pub(super) fn on_rebase_editor(
        &mut self,
        m: crate::features::rebase_editor::Message,
    ) -> Task<Message> {
        use crate::features::rebase_editor::Output;
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let repo = tab.repo.id();
        let Some(editor) = tab.rebase_editor.as_mut() else {
            return Task::none();
        };
        match editor.update(m) {
            Some(Output::Cancel) => {
                tab.rebase_editor = None;
                Task::none()
            }
            Some(Output::Start { base, items }) => {
                tab.rebase_editor = None;
                let n = items.len();
                let mut body = vec![
                    format!("Rewrite {n} commit(s) after {} as planned?", base.short()),
                    "Commit ids change.".into(),
                ];
                if self.has_remote() {
                    body.push("If they were pushed, publishing needs a force push.".into());
                }
                body.push("Undo is available afterwards.".into());
                self.confirm(Confirm::change(
                    "rebase-interactive",
                    "Rewrite history",
                    body,
                    "Rewrite",
                    Purpose::RebaseInteractive { repo, base, items },
                ))
            }
            None => Task::none(),
        }
    }

    pub(super) fn run_rebase_interactive(
        &mut self,
        repo: RepoId,
        base: Oid,
        items: Vec<gf_git::TodoItem>,
    ) -> Task<Message> {
        let Some(tab) = self.tab_mut(repo) else {
            return Task::none();
        };
        Self::integrate_in(
            tab,
            format!("interactive rebase onto {}", base.short()),
            true,
            move |r| async move { r.rebase_interactive(Some(&base), &items).await },
        )
    }

    // --------------------------------------------------------------- squash

    /// Show why the selection cannot be squashed before history is changed.
    fn squash_unavailable(&mut self, reason: &str) -> Task<Message> {
        self.log
            .note(NoteKind::Error, "Cannot squash", vec![reason.to_owned()]);
        if self.dialog.is_some() || self.rebase_editor().is_some() {
            self.flash(NoteKind::Error, "Cannot squash — see command log");
            return Task::none();
        }
        self.open_dialog(crate::features::dialog::Dialog::notice(
            "Cannot squash",
            crate::git_actions::error_excerpt(reason, 6),
            Purpose::Failure,
        ))
    }

    /// The selected commits (list order, newest first) plus any commits
    /// between them on the first-parent line, so a ⌘-click selection with
    /// gaps still squashes one continuous range.
    fn fill_gaps(&self, commits: &[Commit]) -> Result<Vec<Oid>, String> {
        if is_chain(commits) {
            return Ok(commits.iter().map(|c| c.id.clone()).collect());
        }
        let tab = self.active_tab().ok_or("no repository open")?;
        let snap = tab.snapshot.as_deref();
        let wanted: Vec<&Oid> = commits.iter().map(|c| &c.id).collect();
        let not_a_line = || {
            "the selected commits are not on one line of history — select a continuous range"
                .to_owned()
        };
        let mut ids = Vec::new();
        let mut current = commits.first().ok_or_else(not_a_line)?.clone();
        loop {
            ids.push(current.id.clone());
            if wanted.iter().all(|w| ids.contains(w)) {
                return Ok(ids);
            }
            if ids.len() > MAX_SQUASH_GAP + wanted.len() {
                return Err(not_a_line());
            }
            current = current
                .parents
                .first()
                .and_then(|p| tab.history.find(p, snap))
                .ok_or_else(not_a_line)?
                .clone();
        }
    }

    /// Checks the range in the background, then asks with the squash
    /// dialog (see [`Self::on_squash_preview`]).
    fn ask_squash(&mut self, ids: Vec<Oid>, selected: usize) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.clone();
        let id = repo.id();
        Task::perform(
            {
                let ids = ids.clone();
                async move { repo.squash_preview(&ids).await.map_err(|e| e.to_string()) }
            },
            move |result| Message::SquashPreviewed {
                repo: id,
                ids: ids.clone(),
                selected,
                result,
            },
        )
    }

    pub(super) fn on_squash_preview(
        &mut self,
        repo: RepoId,
        ids: Vec<Oid>,
        selected: usize,
        result: Result<gf_git::SquashPreview, String>,
    ) -> Task<Message> {
        if self.active_tab().map(|t| t.repo.id()) != Some(repo)
            || self.dialog.is_some()
            || self.code_dialog.is_some()
            || self.rebase_editor().is_some()
        {
            return Task::none();
        }
        let preview = match result {
            Ok(p) => p,
            Err(e) => return self.squash_unavailable(&e),
        };
        let dirty = self
            .active_tab()
            .and_then(|t| t.snapshot.as_deref())
            .is_some_and(|s| {
                s.status
                    .entries
                    .iter()
                    .any(|e| !matches!(e, gf_core::model::StatusEntry::Untracked { .. }))
            });
        let (summary, details) = squash_message(&preview.commits);
        let dialog = squash_dialog(
            &preview,
            selected,
            dirty,
            &summary,
            &details,
            Purpose::Squash { repo, ids },
        );
        self.open_dialog(dialog)
    }

    pub(super) fn run_squash(
        &mut self,
        repo: RepoId,
        ids: Vec<Oid>,
        message: String,
        autostash: bool,
    ) -> Task<Message> {
        let n = ids.len();
        let Some(tab) = self.tab_mut(repo) else {
            return Task::none();
        };
        Self::integrate_in(
            tab,
            format!("squash {n} commits"),
            true,
            move |r| async move { r.squash(&ids, &message, autostash).await },
        )
    }

    // ------------------------------------------------------------ conflicts

    pub(super) fn open_conflict(&mut self, path: std::path::PathBuf) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.show_code_view(Role::Local);
        if tab
            .conflict
            .as_ref()
            .is_none_or(|conflict| conflict.path != path)
        {
            Self::stash_conflict(tab);
            tab.conflict = Some(
                tab.conflict_drafts
                    .remove(&path)
                    .unwrap_or_else(|| crate::features::conflict_view::State::loading(path)),
            );
        }
        let scroll = tab.conflict.as_ref().map_or_else(Task::none, |state| {
            state.restore_scroll().map(Message::Conflict)
        });
        let load = Self::load_conflict(tab, false);
        self.focus_pane(crate::nav::Pane::Diff);
        Task::batch([load, scroll])
    }

    /// What finishes the operation that stopped on conflicts, once none is
    /// left (`continue merge`, ...). `None` without such an operation.
    pub(super) fn finish_label(tab: &crate::repo_tab::RepoTab) -> Option<&'static str> {
        use gf_git::RepoState;
        let snapshot = tab.snapshot.as_deref()?;
        if snapshot.conflict_count() > 0 {
            return None;
        }
        match snapshot.state {
            RepoState::Merging { .. } => Some("continue merge"),
            RepoState::Rebasing { .. } => Some("continue rebase"),
            RepoState::CherryPicking => Some("continue cherry-pick"),
            RepoState::Reverting => Some("continue revert"),
            RepoState::Clean | RepoState::Bisecting => None,
        }
    }

    pub(super) fn stash_conflict(tab: &mut crate::repo_tab::RepoTab) {
        if let Some(state) = tab.conflict.take()
            && state.worth_keeping()
        {
            tab.conflict_drafts.insert(state.path.clone(), state);
        }
    }

    /// The conflicted file whose staging the next undo (or redo) of gf
    /// takes back (or does again), when that is all it does.
    fn resolve_step(tab: &crate::repo_tab::RepoTab, redo: bool) -> Option<&std::path::Path> {
        let scope = &tab.undo.next(redo)?.scope;
        let [path] = &scope.files[..] else {
            return None;
        };
        // Staging a conflict, or bringing one back: a step between the two
        // states, or within the first. It must start from the one the file
        // is in, or it belongs to an earlier merge.
        let step = tab.undo.next(redo)?;
        let conflicted = |at: &gf_git::Capture| at.index.iter().any(|entry| entry.stage > 0);
        let known = if conflicted(step.expected(redo)) {
            &tab.conflict_files
        } else {
            &tab.conflict_completed
        };
        let ours = conflicted(&step.before) || conflicted(&step.after);
        (!scope.head && ours && known.contains(path)).then_some(path)
    }

    /// Whether ⌘Z in the resolver goes on to gf's own undo: the open file
    /// has nothing left to take back, and the last step staged a conflict.
    /// Any other step stays out of reach from here.
    pub(super) fn undoes_resolution(tab: &crate::repo_tab::RepoTab, redo: bool) -> bool {
        tab.conflict.as_ref().is_some_and(|c| c.out_of_steps(redo))
            && Self::resolve_step(tab, redo).is_some()
    }

    /// Whether ⌘Z in the resolver is gf's own undo: also in a staged file,
    /// where nothing is left to edit.
    pub(super) fn undoes_from_resolver(tab: &crate::repo_tab::RepoTab, redo: bool) -> bool {
        tab.conflict.as_ref().is_some_and(|c| c.is_resolved()) || Self::undoes_resolution(tab, redo)
    }

    /// The resolver's state of `path`, open or put aside.
    pub(super) fn conflict_of<'a>(
        tab: &'a mut crate::repo_tab::RepoTab,
        path: &std::path::Path,
    ) -> Option<&'a mut crate::features::conflict_view::State> {
        if tab.conflict.as_ref().is_some_and(|c| c.path == path) {
            tab.conflict.as_mut()
        } else {
            tab.conflict_drafts.get_mut(path)
        }
    }

    /// The file ⌘Z would take back from here, for the resolver to say so.
    pub(super) fn undoable_resolution(tab: &crate::repo_tab::RepoTab) -> Option<&std::path::Path> {
        Self::undoes_resolution(tab, false)
            .then(|| Self::resolve_step(tab, false))
            .flatten()
            .filter(|path| tab.conflict_completed.iter().any(|p| p == path))
    }

    /// Undo took the staging of `path` back while the resolver is open: it
    /// shows that file again, with the choices made in it.
    pub(super) fn reopen_conflict(
        &mut self,
        id: RepoId,
        path: std::path::PathBuf,
    ) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        if !tab.conflict_completed.contains(&path) {
            return Task::none();
        }
        Self::back_in_conflict(tab, &path);
        if !active || tab.conflict.is_none() {
            return Task::none();
        }
        self.open_conflict(path)
    }

    pub(super) fn load_conflict(
        tab: &mut crate::repo_tab::RepoTab,
        waiting: bool,
    ) -> Task<Message> {
        let Some(conflict) = &mut tab.conflict else {
            return Task::none();
        };
        tab.conflict_request = tab.conflict_request.wrapping_add(1);
        let request = tab.conflict_request;
        conflict.reload(request, waiting);
        let path = conflict.path.clone();
        let repo = tab.repo.clone();
        let id = repo.id();
        Task::perform(
            {
                let path = path.clone();
                async move {
                    let document = repo
                        .conflict_document(&path)
                        .await
                        .map_err(|e| e.to_string())?;
                    tokio::task::spawn_blocking(move || {
                        crate::features::conflict_view::Prepared::new(document, &path)
                    })
                    .await
                    .map(std::sync::Arc::new)
                    .map_err(|e| e.to_string())
                }
            },
            move |result| Message::ConflictLoaded(id, request, path.clone(), result),
        )
    }

    /// Resolves a conflicted file with one side, whole (asks first).
    pub(super) fn ask_take_side(
        &mut self,
        path: std::path::PathBuf,
        side: gf_git::Side,
    ) -> Task<Message> {
        use gf_core::model::{ConflictKind, StatusEntry};
        use gf_git::Side;
        let deletion = self.active_tab().is_some_and(|tab| {
            tab.conflict.as_ref().is_some_and(|conflict| conflict.path == path && conflict.side_missing(side))
                || tab.snapshot.as_ref().is_some_and(|snapshot| snapshot.status.entries.iter().any(|entry| {
                    matches!(entry, StatusEntry::Conflicted { path: p, kind } if p == &path && matches!(
                        (side, kind),
                        (Side::Ours, ConflictKind::DeletedByUs | ConflictKind::AddedByThem)
                        | (Side::Theirs, ConflictKind::DeletedByThem | ConflictKind::AddedByUs)
                    ))
                }))
        });
        let sides = self
            .active_tab()
            .and_then(|tab| tab.snapshot.as_deref())
            .map(crate::features::changes::Sides::of)
            .unwrap_or_default();
        let shown = crate::widgets::format::repo_path(&path);
        if deletion {
            return self.confirm(Confirm::delete(
                "Keep deletion",
                vec![
                    format!("Remove {shown} and stage its deletion?"),
                    sides.left_out(side),
                ],
                "Keep deletion",
                Purpose::TakeSide(path, side),
            ));
        }
        self.confirm(Confirm::change(
            "take-whole-file",
            "Take whole file",
            vec![
                format!("Keep {shown} {} and stage it?", sides.keep(side)),
                sides.left_out(side),
            ],
            "Take",
            Purpose::TakeSide(path, side),
        ))
    }

    pub(super) fn ask_mark_conflict_resolved(&mut self, path: std::path::PathBuf) -> Task<Message> {
        // The key both questions once shared stays with the one that only
        // stages: an old "don't ask again" must not let a file be replaced.
        self.confirm(Confirm::change(
            "resolve",
            "Mark resolved",
            vec![
                format!(
                    "Stage {} as it is now?",
                    crate::widgets::format::repo_path(&path)
                ),
                "The file must be free of conflict markers.".into(),
            ],
            "Stage",
            Purpose::MarkResolved(path),
        ))
    }

    pub(super) fn on_conflict_message(
        &mut self,
        m: crate::features::conflict_view::Message,
    ) -> Task<Message> {
        use crate::features::conflict_view::{Message as Conflict, Output};
        // Out of steps of its own: gf's undo, for the file staged before.
        if let Conflict::UndoLast | Conflict::Redo = m {
            let redo = matches!(m, Conflict::Redo);
            if self
                .active_tab()
                .is_some_and(|tab| Self::undoes_from_resolver(tab, redo))
            {
                return self.undo_steps(redo, 1);
            }
        }
        let tokens = self.tokens.clone();
        let m = match m {
            Conflict::Accept(block, side) if self.modifiers.command() => {
                Conflict::AcceptOnly(block, side)
            }
            m => m,
        };
        // The list of files opens at the one on screen.
        let open = matches!(m, Conflict::ShowFiles(true))
            .then(|| self.active_tab())
            .flatten()
            .and_then(|tab| {
                let path = &tab.conflict.as_ref()?.path;
                tab.conflict_files.binary_search(path).ok()
            });
        let reveal = open.map_or_else(Task::none, |index| {
            crate::features::conflict_view::State::reveal_file(index, &tokens)
        });
        let Some((task, output)) = self
            .active_tab_mut()
            .and_then(|t| t.conflict.as_mut())
            .map(|c| c.update(m, &tokens))
        else {
            return Task::none();
        };
        let action = match output {
            None => Task::none(),
            Some(Output::Close) => {
                if let Some(tab) = self.active_tab_mut() {
                    Self::stash_conflict(tab);
                }
                self.focus_pane(crate::nav::Pane::Changes);
                Task::none()
            }
            Some(Output::Menu(menu)) => self.open_menu(menu.map(Message::Conflict)),
            Some(Output::OpenFile(path)) => {
                self.update(Message::Changes(crate::features::changes::Message::Select(
                    path,
                    crate::features::changes::Group::Conflicts,
                )))
            }
            Some(Output::NextFile) => self.on_banner(op_banner::Message::ShowConflicts),
            // The resolver stays until the operation goes on: a failed
            // continue (a hook, say) leaves it where ⏎ tries again.
            Some(Output::Continue) => {
                if let Some(tab) = self.active_tab_mut() {
                    if let Some(conflict) = &mut tab.conflict {
                        conflict.saving(true);
                    }
                    tab.conflict_session.continue_from_resolver();
                }
                self.on_banner(op_banner::Message::Continue)
            }
            Some(Output::ConfirmStartOver) => self.confirm(Confirm::change(
                "conflict-start-over",
                "Start over",
                vec![
                    "Bring every conflict in this file back as Git left it?".into(),
                    "What you chose and typed here is taken back. ⌘Z brings it back.".into(),
                ],
                "Start over",
                Purpose::RestartConflict,
            )),
            Some(Output::Reload(path)) => self.confirm(Confirm::delete(
                "Discard conflict draft",
                vec!["Discard the draft for this file and reload its current contents?".into()],
                "Discard draft",
                Purpose::DiscardConflictDraft(path),
            )),
            // The result was on screen when the user saved it, and ⌘Z takes
            // the staging back: no confirmation.
            Some(Output::Apply(path, original, result)) => self.run_resolve(path, original, result),
            Some(Output::Take(path, side)) => self.run_take_side(path, side),
            Some(Output::Restore(path)) => self.confirm(Confirm::delete(
                "Restore conflict",
                vec![
                    format!(
                        "Bring the conflict in {} back as Git left it?",
                        crate::widgets::format::repo_path(&path)
                    ),
                    "The file as it is now and the choices made in it are replaced. ⌘Z brings the file back.".into(),
                ],
                "Restore",
                Purpose::RestoreConflict(path),
            )),
            Some(Output::Abort) => self.on_banner(op_banner::Message::Abort),
            Some(Output::TakeFile(path, side)) => self.ask_take_side(path, side),
            Some(Output::MarkResolved(path)) => self.ask_mark_conflict_resolved(path),
        };
        Task::batch([
            task.map(Message::Conflict),
            reveal.map(Message::Conflict),
            action,
        ])
    }

    /// Takes one side's whole file with Git and stages it.
    pub(super) fn run_take_side(
        &mut self,
        path: std::path::PathBuf,
        side: gf_git::Side,
    ) -> Task<Message> {
        if let Some(conflict) = self
            .active_tab_mut()
            .and_then(|tab| tab.conflict.as_mut())
            .filter(|conflict| conflict.path == path)
        {
            conflict.saving(true);
        }
        self.op_recorded(
            format!("resolve {}", path.display()),
            super::OpKind::ResolveConflict(path.clone()),
            Some(super::ops::Record::new(crate::undo::resolve(path.clone()))),
            move |r| async move { r.take_side(&path, side).await },
        )
    }

    /// Puts the conflict of `path` back, in the index and on disk.
    pub(super) fn run_restore_conflict(&mut self, path: std::path::PathBuf) -> Task<Message> {
        if let Some(conflict) = self
            .active_tab_mut()
            .and_then(|tab| tab.conflict.as_mut())
            .filter(|conflict| conflict.path == path)
        {
            conflict.saving(true);
        }
        let mut record = super::ops::Record::new(crate::undo::resolve(path.clone()));
        // The question promised ⌘Z.
        record = record.required();
        self.op_recorded(
            format!("restore conflict in {}", path.display()),
            super::OpKind::RestoreConflict(path.clone()),
            Some(record),
            move |r| async move { r.restore_conflict(&path).await },
        )
    }

    /// The conflict of `path` is back: the resolver shows it afresh.
    pub(super) fn conflict_restored(
        &mut self,
        id: RepoId,
        path: &std::path::Path,
        result: Result<(), String>,
    ) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        if let Err(error) = result {
            if let Some(conflict) = Self::conflict_of(tab, path) {
                conflict.saving(false);
                conflict.operation_failed(&error);
            }
            return Task::none();
        }
        // Choices in the file as it was, put aside or not.
        tab.conflict_drafts.remove(path);
        if tab.conflict.as_ref().is_some_and(|c| c.path == path) {
            tab.conflict = None;
        } else if tab.conflict.is_none() {
            // Closed in the meantime.
            return Task::none();
        }
        Self::back_in_conflict(tab, path);
        if !active {
            tab.conflict = Some(crate::features::conflict_view::State::loading(
                path.to_owned(),
            ));
            return Self::load_conflict(tab, false);
        }
        self.open_conflict(path.to_owned())
    }

    /// Lists `path` with the files left to resolve again.
    fn back_in_conflict(tab: &mut crate::repo_tab::RepoTab, path: &std::path::Path) {
        tab.conflict_completed.retain(|p| p != path);
        if let Err(at) = tab
            .conflict_files
            .binary_search_by(|p| p.as_path().cmp(path))
        {
            tab.conflict_files.insert(at, path.to_owned());
        }
    }

    pub(super) fn run_resolve(
        &mut self,
        path: std::path::PathBuf,
        original: std::sync::Arc<gf_git::ConflictDocument>,
        result: String,
    ) -> Task<Message> {
        let Some(conflict) = self
            .active_tab_mut()
            .and_then(|tab| tab.conflict.as_mut())
            .filter(|conflict| conflict.path == path)
        else {
            return Task::none();
        };
        conflict.saving(true);
        self.op_recorded(
            format!("resolve {}", path.display()),
            super::OpKind::ResolveConflict(path.clone()),
            Some(super::ops::Record::new(crate::undo::resolve(path.clone()))),
            move |r| async move { r.save_conflict_result(&path, &original, &result).await },
        )
    }

    // ------------------------------------------------- blame / file history

    pub(super) fn open_blame(
        &mut self,
        path: std::path::PathBuf,
        rev: Option<String>,
    ) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.show_code_view(Role::Commit);
        tab.blame_request = tab.blame_request.wrapping_add(1);
        let request = tab.blame_request;
        tab.blame = Some(crate::features::blame_view::State::loading(
            path.clone(),
            rev.clone(),
        ));
        let repo = tab.repo.clone();
        let id = repo.id();
        Task::perform(
            {
                let path = path.clone();
                async move {
                    repo.blame(&path, rev.as_deref())
                        .await
                        .map_err(|e| e.to_string())
                }
            },
            move |result| Message::BlameLoaded(id, request, path.clone(), result),
        )
    }

    pub(super) fn on_blame_message(
        &mut self,
        m: crate::features::blame_view::Message,
    ) -> Task<Message> {
        let Some(tab) = self
            .active_tab()
            .filter(|tab| tab.code_view == Role::Commit)
        else {
            return Task::none();
        };
        self.update_blame(tab.repo.id(), tab.blame_request, m)
    }

    pub(super) fn update_blame(
        &mut self,
        id: RepoId,
        request: u64,
        m: crate::features::blame_view::Message,
    ) -> Task<Message> {
        use crate::features::blame_view::Output;
        let visible = self
            .active_tab()
            .is_some_and(|tab| tab.repo.id() == id && tab.code_view == Role::Commit);
        let Some(tab) = self.tab_mut(id).filter(|tab| tab.blame_request == request) else {
            return Task::none();
        };
        let Some(blame) = &mut tab.blame else {
            return Task::none();
        };
        let update = blame.update(m);
        match update.output {
            Some(Output::Close) => {
                tab.blame = None;
                self.restore_focus()
            }
            // Blame stays open: the history finds the commit beside it.
            Some(Output::ShowCommit(oid)) if visible => self.reveal_commit(oid),
            Some(Output::RevealMatch) if visible => self
                .active_tab()
                .and_then(|tab| tab.blame.as_ref())
                .map_or_else(Task::none, |blame| {
                    blame.reveal_match(&self.tokens).map(Message::Blame)
                }),
            _ => update.task.map(move |m| Message::BlameTask(id, request, m)),
        }
    }

    pub(super) fn open_file_history(
        &mut self,
        path: std::path::PathBuf,
        revision: Option<Oid>,
    ) -> Task<Message> {
        self.open_file_history_with_origin(path, revision, None)
    }

    pub(super) fn open_file_history_from_search(
        &mut self,
        path: std::path::PathBuf,
        revision: Oid,
        origin: Option<String>,
    ) -> Task<Message> {
        self.open_file_history_with_origin(path, Some(revision), Some(origin))
    }

    fn open_file_history_with_origin(
        &mut self,
        path: std::path::PathBuf,
        revision: Option<Oid>,
        origin: Option<Option<String>>,
    ) -> Task<Message> {
        self.expand_history();
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.show_code_view(Role::Commit);
        // Find File keeps the branch selected: `×` goes back to it.
        if origin.is_none() {
            tab.sidebar.clear_selection();
        }
        let key = if let Some(origin) = origin {
            let Some(start) = revision else {
                return Task::none();
            };
            tab.history
                .set_file_revision_from_search(path, start, origin)
        } else {
            tab.history.set_file_revision(path, revision)
        };
        super::ops::load_history(tab, key)
    }
}

/// `abc1234, def5678` (at most three, then `+N`).
fn short_list(oids: &[Oid]) -> String {
    let mut s = oids
        .iter()
        .take(3)
        .map(|o| o.short().to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    if oids.len() > 3 {
        s.push_str(&format!(" +{}", oids.len() - 3));
    }
    s
}

/// Whether `commits` (newest first) are one first-parent chain, so the diff
/// from the oldest's parent to the newest holds exactly their changes.
/// Commits `fill_gaps` may add between the selected ones.
const MAX_SQUASH_GAP: usize = 200;

/// `summary` alone, or `summary`, a blank line and `details`.
pub(super) fn commit_message(summary: &str, details: &str) -> String {
    let (summary, details) = (summary.trim(), details.trim_end());
    if details.trim().is_empty() {
        summary.to_owned()
    } else {
        format!("{summary}\n\n{details}")
    }
}

/// Suggested message for melding `commits` (oldest first): the oldest's
/// summary, then its body and a `- summary` line (with the body
/// indented) for each later commit.
fn squash_message(commits: &[Commit]) -> (String, String) {
    let Some((oldest, rest)) = commits.split_first() else {
        return (String::new(), String::new());
    };
    let mut details = Vec::new();
    if !oldest.body.trim().is_empty() {
        details.push(oldest.body.trim_end().to_owned());
        details.push(String::new());
    }
    for c in rest {
        details.push(format!("- {}", c.summary));
        details.extend(
            c.body
                .trim_end()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| format!("  {l}")),
        );
    }
    (
        oldest.summary.clone(),
        details.join("\n").trim_end().to_owned(),
    )
}

fn squash_dialog(
    preview: &gf_git::SquashPreview,
    selected: usize,
    dirty: bool,
    summary: &str,
    details: &str,
    purpose: Purpose,
) -> crate::features::dialog::Dialog<Purpose> {
    use crate::features::dialog::{Dialog, Severity};
    let n = preview.commits.len();
    let mut body = vec![format!("Meld these {n} commits (oldest first) into one:")];
    body.extend(
        preview
            .commits
            .iter()
            .take(8)
            .map(|c| format!("  {} {}", c.id.short(), truncate(&c.summary, 60))),
    );
    if n > 8 {
        body.push(format!("  … and {} more", n - 8));
    }
    if n > selected {
        body.push(format!(
            "Includes {} commit(s) between the ones you selected.",
            n - selected
        ));
    }
    if preview.base.is_none() {
        body.push("Starts at the first commit of the repository.".into());
    }
    if preview.pushed > 0 {
        body.push(format!(
            "⚠ {} of them are already on a remote: publishing needs a force push.",
            preview.pushed
        ));
    }
    body.push("The oldest commit's author and date are kept; undo restores the commits.".into());
    let mut dialog = Dialog::confirm(format!("Squash {n} commits"), body, "Squash", purpose)
        .severity(Severity::Change)
        .field(
            "summary",
            summary,
            "one line: what the combined commit does",
        )
        .area("details", details, "details (optional)");
    if dirty {
        dialog = dialog.check(
            "stash my uncommitted changes and restore them afterwards",
            true,
        );
    }
    dialog
}

fn is_chain(commits: &[Commit]) -> bool {
    commits
        .windows(2)
        .all(|w| w[0].parents.first() == Some(&w[1].id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_core::model::{Signature, Timestamp};

    fn commit(n: u8, parent: Option<u8>, summary: &str, body: &str) -> Commit {
        let sig = Signature {
            name: String::new(),
            email: String::new(),
            time: Timestamp {
                seconds: 0,
                offset_minutes: 0,
            },
        };
        let id = |n: u8| -> Oid { format!("{n:040x}").parse().expect("oid") };
        Commit {
            id: id(n),
            parents: parent.map(id).into_iter().collect(),
            author: sig.clone(),
            committer: sig,
            summary: summary.into(),
            body: body.into(),
        }
    }

    #[test]
    fn squash_message_keeps_the_oldest_summary_and_lists_the_rest() {
        let commits = [
            commit(1, None, "feat: login", "Adds the form."),
            commit(2, Some(1), "fix typo", ""),
            commit(3, Some(2), "wip", "half done\n\nmore"),
        ];
        let (summary, details) = squash_message(&commits);
        assert_eq!(summary, "feat: login");
        assert_eq!(
            details,
            "Adds the form.\n\n- fix typo\n- wip\n  half done\n  more"
        );
        assert_eq!(
            squash_message(&commits[1..2]),
            ("fix typo".into(), String::new())
        );
    }

    #[test]
    fn commit_message_joins_summary_and_details() {
        assert_eq!(commit_message(" a ", ""), "a");
        assert_eq!(commit_message("a", "  \n"), "a");
        assert_eq!(commit_message("a", "b\nc\n"), "a\n\nb\nc");
    }

    #[test]
    fn squash_dialog_warns_and_offers_the_stash() {
        let preview = gf_git::SquashPreview {
            base: None,
            commits: vec![commit(1, None, "a", ""), commit(2, Some(1), "b", "")],
            pushed: 1,
        };
        let ids = preview.commits.iter().map(|c| c.id.clone()).collect();
        let d = squash_dialog(
            &preview,
            1,
            true,
            "a",
            "- b",
            Purpose::Squash {
                repo: RepoId::new(),
                ids,
            },
        );
        let body = d.body.join("\n");
        assert!(body.contains("Includes 1 commit(s) between"));
        assert!(body.contains("first commit of the repository"));
        assert!(body.contains("force push"));
        assert_eq!(d.fields[0].value, "a");
        assert_eq!(d.checks.len(), 1, "stash offered for a dirty tree");

        let d = squash_dialog(
            &preview,
            2,
            false,
            "a",
            "",
            Purpose::Squash {
                repo: RepoId::new(),
                ids: Vec::new(),
            },
        );
        assert!(d.checks.is_empty());
        assert!(!d.body.join("\n").contains("between"));
    }

    #[test]
    fn chains_follow_first_parents() {
        let a = commit(1, None, "a", "");
        let b = commit(2, Some(1), "b", "");
        let c = commit(3, Some(2), "c", "");
        assert!(is_chain(&[c.clone(), b, a.clone()]));
        assert!(!is_chain(&[c, a]));
    }
}
