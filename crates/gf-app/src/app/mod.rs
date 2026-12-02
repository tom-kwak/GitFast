//! Root of the UI: owns feature states, routes messages, reacts to feature
//! outputs and lays out the window.
//!
//! ```text
//! ┌ tabs ─────────────────────────────────────────────────────────┐
//! ├ toolbar: fetch pull push │ branch stash refresh ──────────────┤
//! │ refs     │ history (graph)                  │ working tree     │
//! │ sidebar  ├──────────────────────────────────┤                  │
//! │          │ diff                             ├──────────────────┤
//! │          │                                  │ commit           │
//! ├ command log (⌘J) ─────────────────────────────────────────────┤
//! │ gf ❯ prompt                                                   │
//! └ status line ──────────────────────────────────────────────────┘
//! ```
//!
//! Split by concern: `ops` runs git work, `outputs` reacts to feature
//! outputs, `dialogs` owns confirmation/input dialogs.

mod advanced;
mod branch_delete;
mod clone;
mod dialogs;
mod drag;
mod focus;
mod history_search;
mod identity;
#[cfg(test)]
mod keyboard_tests;
/// Memory benchmark, kept with its instructions in `tools/mem-bench/`.
#[cfg(all(test, feature = "mem-bench"))]
#[path = "../../../../tools/mem-bench/bench.rs"]
mod mem_bench;
mod ops;
mod outputs;
#[cfg(test)]
mod regression_tests;
mod reveal;
mod settings;
mod terminals;
#[cfg(test)]
mod ui_sweep;
mod undoing;
mod worktree_ops;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gf_config::{AppPaths, Settings};
use gf_core::model::RepoId;
use gf_core::{CoreEvent, EventBus};
use gf_git::{CancellationToken, GitRunner, Progress, Repository};
use iced::futures::StreamExt;
use iced::widget::{center, column, container, opaque, operation, row, stack};
use iced::{
    Background, Color, Element, Length, Padding, Subscription, Task, event, keyboard, window,
};

use self::dialogs::Purpose;
use crate::feature::{Cx, Feature, Update};
use crate::features::code_view;
use crate::features::command_log::NoteKind;
use crate::features::context_menu;
use crate::features::dialog::{self, Dialog};
use crate::features::prompt::PROMPT_ID;
use crate::features::status_line::Flash;
use crate::features::{
    changes, command_log, commit_box, diff_view, history, prompt, repo_picker, settings_view,
    sidebar, status_line, tab_list, tab_switcher, tabs, terminal, toolbar, welcome, worktrees,
};
use crate::nav::{Key, Nav, Pane};
use crate::repo_tab::{History, RepoTab, Snapshot};
use crate::theme::{self, Tokens, style};
use crate::widgets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Open,
    /// ⌘,: app-wide preferences.
    Settings,
    /// ⌘⌫: forget the selected repository in the open window.
    Forget,
    /// ⌃⇥ / ⌃⇧⇥: walk the tabs in most-recently-used order.
    CycleTab {
        back: bool,
    },
    /// ⌘P: the dropdown of all tabs (`▾ N tabs`).
    TabList,
    /// ⌘Z / ⌘⇧Z outside text fields.
    Undo,
    Redo,
    /// ⌘⇧[ / ⌘⇧]: the tab to the left / right.
    PrevTab,
    NextTab,
    /// ⌘⌥⇧[ / ⌘⌥⇧]: move the active tab one place left / right.
    MoveTab {
        right: bool,
    },
    CloseTab,
    Refresh,
    SelectTab(usize),
    FocusPrompt,
    ToggleLog,
    ToggleTerminal,
    /// ⌘⇧T: another shell in the tab.
    NewTerminal,
    /// ⌘⇧↑ / ⌘⇧↓: the terminal card above / below.
    CycleTerminal {
        back: bool,
    },
    ToggleRefs,
    /// ⌘⇧B: REFS ⇄ WORKTREES in the refs panel.
    RefsMode,
    ToggleHistory,
    ToggleLocal,
    HistoryPrev,
    HistoryNext,
    Complete,
    Commit,
    Escape,
    Enter,
    /// ⌘[ / ⌘]: HISTORY / WORKING TREE mode of the main area.
    CodeView(diff_view::Role),
    FindInFile,
    FindMatch {
        back: bool,
    },
    /// ⌘C outside text fields: the selected diff lines.
    Copy,
    /// ⌘A outside text fields: every line of the diff in focus, or every
    /// working tree file.
    SelectAll,
    Quit,
}

/// What to do after an operation finished, besides refreshing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpKind {
    Generic,
    ResolveConflict(PathBuf),
    Stage {
        git_dir: PathBuf,
        file: Option<PathBuf>,
    },
    Checkout(PathBuf),
    DeleteBranches(PathBuf),
    /// Close the tabs of these trees once removed.
    RemoveWorktrees(Vec<PathBuf>),
    /// Open the new tree in a tab when `open`; then copy the files
    /// `.worktreeinclude` lists into it when `include`.
    AddWorktree {
        path: PathBuf,
        open: bool,
        include: bool,
    },
    /// Copying `.worktreeinclude` files into a new tree: it runs after the
    /// tree opens, so the add never waits on the walk of ignored files.
    CopyIncluded,
    Commit,
    Fetch,
    Push {
        branch: Option<String>,
        /// Explicit destination; `None` pushes the current branch.
        to: Option<PushTo>,
        /// Only an ordinary push can offer a force-with-lease retry.
        offer_force: bool,
        /// Tags to include if a guarded push needs another confirmation.
        tags: Option<crate::repo_tab::PendingTags>,
    },
    Pull(gf_git::PullMode),
    /// Another operation that talks to a server (run again after logging
    /// in when the server refuses it).
    Remote(RemoteOp),
    /// Undoing (or redoing) a step: it moves to the other stack once this
    /// succeeds.
    Undo {
        redo: bool,
    },
}

/// Operations besides fetch/pull/push that reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteOp {
    PushTag { remote: String, name: String },
    UpdateSubmodules,
    LfsPull,
}

#[derive(Debug, PartialEq, Eq)]
enum CheckoutPhase {
    /// A linked tree reads its base before switching (see `guard_base`).
    Guarding(RepoId),
    Measuring(RepoId),
    Running,
    RefreshQueued,
    Refreshing(RepoId),
}

#[derive(Debug)]
struct Checkout {
    /// Full ref of the row the user activated, or a revision for a detached checkout.
    target: String,
    phase: CheckoutPhase,
}

/// Where to push a branch that is not the current one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushTo {
    pub remote: String,
    /// `<local branch>:<branch on the remote>`.
    pub refspec: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenView {
    Repository,
    Terminal,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tabs(tabs::Message),
    Toolbar(toolbar::Message),
    Welcome(welcome::Message),
    Prompt(prompt::Message),
    Log(command_log::Message),
    Terminal(iced_term::Event),
    /// Clicks on the terminal cards.
    Terminals(terminal::Message),
    PaintTerminal,
    /// Ask the shells that printed lately what they run now.
    TerminalJobs,
    Sidebar(sidebar::Message),
    /// The worktrees view of the active tab (clicks, keys).
    Worktrees(worktrees::Message),
    /// A worktrees view result for tab `RepoId` (statuses read).
    WorktreesOf(RepoId, worktrees::Message),
    /// `REFS │ WORKTREES` above the refs panel.
    RefsMode(worktrees::RefsMode),
    /// Read the other trees' statuses again (they are not watched).
    WorktreePoll,
    /// The window gained (`true`) or lost focus.
    WindowFocus(bool),
    WindowHeight(f32),
    ResizeTerminalStart,
    ResizeTerminal(f32),
    ResizeTerminalDone,
    ResizeTerminalReset,
    Changes(changes::Message),
    History(history::Message),
    LocalDiff(diff_view::Message),
    CommitDiff(diff_view::Message),
    /// Switch the code view between local and commit changes.
    CodeView(diff_view::Role),
    Commit(commit_box::Message),
    Dialog(dialog::Message),
    CodeDialog(code_view::Message),
    PathRevealed(Result<(), String>),
    Picker(repo_picker::Message),
    Switcher(tab_switcher::Message),
    TabList(tab_list::Message),
    Settings(settings_view::Message),
    /// A login was saved in Git's credential helper, with the result of
    /// the read check (`Err`: not saved).
    LoggedIn(Box<settings::LoggedIn>),
    /// A login was removed from git's credential helper, or not.
    LoggedOut(gf_hosting::Account, Result<(), String>),
    /// Something the settings screen reads in the background.
    SettingsProbed(settings::Probed),
    /// Show the open-repository window (⌘O, `+ open`).
    OpenPicker,
    /// An animation frame (only subscribed to while something animates).
    Frame,

    Core(CoreEvent),
    Key(Shortcut),
    /// A key press from the keyboard (see `focus` for who gets it).
    KeyInput(focus::KeyInput),
    /// A panel was clicked: it takes the arrow keys.
    FocusPane(Pane),
    /// A press in the window: `true` inside the shell panel, which then
    /// has the keyboard like a panel; `false` anywhere else.
    TerminalFocus(bool),
    Menu(context_menu::Message),
    Tick,
    FileHovered,
    FileHoverLeft,
    FileDropped(PathBuf),
    /// ⌘ (Ctrl elsewhere) pressed or released.
    /// Keyboard modifiers changed (shift/⌘ change what clicks do).
    Modifiers(keyboard::Modifiers),

    Open(PathBuf),
    Opened(PathBuf, OpenView, Result<Box<Repository>, String>),
    Restored(Vec<Repository>, Option<usize>),
    /// Whether git starts (checked once at boot, off the UI thread).
    GitChecked(bool),
    /// A git program typed in Settings → TOOLS was tried: (program, as
    /// typed, its `--version` when it ran).
    GitProgramChecked(PathBuf, String, Option<String>),
    /// The system's light or dark mode, at start and whenever it changes.
    SystemTheme(iced::theme::Mode),
    /// While dragging: the mouse moved here (window coordinates).
    DragMoved(iced::Point),
    /// While dragging: the mouse button was let go.
    DragReleased,
    /// While dragging: Esc, or the window lost focus.
    DragCancelled,
    /// Picked from the menu a drop on the checked-out branch opened.
    Dropped(drag::Dropped),
    /// Who git commits as in a tab's repository.
    IdentityChecked(RepoId, gf_git::ops::identity::Identity),
    /// git's global name and email were set (the name), or not (why).
    IdentitySet(Result<String, String>),
    PickFolder,
    Picked(Option<PathBuf>),
    Loaded(RepoId, Result<Arc<Snapshot>, String>),
    HistoryLoaded(RepoId, u64, String, Result<Arc<History>, String>),
    CommitSearchFinished(
        RepoId,
        u64,
        Result<Vec<history::commit_search::Hit>, String>,
    ),
    CommitSearchLocated(
        RepoId,
        u64,
        gf_core::model::Oid,
        Result<Option<usize>, String>,
    ),
    FileSearchPathsLoaded(
        RepoId,
        u64,
        gf_core::model::Oid,
        Result<Arc<history::file_search::Index>, String>,
    ),
    FileSearchFiltered(
        RepoId,
        u64,
        u64,
        gf_core::model::Oid,
        Vec<history::file_search::Hit>,
    ),
    DiffFinished(RepoId, diff_view::Role, diff_view::Completion),
    AmendTextLoaded(RepoId, Option<String>),
    SyncProgress(Progress),
    CloneProgress(Progress),
    CloneDone(Box<clone::CloneDone>),
    /// `[ cancel ]` beside the clone in the status line.
    CancelClone,
    OpDone {
        repo: RepoId,
        label: String,
        kind: OpKind,
        result: Result<(), String>,
        /// What it changed, to undo it.
        step: Option<Box<crate::undo::Step>>,
    },
    IntegrateDone {
        repo: RepoId,
        label: String,
        result: Result<gf_git::Integration, String>,
        record: Option<Box<advanced::Recorded>>,
    },
    /// The repository state an undo / redo is about to replace.
    /// Saved work tree copies were (or could not be) kept from `git gc`.
    UndoPinned(Result<(), String>),
    UndoChecked {
        repo: RepoId,
        redo: bool,
        now: Result<Box<gf_git::Capture>, String>,
        /// Commits already on the upstream that the step takes off the
        /// branch.
        published: usize,
    },
    Banner(crate::features::op_banner::Message),
    Conflict(crate::features::conflict_view::Message),
    Blame(crate::features::blame_view::Message),
    BlameTask(RepoId, u64, crate::features::blame_view::Message),
    BlameLoaded(RepoId, u64, PathBuf, Result<Vec<gf_git::BlameLine>, String>),
    BlameHighlighted(
        RepoId,
        u64,
        PathBuf,
        Option<Arc<Vec<crate::highlight::Spans>>>,
    ),
    ConflictLoaded(
        RepoId,
        u64,
        PathBuf,
        Result<Arc<crate::features::conflict_view::Prepared>, String>,
    ),
    BisectDone(RepoId, Result<gf_git::BisectProgress, String>),
    /// Plan for the rebase editor; the ids, when given, are preset to squash.
    RebasePlanLoaded(
        RepoId,
        gf_core::model::Oid,
        Result<Vec<gf_git::TodoItem>, String>,
        Option<Vec<gf_core::model::Oid>>,
    ),
    RebaseEditor(crate::features::rebase_editor::Message),
    /// What the squash dialog shows; `selected` is how many of the ids the
    /// user picked (the rest filled a gap).
    SquashPreviewed {
        repo: RepoId,
        ids: Vec<gf_core::model::Oid>,
        selected: usize,
        result: Result<gf_git::SquashPreview, String>,
    },
    /// Undo the latest step of the active tab (⌘Z).
    Undo,
    /// Redo the latest undone step (⌘⇧Z).
    Redo,
    /// The undo history list (status line).
    UndoList(crate::features::undo_list::Message),
    /// The discard confirmation can be shown: `fits` says whether a copy
    /// of what it throws away can be kept for undo.
    DiscardMeasured {
        repo: RepoId,
        tracked: Vec<std::path::PathBuf>,
        untracked: Vec<std::path::PathBuf>,
        fits: bool,
    },
    /// What would keep the changes from coming along to branch `name`:
    /// the switch dialog can be shown.
    SwitchMeasured {
        repo: RepoId,
        name: String,
        remote: bool,
        /// Branch the changes are on.
        from: String,
        changed: usize,
        blocked: Result<Vec<PathBuf>, String>,
    },
    /// The base of a linked tree, read before switching it to `name`.
    /// Whether `git pull` rebases in the tree an update from its base
    /// runs in: the dialog's default.
    UpdateModeRead(worktree_ops::UpdateFromBase, bool),
    WorkBaseRead {
        repo: RepoId,
        name: String,
        remote: bool,
        base: Option<String>,
    },
    /// Where a commit to find is in the main history (see `reveal`).
    CommitLocated {
        repo: RepoId,
        oid: gf_core::model::Oid,
        result: Result<Option<reveal::Located>, String>,
    },
    /// A drag on the file list / diff divider starts.
    ResizeListStart,
    /// The divider is being dragged: pixels from where the drag started.
    ResizeList(f32),
    /// The divider was let go: remember the width.
    ResizeListDone,
    /// Double-click on the divider: back to the default width.
    ResizeListReset,
    /// The refs panel divider is pressed: a drag starts.
    ResizeRefsStart,
    /// The refs panel divider moved `dx` pixels from where the drag started.
    ResizeRefs(f32),
    /// The refs panel divider is released: remember the width.
    ResizeRefsDone,
    /// Double-click on the refs panel divider: back to the default width.
    ResizeRefsReset,
    /// The divider under HISTORY is pressed: a drag starts.
    ResizeHistoryStart,
    /// The divider under HISTORY moved: the distance from where the drag
    /// started, as a share of the height HISTORY and CHANGES split.
    ResizeHistory(f32),
    /// The divider under HISTORY is released: remember the height.
    ResizeHistoryDone,
    /// Double-click on the divider under HISTORY: back to the default.
    ResizeHistoryReset,
    GitFinished {
        repo: Option<RepoId>,
        args: Vec<String>,
        result: Result<(), String>,
        open_after: Option<PathBuf>,
    },
}

#[derive(Debug)]
pub struct App {
    paths: AppPaths,
    settings: Settings,
    tokens: Tokens,
    /// Where the movable shortcuts are (Settings → KEYS).
    keymap: crate::keymap::Keymap,
    /// List width when the divider drag started (see `ResizeList`).
    list_drag_start: Option<f32>,
    /// Refs panel width when the divider drag started (see `ResizeRefs`).
    refs_drag_start: Option<f32>,
    /// HISTORY's share when its divider drag started (see `ResizeHistory`).
    history_drag_start: Option<f32>,
    bus: EventBus,
    runner: GitRunner,
    /// Asks hosting services whose token it is (log-in checks).
    hosting_api: crate::hosting::HostingApi,
    tabs: Vec<RepoTab>,
    active: usize,
    prompt: prompt::State,
    log: command_log::State,
    dialog: Option<Dialog<Purpose>>,
    code_dialog: Option<code_view::State>,
    code_dialog_request: u64,
    settings_open: bool,
    /// The settings screen's section and what it read in the background.
    settings_page: settings_view::Page,
    /// Open-repository window (modal, under a confirmation it asks for).
    picker: Option<repo_picker::State>,
    /// Tabs by last use, for ⌃⇥.
    mru: tab_switcher::Mru,
    /// ⌃⇥ switcher shown: the highlighted position in the MRU order.
    switcher: Option<usize>,
    /// The `▾ N tabs` dropdown, when open.
    tab_list: Option<tab_list::State>,
    /// The undo history list, when open.
    undo_list: Option<crate::features::undo_list::State>,
    /// Open action menu (right-click / `actions ▾`).
    menu: Option<context_menu::State<Message>>,
    /// The open menu is the shell's (closing it returns to the shell).
    menu_from_terminal: bool,
    /// A branch or commit being dragged onto the checked-out branch.
    drag: Option<drag::Drag>,
    /// Where the mouse was last pressed: menus open there.
    pointer: crate::widgets::pointer::Pointer,
    /// Interactive rebase plan being edited (modal).
    /// Running fetch/pull/push and its cancel handle.
    sync: Option<(toolbar::Sync, CancellationToken)>,
    /// A clone from the open window, shown in the status line.
    cloning: Option<clone::Cloning>,
    /// Keyed by worktree git directory so a running switch survives closing its tab.
    checkouts: HashMap<PathBuf, Checkout>,
    stage_files: HashMap<PathBuf, ops::FileStages>,
    deleting_branches: HashSet<PathBuf>,
    flash: Option<Flash>,
    /// When the app last became busy; the status line shows `working` only
    /// once that has lasted [`BUSY_SHOWN_AFTER`].
    busy_since: Option<Instant>,
    tick: usize,
    drop_hover: bool,
    /// `git --version` failed at startup: the welcome screen says how to get git.
    git_missing: bool,
    /// The system is in dark mode (what the `system` theme follows);
    /// dark until it says otherwise.
    system_dark: bool,
    /// While ⌘ is held, characters a text field inserts are shortcut keys,
    /// not typing (see `Message::Prompt`).
    /// Currently held modifiers.
    modifiers: keyboard::Modifiers,
    /// The gf window has focus: other trees are polled only then.
    window_focused: bool,
    window_height: f32,
    terminal_drag_start: Option<f32>,
    /// A merge to run once the tree it runs in is open in a tab (merging a
    /// worktree's branch into its base, from the worktrees view).
    integrate_after_open: Option<worktree_ops::IntegrateAfterOpen>,
    /// A tree to remove once the merge running in that tab goes through.
    clean_after_merge: Option<(RepoId, worktree_ops::CleanAfterMerge)>,
    /// Repositories being opened (for the busy indicator).
    opening: usize,
    /// Panel the arrow keys drive while no text field has focus.
    focus: Pane,
    /// The user is typing in the prompt: give it focus back after a
    /// dialog, menu or command.
    typing: bool,
    /// The shell was clicked last: it has the keyboard, and its panel the
    /// accent border in place of [`Self::focus`]'s.
    terminal_focused: bool,
    /// The menu being opened was asked for from the keyboard.
    menu_by_key: bool,
}

impl App {
    pub fn boot(paths: AppPaths, settings: Settings) -> (Self, Task<Message>) {
        let bus = EventBus::default();
        let mut runner = GitRunner::new()
            .with_event_bus(bus.clone())
            // gf has no interactive editor yet: make git fail fast instead of
            // hanging on an invisible vi (see git_actions::hint_for_error).
            .with_env([("GIT_EDITOR", "false"), ("GIT_SEQUENCE_EDITOR", "false")]);
        if let Some(git) = &settings.git.executable {
            gf_core::set_git_program(git);
            runner = runner.with_git_path(git);
        }
        let tokens = theme::preset(theme::resolve(&settings.appearance.theme, true))
            .with_font_size(settings.appearance.font_size);
        let (keymap, key_notes) = crate::keymap::Keymap::from_settings(&settings.keys);
        crate::keymap::install(&keymap);

        // Restore tabs from last session, in their original order.
        let to_restore = settings.repos.open.clone();
        let no_tabs = to_restore.is_empty();
        let active = settings.repos.active;
        let restore = if to_restore.is_empty() {
            Task::none()
        } else {
            let runner = runner.clone();
            Task::perform(
                async move {
                    // Opened all at once (each asks git where the repository
                    // is); the tabs keep their saved order.
                    let opened = iced::futures::future::join_all(
                        to_restore
                            .iter()
                            .map(|path| Repository::open(path, runner.clone())),
                    )
                    .await;
                    let mut repos = Vec::new();
                    for (path, result) in to_restore.iter().zip(opened) {
                        match result {
                            Ok(r) => repos.push(r),
                            Err(e) => {
                                tracing::warn!(path = %path.display(), error = %e, "could not restore tab")
                            }
                        }
                    }
                    repos
                },
                move |repos| Message::Restored(repos, active),
            )
        };

        let mut app = Self {
            paths,
            settings,
            tokens,
            keymap,
            list_drag_start: None,
            refs_drag_start: None,
            history_drag_start: None,
            bus,
            runner,
            hosting_api: crate::hosting::HostingApi::new(),
            tabs: Vec::new(),
            active: 0,
            prompt: prompt::State::default(),
            log: command_log::State::default(),
            dialog: None,
            code_dialog: None,
            code_dialog_request: 0,
            settings_open: false,
            settings_page: settings_view::Page::default(),
            picker: None,
            mru: tab_switcher::Mru::default(),
            switcher: None,
            tab_list: None,
            undo_list: None,
            menu: None,
            menu_from_terminal: false,
            pointer: crate::widgets::pointer::Pointer::default(),
            sync: None,
            cloning: None,
            checkouts: HashMap::new(),
            stage_files: HashMap::new(),
            deleting_branches: HashSet::new(),
            flash: None,
            busy_since: None,
            tick: 0,
            drop_hover: false,
            git_missing: false,
            system_dark: true,
            drag: None,
            modifiers: keyboard::Modifiers::empty(),
            window_focused: true,
            window_height: crate::platform::INITIAL_WINDOW_HEIGHT,
            terminal_drag_start: None,
            integrate_after_open: None,
            clean_after_merge: None,
            opening: 0,
            focus: Pane::default(),
            typing: no_tabs,
            terminal_focused: false,
            menu_by_key: false,
        };
        let focus = if no_tabs {
            operation::focus(PROMPT_ID)
        } else {
            Task::none()
        };
        let git_check = Task::perform(
            async {
                tokio::task::spawn_blocking(gf_core::tool_path::git_available)
                    .await
                    .unwrap_or(false)
            },
            Message::GitChecked,
        );
        if !key_notes.is_empty() {
            app.log.note(
                NoteKind::Error,
                "some shortcuts in settings.toml were not used",
                key_notes,
            );
        }
        let system_theme = iced::system::theme().map(Message::SystemTheme);
        (app, Task::batch([restore, focus, git_check, system_theme]))
    }

    pub fn title(&self) -> String {
        match self.active_tab() {
            Some(tab) => match tab.head_label() {
                Some(head) => format!("gf — {} ⎇ {head}", tab.name()),
                None => format!("gf — {}", tab.name()),
            },
            None => "gf".into(),
        }
    }

    pub fn theme(&self) -> iced::Theme {
        self.tokens.iced_theme()
    }

    fn rebase_editor(&self) -> Option<&crate::features::rebase_editor::State> {
        self.active_tab()?.rebase_editor.as_ref()
    }

    fn active_tab(&self) -> Option<&RepoTab> {
        self.tabs.get(self.active)
    }

    fn active_tab_mut(&mut self) -> Option<&mut RepoTab> {
        self.tabs.get_mut(self.active)
    }

    fn tab_mut(&mut self, id: RepoId) -> Option<&mut RepoTab> {
        self.tabs.iter_mut().find(|t| t.repo.id() == id)
    }

    fn busy(&self) -> bool {
        self.opening > 0
            || self.sync.is_some()
            || !self.checkouts.is_empty()
            || !self.deleting_branches.is_empty()
            || self.tabs.iter().any(|t| t.loading)
            || self.log.has_running()
    }

    /// Whether the status line shows `working`. A quick git write (staging
    /// a file) ends before anyone could read it, and flashing it would only
    /// make the bar jump; a branch switch says so right away.
    fn shows_busy(&self, switching: bool) -> bool {
        switching
            || self
                .busy_since
                .is_some_and(|since| since.elapsed() >= BUSY_SHOWN_AFTER)
    }

    fn flash(&mut self, kind: NoteKind, text: impl Into<String>) {
        self.flash = Some(Flash {
            kind,
            text: text.into(),
        });
    }

    fn save_settings(&mut self) {
        self.settings.repos.open = self
            .tabs
            .iter()
            .map(|t| t.repo.cwd().to_path_buf())
            .collect();
        self.settings.repos.active = (!self.tabs.is_empty()).then_some(self.active);
        if let Err(e) = self.settings.save(&self.paths.settings_file()) {
            self.log.note(
                NoteKind::Error,
                "could not save settings",
                vec![e.to_string()],
            );
        }
    }

    /// Make the commit list visible when an action explicitly shows history.
    fn expand_history(&mut self) {
        if !self.settings.appearance.show_history {
            self.settings.appearance.show_history = true;
            self.save_settings();
        }
    }

    // ------------------------------------------------------------- update

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        // Any message may have brought a tab to the front or queued a read.
        let task = Task::batch([task, self.sync_history_search(), self.load_due()]);
        self.busy_since = if self.busy() {
            self.busy_since.or_else(|| Some(Instant::now()))
        } else {
            None
        };
        // Anything may have written to the command log (notes, git output).
        match self.log.follow() {
            follow if follow.units() == 0 => task,
            follow => Task::batch([task, follow.map(Message::Log)]),
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tabs(m) => match m {
                tabs::Message::Select(i) => self.select_tab(i),
                tabs::Message::Close(i) => self.close_tab(i),
                tabs::Message::Open => self.update(Message::OpenPicker),
                tabs::Message::Settings => self.toggle_settings(),
                tabs::Message::List => self.toggle_tab_list(),
                tabs::Message::Moved(from, to) => self.move_tab(from, to),
            },
            Message::Toolbar(m) => self.on_toolbar(m),
            Message::Welcome(m) => match m {
                welcome::Message::OpenRecent(p) => self.update(Message::Open(p)),
                welcome::Message::Open => self.update(Message::OpenPicker),
                welcome::Message::GetGit => {
                    if let Err(e) = crate::platform::open_url(crate::platform::GIT_DOWNLOAD_URL) {
                        self.flash(NoteKind::Error, format!("could not open the browser: {e}"));
                    }
                    Task::none()
                }
            },
            Message::Modifiers(m) => {
                self.modifiers = m;
                // Letting go of ⌃ picks the highlighted tab.
                if !m.control() && self.switcher.is_some() {
                    return self.finish_switch();
                }
                Task::none()
            }
            Message::TabList(m) => self.on_tab_list(m),
            Message::Settings(m) => self.on_settings(m),
            Message::LoggedIn(done) => self.logged_in(*done),
            Message::LoggedOut(account, result) => self.logged_out(account, result),
            Message::SettingsProbed(probed) => self.settings_probed(probed),
            Message::CodeDialog(m) => self.on_code_view(m),
            Message::PathRevealed(result) => {
                if let Err(e) = result {
                    self.flash(NoteKind::Error, format!("could not show it: {e}"));
                }
                Task::none()
            }
            Message::Switcher(tab_switcher::Message::Pick(i)) => {
                self.switcher = None;
                self.select_tab(i)
            }
            // Keys belong to the open menu or settings.
            Message::Prompt(_)
                if self.menu.is_some()
                    || self.settings_open
                    || self.code_dialog.is_some()
                    || self.dialog.is_some() =>
            {
                Task::none()
            }
            // ⌘O must open a folder, not type "o" into the prompt.
            Message::Prompt(prompt::Message::Input(_)) if self.modifiers.command() => Task::none(),
            Message::Prompt(m) => {
                if matches!(m, prompt::Message::Input(_) | prompt::Message::Submit) {
                    self.typing = true;
                }
                let Update { task, output } = self.prompt.update(m);
                let task = task.map(Message::Prompt);
                match output {
                    Some(prompt::Output::Run {
                        cmd,
                        converted_from,
                    }) => {
                        if let Some(original) = converted_from {
                            self.log.note(
                                NoteKind::Info,
                                format!("'{original}' was typed with the Korean input method"),
                                vec!["converted to the English keys you pressed".into()],
                            );
                        }
                        Task::batch([task, self.run_prompt_command(cmd)])
                    }
                    Some(prompt::Output::Invalid { line, error }) => {
                        self.log.note(NoteKind::Error, line, vec![error.clone()]);
                        self.flash(NoteKind::Error, error);
                        task
                    }
                    None => task,
                }
            }
            Message::Terminal(iced_term::Event::BackendCall(id, cmd)) => {
                let Some(i) = self.tabs.iter().position(|tab| tab.terminal.owns(id)) else {
                    return Task::none();
                };
                // Move focus when the shell that owned the keys went away.
                // An exit in the background leaves the current field alone.
                let focused = i == self.active
                    && self.tabs[i].terminal.id() == Some(id)
                    && self.terminal_has_focus();
                match (self.tabs[i].terminal.update(id, cmd), focused) {
                    (Some(true), true) => self.tabs[i].terminal.focus(),
                    (Some(false), true) => self.focus_prompt(),
                    _ => Task::none(),
                }
            }
            Message::Terminals(m) => self.on_terminal_card(m),
            Message::TerminalJobs => {
                let now = std::time::Instant::now();
                for tab in &mut self.tabs {
                    tab.terminal.refresh(now);
                }
                Task::none()
            }
            Message::PaintTerminal => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.terminal.paint();
                }
                Task::none()
            }
            Message::Log(m) => {
                let Update { task, output } = self.log.update(m);
                match output {
                    Some(command_log::Output::Terminal) => self.open_terminal(),
                    Some(command_log::Output::Collapse) => self.on_shortcut(Shortcut::ToggleLog),
                    None => task.map(Message::Log),
                }
            }
            Message::Sidebar(m) => {
                let m = match m {
                    sidebar::Message::Select(sidebar::Selection::Ref(name))
                        if (name.starts_with("refs/heads/")
                            || name.starts_with("refs/remotes/"))
                            && self.modifiers.shift() =>
                    {
                        sidebar::Message::SelectBranchRange(name)
                    }
                    sidebar::Message::Select(sidebar::Selection::Ref(name))
                        if (name.starts_with("refs/heads/")
                            || name.starts_with("refs/remotes/"))
                            && self.modifiers.command() =>
                    {
                        sidebar::Message::ToggleBranch(name)
                    }
                    other => other,
                };
                if matches!(
                    m,
                    sidebar::Message::Select(_)
                        | sidebar::Message::RightClick(_)
                        | sidebar::Message::Toggle(_)
                        | sidebar::Message::ToggleBranch(_)
                        | sidebar::Message::SelectBranchRange(_)
                ) {
                    self.focus_pane(Pane::Sidebar);
                }
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                let snap = tab.snapshot.clone();
                let Update { task, output } = tab.sidebar.update_with(m, snap.as_deref());
                let task = task.map(Message::Sidebar);
                match output {
                    Some(o) => Task::batch([task, self.on_sidebar(o)]),
                    None => task,
                }
            }
            Message::RefsMode(mode) => {
                let worktrees = mode == worktrees::RefsMode::Worktrees;
                if !self.settings.appearance.show_refs
                    || self.settings.appearance.worktrees_view != worktrees
                {
                    self.settings.appearance.show_refs = true;
                    self.settings.appearance.worktrees_view = worktrees;
                    self.save_settings();
                }
                self.focus_pane(Pane::Sidebar);
                let id = self.active_tab().map(|t| t.repo.id());
                id.map_or_else(Task::none, |id| self.request_worktrees(id))
            }
            Message::WorktreePoll => {
                let id = self.active_tab().map(|t| t.repo.id());
                id.map_or_else(Task::none, |id| self.request_worktrees(id))
            }
            Message::WindowFocus(focused) => {
                self.window_focused = focused;
                let task = self.update(Message::Modifiers(keyboard::Modifiers::empty()));
                // Catch up with what the other trees did meanwhile.
                let id = self.active_tab().map(|t| t.repo.id()).filter(|_| focused);
                let poll = id.map_or_else(Task::none, |id| self.request_worktrees(id));
                // Set in a terminal meanwhile? Read it again.
                let identity = id
                    .filter(|_| {
                        self.active_tab()
                            .is_some_and(|t| t.commit.identity_missing())
                    })
                    .map_or_else(Task::none, |id| self.check_identity(id));
                Task::batch([task, poll, identity])
            }
            Message::Worktrees(m) => {
                if matches!(
                    m,
                    worktrees::Message::Click(_)
                        | worktrees::Message::Select(_)
                        | worktrees::Message::RightClick(_)
                ) {
                    self.focus_pane(Pane::Sidebar);
                }
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                let id = tab.repo.id();
                let Update { task, output } = tab.worktrees.update(m);
                let task = task.map(move |m| Message::WorktreesOf(id, m));
                match output {
                    Some(o) => Task::batch([task, self.on_worktrees(o)]),
                    None => task,
                }
            }
            Message::WorktreesOf(id, m) => {
                let Some(tab) = self.tab_mut(id) else {
                    return Task::none();
                };
                let Update { task, output } = tab.worktrees.update(m);
                let task = task.map(move |m| Message::WorktreesOf(id, m));
                let active = self.active_tab().is_some_and(|t| t.repo.id() == id);
                match output {
                    Some(o) if active => Task::batch([task, self.on_worktrees(o)]),
                    _ => task,
                }
            }
            Message::Changes(m) => {
                // Shift-click marks a range, ⌘-click adds/removes one file.
                let m = match m {
                    changes::Message::Select(path, group) if self.modifiers.shift() => {
                        changes::Message::SelectRange(path, group)
                    }
                    changes::Message::Select(path, group) if self.modifiers.command() => {
                        changes::Message::ToggleMark(path, group)
                    }
                    other => other,
                };
                if matches!(
                    m,
                    changes::Message::Select(..)
                        | changes::Message::ToggleMark(..)
                        | changes::Message::SelectRange(..)
                        | changes::Message::RightClick(..)
                        | changes::Message::ToggleFolder(..)
                        | changes::Message::SetTree(_)
                ) {
                    self.focus_pane(Pane::Changes);
                }
                let tree = self.settings.appearance.working_tree_dirs;
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                let snap = tab.snapshot.clone();
                let Update { task, output } = tab.changes.update_with(m, snap.as_deref(), tree);
                let task = task.map(Message::Changes);
                match output {
                    Some(o) => Task::batch([task, self.on_changes(o)]),
                    None => task,
                }
            }
            Message::History(history::Message::FindFile) => self.open_file_search(),
            Message::History(history::Message::Search(history::search::Message::QueryChanged(
                query,
            ))) => self.query_history_search(query),
            Message::History(history::Message::Search(history::search::Message::Dismiss)) => {
                self.close_file_search()
            }
            Message::History(history::Message::Search(history::search::Message::Activate(row))) => {
                self.activate_history_search(row)
            }
            Message::History(history::Message::Search(history::search::Message::Mode(mode))) => {
                self.set_history_search_mode(mode)
            }
            Message::History(history::Message::Search(history::search::Message::Retry)) => {
                let task = self.restart_history_search();
                Task::batch([task, self.restore_focus()])
            }
            Message::History(history::Message::Search(history::search::Message::Composing(
                active,
            ))) => {
                if let Some(search) = self
                    .active_tab_mut()
                    .and_then(|tab| tab.history.search_state_mut())
                {
                    search.composing = active;
                }
                Task::none()
            }
            Message::History(m) => {
                // Shift-click selects a range, ⌘-click adds/removes one.
                let m = match m {
                    history::Message::Select(oid) if self.modifiers.shift() => {
                        history::Message::SelectRange(oid)
                    }
                    history::Message::Select(oid) if self.modifiers.command() => {
                        history::Message::ToggleMark(oid)
                    }
                    other => other,
                };
                if matches!(
                    m,
                    history::Message::Select(_)
                        | history::Message::SelectRange(_)
                        | history::Message::ToggleMark(_)
                        | history::Message::RightClick(_)
                ) {
                    self.focus_pane(Pane::History);
                }
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                // Picking a commit in the history (click or arrow keys)
                // asks for its changes: blame gives way. A blame line
                // revealing its commit selects without this message, so
                // blame stays open then.
                if matches!(
                    m,
                    history::Message::Select(_)
                        | history::Message::SelectRange(_)
                        | history::Message::ToggleMark(_)
                ) {
                    tab.blame = None;
                }
                let snap = tab.snapshot.clone();
                let Update { task, output } = tab.history.update_with(m, snap.as_deref());
                let task = task.map(Message::History);
                match output {
                    Some(o) => Task::batch([task, self.on_history(o)]),
                    None => task,
                }
            }
            Message::LocalDiff(m) => self.on_diff_message(diff_view::Role::Local, m),
            Message::CommitDiff(m) => self.on_diff_message(diff_view::Role::Commit, m),
            Message::CodeView(role) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.code_view = role;
                }
                Task::none()
            }
            Message::Commit(m) => {
                let Some(tab) = self.active_tab_mut() else {
                    return Task::none();
                };
                if matches!(m, commit_box::Message::Submit { .. }) && tab.stage_update.is_some() {
                    self.flash(NoteKind::Info, "wait for staged changes to update");
                    return Task::none();
                }
                let Update { task, output } = tab.commit.update(m);
                let task = task.map(Message::Commit);
                match output {
                    Some(o) => Task::batch([task, self.on_commit(o)]),
                    None => task,
                }
            }
            Message::Dialog(dialog::Message::OpenLink(url)) => self.open_url(&url),
            Message::Dialog(m) => {
                let Some(dialog) = self.dialog.as_mut() else {
                    return Task::none();
                };
                let typed = matches!(m, dialog::Message::Field(..));
                let before: Vec<String> = dialog.fields.iter().map(|f| f.value.clone()).collect();
                if let Some(outcome) = dialog.update(m) {
                    return self.on_dialog_outcome(outcome);
                }
                self.sync_login_dialog(before.first().map(String::as_str));
                self.sync_clone_destination(before.first().map(String::as_str));
                let Some(dialog) = self.dialog.as_ref() else {
                    return Task::none();
                };
                if typed {
                    return Task::none();
                }
                // A suggestion filled a field in: keep typing at its end.
                dialog
                    .fields
                    .iter()
                    .zip(&before)
                    .position(|(f, old)| f.value != *old)
                    .map(|i| {
                        if i == 0 && matches!(dialog.purpose, dialogs::Purpose::LogIn { .. }) {
                            1
                        } else {
                            i
                        }
                    })
                    .and_then(dialog::field_id)
                    .map_or_else(Task::none, |id| {
                        Task::batch([operation::focus(id), operation::move_cursor_to_end(id)])
                    })
            }

            Message::Core(CoreEvent::Command(e)) => {
                self.log.on_command_event(&e);
                Task::none()
            }
            Message::Core(CoreEvent::WorkTreeChanged { repo, paths }) => {
                let parts = self.worktree_parts(repo, &paths);
                self.request_touched(repo, parts, crate::repo_tab::Touched::paths(&paths))
            }
            Message::Core(CoreEvent::IndexChanged(repo)) => {
                if self.tabs.iter().any(|tab| {
                    tab.repo.id() == repo
                        && tab.stage_update == Some(crate::repo_tab::StageUpdate::Running)
                }) {
                    // The pending stage operation will refresh the finished index.
                    Task::none()
                } else {
                    self.request_parts(repo, crate::repo_tab::Parts::STATUS)
                }
            }
            // A checkout or fetch can also move submodules' recorded commits.
            Message::Core(CoreEvent::RefsChanged(repo)) => {
                let here = self.request_parts(
                    repo,
                    crate::repo_tab::Parts {
                        refs: true,
                        modules: true,
                        ..crate::repo_tab::Parts::STATUS
                    },
                );
                Task::batch([here, self.request_shared_refs(repo)])
            }
            Message::Core(CoreEvent::ConfigChanged(repo)) => self.request_parts(
                repo,
                crate::repo_tab::Parts {
                    config: true,
                    ..crate::repo_tab::Parts::STATUS
                },
            ),
            Message::Core(_) => Task::none(),
            Message::Key(k) => self.on_shortcut(k),
            Message::KeyInput(k) => self.on_key_press(k),
            Message::FocusPane(pane) => {
                self.focus_pane(pane);
                Task::none()
            }
            Message::TerminalFocus(focused) => {
                self.terminal_focused = focused;
                Task::none()
            }
            Message::Menu(m) => match self.menu.as_mut() {
                Some(menu) => {
                    let outcome = menu.update(m);
                    self.on_menu_outcome(outcome)
                }
                None => Task::none(),
            },
            Message::Tick => {
                self.tick = self.tick.wrapping_add(1);
                self.log.tick();
                Task::none()
            }
            Message::FileHovered => {
                self.drop_hover = true;
                Task::none()
            }
            Message::FileHoverLeft => {
                self.drop_hover = false;
                Task::none()
            }
            Message::FileDropped(path) => {
                self.drop_hover = false;
                // Dropping a file inside a repository opens that repository.
                let dir = if path.is_dir() {
                    path
                } else {
                    path.parent().map(Path::to_path_buf).unwrap_or(path)
                };
                self.update(Message::Open(dir))
            }

            Message::Open(path) => self.open_repository(path, OpenView::Repository),
            Message::Opened(path, view, result) => {
                self.opening = self.opening.saturating_sub(1);
                let after = self
                    .integrate_after_open
                    .take_if(|m| view == OpenView::Repository && m.path == path);
                match result {
                    Ok(repo) => {
                        let tab = self.add_tab(*repo);
                        if view == OpenView::Terminal {
                            return Task::batch([tab, self.open_terminal()]);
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
                            vec![e, "not a git repository? create one with `init`, or `clone <url>` into it".into()],
                        );
                        self.flash(NoteKind::Error, format!("✗ not a git repository: {shown}"));
                        Task::none()
                    }
                }
            }
            Message::GitChecked(found) => {
                self.git_missing = !found;
                if !found {
                    tracing::warn!(git = %gf_core::git_program().display(), "git not found");
                }
                Task::none()
            }
            Message::GitProgramChecked(program, typed, version) => {
                self.git_program_checked(program, typed, version)
            }
            Message::SystemTheme(mode) => {
                self.system_theme(mode);
                Task::none()
            }
            Message::IdentityChecked(id, identity) => {
                self.identity_checked(id, identity);
                Task::none()
            }
            Message::IdentitySet(result) => self.identity_set(result),
            Message::DragMoved(at) => {
                self.drag_moved(at);
                Task::none()
            }
            Message::DragReleased => self.drag_released(),
            Message::DragCancelled => {
                self.cancel_drag();
                Task::none()
            }
            Message::Dropped(dropped) => self.on_dropped(dropped),
            Message::Restored(repos, active) => {
                let tasks: Vec<_> = repos.into_iter().map(|r| self.add_tab(r)).collect();
                if let Some(a) = active.filter(|a| *a < self.tabs.len()) {
                    self.active = a;
                }
                self.note_active();
                Task::batch(tasks)
            }
            // Tests cannot show the system's folder chooser: it is cancelled.
            Message::PickFolder if cfg!(test) => Task::done(Message::Picked(None)),
            Message::PickFolder => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Open repository")
                        .pick_folder()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::Picked,
            ),
            Message::OpenPicker => self.open_picker(),
            Message::Frame => Task::none(),
            Message::Picker(m) => match self.picker.as_mut() {
                Some(p) => {
                    let Update { task, output } = p.update(m);
                    let task = task.map(Message::Picker);
                    match output {
                        Some(out) => Task::batch([task, self.on_picker_output(out)]),
                        None => task,
                    }
                }
                None => Task::none(),
            },
            Message::Picked(Some(path)) => self.update(Message::Open(path)),
            Message::Picked(None) => self.restore_focus(),
            Message::Loaded(id, result) => self.on_loaded(id, result),
            Message::HistoryLoaded(id, request, rev, result) => {
                let Some(tab) = self
                    .tab_mut(id)
                    .filter(|t| t.history_request == request && t.history.revision() == Some(&rev))
                else {
                    return Task::none();
                };
                match result {
                    Ok(h) => {
                        tab.history.loaded(&rev, h);
                        return self.reveal_pending(id);
                    }
                    Err(e) => {
                        tab.history.load_failed();
                        tab.history.take_pending_reveal();
                        self.log
                            .note(NoteKind::Error, format!("history of {rev}"), vec![e]);
                    }
                }
                Task::none()
            }
            Message::CommitSearchFinished(id, generation, result) => {
                self.commit_search_finished(id, generation, result)
            }
            Message::CommitSearchLocated(id, generation, oid, result) => {
                self.commit_search_located(id, generation, oid, result)
            }
            Message::FileSearchPathsLoaded(id, request, oid, result) => {
                self.file_search_paths_loaded(id, request, oid, result)
            }
            Message::FileSearchFiltered(id, request, generation, oid, hits) => {
                self.file_search_filtered(id, request, generation, oid, hits)
            }
            Message::DiffFinished(id, role, done) => {
                let Some(tab) = self.tab_mut(id) else {
                    return Task::none();
                };
                let next = tab
                    .diff_mut(role)
                    .finish(done)
                    .map(move |next| Message::DiffFinished(id, role, next));
                Task::batch([next, self.reveal_picked_file(id, role)])
            }
            Message::AmendTextLoaded(id, message) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.commit.set_last_message(message);
                }
                Task::none()
            }
            Message::CloneProgress(p) => self.clone_progress(p),
            Message::CloneDone(done) => self.clone_done(*done),
            Message::CancelClone => {
                self.cancel_clone();
                Task::none()
            }
            Message::SyncProgress(p) => {
                if let Some((sync, _)) = self.sync.as_mut() {
                    sync.progress = Some(p);
                }
                Task::none()
            }
            Message::OpDone {
                repo,
                label,
                kind,
                result,
                step,
            } => {
                let repo = match &kind {
                    OpKind::Checkout(git_dir)
                    | OpKind::DeleteBranches(git_dir)
                    | OpKind::Stage { git_dir, .. } => self
                        .tabs
                        .iter()
                        .find(|tab| tab.repo.handle().git_dir == *git_dir)
                        .map_or(repo, |tab| tab.repo.id()),
                    _ => repo,
                };
                let recorded = step.is_some();
                let pin = match step {
                    Some(step) => self.record_step(repo, *step),
                    None => Task::none(),
                };
                Task::batch([pin, self.on_op_done(repo, label, kind, result, recorded)])
            }
            Message::IntegrateDone {
                repo,
                label,
                result,
                record,
            } => self.on_integrate_done(repo, label, result, record),
            Message::UndoPinned(result) => {
                // Only the copies' lifetime is at stake: undo still works
                // until `git gc` removes them, and the next step tries again.
                if let Err(e) = result {
                    tracing::warn!(error = %e, "keeping undo copies from git gc");
                }
                Task::none()
            }
            Message::UndoChecked {
                repo,
                redo,
                now,
                published,
            } => self.on_undo_checked(repo, redo, now, published),
            Message::DiscardMeasured {
                repo,
                tracked,
                untracked,
                fits,
            } => self.show_discard(repo, tracked, untracked, fits),
            Message::CommitLocated { repo, oid, result } => {
                self.on_commit_located(repo, oid, result)
            }
            Message::SwitchMeasured {
                repo,
                name,
                remote,
                from,
                changed,
                blocked,
            } => self.show_switch(repo, name, remote, from, changed, blocked),
            Message::WorkBaseRead {
                repo,
                name,
                remote,
                base,
            } => self.on_work_base(repo, name, remote, base),
            Message::UpdateModeRead(update, rebase) => self.on_update_mode(update, rebase),
            Message::Banner(m) => self.on_banner(m),
            Message::Conflict(m) => self.on_conflict_message(m),
            Message::Blame(m) => self.on_blame_message(m),
            Message::BlameTask(id, request, m) => self.update_blame(id, request, m),
            Message::BlameLoaded(id, request, path, result) => {
                let Some(b) = self
                    .tab_mut(id)
                    .filter(|tab| tab.blame_request == request)
                    .and_then(|t| t.blame.as_mut())
                else {
                    return Task::none();
                };
                b.loaded(&path, result);
                // Show the lines right away, colors follow when ready.
                let Some(lines) = b.lines().filter(|_| b.path == path) else {
                    return Task::none();
                };
                Task::perform(
                    crate::features::blame_view::highlight(path.clone(), lines.clone()),
                    move |spans| Message::BlameHighlighted(id, request, path.clone(), spans),
                )
            }
            Message::BlameHighlighted(id, request, path, spans) => {
                if let (Some(b), Some(spans)) = (
                    self.tab_mut(id)
                        .filter(|tab| tab.blame_request == request)
                        .and_then(|t| t.blame.as_mut()),
                    spans,
                ) {
                    b.highlighted(&path, spans);
                }
                Task::none()
            }
            Message::ConflictLoaded(id, request, path, result) => {
                let tokens = self.tokens.clone();
                let active = self.active_tab().is_some_and(|tab| {
                    tab.repo.id() == id && tab.code_view == diff_view::Role::Local
                });
                if let Some(c) = self.tab_mut(id).and_then(|t| t.conflict.as_mut())
                    && c.path == path
                    && c.request == request
                    && c.loaded(result)
                    && active
                {
                    return c.reveal(&tokens).map(Message::Conflict);
                }
                Task::none()
            }
            Message::BisectDone(id, result) => self.on_bisect_done(id, result),
            Message::RebasePlanLoaded(id, base, plan, squash) => {
                self.on_rebase_plan(id, base, plan, squash)
            }
            Message::RebaseEditor(m) => self.on_rebase_editor(m),
            Message::SquashPreviewed {
                repo,
                ids,
                selected,
                result,
            } => self.on_squash_preview(repo, ids, selected, result),
            Message::Undo => self.undo_steps(false, 1),
            Message::Redo => self.undo_steps(true, 1),
            Message::UndoList(m) => self.on_undo_list(m),
            Message::ResizeListStart => {
                self.list_drag_start = Some(self.settings.appearance.list_cols);
                Task::none()
            }
            Message::ResizeList(dx) => {
                let start = *self
                    .list_drag_start
                    .get_or_insert(self.settings.appearance.list_cols);
                self.settings.appearance.list_cols =
                    resized_cols(start, dx, self.tokens.cols(1), MIN_LIST_COLS, MAX_LIST_COLS);
                Task::none()
            }
            Message::ResizeListDone => {
                self.list_drag_start = None;
                self.save_settings();
                Task::none()
            }
            Message::ResizeListReset => {
                self.settings.appearance.list_cols = gf_config::DEFAULT_LIST_COLS;
                self.save_settings();
                Task::none()
            }
            Message::ResizeRefsStart => {
                self.refs_drag_start = Some(self.settings.appearance.refs_cols);
                Task::none()
            }
            Message::ResizeRefs(dx) => {
                let start = *self
                    .refs_drag_start
                    .get_or_insert(self.settings.appearance.refs_cols);
                self.settings.appearance.refs_cols =
                    resized_cols(start, dx, self.tokens.cols(1), MIN_REFS_COLS, MAX_REFS_COLS);
                Task::none()
            }
            Message::ResizeRefsDone => {
                self.refs_drag_start = None;
                self.save_settings();
                Task::none()
            }
            Message::ResizeRefsReset => {
                self.settings.appearance.refs_cols = gf_config::DEFAULT_REFS_COLS;
                self.save_settings();
                Task::none()
            }
            Message::WindowHeight(height) => {
                self.window_height = height;
                Task::none()
            }
            Message::ResizeTerminalStart => {
                self.terminal_drag_start =
                    Some(self.terminal_height(self.settings.appearance.terminal_height));
                Task::none()
            }
            Message::ResizeTerminal(dy) => {
                if let Some(start) = self.terminal_drag_start {
                    let size = self.tokens.font_size;
                    self.settings.appearance.terminal_height =
                        self.terminal_height((start - dy) / size) / size;
                }
                Task::none()
            }
            Message::ResizeTerminalDone => {
                self.terminal_drag_start = None;
                self.save_settings();
                Task::none()
            }
            Message::ResizeTerminalReset => {
                self.terminal_drag_start = None;
                self.settings.appearance.terminal_height =
                    gf_config::AppearanceSettings::default().terminal_height;
                self.save_settings();
                Task::none()
            }
            Message::ResizeHistoryStart => {
                self.history_drag_start = Some(self.settings.appearance.history_share);
                Task::none()
            }
            Message::ResizeHistory(dy) => {
                let start = *self
                    .history_drag_start
                    .get_or_insert(self.settings.appearance.history_share);
                self.settings.appearance.history_share = resized_share(start, dy);
                Task::none()
            }
            Message::ResizeHistoryDone => {
                self.history_drag_start = None;
                self.save_settings();
                Task::none()
            }
            Message::ResizeHistoryReset => {
                self.settings.appearance.history_share = gf_config::DEFAULT_HISTORY_SHARE;
                self.save_settings();
                Task::none()
            }
            Message::GitFinished {
                repo,
                args,
                result,
                open_after,
            } => self.on_git_finished(repo, args, result, open_after),
        }
    }

    fn on_diff_message(&mut self, role: diff_view::Role, m: diff_view::Message) -> Task<Message> {
        // ⌘-press adds to the line selection, ⇧-press extends it (as in
        // the history list).
        let m = match m {
            diff_view::Message::LineClicked(key, p)
                if p.button == iced::mouse::Button::Left && self.modifiers.command() =>
            {
                diff_view::Message::LinePressedAdd((key, p.caret))
            }
            diff_view::Message::LineClicked(key, p)
                if p.button == iced::mouse::Button::Left && self.modifiers.shift() =>
            {
                diff_view::Message::LinePressedRange((key, p.caret))
            }
            other => other,
        };
        match m {
            diff_view::Message::SelectFile(_)
            | diff_view::Message::FileMenu(_)
            | diff_view::Message::ToggleFolder(_)
            | diff_view::Message::SetTree(_) => {
                self.focus_pane(Pane::Files);
            }
            diff_view::Message::LineClicked(..)
            | diff_view::Message::LinePressedAdd(_)
            | diff_view::Message::LinePressedRange(_) => self.focus_pane(Pane::Diff),
            _ => {}
        }
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let wrap = match role {
            diff_view::Role::Local => Message::LocalDiff,
            diff_view::Role::Commit => Message::CommitDiff,
        };
        let Update { task, output } = tab.diff_mut(role).update(m);
        let task = task.map(wrap);
        match output {
            Some(o) => Task::batch([task, self.on_diff(role, o)]),
            None => task,
        }
    }

    fn open_repository(&mut self, path: PathBuf, view: OpenView) -> Task<Message> {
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
        if let Some(i) = self.tabs.iter().position(|t| t.repo.cwd() == repo.cwd()) {
            self.tabs[i].worktrees.select_here();
            return self.select_tab(i);
        }
        let cwd = repo.cwd().to_path_buf();
        let handle = repo.handle();
        let watcher = gf_watch::RepoWatcher::start(
            repo.id(),
            handle.workdir.clone(),
            handle.git_dir.clone(),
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
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.history.close_file_search();
        }
        self.dismiss_repo_overlays();
        let git_dir = repo.handle().git_dir.clone();
        let mut tab = RepoTab::new(repo, watcher);
        if let Some(stage_files) = self.stage_files.get(&git_dir) {
            stage_files.restore(&mut tab);
        }
        // Histories saved before the copies were kept: protect them now.
        let pin = undoing::pin_undo_copies(&tab);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.note_active();
        self.settings.remember_repo(&cwd);
        self.save_settings();
        self.flash(
            NoteKind::Info,
            format!("opened {}", widgets::format::tilde(&cwd)),
        );
        self.focus_pane(Pane::History);
        let id = self.tabs[self.active].repo.id();
        Task::batch([pin, self.check_identity(id)])
    }

    /// A pending repository open can switch tabs even while a modal is visible.
    fn dismiss_repo_overlays(&mut self) {
        self.menu = None;
        self.code_dialog = None;
        let _ = self.handle(Message::Dialog(dialog::Message::Cancel));
    }

    fn select_tab(&mut self, i: usize) -> Task<Message> {
        if i < self.tabs.len() && i != self.active {
            self.tabs[self.active].history.close_file_search();
            self.dismiss_repo_overlays();
            self.active = i;
            self.note_active();
            self.save_settings();
            // The worktrees view shows the new tab's trees: read them now.
            let id = self.tabs[i].repo.id();
            let poll = self.request_worktrees(id);
            let scroll = self
                .active_tab()
                .filter(|tab| tab.code_view == diff_view::Role::Local)
                .and_then(|tab| tab.conflict.as_ref())
                .map_or_else(Task::none, |conflict| {
                    conflict.restore_scroll().map(Message::Conflict)
                });
            return Task::batch([
                self.reveal_active_tab(),
                poll,
                scroll,
                self.tabs[i].terminal.focus(),
            ]);
        }
        self.reveal_active_tab()
    }

    /// Which list the refs panel shows (the same in every tab).
    pub(super) fn refs_mode(&self) -> worktrees::RefsMode {
        if self.settings.appearance.worktrees_view {
            worktrees::RefsMode::Worktrees
        } else {
            worktrees::RefsMode::Refs
        }
    }

    /// Remembers the active tab as the most recently used.
    fn note_active(&mut self) {
        if let Some(id) = self.active_tab().map(|t| t.repo.id()) {
            self.mru.touch(id);
        }
    }

    fn mru_order(&self) -> Vec<usize> {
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
    fn cycle_tab(&mut self, back: bool) -> Task<Message> {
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

    fn finish_switch(&mut self) -> Task<Message> {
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
    fn toggle_tab_list(&mut self) -> Task<Message> {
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

    fn on_tab_list(&mut self, m: tab_list::Message) -> Task<Message> {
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
    fn open_picker(&mut self) -> Task<Message> {
        self.menu = None;
        self.tab_list = None;
        let entries = self
            .settings
            .repos
            .recent
            .iter()
            .map(|path| {
                let tab = self.tabs.iter().position(|t| t.repo.cwd() == path);
                repo_picker::Entry::read(path.clone(), tab)
            })
            .collect();
        self.picker = Some(repo_picker::State::new(entries));
        operation::focus(repo_picker::FILTER_ID)
    }

    fn on_picker_output(&mut self, out: repo_picker::Output) -> Task<Message> {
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

    /// Removes `path` from the recent list (and from the open window); the
    /// folder is untouched, so no confirmation.
    fn forget_recent(&mut self, path: &Path) -> Task<Message> {
        self.settings.repos.recent.retain(|p| p != path);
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
    fn move_tab(&mut self, from: usize, to: usize) -> Task<Message> {
        if !self.shift_tab(from, to) {
            return Task::none();
        }
        self.save_settings();
        self.reveal_active_tab()
    }

    fn close_tab(&mut self, i: usize) -> Task<Message> {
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
        self.flash(
            NoteKind::Info,
            format!("closed {} — reopen from Recent or ⌘O", closed.name()),
        );
        self.save_settings();
        self.restore_focus()
    }

    /// Opens an action menu where the mouse was last pressed. The prompt
    /// gives up focus so the menu's letter keys are not typed into it.
    pub(super) fn open_menu(&mut self, menu: context_menu::Menu<Message>) -> Task<Message> {
        self.menu = Some(if self.menu_by_key {
            context_menu::State::centered(menu)
        } else {
            context_menu::State::open(self.pointer.last_press(), menu)
        });
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    fn close_menu(&mut self) -> Task<Message> {
        self.menu = None;
        // Esc on the shell's menu goes back to typing in the shell.
        if std::mem::take(&mut self.menu_from_terminal)
            && let Some(tab) = self.active_tab().filter(|tab| tab.terminal.visible)
        {
            return tab.terminal.focus();
        }
        self.restore_focus()
    }

    fn on_menu_outcome(&mut self, outcome: context_menu::Outcome<Message>) -> Task<Message> {
        match outcome {
            context_menu::Outcome::None => Task::none(),
            context_menu::Outcome::Close => self.close_menu(),
            context_menu::Outcome::Run(m) => {
                self.menu = None;
                self.menu_from_terminal = false;
                let action = self.update(m);
                Task::batch([self.restore_focus(), action])
            }
        }
    }

    fn on_shortcut(&mut self, k: Shortcut) -> Task<Message> {
        if self.menu.is_some() {
            return match k {
                Shortcut::Escape => self.close_menu(),
                // Everything else waits until the menu is closed.
                _ => Task::none(),
            };
        }
        // While a dialog is open only its keys apply.
        if self.dialog.is_some() {
            return match k {
                // Esc closes a dropped-down list before the dialog.
                Shortcut::Escape if self.dialog.as_ref().is_some_and(Dialog::suggestions_open) => {
                    self.update(Message::Dialog(dialog::Message::CloseSuggestions))
                }
                Shortcut::Escape => self.update(Message::Dialog(dialog::Message::Cancel)),
                Shortcut::Enter => match self.dialog.as_mut().and_then(Dialog::enter) {
                    Some(outcome) => self.on_dialog_outcome(outcome),
                    None => Task::none(),
                },
                // A field's suggestions: ↑/↓ highlight, ⇥ fills it in.
                Shortcut::HistoryPrev | Shortcut::HistoryNext | Shortcut::Complete
                    if self.dialog.as_ref().is_some_and(Dialog::has_suggestions) =>
                {
                    let m = match k {
                        Shortcut::HistoryPrev => dialog::Message::SuggestMove(-1),
                        Shortcut::HistoryNext => dialog::Message::SuggestMove(1),
                        _ => dialog::Message::Complete,
                    };
                    self.update(Message::Dialog(m))
                }
                _ => Task::none(),
            };
        }
        if self.settings_open {
            return match k {
                Shortcut::Settings | Shortcut::Escape => self.toggle_settings(),
                Shortcut::Quit => iced::exit(),
                Shortcut::SelectTab(i) => match settings_view::Section::nth(i) {
                    Some(section) => self.show_settings_section(section),
                    None => Task::none(),
                },
                _ => Task::none(),
            };
        }
        match k {
            Shortcut::Open => self.open_picker(),
            Shortcut::Settings => self.toggle_settings(),
            Shortcut::Forget => Task::none(),
            Shortcut::CycleTab { back } => self.cycle_tab(back),
            Shortcut::TabList => self.toggle_tab_list(),
            Shortcut::Undo => self.undo_steps(false, 1),
            Shortcut::Redo => self.undo_steps(true, 1),
            Shortcut::PrevTab | Shortcut::NextTab => {
                let n = self.tabs.len();
                if n < 2 {
                    return Task::none();
                }
                let by = if k == Shortcut::PrevTab { n - 1 } else { 1 };
                self.select_tab((self.active + by) % n)
            }
            Shortcut::MoveTab { right } => {
                let to = if right {
                    self.active + 1
                } else {
                    self.active.wrapping_sub(1)
                };
                self.move_tab(self.active, to)
            }
            Shortcut::CloseTab => self.close_tab(self.active),
            Shortcut::Refresh => self.refresh_active(),
            Shortcut::SelectTab(i) => self.select_tab(i),
            Shortcut::FocusPrompt => self.focus_prompt(),
            Shortcut::ToggleRefs => {
                self.settings.appearance.show_refs = !self.settings.appearance.show_refs;
                self.save_settings();
                let id = self.active_tab().map(|t| t.repo.id());
                id.map_or_else(Task::none, |id| self.request_worktrees(id))
            }
            Shortcut::RefsMode => {
                let mode = if self.settings.appearance.show_refs {
                    self.refs_mode().toggled()
                } else {
                    // ⌘⇧B on a hidden panel shows the worktrees.
                    worktrees::RefsMode::Worktrees
                };
                self.update(Message::RefsMode(mode))
            }
            Shortcut::ToggleHistory => {
                self.settings.appearance.show_history = !self.settings.appearance.show_history;
                self.save_settings();
                self.active_tab()
                    .filter(|tab| {
                        self.settings.appearance.show_history
                            && tab.code_view == diff_view::Role::Commit
                    })
                    .map_or_else(Task::none, |tab| {
                        tab.history.restore_scroll().map(Message::History)
                    })
            }
            // ⌘E opens/closes the working tree (swaps the main area mode).
            Shortcut::ToggleLocal => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.code_view = match tab.code_view {
                        diff_view::Role::Commit => diff_view::Role::Local,
                        diff_view::Role::Local => diff_view::Role::Commit,
                    };
                }
                Task::none()
            }
            Shortcut::ToggleTerminal | Shortcut::NewTerminal | Shortcut::CycleTerminal { .. }
                if !self.terminal_accepts_input() =>
            {
                Task::none()
            }
            Shortcut::NewTerminal => self.update(Message::Terminals(terminal::Message::New)),
            Shortcut::CycleTerminal { back } => match self.active_tab_mut() {
                Some(tab) if tab.terminal.visible => tab.terminal.cycle(back),
                _ => Task::none(),
            },
            Shortcut::ToggleTerminal => {
                if self.active_tab().is_some_and(|tab| tab.terminal.visible) {
                    self.focus_prompt()
                } else {
                    self.open_terminal()
                }
            }
            Shortcut::ToggleLog => {
                if let Some(tab) = self.active_tab_mut().filter(|tab| tab.terminal.visible) {
                    tab.terminal.visible = false;
                    self.settings.appearance.show_command_log = true;
                    self.save_settings();
                    return self.focus_prompt();
                }
                self.settings.appearance.show_command_log =
                    !self.settings.appearance.show_command_log;
                self.save_settings();
                if self.settings.appearance.show_command_log {
                    self.log.restore_scroll().map(Message::Log)
                } else {
                    Task::none()
                }
            }
            Shortcut::HistoryPrev => self.update(Message::Prompt(prompt::Message::HistoryPrev)),
            Shortcut::HistoryNext => self.update(Message::Prompt(prompt::Message::HistoryNext)),
            Shortcut::Complete => self.update(Message::Prompt(prompt::Message::Complete)),
            Shortcut::Commit => self.update(Message::Commit(commit_box::Message::Submit {
                amend: false,
            })),
            Shortcut::Escape if self.rebase_editor().is_some() => {
                self.on_rebase_editor(crate::features::rebase_editor::Message::Cancel)
            }
            Shortcut::Escape => {
                if let Some((_, token)) = &self.sync {
                    token.cancel();
                    self.flash(NoteKind::Info, "cancelling…");
                    return Task::none();
                }
                if self.cancel_clone() {
                    return Task::none();
                }
                // A file's history picked in Find: Esc goes back, like `×`.
                let in_file_history =
                    matches!(self.focus, Pane::History | Pane::Files | Pane::Diff)
                        && self
                            .active_tab()
                            .is_some_and(|t| t.history.searched_file().is_some());
                if in_file_history {
                    return self.update(Message::History(history::Message::RestoreFileHistory));
                }
                let marked_files = self.focus == Pane::Changes
                    && self.active_tab().is_some_and(|t| t.changes.has_marks());
                if marked_files {
                    return self.update(Message::Changes(changes::Message::ClearMarks));
                }
                Task::none()
            }
            // The file viewer and blame take ⌘F themselves (see `focus`); in the
            // main window it searches the history's files.
            Shortcut::FindInFile => self.find_file_shortcut(),
            Shortcut::Enter | Shortcut::FindMatch { .. } => Task::none(),
            Shortcut::CodeView(role) => self.update(Message::CodeView(role)),
            Shortcut::Copy => self.copy_diff_selection(),
            Shortcut::SelectAll => {
                // The diff or the working tree files being worked in: ⌘A
                // elsewhere selects nothing.
                match (self.focus, self.active_tab().map(|t| t.code_view)) {
                    (Pane::Diff, Some(role)) => {
                        self.on_diff_message(role, diff_view::Message::SelectAll)
                    }
                    (Pane::Changes, Some(_)) => {
                        self.update(Message::Changes(changes::Message::MarkAll))
                    }
                    _ => Task::none(),
                }
            }
            Shortcut::Quit => iced::exit(),
        }
    }

    // --------------------------------------------------------------- view

    fn terminal_height(&self, units: f32) -> f32 {
        // Keep the header and a few shell lines visible, and leave room above for git.
        let size = self.tokens.font_size;
        (units * size).max(6.0 * size).min(self.window_height * 0.7)
    }

    fn terminal_accepts_input(&self) -> bool {
        self.dialog.is_none()
            && self.menu.is_none()
            && !self.settings_open
            && self.code_dialog.is_none()
            && self.picker.is_none()
            && self.rebase_editor().is_none()
            && self.switcher.is_none()
            && self.tab_list.is_none()
            && self.undo_list.is_none()
            // The conflict resolver covers the window: its keys are its own.
            && !self
                .active_tab()
                .is_some_and(|t| t.code_view == diff_view::Role::Local && t.conflict.is_some())
    }

    fn open_terminal(&mut self) -> Task<Message> {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return Task::none();
        };
        self.typing = false;
        self.terminal_focused = true;
        tab.terminal.open(&terminal::Launch {
            directory: tab.repo.cwd(),
            tokens: &self.tokens,
            scrollback: self.settings.terminal.scrollback_lines(),
            option_as_meta: self.settings.terminal.option_as_meta,
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        let t = &self.tokens;
        let tab = self.active_tab();
        let cx = Cx {
            tokens: t,
            snapshot: tab.and_then(|tab| tab.snapshot.as_deref()),
            all_branches: tab.is_some_and(|t| t.all_branches),
            file_tree: false,
            staging: tab.is_some_and(|tab| tab.stage_update.is_some()),
        };
        let spinner = widgets::spinner_frame(self.tick);
        let checkout = tab.and_then(|tab| self.checkouts.get(&tab.repo.handle().git_dir));
        let checkout_indicator = checkout.map(|c| (c.target.as_str(), spinner));

        let body: Element<'_, Message> = match tab {
            None => welcome::view(
                t,
                &self.settings.repos.recent,
                self.drop_hover,
                self.git_missing,
            )
            .map(Message::Welcome),
            Some(tab) => {
                let appearance = &self.settings.appearance;
                let active = self.framed_pane();
                let left: Element<'_, Message> = if appearance.show_refs {
                    let mode = self.refs_mode();
                    let list = match mode {
                        worktrees::RefsMode::Refs => tab
                            .sidebar
                            .view_with_checkout(cx, checkout_indicator)
                            .map(Message::Sidebar),
                        worktrees::RefsMode::Worktrees => {
                            tab.worktrees.view(cx).map(Message::Worktrees)
                        }
                    };
                    container(
                        column![
                            refs_mode_tabs(t, tab, mode),
                            focus::pane_frame(t, Pane::Sidebar, active, list)
                        ]
                        .spacing(2),
                    )
                    .width(Length::Fixed(t.cols(1) * appearance.refs_cols))
                    .into()
                } else {
                    // One strip per tab, so either opens straight away.
                    let mode = self.refs_mode();
                    // ⌘B reopens the current tab, ⌘⇧B the worktrees.
                    let strip = |m: worktrees::RefsMode, label, hint: &str| {
                        let key = match m {
                            _ if mode == m => " ⌘B",
                            worktrees::RefsMode::Worktrees => " ⌘⇧B",
                            worktrees::RefsMode::Refs => "",
                        };
                        widgets::StripTab {
                            label,
                            hint: format!("{hint}{key}"),
                            on_press: Message::RefsMode(m),
                            current: mode == m,
                        }
                    };
                    widgets::collapsed_strips(
                        t,
                        "»",
                        vec![
                            strip(worktrees::RefsMode::Refs, "REFS", "show refs"),
                            strip(
                                worktrees::RefsMode::Worktrees,
                                "WORKTREES",
                                "show worktrees",
                            ),
                        ],
                    )
                };
                use crate::features::op_banner;
                let op = cx.snapshot.and_then(|s| {
                    op_banner::view(t, &s.state, s.conflict_count(), tab.bisect.as_ref())
                });
                // Changes gf stashed when the user left this branch.
                let left_here = cx
                    .snapshot
                    .filter(|s| s.state.is_clean())
                    .and_then(|s| s.left_here())
                    .filter(|e| !tab.left_dismissed.contains(&e.id))
                    .map(|e| op_banner::left_changes(t, e));
                let mut main = column![].spacing(4);
                for banner in op.into_iter().chain(left_here) {
                    main = main.push(banner.map(Message::Banner));
                }
                let main: Element<'_, Message> =
                    main.push(main_area(t, tab, cx, active, appearance)).into();
                if appearance.show_refs {
                    // The divider takes the place of the gap.
                    let divider =
                        widgets::splitter::Splitter::new(Message::ResizeRefs, t.border, t.accent())
                            .on_press(Message::ResizeRefsStart)
                            .on_release(Message::ResizeRefsDone)
                            .on_reset(Message::ResizeRefsReset);
                    row![left, divider, main].height(Length::Fill).into()
                } else {
                    row![left, main].spacing(4).height(Length::Fill).into()
                }
            }
        };

        let mut layout = column![
            tabs::view(t, &self.tabs, self.active, self.tab_list.is_some(),).map(Message::Tabs)
        ]
        .height(Length::Fill);
        if let Some(tab) = tab {
            layout = layout.push(
                toolbar::view(t, tab, self.sync.as_ref().map(|(s, _)| s), spinner)
                    .map(Message::Toolbar),
            );
        }
        layout = layout.push(
            container(body)
                .padding(Padding::from([4, 4]))
                .height(Length::Fill),
        );
        if let Some(tab) = tab.filter(|tab| tab.terminal.visible) {
            let interactive = self.terminal_accepts_input();
            let shell: Element<'_, Message> = if let Some(view) = tab.terminal.view(interactive, t)
            {
                let shell =
                    iced::widget::keyed_column([(tab.terminal.id(), view.map(Message::Terminal))]);
                let menu = Message::Terminals(terminal::Message::Menu);
                iced::widget::mouse_area(shell).on_right_press(menu).into()
            } else {
                // No shell: the last one could not start.
                let status = tab.terminal.status.as_deref().unwrap_or("No shell");
                row![
                    widgets::dim(t, status),
                    widgets::text_button(
                        t,
                        "Retry",
                        None,
                        Some(Message::Terminals(terminal::Message::New))
                    )
                ]
                .spacing(8)
                .into()
            };
            let body = match tab.terminal.list(t) {
                Some(list) => row![shell, list.map(Message::Terminals)].spacing(terminal::LIST_GAP),
                None => row![shell],
            };
            let back = row![
                tab.terminal.actions(t).map(Message::Terminals),
                widgets::text_button(
                    t,
                    "Command Log",
                    Some(crate::platform::keys::TERMINAL),
                    Some(Message::Key(Shortcut::ToggleTerminal)),
                )
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center);
            let divider =
                widgets::splitter::Splitter::new(Message::ResizeTerminal, t.border, t.accent())
                    .horizontal()
                    .on_press(Message::ResizeTerminalStart)
                    .on_release(Message::ResizeTerminalDone)
                    .on_reset(Message::ResizeTerminalReset);
            let panel = focus::focus_border(
                t,
                self.terminal_has_focus(),
                widgets::panel_with_action(t, tab.terminal.title(), back, body),
            );
            layout = layout.push(divider).push(
                // Always sent: while the shell has the keys, the window's
                // own press (outside, sent first) gives them back, and this
                // one must take them again.
                container(widgets::press::on_press_first(
                    panel,
                    Some(Message::TerminalFocus(true)),
                ))
                .height(self.terminal_height(self.settings.appearance.terminal_height))
                .padding(Padding::from([0, 4])),
            );
        } else {
            if self.settings.appearance.show_command_log {
                layout = layout.push(
                    container(self.log.view(cx).map(Message::Log))
                        .padding(Padding::from([0, 4]))
                        .height(Length::Fixed(t.font_size * 11.0)),
                );
            } else {
                layout = layout.push(
                    container(row![
                        container(
                            self.log
                                .collapsed_view(t, Message::Key(Shortcut::ToggleLog))
                        )
                        .width(Length::Fill),
                        widgets::text_button(
                            t,
                            "Terminal",
                            Some(crate::platform::keys::TERMINAL),
                            tab.map(|_| Message::Key(Shortcut::ToggleTerminal))
                        )
                    ])
                    .padding(Padding::from([0, 4])),
                );
            }
            layout = layout.push(
                container(self.prompt.view(cx).map(Message::Prompt))
                    .padding(Padding::from([2, 10])),
            );
        }
        layout = layout.push(status_line::view(
            t,
            tab,
            // A clone has its own line (its git counts as running too).
            (self.shows_busy(checkout.is_some()) && (self.cloning.is_none() || checkout.is_some()))
                .then_some((
                    spinner,
                    checkout.map(|c| {
                        let target = &c.target;
                        target
                            .strip_prefix("refs/heads/")
                            .or_else(|| target.strip_prefix("refs/remotes/"))
                            .unwrap_or(target)
                    }),
                )),
            self.cloning.as_ref().map(|c| status_line::Running {
                text: format!("{spinner} {}", c.status()),
                on_cancel: Message::CancelClone,
            }),
            self.flash.as_ref(),
            tab.map(|tab| status_line::UndoBar {
                undo: tab.undo.next(false).map(|s| s.label.clone()),
                redo: tab.undo.next(true).map(|s| s.label.clone()),
                on_undo: Message::Undo,
                on_redo: Message::Redo,
                on_list: Message::UndoList(crate::features::undo_list::Message::Toggle),
            }),
        ));

        // Pressed first, so a press in the shell panel (inside) wins.
        let base = container(widgets::press::on_press_first(
            layout,
            self.terminal_focused
                .then_some(Message::TerminalFocus(false)),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(style::app(t));

        // A confirmation sits above the window (picker, rebase editor) that
        // asked for it.
        let modal: Option<Element<'_, Message>> =
            match (&self.dialog, &self.picker, self.rebase_editor()) {
                (Some(d), _, _) => Some(d.view(t).map(Message::Dialog)),
                _ if self.code_dialog.is_some() => self
                    .code_dialog
                    .as_ref()
                    .map(|code| code.view(cx).map(Message::CodeDialog)),
                // Settings has its own layer below; nothing else opens over it.
                _ if self.settings_open => None,
                (None, Some(p), _) => Some(p.view(cx).map(Message::Picker)),
                _ if self.switcher.is_some() => Some(
                    tab_switcher::view(
                        t,
                        &self.tabs,
                        &self.mru_order(),
                        self.switcher.unwrap_or(0),
                    )
                    .map(Message::Switcher),
                ),
                (None, None, Some(e)) => Some(e.view(t).map(Message::RebaseEditor)),
                (None, None, None) => tab
                    .filter(|tab| tab.code_view == diff_view::Role::Local)
                    .and_then(|tab| {
                        let conflict = tab.conflict.as_ref()?;
                        let editor = conflict.view(
                            t,
                            &tab.conflict_files,
                            &tab.conflict_drafts,
                            &tab.conflict_completed,
                            cx.snapshot,
                            Self::finish_label(tab),
                        );
                        Some(
                            container(editor.map(Message::Conflict))
                                .padding([8, 10])
                                .into(),
                        )
                    }),
            };
        // Clicking the shade around the open window closes it.
        let close_on_shade =
            self.dialog.is_none() && self.code_dialog.is_none() && self.picker.is_some();
        // The layer structure never changes: switching the root between
        // `base` and `stack![base, …]` would rebuild the widget tree and
        // reset every scroll position (lists jumped to the top whenever a
        // menu or dialog opened). Empty layers are plain spaces.
        let empty = || -> Element<'_, Message> { iced::widget::space().into() };
        fn shaded(content: Element<'_, Message>, close_on_shade: bool) -> Element<'_, Message> {
            let shade = Color {
                a: 0.55,
                ..Color::BLACK
            };
            let backdrop = container(iced::widget::space())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(shade)),
                    ..container::Style::default()
                });
            let backdrop = if close_on_shade {
                iced::widget::mouse_area(backdrop)
                    .on_press(Message::Picker(repo_picker::Message::Close))
                    .into()
            } else {
                Element::from(backdrop)
            };
            opaque(stack![backdrop, center(opaque(content))])
        }
        // Settings stays in view under a dialog it opened (log in, remove a
        // login), so the dialog keeps its context.
        let settings_layer: Element<'_, Message> = if self.settings_open {
            shaded(self.settings_view(t).map(Message::Settings), false)
        } else {
            empty()
        };
        let modal_layer: Element<'_, Message> = match modal {
            None => empty(),
            Some(modal) => shaded(modal, close_on_shade),
        };
        let undo_list = self
            .undo_list
            .as_ref()
            .zip(self.active_tab().map(|t| &t.undo));
        let menu_layer: Element<'_, Message> = match (&self.menu, &self.tab_list, undo_list) {
            (Some(menu), _, _) => opaque(menu.view(t).map(Message::Menu)),
            (None, Some(list), _) => {
                opaque(list.view(t, &self.tabs, self.active).map(Message::TabList))
            }
            (None, None, Some((list, history))) => {
                opaque(list.view(t, history).map(Message::UndoList))
            }
            (None, None, None) => empty(),
        };
        let screen: Element<'_, Message> =
            stack![base, settings_layer, modal_layer, menu_layer].into();
        self.pointer.track(screen)
    }

    // ------------------------------------------------------- subscriptions

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run_with(BusSubscription(self.bus.clone()), |bus| {
                tokio_stream::wrappers::BroadcastStream::new(bus.0.subscribe())
                    .filter_map(|e| async move { e.ok() })
                    .map(Message::Core)
            }),
            event::listen_with(global_event),
            iced::system::theme_changes().map(Message::SystemTheme),
        ];
        if self.drag.is_some() {
            subs.push(event::listen_with(drag::drag_event));
        }
        // The open window shakes when it refuses a path: redraw each frame.
        if self
            .picker
            .as_ref()
            .is_some_and(repo_picker::State::shaking)
        {
            subs.push(window::frames().map(|_| Message::Frame));
        }
        // Other trees are not watched: read them again while shown.
        if self.settings.appearance.show_refs
            && self.window_focused
            && self.refs_mode() == worktrees::RefsMode::Worktrees
            && !self.tabs.is_empty()
        {
            let every = Duration::from_secs(self.settings.worktrees.poll_secs.max(1));
            subs.push(iced::time::every(every).map(|_| Message::WorktreePoll));
        }
        // A clone shows its own progress (not `working`), but turns too.
        if self.busy() || self.cloning.is_some() {
            subs.push(iced::time::every(Duration::from_millis(100)).map(|_| Message::Tick));
        } else if !self.tabs.is_empty() {
            // Keeps relative times (e.g. `⟳ fetch (5m)`) current while idle.
            subs.push(iced::time::every(Duration::from_secs(30)).map(|_| Message::Tick));
        }
        subs.extend(
            self.tabs
                .iter()
                .flat_map(|tab| tab.terminal.subscriptions())
                .map(|s| s.map(Message::Terminal)),
        );
        let now = Instant::now();
        if self.tabs.iter().any(|tab| tab.terminal.settling(now)) {
            subs.push(iced::time::every(Duration::from_millis(400)).map(|_| Message::TerminalJobs));
        }
        if self
            .active_tab()
            .is_some_and(|tab| tab.terminal.needs_paint())
        {
            subs.push(iced::time::every(Duration::from_millis(16)).map(|_| Message::PaintTerminal));
        }
        Subscription::batch(subs)
    }
}

/// The main area, in one of two modes chosen by the tabs on top (⌘E):
///
/// ```text
/// [◆ HISTORY] [● WORKING TREE · 3]      [◆ HISTORY] [● WORKING TREE · 3]
/// ┌ HISTORY ─────────────────┐           ┌ WORKING TREE ─────┬ COMMIT ┐
/// ├ CHANGES (commit) ────────┤           ├ CHANGES (local) ──┴────────┤
/// └──────────────────────────┘           └────────────────────────────┘
/// ```
///
/// There is one CHANGES view; its color (blue = a commit, yellow = your
/// local work) and the active tab say which changes are shown. Each mode
/// keeps its own selection and scroll position.
/// Width of the file list column (columns of text), the same in HISTORY
/// (commit files) and WORKING TREE (changed files), so the divider to the
/// diff stays put when switching between them.
/// Narrowest and widest the file list beside the diff can be dragged
/// (character columns).
const MIN_LIST_COLS: f32 = 18.0;
const MAX_LIST_COLS: f32 = 120.0;
/// Narrowest and widest the refs panel can be dragged (character columns).
const MIN_REFS_COLS: f32 = 26.0;
const MAX_REFS_COLS: f32 = 80.0;

/// How long the app is busy before the status line says `working`.
const BUSY_SHOWN_AFTER: Duration = Duration::from_millis(400);

/// The width after dragging a divider `dx` pixels from a drag that started
/// at `start` columns, kept within `min..=max` columns.
fn resized_cols(start: f32, dx: f32, col_px: f32, min: f32, max: f32) -> f32 {
    (start + dx / col_px).clamp(min, max)
}

/// Least and most of the HISTORY mode's height the commit list can be
/// dragged to, so neither it nor the commit's changes disappear.
const MIN_HISTORY_SHARE: f32 = 0.1;
const MAX_HISTORY_SHARE: f32 = 0.9;

/// HISTORY's share after dragging its divider by `d` (a share of the
/// height) from a drag that started at `start`.
fn resized_share(start: f32, d: f32) -> f32 {
    (start + d).clamp(MIN_HISTORY_SHARE, MAX_HISTORY_SHARE)
}

/// `FillPortion`s for the commit list and the changes under it.
fn history_portions(share: f32) -> (u16, u16) {
    let top = (share.clamp(MIN_HISTORY_SHARE, MAX_HISTORY_SHARE) * 1000.0).round() as u16;
    (top, 1000 - top)
}

/// The file list beside the diff, the divider to resize it and the diff:
/// one width for HISTORY and WORKING TREE.
fn list_split<'a>(
    t: &'a Tokens,
    list_cols: f32,
    list: Element<'a, Message>,
    diff: Element<'a, Message>,
) -> Element<'a, Message> {
    let divider = widgets::splitter::Splitter::new(Message::ResizeList, t.border, t.accent())
        .on_press(Message::ResizeListStart)
        .on_release(Message::ResizeListDone)
        .on_reset(Message::ResizeListReset);
    row![
        container(list).width(Length::Fixed(t.cols(1) * list_cols)),
        divider,
        container(diff).width(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

/// `[≡ REFS] [⌂ WORKTREES 3]` above the refs panel (⌘⇧B switches).
fn refs_mode_tabs<'a>(
    t: &'a Tokens,
    tab: &'a RepoTab,
    current: worktrees::RefsMode,
) -> Element<'a, Message> {
    use worktrees::RefsMode;
    let trees = tab.worktrees.cards().len();
    let mode_tab = |mode: RefsMode, label: String, hint: &str| {
        // Above: below would cover the panel's own header buttons.
        widgets::tip_top(
            t,
            iced::widget::button(
                widgets::mono(t, label).wrapping(iced::widget::text::Wrapping::None),
            )
            .padding(Padding::from([2, 8]))
            .style(style::code_tab(t, t.accent(), current == mode))
            .on_press(Message::RefsMode(mode)),
            hint.into(),
        )
    };
    row![
        mode_tab(
            RefsMode::Refs,
            "≡ REFS".into(),
            "branches, tags, stashes ⌘⇧B"
        ),
        mode_tab(
            RefsMode::Worktrees,
            if trees > 1 {
                format!("⌂ WORKTREES {trees}")
            } else {
                "⌂ WORKTREES".into()
            },
            "every working tree at a glance ⌘⇧B",
        ),
    ]
    .spacing(2)
    .into()
}

fn main_area<'a>(
    t: &'a Tokens,
    tab: &'a RepoTab,
    cx: Cx<'a>,
    active: Option<Pane>,
    appearance: &gf_config::AppearanceSettings,
) -> Element<'a, Message> {
    let list_cols = appearance.list_cols;
    let frame = move |pane: Pane, content: Element<'a, Message>| {
        focus::pane_frame(t, pane, active, content)
    };
    use diff_view::Role;
    let changed = cx.snapshot.map_or(0, |s| s.change_files.changed_count());
    let mode_tab = |role: Role, label: String, hint: &str| {
        widgets::tip(
            t,
            iced::widget::button(
                widgets::mono(t, label).wrapping(iced::widget::text::Wrapping::None),
            )
            .padding(Padding::from([2, 10]))
            .style(style::code_tab(t, role.accent(t), tab.code_view == role))
            .on_press(Message::CodeView(role)),
            hint.into(),
        )
    };
    let working_label = if changed == 0 {
        "● WORKING TREE · clean".to_owned()
    } else {
        format!("● WORKING TREE · {changed} changed")
    };
    let open_close = match tab.code_view {
        Role::Commit => "open the working tree ⌘E",
        Role::Local => "back to history ⌘E",
    };
    let tabs = row![
        mode_tab(
            Role::Commit,
            "◆ HISTORY".into(),
            "history and what each commit changed ⌘["
        ),
        mode_tab(
            Role::Local,
            working_label,
            "your uncommitted work: stage, commit ⌘]"
        ),
        widgets::dim(t, format!("  {open_close}")),
    ]
    .spacing(2)
    .align_y(iced::Alignment::Center);

    match tab.code_view {
        Role::Commit => {
            let file_tree = appearance.history_file_dirs;
            // Built where the split is laid out (see below), so `Fn`.
            let changes = move || -> Element<'a, Message> {
                match &tab.blame {
                    Some(b) => frame(Pane::Diff, b.view(t).map(Message::Blame)),
                    None => list_split(
                        t,
                        list_cols,
                        frame(
                            Pane::Files,
                            tab.commit_diff
                                .files_view(Cx { file_tree, ..cx })
                                .map(Message::CommitDiff),
                        ),
                        frame(
                            Pane::Diff,
                            tab.commit_diff.view(cx).map(Message::CommitDiff),
                        ),
                    ),
                }
            };
            let split: Element<'a, Message> = if appearance.show_history {
                let (top_part, bottom_part) = history_portions(appearance.history_share);
                // The drag is turned into a share of the height the two
                // split, which only the layout knows.
                iced::widget::responsive(move |size| {
                    let height = size.height.max(1.0);
                    let divider = widgets::splitter::Splitter::new(
                        move |dy| Message::ResizeHistory(dy / height),
                        t.border,
                        t.accent(),
                    )
                    .horizontal()
                    .on_press(Message::ResizeHistoryStart)
                    .on_release(Message::ResizeHistoryDone)
                    .on_reset(Message::ResizeHistoryReset);
                    column![
                        container(frame(
                            Pane::History,
                            tab.history.view(cx).map(Message::History),
                        ))
                        .height(Length::FillPortion(top_part)),
                        divider,
                        container(changes()).height(Length::FillPortion(bottom_part)),
                    ]
                    .height(Length::Fill)
                    .into()
                })
                .into()
            } else {
                column![
                    widgets::collapsed_bar(
                        t,
                        widgets::colored(t, "▾ HISTORY", t.accent()),
                        "show history ⌘⇧H",
                        Message::Key(Shortcut::ToggleHistory),
                    ),
                    container(changes()).height(Length::Fill),
                ]
                .spacing(4)
                .into()
            };
            column![tabs, split].spacing(4).width(Length::Fill).into()
        }
        // WORKING TREE: changed files over the commit box on the left, the
        // selected file's changes on the right.
        Role::Local => {
            let left = column![
                container(frame(
                    Pane::Changes,
                    tab.changes
                        .view(Cx {
                            file_tree: appearance.working_tree_dirs,
                            staging: tab.commit.is_committing(),
                            ..cx
                        })
                        .map(Message::Changes)
                ))
                .height(Length::FillPortion(3)),
                container(tab.commit.view(cx).map(Message::Commit)).height(Length::FillPortion(2)),
            ]
            .spacing(4);
            let diff = frame(Pane::Diff, tab.local_diff.view(cx).map(Message::LocalDiff));
            column![tabs, list_split(t, list_cols, left.into(), diff),]
                .spacing(4)
                .width(Length::Fill)
                .into()
        }
    }
}

/// Identity for the event-bus subscription (there is only one bus).
struct BusSubscription(EventBus);

impl Hash for BusSubscription {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "gf-event-bus".hash(state);
    }
}

/// All global input handling. Uses `listen_with` (not `keyboard::listen`)
/// so ⌘ shortcuts work even while a text field has focus and captured the
/// key — the prompt is focused most of the time.
fn global_event(event: iced::Event, status: event::Status, _id: window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Modifiers(m)),
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            repeat,
            ..
        }) => {
            let input = focus::KeyInput {
                shortcut: shortcut(&key, modifiers, physical_key, status)
                    .filter(|s| !repeat || s.repeats()),
                menu: menu_key(&key, modifiers, physical_key),
                nav: nav_key(&key, modifiers, physical_key),
                chord: crate::keymap::Chord::of_press(&key, modifiers, physical_key),
            };
            (input.shortcut.is_some()
                || input.menu.is_some()
                || input.nav.is_some()
                || input.chord.is_some())
            .then_some(Message::KeyInput(input))
        }
        iced::Event::InputMethod(iced::advanced::input_method::Event::Preedit(text, _)) => {
            Some(Message::History(history::Message::Search(
                history::search::Message::Composing(!text.is_empty()),
            )))
        }
        iced::Event::InputMethod(iced::advanced::input_method::Event::Closed) => {
            Some(Message::History(history::Message::Search(
                history::search::Message::Composing(false),
            )))
        }
        // Native dialogs can swallow the key-up of ⌘; never keep it stuck.
        iced::Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => {
            Some(Message::WindowHeight(size.height))
        }
        iced::Event::Window(window::Event::Focused) => Some(Message::WindowFocus(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(Message::WindowFocus(false)),
        iced::Event::Window(window::Event::FileHovered(_)) => Some(Message::FileHovered),
        iced::Event::Window(window::Event::FilesHoveredLeft) => Some(Message::FileHoverLeft),
        iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
        _ => None,
    }
}

/// Keys an open menu understands: letters (by physical key, so the Korean
/// input method works too), ↑/↓ and Enter, without modifiers.
fn menu_key(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    physical: keyboard::key::Physical,
) -> Option<context_menu::Key> {
    use keyboard::key::{Key, Named};
    if !modifiers.is_empty() {
        return None;
    }
    match key.as_ref() {
        Key::Named(Named::ArrowUp) => Some(context_menu::Key::Up),
        Key::Named(Named::ArrowDown) => Some(context_menu::Key::Down),
        Key::Named(Named::Enter) => Some(context_menu::Key::Enter),
        _ => key
            .to_latin(physical)
            .filter(char::is_ascii_alphabetic)
            .map(context_menu::Key::Char),
    }
}

/// Keys that move around panels: arrows, paging, Enter, Space, ⇥ (with
/// or without Shift) and plain symbols/letters (by physical key).
fn nav_key(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    physical: keyboard::key::Physical,
) -> Option<Nav> {
    use keyboard::key::{Key as K, Named};
    let shift = modifiers.shift();
    if modifiers.command() || modifiers.alt() || modifiers.control() {
        return None;
    }
    let key = match key.as_ref() {
        K::Named(Named::ArrowUp) => Key::Up,
        K::Named(Named::ArrowDown) => Key::Down,
        K::Named(Named::ArrowLeft) => Key::Left,
        K::Named(Named::ArrowRight) => Key::Right,
        K::Named(Named::PageUp) => Key::PageUp,
        K::Named(Named::PageDown) => Key::PageDown,
        K::Named(Named::Home) => Key::Home,
        K::Named(Named::End) => Key::End,
        K::Named(Named::Enter) => Key::Enter,
        K::Named(Named::Space) => Key::Space,
        K::Named(Named::Tab) => Key::Tab,
        _ if shift => return None,
        _ => match key.to_latin(physical)? {
            ' ' => Key::Space,
            c if c.is_ascii_graphic() => Key::Char(c.to_ascii_lowercase()),
            _ => return None,
        },
    };
    Some(Nav { key, shift })
}

impl Shortcut {
    /// Whether holding the keys down runs the shortcut again. Opening a
    /// shell is not: a held ⌘⇧T would start one shell per key repeat.
    fn repeats(&self) -> bool {
        !matches!(self, Shortcut::NewTerminal)
    }
}

fn shortcut(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    physical: keyboard::key::Physical,
    status: event::Status,
) -> Option<Shortcut> {
    use crate::platform::keys::TerminalKey;
    use keyboard::key::{Code, Key, Named, Physical};
    match crate::platform::keys::terminal_key(key, modifiers, physical) {
        Some(TerminalKey::Toggle) => return Some(Shortcut::ToggleTerminal),
        Some(TerminalKey::New) => return Some(Shortcut::NewTerminal),
        Some(TerminalKey::Cycle { back }) => return Some(Shortcut::CycleTerminal { back }),
        None => {}
    }
    // ⌃⇥ (Ctrl+Tab everywhere; on macOS ⌘ is a different key).
    if modifiers.control()
        && !modifiers.logo()
        && let Key::Named(Named::Tab) = key.as_ref()
    {
        return Some(Shortcut::CycleTab {
            back: modifiers.shift(),
        });
    }
    if modifiers.command() {
        // ⌘⌥⇧[ / ⌘⌥⇧]: move the tab (⌥ makes macOS type “ / ’, so by key).
        if modifiers.shift() && modifiers.alt() {
            match physical {
                Physical::Code(Code::BracketLeft) => {
                    return Some(Shortcut::MoveTab { right: false });
                }
                Physical::Code(Code::BracketRight) => {
                    return Some(Shortcut::MoveTab { right: true });
                }
                _ => {}
            }
        }
        match key.as_ref() {
            Key::Named(Named::Enter) => return Some(Shortcut::Commit),
            Key::Named(Named::Backspace) => return Some(Shortcut::Forget),
            _ => {}
        }
        // Layout-independent: ⌘O works with the Korean input method too.
        // ⌘V/X are left to text fields; ⌘C/A/Z too while one has focus
        // (see `focus`).
        let edit = status == event::Status::Captured;
        return Some(match key.to_latin(physical)? {
            // Only when no text widget used them for its own text.
            'c' if !edit => Shortcut::Copy,
            'a' if !edit => Shortcut::SelectAll,
            'g' | 'G' if !modifiers.alt() => Shortcut::FindMatch {
                back: modifiers.shift(),
            },
            'z' | 'Z' if modifiers.shift() => Shortcut::Redo,
            'z' => Shortcut::Undo,
            // ⌘⇧[ / ⌘⇧]: previous / next repository tab (Safari, Terminal).
            '[' | '{' if modifiers.shift() => Shortcut::PrevTab,
            ']' | '}' if modifiers.shift() => Shortcut::NextTab,
            // Left tab / right tab of the main area.
            '[' => Shortcut::CodeView(diff_view::Role::Commit),
            ']' => Shortcut::CodeView(diff_view::Role::Local),
            'q' => Shortcut::Quit,
            d @ '1'..='9' => Shortcut::SelectTab(d as usize - '1' as usize),
            _ => return None,
        });
    }
    if let Key::Named(Named::Escape) = key.as_ref() {
        return Some(Shortcut::Escape);
    }
    // Plain keys only when no widget used them (e.g. Enter in a text field
    // is that field's submit).
    if status == event::Status::Captured || !modifiers.is_empty() {
        return None;
    }
    match key.as_ref() {
        Key::Named(Named::Enter) => Some(Shortcut::Enter),
        Key::Named(Named::ArrowUp) => Some(Shortcut::HistoryPrev),
        Key::Named(Named::ArrowDown) => Some(Shortcut::HistoryNext),
        Key::Named(Named::Tab) => Some(Shortcut::Complete),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_the_history_divider_moves_its_share_within_limits() {
        assert!((resized_share(0.4, 0.1) - 0.5).abs() < 1e-6);
        assert!((resized_share(0.4, -5.0) - MIN_HISTORY_SHARE).abs() < f32::EPSILON);
        assert!((resized_share(0.4, 5.0) - MAX_HISTORY_SHARE).abs() < f32::EPSILON);
        assert_eq!(history_portions(0.4), (400, 600));
        // A hand-edited setting past the limits still leaves both visible.
        assert_eq!(history_portions(0.0), (100, 900));
        assert_eq!(history_portions(2.0), (900, 100));
    }

    #[test]
    fn dragging_the_divider_follows_the_cursor_within_limits() {
        // 8px columns: 80px right of the start is 10 columns wider.
        assert!(
            (resized_cols(34.0, 80.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - 44.0).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(34.0, -1000.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - MIN_LIST_COLS).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(34.0, 5000.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - MAX_LIST_COLS).abs()
                < f32::EPSILON
        );
        // Coming back from past a limit lands where the cursor is.
        assert!(
            (resized_cols(34.0, -16.0, 8.0, MIN_LIST_COLS, MAX_LIST_COLS) - 32.0).abs()
                < f32::EPSILON
        );
        // The refs panel has its own range.
        assert!(
            (resized_cols(36.0, 80.0, 8.0, MIN_REFS_COLS, MAX_REFS_COLS) - 46.0).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(36.0, -1000.0, 8.0, MIN_REFS_COLS, MAX_REFS_COLS) - MIN_REFS_COLS).abs()
                < f32::EPSILON
        );
        assert!(
            (resized_cols(36.0, 5000.0, 8.0, MIN_REFS_COLS, MAX_REFS_COLS) - MAX_REFS_COLS).abs()
                < f32::EPSILON
        );
    }
    use keyboard::key::{Code, Key, Named, Physical};

    fn press(
        key: Key,
        code: Code,
        modifiers: keyboard::Modifiers,
        status: event::Status,
    ) -> Option<Shortcut> {
        // As `on_key_press` does with the default keys.
        let physical = Physical::Code(code);
        shortcut(&key, modifiers, physical, status).or_else(|| {
            let chord = crate::keymap::Chord::of_press(&key, modifiers, physical)?;
            crate::keymap::Keymap::default()
                .action(chord)
                .map(crate::keymap::Action::shortcut)
        })
    }

    #[test]
    fn holding_the_new_shell_keys_opens_one_shell() {
        let held = |key: &str, code, repeat| {
            global_event(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Character(key.into()),
                    modified_key: Key::Character(key.into()),
                    physical_key: Physical::Code(code),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
                    text: None,
                    repeat,
                }),
                event::Status::Ignored,
                window::Id::unique(),
            )
        };
        let new = |m: Option<Message>| {
            matches!(
                m,
                Some(Message::KeyInput(focus::KeyInput {
                    shortcut: Some(Shortcut::NewTerminal),
                    ..
                }))
            )
        };
        assert!(new(held("t", Code::KeyT, false)));
        assert!(new(held("ㅅ", Code::KeyT, false)), "Korean input method");
        assert!(!new(held("t", Code::KeyT, true)), "key repeat");
        // Walking the cards keeps repeating while the arrow is held.
        assert!(matches!(
            global_event(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Named(Named::ArrowDown),
                    modified_key: Key::Named(Named::ArrowDown),
                    physical_key: Physical::Code(Code::ArrowDown),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
                    text: None,
                    repeat: true,
                }),
                event::Status::Ignored,
                window::Id::unique(),
            ),
            Some(Message::KeyInput(focus::KeyInput {
                shortcut: Some(Shortcut::CycleTerminal { back: false }),
                ..
            }))
        ));
    }

    #[test]
    fn command_shift_b_switches_the_refs_mode_and_command_b_hides_refs() {
        let cmd = keyboard::Modifiers::COMMAND;
        for (key, code) in [("B", Code::KeyB), ("ㅠ", Code::KeyB)] {
            assert_eq!(
                press(
                    Key::Character(key.into()),
                    code,
                    cmd | keyboard::Modifiers::SHIFT,
                    event::Status::Ignored
                ),
                Some(Shortcut::RefsMode)
            );
        }
        assert_eq!(
            press(
                Key::Character("b".into()),
                Code::KeyB,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::ToggleRefs)
        );
    }

    #[test]
    fn undo_keys_work_with_any_input_method() {
        let cmd = keyboard::Modifiers::COMMAND;
        // Korean input: the key reports 'ㅋ', the physical key is Z.
        assert_eq!(
            press(
                Key::Character("ㅋ".into()),
                Code::KeyZ,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::Undo)
        );
        assert_eq!(
            press(
                Key::Character("Z".into()),
                Code::KeyZ,
                cmd | keyboard::Modifiers::SHIFT,
                event::Status::Ignored
            ),
            Some(Shortcut::Redo)
        );
    }

    #[test]
    fn history_toggle_uses_shift_command_and_the_physical_key() {
        let cmd = keyboard::Modifiers::COMMAND;
        assert_eq!(
            press(
                Key::Character("ㅗ".into()),
                Code::KeyH,
                cmd,
                event::Status::Captured
            ),
            None
        );
        assert_eq!(
            press(
                Key::Character("ㅗ".into()),
                Code::KeyH,
                cmd | keyboard::Modifiers::SHIFT,
                event::Status::Captured
            ),
            Some(Shortcut::ToggleHistory)
        );
    }

    #[test]
    fn command_f_is_find_with_any_input_method() {
        let cmd = keyboard::Modifiers::COMMAND;
        // Korean input: the key reports 'ㄹ', the physical key is F.
        assert_eq!(
            press(
                Key::Character("ㄹ".into()),
                Code::KeyF,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::FindInFile)
        );
    }

    #[test]
    fn tab_switching_keys() {
        let ctrl = keyboard::Modifiers::CTRL;
        let tab = Key::Named(Named::Tab);
        assert_eq!(
            press(tab.clone(), Code::Tab, ctrl, event::Status::Captured),
            Some(Shortcut::CycleTab { back: false })
        );
        assert_eq!(
            press(
                tab,
                Code::Tab,
                ctrl | keyboard::Modifiers::SHIFT,
                event::Status::Ignored
            ),
            Some(Shortcut::CycleTab { back: true })
        );
        let cmd_shift = keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT;
        assert_eq!(
            press(
                Key::Character("{".into()),
                Code::BracketLeft,
                cmd_shift,
                event::Status::Ignored
            ),
            Some(Shortcut::PrevTab)
        );
        assert_eq!(
            press(
                Key::Character("}".into()),
                Code::BracketRight,
                cmd_shift,
                event::Status::Ignored
            ),
            Some(Shortcut::NextTab)
        );
        // With ⌥ too they move the tab (macOS types “ / ‘ with ⌥⇧[ / ⌥⇧]).
        let cmd_alt_shift = cmd_shift | keyboard::Modifiers::ALT;
        for (key, code, right) in [
            ("{", Code::BracketLeft, false),
            ("”", Code::BracketLeft, false),
            ("}", Code::BracketRight, true),
            ("’", Code::BracketRight, true),
        ] {
            assert_eq!(
                press(
                    Key::Character(key.into()),
                    code,
                    cmd_alt_shift,
                    event::Status::Ignored
                ),
                Some(Shortcut::MoveTab { right })
            );
        }
        // Without ⇧ the brackets still switch the main area's mode.
        assert_eq!(
            press(
                Key::Character("[".into()),
                Code::BracketLeft,
                keyboard::Modifiers::COMMAND,
                event::Status::Ignored
            ),
            Some(Shortcut::CodeView(diff_view::Role::Commit))
        );
    }

    #[test]
    fn settings_shortcut_uses_the_physical_comma_key() {
        assert_eq!(
            press(
                Key::Character(",".into()),
                Code::Comma,
                keyboard::Modifiers::COMMAND,
                event::Status::Captured,
            ),
            Some(Shortcut::Settings)
        );
    }

    #[test]
    fn command_shortcuts_work_even_when_a_field_captured_the_key() {
        let cmd = keyboard::Modifiers::COMMAND;
        let o = Key::Character("o".into());
        assert_eq!(
            press(o.clone(), Code::KeyO, cmd, event::Status::Captured),
            Some(Shortcut::Open)
        );
        assert_eq!(
            press(
                Key::Character("2".into()),
                Code::Digit2,
                cmd,
                event::Status::Captured
            ),
            Some(Shortcut::SelectTab(1))
        );
        // Korean input method: the character is ㅐ but the physical key is O.
        assert_eq!(
            press(
                Key::Character("ㅐ".into()),
                Code::KeyO,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::Open)
        );
        // Clipboard keys stay with the text field.
        assert_eq!(
            press(
                Key::Character("c".into()),
                Code::KeyC,
                cmd,
                event::Status::Captured
            ),
            None
        );
        // Nobody used ⌘C / ⌘A: they copy / select the diff lines.
        assert_eq!(
            press(
                Key::Character("c".into()),
                Code::KeyC,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::Copy)
        );
        assert_eq!(
            press(
                Key::Character("ㅁ".into()),
                Code::KeyA,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::SelectAll)
        );
    }

    #[test]
    fn plain_keys_only_when_not_captured() {
        let none = keyboard::Modifiers::empty();
        let enter = Key::Named(Named::Enter);
        assert_eq!(
            press(enter.clone(), Code::Enter, none, event::Status::Captured),
            None
        );
        assert_eq!(
            press(enter, Code::Enter, none, event::Status::Ignored),
            Some(Shortcut::Enter)
        );
        assert_eq!(
            press(
                Key::Named(Named::Escape),
                Code::Escape,
                none,
                event::Status::Captured
            ),
            Some(Shortcut::Escape)
        );
        assert_eq!(
            press(
                Key::Character("o".into()),
                Code::KeyO,
                none,
                event::Status::Ignored
            ),
            None
        );
    }

    #[test]
    fn menu_keys_are_plain_letters_arrows_and_enter() {
        let none = keyboard::Modifiers::empty();
        let k = |key: Key, code: Code, m| menu_key(&key, m, keyboard::key::Physical::Code(code));
        assert_eq!(
            k(Key::Character("p".into()), Code::KeyP, none),
            Some(context_menu::Key::Char('p'))
        );
        // Korean input method: physical key decides.
        assert_eq!(
            k(Key::Character("ㅔ".into()), Code::KeyP, none),
            Some(context_menu::Key::Char('p'))
        );
        assert_eq!(
            k(Key::Named(Named::ArrowDown), Code::ArrowDown, none),
            Some(context_menu::Key::Down)
        );
        assert_eq!(
            k(
                Key::Character("p".into()),
                Code::KeyP,
                keyboard::Modifiers::COMMAND
            ),
            None
        );
        assert_eq!(k(Key::Character("1".into()), Code::Digit1, none), None);
    }

    #[test]
    fn nav_keys_are_arrows_paging_and_plain_symbols() {
        let none = keyboard::Modifiers::empty();
        let k = |key: Key, code: Code, m| nav_key(&key, m, keyboard::key::Physical::Code(code));
        assert_eq!(
            k(
                Key::Named(Named::ArrowDown),
                Code::ArrowDown,
                keyboard::Modifiers::SHIFT
            ),
            Some(Nav {
                key: crate::nav::Key::Down,
                shift: true
            })
        );
        // Korean input method: `ㅇ` is the D key.
        assert_eq!(
            k(Key::Character("ㅇ".into()), Code::KeyD, none),
            Some(Nav {
                key: crate::nav::Key::Char('d'),
                shift: false
            })
        );
        assert_eq!(
            k(Key::Character("/".into()), Code::Slash, none).map(|n| n.key),
            Some(crate::nav::Key::Char('/'))
        );
        // ⌘ keys are shortcuts, never navigation.
        assert_eq!(
            k(
                Key::Named(Named::ArrowDown),
                Code::ArrowDown,
                keyboard::Modifiers::COMMAND
            ),
            None
        );
        assert_eq!(
            k(
                Key::Character("D".into()),
                Code::KeyD,
                keyboard::Modifiers::SHIFT
            ),
            None
        );
    }

    #[test]
    fn bracket_shortcuts_switch_the_code_view() {
        let cmd = keyboard::Modifiers::COMMAND;
        assert_eq!(
            press(
                Key::Character("[".into()),
                Code::BracketLeft,
                cmd,
                event::Status::Captured
            ),
            Some(Shortcut::CodeView(diff_view::Role::Commit))
        );
        assert_eq!(
            press(
                Key::Character("]".into()),
                Code::BracketRight,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::CodeView(diff_view::Role::Local))
        );
    }
}
