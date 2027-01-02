//! Root of the UI: owns feature states, routes messages, reacts to feature
//! outputs and lays out the window.
//!
//! ```text
//! ┌ File Edit Help (not on macOS, which has its own menu bar) ───┐
//! ├ tabs ─────────────────────────────────────────────────────────┐
//! ├ toolbar: fetch pull push │ stash ────────────── find-in-files ┤
//! │ refs     │ history (graph)                  │ working tree     │
//! │ sidebar  ├──────────────────────────────────┤                  │
//! │          │ diff                             ├──────────────────┤
//! │          │                                  │ commit           │
//! ├ command log (⌘J) ─────────────────────────────────────────────┤
//! │ gf ❯ prompt                                                   │
//! └ status line ───────────────────────────────── log refresh ────┘
//! ```
//!
//! Split by concern: `ops` runs git work, `outputs` reacts to feature
//! outputs, `dialogs` owns confirmation/input dialogs.

mod advanced;
mod agent_guide;
mod agent_limits;
#[cfg(all(test, unix))]
mod agent_message_tests;
mod agent_messages;
mod agent_notices;
#[cfg(test)]
mod agent_role_tests;
mod agent_roles;
mod agent_sessions;
mod agent_starts;
mod agents;
mod branch_delete;
mod change_requests;
mod checkout;
mod clone;
mod conflict_session;
pub use conflict_session::ConflictSession;
pub use focus::KeyInput;
pub use persist::Saved;
mod dialogs;
pub(crate) use dialogs::confirm_label;
mod drag;
mod edit_file;
mod editor;
mod events;
mod files;
#[cfg(test)]
mod files_tests;
mod find_in_files;
mod focus;
mod history_search;
mod identity;
mod jira;
#[cfg(test)]
mod keyboard_tests;
mod layout;
/// Memory benchmark, kept with its instructions in `tools/mem-bench/`.
#[cfg(all(test, feature = "mem-bench"))]
#[path = "../../../../tools/mem-bench/bench.rs"]
mod mem_bench;
mod menu_bar;
mod merge_check;
mod new_menu;
mod open_agents;
// With shells: the programs that stand in for the agents.
#[cfg(all(test, target_os = "macos"))]
mod open_agents_tests;
#[cfg(test)]
mod opened_tabs_tests;
mod ops;
mod outputs;
mod permission_watch;
mod persist;
#[cfg(test)]
mod persist_tests;
#[cfg(test)]
mod project_tabs_tests;
mod prompt_commands;
mod quit;
#[cfg(test)]
mod regression_tests;
mod repo_tabs;
#[cfg(test)]
mod request_loss_tests;
#[cfg(test)]
mod request_tests;
#[cfg(test)]
mod request_write_tests;
mod reveal;
mod role_settings;
mod roles;
mod settings;
pub mod stall;
mod terminals;
mod tree_menu;
#[cfg(test)]
mod ui_sweep;
mod undoing;
mod update;
mod work_history;
mod worktree_ops;
mod writer;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gf_config::{AppPaths, Settings};
use gf_core::model::{Oid, RepoId};
use gf_core::{CoreEvent, EventBus};
use gf_git::{CancellationToken, GitRunner, Progress, Repository};
use iced::futures::StreamExt;
use iced::widget::operation;
use iced::{Subscription, Task, event, keyboard, window};

use self::dialogs::Purpose;
pub use self::events::Shortcut;
use crate::app_state::AppState;
use crate::feature::{Feature, Update};
use crate::features::code_view;
use crate::features::command_log::NoteKind;
use crate::features::context_menu;
use crate::features::dialog::{self, Dialog};
use crate::features::status_line::{Flash, Offer};
use crate::features::{
    changes, command_log, commit_box, diff_view, history, new_session, prompt, repo_picker,
    settings_view, sidebar, tab_list, tab_switcher, tabs, terminal, toolbar, welcome, worktrees,
};
use crate::nav::Pane;
use crate::repo_tab::{History, OpenedTab, RepoTab, Snapshot};
use crate::theme::{self, Tokens};

/// How long the app is busy before the status line says `working`.
const BUSY_SHOWN_AFTER: Duration = Duration::from_millis(400);

/// What to do after an operation finished, besides refreshing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpKind {
    Generic,
    ResolveConflict(PathBuf),
    /// The conflict of this file is back as Git left it.
    RestoreConflict(PathBuf),
    /// Writing the file edited in the viewer opened by this request.
    SaveFile(u64),
    /// A file made from the Files tab, to be opened there.
    CreateFile(PathBuf),
    CreateFolder(PathBuf),
    Stage {
        git_dir: PathBuf,
        file: Option<PathBuf>,
    },
    Checkout(PathBuf),
    DeleteBranches(PathBuf),
    /// Close the tabs of these trees once removed.
    RemoveWorktrees {
        paths: Vec<PathBuf>,
        /// The user agreed to lose the unsaved edits in their tabs.
        drop_edits: bool,
    },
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
    /// Fetching a pull or merge request's branch, to work on it.
    BringRequest {
        branch: String,
        /// Where the server's branch was.
        head: Oid,
        /// Known once it ran.
        brought: gf_git::Brought,
    },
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
    /// For an agent that another one starts: the tab on screen stays.
    Behind,
}

#[derive(Debug, Clone)]
pub enum Message {
    OpenJiraIssue(RepoId, String),
    MoreJiraIssues(RepoId, Vec<String>),
    Tabs(tabs::Message),
    /// A tab menu's entry, for the tab of this repository.
    TabAction(RepoId, repo_tabs::TabAction),
    Toolbar(toolbar::Message),
    Welcome(welcome::Message),
    Prompt(prompt::Message),
    Log(command_log::Message),
    Terminal(iced_term::Event),
    /// An AI agent's hook event, from a shell's agent.
    Agent(gf_agent::transport::Envelope),
    /// An agent asks gf for something and waits for the reply.
    AgentCall(gf_agent::call::Call, gf_agent::call::Replier),
    /// The messages between the agents: what the user chose, and what gf
    /// does next.
    AgentMail(agent_messages::Message),
    AgentStart(agent_starts::Message),
    MergeCheck(merge_check::Message),
    AgentRole(agent_roles::Message),
    /// The window that starts an agent with a role.
    NewSession(new_session::Message),
    /// The agent sessions of earlier runs were read.
    AgentSessions(gf_agent::history::History),
    /// The agents that were open when the gfs before this one ended.
    LeftAgents(writer::Taken),
    /// Whether and how they can be continued.
    LeftAgentsLooked(open_agents::Looked),
    /// The local database could not be read.
    StoreFailed(gf_store::StoreError),
    /// Changes to what gf remembers were written, or were not.
    Written(writer::Written),
    /// The order of a repository's worktree cards was read: its common git
    /// folder, and the order.
    WorktreeOrder(PathBuf, Vec<PathBuf>),
    /// The agent sessions run outside gf were looked for.
    OutsideSessions(Vec<gf_agent::history::Record>),
    /// These sessions (agent, session) have more to tell of what they took.
    ReadSessionUsage(Vec<(String, String)>),
    /// What a session took was read; `None`: nothing new, or not readable.
    SessionUsage {
        agent: String,
        session: String,
        usage: Option<gf_agent::usage::Usage>,
        /// Those of the plan, when its file told of them.
        told: Option<gf_agent::limits::Told>,
    },
    /// Time to see whether what gf knows of the agents' limits is old.
    LookAtLimits,
    /// What is stored of an agent's limits, and whether to ask for them.
    LimitsLooked(&'static str, Option<gf_agent::limits::Limits>, bool),
    /// What an agent answered.
    LimitsAnswered(&'static str, Option<gf_agent::limits::Limits>),
    /// gf started (`true`) or stopped listening for agents' events.
    AgentSocket(bool),
    /// Ends the turns of agents that went quiet ([`terminal::AGENT_QUIET`]).
    AgentQuiet,
    /// The system showed a banner about a shell's agent, or did not.
    NoticeShown {
        shell: u64,
        number: u64,
        shown: bool,
    },
    /// The banner about this shell's agent was clicked.
    NoticeClicked(u64),
    /// The user turned down the permission prompt a shell's watch looks at.
    PermissionRejected(u64, u64),
    /// A snapshot of an agent's working tree for one of its turns, `None`
    /// when none could be taken.
    TurnSnapshot {
        snap: terminal::TurnSnap,
        tree: Option<Oid>,
        /// The last commit there, of a turn that begins.
        head: Option<Oid>,
    },
    /// How many files a turn of the agent in this shell changed, between
    /// its two snapshots.
    TurnFiles {
        shell: u64,
        turn: (Oid, Oid),
        files: usize,
    },
    /// Clicks on the terminal cards.
    Terminals(terminal::Message),
    PaintTerminal,
    /// Ask the shells that printed lately what they run now.
    TerminalJobs,
    /// Where a shell's folder is against its tab's repository (worked out
    /// off the UI thread).
    ShellLocated(
        u64,
        std::path::PathBuf,
        Option<crate::features::terminal::Place>,
    ),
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
    /// The window is up.
    WindowOpened,
    /// The window's close button, or the system's Quit.
    QuitRequested,
    WindowSize(iced::Size),
    /// The error in the status line was pressed: dismissed, log shown.
    FlashPressed,
    /// The change count in the status line was pressed: the working tree.
    ShowChanges,
    Resize(layout::Divider, layout::Resize),
    Changes(changes::Message),
    History(history::Message),
    LocalDiff(diff_view::Message),
    CommitDiff(diff_view::Message),
    RequestDiff(diff_view::Message),
    /// The active tab's pull or merge requests.
    Requests(crate::features::change_requests::Message),
    GitLoginFound(change_requests::GitServer, Option<String>),
    /// An answer for those of tab `RepoId`.
    RequestsOf(RepoId, crate::features::change_requests::Message),
    /// Switch the code view between local and commit changes.
    CodeView(diff_view::Role),
    ShowTerminalTab,
    /// The `×` of the TERMINAL tab: closes its shells.
    CloseTerminalTab,
    /// The `+` beside the main area's tabs: what can be opened there.
    NewMenu,
    /// The status line's agent button with several agents: their list.
    AgentMenu,
    /// The `×` of the pull / merge requests' tab.
    CloseRequests,
    /// The Files tab: opened, or brought to the front.
    ShowFiles,
    CloseFiles,
    /// An opened tab of the main area was dragged to the place of another.
    MoveOpenedTab(OpenedTab, OpenedTab),
    /// The Files tab of this repository.
    Files(gf_core::model::RepoId, crate::features::files::Message),
    Commit(commit_box::Message),
    Dialog(dialog::Message),
    CodeDialog(code_view::Message),
    FindInFiles(crate::features::find_in_files::Message),
    /// A Find in Files search of tab `RepoId` ended (search generation).
    FindInFilesFound(
        RepoId,
        u64,
        Result<crate::features::find_in_files::Found, String>,
    ),
    /// The input method started (`true`) or stopped composing text.
    Composing(bool),
    PathRevealed(Result<(), String>),
    /// Ask GitHub whether a newer gf is out; `manual` (Settings' check
    /// now) also says when there is none.
    UpdateCheck {
        manual: bool,
    },
    UpdateChecked {
        manual: bool,
        result: Result<Box<gf_update::Release>, String>,
    },
    /// Hourly: ask GitHub when a week has passed since it last answered.
    UpdatePoll,
    /// The status line's update button.
    UpdatePressed,
    /// Bytes of the new version downloaded so far, of the total.
    UpdateProgress(u64, Option<u64>),
    /// The new version is in place (or why not).
    UpdateInstalled(Result<(), String>),
    /// The editors installed here (looked for in the background).
    EditorsFound(Vec<crate::platform::editors::Found>),
    /// Opening something in the editor (named) ended.
    EditorOpened(String, Result<(), String>),
    Picker(repo_picker::Message),
    Switcher(tab_switcher::Message),
    TabList(tab_list::Message),
    Settings(settings_view::Message),
    /// The status line's offer to connect an installed agent CLI: opens
    /// Settings → Connections.
    ConnectAgents,
    /// A login was saved in Git's credential helper, with the result of
    /// the read check (`Err`: not saved).
    LoggedIn(Box<settings::LoggedIn>),
    /// A login was removed from git's credential helper, or not.
    LoggedOut(gf_hosting::Account, Result<(), String>),
    /// Something the settings screen reads in the background.
    SettingsProbed(settings::Probed),
    /// The trees of a cleanup were checked (off the UI thread).
    CleanupChecked(Box<worktree_ops::CleanupCheck>),
    /// AGENTS read again (off the UI thread).
    /// By the number of the reading: only the latest counts.
    AgentHooks(u64, Vec<settings_view::AgentRow>),
    /// gf's hook was put into (`true`) or taken out of an agent's settings.
    AgentHookApplied(&'static str, bool, Result<(), String>),
    /// The banner that offers to connect the installed agents.
    AgentGuide(crate::features::agent_guide::Message),
    /// The agents ticked there were connected, or not.
    AgentsConnected(agent_guide::Connected),
    /// Show the open-repository window (⌘O, `+ open`).
    OpenPicker,
    /// Missing recent folders found by the latest welcome screen check.
    RecentFoldersChecked(u64, HashSet<PathBuf>),
    /// Tabs of linked trees whose folder is gone, found off the UI thread,
    /// and a linked tree's failed refresh to report unless it is one.
    WorktreesGone(
        Vec<RepoId>,
        Vec<(u64, PathBuf, bool)>,
        Option<(RepoId, String)>,
    ),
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
    /// The titles of the window's menu bar.
    MenuBar(crate::features::menu_bar::Message),
    /// An item of the menu bar was chosen, the window's or the system's.
    MenuCommand(crate::features::menu_bar::Command),
    Tick,
    FileHovered,
    FileHoverLeft,
    FileDropped(PathBuf),
    /// ⌘ (Ctrl elsewhere) pressed or released.
    /// Keyboard modifiers changed (shift/⌘ change what clicks do).
    Modifiers(keyboard::Modifiers),

    Open(PathBuf),
    Opened(PathBuf, OpenView, Result<Box<Repository>, String>),
    Restored(Vec<Repository>, Option<PathBuf>),
    /// Whether git starts (checked once at boot, off the UI thread).
    GitChecked(bool),
    /// A git program typed in Settings → Git was tried: (program, as
    /// typed, its `--version` when it ran).
    GitProgramChecked(PathBuf, String, Option<String>),
    /// The system's light or dark mode, at start and whenever it changes.
    SystemTheme(iced::theme::Mode),
    /// While dragging: the mouse moved here (window coordinates).
    DragMoved(iced::Point),
    /// The left mouse button was let go.
    DragReleased,
    /// Esc while dragging, or the cursor left the window.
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
    /// The work of a branch (full ref name) found, for the request it
    /// answers.
    WorkLoaded(
        RepoId,
        String,
        work_history::Asked,
        Result<Option<gf_git::BranchWork>, String>,
    ),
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
    /// Looking for the account's repositories in the clone dialog.
    CloneSearch(clone::Search),
    CloneDone(Box<clone::CloneDone>),
    /// `[ cancel ]` beside the clone in the status line.
    CancelClone,
    OpDone {
        repo: RepoId,
        label: String,
        kind: OpKind,
        result: Result<(), gf_core::GfError>,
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
        staged: Vec<std::path::PathBuf>,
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
    GitFinished {
        invocation: prompt_commands::GitInvocation,
        result: Result<(), String>,
    },
}

#[derive(Debug)]
pub struct App {
    paths: AppPaths,
    /// The local database (docs/LOCAL_STORE.md). Blocks: not for the UI
    /// thread.
    #[cfg(all(test, unix))]
    store: gf_store::Store,
    /// Reads and writes it.
    writer: writer::Writer,
    /// Its failing was said already.
    store_failed: bool,
    /// What gf remembers by itself.
    state: AppState,
    /// How far the layout and the tabs are stored.
    stored: persist::Stored,
    /// The order of the worktree cards, by common git folder, once read.
    worktree_orders: HashMap<PathBuf, Vec<PathBuf>>,
    settings: Settings,
    tokens: Tokens,
    /// Where the movable shortcuts are (Settings → Keyboard).
    keymap: crate::keymap::Keymap,
    splitters: layout::Splitters,
    bus: EventBus,
    runner: GitRunner,
    /// Asks hosting services whose token it is (log-in checks).
    hosting_api: crate::hosting::HostingApi,
    /// Who git itself logs in as on servers without an account in gf;
    /// `None`: nobody, or still being asked.
    git_logins: HashMap<change_requests::GitServer, change_requests::GitLogin>,
    /// The tab whose request view waits for git to tell a login.
    requests_wanted: Option<RepoId>,
    /// Asks GitHub for new releases and downloads them.
    updates_api: update::UpdateApi,
    /// A newer gf, from noticed to installed.
    update: update::UpdateState,
    /// How the last look for a new gf went, for Settings.
    update_check: update::CheckState,
    /// Start the installed gf once this one has quit (the update's
    /// restart was asked for).
    restart_into: Option<crate::platform::update::Target>,
    tabs: Vec<RepoTab>,
    active: usize,
    prompt: prompt::State,
    log: command_log::State,
    dialog: Option<Dialog<Purpose>>,
    /// The dialog the quit question covers, back once it is cancelled
    /// (see `App::request_quit`).
    behind_quit: Option<Dialog<Purpose>>,
    /// When `⌂` on a branch's row last went to a worktree: the second
    /// press of a double click lands on whichever card, or button of one,
    /// is there now.
    worktree_shown: Option<std::time::Instant>,
    /// The tree `⌂` opened a tab for: its card is scrolled to once that
    /// tab has its list.
    worktree_reveal: Option<PathBuf>,
    code_dialog: Option<code_view::State>,
    code_dialog_request: u64,
    /// The Find in Files window is up (its search lives in the tab).
    find_in_files_open: bool,
    /// The input method is composing: its Esc is its own.
    composing: bool,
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
    /// The list of worktrees under a tab.
    tree_menu: Option<crate::features::tree_menu::State>,
    /// Open action menu (right-click / `actions ▾`).
    menu: Option<context_menu::State<Message>>,
    /// The window has the menu bar (macOS has the menus itself).
    menus_in_window: bool,
    /// Where the mouse was last seen over the titles while one of their
    /// menus is open: only a move from there opens another.
    menu_bar_mouse: Option<(usize, iced::Point)>,
    /// What the system's menu bar shows; `None` without one.
    system_menus: Option<(crate::features::menu_bar::State, crate::keymap::Keymap)>,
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
    /// The latest search of the clone dialog: older answers are dropped.
    clone_search: u64,
    /// Quitting once the cancelled clone has cleaned up.
    quitting: bool,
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
    missing_recent_folders: HashSet<PathBuf>,
    recent_folder_check: u64,
    welcome_recent_scroll: crate::widgets::virtual_list::ScrollPos,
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
    /// A merge to run once the tree it runs in is open in a tab (merging a
    /// worktree's branch into its base, from the worktrees view).
    integrate_after_open: Option<worktree_ops::IntegrateAfterOpen>,
    /// AI agents (provider keys) to start in the tree at the path once its
    /// tab opens: picked in the New worktree dialog, one entry per tree
    /// still opening.
    agents_after_open: Vec<(PathBuf, Vec<terminal::Message>)>,
    /// The agent sessions seen, to continue one.
    sessions: agent_sessions::Sessions,
    /// How much of each agent's plan is used.
    limits: agent_limits::Known,
    /// Where the menu an entry last ran from was opened (`None`: by key).
    last_menu_at: Option<iced::Point>,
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
    /// Editors found installed; `None` until the first look ends.
    editors: Option<Vec<crate::platform::editors::Found>>,
    /// Where agents' hook events reach this gf (docs/AI_INTEGRATION.md).
    agent_socket: PathBuf,
    /// gf listens at [`Self::agent_socket`]: only then do new shells name
    /// it to their agents.
    agent_socket_ready: bool,
    /// Whose agent settings AGENTS reads and changes (tests use a
    /// folder of their own).
    agent_home: agents::Home,
    /// The settings of the agents chosen in the guide are being written.
    connecting_agents: bool,
    /// `:connect` waits for the agents to be looked at.
    connect_asked: Option<Instant>,
    /// What the agents write to each other.
    messages: agent_messages::Messages,
    agent_starts: agent_starts::Starts,
    agent_roles: agent_roles::State,
    open_agents: open_agents::OpenAgents,
    /// Counts the readings of the agents' settings. One that began before
    /// an agent was connected may end after it.
    agent_probes: u64,
    /// The window that starts an agent with a role; it stays under Settings.
    new_session: Option<new_session::State>,
    /// The agents in every tab's shells (the status line's agent button).
    agent_cards: Vec<worktrees::AgentCard>,
    /// Every linked worktree git has listed: one of these that is gone was
    /// removed, unlike any other missing folder.
    linked_trees: HashSet<PathBuf>,
    /// The system banners about agents still up, by shell.
    agent_notices: HashMap<u64, agent_notices::Notice>,
    /// Shells whose agent just finished a turn: their working tree is
    /// snapshotted after the message ([`App::snapshot_ended_turns`]).
    turns_ended: Vec<u64>,
}

/// The message a diff of `role` sends.
fn diff_message(role: diff_view::Role) -> fn(diff_view::Message) -> Message {
    match role {
        diff_view::Role::Local => Message::LocalDiff,
        diff_view::Role::Commit => Message::CommitDiff,
        diff_view::Role::Request => Message::RequestDiff,
    }
}

impl App {
    pub fn boot(paths: AppPaths, settings: Settings, saved: Saved) -> (Self, Task<Message>) {
        let agent_socket = gf_agent::transport::endpoint(
            &crate::platform::agent_socket_dir(paths.data_dir()),
            std::process::id(),
        );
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

        let Saved {
            store,
            state,
            error: unread,
        } = saved;
        let restore = repo_tabs::restore_tabs(&state.tabs, &runner);
        let stored = persist::Stored {
            layout: state.layout,
            tabs: state.tabs.clone(),
            // With no tab to open, nothing says when that is over.
            restoring: !state.tabs.open.is_empty(),
            unread: unread.is_some(),
        };

        let mut app = Self {
            #[cfg(all(test, unix))]
            store: store.clone(),
            writer: writer::Writer::new(store),
            store_failed: false,
            state,
            stored,
            worktree_orders: HashMap::new(),
            paths,
            settings,
            tokens,
            keymap,
            splitters: layout::Splitters::default(),
            bus,
            runner,
            hosting_api: crate::hosting::HostingApi::new(),
            git_logins: HashMap::new(),
            requests_wanted: None,
            updates_api: update::UpdateApi::new(),
            update: update::UpdateState::Idle,
            update_check: update::CheckState::NotYet,
            restart_into: None,
            tabs: Vec::new(),
            active: 0,
            prompt: prompt::State::default(),
            log: command_log::State::default(),
            dialog: None,
            behind_quit: None,
            worktree_shown: None,
            worktree_reveal: None,
            code_dialog: None,
            code_dialog_request: 0,
            find_in_files_open: false,
            composing: false,
            settings_open: false,
            settings_page: settings_view::Page::default(),
            picker: None,
            mru: tab_switcher::Mru::default(),
            switcher: None,
            tab_list: None,
            tree_menu: None,
            undo_list: None,
            menu: None,
            menus_in_window: crate::platform::menu::IN_WINDOW && !cfg!(test),
            menu_bar_mouse: None,
            system_menus: None,
            menu_from_terminal: false,
            pointer: crate::widgets::pointer::Pointer::default(),
            sync: None,
            cloning: None,
            clone_search: 0,
            quitting: false,
            checkouts: HashMap::new(),
            stage_files: HashMap::new(),
            deleting_branches: HashSet::new(),
            flash: None,
            busy_since: None,
            tick: 0,
            drop_hover: false,
            missing_recent_folders: HashSet::new(),
            recent_folder_check: 0,
            welcome_recent_scroll: crate::widgets::virtual_list::ScrollPos::default(),
            git_missing: false,
            system_dark: true,
            drag: None,
            modifiers: keyboard::Modifiers::empty(),
            window_focused: true,
            integrate_after_open: None,
            agents_after_open: Vec::new(),
            sessions: agent_sessions::Sessions::default(),
            limits: agent_limits::Known::default(),
            last_menu_at: None,
            clean_after_merge: None,
            opening: 0,
            focus: Pane::default(),
            typing: false,
            terminal_focused: false,
            menu_by_key: false,
            editors: None,
            agent_socket,
            agent_socket_ready: false,
            agent_home: agents::Home::user(),
            connecting_agents: false,
            connect_asked: None,
            messages: agent_messages::Messages::default(),
            agent_starts: agent_starts::Starts::default(),
            agent_roles: agent_roles::State::default(),
            open_agents: open_agents::OpenAgents::default(),
            agent_probes: 0,
            new_session: None,
            agent_cards: Vec::new(),
            linked_trees: HashSet::new(),
            agent_notices: HashMap::new(),
            turns_ended: Vec::new(),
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
        if let Some(error) = unread {
            let _ = app.on_store_failed(&error);
        }
        let system_theme = iced::system::theme().map(Message::SystemTheme);
        let editors = Self::detect_editors();
        let recent_folders = app.check_recent_folders();
        let agent_bridge = app.refresh_agent_bridge();
        // Which agents are connected: the status line's agent button.
        let agent_hooks = app.probe_agent_hooks();
        let agent_sessions = app.load_agent_sessions();
        let left_agents = app.take_left_agents();
        let update_check = app.first_update_check();
        (
            app,
            Task::batch([
                restore,
                git_check,
                system_theme,
                editors,
                recent_folders,
                agent_bridge,
                agent_hooks,
                agent_sessions,
                left_agents,
                update_check,
            ]),
        )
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
            || self.tabs.iter().any(|tab| tab.refresh.is_loading())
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
        self.flash_offer(kind, text, None);
    }

    /// A result with a button beside it: undo what just ran, or redo
    /// what was just undone.
    fn flash_offer(&mut self, kind: NoteKind, text: impl Into<String>, offer: Option<Offer>) {
        self.flash = Some(Flash::new(kind, text.into(), offer, Instant::now()));
    }

    /// Saves what the user picked (`settings.toml`).
    fn save_settings(&mut self) {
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
        self.state.layout.show_history = true;
    }

    // ------------------------------------------------------------- update

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        // Before the cards: a shell closed here has none.
        let closed = self.close_gone_agents();
        // Any message may have brought a tab to the front or queued a read.
        self.settle_agents();
        self.pace_shells();
        for tab in &mut self.tabs {
            tab.settle_opened_tabs();
        }
        self.settle_tree_menu();
        self.settle_picker();
        let task = Task::batch([
            task,
            closed,
            self.continue_left_agents(),
            self.follow_agent_repositories(),
            self.settle_agent_starts(),
            // Before the messages: an agent's role comes first.
            self.settle_agent_roles(),
            self.settle_agent_messages(),
            self.snapshot_ended_turns(),
            self.follow_agent_titles(),
            self.follow_agent_kinds(),
            self.follow_live_sessions(),
            self.follow_agent_folders(),
            self.sync_history_search(),
            self.load_due(),
        ]);
        // Last: all of the above may have changed something.
        let task = Task::batch([task, self.save_state()]);
        crate::platform::quit::set_at_stake(self.quit_at_stake());
        self.sync_menu_bar();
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
                tabs::Message::Select(i) => {
                    self.tree_menu = None;
                    self.select_tab(i)
                }
                tabs::Message::Trees(i) => self.toggle_tree_menu(i),
                tabs::Message::Tree(m) => self.on_tree_menu(m),
                tabs::Message::Close(i) => self.close_project(i),
                tabs::Message::Menu(i) => self.tab_menu(i),
                tabs::Message::Open => self.update(Message::OpenPicker),
                tabs::Message::Settings => self.toggle_settings(),
                tabs::Message::List => self.toggle_tab_list(),
                tabs::Message::Moved(from, to) => self.move_project(from, to),
            },
            Message::TabAction(repo, action) => self.on_tab_action(&repo, action),
            Message::Toolbar(m) => self.on_toolbar(m),
            Message::Welcome(m) => match m {
                welcome::Message::OpenRecent(p) => self.update(Message::Open(p)),
                welcome::Message::ForgetRecent(p) => self.forget_recent(&p),
                welcome::Message::ScrollRecent(pos) => {
                    self.welcome_recent_scroll = pos;
                    Task::none()
                }
                welcome::Message::Open => self.update(Message::OpenPicker),
                welcome::Message::Clone => self.clone_dialog(String::new()),
                welcome::Message::OpenGitHub => self.open_url(welcome::GITHUB_URL),
                welcome::Message::EmailSupport => self.open_url(&format!(
                    "mailto:{}?subject=Git%20Fast",
                    welcome::SUPPORT_EMAIL
                )),
                welcome::Message::GetGit => self.open_url(crate::platform::GIT_DOWNLOAD_URL),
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
            Message::ConnectAgents => self.connect_agents(),
            Message::LoggedIn(done) => self.logged_in(*done),
            Message::LoggedOut(account, result) => self.logged_out(account, result),
            Message::SettingsProbed(probed) => self.settings_probed(probed),
            Message::CleanupChecked(check) => self.cleanup_checked(*check),
            Message::AgentHooks(number, _) if number != self.agent_probes => Task::none(),
            Message::AgentHooks(_, rows) => {
                self.settings_page.agents = rows;
                // They may arrive while the page is being read.
                self.saw_agents_section();
                self.refresh_new_session();
                Task::batch([self.start_connected(), self.answer_connect()])
            }
            Message::AgentHookApplied(key, install, result) => {
                self.agent_hook_applied(key, install, result)
            }
            Message::AgentGuide(m) => self.on_agent_guide(m),
            Message::AgentsConnected(results) => self.agents_connected(&results),
            Message::CodeDialog(m) => self.on_code_view(edit_file::Viewer::Window, m),
            Message::FindInFiles(m) => self.on_find_in_files(m),
            Message::FindInFilesFound(id, generation, result) => {
                self.find_in_files_found(id, generation, result)
            }
            Message::Composing(active) => {
                self.composing = active;
                // Only the tab in front has a field to compose in. The end
                // can come after another one was brought there.
                for (i, tab) in self.tabs.iter_mut().enumerate() {
                    let active = active && i == self.active;
                    tab.find_in_files.composing = active;
                    tab.terminal.composing = active;
                    if let Some(search) = tab.history.search_state_mut() {
                        search.composing = active;
                    }
                }
                Task::none()
            }
            Message::EditorsFound(found) => self.editors_found(found),
            Message::UpdateCheck { manual } => self.check_for_update(manual),
            Message::UpdateChecked { manual, result } => self.update_checked(manual, result),
            Message::UpdatePoll => self.update_poll_tick(),
            Message::UpdatePressed => self.update_pressed(),
            Message::UpdateProgress(done, total) => self.update_progress(done, total),
            Message::UpdateInstalled(result) => self.update_installed(result),
            Message::EditorOpened(label, result) => self.editor_opened(label, result),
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
            Message::Prompt(m) => self.on_prompt(m),
            Message::Terminal(iced_term::Event::BackendCall(id, cmd)) => {
                let Some(i) = self.tabs.iter().position(|tab| tab.terminal.owns(id)) else {
                    return Task::none();
                };
                let shown = i == self.active && self.tabs[i].terminal.in_view(id);
                // Only the shell on screen may replace the clipboard: a
                // program in a hidden shell must not change it unseen.
                let copy = terminal::copy_request(&cmd)
                    .filter(|_| shown)
                    .map(|text| iced::clipboard::write(text.to_owned()));
                // Move focus when the shell that owned the keys went away.
                // An exit in the background leaves the current field alone.
                let focused = i == self.active
                    && self.tabs[i].terminal.id() == Some(id)
                    && self.terminal_has_focus();
                let printed = matches!(
                    cmd,
                    iced_term::BackendCommand::ProcessAlacrittyEvent(
                        iced_term::AlacrittyEvent::Wakeup
                    )
                );
                let task = match (self.tabs[i].terminal.update(id, cmd), focused) {
                    (Some(true), true) => self.tabs[i].terminal.restore_focus(),
                    (Some(false), true) => self.hide_terminal(),
                    _ => Task::none(),
                };
                // Output reaches the app at most once a frame (paced), so
                // the shown shell is drawn now, in this frame, instead of
                // in a second one for `PaintTerminal`.
                if i == self.active && self.tabs[i].terminal.needs_paint() {
                    self.tabs[i].terminal.paint();
                }
                let status = if printed {
                    self.on_agent_status(id)
                } else {
                    Task::none()
                };
                Task::batch(copy.into_iter().chain([task, status, self.locate_shells()]))
            }
            Message::ShellLocated(id, cwd, place) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.terminal.owns(id))
                    && let Some(place) = place
                {
                    tab.terminal.located(id, &cwd, place);
                }
                Task::none()
            }
            Message::Terminals(m) => self.on_terminal_card(m),
            Message::Agent(envelope) => self.on_agent_event(&envelope),
            Message::AgentCall(call, replier) => self.on_agent_call(&call, &replier),
            Message::AgentMail(m) => self.on_agent_mail(m),
            Message::AgentStart(m) => self.on_agent_start(m),
            Message::MergeCheck(m) => self.on_merge_check(m),
            Message::AgentRole(m) => self.on_agent_role(m),
            Message::NewSession(m) => self.on_new_session(m),
            Message::AgentSessions(read) => self.on_agent_sessions(read),
            Message::LeftAgents(taken) => self.on_left_agents(taken),
            Message::LeftAgentsLooked(looked) => self.on_left_agents_looked(looked),
            Message::StoreFailed(error) => self.on_store_failed(&error),
            Message::Written(written) => self.on_written(written),
            Message::WorktreeOrder(common_dir, order) => self.on_worktree_order(common_dir, order),
            Message::OutsideSessions(found) => self.on_outside_sessions(found),
            Message::ReadSessionUsage(sessions) => self.read_usage(sessions),
            Message::SessionUsage {
                agent,
                session,
                usage,
                told,
            } => self.on_session_usage(agent, session, usage, told),
            Message::LookAtLimits => self.look_at_limits(),
            Message::LimitsLooked(agent, stored, ask) => self.on_limits_looked(agent, stored, ask),
            Message::LimitsAnswered(agent, limits) => {
                if let Some(limits) = limits {
                    self.take_limits(agent, limits);
                }
                Task::none()
            }
            Message::AgentSocket(ready) => {
                self.on_agent_socket(ready);
                Task::none()
            }
            Message::AgentQuiet => {
                self.end_quiet_agent_turns();
                Task::none()
            }
            Message::NoticeShown {
                shell,
                number,
                shown,
            } => self.on_notice_shown(shell, number, shown),
            Message::NoticeClicked(shell) => self.on_notice_clicked(shell),
            Message::PermissionRejected(shell, watch) => self.on_permission_rejected(shell, watch),
            Message::TurnSnapshot { snap, tree, head } => self.on_turn_snapshot(&snap, tree, head),
            Message::TurnFiles { shell, turn, files } => {
                self.on_turn_files(shell, &turn, files);
                Task::none()
            }
            Message::TerminalJobs => {
                let now = std::time::Instant::now();
                for tab in &mut self.tabs {
                    tab.terminal.refresh(now);
                }
                self.locate_shells()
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
                        | sidebar::Message::Filter(_)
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
                if !self.state.layout.show_refs || self.state.layout.worktrees_view != worktrees {
                    self.state.layout.show_refs = true;
                    self.state.layout.worktrees_view = worktrees;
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
                if !focused {
                    self.cancel_drag();
                }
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
                let recent_folders = if focused {
                    self.check_recent_folders()
                } else {
                    Task::none()
                };
                // One may have been left in another terminal to go on here.
                let sessions = if focused {
                    self.find_outside_sessions()
                } else {
                    Task::none()
                };
                Task::batch([task, poll, identity, recent_folders, sessions])
            }
            Message::Worktrees(
                worktrees::Message::Click(_)
                | worktrees::Message::Agent(_)
                | worktrees::Message::CopyName(..)
                | worktrees::Message::Unfold(_)
                | worktrees::Message::StartAgentAt(_),
            ) if self
                .worktree_shown
                .is_some_and(|at| at.elapsed() < sidebar::DOUBLE_CLICK) =>
            {
                Task::none()
            }
            Message::Worktrees(m) => {
                if matches!(
                    m,
                    worktrees::Message::Click(_)
                        | worktrees::Message::Select(_)
                        | worktrees::Message::Pick(..)
                        | worktrees::Message::RightClick(_)
                        | worktrees::Message::AgentMenuAt(..)
                ) {
                    self.focus_pane(Pane::Sidebar);
                }
                if let worktrees::Message::Click(path) | worktrees::Message::Select(path) = &m {
                    self.tree_seen(path);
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
                let tree = self.state.layout.working_tree_dirs;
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
            Message::History(history::Message::Find) => self.open_history_search(),
            Message::History(history::Message::Search(history::search::Message::QueryChanged(
                query,
            ))) => self.query_history_search(query),
            Message::History(history::Message::Search(history::search::Message::Dismiss)) => {
                self.close_history_search()
            }
            Message::History(history::Message::Search(history::search::Message::Activate(row))) => {
                self.activate_history_search(row)
            }
            Message::History(history::Message::Search(history::search::Message::Retry(
                section,
            ))) => self.retry_history_search(section),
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
                let opening = !tab.has_history_details();
                let snap = tab.snapshot.clone();
                let Update { task, output } = tab.history.update_with(m, snap.as_deref());
                let task = task.map(Message::History);
                match output {
                    Some(o) => {
                        let update = self.on_history(o);
                        let reveal = self
                            .active_tab()
                            .filter(|tab| opening && tab.has_history_details())
                            .zip(snap.as_deref())
                            .map_or_else(Task::none, |(tab, snap)| {
                                tab.history.reveal_after_split(snap, &self.tokens)
                            });
                        Task::batch([task, update, reveal])
                    }
                    None => task,
                }
            }
            Message::LocalDiff(m) => self.on_diff_message(diff_view::Role::Local, m),
            Message::CommitDiff(m) => self.on_diff_message(diff_view::Role::Commit, m),
            Message::RequestDiff(m) => self.on_diff_message(diff_view::Role::Request, m),
            Message::Requests(m) => match self.active_tab().map(|tab| tab.repo.id()) {
                Some(id) => self.on_requests(id, m),
                None => Task::none(),
            },
            Message::GitLoginFound(server, user) => self.git_login_found(server, user),
            Message::RequestsOf(id, m) => self.on_requests(id, m),
            Message::CodeView(role) => {
                if let Some(tab) = self.active_tab_mut() {
                    let from_another_tab = tab.git_view().is_none();
                    tab.show_code_view(role);
                    if from_another_tab {
                        self.focus_pane(match role {
                            diff_view::Role::Commit => Pane::History,
                            diff_view::Role::Local => Pane::Changes,
                            diff_view::Role::Request => Pane::Requests,
                        });
                    }
                }
                match role {
                    diff_view::Role::Request => self.requests_shown(),
                    diff_view::Role::Local => self.show_first_change(),
                    diff_view::Role::Commit => self.history_search_reshown(),
                }
            }
            Message::ShowTerminalTab => self.open_terminal(),
            Message::CloseTerminalTab => self.ask_close_shells(),
            Message::NewMenu => self.open_new_menu(),
            Message::AgentMenu => self.open_agent_menu(),
            Message::CloseRequests => self.close_requests(),
            Message::ShowFiles => self.show_files(),
            Message::CloseFiles => self.close_files(),
            Message::MoveOpenedTab(moved, to) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.move_opened_tab(moved, to);
                }
                Task::none()
            }
            Message::Files(id, m) => self.on_files(id, m),
            // Never from behind a window: what is staged is not to be seen.
            Message::Commit(commit_box::Message::Submit { .. })
                if self.dialog.is_some() || self.settings_open || self.new_session.is_some() =>
            {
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
            Message::OpenJiraIssue(repo, key) => self.open_jira_issue(repo, &key),
            Message::MoreJiraIssues(repo, keys) => self.more_jira_issues(repo, keys),
            Message::Dialog(m) => {
                let Some(dialog) = self.dialog.as_mut() else {
                    return Task::none();
                };
                let typed = matches!(m, dialog::Message::Field(..));
                let completing = matches!(m, dialog::Message::Complete);
                let dropping = matches!(
                    m,
                    dialog::Message::ToggleSuggestions(_) | dialog::Message::DropDown(_)
                );
                let relisted = typed || dropping || matches!(m, dialog::Message::SuggestMove(_));
                let before: Vec<String> = dialog.fields.iter().map(|f| f.value.clone()).collect();
                if let Some(outcome) = dialog.update(m) {
                    return self.on_dialog_outcome(outcome);
                }
                let reveal = if relisted {
                    dialog.reveal_suggestion(&self.tokens).map(Message::Dialog)
                } else {
                    Task::none()
                };
                self.sync_login_dialog(before.first().map(String::as_str));
                self.sync_clone_destination(before.first().map(String::as_str));
                self.sync_worktree_dialog();
                let search = self.search_to_clone(before.first().map(String::as_str));
                let Some(dialog) = self.dialog.as_ref() else {
                    return Task::none();
                };
                if typed {
                    return Task::batch([search, reveal]);
                }
                // A list dropped down with the mouse: type to narrow it.
                if dropping && let Some(id) = dialog.open_field().and_then(dialog::field_id) {
                    return Task::batch([operation::focus(id), operation::select_all(id), reveal]);
                }
                if relisted {
                    return reveal;
                }
                // ⇥ with nothing to fill in goes on to the next field (not
                // `focus_next`, which also visits the fields behind).
                if completing && dialog.fields.iter().map(|f| &f.value).eq(&before) {
                    return dialog.next_field().map_or_else(Task::none, |id| {
                        Task::batch([operation::focus(id), operation::select_all(id)])
                    });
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
            // Another tree moved a branch or tag: read them when shown, as
            // after an operation in another tab (`request_shared_refs`).
            Message::Core(CoreEvent::SharedRefsChanged(repo)) => match self.tab_mut(repo) {
                Some(tab) => {
                    tab.refresh.defer_shared_refs();
                    self.load_due()
                }
                None => Task::none(),
            },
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
            Message::MenuBar(m) => self.on_menu_bar(m),
            Message::MenuCommand(command) => self.on_menu_command(command),
            Message::Tick => {
                self.tick = self.tick.wrapping_add(1);
                self.log.tick();
                if self
                    .flash
                    .as_ref()
                    .is_some_and(|f| f.expired(Instant::now()))
                {
                    self.flash = None;
                }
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
            Message::Opened(path, view, result) => self.on_repository_opened(path, view, result),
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
            Message::WindowOpened => {
                crate::platform::quit::guard();
                crate::platform::notify::install();
                stall::watch();
                self.install_menu_bar();
                Task::none()
            }
            Message::QuitRequested => self.request_quit(),
            Message::Restored(repos, active) => self.on_tabs_restored(repos, active),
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
            Message::RecentFoldersChecked(check, mut missing) => {
                if check == self.recent_folder_check && self.tabs.is_empty() {
                    missing.retain(|path| self.state.recent.contains(path));
                    self.missing_recent_folders = missing;
                }
                Task::none()
            }
            Message::WorktreesGone(gone, agents, failed) => {
                self.on_worktrees_gone(gone, agents, failed)
            }
            Message::Frame => Task::none(),
            Message::Picker(m) => self.on_picker(m),
            Message::Picked(Some(path)) => self.update(Message::Open(path)),
            Message::Picked(None) => self.restore_focus(),
            Message::Loaded(id, result) => self.on_loaded(id, result),
            Message::WorkLoaded(id, full, asked, result) => {
                self.work_loaded(id, full, asked, result)
            }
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
                let quoted = match role {
                    diff_view::Role::Request => self.request_diff_ready(id),
                    _ => Task::none(),
                };
                Task::batch([next, self.reveal_picked_file(id, role), quoted])
            }
            Message::AmendTextLoaded(id, message) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.commit.set_last_message(message);
                }
                Task::none()
            }
            Message::CloneProgress(p) => self.clone_progress(p),
            Message::CloneSearch(search) => self.on_clone_search(search),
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
                staged,
                untracked,
                fits,
            } => self.show_discard(repo, tracked, staged, untracked, fits),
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
            Message::WindowSize(size) => {
                self.splitters.set_window_size(size);
                Task::none()
            }
            Message::ShowChanges => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.show_code_view(diff_view::Role::Local);
                }
                self.focus_pane(Pane::Changes);
                self.show_first_change()
            }
            Message::FlashPressed => {
                self.flash = None;
                let log_shown = self.state.layout.show_command_log
                    && !self.active_tab().is_some_and(|tab| tab.terminal.visible());
                if log_shown {
                    Task::none()
                } else {
                    self.on_shortcut(Shortcut::ToggleLog)
                }
            }
            Message::Resize(divider, event) => {
                self.resize_divider(divider, event);
                Task::none()
            }
            Message::GitFinished { invocation, result } => {
                self.on_prompt_git_finished(invocation, result)
            }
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
        let wrap = diff_message(role);
        let Update { task, output } = tab.diff_mut(role).update(m);
        let task = task.map(wrap);
        match output {
            Some(o) => Task::batch([task, self.on_diff(role, o)]),
            None => task,
        }
    }

    /// Which list the refs panel shows (the same in every tab).
    pub(super) fn refs_mode(&self) -> worktrees::RefsMode {
        if self.state.layout.worktrees_view {
            worktrees::RefsMode::Worktrees
        } else {
            worktrees::RefsMode::Refs
        }
    }

    /// Opens an action menu where the mouse was last pressed. The prompt
    /// gives up focus so the menu's letter keys are not typed into it.
    pub(super) fn open_menu(&mut self, menu: context_menu::Menu<Message>) -> Task<Message> {
        let menu = self.name_editor_items(menu);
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
            && let Some(tab) = self.active_tab().filter(|tab| tab.terminal.visible())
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
                self.last_menu_at = self.menu.take().and_then(|menu| menu.at());
                self.menu_from_terminal = false;
                let action = self.update(m);
                Task::batch([self.restore_focus(), action])
            }
        }
    }

    fn on_shortcut(&mut self, k: Shortcut) -> Task<Message> {
        if let Some(menu) = &self.menu {
            return match k {
                Shortcut::Escape => self.close_menu(),
                Shortcut::Forget => {
                    let outcome = menu.remove_active();
                    self.on_menu_outcome(outcome)
                }
                Shortcut::MenuBar(i) if menu.bar().is_some() => self.open_bar_menu(i, true),
                // Everything else waits until the menu is closed.
                _ => Task::none(),
            };
        }
        // While a dialog is open only its keys apply.
        if self.dialog.is_some() {
            return match k {
                Shortcut::Quit => self.request_quit(),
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
                    let field = self.pointer.field_at_key();
                    if let Some(dialog) = self.dialog.as_mut() {
                        let focused = (0..dialog.fields.len())
                            .find(|i| dialog::field_id(*i).is_some_and(|id| field.is(id)));
                        dialog.set_focused(focused);
                    }
                    self.update(Message::Dialog(m))
                }
                // A dialog with a text box: ⇥ walks to it and back, ⌘⏎
                // confirms from inside it.
                Shortcut::Complete => {
                    let field = self.pointer.field_at_key();
                    let next = self
                        .dialog
                        .as_mut()
                        .filter(|d| d.area.is_some())
                        .and_then(|d| {
                            let focused = (0..d.fields.len())
                                .find(|i| dialog::field_id(*i).is_some_and(|id| field.is(id)));
                            d.set_focused(focused);
                            d.next_field()
                        });
                    next.map_or_else(Task::none, iced::widget::operation::focus)
                }
                Shortcut::Commit => {
                    let area = self.dialog.as_mut().filter(|d| d.area.is_some());
                    match area.and_then(Dialog::enter) {
                        Some(outcome) => self.on_dialog_outcome(outcome),
                        None => Task::none(),
                    }
                }
                _ => Task::none(),
            };
        }
        if self.settings_open {
            return match k {
                // Esc gives up a search before it closes Settings.
                Shortcut::Escape if !self.settings_page.search.is_empty() => {
                    self.settings_page.search.clear();
                    Task::none()
                }
                Shortcut::Settings | Shortcut::Escape => self.toggle_settings(),
                Shortcut::Quit => self.request_quit(),
                Shortcut::SelectTab(i) => match settings_view::Section::nth(i) {
                    Some(section) => self.show_settings_section(section),
                    None => Task::none(),
                },
                _ => Task::none(),
            };
        }
        // Nothing behind the window takes a shortcut.
        if self.new_session.is_some() {
            return match k {
                Shortcut::Settings => self.toggle_settings(),
                Shortcut::Quit => self.request_quit(),
                _ => Task::none(),
            };
        }
        match k {
            Shortcut::Open => self.open_picker(),
            Shortcut::Settings => self.toggle_settings(),
            Shortcut::MenuBar(i) => self.open_bar_menu(i, true),
            Shortcut::Forget => Task::none(),
            Shortcut::CycleTab { back } => self.cycle_tab(back),
            Shortcut::TabList => self.toggle_tab_list(),
            Shortcut::Undo => self.undo_steps(false, 1),
            Shortcut::Redo => self.undo_steps(true, 1),
            Shortcut::PrevTab | Shortcut::NextTab => {
                let n = self.projects().len();
                if n < 2 {
                    return Task::none();
                }
                let by = if k == Shortcut::PrevTab { n - 1 } else { 1 };
                self.select_project((self.active_project() + by) % n)
            }
            Shortcut::MoveTab { right } => {
                let from = self.active_project();
                let to = if right {
                    from + 1
                } else {
                    from.wrapping_sub(1)
                };
                self.move_project(from, to)
            }
            Shortcut::MoveOpenedTab { right } => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.shift_opened_tab(right);
                }
                Task::none()
            }
            Shortcut::CloseTab => self.close_tab(self.active),
            Shortcut::Refresh => self.refresh_active(),
            Shortcut::OpenInEditor => self.open_repo_in_editor(),
            Shortcut::SelectTab(i) => self.select_project(i),
            Shortcut::FocusPrompt => self.focus_prompt(),
            Shortcut::ToggleRefs => {
                self.state.layout.show_refs = !self.state.layout.show_refs;
                let id = self.active_tab().map(|t| t.repo.id());
                id.map_or_else(Task::none, |id| self.request_worktrees(id))
            }
            Shortcut::RefsMode => {
                let mode = if self.state.layout.show_refs {
                    self.refs_mode().toggled()
                } else {
                    // ⌘⇧B on a hidden panel shows the worktrees.
                    worktrees::RefsMode::Worktrees
                };
                self.update(Message::RefsMode(mode))
            }
            Shortcut::ToggleHistory => {
                if self
                    .active_tab()
                    .is_none_or(|tab| !tab.has_history_details())
                {
                    return Task::none();
                }
                self.state.layout.show_history = !self.state.layout.show_history;
                if self.history_search_shown() {
                    return self.history_search_reshown();
                }
                self.active_tab()
                    .filter(|tab| {
                        self.state.layout.show_history && tab.code_view == diff_view::Role::Commit
                    })
                    .map_or_else(Task::none, |tab| {
                        tab.history.restore_scroll().map(Message::History)
                    })
            }
            Shortcut::Requests => self.show_requests(),
            Shortcut::New => {
                self.menu_by_key = true;
                let open = self.open_new_menu();
                self.menu_by_key = false;
                open
            }
            // ⌘E opens/closes the working tree (swaps the main area mode).
            Shortcut::ToggleLocal => {
                let Some(tab) = self.active_tab() else {
                    return Task::none();
                };
                // Behind the Files tab too it goes to the working tree.
                let role = if !tab.files_in_front() && tab.code_view == diff_view::Role::Local {
                    diff_view::Role::Commit
                } else {
                    diff_view::Role::Local
                };
                self.update(Message::CodeView(role))
            }
            Shortcut::ToggleTerminal
            | Shortcut::MoveTerminal
            | Shortcut::NewTerminal
            | Shortcut::CycleTerminal { .. }
            | Shortcut::SplitTerminal
            | Shortcut::PaneTerminal { .. }
                if !self.terminal_accepts_input() =>
            {
                Task::none()
            }
            Shortcut::MoveTerminal => {
                if self.active_tab().is_some_and(|tab| tab.terminal.visible()) {
                    self.update(Message::Terminals(terminal::Message::Move))
                } else {
                    Task::none()
                }
            }
            Shortcut::NewTerminal => self.update(Message::Terminals(terminal::Message::New)),
            Shortcut::CycleTerminal { back } => match self.active_tab_mut() {
                Some(tab) if tab.terminal.visible() => tab.terminal.cycle(back),
                _ => Task::none(),
            },
            // Splits the shell on screen; with none, it opens one.
            Shortcut::SplitTerminal => match self.active_tab().map(|tab| tab.terminal.id()) {
                Some(Some(id)) if self.active_tab().is_some_and(|t| t.terminal.visible()) => {
                    self.update(Message::Terminals(terminal::Message::Split(id)))
                }
                Some(_) => self.open_terminal(),
                None => Task::none(),
            },
            Shortcut::PaneTerminal { back } => match self.active_tab_mut() {
                Some(tab) if tab.terminal.visible() => tab.terminal.step_pane(back),
                _ => Task::none(),
            },
            Shortcut::ToggleTerminal => {
                if self.active_tab().is_some_and(|tab| tab.terminal.visible()) {
                    self.hide_terminal()
                } else {
                    self.open_terminal()
                }
            }
            Shortcut::ToggleLog => {
                if self.active_tab().is_some_and(|tab| tab.terminal.visible()) {
                    let hide = self.hide_terminal();
                    self.state.layout.show_command_log = true;
                    return Task::batch([hide, self.log.restore_scroll().map(Message::Log)]);
                }
                self.state.layout.show_command_log = !self.state.layout.show_command_log;
                if self.state.layout.show_command_log {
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
                // Nothing else to cancel: an error waiting in the status
                // line is dismissed.
                self.flash = None;
                Task::none()
            }
            // The file viewer takes ⌘F itself (see `focus`); in the main window
            // it searches the history's files.
            Shortcut::FindInFile => self.find_in_history_shortcut(),
            Shortcut::FindInFiles => self.open_find_in_files(None),
            // Taken by the file viewer (see `focus`).
            Shortcut::BlameInViewer | Shortcut::Save | Shortcut::ReplaceInFile => Task::none(),
            Shortcut::Enter | Shortcut::FindMatch { .. } => Task::none(),
            Shortcut::CodeView(role) => self.update(Message::CodeView(role)),
            Shortcut::Copy => self.copy_diff_selection(),
            Shortcut::SelectAll => {
                // The diff or the working tree files being worked in: ⌘A
                // elsewhere selects nothing.
                match (self.focus, self.active_tab().and_then(RepoTab::git_view)) {
                    (Pane::Diff, Some(role)) => {
                        self.on_diff_message(role, diff_view::Message::SelectAll)
                    }
                    (Pane::Changes, Some(_)) => {
                        self.update(Message::Changes(changes::Message::MarkAll))
                    }
                    _ => Task::none(),
                }
            }
            Shortcut::Quit => self.request_quit(),
        }
    }

    // ------------------------------------------------------- subscriptions

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run_with(BusSubscription(self.bus.clone()), |bus| {
                tokio_stream::wrappers::BroadcastStream::new(bus.0.subscribe())
                    .filter_map(|e| async move { e.ok() })
                    .map(Message::Core)
            }),
            Subscription::run_with(
                agents::Socket {
                    path: self.agent_socket.clone(),
                    published: gf_agent::transport::published_dir(self.paths.data_dir()),
                    home: self.agent_home.clone(),
                },
                agents::events,
            ),
            event::listen_with(events::global_event),
            iced::system::theme_changes().map(Message::SystemTheme),
            window::open_events().map(|_| Message::WindowOpened),
            window::close_requests().map(|_| Message::QuitRequested),
            Subscription::run(quit::system_requests),
            Subscription::run(menu_bar::system_choices),
            Subscription::run(agent_notices::clicks),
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
        if self.state.layout.show_refs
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
        } else if self.flash.as_ref().is_some_and(|f| f.until.is_some()) {
            // Takes the result away on time.
            subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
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
        if let Some(every) = self.update_poll() {
            subs.push(iced::time::every(every).map(|_| Message::UpdatePoll));
        }
        if self.watches_limits() {
            let every = iced::time::every(Duration::from_secs(30));
            subs.push(every.map(|_| Message::LookAtLimits));
        }
        if self.tabs.iter().any(|tab| tab.terminal.agents_working()) {
            subs.push(iced::time::every(Duration::from_secs(2)).map(|_| Message::AgentQuiet));
        }
        if self.messages.any_waits() || self.agent_starts.any_pending() || self.roles_wait() {
            // An agent may come to rest without anything that tells the app.
            let every = iced::time::every(Duration::from_secs(2));
            subs.push(every.map(|_| Message::AgentMail(agent_messages::Message::Look)));
        }
        let now = Instant::now();
        if self.tabs.iter().any(|tab| tab.terminal.settling(now)) {
            subs.push(iced::time::every(Duration::from_millis(400)).map(|_| Message::TerminalJobs));
        }
        // Output is drawn as it comes; this catches a shell that printed
        // while its tab was behind and is now in front.
        if self
            .active_tab()
            .is_some_and(|tab| tab.terminal.needs_paint())
        {
            subs.push(iced::time::every(Duration::from_millis(16)).map(|_| Message::PaintTerminal));
        } else if self
            .active_tab()
            .is_some_and(|tab| tab.terminal.find_stale())
        {
            // The last output before a pause: its matches are counted once
            // it is their turn.
            subs.push(
                iced::time::every(Duration::from_millis(100)).map(|_| Message::PaintTerminal),
            );
        }
        Subscription::batch(subs)
    }
}

/// Identity for the event-bus subscription (there is only one bus).
struct BusSubscription(EventBus);

impl Hash for BusSubscription {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "gf-event-bus".hash(state);
    }
}
