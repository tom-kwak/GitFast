//! Opens repositories and manages the tab bar, switcher, dropdown, and repository picker.

use std::path::{Path, PathBuf};

use gf_core::model::RepoId;
use gf_git::{GitRunner, Repository};
use iced::Task;
use iced::widget::operation;

use super::dialogs::{Confirm, Purpose};
use super::edit_file::Viewer;
use super::{App, CheckoutPhase, Message, OpenView, undoing};
use crate::app_state::OpenTabs;
use crate::feature::{Feature, Update};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{self, Entry, Menu};
use crate::features::{dialog, diff_view, repo_picker, tab_list, tab_switcher, tabs};
use crate::nav::Pane;
use crate::repo_tab::RepoTab;
use crate::widgets;

/// Opens saved repositories in parallel and keeps their original order.
pub(super) fn restore_tabs(tabs: &OpenTabs, runner: &GitRunner) -> Task<Message> {
    if tabs.open.is_empty() {
        return Task::none();
    }
    let to_restore = tabs.open.clone();
    let active = tabs.active;
    let runner = runner.clone();
    Task::perform(
        async move {
            let opened = iced::futures::future::join_all(
                to_restore
                    .iter()
                    .map(|path| Repository::open(path, runner.clone())),
            )
            .await;
            let mut repos = Vec::new();
            let mut active_path = None;
            for (index, (path, result)) in to_restore.iter().zip(opened).enumerate() {
                match result {
                    Ok(repo) => {
                        // An earlier open can fail, changing every later tab's index.
                        if Some(index) == active {
                            active_path = Some(repo.cwd().to_path_buf());
                        }
                        repos.push(repo);
                    }
                    Err(e) => {
                        tracing::warn!(path = %path.display(), error = %e, "could not restore tab")
                    }
                }
            }
            (repos, active_path)
        },
        |(repos, active_path)| Message::Restored(repos, active_path),
    )
}

impl App {
    /// Opens the requested view after repository discovery completes.
    pub(super) fn on_repository_opened(
        &mut self,
        path: PathBuf,
        view: OpenView,
        result: Result<Box<Repository>, String>,
    ) -> Task<Message> {
        self.opening = self.opening.saturating_sub(1);
        if view == OpenView::Behind {
            return self.opened_behind(&path, result);
        }
        let after = self
            .integrate_after_open
            .take_if(|m| view == OpenView::Repository && m.path == path);
        let agents = self
            .agents_after_open
            .iter()
            .position(|(at, _)| view == OpenView::Repository && *at == path)
            .map(|i| self.agents_after_open.remove(i).1);
        match result {
            Ok(repo) => {
                let tab = self.add_tab(*repo);
                if view == OpenView::Terminal {
                    return Task::batch([tab, self.open_terminal()]);
                }
                if let Some(agents) = agents {
                    // In the new tab, now the active one: each in a shell.
                    let start = agents
                        .into_iter()
                        .map(|start| self.update(Message::Terminals(start)));
                    let start: Vec<_> = start.collect();
                    return Task::batch(std::iter::once(tab).chain(start));
                }
                match after {
                    Some(a) => Task::batch([tab, self.integrate_here(a.what)]),
                    None => tab,
                }
            }
            Err(e) => {
                let shown = widgets::format::tilde(&path);
                self.log.note(
                    NoteKind::Error,
                    format!("can't open {shown}"),
                    vec![
                        e,
                        "not a git repository? create one with `init`, or `clone <url>` into it"
                            .into(),
                    ],
                );
                self.flash(NoteKind::Error, format!("✗ not a git repository: {shown}"));
                self.check_recent_folders()
            }
        }
    }

    /// Installs the restored tabs before the update loop starts their loads.
    pub(super) fn on_tabs_restored(
        &mut self,
        repos: Vec<Repository>,
        active_path: Option<PathBuf>,
    ) -> Task<Message> {
        self.stored.restoring = false;
        if repos.is_empty() {
            // None could be opened: the stored list stays until the tabs
            // change. One opened meanwhile is a change.
            if self.tabs.is_empty() {
                self.stored.tabs = self.open_tabs();
            }
            return Task::none();
        }
        let tasks: Vec<_> = repos.into_iter().map(|repo| self.add_tab(repo)).collect();
        if let Some(index) = active_path.as_deref().and_then(|path| self.tab_index(path)) {
            self.active = index;
        }
        // Opening them is no use of them: a project behind shows its first
        // worktree, not the one that happened to be opened last.
        self.mru = tab_switcher::Mru::default();
        self.note_active();
        Task::batch(tasks)
    }

    /// Finds the tab for a worktree or bare repository's working directory.
    pub(super) fn tab_index(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.repo.cwd() == path)
    }

    /// Discovers the repository containing the requested path off the UI thread.
    pub(super) fn open_repository(&mut self, path: PathBuf, view: OpenView) -> Task<Message> {
        self.opening += 1;
        let runner = self.runner.clone();
        Task::perform(
            async move {
                let result = Repository::open(&path, runner)
                    .await
                    .map(Box::new)
                    .map_err(|e| e.to_string());
                (path, result)
            },
            move |(path, result)| Message::Opened(path, view, result),
        )
    }

    fn add_tab(&mut self, repo: Repository) -> Task<Message> {
        // Already open (possibly via another path inside it): just switch.
        if let Some(i) = self.tab_index(repo.cwd()) {
            self.tabs[i].worktrees.select_here();
            return self.activate_tab(i);
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.history.close_search();
        }
        self.dismiss_repo_overlays();
        let cwd = repo.cwd().to_path_buf();
        let (i, pin) = self.push_tab(repo);
        self.active = i;
        self.note_active();
        self.flash(
            NoteKind::Info,
            format!("opened {}", widgets::format::tilde(&cwd)),
        );
        self.focus_pane(Pane::History);
        let id = self.tabs[self.active].repo.id();
        Task::batch([pin, self.check_identity(id)])
    }

    /// Adds a tab without going to it; returns where it is.
    pub(super) fn add_tab_behind(&mut self, repo: Repository) -> (usize, Task<Message>) {
        if let Some(i) = self.tab_index(repo.cwd()) {
            return (i, Task::none());
        }
        self.push_tab(repo)
    }

    /// Puts a tab for `repo` after the other worktrees of its repository (the
    /// main one before them), or at the end; returns where it is. The active
    /// tab stays active.
    fn push_tab(&mut self, repo: Repository) -> (usize, Task<Message>) {
        let cwd = repo.cwd().to_path_buf();
        self.missing_recent_folders.remove(&cwd);
        let handle = repo.handle();
        let watcher = gf_watch::RepoWatcher::start(
            repo.id(),
            handle.workdir.clone(),
            handle.git_dir.clone(),
            // Not compared with the git dir: the common dir is canonical
            // (`\\?\C:\…` on Windows), the git dir as git spells it.
            repo.is_linked_worktree()
                .then(|| repo.common_dir().to_path_buf()),
            self.bus.clone(),
        )
        .map_err(|e| {
            self.log.note(
                NoteKind::Error,
                "file watching unavailable",
                vec![
                    e.to_string(),
                    "changes made outside gf need ⌘R to show up".into(),
                ],
            );
        })
        .ok();
        let repo = repo.with_gix_fetch(self.settings.git.gix_fetch);
        // A new tab queues its first load; `load_due` starts it once it is
        // the tab's turn (after every message).
        let git_dir = repo.handle().git_dir.clone();
        let mut tab = RepoTab::new(repo, watcher);
        if let Some(stage_files) = self.stage_files.get(&git_dir) {
            stage_files.restore(&mut tab);
        }
        // Histories saved before the copies were kept: protect them now.
        let pin = undoing::pin_undo_copies(&tab);
        let same = |other: &RepoTab| other.repo.common_dir() == tab.repo.common_dir();
        let i = if tab.repo.is_linked_worktree() {
            self.tabs.iter().rposition(same).map(|last| last + 1)
        } else {
            self.tabs.iter().position(same)
        };
        let i = i.unwrap_or(self.tabs.len());
        self.tabs.insert(i, tab);
        if i + 1 < self.tabs.len() && self.active >= i {
            self.active += 1;
        }
        // An agent may open it while the user picks from this list, where a
        // new project comes last.
        if let Some(mut list) = self.tab_list.take() {
            list.added(&self.tab_keys());
            self.tab_list = Some(list);
        }
        self.welcome_recent_scroll = Default::default();
        self.state.remember_repo(&cwd);
        (i, pin)
    }

    /// The tabs of the bar: the open worktrees, by repository.
    pub(super) fn projects(&self) -> Vec<tabs::Project> {
        let keys: Vec<_> = self.tabs.iter().map(|t| t.repo.common_dir()).collect();
        tabs::projects(&keys, self.active, &self.mru_order())
    }

    /// The active tab's position in the bar.
    pub(super) fn active_project(&self) -> usize {
        let projects = self.projects();
        let active = projects.iter().position(|p| p.trees.contains(&self.active));
        active.unwrap_or(0)
    }

    /// Goes to the project at position `i` of the bar: to the worktree its
    /// tab names.
    pub(super) fn select_project(&mut self, i: usize) -> Task<Message> {
        match self.projects().get(i) {
            Some(project) => self.select_tab(project.shown),
            None => Task::none(),
        }
    }

    /// A pending repository open can switch tabs even while a modal is visible.
    /// The quit question stays: only the dialog behind it is cancelled.
    fn dismiss_repo_overlays(&mut self) {
        self.menu = None;
        self.park_viewer();
        self.find_in_files_open = false;
        if let Some(tab) = self.active_tab_mut() {
            tab.find_in_files.pause();
        }
        let Some(quit) = self.dialog.take_if(|d| matches!(d.purpose, Purpose::Quit)) else {
            let _ = self.handle(Message::Dialog(dialog::Message::Cancel));
            return;
        };
        if let Some(behind) = self.behind_quit.take() {
            self.dialog = Some(behind);
            let _ = self.handle(Message::Dialog(dialog::Message::Cancel));
            // A cancel may lead to another dialog (a login after a helper).
            self.behind_quit = self.dialog.take();
        }
        self.dialog = Some(quit);
    }

    /// Selects a tab and remembers the selection for the next session.
    pub(super) fn select_tab(&mut self, i: usize) -> Task<Message> {
        self.activate_tab(i)
    }

    fn activate_tab(&mut self, i: usize) -> Task<Message> {
        if i < self.tabs.len() && i != self.active {
            self.tabs[self.active].history.close_search();
            self.dismiss_repo_overlays();
            self.active = i;
            if self.tabs[i].terminal.tab_selected() {
                self.terminal_focused = true;
                self.typing = false;
            }
            self.note_active();
            // The worktrees view shows the new tab's trees: read them now.
            let id = self.tabs[i].repo.id();
            let poll = self.request_worktrees(id);
            let scroll = self
                .active_tab()
                .filter(|tab| tab.git_view() == Some(diff_view::Role::Local))
                .and_then(|tab| tab.conflict.as_ref())
                .map_or_else(Task::none, |conflict| {
                    conflict.restore_scroll().map(Message::Conflict)
                });
            return Task::batch([
                self.reveal_active_tab(),
                poll,
                scroll,
                self.tab_requests_shown(),
                self.files_shown(),
                // The viewer that waited here is over the terminal.
                if self.code_dialog.is_some() {
                    self.viewer_back(Viewer::Window)
                } else {
                    self.tabs[i].terminal.restore_focus()
                },
            ]);
        }
        self.reveal_active_tab()
    }

    /// Remembers the active tab as the most recently used.
    fn note_active(&mut self) {
        if let Some(id) = self.active_tab().map(|t| t.repo.id()) {
            self.mru.touch(id);
        }
        self.unpark_viewer();
    }

    pub(super) fn mru_order(&self) -> Vec<usize> {
        let ids: Vec<_> = self.tabs.iter().map(|t| t.repo.id()).collect();
        self.mru.order(&ids)
    }

    /// Scrolls the tab bar so the active tab is in view.
    fn reveal_active_tab(&self) -> Task<Message> {
        let n = self.projects().len();
        if n < 2 {
            return Task::none();
        }
        #[allow(clippy::cast_precision_loss)]
        let x = self.active_project() as f32 / (n - 1) as f32;
        operation::snap_to(
            tabs::BAR_ID,
            iced::widget::scrollable::RelativeOffset {
                x: Some(x),
                y: None,
            },
        )
    }

    /// ⌃⇥: shows the switcher on the previous tab, or moves along it.
    pub(super) fn cycle_tab(&mut self, back: bool) -> Task<Message> {
        let n = self.tabs.len();
        if n < 2 {
            self.flash(NoteKind::Info, "nothing else is open — ⌘O opens another");
            return Task::none();
        }
        self.switcher = Some(tab_switcher::step(self.switcher, n, back));
        // A ⌃⇥ that arrives after ⌃ was already let go switches at once.
        if !self.modifiers.control() {
            return self.finish_switch();
        }
        Task::none()
    }

    pub(super) fn finish_switch(&mut self) -> Task<Message> {
        let Some(pos) = self.switcher.take() else {
            return Task::none();
        };
        match self.mru_order().get(pos) {
            Some(&i) => self.select_tab(i),
            None => Task::none(),
        }
    }

    /// The projects, in the order of the tab bar.
    pub(super) fn tab_keys(&self) -> Vec<tab_list::Key> {
        let projects = self.projects().into_iter();
        projects
            .map(|project| tab_list::Key::of(&self.tabs[project.shown]))
            .collect()
    }

    /// ⌘P / `▾ N tabs`: opens the list of tabs, or closes it when open.
    pub(super) fn toggle_tab_list(&mut self) -> Task<Message> {
        if self.tab_list.take().is_some() {
            return self.restore_focus();
        }
        let keys = self.tab_keys();
        if keys.len() < 2 {
            self.flash(NoteKind::Info, "no other tab is open — ⌘O opens another");
            return Task::none();
        }
        self.menu = None;
        self.tab_list = Some(tab_list::State::new(&keys, self.active_project()));
        operation::focus(tab_list::FILTER_ID)
    }

    pub(super) fn close_tab_list(&mut self) -> Task<Message> {
        self.tab_list = None;
        self.restore_focus()
    }

    pub(super) fn on_tab_list(&mut self, m: tab_list::Message) -> Task<Message> {
        let keys = self.tab_keys();
        let Some(list) = self.tab_list.as_mut() else {
            return Task::none();
        };
        match m {
            tab_list::Message::Filter(f) => {
                list.set_filter(f, &keys);
                Task::none()
            }
            tab_list::Message::Scroll(_) => {
                list.update(&m);
                Task::none()
            }
            tab_list::Message::Pick(i) => {
                let close = self.close_tab_list();
                Task::batch([close, self.select_project(i)])
            }
            tab_list::Message::Close(i) => self.close_project_from_list(i),
            tab_list::Message::Dismiss => self.close_tab_list(),
        }
    }

    /// Closes the project at position `i` of the bar from the dropdown, which
    /// stays open on the remaining ones (closes itself when one is left).
    pub(super) fn close_project_from_list(&mut self, i: usize) -> Task<Message> {
        let Some(project) = self.projects().into_iter().nth(i) else {
            return Task::none();
        };
        // A confirmation takes over from the dropdown.
        let asks = self.tabs[project.trees]
            .iter()
            .any(|tab| !tab.terminal.running().is_empty() || !tab.unsaved_files().is_empty());
        if asks {
            let close = self.close_tab_list();
            return Task::batch([close, self.close_project(project.shown)]);
        }
        let task = self.close_project(project.shown);
        if self.projects().len() < 2 {
            return Task::batch([task, self.close_tab_list()]);
        }
        let keys = self.tab_keys();
        if let Some(list) = self.tab_list.as_mut() {
            list.refilter(&keys);
        }
        Task::batch([task, operation::focus(tab_list::FILTER_ID)])
    }

    /// Shows the open-repository window with the recent repositories.
    /// Missing ones are left out, and forgotten when they are surely gone.
    pub(super) fn open_picker(&mut self) -> Task<Message> {
        self.menu = None;
        self.tab_list = None;
        let mut entries = Vec::new();
        let mut gone = Vec::new();
        for path in &self.state.recent {
            match repo_picker::Entry::read(path.clone(), None) {
                Some(entry) => entries.push(entry),
                None if surely_gone(path) && self.tab_index(path).is_none() => {
                    gone.push(path.clone());
                }
                None => {}
            }
        }
        self.state.forget_repos(&gone);
        self.picker = Some(repo_picker::State::new(entries));
        self.settle_picker();
        operation::focus(repo_picker::FILTER_ID)
    }

    /// After each message: the open-repository window marks the tabs as they
    /// are now (one may open, close or move behind it).
    pub(super) fn settle_picker(&mut self) {
        let Some(mut picker) = self.picker.take() else {
            return;
        };
        let projects = self.projects();
        picker.set_tabs(|path| {
            let tree = self.tab_index(path)?;
            let position = projects.iter().position(|p| p.trees.contains(&tree))?;
            Some(repo_picker::OpenTab { tree, position })
        });
        self.picker = Some(picker);
    }

    /// Updates the picker and handles any action it requests.
    pub(super) fn on_picker(&mut self, message: repo_picker::Message) -> Task<Message> {
        let Some(picker) = self.picker.as_mut() else {
            return Task::none();
        };
        let Update { task, output } = picker.update(message);
        let task = task.map(Message::Picker);
        match output {
            Some(out) => Task::batch([task, self.on_picker_output(out)]),
            None => task,
        }
    }

    pub(super) fn on_picker_output(&mut self, out: repo_picker::Output) -> Task<Message> {
        use repo_picker::Output;
        match out {
            Output::Open(path) => {
                self.picker = None;
                Task::batch([self.restore_focus(), self.update(Message::Open(path))])
            }
            Output::Clone(url) => {
                self.picker = None;
                self.clone_dialog(url)
            }
            Output::SwitchTab(i) => {
                self.picker = None;
                Task::batch([self.restore_focus(), self.select_tab(i)])
            }
            Output::Forget(path) => self.forget_recent(&path),
            Output::Completed => Task::batch([
                operation::focus(repo_picker::FILTER_ID),
                operation::move_cursor_to_end(repo_picker::FILTER_ID),
            ]),
            Output::Browse => {
                self.picker = None;
                self.update(Message::PickFolder)
            }
            Output::Close => {
                self.picker = None;
                self.restore_focus()
            }
        }
    }

    /// Refreshes the welcome screen's missing folder markers off the UI thread.
    pub(super) fn check_recent_folders(&mut self) -> Task<Message> {
        if !self.tabs.is_empty() || self.state.recent.is_empty() {
            return Task::none();
        }
        self.recent_folder_check += 1;
        let check = self.recent_folder_check;
        let recent = self.state.recent.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    recent
                        .into_iter()
                        .filter(|path| matches!(path.try_exists(), Ok(false)))
                        .collect()
                })
                .await
            },
            move |result| Message::RecentFoldersChecked(check, result.unwrap_or_default()),
        )
    }

    /// Removes a saved path from the recent list and the picker.
    pub(super) fn forget_recent(&mut self, path: &Path) -> Task<Message> {
        self.state.forget_repos(&[path.to_path_buf()]);
        self.missing_recent_folders.remove(path);
        if let Some(p) = self.picker.as_mut() {
            p.forgotten(path);
        }
        self.flash(
            NoteKind::Info,
            format!("forgot {}", widgets::format::tilde(path)),
        );
        self.restore_focus()
    }

    /// Moves the project at position `from` of the bar to `to`, with all its
    /// worktrees (a drag, or ⌘⌥⇧[ / ⌘⌥⇧]). The same tab stays active.
    pub(super) fn move_project(&mut self, from: usize, to: usize) -> Task<Message> {
        let mut order = self.projects();
        if from >= order.len() || to >= order.len() || from == to {
            return Task::none();
        }
        let active = self.active_tab().map(|t| t.repo.id());
        let moved = order.remove(from);
        order.insert(to, moved);
        let mut old: Vec<_> = self.tabs.drain(..).map(Some).collect();
        for project in order {
            self.tabs
                .extend(old[project.trees].iter_mut().filter_map(Option::take));
        }
        let position = self.tabs.iter().position(|t| Some(t.repo.id()) == active);
        self.active = position.unwrap_or(0);
        // Overlays that list tabs by position would point at other tabs.
        self.switcher = None;
        self.tab_list = None;
        self.reveal_active_tab()
    }

    /// What to call the worktree of tab `i`: with its branch where the
    /// project's name alone does not tell which one is meant.
    fn tree_name(&self, i: usize) -> String {
        let Some(tab) = self.tabs.get(i) else {
            return String::new();
        };
        if tab.repo.is_linked_worktree() || self.siblings(i).len() > 1 {
            tabs::title(tab, false)
        } else {
            tab.name()
        }
    }

    /// The open worktrees of the project tab `i` belongs to, itself included.
    fn siblings(&self, i: usize) -> Vec<RepoId> {
        let Some(repo) = self.tabs.get(i).map(|t| t.repo.common_dir()) else {
            return Vec::new();
        };
        let tabs = self.tabs.iter();
        tabs.filter(|t| t.repo.common_dir() == repo)
            .map(|t| t.repo.id())
            .collect()
    }

    /// The `×` of the tab that shows worktree `i`: closes its whole project.
    pub(super) fn close_project(&mut self, i: usize) -> Task<Message> {
        match self.siblings(i) {
            one if one.len() < 2 => self.close_tab(i),
            all => self.close_tabs(all),
        }
    }

    /// Closes the worktree of tab `i`, asking first while a program runs in
    /// its terminals. The others of its project stay open.
    pub(super) fn close_tab(&mut self, i: usize) -> Task<Message> {
        let Some(tab) = self.tabs.get(i) else {
            return Task::none();
        };
        let running = tab.terminal.running();
        let unsaved = self.unsaved_files_of(i);
        if running.is_empty() && unsaved.is_empty() {
            return self.drop_tab(i);
        }
        let mut body = Vec::new();
        for file in unsaved {
            body.push(format!("Edits to {file} are not saved and will be lost."));
        }
        if !running.is_empty() {
            body.push(format!(
                "Still running in {}: {}",
                self.tree_name(i),
                running.join(", ")
            ));
            body.push("Closing it stops that.".to_owned());
        }
        let repo = tab.repo.id();
        let title = if self.siblings(i).len() > 1 {
            body.push("The folder and the branch stay.".to_owned());
            "Close worktree"
        } else {
            "Close tab"
        };
        self.confirm(Confirm::delete(
            title,
            body,
            "Close",
            Purpose::CloseTab(repo),
        ))
    }

    /// The tab the user agreed to close, wherever it moved meanwhile.
    pub(super) fn close_confirmed_tab(&mut self, repo: RepoId) -> Task<Message> {
        match self.tabs.iter().position(|t| t.repo.id() == repo) {
            Some(i) => self.drop_tab(i),
            None => Task::none(),
        }
    }

    /// Closes tab `i` and its shells without asking.
    pub(super) fn drop_tab(&mut self, i: usize) -> Task<Message> {
        if i >= self.tabs.len() {
            return Task::none();
        }
        let name = self.tree_name(i);
        self.drop_tab_noting(i, format!("closed {name} — reopen from Recent or ⌘O"))
    }

    /// [`Self::drop_tab`] that flashes `note` once it is closed.
    pub(super) fn drop_tab_noting(&mut self, i: usize, note: String) -> Task<Message> {
        match self.tabs.get(i).map(|t| t.repo.id()) {
            Some(id) => self.remove_tabs(&[id], note),
            None => Task::none(),
        }
    }

    /// The tab to show once those of `closing` are gone: the one shown now if
    /// it stays, else the one used last in its project, else in the nearest
    /// project to the left, else to the right.
    fn tab_after(&self, closing: &[RepoId]) -> Option<RepoId> {
        let id = |i: usize| self.tabs[i].repo.id();
        let stays = |i: &usize| !closing.contains(&id(*i));
        if self.active < self.tabs.len() && stays(&self.active) {
            return Some(id(self.active));
        }
        let (projects, here) = (self.projects(), self.active_project());
        let order = self.mru_order();
        let left = (0..projects.len().min(here + 1)).rev();
        left.chain(here + 1..projects.len())
            .find_map(|p| {
                let trees = &projects[p].trees;
                order.iter().find(|i| trees.contains(*i) && stays(i))
            })
            .map(|i| id(*i))
    }

    /// Closes the tabs of `closing` and their shells without asking.
    fn remove_tabs(&mut self, closing: &[RepoId], note: String) -> Task<Message> {
        let next = self.tab_after(closing);
        let moves = self.active_tab().map(|t| t.repo.id()) != next;
        if moves {
            self.dismiss_repo_overlays();
        }
        let (closed, kept) = std::mem::take(&mut self.tabs)
            .into_iter()
            .partition::<Vec<_>, _>(|t| closing.contains(&t.repo.id()));
        self.tabs = kept;
        for tab in closed {
            let git_dir = &tab.repo.handle().git_dir;
            if self
                .checkouts
                .get(git_dir)
                .is_some_and(|c| c.phase != CheckoutPhase::Running)
            {
                self.checkouts.remove(git_dir);
            }
        }
        let position = self.tabs.iter().position(|t| Some(t.repo.id()) == next);
        self.active = position.unwrap_or(0);
        // The tab now shown counts as used (⌃⇥ order).
        self.note_active();
        self.flash(NoteKind::Info, note);
        let shown = match next.filter(|_| moves) {
            Some(id) => Task::batch([self.reveal_active_tab(), self.request_worktrees(id)]),
            None => Task::none(),
        };
        Task::batch([
            shown,
            self.tab_requests_shown(),
            self.files_shown(),
            self.restore_focus(),
            self.check_recent_folders(),
        ])
    }
}

/// Whether a remembered folder was removed, not just out of reach on a disk
/// that is not mounted. Then the folder around it is missing too, or is where
/// disks are mounted, or is an empty mount point left behind (sshfs).
fn surely_gone(path: &Path) -> bool {
    let Some(around) = path.parent() else {
        return false;
    };
    matches!(path.try_exists(), Ok(false))
        && !crate::platform::holds_mounts(around)
        && std::fs::read_dir(around).is_ok_and(|mut entries| entries.next().is_some())
}

/// What a tab's right-click menu does with its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAction {
    /// The worktree the tab shows.
    Close,
    /// Every open worktree of the tab.
    CloseProject,
    CloseOthers,
    CloseRight,
    CopyPath,
    Reveal,
    Editor,
}

/// Shows `path` in the file manager, off the UI thread.
pub(super) fn reveal(path: PathBuf) -> Task<Message> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || crate::platform::reveal(&path))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())
        },
        Message::PathRevealed,
    )
}

/// The tab a right-click menu is for.
#[derive(Debug, Clone)]
struct Clicked {
    /// The worktree it shows.
    name: String,
    branch: Option<String>,
    repo: RepoId,
    /// How many worktrees of its project are open.
    trees: usize,
    /// Its position in the tab bar, and how many tabs there are.
    at: usize,
    of: usize,
    active: bool,
}

/// The folder commands are for the worktree the tab shows; what closes says
/// whether it is that one or the whole project.
fn tab_menu(tab: Clicked) -> Menu<Message> {
    let on = |a| Message::TabAction(tab.repo, a);
    let grouped = tab.trees > 1;
    let (label, hint) = if grouped {
        let branch = tab.branch.as_deref().unwrap_or("this worktree");
        (
            format!("close {}", widgets::format::truncate(branch, 30)),
            "close this worktree only · its folder and branch stay",
        )
    } else {
        ("close".to_owned(), "close this tab")
    };
    let mut close = Entry::item('w', label, hint, on(TabAction::Close));
    let mut editor = Entry::item(
        'x',
        context_menu::OPEN_IN_EDITOR,
        "its folder in your external editor",
        on(TabAction::Editor),
    );
    // The keys work on the tab shown only.
    if tab.active {
        close = close.shortcut("⌘W");
        editor = editor.shortcut("⌘⇧A");
    }
    let mut entries = vec![
        Entry::item(
            'y',
            "copy path",
            "copy its folder's full path",
            on(TabAction::CopyPath),
        ),
        Entry::item(
            'f',
            format!("reveal in {}", crate::platform::FILE_MANAGER),
            "show its folder",
            on(TabAction::Reveal),
        ),
        editor,
        Entry::Separator,
        close,
    ];
    if grouped {
        entries.push(Entry::item(
            'p',
            format!("close project ({} worktrees)", tab.trees),
            "close every open worktree of this tab · folders and branches stay",
            on(TabAction::CloseProject),
        ));
    }
    if tab.of > 1 {
        entries.push(Entry::item(
            'o',
            "close other projects",
            "close every tab but this one",
            on(TabAction::CloseOthers),
        ));
    }
    if tab.at + 1 < tab.of {
        entries.push(Entry::item(
            'r',
            "close projects to the right",
            "close the tabs after this one",
            on(TabAction::CloseRight),
        ));
    }
    Menu {
        title: tab.name,
        entries,
    }
}

impl App {
    /// A right-click on tab `i`.
    pub(super) fn tab_menu(&mut self, i: usize) -> Task<Message> {
        let Some(tab) = self.tabs.get(i) else {
            return Task::none();
        };
        let projects = self.projects();
        let at = projects.iter().position(|p| p.trees.contains(&i));
        let at = at.unwrap_or_default();
        let menu = tab_menu(Clicked {
            name: self.tree_name(i),
            branch: tab.head_label(),
            repo: tab.repo.id(),
            trees: projects.get(at).map_or(1, |p| p.trees.len()),
            at,
            of: projects.len(),
            active: i == self.active,
        });
        self.open_menu(menu)
    }

    pub(super) fn on_tab_action(&mut self, repo: &RepoId, action: TabAction) -> Task<Message> {
        let Some(i) = self.tabs.iter().position(|t| &t.repo.id() == repo) else {
            return Task::none();
        };
        let path = self.tabs[i].repo.cwd().to_path_buf();
        let ids = |tabs: &[RepoTab]| tabs.iter().map(|t| t.repo.id()).collect::<Vec<_>>();
        match action {
            TabAction::Close => self.close_tab(i),
            TabAction::CloseProject => self.close_project(i),
            TabAction::CloseOthers => {
                let own = self.siblings(i);
                let mut others = ids(&self.tabs);
                others.retain(|id| !own.contains(id));
                self.close_tabs(others)
            }
            TabAction::CloseRight => {
                let projects = self.projects();
                let project = projects.iter().find(|p| p.trees.contains(&i));
                let from = project.map_or(i + 1, |p| p.trees.end);
                let right = ids(&self.tabs[from..]);
                self.close_tabs(right)
            }
            TabAction::CopyPath => {
                self.flash(
                    NoteKind::Info,
                    format!("copied {}", widgets::format::tilde(&path)),
                );
                iced::clipboard::write(path.display().to_string())
            }
            TabAction::Reveal => reveal(path),
            TabAction::Editor => self.open_in_editor(path),
        }
    }

    /// Closes the tabs of `repos`. With nothing running in any of them they
    /// close at once; otherwise one confirmation covers them all, so
    /// cancelling it leaves every tab open.
    pub(super) fn close_tabs(&mut self, repos: Vec<RepoId>) -> Task<Message> {
        let closing: Vec<_> = (0..self.tabs.len())
            .filter(|i| repos.contains(&self.tabs[*i].repo.id()))
            .map(|i| {
                let running = self.tabs[i].terminal.running();
                (self.tree_name(i), running, self.unsaved_files_of(i))
            })
            .collect();
        let mut body: Vec<String> = closing
            .iter()
            .filter(|(_, running, _)| !running.is_empty())
            .map(|(name, running, _)| format!("Still running in {name}: {}", running.join(", ")))
            .collect();
        let running = !body.is_empty();
        body.extend(closing.iter().flat_map(|(name, _, files)| {
            let files = files.iter();
            files.map(move |file| format!("Not saved in {name}: edits to {file}"))
        }));
        if body.is_empty() {
            return self.drop_tabs(&repos);
        }
        let idle: Vec<&str> = closing
            .iter()
            .filter(|(_, running, files)| running.is_empty() && files.is_empty())
            .map(|(name, ..)| name.as_str())
            .collect();
        if !idle.is_empty() {
            body.push(format!("Also closes: {}", idle.join(", ")));
        }
        body.push(
            if running {
                "Closing them stops what runs."
            } else {
                "Closing them discards the edits."
            }
            .to_owned(),
        );
        let title = if self.one_project(&repos).is_some() {
            body.push("The folders and the branches stay.".to_owned());
            "Close project"
        } else {
            "Close tabs"
        };
        self.confirm(Confirm::delete(
            title,
            body,
            "Close",
            Purpose::CloseTabs(repos),
        ))
    }

    /// The name of the project all of `repos` belong to, if it is one.
    fn one_project(&self, repos: &[RepoId]) -> Option<String> {
        let mut tabs = self.tabs.iter().filter(|t| repos.contains(&t.repo.id()));
        let first = tabs.next()?;
        let same = tabs.all(|t| t.repo.common_dir() == first.repo.common_dir());
        same.then(|| tabs::project_name(first))
    }

    /// Closes the tabs of `repos` without asking, wherever they are now.
    pub(super) fn drop_tabs(&mut self, repos: &[RepoId]) -> Task<Message> {
        let open: Vec<usize> = (0..self.tabs.len())
            .filter(|i| repos.contains(&self.tabs[*i].repo.id()))
            .collect();
        let what = match (open.as_slice(), self.one_project(repos)) {
            ([], _) => return Task::none(),
            ([one], _) => self.tree_name(*one),
            (trees, Some(project)) => format!("{project} ({} worktrees)", trees.len()),
            (trees, None) => {
                let projects = self.projects().into_iter();
                let closed = projects.filter(|p| trees.iter().any(|i| p.trees.contains(i)));
                format!("{} projects", closed.count())
            }
        };
        self.remove_tabs(repos, format!("closed {what} — reopen from Recent or ⌘O"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::ui_sweep::{Fixture, Ui};
    use super::*;

    #[test]
    fn a_folder_that_may_be_on_an_unmounted_disk_is_not_surely_gone() {
        let dir = tempfile::tempdir().expect("folder");
        let repo = dir.path().join("repo");
        assert!(!surely_gone(&repo), "an empty mount point may be left");
        assert!(!surely_gone(&repo.join("inner")), "nothing around it");

        std::fs::create_dir(dir.path().join("other")).expect("folder");
        assert!(surely_gone(&repo), "removed from beside the other");
        std::fs::create_dir(&repo).expect("folder");
        assert!(!surely_gone(&repo), "it is there");
    }

    // `/Volumes` is there, and not empty, on macOS only.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_repository_that_is_a_whole_disk_is_not_surely_gone() {
        assert!(!surely_gone(Path::new("/Volumes/gf-no-such-disk")));
    }

    #[tokio::test]
    async fn restoring_tabs_keeps_the_saved_active_repository_when_an_earlier_one_is_missing() {
        let mut ui = Ui::welcome().await;
        let first = crate::platform::canonicalize(ui.fixture.repo.path()).expect("fixture path");
        let second = Fixture::new();
        let second_path = crate::platform::canonicalize(second.repo.path()).expect("second path");
        ui.others.push(second);
        let settings = OpenTabs {
            open: vec![
                first.join("missing"),
                first.join("src"),
                second_path.clone(),
            ],
            active: Some(1),
        };

        let restore = restore_tabs(&settings, &ui.app.runner);
        let _ = ui.finish(restore).await;

        assert_eq!(ui.app.active_tab().expect("active tab").repo.cwd(), first);
        let _ = ui.send(Message::Tick).await;
        let saved = crate::app::Saved::load(&ui.app.paths).state.tabs;
        assert_eq!(saved.open, [first, second_path]);
        assert_eq!(saved.active, Some(0));
    }

    fn keys(menu: &Menu<Message>) -> String {
        menu.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item { key, .. } => Some(*key),
                Entry::Separator | Entry::Heading(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_tabs_menu_offers_only_the_closes_that_close_something() {
        let menu = |at, of, trees, active| {
            tab_menu(Clicked {
                name: "gf".to_owned(),
                branch: Some("feat/a".to_owned()),
                repo: RepoId::default(),
                trees,
                at,
                of,
                active,
            })
        };
        assert_eq!(keys(&menu(0, 1, 1, true)), "yfxw");
        assert_eq!(keys(&menu(0, 3, 1, true)), "yfxwor");
        assert_eq!(keys(&menu(2, 3, 1, false)), "yfxwo");
        assert_eq!(keys(&menu(0, 1, 2, true)), "yfxwp");
        // The keys work on the tab shown, so only its menu names them.
        let shortcuts = |active| {
            menu(0, 2, 1, active)
                .entries
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        Entry::Item {
                            shortcut: Some(_),
                            ..
                        }
                    )
                })
                .count()
        };
        assert_eq!((shortcuts(true), shortcuts(false)), (2, 0));
    }

    async fn three_tabs() -> Ui {
        let mut ui = Ui::open().await;
        for _ in 0..2 {
            let other = Fixture::new();
            let path = other.repo.path().to_path_buf();
            ui.others.push(other);
            let _ = ui.send(Message::Open(path)).await;
        }
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        assert_eq!((ui.app.tabs.len(), ui.app.active), (3, 0));
        ui
    }

    #[tokio::test]
    async fn right_clicking_a_tab_closes_the_others_or_those_to_its_right() {
        let mut ui = three_tabs().await;
        let second = ui.app.tabs[1].repo.id();
        // The tab bar names the tabs "1:…", "2:…".
        let _ = ui.right_click(&ui.app.tabs[1].name()).await;
        let menu = ui.app.menu.as_ref().expect("the tab's menu");
        assert_eq!(menu.title(), ui.app.tabs[1].name());
        let _ = ui.click("close projects to the right").await;
        assert_eq!(ui.app.tabs.len(), 2);
        assert_eq!(ui.app.tabs[1].repo.id(), second, "the third went");

        let _ = ui.right_click(&ui.app.tabs[1].name()).await;
        let _ = ui.click("close other projects").await;
        assert_eq!(ui.app.tabs.len(), 1);
        assert_eq!(ui.app.tabs[0].repo.id(), second);
        assert_eq!(ui.app.active, 0);
        assert!(ui.app.dialog.is_none(), "nothing ran: no question");
        assert!(ui.flash().starts_with("closed"), "{}", ui.flash());
    }
}
