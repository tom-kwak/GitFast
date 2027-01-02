//! Dialogs: input dialogs (new branch, tag, stash…) and the shared
//! confirmation used before every delete or change.
//!
//! # Confirming an action (reuse this for every new feature)
//!
//! ```ignore
//! self.confirm(
//!     Confirm::change("pull", "Pull", vec!["…what will happen…".into()], "Pull", purpose)
//! )
//! ```
//!
//! - [`Confirm::delete`] for anything that removes data: red, Enter does not
//!   confirm, never skippable.
//! - [`Confirm::change`] for anything that changes the working tree, HEAD or
//!   a remote: yellow, Enter confirms, and the user may tick "don't ask
//!   again" for that key (stored in settings, `:confirm reset` restores).
//!
//! The action itself is a [`Purpose`] variant, run by [`App::run_purpose`]
//! once confirmed (or immediately when the user chose not to be asked).

use std::path::PathBuf;

use gf_git::{PullMode, PushOptions};
use iced::Task;
use iced::widget::operation;

use super::ops::{Changes, Record};
use super::outputs::{names, stash_options};
use super::{App, Message, OpKind};
use crate::features::command_log::NoteKind;
use crate::features::dialog::{Dialog, FIRST_FIELD_ID, Outcome, Severity, Suggestion};
use crate::features::diff_view::Action;
use crate::repo_tab::PendingTags;
use crate::undo;

/// What a dialog is for; carried through the dialog and acted on at submit.
#[derive(Debug, Clone)]
pub enum Purpose {
    Discard {
        tracked: Vec<PathBuf>,
        /// Index and work tree go back to HEAD.
        staged: Vec<PathBuf>,
        untracked: Vec<PathBuf>,
        /// The dialog promised ⌘Z: refuse to run without a saved copy.
        saved: bool,
    },
    ApplyPatches {
        patches: Vec<String>,
        action: Action,
        description: String,
    },
    NewBranch {
        /// The commit or tag it was asked for, offered beside HEAD.
        at: Option<String>,
        /// The branch picked to start at (short name); `None` with `at`
        /// also `None` is HEAD.
        start: Option<String>,
        /// Branches it can start at, by full name.
        starts: Vec<String>,
        /// What the start field says for HEAD.
        head: String,
        unborn: bool,
    },
    RenameBranch {
        old: String,
    },
    DeleteBranches(super::branch_delete::BranchDeletion),
    NewTag {
        at: Option<String>,
    },
    DeleteTag(String),
    Stash,
    StashDrop(usize),
    Publish {
        branch: String,
        /// Tags the remote does not have, sent along to that remote.
        tags: Option<PendingTags>,
    },
    ForcePush {
        branch: Option<String>,
        to: Option<super::PushTo>,
    },
    PullStrategy(gf_core::model::RepoId),
    /// Create `name` and switch this worktree to it, once asked (see
    /// `App::start_branch`). Check: only create it.
    StartBranch {
        name: String,
        from: Option<String>,
    },
    CheckoutDetached(String),
    /// Go to the tab of the worktree that has a branch checked out.
    OpenWorktreeTab(PathBuf),
    /// Close the terminal card with this id, stopping what runs in it.
    CloseTerminal(u64),
    /// Close every terminal of this repository's tab.
    CloseTerminals(gf_core::model::RepoId),
    /// Close this repository's tab, stopping what runs in its terminals.
    CloseTab(gf_core::model::RepoId),
    /// Close these tabs at once (a project, or a tab menu's other projects / to the right).
    CloseTabs(Vec<gf_core::model::RepoId>),
    /// Quit gf, stopping what still runs (and start the installed
    /// update, when that was asked for: `App::restart_into`).
    Quit,
    /// Download the newer gf the status line offers and put it in place.
    UpdateApp,
    /// Open a release's page (this copy cannot update itself).
    OpenReleasePage(String),
    /// Put gf's hook and MCP server into this agent's settings (`true`), or
    /// take them out.
    AgentHook(&'static str, bool),
    /// Connect those of these agents whose check is ticked.
    ConnectAgents(Vec<&'static str>),
    /// A linked tree asked for its base: look at it detached (`rev`), or
    /// with the check ticked, go to the main tree's tab.
    LinkedBase {
        rev: String,
        main: Option<PathBuf>,
    },
    Checkout {
        target: String,
        name: String,
        remote: bool,
        /// Stash the changes first, as left on this branch ("stash, then
        /// switch"); `None` takes them along.
        leave_from: Option<String>,
        /// Changed files that keep them from coming along (`l` lists them).
        blocked: Vec<PathBuf>,
    },
    StashApply(usize),
    StashPop(usize),
    Pull {
        repo: gf_core::model::RepoId,
        mode: PullMode,
    },
    Push {
        repo: gf_core::model::RepoId,
        branch: String,
        /// Set for a branch that is not checked out.
        to: Option<super::PushTo>,
        /// Tags the remote does not have, sent along (checked-out branch).
        tags: Option<PendingTags>,
        allow_configured_rewrites: bool,
    },
    PushTag {
        remote: String,
        name: String,
    },
    Amend {
        message: String,
    },
    Merge {
        branch: String,
    },
    RebaseOnto {
        onto: String,
    },
    /// Oldest first.
    CherryPick(Vec<gf_core::model::Oid>),
    /// Newest first.
    Revert(Vec<gf_core::model::Oid>),
    RebaseInteractive {
        repo: gf_core::model::RepoId,
        base: gf_core::model::Oid,
        items: Vec<gf_git::TodoItem>,
    },
    BisectStart {
        good: gf_core::model::Oid,
    },
    /// Move the current branch to `to`; the mode comes from the dialog's
    /// choice (see [`RESET_MODES`]).
    Reset {
        to: gf_core::model::Oid,
        mode: gf_git::ResetMode,
    },
    BisectReset,
    /// Meld `ids` (newest first) into one commit. Values: summary, details;
    /// check 0 (when offered): stash uncommitted changes around it.
    Squash {
        repo: gf_core::model::RepoId,
        ids: Vec<gf_core::model::Oid>,
    },
    /// A failure report was dismissed; nothing to run.
    Failure,
    /// Fields: server, user name, token (see `App::login_dialog`); then
    /// run the push/pull/fetch the server refused, if any. `updating`:
    /// the account whose token is replaced (its server and user stay).
    LogIn {
        retry: Option<Box<super::settings::Retry>>,
        updating: Option<gf_hosting::Account>,
        /// The service picked beside the server (set on submit).
        service: Option<gf_hosting::ProviderKind>,
    },
    /// Fetch all remotes of the active tab (a retry after logging in).
    Fetch,
    /// Fetch a pull or merge request's branch, then switch to it.
    CheckOutRequest(crate::features::change_requests::Bring),
    /// Go on with a request's local branch though it has diverged.
    UseRequest(String, gf_core::model::Oid),
    /// Send this to a request of the repository. Fields: the values of
    /// `keys`.
    WriteRequest {
        repo: gf_core::model::RepoId,
        number: gf_hosting::model::ChangeNumber,
        write: Box<crate::features::change_requests::Write>,
        keys: Vec<String>,
    },
    /// Run a git command typed at the prompt (a retry after logging in).
    RunGit(super::prompt_commands::GitInvocation),
    /// Fields: URL, folder. Clone it there, then open it.
    Clone,
    /// Save the hosting service picked for `host` (the option chosen).
    SetService {
        host: String,
        service: Option<gf_hosting::ProviderKind>,
    },
    /// Forget the login (`settings.accounts`) in git's credential helper.
    LogOut(gf_hosting::Account),
    /// Set git's global `credential.helper` so logins can be kept.
    UseCredentialHelper {
        helper: String,
        /// The login that failed for want of one, made once it is set.
        then: Option<Box<super::settings::PendingLogin>>,
    },
    /// Field: one of the TOOLS settings (Settings → Git).
    SetTool(super::settings::Tool),
    SetJira(std::path::PathBuf),
    DisableJira(std::path::PathBuf),
    /// Take this session of agent `key` off the list of the tree at `path`,
    /// then show the list again where it was (`None`: centered).
    ForgetAgentSession {
        path: std::path::PathBuf,
        key: &'static str,
        session: String,
        at: Option<iced::Point>,
    },
    /// Continue this session of agent `key` in a shell of the tree at `path`.
    /// Continue a session whose role could not be prepared, without that.
    ResumeWithoutRole(super::agent_roles::Resume),
    /// Drop the edits to a role in Settings.
    DiscardRole(crate::features::settings_view::roles::Pick),
    DeleteRole(String),
    ResumeAgentSession {
        path: std::path::PathBuf,
        key: &'static str,
        session: String,
        cwd: std::path::PathBuf,
    },
    /// Fields: name, email; set as git's global `user.name`/`user.email`.
    SetIdentity,
    SkipOperation,
    AbortOperation,
    /// Undo (or redo) the next step; the check box stashes first.
    Undo {
        redo: bool,
        /// "Undo anyway": overwrite what changed since the step.
        force: bool,
    },
    DiscardConflictDraft(PathBuf),
    RestartConflict,
    RestoreConflict(PathBuf),
    /// Drop the unsaved edits in the file viewer and go there.
    DiscardEdits(super::edit_file::Viewer, crate::features::code_view::Leave),
    /// Leave a file with unsaved edits: save them first, or give them up.
    LeaveEdits {
        at: super::edit_file::Viewer,
        leave: crate::features::code_view::Leave,
        save: bool,
    },
    TakeSide(PathBuf, gf_git::Side),
    /// Load the history down to a far commit, then show it.
    RevealCommit {
        oid: gf_core::model::Oid,
        at: super::reveal::Located,
    },
    /// Reveal a search result after confirming the longer load.
    RevealSearchCommit {
        id: gf_core::model::RepoId,
        generation: u64,
        oid: gf_core::model::Oid,
        rows: usize,
    },
    MarkResolved(PathBuf),
    /// Fields: branch, where a new one starts (`head`, what the field says
    /// for HEAD, or one of `starts`), folder (empty: `root/<branch>`).
    /// `start` is what was picked (`None`: HEAD), filled in on submit.
    /// `root`: one folder for all the
    /// repository's trees (see [`worktrees_root`]). Check: open it in a
    /// tab. A branch in
    /// `existing` (local, or a remote's) is checked out, not created; one
    /// in `checked_out` is refused (git allows a branch in one tree only).
    AddWorktree {
        root: PathBuf,
        start: Option<String>,
        starts: Vec<String>,
        head: String,
        existing: Vec<String>,
        checked_out: Vec<String>,
    },
    /// `force` drops the uncommitted changes the dialog told about.
    RemoveWorktree {
        path: PathBuf,
        force: bool,
    },
    LockWorktree(PathBuf, bool),
    PruneWorktrees,
    /// Merge `branch` into its base, checked out in the tree at `into`
    /// (`real`: resolved). Checks: always a merge commit; then remove
    /// `clean` (offered only when there is one).
    MergeIntoBase {
        branch: String,
        into: PathBuf,
        real: Option<PathBuf>,
        clean: Option<super::worktree_ops::CleanAfterMerge>,
    },
    /// Bring the base's new commits into a tree's branch. Check: rebase
    /// instead of merge.
    UpdateFromBase(super::worktree_ops::UpdateFromBase),
    /// Field: the local branch `branch` goes back into; empty forgets it
    /// (it is guessed again). `local`: the branches that can be.
    SetBranchBase {
        branch: String,
        local: Vec<String>,
    },
    /// Trees merged into `base` and their branches. Check: delete the
    /// branches too.
    CleanupWorktrees {
        base: String,
        trees: Vec<(PathBuf, Option<String>)>,
    },
    UpdateSubmodules,
    TrackLfs,
    UntrackLfs(String),
    LfsPull,
}

/// A "don't ask again" key as Settings and `:confirm` name it.
pub(crate) fn confirm_label(key: &str) -> String {
    let label = match key {
        "agent-hook" => "connecting or disconnecting an AI agent",
        "agent-messages" => "connecting AI agents",
        "amend" => "amending the last commit",
        "bisect" => "starting a bisect",
        "bisect-reset" => "ending a bisect",
        "cherry-pick" => "cherry-picking commits",
        "conflict-start-over" => "starting a conflicted file over",
        "credential-helper" => "letting Git save logins",
        "forget-agent-session" => "removing an agent session from the list",
        "lfs-pull" => "downloading LFS files",
        "lfs-untrack" => "stopping LFS tracking",
        "linked-base" => "switching a worktree to its base branch",
        "merge" => "merging a branch",
        "pull" => "pulling",
        "pull-autostash" => "stashing your changes to pull",
        "pull-strategy" => "choosing how to pull a diverged branch",
        "push" => "pushing",
        "push-tag" => "pushing a tag",
        "rebase" => "rebasing a branch",
        "rebase-interactive" => "rewriting history",
        "request-checkout" => "checking out a pull / merge request",
        "request-diverged" => "switching to a request branch that diverged",
        "resolve" => "marking a conflict resolved",
        "resume-outside-session" => "continuing a session that was used outside gf",
        "resume-without-role" => "continuing an agent without its role",
        "revert" => "reverting commits",
        "stash-apply" => "applying a stash",
        "stash-pop" => "popping a stash",
        "submodule-update" => "updating submodules",
        "take-whole-file" => "taking one side of a conflicted file",
        "undo" => "undoing",
        "update" => "updating gf",
        "update-from-base" => "updating a branch from its base",
        "worktree-checkout" => "leaving a worktree's branch",
        "worktree-lock" => "locking or unlocking a worktree",
        "worktree-prune" => "cleaning up missing worktrees",
        "worktree-tab" => "opening the worktree that has a branch",
        // A key of an older or newer gf.
        other => return other.replace('-', " "),
    };
    label.to_owned()
}

/// A confirmation request; build with [`Confirm::delete`] or
/// [`Confirm::change`] and pass to [`App::confirm`].
#[derive(Debug, Clone)]
pub struct Confirm {
    severity: Severity,
    /// Settings key for "don't ask again" (change confirmations only).
    key: Option<&'static str>,
    title: String,
    body: Vec<String>,
    label: String,
    review: Vec<String>,
    checks: Vec<(String, bool)>,
    fields: Vec<(String, String, String)>,
    then: Purpose,
    /// ⌘Z can undo it.
    undoable: bool,
    /// Nothing worth asking about this time: run without the dialog.
    skip: bool,
}

impl Confirm {
    /// Removes data: red, click to confirm, always asked.
    pub fn delete(
        title: impl Into<String>,
        body: Vec<String>,
        label: impl Into<String>,
        then: Purpose,
    ) -> Self {
        Self {
            severity: Severity::Delete,
            key: None,
            title: title.into(),
            body,
            label: label.into(),
            review: Vec::new(),
            checks: Vec::new(),
            fields: Vec::new(),
            then,
            undoable: false,
            skip: false,
        }
    }

    /// Changes the working tree, HEAD or a remote: yellow, Enter confirms,
    /// skippable per `key`.
    pub fn change(
        key: &'static str,
        title: impl Into<String>,
        body: Vec<String>,
        label: impl Into<String>,
        then: Purpose,
    ) -> Self {
        Self {
            severity: Severity::Change,
            key: Some(key),
            title: title.into(),
            body,
            label: label.into(),
            review: Vec::new(),
            checks: Vec::new(),
            fields: Vec::new(),
            then,
            undoable: false,
            skip: false,
        }
    }

    /// A change that must always be asked (no "don't ask again").
    pub fn always(mut self) -> Self {
        self.key = None;
        self
    }

    /// ⌘Z can undo it: the dialog says so instead of "cannot be undone".
    pub fn undoable(mut self) -> Self {
        self.undoable = true;
        self
    }

    /// Runs without asking when `safe` (a change with nothing to lose this
    /// time, e.g. switching branch with no changes). Still goes through
    /// [`App::confirm`] so every change has one way in.
    pub fn skip_if(mut self, safe: bool) -> Self {
        self.skip = safe;
        self
    }

    pub fn review(mut self, entries: Vec<String>) -> Self {
        self.review = entries;
        self
    }

    pub fn check(mut self, label: impl Into<String>, value: bool) -> Self {
        self.checks.push((label.into(), value));
        self
    }

    /// Adds input to a confirmation that must be filled before it can run.
    pub fn field(
        mut self,
        label: impl Into<String>,
        value: String,
        placeholder: impl Into<String>,
    ) -> Self {
        self.fields.push((label.into(), value, placeholder.into()));
        self
    }
}

impl App {
    /// Asks before running `c.then` — the one way to confirm a delete or
    /// change. A change runs right away when the user ticked "don't ask
    /// again" for it before, or the caller said it is safe this time
    /// ([`Confirm::skip_if`]). A delete is always asked.
    pub(super) fn confirm(&mut self, c: Confirm) -> Task<Message> {
        let skipped = c
            .key
            .is_some_and(|key| self.settings.confirm.is_skipped(key));
        let input = !c.fields.is_empty();
        if !input && c.severity == Severity::Change && (c.skip || skipped) {
            let checks = c.checks.iter().map(|(_, v)| *v).collect();
            return self.run_purpose(c.then, Vec::new(), checks);
        }
        let mut dialog = Dialog::confirm(c.title, c.body, c.label, c.then)
            .severity(c.severity)
            .review(c.review);
        for (label, value, placeholder) in c.fields {
            dialog = dialog.field(label, value, placeholder);
        }
        for (label, value) in c.checks {
            dialog = dialog.check(label, value);
        }
        if let Some(key) = c.key {
            dialog = dialog.remember_as(key);
        }
        if c.undoable {
            dialog = dialog.undoable();
        }
        self.open_dialog(dialog)
    }

    pub(super) fn open_dialog(&mut self, dialog: Dialog<Purpose>) -> Task<Message> {
        // A dialog opened in the background (a failure report) waits behind
        // the quit question, which keeps the keys; one the user was filling
        // in stays there before it.
        if self.quit_asked() && !matches!(dialog.purpose, Purpose::Quit) {
            if self.behind_quit.is_none() {
                self.behind_quit = Some(dialog);
            }
            return Task::none();
        }
        let focus = dialog.has_fields();
        // A background check can open a dialog while Ctrl+Tab is held.
        // Cancel the switch so releasing Ctrl cannot dismiss the dialog.
        self.switcher = None;
        self.dialog = Some(dialog);
        if focus {
            operation::focus(FIRST_FIELD_ID)
        } else {
            Task::none()
        }
    }

    pub(super) fn new_branch_dialog(
        &mut self,
        from: Option<String>,
        branch_here: bool,
    ) -> Task<Message> {
        let unborn = self
            .active_tab()
            .and_then(|tab| tab.snapshot.as_ref())
            .is_some_and(|s| s.status.head.oid.is_none() && s.status.head.branch.is_some());
        if unborn {
            return self.open_dialog(
                Dialog::confirm(
                    "New branch",
                    vec![
                        "There are no commits yet. The first commit will go on this branch.".into(),
                    ],
                    "Create",
                    Purpose::NewBranch {
                        at: None,
                        start: None,
                        starts: Vec::new(),
                        head: String::new(),
                        unborn,
                    },
                )
                .field("name", "", "feature/my-change"),
            );
        }

        let tab = self.active_tab();
        let branch = tab
            .and_then(|tab| tab.snapshot.as_ref())
            .and_then(|s| s.status.head.branch.clone());
        let base = tab.and_then(|tab| tab.worktrees.base());
        let branches = tab
            .and_then(|tab| tab.snapshot.as_ref())
            .map(|s| &s.branches[..])
            .unwrap_or_default();
        let remotes = tab
            .and_then(|tab| tab.snapshot.as_ref())
            .map(|s| &s.remotes[..])
            .unwrap_or_default();
        let label = tab.and_then(crate::repo_tab::RepoTab::head_label);
        let head = head_start(label.as_deref());
        let mut suggestions = start_suggestions(branches, label.as_deref(), base);
        let starts: Vec<String> = branches
            .iter()
            .map(|b| b.name.as_str().to_owned())
            .collect();
        // A remote branch gives its name to the branch started there, not
        // to one at HEAD, and not when a local branch has it.
        let suggested = from
            .as_deref()
            .filter(|_| branch_here)
            .and_then(|f| gf_git::remote_branch(remotes, f))
            .map(|(_, b)| b)
            .filter(|b| !starts.contains(&format!("refs/heads/{b}")))
            .unwrap_or_default();
        let from =
            from.filter(|f| branch.is_none() || f.strip_prefix("refs/heads/") != branch.as_deref());
        // A commit or a tag is no branch: listed on its own, after HEAD.
        let at = from.clone().filter(|f| !starts.contains(f));
        if let Some(at) = &at {
            suggestions.insert(1, Suggestion::new(start_label(&starts, at), ""));
        }
        // HEAD unless asked to start there.
        let start = from
            .filter(|_| branch_here)
            .map_or_else(|| head.clone(), |f| start_label(&starts, &f));
        let dialog = Dialog::confirm(
            "New branch",
            vec![],
            "Create",
            Purpose::NewBranch {
                at,
                start: None,
                starts,
                head,
                unborn,
            },
        )
        .field("name", suggested, "feature/my-change")
        .field("start at", start, "pick or type a branch")
        .suggest(suggestions, "no such branch")
        .picks()
        .check("switch to the new branch", true);
        // Typing replaces the name filled in.
        Task::batch([
            self.open_dialog(dialog),
            operation::select_all(FIRST_FIELD_ID),
        ])
    }

    /// Asks for a new worktree. `of`: the branch it was asked for in the
    /// refs panel. It is filled in to be checked out (unless it already
    /// is), and a new name typed over it starts there instead of at HEAD.
    pub(super) fn new_worktree_dialog(
        &mut self,
        of: Option<crate::features::sidebar::NewWorktree>,
    ) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let head = tab.head_label().unwrap_or_else(|| "HEAD".into());
        // All of a repository's trees in one folder, from whichever tree
        // this is: never nested in a linked tree.
        let root = worktrees_home(&tab.repo);
        // Branches that exist: local ones, and remote ones by their short
        // name (git creates the local branch tracking it).
        let existing: Vec<String> = tab
            .snapshot
            .as_ref()
            .map(|snap| existing_branches(&snap.branches))
            .unwrap_or_default();
        let checked_out: Vec<String> = tab
            .worktrees
            .cards()
            .iter()
            .filter_map(|c| c.tree.branch.clone())
            .collect();
        let suggestions = tab
            .snapshot
            .as_ref()
            .map(|snap| branch_suggestions(&snap.branches, &checked_out))
            .unwrap_or_default();
        let branches = tab
            .snapshot
            .as_ref()
            .map(|snap| &snap.branches[..])
            .unwrap_or_default();
        let at_head = head_start(Some(&head));
        let suggested_starts = start_suggestions(branches, Some(&head), tab.worktrees.base());
        let starts: Vec<String> = branches
            .iter()
            .map(|b| b.name.as_str().to_owned())
            .collect();
        let (branch, start) = of.map_or((None, None), |of| (Some(of.branch), Some(of.start)));
        let typed = branch
            .filter(|b| *b != head && !checked_out.contains(b))
            .unwrap_or_default();
        let start = start
            .map(|s| start_label(&starts, &s))
            .filter(|s| *s != head)
            .unwrap_or_else(|| at_head.clone());
        let is_new = !typed.is_empty() && !existing.contains(&typed);
        let no_start = no_start_to_choose(&typed, &existing, &checked_out);
        let mut dialog = Dialog::confirm(
            "New worktree",
            vec![worktree_dialog_line(&typed, is_new)],
            "Add",
            Purpose::AddWorktree {
                root: root.clone(),
                start: None,
                starts,
                head: at_head,
                existing,
                checked_out,
            },
        )
        .field("branch", typed.clone(), "new or existing branch")
        .suggest(suggestions, "new branch")
        .field("a new branch starts at", start, "pick or type a branch")
        .suggest(suggested_starts, "no such branch")
        .picks()
        .field("folder", "", worktree_folder_hint(&root, &typed))
        .check("open it in a tab", true);
        dialog.fix(1, no_start);
        // Typing replaces the name filled in.
        Task::batch([
            self.open_dialog(dialog),
            operation::select_all(FIRST_FIELD_ID),
        ])
    }

    /// Keeps the New worktree dialog in step with its branch field: the
    /// line says whether a branch is created or checked out, the folder's
    /// placeholder shows the folder it gets, and the start field says when
    /// there is no start to choose.
    pub(super) fn sync_worktree_dialog(&mut self) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let Purpose::AddWorktree {
            root,
            existing,
            checked_out,
            ..
        } = &dialog.purpose
        else {
            return;
        };
        let Some(name) = dialog.fields.first() else {
            return;
        };
        let branch = name.value.trim();
        let is_new = !branch.is_empty() && !existing.iter().any(|b| b == branch);
        let line = worktree_dialog_line(branch, is_new);
        let hint = worktree_folder_hint(root, branch);
        let no_start = no_start_to_choose(branch, existing, checked_out);
        dialog.body = vec![line];
        dialog.fix(1, no_start);
        if let Some(folder) = dialog.fields.get_mut(2) {
            folder.placeholder = hint;
        }
    }

    pub(super) fn new_tag_dialog(&mut self, at: Option<String>) -> Task<Message> {
        let target = at
            .as_deref()
            .map_or_else(|| "HEAD".to_owned(), |a| a.chars().take(7).collect());
        self.open_dialog(
            Dialog::confirm(
                "New tag",
                vec![format!("Tag {target}.")],
                "Create",
                Purpose::NewTag { at },
            )
            .field("name", "", "v1.0.0")
            .field(
                "message (optional — makes an annotated tag)",
                "",
                "Release notes…",
            ),
        )
    }

    pub(super) fn stash_dialog(&mut self) -> Task<Message> {
        if self
            .active_tab()
            .and_then(|tab| tab.snapshot.as_ref())
            .is_some_and(|s| !s.has_changes)
        {
            self.flash(NoteKind::Info, "nothing to stash");
            return Task::none();
        }
        self.open_dialog(
            Dialog::confirm(
                "Stash changes",
                vec!["Put your local changes aside and get a clean working tree.".into()],
                "Stash",
                Purpose::Stash,
            )
            .field("message (optional)", "", "what you were doing")
            .check("include untracked files", true)
            .check("keep staged changes in the index", false),
        )
    }

    pub(super) fn on_dialog_outcome(&mut self, outcome: Outcome<Purpose>) -> Task<Message> {
        let (purpose, values, checks, dont_ask_again) = match outcome {
            Outcome::Submitted {
                purpose,
                values,
                checks,
                choice,
                dont_ask_again,
            } => {
                // Map the selected option to its operation argument.
                let purpose = match purpose {
                    Purpose::AddWorktree {
                        root,
                        starts,
                        head,
                        existing,
                        checked_out,
                        ..
                    } => Purpose::AddWorktree {
                        root,
                        start: picked_start(values.get(1), &head),
                        starts,
                        head,
                        existing,
                        checked_out,
                    },
                    Purpose::NewBranch {
                        at,
                        starts,
                        head,
                        unborn,
                        ..
                    } => {
                        let start = picked_start(values.get(1), &head);
                        // The commit or tag, by what the list calls it.
                        let at = at.filter(|at| start.as_ref() == Some(&start_label(&starts, at)));
                        Purpose::NewBranch {
                            start: start.filter(|_| at.is_none()),
                            at,
                            starts,
                            head,
                            unborn,
                        }
                    }
                    Purpose::Reset { to, mode } => Purpose::Reset {
                        to,
                        mode: choice
                            .and_then(|i| RESET_MODES.get(i))
                            .map_or(mode, |(m, _, _)| *m),
                    },
                    // Option 0 saves the edits, 1 gives them up.
                    Purpose::LeaveEdits { at, leave, .. } => Purpose::LeaveEdits {
                        at,
                        leave,
                        save: choice == Some(0),
                    },
                    // Option 0 leaves the changes behind, 1 carries them.
                    Purpose::Checkout {
                        target,
                        name,
                        remote,
                        leave_from,
                        blocked,
                    } => Purpose::Checkout {
                        target,
                        name,
                        remote,
                        leave_from: leave_from.filter(|_| choice != Some(1)),
                        blocked,
                    },
                    Purpose::SetService { host, .. } => Purpose::SetService {
                        host,
                        service: choice.and_then(|i| gf_hosting::ProviderKind::ALL.get(i).copied()),
                    },
                    // The service picked beside the server, else the one
                    // its name or the settings tell; kept for the host
                    // once the login is saved.
                    Purpose::LogIn {
                        retry, updating, ..
                    } => {
                        let picked =
                            choice.and_then(|i| gf_hosting::ProviderKind::ALL.get(i).copied());
                        let server = values
                            .first()
                            .and_then(|v| super::settings::login_server(v));
                        Purpose::LogIn {
                            retry,
                            updating,
                            service: picked
                                .or_else(|| server.as_ref().map(|s| self.service_of(Some(s)))),
                        }
                    }
                    other => other,
                };
                (purpose, values, checks, dont_ask_again)
            }
            Outcome::Cancelled { purpose } => {
                self.dialog = None;
                // Not quitting: a later quit only quits.
                if matches!(purpose, Purpose::Quit) {
                    self.restart_into = None;
                }
                // Not quitting: the dialog it covered is back as it was.
                if matches!(purpose, Purpose::Quit)
                    && let Some(behind) = self.behind_quit.take()
                {
                    return self.open_dialog(behind);
                }
                // The commit box waits for the amend to run; release it.
                if matches!(purpose, Purpose::Amend { .. })
                    && let Some(tab) = self.active_tab_mut()
                {
                    tab.commit.commit_failed();
                }
                // A login waiting for a helper goes back to its dialog.
                if let Purpose::UseCredentialHelper {
                    then: Some(login), ..
                } = purpose
                {
                    return self.pending_login_dialog(
                        *login,
                        gf_git::ops::credential::NO_HELPER.to_owned(),
                    );
                }
                // On with the edits: the editor gets the keys back.
                if let Purpose::DiscardEdits(at, _) | Purpose::LeaveEdits { at, .. } = purpose {
                    if matches!(at, super::edit_file::Viewer::Files(..)) {
                        self.focus_pane(crate::nav::Pane::File);
                    }
                    return self.viewer_back(at);
                }
                // Undoing several steps stops at the one not confirmed.
                if matches!(purpose, Purpose::Undo { .. })
                    && let Some(tab) = self.active_tab_mut()
                {
                    tab.undo_queue = None;
                }
                return self.restore_focus();
            }
        };

        // Validate before closing so the user can fix the input in place.
        let error = validate(&purpose, &values);
        if let Some(error) = error {
            if let Some(d) = self.dialog.as_mut() {
                d.error = Some(error);
            }
            return Task::none();
        }
        self.dialog = None;
        if let Some(key) = dont_ask_again {
            self.settings.confirm.skip(&key);
            self.save_settings();
            self.flash(
                NoteKind::Info,
                format!("won't ask before {key} again — `:confirm reset` to undo"),
            );
        }
        self.run_purpose(purpose, values, checks)
    }

    pub(super) fn create_branch(
        &mut self,
        name: String,
        from: Option<String>,
        checkout: bool,
    ) -> Task<Message> {
        self.run_create_branch(format!("create branch {name}"), name, from, checkout)
    }

    fn run_create_branch(
        &mut self,
        label: String,
        name: String,
        from: Option<String>,
        checkout: bool,
    ) -> Task<Message> {
        let target = format!("refs/heads/{name}");
        let record = Record::new(undo::branches(&[&name], checkout));
        let create = move |r: gf_git::Repository| async move {
            r.create_branch(&name, from.as_deref(), checkout).await
        };
        if checkout {
            self.checkout_op(target, label, record, create)
        } else {
            self.op_recorded(label, OpKind::Generic, Some(record), create)
        }
    }

    /// Runs a confirmed action. `values`/`checks` are the dialog's fields
    /// and check boxes, in order.
    pub(super) fn run_purpose(
        &mut self,
        purpose: Purpose,
        values: Vec<String>,
        checks: Vec<bool>,
    ) -> Task<Message> {
        let value = |i: usize| values.get(i).cloned().unwrap_or_default();
        let check = |i: usize| checks.get(i).copied().unwrap_or(false);
        match purpose {
            Purpose::Discard {
                tracked,
                staged,
                untracked,
                saved,
            } => {
                let subs = self.submodule_paths(&[tracked.clone(), staged.clone()].concat());
                let scope = gf_git::Scope {
                    index: staged.clone(),
                    files: tracked
                        .iter()
                        .chain(&staged)
                        .chain(&untracked)
                        .filter(|p| !subs.contains(p))
                        .cloned()
                        .collect(),
                    submodules: subs,
                    ..gf_git::Scope::default()
                };
                self.op_recorded(
                    format!(
                        "discard {}",
                        names(&[tracked.clone(), staged.clone(), untracked.clone()].concat())
                    ),
                    OpKind::Generic,
                    Some(if saved {
                        Record::new(scope).required()
                    } else {
                        Record::new(scope)
                    }),
                    move |r| async move {
                        r.discard(&tracked, &untracked).await?;
                        r.discard_staged(&staged).await
                    },
                )
            }
            Purpose::ApplyPatches {
                patches,
                action,
                description,
            } => self.apply_patches(patches, action, description),
            Purpose::NewBranch {
                at,
                start,
                starts,
                unborn,
                ..
            } => {
                let name = value(0);
                let from = at.or_else(|| start.and_then(|s| full_start(&starts, &s)));
                if unborn {
                    let label = format!("next commit goes on {name}");
                    self.run_create_branch(label, name, from, true)
                } else if check(0) {
                    self.start_branch(name, from)
                } else {
                    self.create_branch(name, from, false)
                }
            }
            Purpose::StartBranch { name, from } => self.create_branch(name, from, !check(0)),
            Purpose::RenameBranch { old } => {
                let new = value(0);
                self.op_recorded(
                    format!("rename {old} → {new}"),
                    OpKind::Generic,
                    Some(Record::new(undo::branches(&[&old, &new], true))),
                    move |r| async move { r.rename_branch(&old, &new).await },
                )
            }
            Purpose::DeleteBranches(selection) => self.run_delete_branches(selection, check(0)),
            Purpose::NewTag { at } => {
                let name = value(0);
                let message = value(1);
                self.op_recorded(
                    format!("create tag {name}"),
                    OpKind::Generic,
                    Some(Record::new(undo::tag(&name))),
                    move |r| async move {
                        let msg = (!message.is_empty()).then_some(message.as_str());
                        r.create_tag(&name, at.as_deref(), msg).await
                    },
                )
            }
            Purpose::DeleteTag(name) => self.op_recorded(
                format!("delete tag {name}"),
                OpKind::Generic,
                Some(Record::new(undo::tag(&name)).required()),
                move |r| async move { r.delete_tag(&name).await },
            ),
            Purpose::Stash => {
                let opts = stash_options(value(0), check(0), check(1));
                let record = Record::new(undo::stash(Vec::new())).with_changes(Changes::All);
                self.op_recorded(
                    "stash changes",
                    OpKind::Generic,
                    Some(record),
                    move |r| async move { r.stash_push(&opts).await },
                )
            }
            Purpose::StashDrop(i) => self.op_recorded(
                format!("drop stash@{{{i}}}"),
                OpKind::Generic,
                Some(
                    Record::new(gf_git::Scope {
                        stash: true,
                        ..gf_git::Scope::default()
                    })
                    .required(),
                ),
                move |r| async move { r.stash_drop(i).await },
            ),
            Purpose::Publish { branch, tags } => {
                // The tags go along when they are for the remote chosen.
                let tags = tags.filter(|t| t.remote == value(0));
                let opts = PushOptions {
                    remote: Some(value(0)),
                    branch: Some(branch.clone()),
                    set_upstream: true,
                    ..PushOptions::default()
                };
                let label = format!("publish {branch}");
                let to = opts.remote.clone().map(|remote| super::PushTo {
                    remote,
                    refspec: format!("{branch}:{branch}"),
                });
                self.sync_op(
                    label,
                    OpKind::Push {
                        branch: Some(branch),
                        to,
                        offer_force: true,
                        tags: None,
                    },
                    move |r, run| async move {
                        r.push(&opts, run).await?;
                        push_tags(&r, tags).await
                    },
                )
            }
            Purpose::ForcePush { branch, to } => {
                let opts = PushOptions {
                    force_with_lease: true,
                    ..push_options(to.as_ref())
                };
                self.sync_op(
                    "force push (with lease)",
                    OpKind::Push {
                        branch,
                        to,
                        offer_force: false,
                        tags: None,
                    },
                    move |r, run| async move { r.push(&opts, run).await },
                )
            }
            Purpose::PullStrategy(repo) => self.pull(
                repo,
                if check(0) {
                    PullMode::Rebase
                } else {
                    PullMode::Merge
                },
            ),
            Purpose::OpenWorktreeTab(path) => self.update(Message::Open(path)),
            Purpose::CloseTerminal(id) => self.close_terminal(id),
            Purpose::CloseTerminals(repo) => self.close_shells(repo),
            Purpose::CloseTab(repo) => self.close_confirmed_tab(repo),
            Purpose::CloseTabs(repos) => self.drop_tabs(&repos),
            Purpose::Quit => self.quit_confirmed(),
            Purpose::UpdateApp => self.start_update(),
            Purpose::OpenReleasePage(url) => self.open_url(&url),
            Purpose::AgentHook(key, install) => self.apply_agent_hook(key, install),
            Purpose::ConnectAgents(keys) => self.connect_ticked_agents(&keys, &checks),
            Purpose::LinkedBase {
                main: Some(main), ..
            } if check(0) => self.update(Message::Open(main)),
            Purpose::LinkedBase { rev, .. } => {
                self.run_purpose(Purpose::CheckoutDetached(rev), Vec::new(), Vec::new())
            }
            Purpose::CheckoutDetached(rev) => {
                let short: String = rev.chars().take(7).collect();
                self.checkout_op(
                    short.clone(),
                    format!("check out {short}"),
                    Record::head(gf_git::HeadMode::Keep),
                    move |r| async move { r.checkout_detached(&rev).await },
                )
            }
            Purpose::Checkout {
                target,
                name,
                remote,
                leave_from,
                ..
            } => {
                let mut label = if remote {
                    format!("check out {name} as a tracking branch")
                } else {
                    format!("switch to {name}")
                };
                if let Some(from) = &leave_from {
                    label = format!("leave changes on {from}, {label}");
                }
                // Checking out a remote branch also creates the local one.
                let local = remote
                    .then(|| name.split_once('/').map(|(_, b)| b.to_owned()))
                    .flatten();
                let mut scope = match &local {
                    Some(b) => undo::branches(&[b], true),
                    None => gf_git::Scope::head(),
                };
                match leave_from {
                    // One step: ⌘Z switches back and pops the changes.
                    Some(from) => {
                        scope.stash = true;
                        self.checkout_op(
                            target,
                            label,
                            Record::new(scope).with_changes(Changes::All),
                            move |r| async move { r.stash_and_switch(&from, &name, remote).await },
                        )
                    }
                    None => {
                        self.checkout_op(target, label, Record::new(scope), move |r| async move {
                            r.switch_branch(&name, remote).await
                        })
                    }
                }
            }
            Purpose::StashApply(i) => self.op_recorded(
                format!("apply stash@{{{i}}}"),
                OpKind::Generic,
                Some(
                    Record::new(undo::stash(Vec::new()))
                        .with_stash_entry(i)
                        .with_changes(Changes::All),
                ),
                move |r| async move { r.stash_apply(i).await },
            ),
            Purpose::StashPop(i) => self.op_recorded(
                format!("pop stash@{{{i}}}"),
                OpKind::Generic,
                Some(
                    Record::new(undo::stash(Vec::new()))
                        .with_stash_entry(i)
                        .with_changes(Changes::All),
                ),
                move |r| async move { r.stash_pop(i).await },
            ),
            Purpose::Pull { repo, mode } => self.pull(repo, mode),
            Purpose::Push {
                repo,
                branch,
                to,
                tags,
                allow_configured_rewrites,
            } => {
                if self.active_tab().is_none_or(|tab| tab.repo.id() != repo) {
                    return self.restore_focus();
                }
                let guard = to.is_none() && !allow_configured_rewrites;
                let opts = push_options(to.as_ref());
                self.sync_op(
                    format!("push {branch}"),
                    OpKind::Push {
                        branch: Some(branch.clone()),
                        to,
                        offer_force: true,
                        tags: tags.clone(),
                    },
                    move |r, run| async move {
                        if guard {
                            r.guard_default_push(&branch).await?;
                        }
                        r.push(&opts, run).await?;
                        push_tags(&r, tags).await
                    },
                )
            }
            Purpose::PushTag { remote, name } => self.op(
                format!("push tag {name}"),
                OpKind::Remote(super::RemoteOp::PushTag {
                    remote: remote.clone(),
                    name: name.clone(),
                }),
                // Recorded as on the remote, so push stops counting it.
                move |r| async move { r.push_tags(&remote, &[name]).await },
            ),
            Purpose::Merge { branch } => self.run_merge(branch, check(0)),
            Purpose::RebaseOnto { onto } => self.run_rebase_onto(onto),
            Purpose::CherryPick(oids) => self.run_cherry_pick(oids),
            Purpose::Revert(oids) => self.run_revert(oids),
            Purpose::RebaseInteractive { repo, base, items } => {
                self.run_rebase_interactive(repo, base, items)
            }
            Purpose::BisectStart { good } => self
                .bisect_step(move |r| async move { r.bisect_start("HEAD", good.as_str()).await }),
            Purpose::Failure => self.restore_focus(),
            Purpose::LogIn { retry, service, .. } => self.log_in(&values, retry, service),
            Purpose::Fetch => self.on_toolbar(crate::features::toolbar::Message::Fetch),
            Purpose::RunGit(invocation) => self.run_prompt_git(invocation),
            Purpose::Clone => self.run_clone(&value(0), &value(1)),
            Purpose::LogOut(account) => self.log_out(account),
            Purpose::SetService { host, service } => self.set_service(&host, service),
            Purpose::UseCredentialHelper { helper, then } => {
                self.use_credential_helper(helper, then)
            }
            Purpose::SetTool(tool) => self.set_tool(tool, &value(0)),
            Purpose::SetJira(repository) => {
                match gf_config::JiraSettings::new(&value(0), &value(1)) {
                    Ok(jira) => self.save_jira(repository, Some(jira)),
                    Err(error) => {
                        self.flash(NoteKind::Error, error);
                        Task::none()
                    }
                }
            }
            Purpose::DisableJira(repository) => self.save_jira(repository, None),
            Purpose::ForgetAgentSession {
                path,
                key,
                session,
                at,
            } => self.forget_agent_session(&path, key, &session, at),
            Purpose::ResumeAgentSession {
                path,
                key,
                session,
                cwd,
            } => self.continue_session(super::agent_roles::Resume {
                path,
                key,
                session,
                cwd,
            }),
            Purpose::ResumeWithoutRole(resume) => self.resume_without_role(resume),
            Purpose::DiscardRole(pick) => {
                self.settings_page.roles.discard(&pick);
                Task::none()
            }
            Purpose::DeleteRole(id) => self.forget_role(id),
            Purpose::SetIdentity => self.set_identity(value(0), value(1)),
            Purpose::Squash { repo, ids } => {
                let message = super::advanced::commit_message(&value(0), &value(1));
                self.run_squash(repo, ids, message, check(0))
            }
            Purpose::BisectReset => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.bisect = None;
                }
                self.op("end bisect", OpKind::Generic, |r| async move {
                    r.bisect_reset().await
                })
            }
            Purpose::SkipOperation => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.conflict_session.leave();
                }
                self.integrate_op(
                    "skip commit",
                    false,
                    |r| async move { r.skip_operation().await },
                )
            }
            Purpose::AbortOperation => {
                // Aborting puts everything back: nothing left to record.
                if let Some(tab) = self.active_tab_mut() {
                    tab.undo.set_pending(None, &tab.repo.handle().git_dir);
                    tab.conflict_session.leave();
                }
                self.op("abort", OpKind::Generic, |r| async move {
                    r.abort_operation().await
                })
            }
            Purpose::Undo { redo, force } => self.run_undo(redo, check(0), force),
            Purpose::Reset { to, mode } => {
                let label = format!(
                    "reset {} to {}",
                    match mode {
                        gf_git::ResetMode::Soft => "--soft",
                        gf_git::ResetMode::Mixed => "--mixed",
                        gf_git::ResetMode::Hard => "--hard",
                    },
                    to.short()
                );
                // Undo moves the branch back the same way it moved; a hard
                // reset also saves the uncommitted work it throws away.
                let record = match mode {
                    gf_git::ResetMode::Soft => Record::head(gf_git::HeadMode::Soft),
                    gf_git::ResetMode::Mixed => Record::head(gf_git::HeadMode::Mixed),
                    // The dialog promised ⌘Z: the changes it throws away are
                    // read fresh and saved, or the reset does not run.
                    gf_git::ResetMode::Hard => Record::new(gf_git::Scope::head())
                        .with_changes(Changes::Tracked)
                        .required(),
                };
                self.op_recorded(label, OpKind::Generic, Some(record), move |r| async move {
                    r.reset(&to, mode).await
                })
            }
            Purpose::AddWorktree {
                root,
                start,
                starts,
                existing,
                ..
            } => {
                let start = start.and_then(|s| full_start(&starts, &s));
                let branch = value(0);
                let folder = match value(2) {
                    f if f.is_empty() => root.join(worktree_folder_name(&branch)),
                    f => crate::widgets::format::expand_tilde(&f),
                };
                let new_branch = !existing.contains(&branch);
                let open = check(0);
                let path = folder.clone();
                let include = self.settings.worktrees.copy_included;
                self.op(
                    format!("add worktree {branch}"),
                    OpKind::AddWorktree {
                        path,
                        open,
                        include,
                    },
                    move |r| async move {
                        r.add_worktree(&folder, &branch, new_branch, start.as_deref())
                            .await
                    },
                )
            }
            Purpose::LockWorktree(path, locked) => {
                let verb = if locked { "lock" } else { "unlock" };
                self.op(
                    format!("{verb} worktree {}", worktree_label(&path)),
                    OpKind::Generic,
                    move |r| async move { r.lock_worktree(&path, locked).await },
                )
            }
            Purpose::MergeIntoBase {
                branch,
                into,
                real,
                clean,
            } => {
                let clean = clean.filter(|_| check(1));
                self.merge_in_tree(branch, into, real.as_deref(), check(0), clean)
            }
            Purpose::UpdateFromBase(u) => {
                let what = if check(0) {
                    super::worktree_ops::Integrate::Rebase { onto: u.base }
                } else {
                    super::worktree_ops::Integrate::Merge {
                        branch: u.base,
                        no_ff: false,
                        clean: None,
                    }
                };
                self.integrate_in_tree(u.tree, u.real.as_deref(), what)
            }
            Purpose::SetBranchBase { branch, .. } => {
                let base = Some(value(0)).filter(|b| !b.is_empty());
                let label = match &base {
                    Some(base) => format!("base of {branch}: {base}"),
                    None => format!("forget the base of {branch}"),
                };
                // No branch moves: a work history shown is found again.
                if let Some(tab) = self.active_tab_mut() {
                    tab.work_tips = None;
                }
                self.op(label, OpKind::Generic, move |r| async move {
                    r.set_branch_base(&branch, base.as_deref()).await
                })
            }
            Purpose::CheckOutRequest(bring) => self.bring_request(bring),
            Purpose::UseRequest(branch, head) => self.use_request(&branch, head),
            Purpose::WriteRequest {
                repo,
                number,
                write,
                keys,
            } => self.write_request(repo, number, *write, keys.into_iter().zip(values)),
            Purpose::PruneWorktrees => {
                self.op("prune worktrees", OpKind::Generic, |r| async move {
                    r.prune_worktrees().await
                })
            }
            Purpose::CleanupWorktrees { base, trees } => {
                let delete_branches = check(0);
                let Some(id) = self.active_tab().map(|t| t.repo.id()) else {
                    return Task::none();
                };
                self.cleanup_trees(
                    id,
                    format!("remove {} merged worktree(s)", trees.len()),
                    base,
                    trees,
                    delete_branches,
                )
            }
            Purpose::RemoveWorktree { path, force } => {
                // Asked and told in the dialog: what runs in the folder
                // would hold it (and die with it).
                self.close_shells_in(std::slice::from_ref(&path));
                let kind = OpKind::RemoveWorktrees {
                    // The dialog named them; none can be typed behind it.
                    drop_edits: !self
                        .unsaved_files_in(std::slice::from_ref(&path))
                        .is_empty(),
                    paths: vec![path.clone()],
                };
                self.op(
                    format!("remove worktree {}", worktree_label(&path)),
                    kind,
                    move |r| async move { r.remove_worktree(&path, force).await },
                )
            }
            Purpose::UpdateSubmodules => {
                // Undo checks the previous commits out again in submodules
                // that were already there; newly cloned ones stay.
                let subs = self
                    .active_tab()
                    .and_then(|t| t.snapshot.as_ref())
                    .map(|s| s.submodules.iter().map(|m| m.path.clone()).collect())
                    .unwrap_or_default();
                self.op_recorded(
                    "update submodules",
                    OpKind::Remote(super::RemoteOp::UpdateSubmodules),
                    Some(Record::new(undo::submodules(subs))),
                    |r| async move { r.update_submodules().await },
                )
            }
            Purpose::TrackLfs => {
                let pattern = value(0);
                self.op_recorded(
                    format!("lfs track {pattern}"),
                    OpKind::Generic,
                    Some(Record::new(undo::file_and_index(".gitattributes".into()))),
                    move |r| async move { r.lfs_track(&pattern).await },
                )
            }
            Purpose::UntrackLfs(pattern) => self.op_recorded(
                format!("lfs untrack {pattern}"),
                OpKind::Generic,
                Some(Record::new(undo::file_and_index(".gitattributes".into()))),
                move |r| async move { r.lfs_untrack(&pattern).await },
            ),
            Purpose::LfsPull => self.op(
                "lfs pull",
                OpKind::Remote(super::RemoteOp::LfsPull),
                |r| async move { r.lfs_pull().await },
            ),
            Purpose::RestartConflict => {
                self.on_conflict_message(crate::features::conflict_view::Message::StartOverNow)
            }
            Purpose::DiscardEdits(at, leave) => self.left_viewer(at, leave),
            Purpose::LeaveEdits { at, leave, save } => {
                if save {
                    self.save_and_leave(at, leave)
                } else {
                    // Discarding gives up the other files' edits too.
                    let leave = match leave {
                        crate::features::code_view::Leave::CloseFiles { .. } => {
                            crate::features::code_view::Leave::CloseFiles { save_rest: false }
                        }
                        other => other,
                    };
                    self.left_viewer(at, leave)
                }
            }
            Purpose::DiscardConflictDraft(path) => {
                if let Some(tab) = self.active_tab_mut() {
                    // Its merge ended behind the question.
                    if tab.conflict.take().is_none() {
                        return Task::none();
                    }
                    tab.conflict_drafts.remove(&path);
                }
                self.open_conflict(path)
            }
            Purpose::RevealCommit { oid, at } => self.show_located(oid, at),
            Purpose::RevealSearchCommit {
                id,
                generation,
                oid,
                rows,
            } => self.load_search_commit(id, generation, oid, rows),
            Purpose::RestoreConflict(path) => self.run_restore_conflict(path),
            Purpose::TakeSide(path, side) => self.run_take_side(path, side),
            Purpose::MarkResolved(path) => {
                if let Some(conflict) = self
                    .active_tab_mut()
                    .and_then(|tab| tab.conflict.as_mut())
                    .filter(|conflict| conflict.path == path)
                {
                    conflict.saving(true);
                }
                self.op_recorded(
                    format!("mark {} resolved", path.display()),
                    OpKind::ResolveConflict(path.clone()),
                    Some(Record::new(undo::resolve(path.clone()))),
                    move |r| async move { r.mark_conflict_resolved(&path).await },
                )
            }
            Purpose::Amend { message } => {
                let summary = message
                    .lines()
                    .next()
                    .filter(|l| !l.trim().is_empty())
                    .unwrap_or("message kept")
                    .to_owned();
                self.op_recorded(
                    format!("amend commit: {summary}"),
                    OpKind::Commit,
                    Some(Record::head(gf_git::HeadMode::Soft)),
                    move |r| async move {
                        let opts = gf_git::CommitOptions {
                            amend: true,
                            ..gf_git::CommitOptions::default()
                        };
                        r.commit(&message, &opts).await.map(|_| ())
                    },
                )
            }
        }
    }
}

/// Push options for an explicit destination, or the current branch.
fn push_options(to: Option<&super::PushTo>) -> PushOptions {
    PushOptions {
        remote: to.map(|t| t.remote.clone()),
        branch: to.map(|t| t.refspec.clone()),
        ..PushOptions::default()
    }
}

/// Reset modes offered by the reset dialog, in order (soft first, the
/// default): mode, label, whether it destroys uncommitted work.
pub(super) const RESET_MODES: &[(gf_git::ResetMode, &str, bool)] = &[
    (
        gf_git::ResetMode::Soft,
        "soft — keep the changes, staged",
        false,
    ),
    (
        gf_git::ResetMode::Mixed,
        "mixed — keep the changes, unstaged",
        false,
    ),
    (
        gf_git::ResetMode::Hard,
        "hard — throw away all uncommitted changes",
        true,
    ),
];

/// Input checks that don't need git; branch names are fully validated by
/// git itself when the command runs.
fn validate(purpose: &Purpose, values: &[String]) -> Option<String> {
    let first = values.first().map(String::as_str).unwrap_or_default();
    match purpose {
        // Said here, where the name can still be changed.
        Purpose::NewBranch { starts, .. } if starts.contains(&format!("refs/heads/{first}")) => {
            Some(format!("branch {first} already exists"))
        }
        Purpose::NewBranch {
            start: Some(start),
            starts,
            ..
        } if !first.is_empty() && full_start(starts, start).is_none() => Some(no_start(start)),
        Purpose::NewBranch { .. } | Purpose::RenameBranch { .. } | Purpose::NewTag { .. } => {
            if first.is_empty() {
                Some("a name is required".into())
            } else if first.contains(char::is_whitespace) {
                Some("names cannot contain spaces".into())
            } else if first.starts_with('-')
                || first.contains("..")
                || first.ends_with('/')
                || first.ends_with(".lock")
            {
                Some(format!("`{first}` is not a valid name"))
            } else {
                None
            }
        }
        Purpose::LogIn {
            updating, service, ..
        } => super::settings::check_login(values, updating.as_ref(), *service),
        Purpose::SetTool(tool) => super::settings::check_tool(*tool, first),
        Purpose::SetJira(_) => gf_config::JiraSettings::new(
            first,
            values.get(1).map(String::as_str).unwrap_or_default(),
        )
        .err()
        .map(str::to_owned),
        Purpose::SetIdentity => super::identity::check_identity(values),
        Purpose::Clone => super::clone::check_clone(values),
        Purpose::Publish { .. } if first.is_empty() => Some("choose a remote".into()),
        Purpose::AddWorktree { .. } if worktree_folder_name(first).is_empty() => {
            Some("a branch is required".into())
        }
        Purpose::AddWorktree { checked_out, .. } if checked_out.iter().any(|b| b == first) => Some(
            format!("{first} is already checked out in another worktree"),
        ),
        // An existing branch keeps its commits: no start to check.
        Purpose::AddWorktree {
            start: Some(start),
            starts,
            existing,
            ..
        } if !existing.iter().any(|b| b == first) && full_start(starts, start).is_none() => {
            Some(no_start(start))
        }
        Purpose::SetBranchBase { branch, .. } if first == branch => {
            Some(format!("{branch} cannot go into itself"))
        }
        Purpose::SetBranchBase { local, .. }
            if !first.is_empty() && !local.iter().any(|b| b == first) =>
        {
            Some(format!("no local branch {first}"))
        }
        Purpose::TrackLfs if first.is_empty() => Some("enter a pattern such as *.psd".into()),
        Purpose::Squash { .. } if first.is_empty() => {
            Some("the squashed commit needs a summary".into())
        }
        _ => None,
    }
}

/// Branches a new worktree can check out, for the branch field: local ones
/// first, then the remote ones without a local branch (by the name git
/// creates locally). Ones checked out in a tree are listed but cannot be
/// picked: git allows a branch in one tree only.
fn branch_suggestions(
    branches: &[gf_core::model::Branch],
    checked_out: &[String],
) -> Vec<Suggestion> {
    use gf_core::model::RefKind;
    let mut local: Vec<&str> = branches
        .iter()
        .filter(|b| b.name.kind() == RefKind::LocalBranch)
        .map(|b| b.name.short())
        .collect();
    local.sort_unstable();
    let mut remote: Vec<(&str, &str)> = branches
        .iter()
        .filter(|b| b.name.kind() == RefKind::RemoteBranch)
        .filter_map(|b| {
            let full = b.name.short();
            let (_, name) = full.split_once('/')?;
            (name != "HEAD" && !local.contains(&name)).then_some((name, full))
        })
        .collect();
    remote.sort_unstable();
    remote.dedup_by(|a, b| a.0 == b.0);
    local
        .into_iter()
        .map(|name| {
            let busy = checked_out.iter().any(|c| c == name);
            Suggestion::new(name, if busy { "checked out" } else { "" }).disabled(busy)
        })
        .chain(
            remote
                .into_iter()
                .map(|(name, full)| Suggestion::new(name, full)),
        )
        .collect()
}

/// Why a new branch cannot start at the branch typed.
fn no_start(start: &str) -> String {
    if start.is_empty() {
        "choose the branch to start at".into()
    } else {
        format!("no branch {start} to start at")
    }
}

/// The names a worktree can check out: the local branches, and remote ones
/// by their short name.
pub(super) fn existing_branches(branches: &[gf_core::model::Branch]) -> Vec<String> {
    let name = |b: &gf_core::model::Branch| {
        let short = b.name.short();
        match b.name.kind() {
            gf_core::model::RefKind::RemoteBranch => short
                .split_once('/')
                .map_or(short, |(_, name)| name)
                .to_owned(),
            _ => short.to_owned(),
        }
    };
    branches.iter().map(name).collect()
}

/// The full name of the branch `short` among `starts` (see
/// [`start_label`]), the local one first. In full, since git refuses a
/// short name that a tag has too.
pub(super) fn full_start(starts: &[String], short: &str) -> Option<String> {
    ["refs/heads/", "refs/remotes/", "refs/"]
        .iter()
        .map(|prefix| format!("{prefix}{short}"))
        .find(|full| starts.contains(full))
}

/// A branch of `starts`, a commit or a tag to start at, as an option. A
/// remote branch that a local one is named like (`origin/dev`) is
/// `remotes/origin/dev`, as git shortens it.
fn start_label(starts: &[String], at: &str) -> String {
    let short = short_ref(at);
    if at.starts_with("refs/remotes/") && starts.contains(&format!("refs/heads/{short}")) {
        return format!("remotes/{short}");
    }
    match at.strip_prefix("refs/tags/") {
        Some(tag) => format!("tag {tag}"),
        None if at.starts_with("refs/") => short.to_owned(),
        None => format!("commit {}", at.chars().take(7).collect::<String>()),
    }
}

/// What the start field says for HEAD: `main (HEAD)`. No branch can be
/// called that, so it is never one typed in.
fn head_start(label: Option<&str>) -> String {
    label.map_or_else(|| "HEAD".to_owned(), |name| format!("{name} (HEAD)"))
}

/// The start in the field, `None` for HEAD.
fn picked_start(value: Option<&String>, head: &str) -> Option<String> {
    value.filter(|v| *v != head && *v != "HEAD").cloned()
}

/// Where a new branch (with or without a worktree) can start: HEAD (on the
/// branch `head`), `base`, then the other local ones, then the remote ones
/// by their full name (`origin/develop` may be ahead of `develop`).
fn start_suggestions(
    branches: &[gf_core::model::Branch],
    head: Option<&str>,
    base: Option<&str>,
) -> Vec<Suggestion> {
    use gf_core::model::RefKind;
    let names = |kind: RefKind| {
        let mut names: Vec<&str> = branches
            .iter()
            .filter(|b| b.name.kind() == kind)
            .map(|b| b.name.short())
            .filter(|n| kind != RefKind::RemoteBranch || !n.ends_with("/HEAD"))
            .collect();
        names.sort_unstable();
        names
    };
    let hint = |name: Option<&str>| {
        if name.is_some() && name == base {
            "base"
        } else {
            ""
        }
    };
    let local = names(RefKind::LocalBranch);
    // Told apart from a local one of that name (see `start_label`).
    let remote = names(RefKind::RemoteBranch).into_iter().map(|n| {
        if local.contains(&n) {
            format!("remotes/{n}")
        } else {
            n.to_owned()
        }
    });
    let mut all: Vec<String> = local
        .iter()
        .filter(|n| Some(**n) != head)
        .map(|n| (*n).to_owned())
        .chain(remote)
        .collect();
    // Stable: the rest keep their order.
    all.sort_by_key(|n| Some(n.as_str()) != base);
    std::iter::once(Suggestion::new(head_start(head), hint(head)))
        .chain(
            all.iter()
                .map(|name| Suggestion::new(name.as_str(), hint(Some(name.as_str())))),
        )
        .collect()
}

/// A worktree in op labels: its folder name, not the whole path.
pub(super) fn worktree_label(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Removes trees merged into `base` (and with `delete_branches`, their
/// branches). Each tree is checked again first: still clean and with
/// nothing `base` lacks (see [`gf_git::WorktreeStatus::all_in_base`]) — it
/// may have changed since the dialog opened.
/// Goes on past a failing tree and reports the failures at the end.
pub(super) async fn cleanup_worktrees(
    r: &gf_git::Repository,
    base: &str,
    trees: &[(PathBuf, Option<String>)],
    delete_branches: bool,
) -> gf_core::Result<()> {
    let mut failed = Vec::new();
    for (path, branch) in trees {
        let name = branch.clone().unwrap_or_else(|| worktree_label(path));
        let result = async {
            let s = r.worktree_status(path, Some(base)).await?;
            if !s.is_clean() || !s.all_in_base() {
                return Err(gf_core::GfError::Other(format!(
                    "{name} has new work; left as it is"
                )));
            }
            r.remove_worktree(path, false).await?;
            if delete_branches && let Some(b) = branch {
                // Checked above: all of it is in `base`, if not as the
                // same commits (squashed): forced.
                r.delete_branch(b, true).await?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            failed.push(format!("{name}: {e}"));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(gf_core::GfError::Other(failed.join("\n")))
    }
}

/// Why a worktree of `branch` has no start to choose: it exists, with the
/// commits it has. `None` for a new one.
fn no_start_to_choose(branch: &str, existing: &[String], checked_out: &[String]) -> Option<String> {
    let has = |names: &[String]| names.iter().any(|b| b == branch);
    // What matters comes after the name.
    let name = crate::widgets::format::truncate(branch, 30);
    if has(checked_out) {
        Some(format!("{name} is checked out in another worktree"))
    } else if has(existing) {
        Some(format!("{name} already exists: opens as it is"))
    } else {
        None
    }
}

/// The New worktree dialog's line for the branch typed in.
fn worktree_dialog_line(branch: &str, is_new: bool) -> String {
    match branch {
        "" => "Check a branch out in its own folder.".to_owned(),
        b if is_new => format!("Start the new branch {b} in its own folder."),
        b => format!("Check {b} out in its own folder."),
    }
}

/// The folder `repo`'s new worktrees go in.
pub(super) fn worktrees_home(repo: &gf_git::Repository) -> PathBuf {
    worktrees_root(repo.main_tree(), repo.superproject(), repo.cwd())
}

/// Where new worktrees go: one
/// `<repo>-worktrees` folder beside the main tree, whichever tree asks.
/// For a submodule that would be inside `superproject`, which would see it
/// as untracked files: it goes beside that one, with a name of its own
/// (`parent-lib-worktrees`) as a clone `lib` may be there.
/// `cwd`: the asking tree, for when the main one is not known.
fn worktrees_root(
    main: &gf_git::MainTree,
    superproject: Option<&std::path::Path>,
    cwd: &std::path::Path,
) -> PathBuf {
    use gf_git::MainTree;
    let name_of = |p: &std::path::Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let (repo, name) = match (main, superproject) {
        (MainTree::Folder(top), Some(outer)) => {
            let inside = top.strip_prefix(outer);
            let inside = inside
                .unwrap_or_else(|_| std::path::Path::new(top.file_name().unwrap_or_default()));
            let parts = inside.components().filter_map(|c| match c {
                std::path::Component::Normal(part) => Some(part.to_string_lossy()),
                _ => None,
            });
            let name = parts.fold(name_of(outer), |name, part| format!("{name}-{part}"));
            (outer, name)
        }
        (MainTree::Folder(top), None) => (top.as_path(), name_of(top)),
        (MainTree::Bare(dir), _) => match (name_of(dir), dir.parent()) {
            // `gf/.bare` with its trees beside it: the repository is `gf`.
            (name, Some(parent)) if name == ".git" || name == ".bare" => (parent, name_of(parent)),
            // Not a hidden folder for `.dotfiles`. `gf.git` keeps its
            // name: a clone `gf` may be beside it.
            (name, _) => (dir.as_path(), name.trim_start_matches('.').to_owned()),
        },
        (MainTree::Unknown, _) => match cwd.parent() {
            // Made here before: its siblings go beside it.
            Some(parent) if name_of(parent).ends_with("-worktrees") => {
                return parent.to_path_buf();
            }
            _ => (cwd, name_of(cwd)),
        },
    };
    repo.parent()
        .unwrap_or(repo)
        .join(format!("{name}-worktrees"))
}

/// The folder a new worktree of `branch` gets, shown in the empty folder
/// field.
fn worktree_folder_hint(root: &std::path::Path, branch: &str) -> String {
    match worktree_folder_name(branch) {
        name if name.is_empty() => format!("{}/<branch>", crate::widgets::format::tilde(root)),
        name => crate::widgets::format::tilde(&root.join(name)),
    }
}

/// Folder name for a new worktree of `branch`: `feature/x` → `feature-x`.
pub(super) fn worktree_folder_name(branch: &str) -> String {
    let name: String = branch
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' {
                '-'
            } else {
                c
            }
        })
        .collect();
    name.trim_matches(['-', '.']).to_owned()
}

/// Sends the tags a push carries along (none: nothing to do).
async fn push_tags(r: &gf_git::Repository, tags: Option<PendingTags>) -> gf_core::Result<()> {
    match tags {
        Some(t) => r.push_tags(&t.remote, &t.names).await,
        None => Ok(()),
    }
}

fn short_ref(full: &str) -> &str {
    ["refs/heads/", "refs/remotes/", "refs/tags/"]
        .iter()
        .find_map(|p| full.strip_prefix(p))
        .unwrap_or(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_worktree_line_says_whether_the_branch_is_created() {
        assert_eq!(
            worktree_dialog_line("", false),
            "Check a branch out in its own folder."
        );
        assert_eq!(
            worktree_dialog_line("feature/x", true),
            "Start the new branch feature/x in its own folder."
        );
        assert_eq!(
            worktree_dialog_line("main", false),
            "Check main out in its own folder."
        );
    }

    #[test]
    fn all_trees_of_a_repository_go_in_one_folder_beside_it() {
        use gf_git::MainTree::{Bare, Folder, Unknown};
        let root = |main, cwd: &str| worktrees_root(&main, None, std::path::Path::new(cwd));
        let gf = PathBuf::from("/w/gf-worktrees");
        assert_eq!(root(Folder("/w/gf".into()), "/w/gf"), gf);
        assert_eq!(root(Folder("/w/gf".into()), "/x/linked"), gf);
        // Bare in a folder of its own, its trees beside it.
        assert_eq!(root(Bare("/w/gf/.bare".into()), "/w/gf/main"), gf);
        assert_eq!(root(Bare("/w/gf/.git".into()), "/w/gf/.git"), gf);
        // Not shared with a clone `gf` beside it.
        assert_eq!(
            root(Bare("/w/gf.git".into()), "/w/gf.git"),
            PathBuf::from("/w/gf.git-worktrees")
        );
        assert_eq!(
            root(Bare("/home/me/.dotfiles".into()), "/x/linked"),
            PathBuf::from("/home/me/dotfiles-worktrees")
        );
        // Main tree unknown: beside this one, without nesting.
        assert_eq!(root(Unknown, "/w/gf"), gf);
        assert_eq!(root(Unknown, "/w/gf-worktrees/x"), gf);
    }

    #[test]
    fn trees_of_a_submodule_go_beside_the_repository_it_is_in() {
        use std::path::Path;
        let root = |main: &str, cwd: &str| {
            let main = gf_git::MainTree::Folder(main.into());
            worktrees_root(&main, Some(Path::new("/w/parent")), Path::new(cwd))
        };
        let lib = PathBuf::from("/w/parent-lib-worktrees");
        assert_eq!(root("/w/parent/lib", "/w/parent/lib"), lib);
        assert_eq!(root("/w/parent/lib", "/x/linked"), lib);
        assert_eq!(
            root("/w/parent/vendor/lib", "/w/parent/vendor/lib"),
            PathBuf::from("/w/parent-vendor-lib-worktrees")
        );
    }

    #[test]
    fn the_folder_hint_follows_the_branch() {
        let root = std::path::Path::new("/w/gf-worktrees");
        assert_eq!(worktree_folder_hint(root, ""), "/w/gf-worktrees/<branch>");
        assert_eq!(worktree_folder_hint(root, "/"), "/w/gf-worktrees/<branch>");
        assert_eq!(
            worktree_folder_hint(root, "feature/x"),
            root.join("feature-x").display().to_string()
        );
    }

    #[test]
    fn worktree_branch_suggestions_list_local_then_remote_only_ones() {
        use gf_core::model::{Branch, RefName};
        let branch = |name: &str| Branch {
            name: RefName::new(name),
            target: "a".repeat(40).parse().expect("oid"),
            upstream: None,
            is_head: false,
        };
        let list = branch_suggestions(
            &[
                branch("refs/remotes/origin/HEAD"),
                branch("refs/remotes/origin/main"),
                branch("refs/remotes/origin/agent/x"),
                branch("refs/heads/main"),
                branch("refs/heads/b"),
            ],
            &["main".to_owned()],
        );
        let shown: Vec<_> = list
            .iter()
            .map(|s| (s.value.as_str(), s.hint.as_str(), s.disabled))
            .collect();
        assert_eq!(
            shown,
            [
                ("b", "", false),
                ("main", "checked out", true),
                ("agent/x", "origin/agent/x", false),
            ]
        );
    }

    #[test]
    fn a_new_branch_can_start_at_the_base_a_local_or_a_remote_branch() {
        use gf_core::model::{Branch, RefName};
        let branches: Vec<Branch> = [
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
            "refs/heads/main",
            "refs/heads/develop",
            "refs/heads/a",
        ]
        .into_iter()
        .map(|name| Branch {
            name: RefName::new(name),
            target: "a".repeat(40).parse().expect("oid"),
            upstream: None,
            is_head: false,
        })
        .collect();
        let list = start_suggestions(&branches, Some("main"), Some("develop"));
        let shown: Vec<_> = list
            .iter()
            .map(|s| (s.value.as_str(), s.hint.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("main (HEAD)", ""),
                ("develop", "base"),
                ("a", ""),
                ("origin/develop", ""),
            ]
        );
    }

    #[test]
    fn a_new_worktrees_start_must_be_a_known_branch() {
        let check = |branch: &str, start: Option<&str>| {
            let purpose = Purpose::AddWorktree {
                root: PathBuf::new(),
                start: start.map(str::to_owned),
                starts: vec!["refs/heads/develop".into()],
                head: String::new(),
                existing: vec!["side".into()],
                checked_out: vec![],
            };
            validate(&purpose, &[branch.to_owned()])
        };
        assert_eq!(check("new", None), None, "HEAD");
        assert_eq!(check("new", Some("develop")), None);
        assert!(check("new", Some("")).is_some());
        assert!(check("new", Some("gone")).is_some());
        assert_eq!(check("side", Some("")), None, "it exists: no start");
    }

    #[test]
    fn a_new_branchs_start_must_be_a_known_branch() {
        let starts = [
            "refs/remotes/origin/dev",
            "refs/heads/origin/dev",
            "refs/remotes/origin/x",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            full_start(&starts, "origin/dev").as_deref(),
            Some("refs/heads/origin/dev"),
            "the local one first"
        );
        for full in &starts {
            let label = start_label(&starts, full);
            assert_eq!(full_start(&starts, &label).as_ref(), Some(full), "{label}");
        }
        let check = |start: &str| {
            let purpose = Purpose::NewBranch {
                at: None,
                start: Some(start.to_owned()),
                starts: starts.clone(),
                head: String::new(),
                unborn: false,
            };
            validate(&purpose, &["new".to_owned()])
        };
        assert_eq!(check("origin/x"), None);
        let taken = Purpose::NewBranch {
            at: None,
            start: None,
            starts: starts.clone(),
            head: String::new(),
            unborn: false,
        };
        assert!(validate(&taken, &["origin/dev".to_owned()]).is_some());
        assert_eq!(validate(&taken, &["origin/x".to_owned()]), None);
        assert!(check("").is_some());
        assert!(check("gone").is_some());
    }

    #[test]
    fn the_start_field_says_head_by_its_label_or_plainly() {
        let picked = |v: &str| picked_start(Some(&v.to_owned()), "main (HEAD)");
        assert_eq!(picked("main (HEAD)"), None);
        assert_eq!(picked("HEAD"), None);
        assert_eq!(picked("dev").as_deref(), Some("dev"));
        assert_eq!(picked("").as_deref(), Some(""), "asked for, not HEAD");
        assert_eq!(picked_start(None, ""), None, "no such field");
    }

    #[test]
    fn validates_names() {
        let p = Purpose::NewBranch {
            at: None,
            start: None,
            starts: vec![],
            head: String::new(),
            unborn: false,
        };
        assert!(validate(&p, &["".into()]).is_some());
        assert!(validate(&p, &["has space".into()]).is_some());
        assert!(validate(&p, &["a..b".into()]).is_some());
        assert!(validate(&p, &["feature/ok".into()]).is_none());
        assert!(validate(&Purpose::Stash, &[]).is_none());
    }
}
