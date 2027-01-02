//! Running git work for the UI: loading data, generic operations with
//! result reporting, and network operations with progress and cancel.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gf_core::GfError;
use gf_core::model::{Oid, RepoId};
use gf_git::{CancellationToken, PullMode, Repository, RunOptions};
use iced::Task;
use iced::futures::SinkExt;

use super::dialogs::{Confirm, Purpose};
use super::{App, Checkout, CheckoutPhase, Message, OpKind};
use crate::features::command_log::NoteKind;
use crate::features::dialog::Dialog;
use crate::features::diff_view::DiffSource;
use crate::features::history::file_search::{self, FilterJob, Work};
use crate::features::history::search;
use crate::features::status_line::Offer;
use crate::features::toolbar;
use crate::git_actions;
use crate::repo_tab::{History, Parts, RepoTab, Snapshot, StageUpdate, Touched, Walk};
use crate::store::worktree_order;
use crate::undo::Step;
use crate::widgets::format::truncate;
use gf_git::{Capture, HeadMode, Scope};

/// Pending clicks belong to the repository so switching or closing its tab
/// cannot drop a queued index write.
#[derive(Debug)]
pub(super) struct FileStages {
    repo: Repository,
    current: Option<(PathBuf, bool)>,
    waiting: VecDeque<(PathBuf, bool)>,
}

impl FileStages {
    pub(super) fn restore(&self, tab: &mut RepoTab) {
        tab.stage_update = Some(StageUpdate::Running);
        for (path, checked) in self.current.iter().chain(&self.waiting) {
            tab.changes.set_pending_stage(path.clone(), *checked);
        }
    }
}

/// Reads the tab's queued parts. Only one load runs per tab: each starts
/// from the last snapshot, so a load finishing after a newer one would put
/// old parts back. Only [`App::load_due`] calls this; everything else
/// queues parts with [`App::request_parts`].
fn load_snapshot(
    tab: &RepoTab,
    parts: Parts,
    checkouts: &mut HashMap<PathBuf, Checkout>,
    worktree_orders: &HashMap<PathBuf, Vec<PathBuf>>,
) -> Task<Message> {
    // A read already in flight when git finished cannot release the checkout guard.
    if let Some(checkout) = checkouts.get_mut(&tab.repo.handle().git_dir)
        && checkout.phase == CheckoutPhase::RefreshQueued
    {
        checkout.phase = CheckoutPhase::Refreshing(tab.repo.id());
    }
    let repo = tab.repo.clone();
    let id = repo.id();
    let all = tab.all_branches;
    let limit = tab.history.head_limit();
    let prev = tab.snapshot.clone();
    let common_dir = tab.repo.common_dir();
    let unread = (!worktree_orders.contains_key(common_dir)).then(|| common_dir.to_path_buf());
    let load = Snapshot::load(repo, prev, parts, all, limit);
    let Some(common_dir) = unread else {
        return Task::perform(load, move |result| Message::Loaded(id, result));
    };
    // With the first read of a repository, so that its cards come up in
    // the order they were left.
    let read = async move {
        let order = tokio::task::spawn_blocking({
            let common_dir = common_dir.clone();
            move || worktree_order::load(&common_dir)
        });
        let (order, result) = iced::futures::future::join(order, load).await;
        (common_dir, order.unwrap_or_default(), result)
    };
    Task::future(read).then(move |(common_dir, order, result)| {
        Task::done(Message::WorktreeOrder(common_dir, order))
            .chain(Task::done(Message::Loaded(id, result)))
    })
}

/// Remotes of `snap` this session has not listed the tags of yet.
fn remotes_to_list(snap: &Snapshot, listed: &std::collections::HashSet<String>) -> Vec<String> {
    snap.remotes
        .iter()
        .map(|r| r.name.clone())
        .filter(|n| !listed.contains(n))
        .collect()
}

/// What `new` kept from before although HEAD moved (another commit or
/// branch): the refs (branches, tags, the history) if it read only the
/// status, the submodules' recorded commits if it did not read them.
/// Covers whatever moved HEAD without asking for these: a status-only
/// refresh (a refs event missed, a watcher that could not start), or the
/// shared refs of a linked worktree.
fn parts_behind_head(old: Option<&Snapshot>, new: &Snapshot) -> Parts {
    let Some(old) = old else {
        return Parts::default();
    };
    let (was, now) = (&old.status.head, &new.status.head);
    if !new.loaded.status || (was.oid == now.oid && was.branch == now.branch) {
        return Parts::default();
    }
    Parts {
        refs: !new.loaded.refs,
        modules: !new.loaded.modules,
        ..Parts::default()
    }
}

/// Lists the tags of `remotes` (network, read-only) and reloads the refs
/// so the push count includes unpublished tags. A remote that cannot be
/// reached stays unlisted: its tags are listed at the next fetch.
fn list_remote_tags(repo: Repository, remotes: Vec<String>) -> Task<Message> {
    let id = repo.id();
    Task::perform(
        async move {
            for remote in remotes {
                if let Err(e) = repo.record_remote_tags(&remote).await {
                    tracing::warn!(%remote, error = %e, "could not list remote tags");
                }
            }
        },
        move |()| Message::Core(gf_core::CoreEvent::RefsChanged(id)),
    )
}

/// A linked tree whose folder was removed. Blocking: run off the UI thread.
///
/// Only a sure "not there" counts: an error reading it (no permission, a
/// stalled volume) does not. A tree on a volume not mounted now is not gone
/// either: the folder counts as removed only when its parent is still there,
/// or when git dropped the tree's own admin folder from a common dir that is
/// still there (`git worktree remove`).
fn folder_gone(cwd: &Path, git_dir: &Path, common: &Path) -> bool {
    let missing = |p: &Path| matches!(p.try_exists(), Ok(false));
    let present = |p: &Path| matches!(p.try_exists(), Ok(true));
    missing(cwd) && (cwd.parent().is_some_and(present) || (present(common) && missing(git_dir)))
}

/// Writes a missing commit-graph (git logs the command, a failure only
/// leaves the history as fast as it was).
fn write_commit_graph(repo: Repository) -> Task<Message> {
    Task::future(async move {
        if let Err(e) = repo.write_commit_graph_if_missing().await {
            tracing::warn!(error = %e, "could not write a commit-graph");
        }
    })
    .discard()
}

fn file_search_work(id: RepoId, repo: Repository, work: Work) -> Task<Message> {
    match work {
        Work::Load(request) => {
            let oid = request.oid;
            let request = request.request;
            let result_oid = oid.clone();
            Task::perform(
                async move {
                    let paths = repo
                        .commit_file_paths(&oid)
                        .await
                        .map_err(|error| error.to_string())?;
                    tokio::task::spawn_blocking(move || {
                        Arc::new(file_search::Index::prepare(paths))
                    })
                    .await
                    .map_err(|error| error.to_string())
                },
                move |result| {
                    Message::FileSearchPathsLoaded(id, request, result_oid.clone(), result)
                },
            )
        }
        Work::Filter(job) => file_search_filter(id, job),
    }
}

fn file_search_filter(id: RepoId, job: FilterJob) -> Task<Message> {
    let request = job.request;
    let generation = job.generation;
    let oid = job.oid.clone();
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || job.index.filter(&job.query))
                .await
                .unwrap_or_else(|error| {
                    tracing::error!(%error, "file search filter failed");
                    Vec::new()
                })
        },
        move |hits| Message::FileSearchFiltered(id, request, generation, oid.clone(), hits),
    )
}

impl App {
    pub(super) fn open_history_search(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.history.start_search();
        self.focus_pane(crate::nav::Pane::History);
        let search = self.sync_history_search();
        Task::batch([search, self.restore_focus()])
    }

    pub(super) fn restart_file_search(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let oid = tab
            .snapshot
            .as_ref()
            .and_then(|snap| tab.history.file_search_base(snap));
        tab.history
            .restart_file_search(oid)
            .map_or_else(Task::none, |work| {
                file_search_work(tab.repo.id(), tab.repo.clone(), work)
            })
    }

    /// ⌘F in the main window: Find in History. Brings History to
    /// the front; a search already open keeps what was typed.
    pub(super) fn find_in_history_shortcut(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let open = tab.history.search_is_open();
        // The search covers a branch or everything, not one file's commits:
        // `×` goes back first.
        if tab.history.file_revision.is_some() {
            self.flash(
                NoteKind::Info,
                "close this file history (×) to search the history",
            );
            return Task::none();
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.show_code_view(crate::features::diff_view::Role::Commit);
        }
        self.expand_history();
        if open {
            return self.history_search_reshown();
        }
        self.open_history_search()
    }

    pub(super) fn query_file_search(&mut self, query: String) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let id = tab.repo.id();
        tab.history
            .file_search_query(query)
            .map_or_else(Task::none, |job| file_search_filter(id, job))
    }

    pub(super) fn close_history_search(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.history.close_search();
        let scroll = tab.history.restore_graph_scroll();
        self.focus_pane(crate::nav::Pane::History);
        Task::batch([scroll, self.restore_focus()])
    }

    /// Opens the picked file's history from
    /// the commit its candidates were read from.
    pub(super) fn activate_file_search(&mut self, row: usize) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let Some((path, oid)) = tab.history.found_file(row) else {
            return Task::none();
        };
        let origin = tab.history.revision().map(str::to_owned);
        let open = self.open_file_history_from_search(path, oid, origin);
        Task::batch([open, self.restore_focus()])
    }

    pub(super) fn file_search_paths_loaded(
        &mut self,
        id: RepoId,
        request: u64,
        oid: Oid,
        result: Result<Arc<file_search::Index>, String>,
    ) -> Task<Message> {
        // Any tab: `State::paths_loaded` drops results for a closed search, so
        // a tab left mid-load is not stuck on `Loading files…`.
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let Some(job) = tab.history.file_search_paths_loaded(request, &oid, result) else {
            return Task::none();
        };
        file_search_filter(id, job)
    }

    pub(super) fn file_search_filtered(
        &mut self,
        id: RepoId,
        request: u64,
        generation: u64,
        oid: Oid,
        hits: Vec<file_search::Hit>,
    ) -> Task<Message> {
        let row_height = search::row_height(&self.tokens);
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let completion = tab
            .history
            .file_search_filter_finished(request, generation, &oid, hits);
        let scroll = match tab.history.search_state_mut() {
            Some(search) if completion.accepted => search.scroll_to_results(row_height),
            _ => Task::none(),
        };
        let next = completion
            .next
            .map_or_else(Task::none, |job| file_search_filter(id, job));
        Task::batch([next, scroll])
    }
}

pub fn load_history(tab: &mut RepoTab, revision: String) -> Task<Message> {
    let repo = tab.repo.clone();
    let id = repo.id();
    let limit = tab.history.revision_limit();
    tab.history_request = tab.history_request.wrapping_add(1);
    let request = tab.history_request;
    let file_revision = tab.history.file_revision.clone();
    let walk = Walk {
        revisions: vec![revision.clone()],
        all_refs: false,
        // A branch's work: only the commits on its own line.
        own_line: tab.history.work().is_some(),
    };
    // The next page of the revision shown reads only the commits past it.
    let shown = tab.history.revision_history(&revision).cloned();
    let badges = tab
        .snapshot
        .as_ref()
        .map(|s| s.badges.clone())
        .unwrap_or_default();
    Task::perform(
        {
            async move {
                let history = if let Some((path, start)) = file_revision {
                    let start = start.map(|oid| oid.to_string());
                    History::load_path(&repo, path, start, limit, &badges).await
                } else if let Some(shown) = shown {
                    shown.load_more_walk(&repo, walk, limit, &badges).await
                } else {
                    History::load_walk(&repo, walk, limit, &badges).await
                };
                history.map(Arc::new).map_err(|e| e.to_string())
            }
        },
        move |result| Message::HistoryLoaded(id, request, revision.clone(), result),
    )
}

pub fn load_diff(tab: &mut RepoTab, source: DiffSource) -> Task<Message> {
    let repo = tab.repo.clone();
    let id = repo.id();
    let role = source.role();
    tab.diff_mut(role)
        .request(repo, source)
        .map(move |done| Message::DiffFinished(id, role, done))
}

impl App {
    /// Refresh after an operation: everything (the history only if its
    /// refs moved).
    pub(super) fn request_refresh(&mut self, id: RepoId) -> Task<Message> {
        let here = self.request_parts(id, Parts::ALL);
        Task::batch([here, self.request_shared_refs(id)])
    }

    /// Refs and the list of worktrees belong to the whole repository, but
    /// each tab watches only its own tree's git dir: after they change in
    /// tab `id`, the tabs on its other trees read theirs again too. One in
    /// the background is only marked and reads them once it comes to the
    /// front (see [`Self::load_due`]), so
    /// an operation costs the other tabs nothing until then.
    pub(super) fn request_shared_refs(&mut self, id: RepoId) -> Task<Message> {
        let Some(common) = self.tab_mut(id).map(|t| t.repo.common_dir().to_path_buf()) else {
            return Task::none();
        };
        let mut queued = false;
        for tab in &mut self.tabs {
            if tab.repo.id() != id && tab.repo.common_dir() == common {
                tab.refresh.defer_shared_refs();
                queued = true;
            }
        }
        if queued {
            self.load_due()
        } else {
            Task::none()
        }
    }

    /// Reads `parts` again (any file may have changed); see
    /// [`Self::request_touched`].
    pub(super) fn request_parts(&mut self, id: RepoId, parts: Parts) -> Task<Message> {
        self.request_touched(id, parts, Touched::all())
    }

    /// Queues `parts` for reading because `touched` changed, and starts
    /// whatever load is due. Requests coalesce: while a load runs (or the
    /// tab is in the background) they wait in the tab's refresh queue.
    pub(super) fn request_touched(
        &mut self,
        id: RepoId,
        parts: Parts,
        touched: Touched,
    ) -> Task<Message> {
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        tab.refresh.queue(parts, touched);
        self.load_due()
    }

    /// Starts the loads that are due. Runs after every message, so a tab
    /// that comes to the front reads what it missed in the background,
    /// however it was brought there.
    ///
    /// A tab that has never loaded (restored at startup) waits while any
    /// other tab loads: the shown tab first, then the others one at a time,
    /// so they do not compete with it for the disk and the CPU.
    pub(super) fn load_due(&mut self) -> Task<Message> {
        let active = self.active;
        let mut tasks = Vec::new();
        let orders = &self.worktree_orders;
        if let Some(tab) = self.tabs.get_mut(active)
            && let Some(parts) = tab.refresh.begin_load(true)
        {
            tasks.push(load_snapshot(tab, parts, &mut self.checkouts, orders));
        }
        let mut busy = self.tabs.iter().any(|tab| tab.refresh.is_loading());
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i == active || (busy && tab.snapshot.is_none()) {
                continue;
            }
            if let Some(parts) = tab.refresh.begin_load(false) {
                busy |= tab.snapshot.is_none();
                tasks.push(load_snapshot(tab, parts, &mut self.checkouts, orders));
            }
        }
        Task::batch(tasks)
    }

    /// What changed work tree files need read again: the status, and the
    /// submodules when a file in one of them (or `.gitmodules`,
    /// `.gitattributes`) changed. No paths means too many to list.
    pub(super) fn worktree_parts(&self, id: RepoId, paths: &[PathBuf]) -> Parts {
        let subs = self
            .tabs
            .iter()
            .find(|t| t.repo.id() == id)
            .and_then(|t| t.snapshot.as_ref())
            .map(|s| s.submodules.as_slice())
            .unwrap_or_default();
        let modules = paths.is_empty()
            || paths.iter().any(|p| {
                p.as_path() == std::path::Path::new(".gitmodules")
                    || p.as_path() == std::path::Path::new(".gitattributes")
                    || subs.iter().any(|s| p.starts_with(&s.path))
            });
        Parts {
            modules,
            ..Parts::STATUS
        }
    }

    /// ⌘R: everything, the history included.
    pub(super) fn refresh_active(&mut self) -> Task<Message> {
        match self.active_tab_mut() {
            Some(tab) => {
                tab.refresh.queue_manual();
                self.load_due()
            }
            None => Task::none(),
        }
    }

    /// The order read for a repository, unless the user has set one since.
    pub(super) fn on_worktree_order(
        &mut self,
        common_dir: PathBuf,
        order: Vec<PathBuf>,
    ) -> Task<Message> {
        let order = self
            .worktree_orders
            .entry(common_dir.clone())
            .or_insert(order);
        for tab in &mut self.tabs {
            if tab.repo.common_dir() == common_dir {
                tab.worktrees.set_order(order.clone());
            }
        }
        Task::none()
    }

    pub(super) fn on_loaded(
        &mut self,
        id: RepoId,
        result: Result<Arc<Snapshot>, String>,
    ) -> Task<Message> {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.repo.id() == id)
            && self
                .checkouts
                .get(&tab.repo.handle().git_dir)
                .is_some_and(|c| c.phase == CheckoutPhase::Refreshing(id))
        {
            self.checkouts.remove(&tab.repo.handle().git_dir);
        }
        // The order the user put the repository's worktree cards in.
        let worktree_order = self
            .tabs
            .iter()
            .find(|t| t.repo.id() == id)
            .and_then(|t| self.worktree_orders.get(t.repo.common_dir()))
            .cloned()
            .unwrap_or_default();
        let tree = self.state.layout.working_tree_dirs;
        if let Ok(snap) = &result {
            // The main tree comes first.
            let linked = snap.worktrees.iter().skip(1);
            self.linked_trees
                .extend(linked.map(|tree| tree.path.clone()));
        }
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let completed = tab.refresh.finish_load();
        if tab.stage_update == Some(StageUpdate::Refreshing)
            && !(completed.pending.status || completed.pending.refs || completed.pending.config)
        {
            tab.stage_update = None;
            tab.changes.clear_pending_stage();
        }
        // The refresh asked for is done once no read is left queued.
        let refreshed = completed.manually_refreshed;
        let touched = completed.touched;
        // A page requested while this load ran arrives with the next one.
        if completed.pending.is_empty() {
            tab.history.snapshot_loaded();
        }
        let mut tasks = Vec::new();
        let mut reveal = false;
        let mut relink = false;
        let mut resolver = super::conflict_session::Followed::default();
        let common = tab.repo.common_dir().to_path_buf();
        // A read that may show a tree removed outside gf (a terminal, an
        // agent): a new worktree list, or this tree's own failure.
        let check_gone = result.as_ref().map_or(true, |snap| snap.loaded.refs);
        let mut failed = None;
        match result {
            Ok(snap) => {
                if !tab.sidebar.retain_existing(&snap) && tab.history.revision().is_some() {
                    tab.history.set_revision(None);
                }
                // A file that moved between groups keeps its diff visible.
                let followed = tab.changes.follow(&snap.status.entries);
                if snap.loaded.status {
                    tab.conflict_files = snap
                        .status
                        .entries
                        .iter()
                        .filter_map(|entry| match entry {
                            gf_core::model::StatusEntry::Conflicted { path, .. } => {
                                Some(path.clone())
                            }
                            _ => None,
                        })
                        .collect();
                    tab.conflict_files.sort_unstable();
                    tab.conflict_completed
                        .retain(|path| !tab.conflict_files.contains(path));
                }
                let reload = refreshed
                    || tab
                        .conflict
                        .as_ref()
                        .is_some_and(|conflict| touched.includes(&conflict.path));
                resolver = Self::follow_operation(tab, &snap, reload);
                tasks.extend(resolver.task.take());
                // A merge / rebase gf started and that stopped on
                // conflicts has ended some other way (commit box, terminal,
                // abort): continuing a later one must not record it. A
                // Continue already running holds its own copy.
                if snap.state.is_clean() {
                    tab.undo.set_pending(None, &tab.repo.handle().git_dir);
                }
                // A commit waiting for a longer history (`reveal`).
                reveal = snap.loaded.history
                    && tab.history.revision().is_none()
                    && snap.history_all_branches == tab.all_branches
                    && (snap.history_limit >= tab.history.head_limit() || !snap.history.more);
                // A long history (a full page) loads much faster with a
                // commit-graph: write one in the background if missing.
                if !tab.graph_checked && snap.history.more {
                    tab.graph_checked = true;
                    tasks.push(write_commit_graph(tab.repo.clone()));
                }
                // Which tags push would publish needs every remote's tag
                // list. Each remote is listed once a session, in the
                // background: a missing list, or one gone stale since (a
                // tag pushed from a terminal, another machine).
                let unlisted = remotes_to_list(&snap, &tab.remote_tags_listed);
                if !unlisted.is_empty() {
                    tab.remote_tags_listed.extend(unlisted.iter().cloned());
                    tasks.push(list_remote_tags(tab.repo.clone(), unlisted));
                }
                // The branch shown instead of HEAD only moves with refs.
                let refs = snap.loaded.refs;
                let status = snap.loaded.status;
                if status || refs {
                    tab.files.touch(&touched);
                    tab.find_in_files.files_changed();
                }
                relink = tab
                    .snapshot
                    .as_ref()
                    .is_none_or(|old| old.remotes != snap.remotes);
                if refs {
                    tab.worktrees.set_order(worktree_order);
                    tab.worktrees
                        .set_home(super::dialogs::worktrees_home(&tab.repo));
                    tab.worktrees.set_worktrees(&snap.worktrees);
                }
                let behind = parts_behind_head(tab.snapshot.as_deref(), &snap);
                if !behind.is_empty() {
                    tab.refresh.queue(behind, Touched::default());
                }
                tab.snapshot = Some(snap);
                tab.error = None;
                tab.folder_gone_noted = false;
                if let Some(rev) = tab.history.revision().map(str::to_owned)
                    && refs
                {
                    // A branch's work may now meet its base elsewhere.
                    let work = tab.history.work().map(|w| w.branch.clone());
                    tasks.push(match work {
                        // Found again only once a branch moved: finding it
                        // takes a dozen git runs.
                        Some(full) if tab.history.file_revision.is_none() => {
                            let tips = super::work_history::branch_tips(tab);
                            if tab.work_tips == Some(tips) {
                                Task::none()
                            } else {
                                tab.work_tips = Some(tips);
                                super::work_history::find_work(
                                    tab,
                                    full,
                                    super::work_history::Asked::Again,
                                )
                            }
                        }
                        _ => load_history(tab, rev),
                    });
                }
                // Work tree diffs may have changed on disk: read the shown
                // one again if it moved between groups or its file changed
                // (not on every saved file).
                let stale = tab
                    .local_diff
                    .source()
                    .filter(|_| status)
                    .and_then(|s| match s {
                        DiffSource::WorkTree(p)
                        | DiffSource::Staged(p)
                        | DiffSource::Untracked(p) => touched.includes(p).then(|| s.clone()),
                        _ => None,
                    });
                // The selected file may have left the list (committed,
                // discarded), or this is the first status read.
                let first = tab.select_first_change(tree);
                if let Some(source) = followed.or(first).or(stale) {
                    tasks.push(load_diff(tab, source));
                }
                if refreshed {
                    self.flash(NoteKind::Info, "↻ refreshed");
                }
            }
            Err(e) => {
                tab.error = Some(e.clone());
                // A linked tree's folder may be gone: then its tab closes,
                // without an error (see `on_worktrees_gone`).
                if tab.repo.is_linked_worktree() {
                    failed = Some((id, e));
                } else {
                    self.log.note(NoteKind::Error, "refresh failed", vec![e]);
                }
            }
        }
        tasks.push(self.after_following(&id, resolver));
        if check_gone {
            tasks.push(self.check_gone_worktrees(&common, failed));
        }
        tasks.push(self.load_due());
        tasks.push(self.files_due(id));
        if let Some(at) = self.files_viewer(id) {
            tasks.push(self.base_due(at));
        }
        if self.code_dialog.is_some() && self.active_tab().is_some_and(|t| t.repo.id() == id) {
            tasks.push(self.base_due(super::edit_file::Viewer::Window));
        }
        if reveal {
            tasks.push(self.reveal_pending(id));
        }
        if relink {
            tasks.push(self.relink_requests(&id));
        }
        if let Some(tab) = self.tabs.get_mut(self.active).filter(|t| t.repo.id() == id)
            && !tab.worktrees.cards().is_empty()
            && let Some(path) = self.worktree_reveal.take_if(|p| p == tab.repo.cwd())
        {
            tasks.push(tab.worktrees.reveal_card(&path, &self.tokens));
        }
        // Commits and branch moves in any tree show up as ref changes here.
        tasks.push(self.request_worktrees(id));
        Task::batch(tasks)
    }

    /// Looks, off the UI thread, for linked trees of the repository at
    /// `common` whose folder is gone (see `folder_gone`). `failed` is a
    /// linked tree's failed refresh, reported unless its folder is gone.
    /// The shells of agents are looked at too: one that removed its own tree
    /// runs on there.
    fn check_gone_worktrees(
        &self,
        common: &Path,
        failed: Option<(RepoId, String)>,
    ) -> Task<Message> {
        let trees: Vec<(RepoId, PathBuf, PathBuf)> = self
            .tabs
            .iter()
            .filter(|t| t.repo.is_linked_worktree() && t.repo.common_dir() == common)
            .map(|t| {
                let repo = &t.repo;
                let git_dir = repo.handle().git_dir.clone();
                (repo.id(), repo.cwd().to_path_buf(), git_dir)
            })
            .collect();
        let agents: Vec<(u64, PathBuf)> = self
            .tabs
            .iter()
            .flat_map(|t| t.terminal.agent_folders())
            .collect();
        let linked: Vec<PathBuf> = match agents.is_empty() {
            true => Vec::new(),
            false => self.linked_trees.iter().cloned().collect(),
        };
        if trees.is_empty() && agents.is_empty() && failed.is_none() {
            return Task::none();
        }
        let common = common.to_path_buf();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let gone = trees
                        .into_iter()
                        .filter(|(_, cwd, git_dir)| folder_gone(cwd, git_dir, &common))
                        .map(|(id, _, _)| id)
                        .collect();
                    let missing = |path: &Path| matches!(path.try_exists(), Ok(false));
                    let agents = agents
                        .into_iter()
                        .map(|(shell, folder)| {
                            let gone = missing(&folder)
                                && linked
                                    .iter()
                                    .any(|tree| folder.starts_with(tree) && missing(tree));
                            (shell, folder, gone)
                        })
                        .collect();
                    (gone, agents)
                })
                .await
                .unwrap_or_default()
            },
            move |(gone, agents)| Message::WorktreesGone(gone, agents, failed.clone()),
        )
    }

    /// Closes the tabs of linked trees whose folder is gone: removed
    /// outside gf, they have nothing left to show. (A removal gf ran closes
    /// them itself, see `on_op_done`.) A tab whose terminal still runs a
    /// program, or that holds unsaved edits, stays open, noted once, so
    /// nothing is stopped or lost unasked.
    pub(super) fn on_worktrees_gone(
        &mut self,
        gone: Vec<RepoId>,
        agents: Vec<(u64, PathBuf, bool)>,
        failed: Option<(RepoId, String)>,
    ) -> Task<Message> {
        for (shell, folder, gone) in agents {
            for tab in &mut self.tabs {
                tab.terminal.set_folder_gone(shell, folder.clone(), gone);
            }
        }
        // First: its tab then has nothing running that would keep it.
        let closed = self.close_gone_agents();
        if let Some((id, e)) = failed
            && !gone.contains(&id)
            && self.tabs.iter().any(|t| t.repo.id() == id)
        {
            self.log.note(NoteKind::Error, "refresh failed", vec![e]);
        }
        let mut tasks = vec![closed];
        for id in gone {
            let Some(i) = self.tabs.iter().position(|t| t.repo.id() == id) else {
                continue;
            };
            let tab = &self.tabs[i];
            if tab.terminal.running().is_empty() && self.unsaved_files_of(i).is_empty() {
                let name = tab.name();
                tasks.push(self.drop_tab_noting(
                    i,
                    format!("closed {name} — its folder was removed outside gf"),
                ));
            } else {
                self.keep_gone_tab(i);
            }
        }
        Task::batch(tasks)
    }

    /// Closes the shells of agents at rest in a removed worktree: no view
    /// shows that tree any more, so nothing else would lead to them. One at
    /// work or asking stays until it rests.
    pub(super) fn close_gone_agents(&mut self) -> Task<Message> {
        let done: Vec<(RepoId, u64)> = self
            .tabs
            .iter()
            .flat_map(|t| {
                let repo = t.repo.id();
                t.terminal
                    .done_in_gone_folder()
                    .map(move |shell| (repo, shell))
            })
            .collect();
        if done.is_empty() {
            return Task::none();
        }
        let mut tasks: Vec<_> = done
            .iter()
            .map(|&(_, shell)| self.close_terminal(shell))
            .collect();
        self.flash(
            NoteKind::Info,
            "closed an agent's shell — its worktree was removed",
        );
        // A tab kept only for that program has nothing left.
        let kept = self.tabs.iter().filter(|t| t.folder_gone_noted);
        let kept: Vec<RepoId> = kept
            .map(|t| t.repo.id())
            .filter(|id| done.iter().any(|(repo, _)| repo == id))
            .collect();
        if !kept.is_empty() {
            tasks.push(self.on_worktrees_gone(kept, Vec::new(), None));
        }
        Task::batch(tasks)
    }

    /// Tab `i` stays though its folder is gone: says once what it holds.
    fn keep_gone_tab(&mut self, i: usize) {
        let unsaved = self.unsaved_files_of(i);
        let tab = &mut self.tabs[i];
        if std::mem::replace(&mut tab.folder_gone_noted, true) {
            return;
        }
        let running = tab.terminal.running();
        let mut lines = Vec::new();
        if !running.is_empty() {
            lines.push(format!(
                "Still running in its terminal: {}",
                running.join(", ")
            ));
        }
        lines.extend(
            unsaved
                .iter()
                .map(|file| format!("Unsaved edits to {file}")),
        );
        lines.push("The tab stays open: close it when you are done with that.".to_owned());
        let title = format!("the folder of {} was removed", tab.name());
        self.log.note(NoteKind::Error, title, lines);
    }

    /// Reads the working trees' statuses for tab `id` when its worktrees
    /// view is on screen; nothing otherwise (see `worktrees::State`).
    pub(super) fn request_worktrees(&mut self, id: RepoId) -> Task<Message> {
        if !self.state.layout.show_refs || self.active_tab().is_none_or(|tab| tab.repo.id() != id) {
            return Task::none();
        }
        if self.refs_mode() != crate::features::worktrees::RefsMode::Worktrees {
            return Task::none();
        }
        let open: Vec<PathBuf> = self
            .tabs
            .iter()
            .map(|t| t.repo.cwd().to_path_buf())
            .collect();
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let here = tab.repo.cwd().to_path_buf();
        tab.worktrees.set_tabs(open, here);
        tab.worktrees
            .request(&tab.repo)
            .map(move |m| Message::WorktreesOf(id, m))
    }

    /// Runs a repository operation; reports and refreshes when done.
    pub(super) fn op<F, Fut>(
        &mut self,
        label: impl Into<String>,
        kind: OpKind,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        self.op_recorded(label, kind, None, f)
    }

    /// [`Self::op`] that records an undo step: `record`'s scope is
    /// captured before and after the operation (see `crate::undo`).
    pub(super) fn op_recorded<F, Fut>(
        &mut self,
        label: impl Into<String>,
        kind: OpKind,
        record: Option<Record>,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.clone();
        self.op_recorded_in(repo, label, kind, record, f)
    }

    /// [`Self::op_recorded`] on `repo`, not on the active tab's.
    pub(super) fn op_recorded_in<F, Fut>(
        &mut self,
        repo: Repository,
        label: impl Into<String>,
        kind: OpKind,
        record: Option<Record>,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        if let Some(tab) = self.tab_mut(repo.id()) {
            match &kind {
                OpKind::ResolveConflict(path) => {
                    tab.conflict_session.staging = Some(path.clone());
                }
                // A commit is what ends a merge.
                OpKind::Commit => tab.conflict_session.leave(),
                _ => {}
            }
        }
        // Deleting a tree's folder can take seconds: its card says so at
        // once, in every tab on the repository.
        if let OpKind::RemoveWorktrees { paths, .. } = &kind {
            let common = repo.common_dir();
            for tab in self
                .tabs
                .iter_mut()
                .filter(|t| t.repo.common_dir() == common)
            {
                tab.worktrees.start_removing(paths);
            }
        }
        Self::recorded_task(repo, label, kind, record, f)
    }

    /// Copies the files the `.worktreeinclude` of the tree `from` lists into
    /// the new tree at `to`, in the background. A file that could not be
    /// copied fails the step, so it is reported, not only logged.
    fn copy_included(&self, from: RepoId, to: PathBuf) -> Task<Message> {
        let Some(tab) = self.tabs.iter().find(|t| t.repo.id() == from) else {
            return Task::none();
        };
        Self::recorded_task(
            tab.repo.clone(),
            format!("copy {} files", gf_git::INCLUDE_FILE),
            OpKind::CopyIncluded,
            None,
            move |r| async move {
                let copy = r.copy_included(&to).await?;
                if copy.failed.is_empty() {
                    Ok(())
                } else {
                    Err(gf_core::GfError::Other(copy.failure_lines().join("\n")))
                }
            },
        )
    }

    fn recorded_task<F, Fut>(
        repo: Repository,
        label: impl Into<String>,
        kind: OpKind,
        record: Option<Record>,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        let id = repo.id();
        let label = label.into();
        let fut = f(repo.clone());
        let step_label = label.clone();
        Task::perform(
            async move {
                let before = match record {
                    Some(r) => match before_or_refuse(&repo, r).await {
                        Ok(b) => b,
                        Err(e) => return (Err(e), None),
                    },
                    None => None,
                };
                let result = fut.await;
                let step = match before {
                    Some(b) => finish(&repo, step_label, b, result.is_ok()).await,
                    None => None,
                };
                (result, step)
            },
            move |(result, step)| Message::OpDone {
                repo: id,
                label: label.clone(),
                kind: kind.clone(),
                result,
                step,
            },
        )
    }

    /// Keep the commit box and checkboxes in sync while writing the index.
    pub(super) fn stage_op<F, Fut>(
        &mut self,
        label: impl Into<String>,
        record: Option<Record>,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        if tab.stage_update.is_some() || tab.commit.is_committing() {
            self.flash(NoteKind::Info, "wait for staged changes to update");
            return Task::none();
        }
        let git_dir = tab.repo.handle().git_dir.clone();
        tab.stage_update = Some(StageUpdate::Running);
        self.op_recorded(
            label,
            OpKind::Stage {
                git_dir,
                file: None,
            },
            record,
            f,
        )
    }

    /// Reflect each click immediately and serialize the actual Git index writes.
    pub(super) fn queue_stage_files(
        &mut self,
        paths: Vec<PathBuf>,
        checked: bool,
    ) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        if tab.commit.is_committing() || paths.is_empty() {
            return Task::none();
        }
        let running = tab.stage_update == Some(StageUpdate::Running);
        let repo = tab.repo.clone();
        let git_dir = repo.handle().git_dir.clone();
        for path in &paths {
            tab.changes.set_pending_stage(path.clone(), checked);
        }
        tab.stage_update = Some(StageUpdate::Running);
        let queue = self
            .stage_files
            .entry(git_dir.clone())
            .or_insert_with(|| FileStages {
                repo,
                current: None,
                waiting: VecDeque::new(),
            });
        queue
            .waiting
            .extend(paths.into_iter().map(|path| (path, checked)));
        if running {
            Task::none()
        } else {
            self.next_file_stage(&git_dir).unwrap_or_else(Task::none)
        }
    }

    fn next_file_stage(&mut self, git_dir: &Path) -> Option<Task<Message>> {
        let queue = self.stage_files.get_mut(git_dir)?;
        let Some((path, checked)) = queue.waiting.pop_front() else {
            self.stage_files.remove(git_dir);
            return None;
        };
        queue.current = Some((path.clone(), checked));
        let label = format!(
            "{} {}",
            if checked { "stage" } else { "unstage" },
            path.display()
        );
        let kind = OpKind::Stage {
            git_dir: git_dir.to_path_buf(),
            file: Some(path.clone()),
        };
        let paths = vec![path];
        let record = Record::new(crate::undo::index(paths.clone()));
        Some(Self::recorded_task(
            queue.repo.clone(),
            label,
            kind,
            Some(record),
            move |r| async move {
                if checked {
                    r.stage(&paths).await
                } else {
                    r.unstage(&paths).await
                }
            },
        ))
    }

    /// Network operation with live progress and cancel (Esc).
    pub(super) fn sync_op<F, Fut>(
        &mut self,
        label: impl Into<String>,
        kind: OpKind,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository, RunOptions) -> Fut + Send + 'static,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        let done = kind.clone();
        self.sync_op_telling(label, kind, move |repo, opts| {
            let run = f(repo, opts);
            async move { run.await.map(|()| done) }
        })
    }

    /// [`Self::sync_op`] whose success says what to do next.
    pub(super) fn sync_op_telling<F, Fut>(
        &mut self,
        label: impl Into<String>,
        kind: OpKind,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository, RunOptions) -> Fut + Send + 'static,
        Fut: Future<Output = gf_core::Result<OpKind>> + Send + 'static,
    {
        if self.sync.is_some() {
            self.flash(NoteKind::Error, "another fetch/pull/push is still running");
            return Task::none();
        }
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let repo = tab.repo.clone();
        let id = repo.id();
        let label = label.into();
        // A pull moves the branch; let it be undone.
        let record = matches!(kind, OpKind::Pull(_)).then(|| Record::head(HeadMode::Keep));
        let step_label = label.clone();
        let token = CancellationToken::new();
        self.sync = Some((
            toolbar::Sync {
                label: label.clone(),
                progress: None,
            },
            token.clone(),
        ));

        let stream = iced::stream::channel(
            64,
            async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
                let (ptx, mut prx) = tokio::sync::mpsc::unbounded_channel();
                let before = match record {
                    Some(r) => before_or_refuse(&repo, r).await.ok().flatten(),
                    None => None,
                };
                let fut = f(
                    repo.clone(),
                    RunOptions {
                        cancel: Some(token),
                        progress: Some(ptx),
                        stop_at: None,
                        max_stdout: None,
                        line_limit: None,
                        lines: None,
                    },
                );
                tokio::pin!(fut);
                let result = loop {
                    tokio::select! {
                        Some(p) = prx.recv() => {
                            let _ = out.send(Message::SyncProgress(p)).await;
                        }
                        r = &mut fut => break r,
                    }
                };
                let ok = result.is_ok();
                let step = match before {
                    Some(b) => finish(&repo, step_label, b, ok).await,
                    None => None,
                };
                let (kind, result) = match result {
                    Ok(done) => (done, Ok(())),
                    Err(error) => (kind, Err(error)),
                };
                let _ = out
                    .send(Message::OpDone {
                        repo: id,
                        label,
                        kind,
                        result,
                        step,
                    })
                    .await;
            },
        );
        Task::run(stream, |m| m)
    }

    pub(super) fn checkout_pending(&self) -> bool {
        self.active_tab()
            .is_some_and(|tab| self.checkouts.contains_key(&tab.repo.handle().git_dir))
    }

    /// Reserve the worktree before launching any part of the switch.
    pub(super) fn begin_checkout(
        &mut self,
        target: String,
        phase: CheckoutPhase,
    ) -> Option<PathBuf> {
        let git_dir = self.active_tab()?.repo.handle().git_dir.clone();
        let std::collections::hash_map::Entry::Vacant(entry) =
            self.checkouts.entry(git_dir.clone())
        else {
            return None;
        };
        entry.insert(Checkout { target, phase });
        Some(git_dir)
    }

    pub(super) fn checkout_op<F, Fut>(
        &mut self,
        target: String,
        label: impl Into<String>,
        record: Record,
        f: F,
    ) -> Task<Message>
    where
        F: FnOnce(Repository) -> Fut,
        Fut: Future<Output = gf_core::Result<()>> + Send + 'static,
    {
        let Some(git_dir) = self.begin_checkout(target, CheckoutPhase::Running) else {
            return Task::none();
        };
        self.op_recorded(label, OpKind::Checkout(git_dir), Some(record), f)
    }

    pub(super) fn on_op_done(
        &mut self,
        id: RepoId,
        label: String,
        kind: OpKind,
        result: Result<(), GfError>,
        recorded: bool,
    ) -> Task<Message> {
        if let Some(tab) = self.tab_mut(id) {
            if result.is_err() {
                tab.conflict_session.stay();
            }
            if let OpKind::ResolveConflict(path) = &kind {
                tab.conflict_session.staging.take_if(|p| p == path);
            }
        }
        // The resolver moves on to the next conflicted file once this one
        // is staged (when it still shows this file).
        let mut next_conflict = None;
        if let OpKind::ResolveConflict(path) = &kind
            && let Some(tab) = self.tab_mut(id)
        {
            if result.is_ok() && !tab.conflict_completed.contains(path) {
                tab.conflict_completed.push(path.clone());
                tab.conflict_files.retain(|file| file != path);
                tab.conflict_drafts.remove(path);
            }
            if result.is_ok() && tab.conflict.as_ref().is_some_and(|c| c.path == *path) {
                next_conflict = tab
                    .conflict_files
                    .iter()
                    .find(|file| *file > path)
                    .or_else(|| tab.conflict_files.first())
                    .cloned();
            }
            if let Some(conflict) = Self::conflict_of(tab, path) {
                conflict.saving(false);
                if result.is_ok() {
                    conflict.resolved_on_disk();
                }
                if let Err(error) = &result {
                    conflict.operation_failed(&error.to_string());
                }
            }
        }
        let mut restored = None;
        if let OpKind::RestoreConflict(path) = &kind {
            let result = result.as_ref().copied().map_err(ToString::to_string);
            restored = Some(self.conflict_restored(id, path, result));
        }
        let edited = if let OpKind::SaveFile(request) = &kind {
            self.edit_saved(id, *request, result.clone())
        } else {
            Task::none()
        };
        let created = match &kind {
            OpKind::CreateFile(path) if result.is_ok() => self.file_created(id, path.clone()),
            OpKind::CreateFolder(path) if result.is_ok() => self.folder_created(id, path),
            _ => Task::none(),
        };
        let next_stage = if let OpKind::Stage { git_dir, file } = &kind {
            if result.is_err()
                && let Some(path) = file
                && self
                    .stage_files
                    .get(git_dir)
                    .is_none_or(|queue| !queue.waiting.iter().any(|(queued, _)| queued == path))
                && let Some(tab) = self.tab_mut(id)
            {
                tab.changes.forget_pending_stage(path);
            }
            self.next_file_stage(git_dir)
        } else {
            None
        };
        if matches!(kind, OpKind::Stage { .. } | OpKind::Commit)
            && next_stage.is_none()
            && let Some(tab) = self.tab_mut(id)
        {
            tab.stage_update = Some(StageUpdate::Refreshing);
        }
        if matches!(
            kind,
            OpKind::Fetch | OpKind::Push { .. } | OpKind::Pull(_) | OpKind::BringRequest { .. }
        ) {
            self.sync = None;
        }
        if let OpKind::Checkout(git_dir) = &kind {
            if result.is_ok() && self.tabs.iter().any(|tab| tab.repo.id() == id) {
                if let Some(checkout) = self.checkouts.get_mut(git_dir) {
                    checkout.phase = CheckoutPhase::RefreshQueued;
                }
            } else {
                self.checkouts.remove(git_dir);
            }
        }
        let refresh = if let Some(next) = next_stage {
            next
        } else if matches!(kind, OpKind::Stage { .. }) {
            self.request_parts(id, Parts::STATUS)
        } else if kind == OpKind::CopyIncluded {
            // Only ignored files changed: nothing any view shows.
            Task::none()
        } else if let OpKind::DeleteBranches(git_dir) = &kind {
            self.deleting_branches.remove(git_dir);
            self.request_touched(
                id,
                Parts {
                    refs: true,
                    config: true,
                    ..Parts::default()
                },
                Touched::default(),
            )
        } else {
            self.request_refresh(id)
        };
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == id);
        let mut tasks = vec![refresh, edited, created];
        tasks.extend(restored);
        if let Some(next) = next_conflict.filter(|_| active) {
            tasks.push(
                self.update(Message::Changes(crate::features::changes::Message::Select(
                    next,
                    crate::features::changes::Group::Conflicts,
                ))),
            );
        }
        // Close the tabs of the trees that are gone, also when a cleanup
        // stopped part-way.
        if let OpKind::RemoveWorktrees { paths, drop_edits } = &kind {
            // The cards were marked when it started (see `op_recorded`):
            // the deleted trees leave the panels now, the rest come back.
            for tab in &mut self.tabs {
                tab.worktrees.finish_removing(paths, |p| !p.exists());
            }
            // Tabs keep resolved paths: resolve the (still existing) parent.
            let gone: Vec<PathBuf> = paths
                .iter()
                .filter(|p| !p.exists())
                .flat_map(|p| {
                    let resolved = p
                        .parent()
                        .and_then(crate::platform::canonicalize)
                        .zip(p.file_name())
                        .map(|(d, n)| d.join(n));
                    std::iter::once(p.clone()).chain(resolved)
                })
                .collect();
            // A removed tree is not a repository to come back to: drop it
            // from the recent list too (welcome page and open window).
            let before = self.state.recent.len();
            self.state.forget_repos(&gone);
            if self.state.recent.len() != before {
                for g in &gone {
                    if let Some(p) = self.picker.as_mut() {
                        p.forgotten(g);
                    }
                }
            }
            for i in (0..self.tabs.len()).rev() {
                if gone.iter().any(|p| self.tabs[i].repo.cwd().starts_with(p)) {
                    // Typed since the question, or never asked about.
                    if !drop_edits && !self.unsaved_files_of(i).is_empty() {
                        self.keep_gone_tab(i);
                        continue;
                    }
                    // Its folder is gone: nothing to ask about.
                    tasks.push(self.drop_tab(i));
                }
            }
        }
        if let OpKind::Undo { redo } = kind {
            tasks.push(self.on_undo_done(id, redo, result.is_ok()));
        }
        // The tree is there: what follows a new one goes on.
        let mut no_base = None;
        let result = match (&kind, result) {
            (OpKind::AddWorktree { .. }, Err(e @ GfError::BaseNotKept { .. })) => {
                no_base = Some(e.to_string());
                Ok(())
            }
            (_, result) => result,
        };
        match result {
            Ok(()) => {
                if active && !matches!(kind, OpKind::Undo { .. } | OpKind::CopyIncluded) {
                    self.flash_offer(
                        NoteKind::Info,
                        format!("✓ {}", truncate(&label, 60)),
                        recorded.then_some(Offer::Undo),
                    );
                }
                if let OpKind::BringRequest {
                    branch,
                    head,
                    brought,
                } = &kind
                    && active
                {
                    tasks.push(self.request_brought(branch.clone(), head.clone(), *brought));
                }
                if let OpKind::AddWorktree {
                    path,
                    open,
                    include,
                } = &kind
                {
                    if *include {
                        tasks.push(self.copy_included(id, path.clone()));
                    }
                    if *open {
                        tasks.push(self.update(Message::Open(path.clone())));
                    }
                    // Last: over what the rest says.
                    if let Some(why) = no_base {
                        self.note_no_base(&label, &why);
                    }
                }
                if let Some(tab) = self.tab_mut(id)
                    && kind == OpKind::Commit
                {
                    tab.commit.committed();
                }
            }
            Err(err) => {
                if kind == OpKind::Commit
                    && let Some(tab) = self.tab_mut(id)
                {
                    tab.commit.commit_failed();
                }
                let e = err.to_string();
                if !active {
                    self.log
                        .note(NoteKind::Error, format!("{label} failed"), vec![e]);
                    return Task::batch(tasks);
                }
                if matches!(err, GfError::Cancelled) {
                    self.flash(NoteKind::Info, format!("{label} cancelled"));
                    return Task::batch(tasks);
                }
                // Offer the next step for common push/pull failures;
                // anything else gets the failure report.
                let can_ask = self.dialog.is_none()
                    && self.code_dialog.is_none()
                    && self.rebase_editor().is_none();
                // An HTTPS server that wants a login: ask for it, then run
                // the same push/pull/fetch again.
                let wants_login = can_ask
                    && git_actions::needs_login(&e)
                    && git_actions::auth_server(&e).is_some();
                let asked = if wants_login {
                    let retry = super::settings::retry_after_login(&kind, &label, id);
                    tasks.push(self.ask_login_for(&label, &e, retry));
                    true
                } else {
                    match &kind {
                        // The viewer says it, beside the text.
                        OpKind::SaveFile(request) if self.shows_viewer(id, *request) => true,
                        OpKind::Push {
                            branch: Some(branch),
                            to: None,
                            tags,
                            ..
                        } if can_ask && e.contains(gf_git::CONFIGURED_PUSH_REWRITES) => {
                            tasks.push(self.confirm(Confirm::delete(
                            "Push may overwrite remote refs",
                            vec![
                                "Git is configured to force updates, delete refs or mirror the remote.".into(),
                                "Review the remote configuration before continuing.".into(),
                            ],
                            "Push with configured rules",
                            Purpose::Push {
                                repo: id,
                                branch: branch.clone(),
                                to: None,
                                tags: tags.clone(),
                                allow_configured_rewrites: true,
                            },
                        )));
                            true
                        }
                        OpKind::Push {
                            branch,
                            to,
                            offer_force: true,
                            ..
                        } if can_ask
                            && (e.contains("non-fast-forward") || e.contains("fetch first")) =>
                        {
                            // Overwrites commits on the remote: a deletion.
                            let ask = self.confirm(Confirm::delete(
                                "Push rejected",
                                vec![
                                    "The remote branch has commits you don't have.".into(),
                                    "Usually: pull first, then push again.".into(),
                                    "Force-with-lease overwrites the remote branch, but only if"
                                        .into(),
                                    "nobody pushed since your last fetch.".into(),
                                ],
                                "Force push (with lease)",
                                Purpose::ForcePush {
                                    branch: branch.clone(),
                                    to: to.clone(),
                                },
                            ));
                            tasks.push(ask);
                            true
                        }
                        OpKind::Pull(
                            PullMode::FastForwardOnly | PullMode::FastForwardWithAutostash,
                        ) if can_ask
                            && (e.contains("Not possible to fast-forward")
                                || e.contains("divergent")
                                || e.contains("reconcile")) =>
                        {
                            let ask = self.confirm(
                                Confirm::change(
                                    "pull-strategy",
                                    "Branches have diverged",
                                    vec![
                                        "Your branch and its upstream both have new commits."
                                            .into(),
                                        "Choose how to combine them:".into(),
                                    ],
                                    "Pull",
                                    Purpose::PullStrategy(id),
                                )
                                .always()
                                .check(
                                    "rebase my commits on top (instead of a merge commit)",
                                    false,
                                ),
                            );
                            tasks.push(ask);
                            true
                        }
                        OpKind::Pull(PullMode::FastForwardOnly)
                            if can_ask
                                && e.contains("local changes")
                                && e.contains("overwritten") =>
                        {
                            let ask = self.confirm(
                            Confirm::change(
                                "pull-autostash",
                                "Local changes overlap the pull",
                                vec![
                                    "Git stopped before updating your working tree.".into(),
                                    "Temporarily stash tracked changes, pull, and reapply them? Reapplying can produce conflicts.".into(),
                                ],
                                "Stash and pull",
                                Purpose::Pull { repo: id, mode: PullMode::FastForwardWithAutostash },
                            )
                            .always(),
                        );
                            tasks.push(ask);
                            true
                        }
                        _ => false,
                    }
                };
                let mut lines = vec![e.clone()];
                if let Some(hint) = git_actions::hint_for_error(&[], &e) {
                    lines.push(format!("hint: {hint}"));
                }
                self.log
                    .note(NoteKind::Error, format!("{label} failed"), lines);
                self.flash_offer(
                    NoteKind::Error,
                    format!("✗ {} — see log", truncate(&label, 40)),
                    recorded.then_some(Offer::Undo),
                );
                if !asked {
                    tasks.push(self.show_failure(&label, &e));
                }
            }
        }
        if active {
            tasks.push(self.restore_focus());
        }
        Task::batch(tasks)
    }

    /// Reports a failed git command in a dialog: git's own words, what
    /// most likely happened and what to do (see [`git_actions::diagnose`]).
    /// Left out while another dialog or the rebase editor is open, so it
    /// never replaces a question; the command log still has the details.
    pub(super) fn show_failure(&mut self, label: &str, error: &str) -> Task<Message> {
        if self.dialog.is_some() || self.code_dialog.is_some() || self.rebase_editor().is_some() {
            return Task::none();
        }
        if let Some((branch, path)) = git_actions::worktree_conflict(error)
            && let Some(wt) = self.worktree_to_open(&path)
        {
            return self.ask_worktree_tab(&branch, wt);
        }
        let d = git_actions::diagnose(error);
        let mut body = vec![format!("{} failed — git said:", truncate(label, 60))];
        body.extend(
            git_actions::error_excerpt(error, 6)
                .into_iter()
                .map(|l| format!("  {l}")),
        );
        body.push(String::new());
        body.push(format!("What happened: {}", d.cause));
        body.push(String::new());
        body.push("What to do:".into());
        body.extend(
            d.steps
                .iter()
                .enumerate()
                .map(|(i, s)| format!("  {}. {s}", i + 1)),
        );
        self.open_dialog(Dialog::notice(d.title, body, Purpose::Failure))
    }

    /// `path` as a worktree of the active repository that can be opened
    /// (a missing one, listed as prunable, cannot).
    fn worktree_to_open(&self, path: &std::path::Path) -> Option<PathBuf> {
        let snap = self.active_tab()?.snapshot.as_deref()?;
        match snap.worktrees.iter().find(|w| w.path == path) {
            Some(w) if w.prunable || w.bare => None,
            _ => Some(path.to_path_buf()),
        }
    }
}

/// What an operation touches, for its undo step (see `crate::undo`).
#[derive(Debug, Clone)]
pub struct Record {
    pub scope: Scope,
    /// How HEAD moves back when the branch stays the same.
    pub mode: HeadMode,
    /// Commit message to put back in the commit box on undo.
    pub message: Option<String>,
    /// Applying / popping this stash entry: its files join the scope.
    pub stash_entry: Option<usize>,
    /// The changed files, read fresh when the operation starts, join the
    /// scope (the snapshot may be older than the last edit).
    pub changes: Option<Changes>,
    /// The confirmation promised ⌘Z: without a saved copy the operation
    /// does not run.
    pub required: bool,
    /// No copy of an ignored file: one like `.env` would leave its secrets
    /// in the object database.
    pub unless_ignored: bool,
}

/// Which changed files join a [`Record`]'s scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changes {
    /// Changes to tracked files and conflicts (what a hard reset throws away).
    Tracked,
    /// Untracked files too (stash).
    All,
}

impl Record {
    pub fn new(scope: Scope) -> Self {
        Self {
            scope,
            mode: HeadMode::Keep,
            message: None,
            stash_entry: None,
            changes: None,
            required: false,
            unless_ignored: false,
        }
    }

    /// Moves HEAD only (commit, reset, merge, checkout…).
    pub fn head(mode: HeadMode) -> Self {
        Self {
            mode,
            ..Self::new(Scope::head())
        }
    }

    pub fn with_message(mut self, message: String) -> Self {
        self.message = Some(message);
        self
    }

    pub fn with_stash_entry(mut self, index: usize) -> Self {
        self.stash_entry = Some(index);
        self
    }

    pub fn with_changes(mut self, changes: Changes) -> Self {
        self.changes = Some(changes);
        self
    }

    /// Refuse to run without a copy saved for undo.
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn unless_ignored(mut self) -> Self {
        self.unless_ignored = true;
        self
    }
}

/// [`capture_before`], or the error the operation fails with when the
/// record is required. `Ok(None)`: run without an undo step.
async fn before_or_refuse(
    repo: &Repository,
    record: Record,
) -> Result<Option<(Record, Capture)>, GfError> {
    if record.unless_ignored {
        for file in &record.scope.files {
            // Not knowing is no reason to copy it.
            if repo.is_ignored(file).await.unwrap_or(true) {
                return Ok(None);
            }
        }
    }
    let required = record.required;
    match capture_before(repo, record).await {
        Ok(b) => Ok(Some(b)),
        Err(e) if required => Err(GfError::Other(format!(
            "nothing was changed: couldn't keep a copy for undo ({e})"
        ))),
        Err(e) => {
            tracing::info!(error = %e, "no undo step for this operation");
            Ok(None)
        }
    }
}

/// Captures `record`'s scope before an operation. Fails when there is too
/// much to save or git could not be asked.
pub async fn capture_before(
    repo: &Repository,
    mut record: Record,
) -> Result<(Record, Capture), String> {
    if let Some(i) = record.stash_entry {
        let paths = repo.stash_paths(i).await.map_err(|e| e.to_string())?;
        record.scope.index.extend(paths.iter().cloned());
        record.scope.files.extend(paths);
    }
    if let Some(changes) = record.changes {
        let status = repo.status().await.map_err(|e| e.to_string())?;
        let paths: Vec<_> = crate::undo::changed_paths(&status)
            .into_iter()
            .filter(|p| {
                changes == Changes::All
                    || !status.entries.iter().any(|e| {
                        matches!(e, gf_core::model::StatusEntry::Untracked { path } if path == p)
                    })
            })
            .collect();
        record.scope.index.extend(paths.iter().cloned());
        record.scope.files.extend(paths);
    }
    // Folders (e.g. an untracked one) stand for the files in them, for
    // the index as well as for the work tree.
    let mut index = Scope {
        files: std::mem::take(&mut record.scope.index),
        ..Scope::default()
    };
    index
        .expand_files(repo.cwd())
        .and_then(|()| record.scope.expand_files(repo.cwd()))
        .map_err(|e| match e {
            gf_core::GfError::Unsupported(_) => {
                "too much to keep: over 64 MB or 5000 files".to_owned()
            }
            e => e.to_string(),
        })?;
    record.scope.index = index.files;
    let before = repo
        .capture(&record.scope)
        .await
        .map_err(|e| e.to_string())?;
    Ok((record, before))
}

/// The step, once the operation ran; `None` when it changed nothing.
/// A failed operation that moved HEAD is not recorded: it stopped half
/// way (e.g. a pull that hit conflicts mid-rebase), and undoing to or
/// from that state would only confuse.
pub async fn finish(
    repo: &Repository,
    label: String,
    (record, before): (Record, Capture),
    succeeded: bool,
) -> Option<Box<Step>> {
    let after = repo.capture(&record.scope).await.ok()?;
    if after == before {
        return None;
    }
    let mut step = Step::new(label, record.scope, before, after, record.mode);
    step.message = record.message;
    (succeeded || !step.moves_head()).then(|| Box::new(step))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_git::GitRunner;
    use gf_test_support::TestRepo;
    use std::path::PathBuf;

    #[test]
    fn a_read_that_finds_head_moved_asks_for_what_it_kept() {
        let at = |oid: &str, loaded: Parts| {
            let mut snap = Snapshot::default();
            snap.status.head.oid = Some(oid.repeat(40).parse().expect("oid"));
            snap.status.head.branch = Some("feat".into());
            snap.loaded = loaded;
            snap
        };
        let refs_and_modules = Parts {
            refs: true,
            modules: true,
            ..Parts::default()
        };
        let old = at("a", Parts::RELOAD);
        assert_eq!(
            parts_behind_head(Some(&old), &at("b", Parts::STATUS)),
            refs_and_modules
        );
        // The shared refs of a linked worktree read without submodules
        // (reading the refs reads the status too).
        let shared = Parts {
            refs: true,
            ..Parts::STATUS
        };
        assert_eq!(
            parts_behind_head(Some(&old), &at("b", shared)),
            Parts {
                modules: true,
                ..Parts::default()
            }
        );
        assert!(
            parts_behind_head(Some(&old), &at("b", Parts::ALL)).is_empty(),
            "read all"
        );
        let file_edit = parts_behind_head(Some(&old), &at("a", Parts::STATUS));
        assert!(file_edit.is_empty(), "file edit");
        assert!(
            parts_behind_head(None, &at("b", Parts::STATUS)).is_empty(),
            "first load"
        );
        let page = parts_behind_head(Some(&old), &at("b", Parts::HISTORY));
        assert!(page.is_empty(), "status not read");
        let mut switched = at("a", Parts::STATUS);
        switched.status.head.branch = Some("main".into());
        assert_eq!(
            parts_behind_head(Some(&old), &switched),
            refs_and_modules,
            "same commit, other branch"
        );
    }

    async fn open(repo: &TestRepo) -> Repository {
        let runner = GitRunner::new().with_cleared_env().with_env(repo.env());
        Repository::open(repo.path(), runner)
            .await
            .expect("open repository")
    }

    /// A tree's folder counts as removed only when something around it is
    /// still there: a volume not mounted now hides the parent as well.
    #[test]
    fn a_tree_on_an_unmounted_volume_is_not_gone() {
        let dir = tempfile::tempdir().expect("dir");
        let common = dir.path().join("repo/.git");
        let admin = common.join("worktrees/wt");
        std::fs::create_dir_all(&admin).expect("admin");
        let parent = dir.path().join("trees");
        std::fs::create_dir_all(&parent).expect("parent");
        // Removed with `rm -rf`: the parent stays, git still lists it.
        assert!(folder_gone(&parent.join("wt"), &admin, &common));
        // On a volume not mounted now: neither it nor its parent is there.
        let unmounted = dir.path().join("Volumes/ssd/wt");
        assert!(!folder_gone(&unmounted, &admin, &common));
        // Removed by git: its admin folder went with it.
        assert!(folder_gone(
            &unmounted,
            &common.join("worktrees/old"),
            &common
        ));
        // The whole repository is on that volume: nothing is sure.
        let elsewhere = dir.path().join("Volumes/ssd/.git");
        assert!(!folder_gone(
            &unmounted,
            &elsewhere.join("worktrees/wt"),
            &elsewhere
        ));
        // Still there.
        assert!(!folder_gone(&parent, &admin, &common));
    }

    /// Restored tabs: the shown one loads first, the others one at a
    /// time after it; a background tab's saved files wait until it is shown.
    #[tokio::test]
    async fn the_shown_tab_loads_first_and_background_tabs_wait() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        repo.commit_all("init");
        let home = tempfile::tempdir().expect("home");
        let (mut app, _) = {
            let paths = gf_config::AppPaths::under(home.path());
            let saved = crate::app::Saved::load(&paths);
            App::boot(paths, gf_config::Settings::default(), saved)
        };
        for _ in 0..3 {
            app.tabs.push(RepoTab::new(open(&repo).await, None));
        }
        app.active = 1;
        let loading = |app: &App| {
            app.tabs
                .iter()
                .map(|tab| tab.refresh.is_loading())
                .collect::<Vec<_>>()
        };

        let _ = app.load_due();
        assert_eq!(loading(&app), [false, true, false], "the shown tab alone");
        let _ = app.load_due();
        assert_eq!(
            loading(&app),
            [false, true, false],
            "nothing more meanwhile"
        );

        // The shown tab's load finishes: one background tab starts.
        let id = app.tabs[1].repo.id();
        let _ = app.on_loaded(id, Ok(Arc::default()));
        assert_eq!(loading(&app), [true, false, false]);
        let id = app.tabs[0].repo.id();
        let _ = app.on_loaded(id, Ok(Arc::default()));
        assert_eq!(loading(&app), [false, false, true]);
        let id = app.tabs[2].repo.id();
        let _ = app.on_loaded(id, Ok(Arc::default()));
        assert_eq!(loading(&app), [false, false, false]);

        // A saved file in a background tab waits for the tab to be shown.
        let id = app.tabs[0].repo.id();
        let _ = app.request_touched(id, Parts::STATUS, Touched::paths(&["a.txt".into()]));
        assert_eq!(loading(&app), [false, false, false]);
        app.active = 0;
        let _ = app.load_due();
        assert_eq!(loading(&app), [true, false, false], "read once shown");
        let completed = app.tabs[0].refresh.finish_load();
        assert!(completed.touched.includes(Path::new("a.txt")));
    }

    #[tokio::test]
    async fn a_branch_in_another_worktree_asks_for_its_tab() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        repo.commit_all("init");
        let home = tempfile::tempdir().expect("home");
        let (mut app, _) = {
            let paths = gf_config::AppPaths::under(home.path());
            let saved = crate::app::Saved::load(&paths);
            App::boot(paths, gf_config::Settings::default(), saved)
        };
        app.tabs.push(RepoTab::new(open(&repo).await, None));
        let tab = &mut app.tabs[0];
        let topic = |head| gf_core::model::Branch {
            name: gf_core::model::RefName::local_branch("topic"),
            target: "a".repeat(40).parse().expect("oid"),
            upstream: None,
            is_head: head,
        };
        tab.snapshot = Some(Arc::new(Snapshot {
            branches: [topic(false)].into(),
            worktrees: vec![gf_git::Worktree {
                path: "/wt/topic".into(),
                head: None,
                branch: Some("topic".into()),
                bare: false,
                locked: false,
                prunable: false,
            }],
            ..Snapshot::default()
        }));
        let _ = app.checkout(topic(false));
        let purpose = app.dialog.as_ref().map(|d| d.purpose.clone());
        assert!(
            matches!(purpose, Some(Purpose::OpenWorktreeTab(p)) if p.as_path() == std::path::Path::new("/wt/topic"))
        );

        // A failed switch with git's own words asks the same.
        app.dialog = None;
        let _ = app.show_failure(
            "switch to topic",
            "fatal: 'topic' is already used by worktree at '/wt/topic'",
        );
        assert!(matches!(
            app.dialog.as_ref().map(|d| &d.purpose),
            Some(Purpose::OpenWorktreeTab(_))
        ));
    }

    #[tokio::test]
    async fn a_hard_reset_saves_tracked_changes_read_when_it_starts() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        repo.commit_all("init");
        repo.write("a.txt", "edited after the last refresh\n");
        repo.write("scratch.log", "untracked\n");
        let r = open(&repo).await;
        let record = Record::new(Scope::head()).with_changes(Changes::Tracked);
        let (record, before) = capture_before(&r, record).await.expect("captured");
        assert_eq!(record.scope.files, [PathBuf::from("a.txt")]);
        assert_eq!(before.files.len(), 1);
        let all = Record::new(Scope::default()).with_changes(Changes::All);
        let (all, _) = capture_before(&r, all).await.expect("captured");
        assert_eq!(all.scope.files.len(), 2, "stash also keeps untracked files");
    }

    #[tokio::test]
    async fn a_required_copy_that_cannot_be_kept_stops_the_operation() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        repo.commit_all("init");
        let r = open(&repo).await;
        // A stash entry that does not exist cannot be read.
        let record = Record::new(Scope::default()).with_stash_entry(7);
        assert!(matches!(
            before_or_refuse(&r, record.clone()).await,
            Ok(None)
        ));
        let err = before_or_refuse(&r, record.required())
            .await
            .expect_err("refused");
        assert!(err.to_string().starts_with("nothing was changed"), "{err}");
    }
}
