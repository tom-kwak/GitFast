//! Reactions to feature outputs: each feature asks, the app decides what
//! git work to run (directly, or after a confirmation dialog).

use gf_core::model::{Branch, Oid, RefKind};
use gf_git::{CommitOptions, FileVersion, PullMode, StashOptions};
use iced::Task;
use iced::widget::operation;

use super::dialogs::{Confirm, Purpose};
use super::edit_file::Viewer;
use super::ops::Record;
use super::ops::{load_diff, load_history};
use super::{App, Message, OpKind, Shortcut};
use crate::feature::{Feature, Update};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::{self, Action, DiffSource, FileAction};
use crate::features::{changes, code_view, commit_box, history, sidebar, toolbar};
use crate::repo_tab::Parts;
use crate::undo;

impl App {
    pub(super) fn show_diff(&mut self, source: DiffSource) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        // Picking a file or commit brings its view to the front.
        let role = source.role();
        tab.show_code_view(role);
        // Repeated clicks on the same commit must not re-run git.
        if tab.diff(role).is_current(&source) {
            return Task::none();
        }
        load_diff(tab, source)
    }

    /// Shows the first changed file when the working tree is on screen with
    /// none selected.
    pub(super) fn show_first_change(&mut self) -> Task<Message> {
        let tree = self.settings.appearance.working_tree_dirs;
        self.active_tab_mut().map_or_else(Task::none, |tab| {
            tab.select_first_change(tree)
                .map_or_else(Task::none, |source| load_diff(tab, source))
        })
    }

    /// A commit picked in History. In a file history opened from Find
    /// File, the diff shows that file first when the commit touches it
    /// under the same path (old or new side).
    pub(super) fn show_history_commit(&mut self, oid: Oid) -> Task<Message> {
        let preferred = self
            .active_tab()
            .and_then(|tab| tab.history.searched_file())
            .map(std::path::Path::to_path_buf);
        let source = DiffSource::Commit(oid);
        let Some(preferred) = preferred else {
            return self.show_diff(source);
        };
        let load = self.show_diff(source);
        let Some(tab) = self.active_tab_mut() else {
            return load;
        };
        let id = tab.repo.id();
        let role = diff_view::Role::Commit;
        let pick = tab
            .diff_mut(role)
            .prefer_file(preferred)
            .map(move |done| Message::DiffFinished(id, role, done));
        // Already open: no load will finish, so scroll now.
        let reveal = self.reveal_picked_file(id, role);
        Task::batch([load, pick, reveal])
    }

    /// Scrolls the FILES list to the file picked from elsewhere (Find File,
    /// a comment), once.
    pub(super) fn reveal_picked_file(
        &mut self,
        id: gf_core::model::RepoId,
        role: diff_view::Role,
    ) -> Task<Message> {
        let wanted = role != diff_view::Role::Local
            && self
                .tab_mut(id)
                .is_some_and(|tab| tab.diff_mut(role).take_reveal());
        if !wanted {
            return Task::none();
        }
        let tree = self.settings.appearance.history_file_dirs;
        let tokens = self.tokens.clone();
        self.tab_mut(id).map_or_else(Task::none, |tab| {
            tab.diff_mut(role).reveal_selected(&tokens, tree)
        })
    }

    pub(super) fn open_code_view(
        &mut self,
        path: std::path::PathBuf,
        version: FileVersion,
        comparison: Option<code_view::ComparisonRequest>,
    ) -> Task<Message> {
        let Some(repo) = self.active_tab().map(|tab| tab.repo.clone()) else {
            return Task::none();
        };
        self.code_dialog_request = self.code_dialog_request.wrapping_add(1);
        let (viewer, load) =
            code_view::State::open(self.code_dialog_request, repo, path, version, comparison);
        self.code_dialog = Some(viewer);
        Task::batch([
            load.map(Message::CodeDialog),
            iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus()),
        ])
    }

    /// The viewer's window with who last changed each line.
    pub(super) fn open_blame(
        &mut self,
        path: std::path::PathBuf,
        version: FileVersion,
    ) -> Task<Message> {
        let open = self.open_code_view(path, version, None);
        if let Some(viewer) = &mut self.code_dialog {
            viewer.show_blame();
        }
        open
    }

    /// Runs a message of the viewer `at`.
    pub(super) fn on_code_view(&mut self, at: Viewer, m: code_view::Message) -> Task<Message> {
        let extend = self.modifiers.shift();
        let Some(viewer) = self.viewer_mut(at) else {
            return Task::none();
        };
        let m = match m {
            code_view::Message::Pressed(pane, line, pointer)
                if extend && pointer.button == iced::mouse::Button::Left =>
            {
                code_view::Message::Extend(pane, line, pointer)
            }
            other => other,
        };
        let Update { task, output } = viewer.update(m);
        let task = task.map(at.wrap());
        let Some(output) = output else {
            return task;
        };
        let next = match output {
            code_view::Output::RevealMatch => {
                let tokens = self.tokens.clone();
                self.viewer_mut(at).map_or_else(Task::none, |viewer| {
                    if viewer.editing() {
                        viewer.pick_match(&tokens).map(at.wrap())
                    } else {
                        viewer.reveal_match(&tokens).map(at.wrap())
                    }
                })
            }
            code_view::Output::StartEdit { asked } => self.start_edit(at, asked),
            code_view::Output::RevealCursor => self.viewer(at).map_or_else(Task::none, |viewer| {
                viewer.reveal_cursor(&self.tokens).map(at.wrap())
            }),
            code_view::Output::Save { expected, text } => self.save_edit(at, expected, text),
            code_view::Output::Resolve => self.resolve_viewed(at),
            code_view::Output::ShowCurrent => match at {
                Viewer::Files(id) => self.show_current(id),
                Viewer::Window => Task::none(),
            },
            code_view::Output::Leave(leave) => self.leave_viewer(at, leave),
            code_view::Output::Copy(text) => self.copy_text(text, "code"),
            code_view::Output::CopyPath(text) => self.copy_text(text.clone(), &text),
            code_view::Output::Menu(menu) => self.open_menu(menu.map(at.wrap())),
            code_view::Output::LoadBlame => self
                .viewer(at)
                .zip(self.viewer_repo(at))
                .map_or_else(Task::none, |(viewer, repo)| {
                    viewer.load_blame(repo).map(at.wrap())
                }),
            // The history is under the window: close it, not come back.
            code_view::Output::ShowCommit(oid) => {
                if at == Viewer::Window {
                    self.code_dialog = None;
                    self.find_in_files_open = false;
                }
                Task::batch([self.restore_focus(), self.jump_to_commit(oid)])
            }
        };
        Task::batch([task, next])
    }

    pub(super) fn on_changes(&mut self, out: changes::Output) -> Task<Message> {
        match out {
            changes::Output::SetTree(enabled) => {
                self.settings.appearance.working_tree_dirs = enabled;
                self.save_settings();
                Task::none()
            }
            changes::Output::ShowDiff(source) => {
                if let Some(tab) = self.active_tab_mut() {
                    Self::stash_conflict(tab);
                }
                self.show_diff(source)
            }
            changes::Output::ResolveConflict(path) => self.open_conflict(path),
            changes::Output::Stage(paths) => self.queue_stage_files(paths, true),
            changes::Output::Unstage(paths) => self.queue_stage_files(paths, false),
            changes::Output::StageAll => {
                let record = Record::new(undo::index(self.changed_paths()));
                self.stage_op(
                    "stage all",
                    Some(record),
                    |r| async move { r.stage_all().await },
                )
            }
            changes::Output::UnstageAll => {
                let record = Record::new(undo::index(self.changed_paths()));
                self.stage_op("unstage all", Some(record), |r| async move {
                    r.unstage_all().await
                })
            }
            changes::Output::Discard { files, untracked } => {
                let staged = self.with_rename_sources(files);
                self.confirm_discard(Vec::new(), staged, untracked)
            }
            changes::Output::Menu { show, menu } => {
                // A right-clicked file shows its diff like a click.
                let shown = show.map_or_else(Task::none, |s| {
                    self.on_changes(changes::Output::ShowDiff(s))
                });
                let open = self.open_menu(menu.map(Message::Changes));
                Task::batch([shown, open])
            }
            changes::Output::ViewFile(path, group) => {
                let snap = self.active_tab().and_then(|tab| tab.snapshot.as_deref());
                let version = changes::preview_version(&path, group, snap);
                self.view_in_files(diff_view::Role::Local, path, version)
            }
            changes::Output::FileHistory(path) => self.open_file_history(path, None),
            changes::Output::Blame(path) => {
                let snap = self.active_tab().and_then(|tab| tab.snapshot.as_deref());
                let version = changes::blame_version(&path, snap);
                self.open_blame(path, version)
            }
            changes::Output::CopyPath(path) => self.copy_path(&path),
            changes::Output::Reveal(path) => self.reveal_worktree_path(path),
            changes::Output::OpenInEditor(path) => self.open_worktree_path_in_editor(path),
            changes::Output::StashFiles(paths) => {
                let label = match paths.as_slice() {
                    [one] => format!("stash {}", one.display()),
                    many => format!("stash {} files", many.len()),
                };
                let record = Record::new(undo::stash(paths.clone()));
                let opts = StashOptions {
                    message: None,
                    include_untracked: false,
                    keep_index: false,
                    paths,
                };
                self.op_recorded(label, OpKind::Generic, Some(record), move |r| async move {
                    r.stash_push(&opts).await
                })
            }
            changes::Output::Ignore(pattern) => {
                let label = format!("ignore {pattern}");
                let record = Record::new(undo::files(vec![".gitignore".into()]));
                self.op_recorded(label, OpKind::Generic, Some(record), move |r| async move {
                    r.ignore(&pattern).await
                })
            }
            changes::Output::TakeSide(path, side) => self.ask_take_side(path, side),
            changes::Output::MarkConflictResolved(path) => self.ask_mark_conflict_resolved(path),
        }
    }

    /// Asks before discarding work tree changes. Submodules are named
    /// apart: discarding one checks out its recorded commit (in it and its
    /// nested submodules), which also drops edits made inside it.
    fn confirm_discard(
        &mut self,
        tracked: Vec<std::path::PathBuf>,
        staged: Vec<std::path::PathBuf>,
        untracked: Vec<std::path::PathBuf>,
    ) -> Task<Message> {
        // Whether a copy fits is measured off the UI thread: an untracked
        // folder can hold thousands of files.
        let Some((repo, workdir)) = self
            .active_tab()
            .map(|t| (t.repo.id(), t.repo.cwd().to_path_buf()))
        else {
            return Task::none();
        };
        let workdir = Some(workdir);
        let files: Vec<_> = tracked
            .iter()
            .chain(&staged)
            .chain(&untracked)
            .cloned()
            .collect();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut saved = gf_git::Scope {
                        files,
                        ..gf_git::Scope::default()
                    };
                    workdir.is_some_and(|w| saved.expand_files(&w).is_ok())
                })
                .await
                .unwrap_or(false)
            },
            move |fits| Message::DiscardMeasured {
                repo,
                tracked: tracked.clone(),
                staged: staged.clone(),
                untracked: untracked.clone(),
                fits,
            },
        )
    }

    /// The discard confirmation, once [`Self::confirm_discard`] knows
    /// whether a copy can be kept for undo (`fits`).
    pub(super) fn show_discard(
        &mut self,
        repo: gf_core::model::RepoId,
        tracked: Vec<std::path::PathBuf>,
        staged: Vec<std::path::PathBuf>,
        untracked: Vec<std::path::PathBuf>,
        fits: bool,
    ) -> Task<Message> {
        // The confirmation acts on the active tab: not on another one the
        // user switched to while the size was measured.
        if self.active_tab().map(|t| t.repo.id()) != Some(repo) {
            return Task::none();
        }
        let is_submodule = |p: &std::path::PathBuf| {
            self.active_tab()
                .and_then(|t| t.snapshot.as_ref())
                .is_some_and(|s| s.submodules.iter().any(|m| &m.path == p))
        };
        let (subs, files): (Vec<_>, Vec<_>) = tracked.iter().cloned().partition(is_submodule);
        let (staged_subs, staged_files): (Vec<_>, Vec<_>) =
            staged.iter().cloned().partition(is_submodule);
        let subs = [subs, staged_subs.clone()].concat();
        let mut body = Vec::new();
        if !files.is_empty() {
            body.push(format!("Throw away unstaged changes in {}?", names(&files)));
        }
        if !subs.is_empty() {
            body.push(format!(
                "Put submodule {} back on the commit this repository records?",
                names(&subs)
            ));
            body.push(
                "Its checked-out commit (and those of submodules inside it) is switched back and edits to tracked files in it are thrown away; untracked files in it are kept."
                    .into(),
            );
        }
        if !staged_subs.is_empty() {
            body.push("A staged change of its commit goes back to HEAD's too.".into());
        }
        if !staged_files.is_empty() {
            body.push(format!(
                "Throw away all changes, staged and unstaged, in {}? Files new in the index are deleted.",
                names(&staged_files)
            ));
        }
        if !untracked.is_empty() {
            body.push(format!("Delete untracked {}?", names(&untracked)));
        }
        if !files.is_empty() {
            body.push("Staged changes are kept.".into());
        }
        // Discarded content is saved for undo unless there is too much.
        if !fits {
            body.push(
                "Too much to keep a copy of (over 64 MB or 5000 files): this can't be undone."
                    .into(),
            );
        } else if !subs.is_empty() {
            // Undo puts the submodule back on its commit, but no copy is
            // kept of the files inside it.
            body.push("Edits inside the submodule can't be brought back with undo.".into());
        }
        let confirm = Confirm::delete(
            "Discard changes",
            body,
            "Discard",
            Purpose::Discard {
                tracked,
                staged,
                untracked,
                saved: fits,
            },
        );
        self.confirm(if fits && subs.is_empty() {
            confirm.undoable()
        } else {
            confirm
        })
    }

    pub(super) fn on_diff(
        &mut self,
        role: diff_view::Role,
        out: diff_view::Output,
    ) -> Task<Message> {
        match out {
            diff_view::Output::SetTree(enabled) => {
                self.settings.appearance.history_file_dirs = enabled;
                self.save_settings();
                Task::none()
            }
            diff_view::Output::Apply {
                patches,
                action,
                description,
            } => {
                if action == Action::Discard {
                    self.confirm(
                        Confirm::delete(
                            "Discard changes",
                            vec![format!("{description} from the working tree?")],
                            "Discard",
                            Purpose::ApplyPatches {
                                patches,
                                action,
                                description,
                            },
                        )
                        .undoable(),
                    )
                } else {
                    self.apply_patches(patches, action, description)
                }
            }
            diff_view::Output::Highlight(file) => {
                let Some(tab) = self.active_tab() else {
                    return Task::none();
                };
                let id = tab.repo.id();
                tab.diff(role)
                    .highlight_file(file)
                    .map(move |done| Message::DiffFinished(id, role, done))
            }
            diff_view::Output::Comment(Ok(span)) => {
                let anchor = super::change_requests::anchor(&span);
                self.update(Message::Requests(
                    crate::features::change_requests::Message::CommentOn(anchor),
                ))
            }
            diff_view::Output::Comment(Err(why)) => {
                self.flash(NoteKind::Info, why);
                Task::none()
            }
            diff_view::Output::Copy { text, what } => self.copy_text(text, &what),
            diff_view::Output::Menu(menu) => self.open_menu(menu.map(super::diff_message(role))),
            diff_view::Output::DiscardSubmodule(path) => {
                self.confirm_discard(vec![path], Vec::new(), Vec::new())
            }
            diff_view::Output::ShowInFiles(path) => self.show_changed_in_files(path),
            diff_view::Output::ViewChanges {
                source,
                path,
                diff,
                file,
            } => {
                let (base, target, labels) = source.comparison_versions();
                let (version, before) = match diff.files.get(file) {
                    Some(entry) if entry.new_path.is_none() => (base, None),
                    Some(entry) => (target, entry.old_path.clone().map(|path| (path, base))),
                    None => (target, None),
                };
                let comparison = code_view::ComparisonRequest {
                    before,
                    labels,
                    prepare: Box::new(move |document, before| {
                        if let Some(entry) = diff.files.get(file) {
                            document.show_changes(entry, before);
                        }
                    }),
                };
                self.open_code_view(path, version, Some(comparison))
            }
            diff_view::Output::FileMenu { menu, highlight } => {
                let open = self.open_menu(menu.map(super::diff_message(role)));
                let load = highlight.map_or_else(Task::none, |i| {
                    self.on_diff(role, diff_view::Output::Highlight(i))
                });
                Task::batch([open, load])
            }
            diff_view::Output::FileAction(action) => match action {
                FileAction::View(path, version) => self.view_in_files(role, path, version),
                FileAction::Blame(path, rev) => self.open_blame(path, FileVersion::Revision(rev)),
                FileAction::History(path, rev) => self.open_file_history(path, Some(rev)),
                FileAction::CopyPath(path) => self.copy_path(&path),
                FileAction::Reveal(path) => self.reveal_worktree_path(path),
                FileAction::OpenInEditor(path) => self.open_worktree_path_in_editor(path),
            },
            diff_view::Output::Reload => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                match tab.diff(role).source().cloned() {
                    Some(source) => load_diff(tab, source),
                    None => Task::none(),
                }
            }
        }
    }

    pub(super) fn apply_patches(
        &mut self,
        patches: Vec<String>,
        action: Action,
        description: String,
    ) -> Task<Message> {
        let (cached, reverse) = action.apply_mode();
        // Partial staging changes the index entry, a partial discard the file.
        let record = self
            .active_tab()
            .and_then(|t| t.diff(t.code_view).current_path())
            .map(|p| {
                if action == Action::Discard {
                    // The dialog promised ⌘Z.
                    Record::new(undo::files(vec![p])).required()
                } else {
                    Record::new(undo::index(vec![p]))
                }
            });
        let apply = move |r: gf_git::Repository| async move {
            for p in patches {
                r.apply_patch(p, cached, reverse).await?;
            }
            Ok(())
        };
        if cached {
            self.stage_op(description, record, apply)
        } else {
            self.op_recorded(description, OpKind::Generic, record, apply)
        }
    }

    /// `commit` (or `commit --amend`) typed at the prompt with no message:
    /// git would wait for an editor gf has not got, so the message is
    /// written in the commit box. The working tree opens with the summary
    /// focused; `amend` brings the last message in unless something is
    /// typed there already.
    pub(super) fn commit_from_prompt(&mut self, amend: bool) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.show_code_view(diff_view::Role::Local);
        let recall = amend && tab.commit.is_empty();
        if amend {
            // Amend sits with the details.
            tab.commit.open_details();
        }
        let staged = tab.snapshot.as_ref().map_or(0, |s| s.staged_count());
        let note = if amend {
            "edit the message in the commit box, then Amend".to_owned()
        } else if staged == 0 {
            "stage files first (Space), then write the message — ⌘↩ commits".to_owned()
        } else {
            format!("write the message in the commit box — ⌘↩ commits {staged} staged")
        };
        self.flash(NoteKind::Info, note);
        let focus = operation::focus(commit_box::SUMMARY_ID);
        if recall {
            Task::batch([
                focus,
                self.update(Message::Commit(commit_box::Message::RecallLast)),
            ])
        } else {
            focus
        }
    }

    pub(super) fn on_commit(&mut self, out: commit_box::Output) -> Task<Message> {
        match out {
            commit_box::Output::Commit {
                message,
                amend: true,
            } => {
                let head = self
                    .active_tab()
                    .and_then(|t| t.snapshot.as_ref())
                    .and_then(|s| s.status.head.oid.as_ref())
                    .map_or_else(|| "HEAD".to_owned(), |o| o.short().to_owned());
                let what = if message.trim().is_empty() {
                    "with the staged changes added (message kept)"
                } else {
                    "with the staged changes and this message"
                };
                let mut body = vec![format!("Replace commit {head} with a new one {what}?")];
                if let Some(on) = self.head_on_remote() {
                    body.push(format!(
                        "⚠ It is already on {on}: publishing the new one needs a force push."
                    ));
                }
                self.confirm(Confirm::change(
                    "amend",
                    "Amend last commit",
                    body,
                    "Amend",
                    Purpose::Amend { message },
                ))
            }
            commit_box::Output::Commit { message, .. } => {
                let summary = message.lines().next().unwrap_or_default().to_owned();
                let record = Record::head(gf_git::HeadMode::Soft).with_message(message.clone());
                self.op_recorded(
                    format!("commit: {summary}"),
                    OpKind::Commit,
                    Some(record),
                    move |r| async move {
                        r.commit(&message, &CommitOptions::default())
                            .await
                            .map(|_| ())
                    },
                )
            }
            commit_box::Output::SetIdentity => self.identity_dialog(),
            commit_box::Output::LoadHeadMessage => {
                let Some(tab) = self.active_tab() else {
                    return Task::none();
                };
                let repo = tab.repo.clone();
                let id = repo.id();
                Task::perform(
                    async move { repo.head_message().await.ok().flatten() },
                    move |m| Message::AmendTextLoaded(id, m),
                )
            }
        }
    }

    pub(super) fn on_history(&mut self, out: history::Output) -> Task<Message> {
        match out {
            history::Output::Collapse => self.on_shortcut(Shortcut::ToggleHistory),
            history::Output::Drag(oid) => {
                // The commit picked up is selected, as a click would: a
                // press that slips past the drag threshold still shows
                // its changes, and the drag shows what it carries.
                let select = self.update(Message::History(history::Message::Select(oid.clone())));
                self.start_drag(super::drag::Dragged::Commit(oid));
                select
            }
            history::Output::ShowCommit(oid) => self.show_history_commit(oid),
            history::Output::Jump(oid) => self.jump_to_commit(oid),
            history::Output::ToggleAllBranches => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                tab.all_branches = !tab.all_branches;
                let id = tab.repo.id();
                let load = self.request_parts(id, Parts::HISTORY);
                Task::batch([load, self.focus_shown_history_search()])
            }
            history::Output::LoadMore => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                match tab.history.revision().map(str::to_owned) {
                    Some(revision) => load_history(tab, revision),
                    // Coalesces with a refresh already running.
                    None => {
                        let id = tab.repo.id();
                        self.request_parts(id, Parts::HISTORY)
                    }
                }
            }
            history::Output::RestoreFileHistory => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                // A file-history page still on its way must not land.
                tab.history_request = tab.history_request.wrapping_add(1);
                match tab.history.restore_file_history() {
                    Some(Some(revision)) => load_history(tab, revision),
                    _ => Task::none(),
                }
            }
            history::Output::BackToHead => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                tab.sidebar.clear_selection();
                tab.history.set_revision(None);
                self.focus_shown_history_search()
            }
            history::Output::NewBranchAt(oid) => {
                self.new_branch_dialog(Some(oid.to_string()), true)
            }
            history::Output::NewTagAt(oid) => self.new_tag_dialog(Some(oid.to_string())),
            history::Output::CheckoutDetached(_) if self.checkout_pending() => Task::none(),
            history::Output::CheckoutDetached(oid) => {
                let mut body = vec![
                    format!(
                        "Switch to {} without a branch (detached HEAD)?",
                        oid.short()
                    ),
                    "Your files change to that commit. Good for looking around;".into(),
                    "to keep new commits, create a branch.".into(),
                ];
                let key = match self.leaves_worktree_branch() {
                    Some(leaves) => {
                        body.insert(0, leaves);
                        super::checkout::WORKTREE_CHECKOUT
                    }
                    None => "checkout",
                };
                self.confirm(Confirm::change(
                    key,
                    "Check out commit",
                    body,
                    "Check out",
                    Purpose::CheckoutDetached(oid.to_string()),
                ))
            }
            history::Output::Act(action, oid) => self.on_commit_action(action, oid),
            history::Output::ShowRange(commits) => self.show_range(commits),
            history::Output::Menu { show, commit, menu } => {
                let mut menu = menu.map(Message::History);
                if self.active_jira().is_some()
                    && let Some(id) = commit
                    && let Some(tab) = self.active_tab()
                    && let Some(snapshot) = &tab.snapshot
                    && let Some(commit) = tab.history.menu_commit(snapshot, &id)
                {
                    self.add_jira_items(&mut menu, [commit.summary.as_str(), commit.body.as_str()]);
                }
                let show = show.map_or_else(Task::none, |oid| self.show_history_commit(oid));
                let open = self.open_menu(menu);
                Task::batch([show, open])
            }
            history::Output::Batch(action, commits) => self.on_batch(action, commits),
            history::Output::CopyId(oid) => {
                self.flash(NoteKind::Info, format!("copied {}", oid.short()));
                iced::clipboard::write(oid.to_string())
            }
        }
    }

    /// Points the history at `rev` (`None`: every branch). `keep_shell`
    /// leaves a maximized shell where it is: the history is ready for when
    /// they leave it, but the pick alone must not take the shell away.
    pub(super) fn show_revision(&mut self, rev: Option<String>, keep_shell: bool) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        // A branch/tag's history is only visible in HISTORY mode.
        if !(keep_shell && tab.terminal.tab_selected()) {
            tab.show_code_view(diff_view::Role::Commit);
        }
        tab.history.set_revision(rev.clone());
        let task = rev.map_or_else(Task::none, |r| load_history(tab, r));
        self.expand_history();
        task
    }

    pub(super) fn on_sidebar(&mut self, out: sidebar::Output) -> Task<Message> {
        match out {
            sidebar::Output::ShowRevision(rev) => self.show_revision(rev, false),
            sidebar::Output::ShowStash(s) => self.show_diff(DiffSource::Stash {
                index: s.index,
                id: s.id,
            }),
            sidebar::Output::Menu { show, mut menu } => {
                if self.checkout_pending() {
                    menu.entries.retain(|entry| {
                        !matches!(
                            entry,
                            crate::features::context_menu::Entry::Item {
                                on: sidebar::Message::Act(sidebar::Action::Checkout),
                                ..
                            }
                        )
                    });
                }
                // A right-clicked item gets its history/diff like a click.
                let shown = match show {
                    Some(sidebar::Selection::Ref(r)) => {
                        self.on_sidebar(sidebar::Output::ShowRevision(Some(r)))
                    }
                    Some(sidebar::Selection::Stash(i)) => {
                        let stash = self
                            .active_tab()
                            .and_then(|t| t.snapshot.as_ref())
                            .and_then(|s| s.stashes.iter().find(|s| s.index == i).cloned());
                        stash.map_or_else(Task::none, |s| {
                            self.on_sidebar(sidebar::Output::ShowStash(s))
                        })
                    }
                    _ => Task::none(),
                };
                let mut menu = menu.map(Message::Sidebar);
                if let Some(branch) = self.active_tab().and_then(|tab| tab.sidebar.menu_branch()) {
                    self.add_jira_items(&mut menu, [branch]);
                }
                let open = self.open_menu(menu);
                Task::batch([shown, open])
            }
            sidebar::Output::NewBranch { from, branch_here } => {
                self.new_branch_dialog(from, branch_here)
            }
            sidebar::Output::NewTag => self.new_tag_dialog(None),
            sidebar::Output::NewStash => self.stash_dialog(),
            sidebar::Output::Checkout(b) => self.checkout(b),
            sidebar::Output::RenameBranch(name) => self.open_dialog(
                crate::features::dialog::Dialog::confirm(
                    "Rename branch",
                    vec![format!("New name for `{name}`:")],
                    "Rename",
                    Purpose::RenameBranch { old: name.clone() },
                )
                .field("name", name, "new-name"),
            ),
            sidebar::Output::DeleteBranches(branches) => self.delete_branches_dialog(&branches),
            sidebar::Output::PushBranch(b) => self.push_branch(&b),
            sidebar::Output::DeleteTag(name) => self.confirm(
                Confirm::delete(
                    "Delete tag",
                    self.delete_tag_body(&name),
                    "Delete",
                    Purpose::DeleteTag(name),
                )
                .undoable(),
            ),
            sidebar::Output::PushTag(name) => {
                if !self.has_remote() {
                    return self.no_remote("push tag");
                }
                let remote = self.default_remote();
                self.confirm(Confirm::change(
                    "push-tag",
                    "Push tag",
                    vec![format!(
                        "Publish tag `{name}` to `{remote}`? Others will see it."
                    )],
                    "Push",
                    Purpose::PushTag { remote, name },
                ))
            }
            sidebar::Output::StashApply(i) => self.confirm(Confirm::change(
                "stash-apply",
                "Apply stash",
                vec![
                    format!("Apply stash@{{{i}}} to your working tree?"),
                    "The stash stays in the list. Conflicting files are left for you to resolve."
                        .into(),
                ],
                "Apply",
                Purpose::StashApply(i),
            )),
            sidebar::Output::StashPop(i) => self.confirm(Confirm::change(
                "stash-pop",
                "Pop stash",
                vec![
                    format!(
                        "Apply stash@{{{i}}} to your working tree and remove it from the list?"
                    ),
                    "If applying conflicts, the stash is kept.".into(),
                ],
                "Pop",
                Purpose::StashPop(i),
            )),
            sidebar::Output::OpenRepo(path) => {
                let root = self.active_tab().map(|t| t.repo.cwd().to_path_buf());
                // Submodule paths are relative to the superproject.
                let full = match root {
                    Some(r) if path.is_relative() => r.join(path),
                    _ => path,
                };
                self.update(Message::Open(full))
            }
            sidebar::Output::UpdateSubmodules => self.confirm(Confirm::change(
                "submodule-update",
                "Update submodules",
                vec![
                    "Check out every submodule at the commit this repository records?".into(),
                    "Uninitialized ones are fetched; local changes inside them may be overwritten."
                        .into(),
                ],
                "Update",
                Purpose::UpdateSubmodules,
            )),
            sidebar::Output::TrackLfs => self.open_dialog(
                crate::features::dialog::Dialog::confirm(
                    "Track with LFS",
                    vec!["Store matching files in Git LFS (edits .gitattributes):".into()],
                    "Track",
                    Purpose::TrackLfs,
                )
                .field("pattern", "", "*.psd"),
            ),
            sidebar::Output::UntrackLfs(pattern) => self.confirm(Confirm::change(
                "lfs-untrack",
                "Stop tracking with LFS",
                vec![
                    format!("Stop storing `{pattern}` in LFS (edits .gitattributes)?"),
                    "Files already committed stay in LFS history.".into(),
                ],
                "Untrack",
                Purpose::UntrackLfs(pattern),
            )),
            sidebar::Output::LfsPull => self.confirm(Confirm::change(
                "lfs-pull",
                "LFS pull",
                vec!["Download LFS file contents for the current checkout?".into()],
                "Pull",
                Purpose::LfsPull,
            )),
            sidebar::Output::Merge(branch) => self.ask_merge(branch),
            sidebar::Output::RebaseOnto(onto) => self.ask_rebase_onto(onto),
            sidebar::Output::Compare(branch) => self.show_compare(&branch),
            sidebar::Output::WorkHistory(branch) => self.show_work_history(branch),
            sidebar::Output::NewWorktree(of) => self.new_worktree_dialog(Some(of)),
            sidebar::Output::OpenWorktree(path) => self.go_to_worktree(path),
            sidebar::Output::CopyName(name) => self.copy_text(name.clone(), &name),
            sidebar::Output::SectionMenu(menu) => self.open_menu(menu.map(Message::Sidebar)),
            sidebar::Output::Fetch(None) => self.on_toolbar(toolbar::Message::Fetch),
            sidebar::Output::Fetch(Some(remote)) => {
                self.sync_op(
                    format!("fetch {remote}"),
                    OpKind::Fetch,
                    |r, opts| async move {
                        r.fetch(Some(&remote), opts).await?;
                        // As for fetching all: the tags push compares with.
                        if let Err(e) = r.record_remote_tags(&remote).await {
                            tracing::warn!(%remote, error = %e, "could not list remote tags");
                        }
                        Ok(())
                    },
                )
            }
            sidebar::Output::Collapse => self.on_shortcut(Shortcut::ToggleRefs),
            sidebar::Output::Drag(branch) => {
                self.start_drag(super::drag::Dragged::Branch(branch));
                Task::none()
            }
            sidebar::Output::DropHover(over) => {
                self.drop_hover(over);
                Task::none()
            }
            sidebar::Output::StashDrop(i) => self.confirm(
                Confirm::delete(
                    "Drop stash",
                    vec![format!("Delete stash@{{{i}}} and the changes in it?")],
                    "Drop",
                    Purpose::StashDrop(i),
                )
                .undoable(),
            ),
        }
    }

    pub(super) fn on_toolbar(&mut self, m: toolbar::Message) -> Task<Message> {
        match m {
            toolbar::Message::Fetch => {
                self.sync_op("fetch all remotes", OpKind::Fetch, |r, opts| async move {
                    r.fetch(None, opts).await?;
                    // Which tags each remote has: what push compares with.
                    // Only a count depends on it, so a failure is logged.
                    // The fetch itself succeeded: nothing here fails it.
                    for remote in r.remotes().await.unwrap_or_default() {
                        if let Err(e) = r.record_remote_tags(&remote.name).await {
                            tracing::warn!(remote = %remote.name, error = %e, "could not list remote tags");
                        }
                    }
                    Ok(())
                })
            }
            toolbar::Message::Pull => {
                let upstream = self.active_tab().and_then(|tab| {
                    let head = &tab.snapshot.as_ref()?.status.head;
                    head.upstream.as_ref()?;
                    Some(tab.repo.id())
                });
                let Some(repo) = upstream else {
                    self.flash(
                        NoteKind::Error,
                        "this branch has no upstream — push it first to publish it",
                    );
                    return Task::none();
                };
                // Git fetches fresh refs before checking for a fast-forward.
                // A stale ahead/behind count can't authorize a merge or rebase.
                self.confirm(
                    Confirm::change(
                        "pull",
                        "Pull",
                        Vec::new(),
                        "Pull",
                        Purpose::Pull {
                            repo,
                            mode: PullMode::FastForwardOnly,
                        },
                    )
                    .skip_if(true),
                )
            }
            toolbar::Message::Push => {
                let head = self
                    .active_tab()
                    .and_then(|t| t.snapshot.as_ref())
                    .and_then(|s| s.head_branch().cloned());
                match head {
                    Some(b) => self.push_branch(&b),
                    None => {
                        self.flash(
                            NoteKind::Error,
                            "HEAD is detached — create a branch to push",
                        );
                        Task::none()
                    }
                }
            }
            toolbar::Message::Stash => self.stash_dialog(),
            toolbar::Message::Cancel => self.on_shortcut(Shortcut::Escape),
        }
    }

    pub(super) fn pull(&mut self, repo: gf_core::model::RepoId, mode: PullMode) -> Task<Message> {
        if !self.active_tab().is_some_and(|tab| tab.repo.id() == repo) {
            return self.restore_focus();
        }
        self.sync_op("pull", OpKind::Pull(mode), move |r, opts| async move {
            r.pull(mode, opts).await
        })
    }

    pub(super) fn push_branch(&mut self, b: &Branch) -> Task<Message> {
        if b.name.kind() != RefKind::LocalBranch {
            return Task::none();
        }
        let Some(repo) = self.active_tab().map(|tab| tab.repo.id()) else {
            return Task::none();
        };
        let branch = b.name.short().to_owned();
        if b.upstream.is_none() {
            if !self.has_remote() {
                return self.no_remote("publish");
            }
            let remote = self.default_remote();
            return self.open_dialog(
                crate::features::dialog::Dialog::confirm(
                    "Publish branch",
                    vec![
                        format!("`{branch}` is not on any remote yet."),
                        "Push it and track it as upstream:".into(),
                    ],
                    "Publish",
                    Purpose::Publish {
                        branch,
                        tags: self.pending_tags(),
                    },
                )
                .field("remote", remote, "origin"),
            );
        }
        let Some(upstream) = &b.upstream else {
            return Task::none();
        };
        let up = upstream.name.short();
        let ahead = upstream.ahead;
        // `git push` alone pushes the checked-out branch; any other branch
        // needs its remote and name spelled out.
        let to = (!b.is_head).then(|| self.push_target(b)).flatten();
        // Tags go with the checked-out branch, as the toolbar counts them.
        let tags = b.is_head.then(|| self.pending_tags()).flatten();
        if !b.is_head && to.is_none() {
            return self.show_failure(
                "push",
                "The branch's upstream could not be mapped to a remote destination.",
            );
        }
        let warning = if upstream.gone {
            Some(format!(
                "The last fetch did not find `{up}`. Pushing may recreate it."
            ))
        } else if upstream.behind > 0 {
            Some(format!(
                "`{up}` has {} commit(s) that `{branch}` does not have. Push may be rejected. Pull first to integrate them.",
                upstream.behind
            ))
        } else {
            None
        };
        let quiet = warning.is_none();
        let mut body: Vec<_> = warning.into_iter().collect();
        body.push(if upstream.gone {
            // Nothing to count against.
            format!("Send `{branch}` to `{up}`.")
        } else {
            format!("Send {ahead} commit(s) from `{branch}` to `{up}`.")
        });
        if let Some(t) = &tags {
            body.push(format!(
                "Also send {} new tag(s) to `{}`.",
                t.names.len(),
                t.remote
            ));
        }
        self.confirm(
            Confirm::change(
                "push",
                "Review push",
                body,
                "Push",
                Purpose::Push {
                    repo,
                    branch,
                    to,
                    tags,
                    allow_configured_rewrites: false,
                },
            )
            .always()
            .skip_if(quiet),
        )
    }

    /// Remote and refspec of `b`'s upstream, when it is on a remote.
    fn push_target(&self, b: &Branch) -> Option<super::PushTo> {
        let up = b.upstream.as_ref()?;
        if up.name.kind() != RefKind::RemoteBranch {
            return None;
        }
        let short = up.name.short();
        let remotes = &self.active_tab()?.snapshot.as_ref()?.remotes;
        // Remote names may contain `/`: match the configured ones first.
        let (remote, branch) = remotes
            .iter()
            .filter_map(|r| {
                short
                    .strip_prefix(r.name.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .map(|branch| (r.name.as_str(), branch))
            })
            .max_by_key(|(remote, _)| remote.len())
            .or_else(|| short.split_once('/'))?;
        Some(super::PushTo {
            remote: remote.to_owned(),
            refspec: format!("{}:{branch}", b.name.short()),
        })
    }

    /// Local tags the push remote does not have; `None` when there are
    /// none or gf does not know that remote's tags.
    fn pending_tags(&self) -> Option<crate::repo_tab::PendingTags> {
        self.active_tab()?
            .snapshot
            .as_ref()?
            .pending_tags
            .clone()
            .filter(|t| !t.names.is_empty())
    }

    /// ⌘C: the selected lines of the diff on screen (nothing selected:
    /// nothing copied, so a text field's own ⌘C is never overwritten).
    pub(super) fn copy_diff_selection(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        match tab
            .git_view()
            .and_then(|role| tab.diff(role).selected_text())
        {
            Some((text, what)) => self.copy_text(text, &what),
            None => Task::none(),
        }
    }

    pub(super) fn copy_path(&mut self, path: &std::path::Path) -> Task<Message> {
        let text = path.display().to_string();
        self.flash(NoteKind::Info, format!("copied {text}"));
        iced::clipboard::write(text)
    }

    pub(super) fn open_worktree_path_in_editor(
        &mut self,
        path: std::path::PathBuf,
    ) -> Task<Message> {
        match self.active_tab().map(|tab| tab.repo.cwd().join(path)) {
            Some(abs) => self.open_in_editor(abs),
            None => Task::none(),
        }
    }

    /// Turns the panel to WORKTREES and goes to the tree at `path` as a
    /// click on its card does: its tab comes up, or a new one opens.
    fn go_to_worktree(&mut self, path: std::path::PathBuf) -> Task<Message> {
        use crate::features::worktrees::{Message as Trees, RefsMode};
        let mode = self.update(Message::RefsMode(RefsMode::Worktrees));
        // Before the click: the tab it goes to takes this list's scroll.
        let tokens = &self.tokens;
        let reveal = self
            .tabs
            .get_mut(self.active)
            .map_or_else(Task::none, |tab| tab.worktrees.reveal_card(&path, tokens));
        // A tab opened for it starts without a list.
        self.worktree_reveal = Some(path.clone()).filter(|p| self.tab_index(p).is_none());
        self.worktree_shown = None;
        let go = self.update(Message::Worktrees(Trees::Click(path)));
        self.worktree_shown = Some(std::time::Instant::now());
        Task::batch([mode, go, reveal])
    }

    pub(super) fn reveal_worktree_path(&self, path: std::path::PathBuf) -> Task<Message> {
        let Some(abs) = self.active_tab().map(|tab| tab.repo.cwd().join(path)) else {
            return Task::none();
        };
        super::repo_tabs::reveal(abs)
    }

    pub(super) fn copy_text(&mut self, text: String, what: &str) -> Task<Message> {
        self.flash(NoteKind::Info, format!("copied {what}"));
        iced::clipboard::write(text)
    }

    /// Whether the active repository has any remote configured.
    pub(super) fn has_remote(&self) -> bool {
        self.active_tab()
            .and_then(|t| t.snapshot.as_ref())
            .is_some_and(|s| !s.remotes.is_empty())
    }

    /// Where HEAD's commit is known to be on a remote (`` `origin/main` ``
    /// or "a remote"), `None` when it is not, or gf cannot tell. Dialogs say
    /// a commit was pushed only when this knows it.
    pub(super) fn head_on_remote(&self) -> Option<String> {
        let snap = self.active_tab()?.snapshot.as_ref()?;
        head_on_remote(snap)
    }

    /// Delete-tag text: a local delete never touches a remote, so it is
    /// mentioned only when there is one (gf does not know which tags it has).
    fn delete_tag_body(&self, name: &str) -> Vec<String> {
        let mut body = vec![format!("Delete local tag `{name}`?")];
        if self.has_remote() {
            body.push(format!(
                "Remotes are not changed: if you pushed it to `{}`, it stays there.",
                self.default_remote()
            ));
        }
        body
    }

    /// `what` needs a remote and there is none: say so instead of offering
    /// a remote that does not exist.
    fn no_remote(&mut self, what: &str) -> Task<Message> {
        self.flash(
            NoteKind::Info,
            format!("{what}: no remote yet — add one with `remote add origin <url>`"),
        );
        Task::none()
    }

    /// First configured remote, preferring `origin`.
    pub(super) fn default_remote(&self) -> String {
        let remotes = self
            .active_tab()
            .and_then(|t| t.snapshot.as_ref())
            .map(|s| &s.remotes);
        remotes
            .and_then(|r| r.iter().find(|r| r.name == "origin").or_else(|| r.first()))
            .map_or_else(|| "origin".to_owned(), |r| r.name.clone())
    }
}

/// `a.txt` or `a.txt and 2 more`.
pub(super) fn names(paths: &[std::path::PathBuf]) -> String {
    match paths {
        [] => "nothing".into(),
        [one] => one.display().to_string(),
        [first, rest @ ..] => format!("{} and {} more", first.display(), rest.len()),
    }
}

/// Lets `StashOptions` be built by the dialog module.
pub(super) fn stash_options(
    message: String,
    include_untracked: bool,
    keep_index: bool,
) -> StashOptions {
    StashOptions {
        message: (!message.is_empty()).then_some(message),
        include_untracked,
        keep_index,
        paths: Vec::new(),
    }
}

/// Where HEAD's commit is known to be on a remote: on its upstream when
/// the branch is not ahead of it, or on some remote when nothing is left to
/// publish. `None` without remotes, before the first commit, or when HEAD
/// has commits no remote has.
fn head_on_remote(snap: &crate::repo_tab::Snapshot) -> Option<String> {
    let head = &snap.status.head;
    if snap.remotes.is_empty() || head.oid.is_none() {
        return None;
    }
    match (head.tracked(), snap.unpublished) {
        (Some(up), _) if head.ahead == 0 => Some(format!("`{up}`")),
        (None, Some(0)) => Some("a remote".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_counts_as_pushed_only_when_known() {
        use crate::repo_tab::Snapshot;
        use gf_core::model::Remote;
        let mut snap = Snapshot::default();
        snap.status.head.oid = Some("a".repeat(40).parse().expect("oid"));
        snap.unpublished = Some(0);
        assert_eq!(head_on_remote(&snap), None, "no remote: never pushed");

        snap.remotes = vec![Remote {
            name: "origin".into(),
            fetch_refspecs: Vec::new(),
            fetch_url: "https://example.com/r.git".into(),
            push_url: None,
        }];
        assert_eq!(head_on_remote(&snap).as_deref(), Some("a remote"));
        snap.unpublished = Some(2);
        assert_eq!(head_on_remote(&snap), None, "HEAD is not on any remote");

        snap.unpublished = None;
        snap.status.head.upstream = Some("origin/main".into());
        assert_eq!(head_on_remote(&snap).as_deref(), Some("`origin/main`"));
        snap.status.head.upstream_gone = true;
        assert_eq!(head_on_remote(&snap), None, "never pushed there");
        snap.status.head.upstream_gone = false;
        snap.status.head.ahead = 1;
        assert_eq!(head_on_remote(&snap), None, "HEAD is ahead of it");
    }
}
