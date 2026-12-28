//! Opens repositories and manages the tab bar, switcher, dropdown, and repository picker.

use std::path::{Path, PathBuf};

use gf_config::RepoSettings;
use gf_core::model::RepoId;
use gf_git::{GitRunner, Repository};
use iced::Task;
use iced::widget::operation;

use super::dialogs::{Confirm, Purpose};
use super::edit_file::Viewer;
use super::{App, CheckoutPhase, Message, OpenView, undoing};
use crate::feature::{Feature, Update};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{self, Entry, Menu};
use crate::features::{dialog, diff_view, repo_picker, tab_list, tab_switcher, tabs};
use crate::nav::Pane;
use crate::repo_tab::RepoTab;
use crate::widgets;

/// Opens saved repositories in parallel and keeps their original order.
pub(super) fn restore_tabs(settings: &RepoSettings, runner: &GitRunner) -> Task<Message> {
    if settings.open.is_empty() {
        return Task::none();
    }
    let to_restore = settings.open.clone();
    let active = settings.active;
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
                self.save_settings();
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
        if repos.is_empty() {
            return Task::none();
        }
        let tasks: Vec<_> = repos.into_iter().map(|repo| self.add_tab(repo)).collect();
        if let Some(index) = active_path.as_deref().and_then(|path| self.tab_index(path)) {
            self.active = index;
        }
        self.note_active();
        self.save_settings();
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
        let pin = self.push_tab(repo);
        self.active = self.tabs.len() - 1;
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
        let pin = self.push_tab(repo);
        self.save_settings();
        (self.tabs.len() - 1, pin)
    }

    /// Puts a tab for `repo` at the end of the bar.
    fn push_tab(&mut self, repo: Repository) -> Task<Message> {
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
        self.tabs.push(tab);
        self.welcome_recent_scroll = Default::default();
        self.settings.remember_repo(&cwd);
        pin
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
        let previous = self.active;
        let task = self.activate_tab(i);
        if self.active != previous {
            self.save_settings();
        }
        task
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
        let n = self.tabs.len();
        if n < 2 {
            return Task::none();
        }
        #[allow(clippy::cast_precision_loss)]
        let x = self.active as f32 / (n - 1) as f32;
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
            self.flash(NoteKind::Info, "only one tab open — ⌘O opens another");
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

    fn tab_keys(&self) -> Vec<tab_list::Key> {
        self.tabs.iter().map(tab_list::Key::of).collect()
    }

    /// ⌘P / `▾ N tabs`: opens the tab dropdown, or closes it when open.
    pub(super) fn toggle_tab_list(&mut self) -> Task<Message> {
        if self.tab_list.take().is_some() {
            return self.restore_focus();
        }
        if self.tabs.len() < 2 {
            self.flash(NoteKind::Info, "only one tab open — ⌘O opens another");
            return Task::none();
        }
        self.menu = None;
        self.tab_list = Some(tab_list::State::new(&self.tab_keys(), self.active));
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
                Task::batch([close, self.select_tab(i)])
            }
            tab_list::Message::CloseTab(i) => self.close_tab_from_list(i),
            tab_list::Message::Dismiss => self.close_tab_list(),
        }
    }

    /// Closes a tab from the dropdown; the dropdown stays open on the
    /// remaining tabs (closes itself when one is left).
    pub(super) fn close_tab_from_list(&mut self, i: usize) -> Task<Message> {
        // A confirmation takes over from the dropdown.
        let asks = self.tabs.get(i).is_some_and(|tab| {
            !tab.terminal.running().is_empty() || !tab.unsaved_files().is_empty()
        });
        if asks {
            let close = self.close_tab_list();
            return Task::batch([close, self.close_tab(i)]);
        }
        let task = self.close_tab(i);
        if self.tabs.len() < 2 {
            return Task::batch([task, self.close_tab_list()]);
        }
        let keys = self.tab_keys();
        if let Some(list) = self.tab_list.as_mut() {
            list.refilter(&keys);
        }
        Task::batch([task, operation::focus(tab_list::FILTER_ID)])
    }

    /// Shows the open-repository window with the recent repositories.
    pub(super) fn open_picker(&mut self) -> Task<Message> {
        self.menu = None;
        self.tab_list = None;
        let entries = self
            .settings
            .repos
            .recent
            .iter()
            .map(|path| repo_picker::Entry::read(path.clone(), self.tab_index(path)))
            .collect();
        self.picker = Some(repo_picker::State::new(entries));
        operation::focus(repo_picker::FILTER_ID)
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
        if !self.tabs.is_empty() || self.settings.repos.recent.is_empty() {
            return Task::none();
        }
        self.recent_folder_check += 1;
        let check = self.recent_folder_check;
        let recent = self.settings.repos.recent.clone();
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
        self.settings.repos.recent.retain(|p| p != path);
        self.missing_recent_folders.remove(path);
        self.save_settings();
        if let Some(p) = self.picker.as_mut() {
            p.forgotten(path);
        }
        self.flash(
            NoteKind::Info,
            format!("forgot {}", widgets::format::tilde(path)),
        );
        self.restore_focus()
    }

    /// Moves the tab at `from` to position `to`, keeping the same tab
    /// active; false when there is nothing to move.
    fn shift_tab(&mut self, from: usize, to: usize) -> bool {
        let n = self.tabs.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = tabs::index_after_move(self.active, from, to);
        // Overlays that list tabs by position would point at other tabs.
        self.switcher = None;
        self.tab_list = None;
        true
    }

    /// A tab dragged in the tab bar or moved with ⌘⌥⇧[ / ⌘⌥⇧]: moves it
    /// and remembers the order.
    pub(super) fn move_tab(&mut self, from: usize, to: usize) -> Task<Message> {
        if !self.shift_tab(from, to) {
            return Task::none();
        }
        self.save_settings();
        self.reveal_active_tab()
    }

    /// Closes tab `i`, asking first while a program runs in its terminals.
    pub(super) fn close_tab(&mut self, i: usize) -> Task<Message> {
        let Some(tab) = self.tabs.get(i) else {
            return Task::none();
        };
        let running = tab.terminal.running();
        let unsaved = tab.unsaved_files();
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
                tab.name(),
                running.join(", ")
            ));
            body.push("Closing the tab stops it.".to_owned());
        }
        let repo = tab.repo.id();
        self.confirm(Confirm::delete(
            "Close tab",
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
        let Some(name) = self.tabs.get(i).map(|t| t.name()) else {
            return Task::none();
        };
        self.drop_tab_noting(i, format!("closed {name} — reopen from Recent or ⌘O"))
    }

    /// [`Self::drop_tab`] that flashes `note` once it is closed.
    pub(super) fn drop_tab_noting(&mut self, i: usize, note: String) -> Task<Message> {
        if i >= self.tabs.len() {
            return Task::none();
        }
        if i == self.active {
            self.dismiss_repo_overlays();
        }
        let closed = self.tabs.remove(i);
        let git_dir = &closed.repo.handle().git_dir;
        if self
            .checkouts
            .get(git_dir)
            .is_some_and(|c| c.phase != CheckoutPhase::Running)
        {
            self.checkouts.remove(git_dir);
        }
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        // The tab now shown counts as used (⌃⇥ order).
        self.note_active();
        self.flash(NoteKind::Info, note);
        self.save_settings();
        Task::batch([
            self.tab_requests_shown(),
            self.files_shown(),
            self.restore_focus(),
            self.check_recent_folders(),
        ])
    }
}

/// What a tab's right-click menu does with its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAction {
    Close,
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

/// The menu of tab `i` of `count`; `active`: it is the tab shown.
fn tab_menu(name: String, repo: RepoId, i: usize, count: usize, active: bool) -> Menu<Message> {
    let on = |a| Message::TabAction(repo, a);
    let mut close = Entry::item('w', "close", "close this tab", on(TabAction::Close));
    let mut editor = Entry::item(
        'x',
        context_menu::OPEN_IN_EDITOR,
        "its folder in your external editor",
        on(TabAction::Editor),
    );
    // The keys work on the tab shown only.
    if active {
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
    if count > 1 {
        entries.push(Entry::item(
            'o',
            "close others",
            "close every tab but this one",
            on(TabAction::CloseOthers),
        ));
    }
    if i + 1 < count {
        entries.push(Entry::item(
            'r',
            "close tabs to the right",
            "close the tabs after this one",
            on(TabAction::CloseRight),
        ));
    }
    Menu {
        title: name,
        entries,
    }
}

impl App {
    /// A right-click on tab `i`.
    pub(super) fn tab_menu(&mut self, i: usize) -> Task<Message> {
        let Some(tab) = self.tabs.get(i) else {
            return Task::none();
        };
        let menu = tab_menu(
            tab.name(),
            tab.repo.id(),
            i,
            self.tabs.len(),
            i == self.active,
        );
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
            TabAction::CloseOthers => {
                let others = ids(&self.tabs)
                    .into_iter()
                    .filter(|id| id != repo)
                    .collect();
                self.close_tabs(others)
            }
            TabAction::CloseRight => {
                let right = ids(&self.tabs[i + 1..]);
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
        let closing: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| repos.contains(&t.repo.id()))
            .collect();
        let mut body: Vec<String> = closing
            .iter()
            .filter(|t| !t.terminal.running().is_empty())
            .map(|t| {
                format!(
                    "Still running in {}: {}",
                    t.name(),
                    t.terminal.running().join(", ")
                )
            })
            .collect();
        let running = !body.is_empty();
        body.extend(closing.iter().flat_map(|t| {
            let files = t.unsaved_files().into_iter();
            files.map(|file| format!("Not saved in {}: edits to {file}", t.name()))
        }));
        if body.is_empty() {
            return self.drop_tabs(&repos);
        }
        let idle: Vec<String> = closing
            .iter()
            .filter(|t| t.terminal.running().is_empty() && t.unsaved_files().is_empty())
            .map(|t| t.name())
            .collect();
        if !idle.is_empty() {
            body.push(format!("Also closes: {}", idle.join(", ")));
        }
        body.push(
            if running {
                "Closing the tabs stops them."
            } else {
                "Closing the tabs discards the edits."
            }
            .to_owned(),
        );
        self.confirm(Confirm::delete(
            "Close tabs",
            body,
            "Close",
            Purpose::CloseTabs(repos),
        ))
    }

    /// Closes the tabs of `repos` without asking, wherever they are now.
    pub(super) fn drop_tabs(&mut self, repos: &[RepoId]) -> Task<Message> {
        let note = match repos.len() {
            0 => return Task::none(),
            1 => None,
            n => Some(format!("closed {n} tabs — reopen from Recent or ⌘O")),
        };
        let tasks: Vec<_> = repos
            .iter()
            .filter_map(|id| self.tabs.iter().position(|t| &t.repo.id() == id))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|i| match &note {
                Some(note) => self.drop_tab_noting(i, note.clone()),
                None => self.drop_tab(i),
            })
            .collect();
        Task::batch(tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ui_sweep::{Fixture, Ui};
    use super::*;

    #[tokio::test]
    async fn restoring_tabs_keeps_the_saved_active_repository_when_an_earlier_one_is_missing() {
        let mut ui = Ui::welcome().await;
        let first = crate::platform::canonicalize(ui.fixture.repo.path()).expect("fixture path");
        let second = Fixture::new();
        let second_path = crate::platform::canonicalize(second.repo.path()).expect("second path");
        ui.others.push(second);
        let settings = RepoSettings {
            open: vec![
                first.join("missing"),
                first.join("src"),
                second_path.clone(),
            ],
            active: Some(1),
            ..RepoSettings::default()
        };

        let restore = restore_tabs(&settings, &ui.app.runner);
        let _ = ui.finish(restore).await;

        assert_eq!(ui.app.active_tab().expect("active tab").repo.cwd(), first);
        let saved =
            gf_config::Settings::load(&ui.app.paths.settings_file()).expect("saved session");
        assert_eq!(saved.repos.open, [first, second_path]);
        assert_eq!(saved.repos.active, Some(0));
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
        let repo = RepoId::default();
        let name = || "gf".to_owned();
        assert_eq!(keys(&tab_menu(name(), repo, 0, 1, true)), "yfxw");
        assert_eq!(keys(&tab_menu(name(), repo, 0, 3, true)), "yfxwor");
        assert_eq!(keys(&tab_menu(name(), repo, 2, 3, false)), "yfxwo");
        // The keys work on the tab shown, so only its menu names them.
        let shortcuts = |active| {
            tab_menu(name(), repo, 0, 2, active)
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
        let _ = ui.right_click("2:").await;
        let menu = ui.app.menu.as_ref().expect("the tab's menu");
        assert_eq!(menu.title(), ui.app.tabs[1].name());
        let _ = ui.click("close tabs to the right").await;
        assert_eq!(ui.app.tabs.len(), 2);
        assert_eq!(ui.app.tabs[1].repo.id(), second, "the third went");

        let _ = ui.right_click("2:").await;
        let _ = ui.click("close others").await;
        assert_eq!(ui.app.tabs.len(), 1);
        assert_eq!(ui.app.tabs[0].repo.id(), second);
        assert_eq!(ui.app.active, 0);
        assert!(ui.app.dialog.is_none(), "nothing ran: no question");
        assert!(ui.flash().starts_with("closed"), "{}", ui.flash());
    }
}
