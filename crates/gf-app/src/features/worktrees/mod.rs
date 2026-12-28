//! Worktrees view: the second mode of the refs panel (`REFS │ WORKTREES`,
//! ⌘⇧B). One card per working tree of the repository, for watching and
//! steering several trees at once (e.g. one per AI agent):
//!
//! ```text
//!  ● main                               CLEAN
//!      clean
//!      Bump version 2h
//! ───────────────────────────────────────
//!  ◉ feature/payment              EDITING 1m
//!      3 uncommitted · ⚠ 1 file also changed in main
//!      ⎇ main ← 4 unmerged · 2 new
//! ```
//!
//! The main tree stays on top; the linked ones scroll below a
//! line. They are not drawn as its branches: it need not be their base.
//!
//! The third line shows progress against the base. Selecting a card adds
//! the upstream. Hovering a card explains all of it, line by line
//! ([`details`]).
//!
//! - Name line: branch, lock, and one word for what the tree is up to
//!   ([`Phase`]: `CONFLICT`, `EDITING` for file or staging changes in the last
//!   2 minutes, `UNCOMMITTED`, `UNMERGED`, `MERGED`, `BEHIND`, `CLEAN`,
//!   `MISSING` / `ERROR`, or `REMOVING…` from the confirmation until git
//!   has deleted its folder, which can take seconds). `●`
//!   marks the tree this tab shows and a dim `◉` marks one open in another
//!   tab. The current tab's
//!   tree is also the selected card until another is picked, and again
//!   whenever the tab is opened from another tree.
//! - Changes: conflicts and uncommitted entries, and `⚠ N files also
//!   changed in <tree>` when another tree changed the same files since the
//!   two split (merging may conflict; see [`overlap`]).
//! - Upstream: commits to push / pull as `↑2 ↓1` (nothing when in sync or
//!   with no upstream; the details say which). The last commit
//!   is only in the details: on the card it crowded out the rest.
//!
//! Under these lines are the AI agents at work in the tree, each with what it
//! works on and what it does now ([`tree`]).
//!
//! The folder is shown (after the changes) only for a tree outside the
//! folder new worktrees go in: the branch tells trees apart. The
//! details show it; `y` copies it and `f` reveals it. `r` lists the tree's
//! past agent sessions to continue one ([`sessions`]). Every action but
//! starting an agent (the card's own button, or `s`) is in the right-click
//! menu (`.` from the keyboard), so the panel has no buttons
//! beyond `+` (and `prune` / `clean N` when they apply).
//!
//! Every line has a fixed height and the text is cut to the panel width, so
//! statuses coming and going never move anything. Only agents that come and
//! go make a card taller or shorter ([`tree`]). The order is stable: the
//! main tree first, then by name, until the linked trees' cards are
//! dragged into another order (like the tabs) or moved with ⇧↑ / ⇧↓. That order is kept per
//! repository (`[worktrees.order]` in the settings) and shared by its
//! tabs; new trees go after the ordered ones. Statuses are read in the background (see
//! [`State::request`]) only while the view is shown. A click on a tree open
//! in another tab (`◉`) switches to that tab, taking the list as it is
//! along ([`State::handoff`]) so nothing moves under the pointer. A click
//! on a tree no tab shows opens it in a new tab, like ⏎. A click on this
//! tab's own tree (or one gf cannot open) selects it and shows its branch's
//! history; the keyboard and right-click select without opening.
//! `c` compares it with the base, `m` merges it into
//! the base (in the tree that has the base checked out), `b` sets the base,
//! `e`/`t` open it in the IDE / a terminal, `d` removes it, `.` lists all.
//!
//! The base is per tree: the branch it came from (recorded by gf when it
//! makes the branch, else read from git, else guessed; see
//! `gf_git::WorktreeStatus::base`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gf_agent::history::{History, Record};
use gf_core::model::Oid;
use gf_git::{Repository, Worktree, WorktreeStatus};
use iced::widget::text::Wrapping;
use iced::widget::{Row, button, column, container, mouse_area, responsive, row, space};
use iced::{Alignment, Element, Length, Padding, Task};

use crate::feature::{Cx, Feature, Update};
use crate::features::context_menu::{self, Entry, Menu};
use crate::nav::{self, Key, Moved, Nav};
use crate::theme::{Tokens, style};
use crate::widgets::trailing::{self, trailing};
use crate::widgets::virtual_list::{SCROLLBAR, ScrollPos, columns, virtual_list_reorder};
use crate::widgets::{self, colored, format};

mod agents;
mod details;
mod overlap;
mod recap;
mod sessions;
mod tree;

pub use agents::{AgentCard, AgentState, CardSubagent};
pub use overlap::Overlap;
pub use recap::Recap;
pub use tree::Spot;

/// Scrollable id of the card list.
const LIST_ID: &str = "gf-worktrees";

/// How long a file or staging change keeps a dirty tree marked as editing.
const ACTIVE_FOR: Duration = Duration::from_secs(120);

/// Padding inside a card.
fn padding(t: &Tokens) -> Padding {
    t.pad(3.0, 6.0)
}

/// The gap below a card.
const GAP: f32 = 4.0;
/// Space between a card's columns (mark, text, badges).
const SPACING: f32 = 4.0;

/// Fixed line heights keep badges and drag targets aligned.
fn line_heights(t: &Tokens) -> (f32, f32) {
    let factor = if t.look.neutral_controls { 1.5 } else { 1.35 };
    ((t.font_size * factor).ceil(), (t.small() * factor).ceil())
}

/// A card without agents: three lines, its padding and the gap to the next
/// one ([`State::card_height`] has the rest).
fn row_height(t: &Tokens) -> f32 {
    let (big, small) = line_heights(t);
    big + 2.0 * small + 2.0 * padding(t).top + 2.0 + GAP
}

/// What a card's button asks for once the card is selected: its history
/// first, as a keyboard selection does; the start follows from the menu or
/// right away.
fn after_selecting(show: Option<String>, out: Option<Output>) -> Update<Message, Output> {
    match (show, out) {
        (Some(r), Some(Output::Menu { menu, .. })) => Update::output(Output::Menu {
            show: Some(r),
            menu,
        }),
        (_, Some(out)) => Update::output(out),
        (Some(r), None) => Update::output(Output::ShowRevision(r)),
        (None, None) => Update::none(),
    }
}

/// Reserve the same space on each row for the open-tab indicator.
fn gutter(t: &Tokens) -> f32 {
    t.char_width() * 1.5
}

/// The line between the main tree's card and the linked ones, as wide as
/// the cards.
fn divider<'a>(t: &Tokens) -> Element<'a, Message> {
    let color = t.border;
    let rule = container(space())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| container::background(color));
    container(rule)
        .padding(Padding {
            top: GAP,
            right: SCROLLBAR,
            bottom: 2.0 * GAP,
            left: 0.0,
        })
        .into()
}

/// Width of a column against the text's size.
fn column_ratio(t: &Tokens) -> f32 {
    if t.look.ui_font { 0.56 } else { 0.61 }
}

/// Small-size columns a card line has for text and badges when the list
/// is `width` wide.
fn line_columns(t: &Tokens, width: f32) -> usize {
    let inner = width - SCROLLBAR - 2.0 * padding(t).left - 2.0 - gutter(t) - SPACING;
    // A letter of the proportional font is narrower on average; a line of
    // wide ones is clipped at the card's edge.
    let col = t.small() * column_ratio(t);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (inner / col).floor().max(8.0) as usize;
    n
}

/// Which list the refs panel shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RefsMode {
    #[default]
    Refs,
    Worktrees,
}

impl RefsMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Refs => Self::Worktrees,
            Self::Worktrees => Self::Refs,
        }
    }
}

/// One working tree and what was last read about it.
#[derive(Debug, Clone)]
pub struct Card {
    pub tree: Worktree,
    /// The repository's own working tree (the first one git lists).
    pub main: bool,
    pub status: Option<WorktreeStatus>,
    /// When the last successful status was observed and when its dirty entries
    /// last changed within a continuous run of observations.
    observed_at: Option<SystemTime>,
    dirty_changed_at: Option<SystemTime>,
    /// Why the status could not be read.
    pub error: Option<String>,
    /// The folder with symlinks resolved (read in the background), to
    /// match it with the tabs, which keep resolved paths.
    pub real: Option<PathBuf>,
    /// When the tree was made (read in the background): agent sessions
    /// from before ran in another tree that had the same folder.
    born: Option<SystemTime>,
    /// A gf tab shows this tree.
    pub in_tab: bool,
    /// The tab this view belongs to shows this tree.
    pub current: bool,
    /// Files this tree's work shares with other trees' (worked out once
    /// the statuses are read, see [`overlap::find`]).
    pub overlap: Option<Overlap>,
    /// Another tree here merges into this one's branch. Only the details
    /// say so: as a tag it would read as a state of this tree.
    is_base: bool,
    /// Being removed: shown as such and offering nothing until git is done
    /// (deleting a large folder takes seconds).
    pub removing: bool,
}

impl Card {
    /// Whether `folder` is the tree's own.
    fn is_at(&self, folder: &Path) -> bool {
        self.tree.path == folder || self.real.as_deref() == Some(folder)
    }

    fn observe_status(&mut self, status: WorktreeStatus, now: SystemTime) {
        let continuous = self
            .observed_at
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|gap| gap < ACTIVE_FOR);
        if !continuous || status.is_clean() {
            self.dirty_changed_at = None;
        } else if self
            .status
            .as_ref()
            .is_some_and(|previous| previous.dirty_fingerprint != status.dirty_fingerprint)
        {
            self.dirty_changed_at = Some(now);
        }
        self.status = Some(status);
        self.observed_at = Some(now);
    }

    fn activity_age(&self, now: SystemTime) -> Option<Duration> {
        let file_activity = self.status.as_ref().and_then(|s| s.last_activity);
        [file_activity, self.dirty_changed_at]
            .into_iter()
            .flatten()
            .filter_map(|at| now.duration_since(at).ok())
            .min()
    }

    fn name(&self) -> String {
        self.tree.branch.clone().unwrap_or_else(|| {
            self.tree.head.as_ref().map_or_else(
                || "(bare)".to_owned(),
                |h| format!("{} (detached)", h.short()),
            )
        })
    }

    /// The tree's folder exists and has a working tree to read.
    fn readable(&self) -> bool {
        !self.tree.prunable && !self.tree.bare && !self.removing
    }

    /// Ready to go: merged into the base, nothing uncommitted, not locked.
    fn finished(&self) -> bool {
        !self.main
            && !self.current
            && !self.removing
            && !self.tree.locked
            && self.readable()
            && self
                .status
                .as_ref()
                .is_some_and(|s| s.is_clean() && s.merged())
    }
}

/// What the remove dialog needs to know about a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub path: PathBuf,
    /// Branch, or `abc1234 (detached)`.
    pub name: String,
    /// Not on a branch: commits made there are kept by no branch.
    pub detached: bool,
    /// Uncommitted entries, when known.
    pub changed: Option<usize>,
}

#[derive(Debug, Default)]
pub struct State {
    /// In display order: the main tree, then as in `order`, then by name.
    cards: Vec<Card>,
    /// The order the user put the cards in (worktree folders), empty until
    /// they move one. Kept by the app, per repository.
    order: Vec<PathBuf>,
    /// The folder new worktrees go in; trees elsewhere say where they are.
    home: PathBuf,
    /// The branch work goes into, as last read.
    base: Option<String>,
    selected: Option<PathBuf>,
    /// What of the selected card the keys act on.
    spot: Spot,
    /// The trees whose card shows all of its agents.
    unfolded: HashSet<PathBuf>,
    scroll: ScrollPos,
    /// Id of the latest status read; older results are dropped.
    request: u64,
    loading: bool,
    /// Folders gf tabs show, and the one of this view's tab.
    tabs: Vec<PathBuf>,
    here: PathBuf,
    /// Trees being removed (see [`State::start_removing`]); kept apart from
    /// the cards so a refresh during the removal keeps them marked.
    removing: Vec<PathBuf>,
    /// AI agents in gf's shells, and those of each card (worked out when
    /// either changes, not while drawing).
    agents: Vec<AgentCard>,
    on_cards: HashMap<PathBuf, agents::OnCard>,
    /// The agents a card can start (connected in Settings → AGENTS): each
    /// card gets a button that starts one there.
    starters: Vec<&'static str>,
    /// The agent sessions seen, and those of each card's tree (worked out
    /// when either changes).
    history: Arc<History>,
    /// Those the agents ran outside gf.
    outside: Arc<Vec<Record>>,
    sessions: HashMap<PathBuf, Vec<sessions::Past>>,
    /// Folders below a tree's own that sessions ran in and that are still
    /// there (looked up in the background).
    session_folders: HashSet<PathBuf>,
}

/// Statuses read in the background, for [`Message::Loaded`].
#[derive(Debug, Clone)]
pub struct Loaded {
    request: u64,
    base: Option<String>,
    statuses: Vec<LoadedStatus>,
    session_folders: HashSet<PathBuf>,
}

#[derive(Debug, Clone)]
struct LoadedStatus {
    path: PathBuf,
    status: Result<WorktreeStatus, String>,
    real: Option<PathBuf>,
    born: Option<SystemTime>,
    overlap: Option<Overlap>,
}

/// When the tree at `path` was made: `git worktree add`, `clone` and `init`
/// write its `.git` once.
fn made_at(path: &Path) -> Option<SystemTime> {
    let git = std::fs::metadata(path.join(".git")).ok()?;
    git.created().or_else(|_| git.modified()).ok()
}

/// Those of `folders` that exist.
fn still_there(mut folders: HashSet<PathBuf>) -> HashSet<PathBuf> {
    folders.retain(|folder| folder.is_dir());
    folders
}

#[derive(Debug, Clone)]
pub enum Message {
    /// A click on a card: switches to its tab when another tab shows it,
    /// opens it in a new tab when none does, and selects this tab's own.
    Click(PathBuf),
    /// Keyboard selection (never counts as a click).
    Select(PathBuf),
    /// Right-click on a card: select it and open its menu.
    RightClick(PathBuf),
    /// Keyboard selection of something under a card (never [`Spot::Card`]).
    Pick(PathBuf, Spot),
    /// A click on an agent of a card: goes to its shell.
    Agent(u64),
    /// Right-click on an agent: pick it and open its menu.
    AgentMenuAt(PathBuf, u64),
    /// The button that copies the name of an agent.
    CopyName(PathBuf, u64),
    /// Show all agents of the card, or only the first ones again.
    Unfold(PathBuf),
    /// Action on the selected card or its picked agent (keys, menu).
    Act(Action),
    /// The card's agent button: select the card, then start an agent.
    StartAgentAt(PathBuf),
    /// The card's `▾`: select the card, then the menu of its past sessions.
    SessionsAt(PathBuf),
    /// Continue a session of agent `key` in the tree at `path`.
    Resume {
        path: PathBuf,
        key: &'static str,
        session: String,
    },
    /// Take a session off the tree's list (asked first).
    ForgetSession {
        path: PathBuf,
        key: &'static str,
        session: String,
    },
    /// The card at `from` was dragged (or moved with ⇧↑ / ⇧↓) to `to`.
    Moved(usize, usize),
    /// `.`: the menu of the selected card.
    OpenActions,
    New,
    Prune,
    Cleanup,
    /// `«`: hide the panel.
    Collapse,
    Scrolled(ScrollPos),
    Loaded(Box<Loaded>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Compare,
    /// Show only its branch's work: the commits made on its own line.
    WorkHistory,
    Editor,
    Terminal,
    Reveal,
    CopyPath,
    Lock,
    Unlock,
    Remove,
    /// Merge its branch into its base, in the tree that has the base.
    Merge,
    /// Choose the branch it goes back into.
    SetBase,
    /// Bring in the commits its base has and it lacks.
    Update,
    /// Go to the shell of the AI agent working in it: the picked one, else
    /// the most pressing.
    Agent,
    /// Copy the name other agents write to that agent by.
    CopyName,
    /// Show what that agent's last turn changed.
    AgentTurn,
    /// Start an AI agent in the tree: this one, or (`None`) the only one
    /// connected, else a menu of them.
    StartAgent(Option<&'static str>),
    /// The start menu with its past agent sessions, to continue one.
    Sessions,
}

/// Requests to the app. Removing and locking are confirmed there.
#[derive(Debug, Clone)]
pub enum Output {
    /// Show this revision's history (full ref name or commit id).
    ShowRevision(String),
    OpenRepo(PathBuf),
    /// Go to the tab that shows the tree at `path` (`real`: resolved).
    SwitchTab {
        path: PathBuf,
        real: Option<PathBuf>,
    },
    /// The work done in a tree: its commits since it left the base.
    Compare {
        from: Oid,
        to: Oid,
        count: usize,
    },
    /// Show the work of this local branch (short name): the commits it
    /// made on its own line.
    WorkHistory(String),
    Editor(PathBuf),
    Terminal(PathBuf),
    /// Show this shell: the AI agent working in the tree runs there.
    Agent(u64),
    /// Start agent `key` in a new shell of the tree at `path` (its tab,
    /// opened first when there is none).
    StartAgent {
        path: PathBuf,
        key: &'static str,
    },
    /// Continue `session` of agent `key` in the tree at `path`, or show the
    /// shell it still runs in.
    ResumeAgent {
        path: PathBuf,
        key: &'static str,
        session: String,
    },
    /// Take `session` of agent `key` off the list of the tree at `path`.
    ForgetSession {
        path: PathBuf,
        key: &'static str,
        session: String,
    },
    /// Show what the agent (its provider's key) changed in its last turn:
    /// the working tree from `from` to `to`.
    AgentTurn {
        agent: &'static str,
        from: Oid,
        to: Oid,
    },
    Reveal(PathBuf),
    Copy(PathBuf),
    /// Copy an agent's name.
    CopyName(String),
    /// It has none: say why.
    Unnamed(&'static str),
    Lock(PathBuf, bool),
    Remove(Removal),
    /// Merge `branch` into `base`, checked out in the tree at `into`
    /// (`real`: that folder resolved, to find its tab). `from`: the tree
    /// `branch` is checked out in, when it can be removed afterwards.
    Merge {
        branch: String,
        base: String,
        into: PathBuf,
        real: Option<PathBuf>,
        count: u32,
        from: Option<PathBuf>,
    },
    /// Bring the `behind` commits of `base` into `branch`, checked out in
    /// the tree at `tree` (`real`: resolved, to find its tab).
    Update {
        branch: String,
        base: String,
        tree: PathBuf,
        real: Option<PathBuf>,
        behind: u32,
    },
    /// Ask which branch `branch` goes back into; `base` is the current one.
    SetBase {
        branch: String,
        base: Option<String>,
        guessed: bool,
    },
    /// Trees merged into `base`, with their branches.
    Cleanup {
        base: String,
        trees: Vec<(PathBuf, Option<String>)>,
    },
    Prune,
    New,
    /// Hide the refs panel (⌘B).
    Collapse,
    /// The cards were put in this order (worktree folders): remember it for
    /// the repository and show it in its other tabs.
    Reordered(Vec<PathBuf>),
    /// A card's menu; `show` is the history to show first (the card was
    /// just selected by the right-click).
    Menu {
        show: Option<String>,
        menu: Menu<Message>,
    },
}

/// The list as one tab's view shows it, for the tab a click switches to
/// (see [`State::take_over`]).
#[derive(Debug, Clone)]
pub struct Handoff {
    cards: Vec<Card>,
    order: Vec<PathBuf>,
    base: Option<String>,
    scroll: ScrollPos,
    unfolded: HashSet<PathBuf>,
    session_folders: HashSet<PathBuf>,
}

impl State {
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    #[cfg(test)]
    pub fn scroll(&self) -> ScrollPos {
        self.scroll
    }

    /// The branch work goes into, as last read.
    pub fn base(&self) -> Option<&str> {
        self.base.as_deref()
    }

    pub fn selected(&self) -> Option<&Card> {
        let sel = self.selected.as_ref()?;
        self.cards.iter().find(|c| &c.tree.path == sel)
    }

    /// Takes the repository's worktree list (from a refresh), keeping what
    /// was read about trees that are still there.
    pub fn set_worktrees(&mut self, list: &[Worktree]) {
        let mut changed = self.cards.len() != list.len();
        let mut old: std::collections::HashMap<PathBuf, Card> = self
            .cards
            .drain(..)
            .map(|c| (c.tree.path.clone(), c))
            .collect();
        self.cards = list
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let mut prev = old.remove(&w.path);
                changed |= prev.as_ref().is_none_or(|c| c.tree != *w);
                Card {
                    tree: w.clone(),
                    main: i == 0,
                    status: prev.as_mut().and_then(|c| c.status.take()),
                    observed_at: prev.as_ref().and_then(|c| c.observed_at),
                    dirty_changed_at: prev.as_ref().and_then(|c| c.dirty_changed_at),
                    error: prev.as_mut().and_then(|c| c.error.take()),
                    overlap: prev.as_mut().and_then(|c| c.overlap.take()),
                    born: prev.as_ref().and_then(|c| c.born),
                    real: prev.and_then(|c| c.real),
                    in_tab: false,
                    current: false,
                    is_base: false,
                    removing: self.removing.contains(&w.path),
                }
            })
            .collect();
        // What ran below a removed tree would fall to the tree around it.
        self.session_folders.retain(|folder| {
            !old.values()
                .flat_map(|c| std::iter::once(&c.tree.path).chain(&c.real))
                .any(|gone| folder.starts_with(gone))
        });
        if changed {
            // A pending result may still name a removed or renamed worktree.
            self.request += 1;
            self.loading = false;
            for card in &mut self.cards {
                card.overlap = None;
            }
        }
        self.sort();
        self.mark_bases();
        self.mark_tabs();
        self.on_cards = agents::assign(&self.cards, &self.agents);
        self.place_sessions();
        if self
            .selected
            .as_ref()
            .is_some_and(|s| !self.cards.iter().any(|c| &c.tree.path == s))
        {
            self.selected = None;
        }
        self.settle_spot();
    }

    /// Takes the order the user put the cards in (from the settings, or
    /// another tab on the repository), and shows the cards so.
    pub fn set_order(&mut self, order: Vec<PathBuf>) {
        if order != self.order {
            self.order = order;
            self.sort();
        }
    }

    /// Takes the folder new worktrees go in.
    pub fn set_home(&mut self, home: PathBuf) {
        self.home = home;
    }

    /// Where a linked tree outside [`Self::set_home`]'s folder is, short:
    /// from the main tree when inside it, else the end of a long path (the
    /// details have it whole).
    fn elsewhere(&self, c: &Card) -> Option<String> {
        let inside = |p: &Path| p.starts_with(&self.home);
        if c.main || inside(&c.tree.path) || c.real.as_deref().is_some_and(inside) {
            return None;
        }
        let path = &c.tree.path;
        let main = self.cards.iter().find(|c| c.main);
        if let Some(rel) = main.and_then(|m| path.strip_prefix(&m.tree.path).ok()) {
            return Some(format::repo_path(rel));
        }
        let whole = format::tilde(path);
        let shown = Path::new(&whole);
        let n = shown.components().count();
        if n <= 3 {
            return Some(whole);
        }
        let end: PathBuf = shown.components().skip(n - 2).collect();
        Some(format!("…/{}", format::repo_path(&end)))
    }

    /// How many cards at the top stay there: the main tree's.
    fn pinned(&self) -> usize {
        usize::from(self.cards.first().is_some_and(|c| c.main))
    }

    /// Puts the cards in display order: the main tree, then those the user
    /// ordered as they put them, then by name.
    fn sort(&mut self) {
        let order = &self.order;
        let rank = |c: &Card| order.iter().position(|p| *p == c.tree.path);
        self.cards.sort_by(|a, b| {
            b.main
                .cmp(&a.main)
                .then_with(|| match (rank(a), rank(b)) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a.name().to_lowercase().cmp(&b.name().to_lowercase()),
                })
                .then_with(|| a.tree.path.cmp(&b.tree.path))
        });
    }

    /// Moves the card at `from` to `to` and remembers the order; the
    /// order to save, `None` when nothing moved. The main tree stays first.
    fn move_card(&mut self, from: usize, to: usize) -> Option<Vec<PathBuf>> {
        let n = self.cards.len();
        if from >= n || to >= n || from == to || from.min(to) < self.pinned() {
            return None;
        }
        let card = self.cards.remove(from);
        self.cards.insert(to, card);
        self.order = self.cards.iter().map(|c| c.tree.path.clone()).collect();
        Some(self.order.clone())
    }

    /// Marks `paths` as being removed at once, so the panel answers the
    /// confirmation before git has deleted the folders.
    pub fn start_removing(&mut self, paths: &[PathBuf]) {
        for p in paths {
            if !self.removing.contains(p) {
                self.removing.push(p.clone());
            }
        }
        for c in &mut self.cards {
            c.removing |= paths.contains(&c.tree.path);
        }
    }

    /// The removal of `paths` ended: the trees `gone` says were deleted
    /// leave the list now (the refresh that follows confirms it), the
    /// others are shown as before.
    pub fn finish_removing(&mut self, paths: &[PathBuf], gone: impl Fn(&Path) -> bool) {
        self.removing.retain(|p| !paths.contains(p));
        let before = self.cards.len();
        self.cards
            .retain(|c| !(paths.contains(&c.tree.path) && gone(&c.tree.path)));
        for c in &mut self.cards {
            if paths.contains(&c.tree.path) {
                c.removing = false;
            }
        }
        if self.cards.len() != before {
            self.mark_bases();
            // A pending status read may still name a removed tree.
            self.request += 1;
            self.loading = false;
            if self
                .selected
                .as_ref()
                .is_some_and(|s| !self.cards.iter().any(|c| &c.tree.path == s))
            {
                self.selected = None;
                self.mark_tabs();
            }
        }
    }

    /// Marks the trees whose branch others here merge into. Bases are per
    /// tree, so there may be several.
    fn mark_bases(&mut self) {
        let bases: Vec<(PathBuf, String)> = self
            .cards
            .iter()
            .filter(|c| c.readable())
            .filter_map(|c| Some((c.tree.path.clone(), c.status.as_ref()?.base.clone()?)))
            .collect();
        for c in &mut self.cards {
            c.is_base = bases
                .iter()
                .any(|(path, base)| *path != c.tree.path && c.tree.branch.as_ref() == Some(base));
        }
    }

    /// The folders gf tabs show (resolved paths) and `here`, the one of the
    /// tab this view belongs to.
    pub fn set_tabs(&mut self, open: Vec<PathBuf>, here: PathBuf) {
        self.tabs = open;
        self.here = here;
        self.mark_tabs();
    }

    fn mark_tabs(&mut self) {
        for c in &mut self.cards {
            // A tab may show the folder as git names it or resolved.
            let is = |p: &PathBuf| *p == c.tree.path || c.real.as_ref() == Some(p);
            c.in_tab = self.tabs.iter().any(is);
            c.current = is(&self.here);
        }
        // With nothing picked, the tree this tab shows is the one marked.
        if self.selected.is_none() {
            self.selected = self
                .cards
                .iter()
                .find(|c| c.current)
                .map(|c| c.tree.path.clone());
        }
    }

    /// The list as this view shows it: the trees of every tab on the
    /// repository are the same, and this view's were read last.
    pub fn handoff(&self) -> Handoff {
        Handoff {
            cards: self.cards.clone(),
            order: self.order.clone(),
            base: self.base.clone(),
            scroll: self.scroll,
            unfolded: self.unfolded.clone(),
            session_folders: self.session_folders.clone(),
        }
    }

    /// Shows the list as another tab's view did (statuses, scroll), marking
    /// this tab's tree, so switching from a card moves nothing on screen.
    /// The task puts the list at the same scroll offset.
    pub fn take_over<M: Send + 'static>(&mut self, from: Handoff) -> Task<M> {
        self.cards = from.cards;
        self.order = from.order;
        self.base = from.base;
        self.scroll = from.scroll;
        self.unfolded = from.unfolded;
        self.session_folders = from.session_folders;
        self.on_cards = agents::assign(&self.cards, &self.agents);
        self.select_here();
        nav::scroll_y(LIST_ID, self.scroll.offset)
    }

    /// Drops the selection so the tree this tab shows is marked again
    /// (when the tab is opened or switched to from another tree).
    pub fn select_here(&mut self) {
        self.selected = None;
        self.spot = Spot::Card;
        self.mark_tabs();
    }

    /// Reads every tree's status in the background. A read already running
    /// is left to finish: its result is current enough, and the next
    /// refresh or poll comes soon.
    pub fn request(&mut self, repo: &Repository) -> Task<Message> {
        if self.loading {
            return Task::none();
        }
        let (paths, (names, branches)): (Vec<_>, (Vec<_>, Vec<_>)) = self
            .cards
            .iter()
            .filter(|c| c.readable())
            .map(|c| (c.tree.path.clone(), (c.name(), c.tree.branch.clone())))
            .unzip();
        if paths.is_empty() {
            return Task::none();
        }
        self.loading = true;
        self.request += 1;
        let request = self.request;
        let repo = repo.clone();
        let below = self.folders_below();
        Task::perform(
            async move {
                let below = tokio::task::spawn_blocking(move || still_there(below));
                let resolve = {
                    let paths = paths.clone();
                    tokio::task::spawn_blocking(move || {
                        paths
                            .iter()
                            .map(|p| (crate::platform::canonicalize(p), made_at(p)))
                            .collect::<Vec<_>>()
                    })
                };
                let base = repo.default_base().await.ok().flatten();
                let reads = paths.iter().map(|p| {
                    let (repo, base) = (&repo, base.as_deref());
                    async move {
                        repo.worktree_status(p, base)
                            .await
                            .map_err(|e| e.to_string())
                    }
                });
                let statuses = iced::futures::future::join_all(reads).await;
                let trees = paths
                    .into_iter()
                    .zip(names)
                    .zip(branches)
                    .zip(statuses)
                    .map(|(((path, name), branch), status)| overlap::Tree {
                        path,
                        name,
                        branch,
                        status,
                    })
                    .collect();
                let (trees, overlaps) = overlap::find(&repo, trees).await;
                let mut folders = resolve.await.unwrap_or_default().into_iter();
                Loaded {
                    request,
                    base,
                    session_folders: below.await.unwrap_or_default(),
                    statuses: trees
                        .into_iter()
                        .zip(overlaps)
                        .map(|(tree, overlap)| {
                            let (real, born) = folders.next().unwrap_or_default();
                            LoadedStatus {
                                path: tree.path,
                                status: tree.status,
                                real,
                                born,
                                overlap,
                            }
                        })
                        .collect(),
                }
            },
            |l| Message::Loaded(Box::new(l)),
        )
    }

    fn loaded(&mut self, l: Loaded, now: SystemTime) {
        if l.request != self.request {
            return;
        }
        self.loading = false;
        self.base = l.base;
        self.session_folders = l.session_folders;
        for loaded in l.statuses {
            if let Some(c) = self.cards.iter_mut().find(|c| c.tree.path == loaded.path) {
                match loaded.status {
                    Ok(s) => {
                        c.observe_status(s, now);
                        c.error = None;
                    }
                    Err(e) => {
                        c.status = None;
                        c.observed_at = None;
                        c.dirty_changed_at = None;
                        c.error = Some(e);
                    }
                }
                c.overlap = loaded.overlap;
                if loaded.real.is_some() {
                    c.real = loaded.real;
                }
                c.born = loaded.born;
            }
        }
        self.mark_bases();
        self.mark_tabs();
        // Resolved folders may now hold agents.
        self.on_cards = agents::assign(&self.cards, &self.agents);
        self.settle_spot();
        self.place_sessions();
    }

    /// The session last used in a tree no agent works in: what the user
    /// left there. `None` when it has no name to show, or ran before the
    /// tree was made: a new worktree often gets the folder of an old one.
    /// Sessions whose folder is gone are passed over: they may have run in
    /// a removed worktree inside this one.
    fn last_session(&self, c: &Card) -> Option<&sessions::Past> {
        if c.removing || self.on_cards.contains_key(&c.tree.path) {
            return None;
        }
        let born = c.born?;
        self.sessions_in(&c.tree.path)
            .iter()
            .find(|past| {
                let cwd = &past.record.cwd;
                c.is_at(cwd) || self.session_folders.contains(cwd)
            })
            .filter(|past| past.title().is_some() && past.used() >= born)
    }

    /// The folders below their tree's own that the listed sessions ran in.
    fn folders_below(&self) -> HashSet<PathBuf> {
        self.cards
            .iter()
            .flat_map(|c| {
                self.sessions_in(&c.tree.path)
                    .iter()
                    .map(|past| &past.record.cwd)
                    .filter(|cwd| !c.is_at(cwd))
            })
            .cloned()
            .collect()
    }

    /// Takes the agents a card can start. Returns whether that changed.
    pub fn set_starters(&mut self, keys: Vec<&'static str>) -> bool {
        if keys == self.starters {
            return false;
        }
        self.starters = keys;
        self.place_sessions();
        true
    }

    /// Takes the agent sessions seen so far, and those found `outside` gf.
    pub fn set_sessions(&mut self, history: &Arc<History>, outside: &Arc<Vec<Record>>) {
        if !Arc::ptr_eq(&self.history, history) || !Arc::ptr_eq(&self.outside, outside) {
            self.history = Arc::clone(history);
            self.outside = Arc::clone(outside);
            self.place_sessions();
        }
    }

    fn place_sessions(&mut self) {
        self.sessions = sessions::assign(&self.cards, &self.history, &self.outside, &self.starters);
    }

    /// The past agent sessions of the tree at `path`, the latest first.
    fn sessions_in(&self, path: &Path) -> &[sessions::Past] {
        self.sessions.get(path).map_or(&[], Vec::as_slice)
    }

    /// The start menu of the tree at `path` while it has sessions.
    pub fn sessions_menu(&self, path: &Path) -> Option<Menu<Message>> {
        let card = self.card_at(path)?;
        (!self.sessions_in(path).is_empty()).then(|| self.start_menu(card.name(), path))
    }

    /// The menu of the agents a card can start, each by its number, and
    /// the sessions that can go on.
    fn start_menu(&self, title: String, path: &Path) -> Menu<Message> {
        let past = self.sessions_in(path);
        let mut entries: Vec<_> = self
            .starters
            .iter()
            .zip('1'..='9')
            .map(|(&key, n)| {
                let (badge, name) =
                    gf_agent::provider::find(key).map_or((key, key), |p| (p.badge, p.name));
                Entry::item(
                    n,
                    badge,
                    format!("{name} in a new shell of this worktree"),
                    Message::Act(Action::StartAgent(Some(key))),
                )
                .logo(key)
            })
            .collect();
        entries.extend(sessions::recent(path, past, entries.len()));
        Menu {
            title: format!("Start agent in {title}"),
            entries,
        }
    }

    /// Takes the AI agents in gf's shells. Returns whether a card changed.
    pub fn set_agents(&mut self, agents: Vec<AgentCard>) -> bool {
        if agents == self.agents {
            return false;
        }
        self.agents = agents;
        self.on_cards = agents::assign(&self.cards, &self.agents);
        self.settle_spot();
        true
    }

    /// The most pressing agent in the tree at `path` (for the UI tests,
    /// which run shells and so are Unix-only).
    #[cfg(all(test, unix))]
    pub fn agent_on(&self, path: &Path) -> Option<&AgentCard> {
        self.on_cards.get(path).map(agents::OnCard::main)
    }

    fn card_at(&self, path: &Path) -> Option<&Card> {
        self.cards.iter().find(|c| c.tree.path == path)
    }

    /// The branch (or commit) of the tree that holds `folder`.
    pub fn tree_name(&self, folder: &Path) -> Option<String> {
        self.tree_holding(folder).map(|(_, name)| name)
    }

    /// The branch of the tree that holds `folder`, and how deep that tree
    /// is, to choose between repositories that nest.
    pub fn tree_holding(&self, folder: &Path) -> Option<(usize, String)> {
        agents::holder(&self.cards, folder).map(|(depth, card)| (depth, card.name()))
    }

    /// The shells of the agents working in the tree at `path`.
    pub fn agent_shells(&self, path: &Path) -> Vec<u64> {
        self.agents_on(path).iter().map(|a| a.shell).collect()
    }

    fn index_of(&self, path: &Path) -> Option<usize> {
        self.cards.iter().position(|c| c.tree.path == path)
    }

    /// What selecting a card shows: its branch's history.
    fn show(card: &Card) -> Option<String> {
        match (&card.tree.branch, &card.tree.head) {
            (Some(b), _) => Some(format!("refs/heads/{b}")),
            (None, Some(h)) => Some(h.to_string()),
            (None, None) => None,
        }
    }

    /// Selects the card at `path`; the history to show when it changed.
    fn select(&mut self, path: PathBuf) -> Option<String> {
        self.spot = Spot::Card;
        if self.selected.as_ref() == Some(&path) {
            return None;
        }
        self.selected = Some(path);
        self.selected().and_then(Self::show)
    }

    /// Where a click on the card at `path` goes: the tab that shows it,
    /// or a new tab when none does. `None` for this tab's own tree and for
    /// trees gf cannot open (missing, bare, being removed).
    fn click_target(&self, path: &Path) -> Option<Output> {
        let i = self.index_of(path)?;
        let card = &self.cards[i];
        if card.current || card.removing {
            return None;
        }
        if card.in_tab {
            return Some(Output::SwitchTab {
                path: card.tree.path.clone(),
                real: card.real.clone(),
            });
        }
        card.readable()
            .then(|| Output::OpenRepo(card.tree.path.clone()))
    }

    fn output_for(&self, action: Action) -> Option<Output> {
        let card = self.selected()?;
        if card.removing {
            return None;
        }
        let path = card.tree.path.clone();
        let readable = card.readable();
        Some(match action {
            Action::Open if !card.current && readable => Output::OpenRepo(path),
            Action::Compare => {
                let s = card.status.as_ref()?;
                let to = s
                    .last_commit
                    .as_ref()
                    .map(|c| c.id.clone())
                    .or_else(|| card.tree.head.clone())?;
                Output::Compare {
                    from: s.merge_base.clone().filter(|_| s.ahead_of_base > 0)?,
                    to,
                    count: usize::try_from(s.ahead_of_base).unwrap_or(usize::MAX),
                }
            }
            // A detached tree has no branch to show the work of.
            Action::WorkHistory => Output::WorkHistory(card.tree.branch.clone()?),
            Action::Editor if readable => Output::Editor(path),
            Action::Terminal if readable => Output::Terminal(path),
            Action::Agent => Output::Agent(self.agent_here()?.shell),
            Action::CopyName => {
                let agent = self.agent_here()?;
                match &agent.address {
                    Some(address) => Output::CopyName(address.clone()),
                    None => Output::Unnamed(agent.unnamed()),
                }
            }
            Action::StartAgent(_) if !readable || self.starters.is_empty() => return None,
            Action::StartAgent(Some(key)) => Output::StartAgent { path, key },
            Action::StartAgent(None) => match self.starters.as_slice() {
                [key] => Output::StartAgent { path, key },
                _ => Output::Menu {
                    show: None,
                    menu: self.start_menu(card.name(), &path),
                },
            },
            Action::Sessions if !readable => return None,
            Action::Sessions => Output::Menu {
                show: None,
                menu: self.sessions_menu(&path)?,
            },
            Action::AgentTurn => {
                let agent = self.agent_here()?;
                let (from, to) = agent.turn.clone()?;
                Output::AgentTurn {
                    agent: agent.key,
                    from,
                    to,
                }
            }
            Action::Reveal if readable => Output::Reveal(path),
            Action::CopyPath => Output::Copy(path),
            Action::Lock if !card.main && !card.tree.locked => Output::Lock(path, true),
            Action::Unlock if card.tree.locked => Output::Lock(path, false),
            // A tree whose folder is gone is forgotten, not removed.
            Action::Remove if card.tree.prunable && !card.tree.locked => Output::Prune,
            Action::Merge => {
                let branch = card.tree.branch.clone()?;
                let s = card.status.as_ref()?;
                // Squashed in already: merging again brings nothing.
                let base = s
                    .base
                    .clone()
                    .filter(|_| s.ahead_of_base > 0 && !s.merged())?;
                let into = self.tree_of(&base)?;
                Output::Merge {
                    branch,
                    base,
                    into: into.tree.path.clone(),
                    real: into.real.clone(),
                    count: s.ahead_of_base,
                    from: (!card.main && !card.tree.locked).then(|| path.clone()),
                }
            }
            Action::Update if readable => {
                let branch = card.tree.branch.clone()?;
                let s = card.status.as_ref()?;
                let base = s
                    .base
                    .clone()
                    .filter(|b| s.behind_base > 0 && *b != branch)?;
                Output::Update {
                    branch,
                    base,
                    tree: path,
                    real: card.real.clone(),
                    behind: s.behind_base,
                }
            }
            // The default base itself goes nowhere.
            Action::SetBase if card.tree.branch.is_some() && card.tree.branch != self.base => {
                let s = card.status.as_ref();
                Output::SetBase {
                    branch: card.tree.branch.clone()?,
                    base: s.and_then(|s| s.base.clone()),
                    guessed: s.is_some_and(|s| s.base_guessed),
                }
            }
            Action::Remove if !card.main && !card.current && !card.tree.locked => {
                Output::Remove(Removal {
                    path,
                    name: card.name(),
                    detached: card.tree.branch.is_none(),
                    changed: card.status.as_ref().map(WorktreeStatus::changed),
                })
            }
            _ => return None,
        })
    }

    /// The tree that has `branch` checked out (and still has its folder).
    fn tree_of(&self, branch: &str) -> Option<&Card> {
        self.cards
            .iter()
            .find(|c| c.tree.branch.as_deref() == Some(branch) && !c.tree.prunable)
    }

    /// The selected card's menu; only what applies to it.
    fn menu(&self) -> Option<Menu<Message>> {
        let card = self.selected()?;
        let mut entries = Vec::new();
        let mut add = |key, label: &str, hint: &str, a: Action| {
            if self.output_for(a).is_some() {
                entries.push(Entry::item(key, label, hint, Message::Act(a)));
            }
        };
        add(
            'o',
            "open in tab",
            "work on it in its own tab",
            Action::Open,
        );
        add(
            'c',
            "compare with base",
            "what it changed since it branched off",
            Action::Compare,
        );
        add(
            'h',
            "branch work history",
            "only the commits made on its branch",
            Action::WorkHistory,
        );
        let base = card.status.as_ref().and_then(|s| s.base.clone());
        if let Some(base) = &base {
            let update = format!("update from {base}…");
            add(
                'u',
                &update,
                "bring in the commits it lacks",
                Action::Update,
            );
            let merge = format!("merge into {base}…");
            add(
                'm',
                &merge,
                "runs where the base is checked out",
                Action::Merge,
            );
        }
        add(
            'b',
            "base branch…",
            "the branch it merges into",
            Action::SetBase,
        );
        add(
            'x',
            context_menu::OPEN_IN_EDITOR,
            "the folder in your external editor",
            Action::Editor,
        );
        add(
            't',
            "open in gf terminal",
            "the shell in this worktree’s gf tab",
            Action::Terminal,
        );
        add(
            'a',
            "show agent",
            "the shell of the AI agent working here",
            Action::Agent,
        );
        add(
            'v',
            "view agent's last turn",
            "the files its last answer changed",
            Action::AgentTurn,
        );
        add(
            'r',
            "agent sessions…",
            "continue an earlier session of an agent",
            Action::Sessions,
        );
        let reveal = format!("reveal in {}", crate::platform::FILE_MANAGER);
        add('f', &reveal, "show the folder", Action::Reveal);
        add('y', "copy path", "the folder's full path", Action::CopyPath);
        add(
            'l',
            "lock",
            "protect it from remove and prune",
            Action::Lock,
        );
        add('l', "unlock", "allow removing it again", Action::Unlock);
        if self.output_for(Action::Remove).is_some() {
            let (label, hint) = if card.tree.prunable {
                ("prune…", "clean up worktrees whose folder was deleted")
            } else {
                ("remove…", "delete its folder; the branch stays")
            };
            entries.push(Entry::Separator);
            entries.push(Entry::delete(
                'd',
                label,
                hint,
                Message::Act(Action::Remove),
            ));
        }
        (!entries.is_empty()).then(|| Menu {
            title: card.name(),
            entries,
        })
    }

    /// Trees that can go: merged, clean, unlocked.
    fn finished(&self) -> Vec<(PathBuf, Option<String>)> {
        self.cards
            .iter()
            .filter(|c| c.finished())
            .map(|c| (c.tree.path.clone(), c.tree.branch.clone()))
            .collect()
    }

    fn has_missing(&self) -> bool {
        self.cards.iter().any(|c| c.tree.prunable)
    }

    pub fn nav(&mut self, nav: Nav, t: &Tokens) -> Option<Moved<Message>> {
        let act = |a| Some(Moved::message(Message::Act(a)));
        match nav.key {
            Key::Enter | Key::Space => {
                return match (self.spot, &self.selected) {
                    (Spot::Agent(_), _) => act(Action::Agent),
                    (Spot::More, Some(path)) => Some(Moved::message(Message::Unfold(path.clone()))),
                    _ => act(Action::Open),
                };
            }
            Key::Char('c') => return act(Action::Compare),
            Key::Char('h') => return act(Action::WorkHistory),
            Key::Char('x') => return act(Action::Editor),
            Key::Char('t') => return act(Action::Terminal),
            // Its agent's shell; with none there, start one.
            Key::Char('a') => {
                let busy = self
                    .selected
                    .as_ref()
                    .is_some_and(|p| self.on_cards.contains_key(p));
                return act(if busy {
                    Action::Agent
                } else {
                    Action::StartAgent(None)
                });
            }
            Key::Char('s') => return act(Action::StartAgent(None)),
            Key::Char('r') => return act(Action::Sessions),
            Key::Char('v') => return act(Action::AgentTurn),
            Key::Char('f') => return act(Action::Reveal),
            Key::Char('d') => return act(Action::Remove),
            Key::Char('y') => {
                return act(if self.picked().is_some() {
                    Action::CopyName
                } else {
                    Action::CopyPath
                });
            }
            Key::Char('m') => return act(Action::Merge),
            Key::Char('u') => return act(Action::Update),
            Key::Char('b') => return act(Action::SetBase),
            Key::Char('l') => {
                let Some(card) = self.selected() else {
                    return Some(Moved::stay());
                };
                return act(if card.tree.locked {
                    Action::Unlock
                } else {
                    Action::Lock
                });
            }
            Key::Char('n') => return Some(Moved::message(Message::New)),
            Key::Char('.') => {
                return Some(
                    self.selected
                        .as_ref()
                        .map_or_else(Moved::stay, |_| Moved::message(Message::OpenActions)),
                );
            }
            Key::Left | Key::Right | Key::Tab | Key::Char(_) => return None,
            Key::Up | Key::Down if nav.shift => {
                let i = self.selected.as_deref().and_then(|p| self.index_of(p))?;
                let to = if nav.key == Key::Up {
                    i.checked_sub(1)
                } else {
                    Some(i + 1).filter(|&to| to < self.cards.len())
                }
                .filter(|&to| i.min(to) >= self.pinned());
                return Some(to.map_or_else(Moved::stay, |to| {
                    Moved::message(Message::Moved(i, to)).with_task(self.reveal_moved(i, to, t))
                }));
            }
            _ => {}
        }
        let to = self.step(nav.key, t)?;
        if self.stop() == Some(to) {
            return Some(Moved::stay());
        }
        let (i, spot) = to;
        let path = self.cards[i].tree.path.clone();
        let message = match spot {
            Spot::Card => Message::Select(path),
            Spot::Agent(_) | Spot::More => Message::Pick(path, spot),
        };
        Some(Moved::message(message).with_task(self.reveal(i, spot, t)))
    }

    /// Scrolls the card at `path` into view as the list comes on screen:
    /// it starts at the top then, wherever it was left before. The offset
    /// is kept, for the tab that takes the list over.
    pub fn reveal_card<M: Send + 'static>(&mut self, path: &Path, t: &Tokens) -> Task<M> {
        let row = self
            .index_of(path)
            .and_then(|i| i.checked_sub(self.pinned()));
        row.map_or_else(Task::none, |row| {
            // The card before it stays in sight.
            self.scroll.offset = self.heights(t).top(row.saturating_sub(1));
            nav::scroll_y(LIST_ID, self.scroll.offset)
        })
    }

    /// One card, its text cut to `cols` small-size columns per line.
    fn card<'a>(
        &'a self,
        t: &'a Tokens,
        c: &'a Card,
        cols: usize,
        now: SystemTime,
    ) -> Element<'a, Message> {
        let selected = self.selected.as_ref() == Some(&c.tree.path);
        let (big, small) = line_heights(t);
        let name = c.name();
        // Line 1: mark, name, lock, tab, and what the tree is up to.
        let mut tags: Vec<(Element<'a, Message>, usize)> = Vec::new();
        if c.tree.locked {
            tags.push((
                widgets::status_tag(t, "locked".into(), None, t.warning()),
                6,
            ));
        }
        if let Some(p) = phase(c, now) {
            let (word, color) = (p.word(), p.color(t));
            let word = if p == Phase::Uncommitted && cols < 24 {
                "CHANGED"
            } else {
                word
            };
            // How long ago the tree was last edited goes beside the word,
            // not into it: it changes as time passes, the word does not.
            let ago = (p == Phase::Editing && columns(&name) + columns(word) + 8 <= cols)
                .then(|| c.activity_age(now).map(format::age))
                .flatten();
            let n_cols = columns(word) + ago.as_deref().map_or(0, |a| 1 + columns(a));
            tags.push((widgets::status_tag(t, word.to_owned(), ago, color), n_cols));
        }
        let used: usize = tags.iter().map(|(_, n)| n + 1).sum();
        let name_cols = scale_columns(cols.saturating_sub(used + 1), t.small() / t.font_size);
        let name_color = if c.removing {
            t.dim
        } else {
            t.ref_name(t.branch())
        };
        let on_base = self.base.is_some() && c.tree.branch == self.base;
        let mark = if c.current {
            colored(t, "●", t.head()).into()
        } else if c.in_tab {
            widgets::glyph(t, "◉", t.dim)
        } else {
            space::horizontal().into()
        };
        let shown = compact_name(&name, name_cols);
        let first = line(
            t,
            big,
            mark,
            colored(t, shown, name_color)
                .wrapping(Wrapping::None)
                .into(),
            tags.into_iter().map(|(e, _)| e).collect(),
        );

        // The button that starts an agent here (connected ones only).
        let can_start = !self.starters.is_empty() && c.readable() && !c.removing;
        // With one agent its button starts it at once, so the sessions to
        // continue have a button of their own; with several, all are in
        // the one menu.
        let has_sessions =
            can_start && self.starters.len() == 1 && !self.sessions_in(&c.tree.path).is_empty();
        // What those buttons cover of the third line.
        let buttons = if can_start { 3 } else { 0 } + if has_sessions { 3 } else { 0 };

        let detail = |parts: Vec<(String, Part)>, taken: usize| {
            let room = cols.saturating_sub(icon_columns(t, &parts) + taken);
            let text = Row::with_children(
                fit_parts(parts, room)
                    .into_iter()
                    .map(|(s, part)| part_text(t, s, part)),
            );
            line(
                t,
                small,
                space::horizontal().into(),
                text.into(),
                Vec::new(),
            )
        };

        // Line 2: what is uncommitted there, and files other trees change.
        let mut parts = changes_parts(c, cols);
        if let Some(place) = self.elsewhere(c) {
            parts.push((SEP.into(), Part::Dim));
            parts.push((place, Part::Place));
        }
        let second = detail(parts, 0);

        // Selecting only adds to the line, so the base stays in sight; the
        // default base itself goes nowhere.
        let third = match &c.status {
            Some(s) if on_base && !c.tree.prunable && c.error.is_none() => base_parts(s),
            Some(s) if selected && !c.tree.prunable && c.error.is_none() => selected_parts(c, s),
            _ => title_parts(c),
        };
        let third = detail(third, buttons);

        let start = |lit: bool, label: &str, hint: String, on: Message| -> Element<'a, Message> {
            let color = if lit { t.accent() } else { t.dim };
            widgets::tip(
                t,
                button(widgets::icon_text(
                    t,
                    label,
                    t.small(),
                    t.control(color),
                    Some(color),
                ))
                .padding(Padding::from([0, 4]))
                .style(style::quiet_button(t, color))
                .on_press(on),
                hint,
            )
        };
        let past = |lit: bool| {
            has_sessions.then(|| {
                start(
                    lit,
                    "▾",
                    "continue an earlier session · r".to_owned(),
                    Message::SessionsAt(c.tree.path.clone()),
                )
            })
        };
        let busy = self.on_cards.contains_key(&c.tree.path);
        let start_hint = match (self.starters.as_slice(), busy) {
            (_, true) => "start another agent in this worktree · s".to_owned(),
            ([key], false) => {
                let name = gf_agent::provider::find(key).map_or(*key, |p| p.badge);
                format!("start {name} in a new shell of this worktree · a")
            }
            (_, false) => "choose an agent to start in this worktree · a".to_owned(),
        };
        // On the third line, whose text stays clear of it.
        let end = |lit: bool| {
            row![
                past(lit),
                start(
                    lit,
                    "+",
                    start_hint.clone(),
                    Message::StartAgentAt(c.tree.path.clone())
                ),
            ]
        };

        // With no agent, what the last one worked on.
        let last = self.last_session(c).map(|past| {
            let age = past.age();
            let room = cols.saturating_sub(columns(&age) + 1);
            let title = format::truncate_columns(past.title().unwrap_or_default(), room);
            line(
                t,
                small,
                space::horizontal().into(),
                part_text(t, title, Part::Dim),
                vec![part_text(t, age, Part::Dim)],
            )
        });

        // One explanation for the whole card, wherever the pointer is on it.
        // The agents and buttons have their own.
        let tree = widgets::details_right(
            t,
            column![first, second, third].push(last),
            self.details(c, now).view(t),
        );
        let tree: Element<'a, Message> = if can_start {
            trailing(
                tree,
                end(false),
                end(true),
                trailing::Look {
                    // A key does it on the selected card, so it shows there.
                    always: selected,
                    // The card has no fill of its own under the pointer.
                    hover: iced::Color::TRANSPARENT,
                    fill: iced::Color::TRANSPARENT,
                    selected,
                    border: iced::Border::default(),
                    middle: Some(big + 1.5 * small),
                },
            )
        } else {
            tree
        };
        let mark = self
            .on_cards
            .get(&c.tree.path)
            .map(agents::OnCard::main)
            .filter(|a| a.state.marks_card())
            .map(|a| agent_border(t, a.state));
        let body = button(column![tree].push(self.agent_tree(t, c, cols)))
            .width(Length::Fill)
            .padding(padding(t))
            .style(style::card_button(t, selected, mark))
            .on_press(Message::Click(c.tree.path.clone()));
        container(mouse_area(body).on_right_press(Message::RightClick(c.tree.path.clone())))
            .padding(Padding {
                bottom: GAP,
                ..Padding::ZERO
            })
            .into()
    }
}

/// What a tree is up to, in one word at the end of its first line. The
/// first that applies wins: problems, then work in progress, then where
/// the work stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Removing,
    Missing,
    Error,
    Conflict,
    Editing,
    Uncommitted,
    Merged,
    /// Committed work the base lacks. It claims no more than that: tests,
    /// reviews and an agent still at work are not looked at.
    Unmerged,
    Behind,
    Clean,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Self::Removing => "REMOVING…",
            Self::Missing => "MISSING",
            Self::Error => "ERROR",
            Self::Conflict => "CONFLICT",
            Self::Editing => "EDITING",
            Self::Uncommitted => "UNCOMMITTED",
            Self::Merged => "MERGED",
            Self::Unmerged => "UNMERGED",
            Self::Behind => "BEHIND",
            Self::Clean => "CLEAN",
        }
    }

    /// Gray is for trees with nothing left to do: work the base lacks must
    /// not look like `CLEAN`.
    fn color(self, t: &Tokens) -> iced::Color {
        match self {
            Self::Missing | Self::Error | Self::Conflict => t.error(),
            Self::Editing | Self::Uncommitted => t.warning(),
            Self::Unmerged => t.pending(),
            Self::Merged => t.success(),
            Self::Removing | Self::Behind | Self::Clean => t.dim,
        }
    }

    /// The word explained, for the card's details.
    fn sentence(self, base: &str) -> String {
        match self {
            Self::Removing => "Removing: deleting its folder; the branch stays".into(),
            Self::Missing => "Missing: its folder was deleted".into(),
            Self::Error => "Error: its status could not be read".into(),
            Self::Conflict => "Conflict: it has files with conflicts to resolve".into(),
            Self::Editing => "Editing: its files changed in the last 2 minutes".into(),
            Self::Uncommitted => "Uncommitted: it has changes that are not committed yet".into(),
            Self::Merged => format!("Merged: all its work is in {base}; safe to remove"),
            Self::Unmerged => format!("Unmerged: its work is committed but not in {base} yet"),
            Self::Behind => format!("Behind: {base} has new commits this branch lacks"),
            Self::Clean => "Clean: nothing to commit or merge".into(),
        }
    }
}

/// The card's [`Phase`], `None` while its status is being read.
fn phase(c: &Card, now: SystemTime) -> Option<Phase> {
    if c.removing {
        return Some(Phase::Removing);
    }
    if c.tree.prunable {
        return Some(Phase::Missing);
    }
    if c.error.is_some() {
        return Some(Phase::Error);
    }
    let s = c.status.as_ref()?;
    Some(if s.conflicts > 0 {
        Phase::Conflict
    } else if !s.is_clean() && c.activity_age(now).is_some_and(|ago| ago < ACTIVE_FOR) {
        Phase::Editing
    } else if !s.is_clean() {
        Phase::Uncommitted
    } else if s.merged() {
        Phase::Merged
    } else if s.base.is_some() && s.ahead_of_base > 0 {
        Phase::Unmerged
    } else if s.base.is_some() && s.behind_base > 0 {
        Phase::Behind
    } else {
        Phase::Clean
    })
}

/// What a piece of a card's title or detail lines says, for its color.
/// Most is dim: color is kept for what needs attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Dim,
    /// What matters most in the details.
    Strong,
    /// The base in the title, with the branch mark.
    Base,
    /// Files other trees change too.
    Warn,
    Bad,
    /// Where a tree outside the usual folder is: cut with `…` rather than
    /// dropped.
    Place,
    /// What an AI agent does: cut with `…` like a place.
    Agent(AgentState),
}

/// A piece of a detail line. Only gf's own marks may become line icons: a
/// folder or an agent's words that start with one stay as written.
fn part_text<'a>(t: &Tokens, s: String, part: Part) -> Element<'a, Message> {
    // Agents write some of it: a raw separator can panic the renderer.
    let s = format::code_text(&s).into_owned();
    let color = part_color(t, part);
    if part == Part::Base {
        return widgets::icon_text(t, &s, t.small(), t.branch(), Some(color));
    }
    if part == Part::Warn {
        return widgets::icon_text(t, &s, t.small(), color, Some(color));
    }
    colored(t, s, color)
        .size(t.small())
        .wrapping(Wrapping::None)
        .into()
}

fn part_color(t: &Tokens, part: Part) -> iced::Color {
    match part {
        Part::Dim | Part::Place => t.dim,
        Part::Strong => t.fg,
        Part::Base => t.ref_name(t.branch()),
        Part::Warn => t.warning(),
        Part::Bad => t.error(),
        Part::Agent(state) => agent_text_color(t, state),
    }
}

/// An agent's color: what needs the user stands out, work in progress is
/// the accent, an agent at rest is dim.
pub fn agent_color(t: &Tokens, state: AgentState) -> iced::Color {
    match state {
        AgentState::Asking => t.warning(),
        AgentState::Done => t.success(),
        AgentState::Working => t.accent(),
        AgentState::Waiting => t.dim,
    }
}

/// An agent's state mark in `color` (its [`agent_color`], as a rule), the
/// same everywhere gf shows one; it turns while the agent works.
pub fn agent_glyph<'a, M: 'a>(t: &Tokens, state: AgentState, color: iced::Color) -> Element<'a, M> {
    if state == AgentState::Working {
        widgets::spinner(t, color)
    } else {
        widgets::glyph(t, state.glyph(), color)
    }
}

/// The color of what an agent does: its question and its unread answer
/// read as text to act on, work and rest stay quiet.
fn agent_text_color(t: &Tokens, state: AgentState) -> iced::Color {
    match state {
        AgentState::Asking => t.warning(),
        AgentState::Done => t.fg,
        AgentState::Working | AgentState::Waiting => t.dim,
    }
}

/// The border of a card whose agent needs a look: thicker while it asks.
fn agent_border(t: &Tokens, state: AgentState) -> (iced::Color, f32) {
    let width = if state == AgentState::Asking {
        2.0
    } else {
        1.0
    };
    (agent_color(t, state), width)
}

const SEP: &str = " · ";
/// Between the base and how the tree stands against it in the title.
const ARROW: &str = " ← ";

/// Line 2: `3 uncommitted · ⚠ 2 files also changed in main`, `1 conflict`,
/// `clean`. The `⚠` badge says `⚠ 2 shared` when the long form does not fit
/// in `room` columns, so it is never cut off (the details name the trees).
fn changes_parts(c: &Card, room: usize) -> Vec<(String, Part)> {
    if c.tree.prunable {
        return vec![("folder deleted".into(), Part::Bad)];
    }
    if let Some(e) = &c.error {
        let first = e.lines().next().unwrap_or_default();
        return vec![(first.to_owned(), Part::Bad)];
    }
    let Some(s) = &c.status else {
        return vec![("…".into(), Part::Dim)];
    };
    let mut parts = Vec::new();
    let mut push = |text: String, part| {
        if !parts.is_empty() {
            parts.push((SEP.into(), Part::Dim));
        }
        parts.push((text, part));
    };
    if s.conflicts > 0 {
        push(
            format::count(u64::try_from(s.conflicts).unwrap_or(u64::MAX), "conflict"),
            Part::Bad,
        );
    }
    let changed = s.changed() - s.conflicts;
    if changed > 0 {
        push(format!("{changed} uncommitted"), Part::Dim);
    }
    if s.conflicts == 0 && changed == 0 {
        push("clean".into(), Part::Dim);
    }
    if let Some(o) = &c.overlap {
        // `parts` is never empty here: it has `clean` at least.
        let used: usize = parts.iter().map(|(s, _)| columns(s)).sum();
        let long = o.badge();
        let mut badge = if used + columns(SEP) + columns(&long) <= room {
            long
        } else {
            o.short_badge()
        };
        if used + columns(SEP) + columns(&badge) > room {
            // Never let a shortened changes line drop the shared-file warning.
            if s.conflicts > 0 {
                parts.truncate(1);
            } else if changed > 0 {
                parts[0].0 = format!("{changed} changed");
            }
            if columns(&parts[0].0) + columns(SEP) + columns(&badge) > room {
                badge = format!("⚠ {}", o.files);
                parts[0].0 = format::truncate_columns(
                    &parts[0].0,
                    room.saturating_sub(columns(SEP) + columns(&badge)),
                );
            }
        }
        parts.push((SEP.into(), Part::Dim));
        parts.push((badge, Part::Warn));
    }
    parts
}

/// The title above a card, about the branch the tree merges into:
/// `⎇ main ← 3 unmerged · 3 new`. Whether the base is a guess is in the
/// details. The tree on the base itself has no title.
fn title_parts(c: &Card) -> Vec<(String, Part)> {
    let dim = |s: &str| vec![(s.to_owned(), Part::Dim)];
    if c.tree.prunable {
        // The line above says that its folder is gone.
        return dim("prune cleans it up");
    }
    if c.error.is_some() {
        return dim("status unknown");
    }
    let Some(s) = &c.status else {
        return dim("…");
    };
    let Some(base) = &s.base else {
        return dim("no base · b sets one");
    };
    let mut parts = vec![(format!("⎇ {base}"), Part::Base), (ARROW.into(), Part::Dim)];
    if s.last_commit.is_none() {
        parts.push(("no commits yet".into(), Part::Dim));
    } else if s.merged() {
        parts.push(("all merged".into(), Part::Dim));
    } else {
        let start = parts.len();
        if s.ahead_of_base > 0 {
            parts.push((format!("{} unmerged", s.ahead_of_base), Part::Dim));
        }
        if s.behind_base > 0 {
            if parts.len() > start {
                parts.push((SEP.into(), Part::Dim));
            }
            parts.push((format!("{} new", s.behind_base), Part::Dim));
        }
        if parts.len() == start {
            parts.push(("up to date".into(), Part::Dim));
        }
    }
    parts
}

/// The last line of the selected card: its title, then the upstream when
/// it fits.
fn selected_parts(c: &Card, s: &WorktreeStatus) -> Vec<(String, Part)> {
    let mut parts = title_parts(c);
    if let Some(sync) = upstream_mark(s) {
        parts.push((SEP.into(), Part::Dim));
        parts.push((sync, Part::Dim));
    }
    parts
}

/// The last line of the default base's card, which merges into nothing:
/// how it stands against its upstream, empty without one.
fn base_parts(s: &WorktreeStatus) -> Vec<(String, Part)> {
    let dim = |s: &str| (s.to_owned(), Part::Dim);
    match (&s.upstream, upstream_mark(s)) {
        (None, _) => Vec::new(),
        (Some(up), _) if s.upstream_gone => vec![dim(up), dim(" not found")],
        (Some(up), None) => vec![dim("in sync with "), dim(up)],
        (Some(up), Some(sync)) => vec![dim(&sync), dim(SEP), dim(up)],
    }
}

/// The upstream distance in arrows, `↑2 ↓1`; nothing when in sync or
/// without an upstream. The card's details say it in words.
fn upstream_mark(s: &WorktreeStatus) -> Option<String> {
    s.upstream.as_ref()?;
    match (s.ahead, s.behind) {
        (0, 0) => None,
        (a, 0) => Some(format!("↑{a}")),
        (0, b) => Some(format!("↓{b}")),
        (a, b) => Some(format!("↑{a} ↓{b}")),
    }
}

/// How long before `now` a commit was made (`time` in Unix seconds).
fn commit_age(time: i64, now: SystemTime) -> Option<String> {
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(time).ok()?);
    now.duration_since(at).ok().map(format::age)
}

/// Keep the distinguishing end of a hierarchical branch name visible.
fn compact_name(name: &str, room: usize) -> String {
    if columns(name) > room
        && let Some((_, leaf)) = name.rsplit_once('/')
    {
        if columns(leaf) + 2 <= room {
            return format!("…/{leaf}");
        }
        let reversed: String = leaf.chars().rev().collect();
        return format::truncate_columns(&reversed, room)
            .chars()
            .rev()
            .collect();
    }
    format::truncate_columns(name, room)
}

/// `parts` cut to `room` columns: a place or an agent's words are shortened with `…`
/// while a few columns of it fit; other trailing `· x` pieces drop whole,
/// and the first piece is shortened last.
fn fit_parts(mut parts: Vec<(String, Part)>, room: usize) -> Vec<(String, Part)> {
    /// Least of such a text worth showing.
    const MIN_CUT: usize = 6;
    let width = |parts: &[(String, Part)]| parts.iter().map(|(s, _)| columns(s)).sum::<usize>();
    loop {
        let used = width(&parts);
        if used <= room {
            return parts;
        }
        let over = used - room;
        let only = parts.len() == 1;
        let Some((last, part)) = parts.last_mut() else {
            return parts;
        };
        let keep = columns(last).saturating_sub(over);
        let cuts = matches!(part, Part::Place | Part::Agent(_));
        if only || (cuts && keep >= MIN_CUT) {
            *last = format::truncate_columns(last, keep);
            return parts;
        }
        // Drop the piece and the separator before it.
        parts.pop();
        if parts.last().is_some_and(|(s, _)| s == SEP || s == ARROW) {
            parts.pop();
        }
    }
}

/// Columns the base's line icon takes beyond the glyph `parts` counts:
/// without them the end of the line is squeezed.
fn icon_columns(t: &Tokens, parts: &[(String, Part)]) -> usize {
    usize::from(t.look.line_icons && parts.iter().any(|(_, part)| *part == Part::Base))
}

/// `n` columns of one font size in columns of another (`ratio` = their
/// size ratio).
fn scale_columns(n: usize, ratio: f32) -> usize {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let scaled = (n as f32 * ratio).floor().max(0.0) as usize;
    scaled
}

/// A card line of fixed `height`: the mark column, `body` (cut, never
/// pushing), and the badges at the right end.
fn line<'a>(
    t: &Tokens,
    height: f32,
    mark: Element<'a, Message>,
    body: Element<'a, Message>,
    badges: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![
        container(mark).width(Length::Fixed(gutter(t))),
        container(body).width(Length::Fill).clip(true),
        Row::with_children(badges)
            .spacing(6)
            .align_y(Alignment::Center),
    ]
    .spacing(SPACING)
    .align_y(Alignment::Center)
    .height(Length::Fixed(height))
    .into()
}

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message {
            Message::Click(path) => {
                if let Some(out) = self.click_target(&path) {
                    return Update::output(out);
                }
                self.select(path)
                    .map_or_else(Update::none, |r| Update::output(Output::ShowRevision(r)))
            }
            Message::Select(path) => self
                .select(path)
                .map_or_else(Update::none, |r| Update::output(Output::ShowRevision(r))),
            Message::RightClick(path) => {
                let show = self.select(path);
                match self.menu() {
                    Some(menu) => Update::output(Output::Menu { show, menu }),
                    None => {
                        show.map_or_else(Update::none, |r| Update::output(Output::ShowRevision(r)))
                    }
                }
            }
            Message::Pick(path, spot) => {
                let show = self.select(path);
                self.spot = spot;
                self.settle_spot();
                show.map_or_else(Update::none, |r| Update::output(Output::ShowRevision(r)))
            }
            // Its shell may be in another tab, whose card is selected then
            // ([`State::select_agent`]).
            Message::Agent(shell) => Update::output(Output::Agent(shell)),
            Message::AgentMenuAt(path, shell) => {
                let show = self.select(path);
                self.spot = Spot::Agent(shell);
                self.settle_spot();
                let menu = self.agent_menu();
                after_selecting(show, menu.map(|menu| Output::Menu { show: None, menu }))
            }
            // The selection stays: copying is no reason to go anywhere.
            Message::CopyName(path, shell) => {
                let agent = self.agents_on(&path).iter().find(|a| a.shell == shell);
                agent
                    .and_then(|a| a.address.clone())
                    .map_or_else(Update::none, |name| Update::output(Output::CopyName(name)))
            }
            Message::Unfold(path) => {
                self.toggle_fold(&path);
                Update::none()
            }
            Message::OpenActions => self
                .agent_menu()
                .or_else(|| self.menu())
                .map_or_else(Update::none, |menu| {
                    Update::output(Output::Menu { show: None, menu })
                }),
            Message::Act(a) => self.output_for(a).map_or_else(Update::none, Update::output),
            Message::StartAgentAt(path) => {
                let show = self.select(path);
                let start = self.output_for(Action::StartAgent(None));
                after_selecting(show, start)
            }
            Message::SessionsAt(path) => {
                let menu = self
                    .sessions_menu(&path)
                    .map(|menu| Output::Menu { show: None, menu });
                after_selecting(self.select(path), menu)
            }
            Message::Resume { path, key, session } => {
                Update::output(Output::ResumeAgent { path, key, session })
            }
            Message::ForgetSession { path, key, session } => {
                Update::output(Output::ForgetSession { path, key, session })
            }
            Message::Moved(from, to) => {
                self.move_card(from, to).map_or_else(Update::none, |order| {
                    Update::output(Output::Reordered(order))
                })
            }
            Message::New => Update::output(Output::New),
            Message::Prune => Update::output(Output::Prune),
            Message::Collapse => Update::output(Output::Collapse),
            Message::Cleanup => {
                let trees = self.finished();
                match self.base.clone() {
                    Some(base) if !trees.is_empty() => {
                        Update::output(Output::Cleanup { base, trees })
                    }
                    _ => Update::none(),
                }
            }
            Message::Scrolled(pos) => {
                self.scroll = pos;
                Update::none()
            }
            Message::Loaded(l) => {
                self.loaded(*l, SystemTime::now());
                Update::none()
            }
        }
    }

    fn view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;
        let finished = self.cards.iter().filter(|c| c.finished()).count();
        let mut actions = row![].spacing(4).align_y(Alignment::Center);
        if self.has_missing() {
            actions = actions.push(widgets::tip(
                t,
                widgets::text_button(t, "prune", None, Some(Message::Prune)),
                "clean up worktrees whose folder was deleted".to_owned(),
            ));
        }
        if finished > 0 {
            actions = actions.push(widgets::tip(
                t,
                widgets::text_button(
                    t,
                    &format!("clean {finished}"),
                    None,
                    Some(Message::Cleanup),
                ),
                format!(
                    "remove worktrees merged into {}",
                    self.base.as_deref().unwrap_or("the base")
                ),
            ));
        }
        actions = actions.push(widgets::icon_button(
            t,
            "+",
            t.accent(),
            "new worktree  n",
            Message::New,
        ));
        actions = actions.push(widgets::icon_button(
            t,
            "«",
            t.accent(),
            "hide worktrees ⌘B",
            Message::Collapse,
        ));
        let title = "WORKTREES".to_owned();
        if cx.snapshot.is_none() {
            return widgets::side_panel(t, title, actions, widgets::empty_hint(t, "loading…"));
        }
        let alone = self.cards.len() <= 1;
        let list = responsive(move |size| {
            let now = SystemTime::now();
            if alone {
                return column![
                    self.cards.first().map_or_else(
                        || space::vertical().height(0).into(),
                        |c| self.card(t, c, line_columns(t, size.width), now)
                    ),
                    widgets::empty_hint(t, "no other worktrees — + (n) adds one"),
                ]
                .into();
            }
            let cols = line_columns(t, size.width);
            let pinned = self.pinned();
            let linked = virtual_list_reorder(
                LIST_ID,
                self.heights(t),
                self.scroll,
                move |i| self.card(t, &self.cards[pinned + i], cols, now),
                Message::Scrolled,
                move |from, to| Message::Moved(pinned + from, pinned + to),
            );
            // As wide as the cards below, which leave room to scroll.
            let main = self.cards.first().filter(|c| c.main).map(|c| {
                container(self.card(t, c, cols, now)).padding(Padding {
                    right: SCROLLBAR,
                    ..Padding::ZERO
                })
            });
            column![].push(main).push(divider(t)).push(linked).into()
        });
        widgets::side_panel(t, title, actions, list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_git::LastCommit;

    fn oid(c: char) -> Oid {
        c.to_string().repeat(40).parse().expect("oid")
    }

    fn tree(path: &str, branch: &str) -> Worktree {
        Worktree {
            path: path.into(),
            head: Some(oid('a')),
            branch: Some(branch.into()),
            bare: false,
            locked: false,
            prunable: false,
        }
    }

    pub(super) fn status(commit_time: i64) -> WorktreeStatus {
        WorktreeStatus {
            last_commit: Some(LastCommit {
                id: oid('a'),
                subject: "x".into(),
                time: commit_time,
            }),
            ..WorktreeStatus::default()
        }
    }

    pub(super) fn loaded(s: &mut State, statuses: Vec<(&str, WorktreeStatus)>) {
        loaded_at(s, statuses, SystemTime::now());
    }

    fn loaded_at(s: &mut State, statuses: Vec<(&str, WorktreeStatus)>, now: SystemTime) {
        s.request += 1;
        s.loading = true;
        let request = s.request;
        s.loaded(
            Loaded {
                request,
                base: Some("main".into()),
                session_folders: HashSet::new(),
                statuses: statuses
                    .into_iter()
                    .map(|(p, st)| LoadedStatus {
                        path: p.into(),
                        status: Ok(st),
                        real: None,
                        born: None,
                        overlap: None,
                    })
                    .collect(),
            },
            now,
        );
    }

    /// Cards for these folders (tests of other modules).
    pub(super) fn cards(paths: &[&str]) -> Vec<Card> {
        let mut s = State::default();
        let trees: Vec<_> = paths.iter().map(|p| tree(p, p)).collect();
        s.set_worktrees(&trees);
        s.cards
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    pub(super) fn state() -> State {
        let mut s = State::default();
        s.set_worktrees(&[tree("/r", "main"), tree("/b", "b"), tree("/a", "a")]);
        s.set_tabs(vec!["/r".into()], "/r".into());
        s
    }

    #[test]
    fn main_tree_first_then_by_name_whatever_the_activity() {
        let mut s = state();
        let order = |s: &State| s.cards().iter().map(Card::name).collect::<Vec<_>>();
        assert_eq!(order(&s), ["main", "a", "b"]);
        loaded(
            &mut s,
            vec![("/r", status(1)), ("/a", status(100)), ("/b", status(200))],
        );
        assert_eq!(order(&s), ["main", "a", "b"], "statuses never reorder");
    }

    #[test]
    fn stale_results_are_dropped_and_statuses_survive_a_refresh() {
        let mut s = state();
        loaded(&mut s, vec![("/a", status(5))]);
        let old = Loaded {
            request: s.request - 1,
            base: None,
            session_folders: HashSet::new(),
            statuses: vec![LoadedStatus {
                path: "/b".into(),
                status: Ok(status(9)),
                real: None,
                born: None,
                overlap: None,
            }],
        };
        let _ = s.update(Message::Loaded(Box::new(old)));
        assert!(
            s.cards()
                .iter()
                .all(|c| c.tree.path != Path::new("/b") || c.status.is_none())
        );
        s.set_worktrees(&[tree("/r", "main"), tree("/a", "a")]);
        assert_eq!(s.cards().len(), 2);
        assert!(
            s.cards().iter().any(|c| c.status.is_some()),
            "kept /a's status"
        );
    }

    #[test]
    fn removing_a_worktree_invalidates_its_badge_and_pending_results() {
        let mut s = state();
        let a = s.cards.iter_mut().find(|c| c.name() == "a").expect("a");
        let overlap = Overlap {
            files: 1,
            with: "b".into(),
            tip: "b: file.txt".into(),
        };
        a.overlap = Some(overlap.clone());
        s.loading = true;
        let pending = Loaded {
            request: s.request,
            base: None,
            session_folders: HashSet::new(),
            statuses: vec![LoadedStatus {
                path: "/a".into(),
                status: Ok(status(1)),
                real: None,
                born: None,
                overlap: Some(overlap),
            }],
        };

        s.set_worktrees(&[tree("/r", "main"), tree("/a", "a")]);
        let _ = s.update(Message::Loaded(Box::new(pending)));
        assert!(!s.loading);
        assert!(s.cards.iter().all(|c| c.overlap.is_none()));
    }

    #[test]
    fn a_tree_being_removed_says_so_offers_nothing_and_survives_a_refresh() {
        let mut s = state();
        loaded(&mut s, vec![("/a", status(1))]);
        let _ = s.update(Message::Select("/a".into()));
        assert!(s.output_for(Action::Remove).is_some());

        s.start_removing(&paths(&["/a"]));
        let now = SystemTime::now();
        let a = || s.cards.iter().find(|c| c.name() == "a").expect("a");
        assert_eq!(phase(a(), now), Some(Phase::Removing));
        assert!(s.output_for(Action::Remove).is_none(), "nothing twice");
        assert!(s.output_for(Action::Open).is_none());
        assert!(s.menu().is_none());

        // A refresh that still lists it (git is not done) keeps the mark.
        s.set_worktrees(&[tree("/r", "main"), tree("/b", "b"), tree("/a", "a")]);
        assert!(
            s.cards
                .iter()
                .find(|c| c.name() == "a")
                .expect("a")
                .removing
        );
        assert!(
            s.cards.iter().all(|c| c.name() == "a" || !c.removing),
            "only the one asked for"
        );
    }

    #[test]
    fn a_finished_removal_drops_deleted_trees_and_restores_the_rest() {
        let mut s = state();
        let _ = s.update(Message::Select("/a".into()));
        s.start_removing(&paths(&["/a", "/b"]));

        // `/a` was deleted; git refused `/b`.
        s.finish_removing(&paths(&["/a", "/b"]), |p| p == Path::new("/a"));
        let names: Vec<_> = s.cards.iter().map(Card::name).collect();
        assert_eq!(names, ["main", "b"]);
        assert!(s.cards.iter().all(|c| !c.removing));
        assert_eq!(
            s.selected().map(Card::name).as_deref(),
            Some("main"),
            "the selection goes back to this tab's tree"
        );

        // The refresh that follows does not mark it again.
        s.set_worktrees(&[tree("/r", "main"), tree("/b", "b")]);
        assert!(s.cards.iter().all(|c| !c.removing));
    }

    #[test]
    fn a_click_on_a_tree_no_tab_shows_opens_it_in_a_new_tab() {
        let mut s = state();
        let u = s.update(Message::Click("/a".into()));
        assert!(matches!(u.output, Some(Output::OpenRepo(p)) if p.as_path() == Path::new("/a")));
        assert_eq!(
            s.selected().map(Card::name).as_deref(),
            Some("main"),
            "this tab's selection stays"
        );
    }

    #[test]
    fn a_click_on_this_tabs_tree_shows_its_branch() {
        let mut s = state();
        let _ = s.update(Message::Select("/a".into()));
        let u = s.update(Message::Click("/r".into()));
        assert!(matches!(u.output, Some(Output::ShowRevision(r)) if r == "refs/heads/main"));
        let u = s.update(Message::Click("/r".into()));
        assert!(u.output.is_none(), "a second click opens nothing");
    }

    #[test]
    fn a_click_on_a_tree_gf_cannot_open_only_selects_it() {
        let mut s = State::default();
        let mut gone = tree("/a", "a");
        gone.prunable = true;
        s.set_worktrees(&[tree("/r", "main"), gone]);
        s.set_tabs(vec!["/r".into()], "/r".into());
        let u = s.update(Message::Click("/a".into()));
        assert!(!matches!(u.output, Some(Output::OpenRepo(_))));
        assert_eq!(s.selected().map(Card::name).as_deref(), Some("a"));
        s.start_removing(&paths(&["/a"]));
        let u = s.update(Message::Click("/a".into()));
        assert!(!matches!(u.output, Some(Output::OpenRepo(_))));
    }

    #[test]
    fn a_click_on_a_tree_open_in_another_tab_switches_to_it() {
        let mut s = state();
        s.set_tabs(vec!["/r".into(), "/a".into()], "/r".into());
        let u = s.update(Message::Click("/a".into()));
        assert!(matches!(
            u.output,
            Some(Output::SwitchTab { path, real: None }) if path.as_path() == Path::new("/a")
        ));
        assert_eq!(
            s.selected().map(Card::name).as_deref(),
            Some("main"),
            "this tab's selection stays"
        );
        // A tree with no tab opens in a new one.
        let u = s.update(Message::Click("/b".into()));
        assert!(matches!(u.output, Some(Output::OpenRepo(p)) if p.as_path() == Path::new("/b")));
        // This tab's own tree: nothing to switch to.
        let u = s.update(Message::Click("/r".into()));
        assert!(!matches!(u.output, Some(Output::SwitchTab { .. })));
    }

    #[test]
    fn a_tree_being_removed_is_not_switched_to() {
        let mut s = state();
        s.set_tabs(vec!["/r".into(), "/a".into()], "/r".into());
        s.start_removing(&paths(&["/a"]));
        let u = s.update(Message::Click("/a".into()));
        assert!(!matches!(u.output, Some(Output::SwitchTab { .. })));
    }

    #[test]
    fn the_tab_switched_to_shows_the_list_as_it_was() {
        let mut from = state();
        from.set_tabs(vec!["/r".into(), "/a".into()], "/r".into());
        loaded(&mut from, vec![("/b", status(3))]);
        from.scroll = ScrollPos {
            across: 0.0,
            offset: 120.0,
            height: 300.0,
            content: 900.0,
        };
        // The other tab read nothing yet and sits at the top.
        let mut to = State::default();
        to.set_worktrees(&[tree("/r", "main"), tree("/b", "b"), tree("/a", "a")]);
        to.set_tabs(vec!["/r".into(), "/a".into()], "/a".into());
        let _: Task<()> = to.take_over(from.handoff());
        assert!((to.scroll.offset - 120.0).abs() < f32::EPSILON);
        let b = to.cards().iter().find(|c| c.name() == "b");
        assert!(b.is_some_and(|c| c.status.is_some()), "statuses come along");
        let here = to.cards().iter().find(|c| c.current).map(Card::name);
        assert_eq!(here.as_deref(), Some("a"), "the new tab marks its own tree");
        assert_eq!(to.selected().map(Card::name).as_deref(), Some("a"));
    }

    #[test]
    fn a_right_click_selects_shows_the_history_and_opens_the_menu() {
        let mut s = state();
        let _ = s.update(Message::Click("/a".into()));
        let u = s.update(Message::RightClick("/b".into()));
        assert!(matches!(
            u.output,
            Some(Output::Menu { show: Some(r), .. }) if r == "refs/heads/b"
        ));
        assert_eq!(s.selected().map(Card::name).as_deref(), Some("b"));
    }

    #[test]
    fn this_tabs_tree_cannot_be_removed_or_opened_again() {
        let mut s = state();
        let _ = s.update(Message::Select("/r".into()));
        assert!(s.output_for(Action::Remove).is_none());
        assert!(s.output_for(Action::Open).is_none());
        assert!(s.output_for(Action::Editor).is_some());
        // From a linked tree's tab, the main tree opens but stays.
        s.set_tabs(vec!["/r".into(), "/a".into()], "/a".into());
        assert!(s.output_for(Action::Open).is_some());
        assert!(s.output_for(Action::Remove).is_none());
        let _ = s.update(Message::Select("/a".into()));
        assert!(s.output_for(Action::Remove).is_none(), "the tab's own tree");
    }

    #[test]
    fn locked_and_missing_trees_are_not_removed() {
        let mut s = State::default();
        let mut locked = tree("/l", "l");
        locked.locked = true;
        let mut gone = tree("/g", "g");
        gone.prunable = true;
        s.set_worktrees(&[tree("/r", "main"), locked, gone]);
        s.set_tabs(vec![], "/r".into());
        let _ = s.update(Message::Select("/l".into()));
        assert!(s.output_for(Action::Remove).is_none());
        assert!(matches!(
            s.output_for(Action::Unlock),
            Some(Output::Lock(_, false))
        ));
        let _ = s.update(Message::Select("/g".into()));
        assert!(matches!(s.output_for(Action::Remove), Some(Output::Prune)));
    }

    #[test]
    fn removal_says_what_would_be_lost() {
        let mut s = state();
        let mut dirty = status(1);
        dirty.unstaged = 2;
        loaded(&mut s, vec![("/a", dirty)]);
        let _ = s.update(Message::Select("/a".into()));
        assert!(matches!(
            s.output_for(Action::Remove),
            Some(Output::Remove(Removal {
                changed: Some(2),
                detached: false,
                ..
            }))
        ));
    }

    #[test]
    fn compare_needs_work_beyond_the_base() {
        let mut s = state();
        let mut st = status(1);
        st.base = Some("main".into());
        st.merge_base = Some(oid('b'));
        loaded(&mut s, vec![("/a", st.clone())]);
        let _ = s.update(Message::Select("/a".into()));
        assert!(
            s.output_for(Action::Compare).is_none(),
            "no commits of its own"
        );
        st.ahead_of_base = 3;
        loaded(&mut s, vec![("/a", st)]);
        assert!(matches!(
            s.output_for(Action::Compare),
            Some(Output::Compare { count: 3, .. })
        ));
    }

    #[test]
    fn work_history_shows_the_trees_branch() {
        let mut s = state();
        loaded(&mut s, vec![("/a", status(1))]);
        let _ = s.update(Message::Select("/a".into()));
        assert!(matches!(
            s.output_for(Action::WorkHistory),
            Some(Output::WorkHistory(ref b)) if b == "a"
        ));
        assert!(
            s.menu()
                .expect("menu")
                .entries
                .iter()
                .any(|e| matches!(e, Entry::Item { label, .. } if label == "branch work history"))
        );
    }

    fn text(parts: Vec<(String, Part)>) -> String {
        parts.into_iter().map(|(s, _)| s).collect()
    }

    #[test]
    fn compact_names_keep_the_branch_leaf_within_the_available_columns() {
        assert_eq!(compact_name("feature/search", 14), "feature/search");
        assert_eq!(compact_name("feature/search", 10), "…/search");
        assert_eq!(compact_name("feature/결제수정", 5), "…수정");
    }

    #[test]
    fn the_title_names_the_base_and_what_is_left_to_merge() {
        let mut s = state();
        let title = |s: &State, i: usize| text(title_parts(&s.cards()[i]));
        assert_eq!(title(&s, 1), "…", "still loading");
        let mut st = status(1);
        loaded(&mut s, vec![("/r", st.clone()), ("/a", st.clone())]);
        assert_eq!(title(&s, 1), "no base · b sets one");
        st.base = Some("main".into());
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(title(&s, 1), "⎇ main ← up to date");
        st.ahead_of_base = 4;
        st.behind_base = 2;
        loaded(&mut s, vec![("/a", st.clone())]);
        let parts = title_parts(&s.cards()[1]);
        assert_eq!(text(parts.clone()), "⎇ main ← 4 unmerged · 2 new");
        assert_eq!(parts[0].1, Part::Base);
        // Narrow: whole pieces go from the end, the arrow with the last.
        assert_eq!(text(fit_parts(parts.clone(), 20)), "⎇ main ← 4 unmerged");
        assert_eq!(text(fit_parts(parts, 8)), "⎇ main");
        st.base_guessed = true;
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(
            title(&s, 1),
            "⎇ main ← 4 unmerged · 2 new",
            "the guess shows only in the details"
        );
        st.base_guessed = false;
        st.ahead_of_base = 0;
        st.work_in_base = true;
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(title(&s, 1), "⎇ main ← all merged");
        st.last_commit = None;
        loaded(&mut s, vec![("/a", st)]);
        assert_eq!(title(&s, 1), "⎇ main ← no commits yet");
    }

    #[test]
    fn selecting_a_card_keeps_its_base_and_adds_the_upstream() {
        let mut s = state();
        let mut st = status(1);
        st.base = Some("main".into());
        st.ahead_of_base = 4;
        loaded(&mut s, vec![("/a", st.clone())]);
        let parts = |st: &WorktreeStatus| selected_parts(&s.cards()[1], st);
        assert_eq!(text(parts(&st)), "⎇ main ← 4 unmerged", "no upstream");
        st.upstream = Some("origin/a".into());
        assert_eq!(text(parts(&st)), "⎇ main ← 4 unmerged", "in sync");
        st.ahead = 2;
        st.behind = 1;
        assert_eq!(text(parts(&st)), "⎇ main ← 4 unmerged · ↑2 ↓1");
        assert_eq!(text(fit_parts(parts(&st), 20)), "⎇ main ← 4 unmerged");
    }

    #[test]
    fn trees_others_merge_into_are_marked_as_bases() {
        let mut s = state();
        let bases = |s: &State| -> Vec<String> {
            let marked = s.cards().iter().filter(|c| c.is_base);
            marked.map(Card::name).collect()
        };
        let on = |base: &str| {
            let mut st = status(1);
            st.base = Some(base.into());
            st
        };
        loaded(&mut s, vec![("/r", on("main"))]);
        assert!(bases(&s).is_empty(), "nothing else merges into it");
        loaded(&mut s, vec![("/a", on("main")), ("/b", on("a"))]);
        assert_eq!(bases(&s), ["main", "a"], "a stack has two");
        s.set_worktrees(&[tree("/r", "main"), tree("/a", "a")]);
        assert_eq!(bases(&s), ["main"], "b is gone");
        s.finish_removing(&paths(&["/a"]), |_| true);
        assert!(bases(&s).is_empty());
    }

    #[test]
    fn the_base_card_says_how_it_stands_against_its_upstream() {
        let mut st = status(1);
        assert!(base_parts(&st).is_empty(), "no upstream");
        st.upstream = Some("origin/main".into());
        assert_eq!(text(base_parts(&st)), "in sync with origin/main");
        st.upstream_gone = true;
        assert_eq!(text(base_parts(&st)), "origin/main not found");
        st.upstream_gone = false;
        st.ahead = 2;
        assert_eq!(text(base_parts(&st)), "↑2 · origin/main");
    }

    #[test]
    fn the_changes_line_counts_in_words_and_flags_shared_files() {
        let mut s = state();
        let card = |s: &State| s.cards()[1].clone();
        assert_eq!(text(changes_parts(&card(&s), usize::MAX)), "…");
        let mut st = status(1);
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(text(changes_parts(&card(&s), usize::MAX)), "clean");
        st.unstaged = 2;
        st.untracked = 1;
        st.conflicts = 1;
        loaded(&mut s, vec![("/a", st)]);
        let mut c = card(&s);
        assert_eq!(
            text(changes_parts(&c, usize::MAX)),
            "1 conflict · 3 uncommitted"
        );
        c.overlap = Some(Overlap {
            files: 2,
            with: "main".into(),
            tip: String::new(),
        });
        assert_eq!(
            text(changes_parts(&c, usize::MAX)),
            "1 conflict · 3 uncommitted · ⚠ 2 files also changed in main"
        );
        assert_eq!(
            text(changes_parts(&c, 40)),
            "1 conflict · 3 uncommitted · ⚠ 2 shared",
            "a narrow card keeps the short badge"
        );
        assert_eq!(
            text(fit_parts(changes_parts(&c, 24), 24)),
            "1 conflict · ⚠ 2 shared"
        );
        assert_eq!(
            text(fit_parts(changes_parts(&c, 18), 18)),
            "1 conflict · ⚠ 2"
        );
        c.tree.prunable = true;
        assert_eq!(text(changes_parts(&c, usize::MAX)), "folder deleted");
    }

    #[test]
    fn unmerged_work_does_not_look_clean_uncommitted_or_merged() {
        for name in [
            "dark",
            "light",
            "modern-dark",
            "modern-light",
            "studio-dark",
            "studio-light",
        ] {
            let t = crate::theme::preset(name);
            let color = Phase::Unmerged.color(&t);
            for other in [Phase::Clean, Phase::Uncommitted, Phase::Merged] {
                assert_ne!(color, other.color(&t), "{name}: {other:?}");
            }
        }
    }

    #[test]
    fn one_word_says_what_a_tree_is_up_to_problems_first() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let mut s = state();
        let at = |s: &State| phase(&s.cards()[1], now);
        assert_eq!(at(&s), None, "still loading");
        let mut st = status(1);
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(at(&s), Some(Phase::Clean));
        st.base = Some("main".into());
        st.behind_base = 3;
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(at(&s), Some(Phase::Behind));
        st.ahead_of_base = 1;
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(at(&s), Some(Phase::Unmerged));
        st.unstaged = 1;
        st.last_activity = Some(now - Duration::from_secs(600));
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(at(&s), Some(Phase::Uncommitted));
        st.last_activity = Some(now - Duration::from_secs(30));
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(at(&s), Some(Phase::Editing));
        st.conflicts = 1;
        loaded(&mut s, vec![("/a", st.clone())]);
        assert_eq!(at(&s), Some(Phase::Conflict));
        let mut merged = status(1);
        merged.base = Some("main".into());
        merged.work_in_base = true;
        loaded(&mut s, vec![("/a", merged)]);
        assert_eq!(at(&s), Some(Phase::Merged));
    }

    #[test]
    fn deletion_and_staging_refresh_editing_until_the_status_stops_changing() {
        use gf_core::model::ChangeKind::{Deleted, Unmodified};
        use gf_core::model::{StatusEntry, StatusReport};
        use gf_git::ops::worktree::status_counts;

        let dirty = |index, worktree| {
            status_counts(&StatusReport {
                entries: vec![StatusEntry::Changed {
                    path: "gone.txt".into(),
                    orig_path: None,
                    index,
                    worktree,
                }],
                ..StatusReport::default()
            })
        };
        let deleted = dirty(Unmodified, Deleted);
        let staged = dirty(Deleted, Unmodified);
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let time = |seconds| start + Duration::from_secs(seconds);
        let mut s = state();
        let at = |s: &State, seconds| phase(&s.cards()[1], time(seconds));

        loaded_at(&mut s, vec![("/a", deleted.clone())], time(0));
        assert_eq!(at(&s, 0), Some(Phase::Uncommitted));
        loaded_at(&mut s, vec![("/a", status(1))], time(1));
        loaded_at(&mut s, vec![("/a", deleted)], time(2));
        assert_eq!(at(&s, 2), Some(Phase::Editing));

        s.set_worktrees(&[tree("/r", "main"), tree("/b", "b"), tree("/a", "a")]);
        loaded_at(&mut s, vec![("/a", staged.clone())], time(12));
        assert_eq!(
            s.cards()[1].activity_age(time(13)),
            Some(Duration::from_secs(1))
        );
        loaded_at(&mut s, vec![("/a", staged)], time(100));
        assert_eq!(at(&s, 131), Some(Phase::Editing));
        assert_eq!(at(&s, 132), Some(Phase::Uncommitted));
    }

    #[test]
    fn a_long_gap_rebaselines_status_and_keeps_recent_file_activity() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let resumed = start + ACTIVE_FOR;
        let mut s = state();
        loaded_at(&mut s, vec![("/a", status(1))], start);
        let mut dirty = WorktreeStatus {
            unstaged: 1,
            dirty_fingerprint: 1,
            ..WorktreeStatus::default()
        };
        loaded_at(&mut s, vec![("/a", dirty.clone())], resumed);
        assert_eq!(phase(&s.cards()[1], resumed), Some(Phase::Uncommitted));

        dirty.last_activity = Some(resumed - Duration::from_secs(30));
        loaded_at(&mut s, vec![("/a", dirty)], resumed);
        assert_eq!(phase(&s.cards()[1], resumed), Some(Phase::Editing));
        assert_eq!(
            s.cards()[1].activity_age(resumed),
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn cleanup_lists_only_merged_clean_unlocked_trees() {
        let mut s = State::default();
        let mut locked = tree("/l", "l");
        locked.locked = true;
        s.set_worktrees(&[tree("/r", "main"), tree("/a", "a"), tree("/b", "b"), locked]);
        let mut merged = status(1);
        merged.base = Some("main".into());
        merged.behind_base = 2;
        merged.work_in_base = true;
        let mut dirty = merged.clone();
        dirty.unstaged = 1;
        loaded(
            &mut s,
            vec![("/a", merged.clone()), ("/b", dirty), ("/l", merged)],
        );
        let u = s.update(Message::Cleanup);
        assert!(matches!(u.output, Some(Output::Cleanup { base, trees })
            if base == "main" && trees == vec![(PathBuf::from("/a"), Some("a".to_owned()))]));
    }

    #[test]
    fn update_is_offered_only_when_the_base_moved_on() {
        let mut s = state();
        let mut behind = status(1);
        behind.base = Some("main".into());
        behind.behind_base = 2;
        let mut current = behind.clone();
        current.behind_base = 0;
        loaded(&mut s, vec![("/a", behind), ("/b", current)]);
        let _ = s.update(Message::Select("/a".into()));
        assert!(matches!(
            s.output_for(Action::Update),
            Some(Output::Update { ref branch, ref base, ref tree, behind: 2, .. })
                if branch == "a" && base == "main" && tree == Path::new("/a")
        ));
        let _ = s.update(Message::Select("/b".into()));
        assert!(
            s.output_for(Action::Update).is_none(),
            "nothing to bring in"
        );
        let _ = s.update(Message::Select("/r".into()));
        assert!(s.output_for(Action::Update).is_none(), "no status, no base");
    }

    #[test]
    fn the_tabs_own_tree_is_selected_until_another_is_picked() {
        let mut s = state();
        assert_eq!(s.selected().map(Card::name).as_deref(), Some("main"));
        let _ = s.update(Message::Select("/a".into()));
        s.set_worktrees(&[tree("/r", "main"), tree("/b", "b"), tree("/a", "a")]);
        assert_eq!(s.selected().map(Card::name).as_deref(), Some("a"), "kept");
        // Opening the tab again (from another tree) marks its own tree.
        s.set_tabs(vec!["/r".into(), "/b".into()], "/b".into());
        s.select_here();
        assert_eq!(s.selected().map(Card::name).as_deref(), Some("b"));
    }

    #[test]
    fn tabs_match_by_the_resolved_folder() {
        let mut s = state();
        s.set_tabs(vec!["/real/a".into()], "/r".into());
        assert!(!s.cards().iter().any(|c| c.in_tab));
        s.request += 1;
        let request = s.request;
        let _ = s.update(Message::Loaded(Box::new(Loaded {
            request,
            base: None,
            session_folders: HashSet::new(),
            statuses: vec![LoadedStatus {
                path: "/a".into(),
                status: Ok(status(1)),
                real: Some("/real/a".into()),
                born: None,
                overlap: None,
            }],
        })));
        assert!(s.cards().iter().any(|c| c.in_tab && c.name() == "a"));
    }

    #[test]
    fn every_menu_letter_is_also_the_panels_key() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        let _ = s.update(Message::Select("/a".into()));
        let menu = s.menu().expect("menu");
        let mut checked = 0;
        for entry in &menu.entries {
            let Entry::Item { key, on, .. } = entry else {
                continue;
            };
            // Open is Enter in the panel; `o` is only the menu's.
            if matches!(on, Message::Act(Action::Open)) {
                continue;
            }
            let pressed = s
                .nav(Nav::plain(Key::Char(*key)), &t)
                .and_then(|m| m.message);
            let (Some(Message::Act(pressed)), Message::Act(listed)) = (pressed, on) else {
                panic!("{key}: no action");
            };
            assert_eq!(pressed, *listed, "{key}");
            checked += 1;
        }
        assert!(checked > 5, "only {checked} entries checked");
    }

    #[test]
    fn a_card_starts_the_one_connected_agent_or_offers_a_menu() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        // Nothing connected: no start.
        let u = s.update(Message::StartAgentAt("/a".into()));
        assert!(matches!(u.output, Some(Output::ShowRevision(_))));

        // One: the button starts it in the card's tree.
        assert!(s.set_starters(vec!["claude"]));
        assert!(!s.set_starters(vec!["claude"]), "unchanged");
        let u = s.update(Message::StartAgentAt("/b".into()));
        assert!(matches!(
            u.output,
            Some(Output::StartAgent { path, key: "claude" }) if path.as_path() == Path::new("/b")
        ));
        assert_eq!(s.selected.as_deref(), Some(Path::new("/b")));
        // `a` starts it while no agent works there; `s` always.
        let m = s.nav(Nav::plain(Key::Char('a')), &t).expect("used");
        assert!(matches!(
            m.message,
            Some(Message::Act(Action::StartAgent(None)))
        ));
        let m = s.nav(Nav::plain(Key::Char('s')), &t).expect("used");
        assert!(matches!(
            m.message,
            Some(Message::Act(Action::StartAgent(None)))
        ));
        let menu = s.menu().expect("menu");
        assert!(
            !menu
                .entries
                .iter()
                .any(|e| matches!(e, Entry::Item { key: 's', .. })),
            "the card's button starts it, not its menu"
        );

        // Several: a menu of them, each starting its own.
        s.set_starters(vec!["claude", "codex"]);
        let u = s.update(Message::Act(Action::StartAgent(None)));
        let Some(Output::Menu { menu, .. }) = u.output else {
            panic!("a menu");
        };
        let picks: Vec<_> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item {
                    on: Message::Act(Action::StartAgent(Some(key))),
                    ..
                } => Some(*key),
                _ => None,
            })
            .collect();
        assert_eq!(picks, ["claude", "codex"]);
        let u = s.update(Message::Act(Action::StartAgent(Some("codex"))));
        assert!(matches!(
            u.output,
            Some(Output::StartAgent { key: "codex", .. })
        ));
    }

    /// `n` sessions of `agent` in the tree at `cwd`, `<agent>0` the latest.
    fn past(history: &mut History, agent: &str, cwd: &str, n: u64) {
        for i in 0..n {
            history.prompted(Record {
                agent: agent.into(),
                session: format!("{agent}{i}"),
                title: format!("task {i}"),
                titled: true,
                cwd: cwd.into(),
                transcript: None,
                used: 1000 - i,
                seen: 1000 - i,
            });
        }
    }

    fn labels(menu: &Menu<Message>) -> Vec<String> {
        menu.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item { key, label, .. } => Some(format!("{key} {label}")),
                Entry::Separator | Entry::Heading(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_card_lists_the_sessions_of_its_tree_to_continue() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        s.set_starters(vec!["claude"]);
        let _ = s.update(Message::Select("/a".into()));
        // None yet: nothing to list.
        assert!(s.output_for(Action::Sessions).is_none());

        let mut history = History::default();
        past(&mut history, "claude", "/a/src", 12);
        past(&mut history, "codex", "/a", 1);
        past(&mut history, "claude", "/removed", 3);
        s.set_sessions(&Arc::new(history), &Arc::default());
        assert_eq!(s.sessions_in(Path::new("/a")).len(), 12);
        assert!(s.sessions_in(Path::new("/b")).is_empty());

        // One agent: its button still starts it at once; `▾` lists.
        let u = s.update(Message::StartAgentAt("/a".into()));
        assert!(matches!(u.output, Some(Output::StartAgent { .. })));
        let u = s.update(Message::SessionsAt("/a".into()));
        let Some(Output::Menu { menu, .. }) = u.output else {
            panic!("a menu");
        };
        let shown = labels(&menu);
        assert_eq!(shown.len(), 1 + 10, "the latest ones");
        assert_eq!(shown[..2], ["1 Claude", "2 task 0"]);
        assert_eq!(shown[8..], ["9 task 7", "  task 8", "  task 9"]);
        let Entry::Item { on, .. } = &menu.entries[2] else {
            panic!("a session");
        };
        let u = s.update(on.clone());
        assert!(matches!(
            u.output,
            Some(Output::ResumeAgent { path, key: "claude", session })
                if path.as_path() == Path::new("/a") && session == "claude0"
        ));

        // Its `×` asks to forget it.
        let Entry::Item {
            remove: Some(remove),
            ..
        } = &menu.entries[2]
        else {
            panic!("a session has a cross");
        };
        let u = s.update(remove.clone());
        assert!(matches!(
            u.output,
            Some(Output::ForgetSession { session, .. }) if session == "claude0"
        ));

        // `r` opens the same menu.
        let m = s.nav(Nav::plain(Key::Char('r')), &t).expect("used");
        let u = s.update(m.message.expect("message"));
        let Some(Output::Menu { menu, .. }) = u.output else {
            panic!("a menu");
        };
        assert_eq!(labels(&menu), shown);

        // Another agent connected: its sessions are listed too.
        s.set_starters(vec!["claude", "codex"]);
        assert_eq!(s.sessions_in(Path::new("/a")).len(), 13);
    }

    #[test]
    fn a_card_names_what_its_agent_or_its_last_session_works_on() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        s.set_starters(vec!["claude"]);
        let height =
            |s: &State, path: &str| s.card_height(&t, s.card_at(Path::new(path)).expect("card"));
        let plain = height(&s, "/a");

        let mut history = History::default();
        past(&mut history, "claude", "/a", 2);
        s.set_sessions(&Arc::new(history), &Arc::default());
        let last = |s: &State, path: &str| {
            let card = s.card_at(Path::new(path)).expect("card");
            s.last_session(card)
                .and_then(|p| p.title())
                .map(str::to_owned)
        };
        let born = |s: &mut State, secs| {
            let card = s.cards.iter_mut().find(|c| c.tree.path == Path::new("/a"));
            card.expect("card").born = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        };
        assert_eq!(last(&s, "/a"), None, "not known yet when it was made");
        // Made after the session: that ran in an older tree of this folder.
        born(&mut s, 1001);
        assert_eq!(last(&s, "/a"), None);
        assert_eq!(height(&s, "/a"), plain, "nothing to name takes no room");
        born(&mut s, 1000);
        assert_eq!(last(&s, "/a").as_deref(), Some("task 0"));
        assert_eq!(last(&s, "/b"), None);
        assert!(height(&s, "/a") > plain);
        assert_eq!(height(&s, "/b"), plain, "only the card that names one");

        // An agent at work there takes its place.
        s.set_agents(vec![agent(1, "/a", AgentState::Working)]);
        assert_eq!(last(&s, "/a"), None, "not what the one before did");
    }

    fn agent(shell: u64, folder: &str, state: AgentState) -> AgentCard {
        AgentCard {
            shell,
            folder: folder.into(),
            key: "claude",
            session: Some(format!("s{shell}")),
            state,
            task: None,
            status: String::new(),
            subagents: Vec::new(),
            since: agents::ago(5),
            recap: Recap::default(),
            turn: None,
            turn_files: None,
            waiting: 0,
            address: Some(format!("claude@x#{shell}")),
            elsewhere: false,
            started_by: None,
        }
    }

    /// Sends each key and what it asks for; returns the last output.
    fn press(s: &mut State, keys: &[Key]) -> Option<Output> {
        let t = crate::theme::preset("dark");
        let mut out = None;
        for key in keys {
            let moved = s.nav(Nav::plain(*key), &t).expect("used");
            out = moved.message.and_then(|m| s.update(m).output);
        }
        out
    }

    #[test]
    fn the_arrows_stop_at_each_agent_and_the_keys_act_on_it() {
        let mut s = state();
        s.set_agents(vec![
            agent(8, "/a", AgentState::Asking),
            agent(7, "/a/src", AgentState::Working),
        ]);
        let picked = |s: &State| (s.selected().map(Card::name), s.picked().map(|a| a.shell));
        assert_eq!(picked(&s), (Some("main".into()), None));
        // From the card above: the tree's history, then its agents in the
        // order they were started.
        let out = press(&mut s, &[Key::Down]);
        assert!(matches!(out, Some(Output::ShowRevision(r)) if r == "refs/heads/a"));
        // On the card itself, `a` goes to the one that needs the user most.
        assert!(matches!(
            press(&mut s, &[Key::Char('a')]),
            Some(Output::Agent(8))
        ));
        assert!(matches!(
            press(&mut s, &[Key::Char('y')]),
            Some(Output::Copy(_))
        ));
        assert!(press(&mut s, &[Key::Down]).is_none(), "the same history");
        assert_eq!(picked(&s), (Some("a".into()), Some(7)));
        assert!(matches!(
            press(&mut s, &[Key::Enter]),
            Some(Output::Agent(7))
        ));
        assert!(matches!(
            press(&mut s, &[Key::Char('a')]),
            Some(Output::Agent(7))
        ));
        assert!(matches!(
            press(&mut s, &[Key::Char('y')]),
            Some(Output::CopyName(name)) if name == "claude@x#7"
        ));
        let Some(Output::Menu { menu, .. }) = press(&mut s, &[Key::Char('.')]) else {
            panic!("the agent's menu");
        };
        assert_eq!(menu.title, "Claude #7 · a");
        assert_eq!(labels(&menu), ["a show agent", "y copy name"]);
        press(&mut s, &[Key::Down, Key::Down]);
        assert_eq!(picked(&s), (Some("b".into()), None));
        press(&mut s, &[Key::Up]);
        assert_eq!(picked(&s), (Some("a".into()), Some(8)));
        // One that ends hands the keys back to its card.
        s.set_agents(vec![agent(7, "/a", AgentState::Working)]);
        assert_eq!(picked(&s), (Some("a".into()), None));
    }

    #[test]
    fn an_agent_without_a_name_says_why_it_cannot_be_copied() {
        let mut s = state();
        let mut quiet = agent(7, "/a", AgentState::Waiting);
        (quiet.session, quiet.address) = (None, None);
        s.set_agents(vec![quiet]);
        let out = press(&mut s, &[Key::Down, Key::Down, Key::Char('y')]);
        assert!(matches!(out, Some(Output::Unnamed(why)) if why.contains("messages are off")));
        let copy = Message::CopyName("/a".into(), 7);
        assert!(s.update(copy).output.is_none());
        let menu = s.agent_menu().expect("menu");
        assert!(matches!(
            &menu.entries[1],
            Entry::Item { enabled: false, shortcut: Some(why), .. } if why.contains("messages are off")
        ));
    }

    #[test]
    fn a_card_is_as_tall_as_its_agents_and_folds_what_is_too_much() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        let height = |s: &State| s.card_height(&t, s.card_at(Path::new("/a")).expect("card"));
        let plain = height(&s);
        let several = |n: u64| {
            let agents = 1..=n;
            agents
                .map(|i| agent(i, "/a", AgentState::Working))
                .collect::<Vec<_>>()
        };
        s.set_agents(several(1));
        let one = height(&s);
        s.set_agents(several(3));
        let three = height(&s);
        assert!(plain < one && one < three);
        s.set_agents(several(5));
        let folded = height(&s);
        assert!(
            three < folded && folded - three < one - plain,
            "one line more"
        );
        let b = s.card_at(Path::new("/b")).expect("card");
        assert_eq!(s.card_height(&t, b), plain, "the others stay as they are");

        // ⏎ on that line shows them all, and folds them again.
        press(&mut s, &[Key::Down; 5]);
        assert_eq!(s.spot, Spot::More);
        press(&mut s, &[Key::Enter]);
        assert!(height(&s) > folded);
        assert_eq!(s.spot, Spot::More, "the line stays under the keys");
        press(&mut s, &[Key::Up]);
        assert_eq!(s.spot, Spot::Agent(5));
        let _ = s.update(Message::Unfold("/a".into()));
        assert_eq!(
            (height(&s), s.spot),
            (folded, Spot::More),
            "the line it was folded into"
        );
        // One whose shell comes on screen shows.
        s.pick_agent(5);
        assert_eq!(s.spot, Spot::Agent(5));
        assert!(height(&s) > folded);
    }

    /// `agent` with `n` subagents at work.
    fn with_subagents(shell: u64, folder: &str, n: usize) -> AgentCard {
        let sub = CardSubagent {
            kind: Some("Explore".into()),
            tool: None,
            running: true,
        };
        AgentCard {
            subagents: vec![sub; n],
            ..agent(shell, folder, AgentState::Working)
        }
    }

    #[test]
    fn a_card_grows_by_a_line_per_subagent_up_to_four() {
        for theme in ["dark", "studio-dark"] {
            let t = crate::theme::preset(theme);
            let mut s = state();
            let mut height = |n| {
                s.set_agents(vec![with_subagents(1, "/a", n)]);
                s.card_height(&t, s.card_at(Path::new("/a")).expect("card"))
            };
            let (none, line) = (height(0), line_heights(&t).1);
            assert_eq!(height(1), none + line);
            assert_eq!(height(3), none + 3.0 * line);
            assert_eq!(height(5), none + 4.0 * line, "three and the rest counted");
            assert_eq!(height(9), none + 4.0 * line);
            assert_eq!(height(0), none, "none at rest");
        }
    }

    #[test]
    fn the_main_card_counts_subagents_in_one_line() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        let main = s.cards()[0].tree.path.clone();
        let folder = main.to_str().expect("path").to_owned();
        let mut height = |n| {
            s.set_agents(vec![with_subagents(1, &folder, n)]);
            s.card_height(&t, s.card_at(&main).expect("card"))
        };
        let (none, line) = (height(0), line_heights(&t).1);
        assert_eq!(height(1), none + line);
        assert_eq!(height(9), none + line);
    }

    #[test]
    fn agents_of_different_heights_are_found_where_they_are_drawn() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        s.set_agents(vec![
            with_subagents(1, "/a", 5),
            with_subagents(2, "/a", 0),
            with_subagents(3, "/a", 2),
            with_subagents(4, "/a", 0),
        ]);
        let i = s.index_of(Path::new("/a")).expect("card");
        let span = |spot| s.span(i, spot, &t).expect("it scrolls");
        let line = line_heights(&t).1;
        let [one, two, three] = [1, 2, 3].map(|shell| span(Spot::Agent(shell)));
        assert_eq!(one.1, two.1 + 4.0 * line);
        assert_eq!(three.1, two.1 + 2.0 * line);
        assert_eq!(two.0, one.0 + one.1);
        assert_eq!(three.0, two.0 + two.1);
        let more = span(Spot::More);
        assert_eq!(more.0, three.0 + three.1, "the fourth is folded");
        let card = span(Spot::Card);
        assert!(more.0 + more.1 <= card.0 + card.1);

        // ↑ / ↓ stop at each agent once, at no subagent.
        press(&mut s, &[Key::Down]);
        for shell in [1, 2, 3] {
            press(&mut s, &[Key::Down]);
            assert_eq!(s.spot, Spot::Agent(shell));
        }
        press(&mut s, &[Key::Down]);
        assert_eq!(s.spot, Spot::More);
        press(&mut s, &[Key::Up, Key::Up, Key::Up]);
        assert_eq!(s.spot, Spot::Agent(1));
    }

    #[test]
    fn a_removed_tree_leaves_its_session_to_no_other_card() {
        let dir = tempfile::tempdir().expect("temp dir");
        let main = dir.path().to_path_buf();
        let nested = main.join(".claude/worktrees/fix");
        let docs = main.join("docs");
        for folder in [nested.join("src"), docs.clone()] {
            std::fs::create_dir_all(folder).expect("folder");
        }
        let path = |p: &Path| p.to_str().expect("utf-8").to_owned();
        let trees = [tree(&path(&main), "main"), tree(&path(&nested), "fix")];

        let mut s = State::default();
        s.set_starters(vec!["claude"]);
        s.set_worktrees(&trees);
        // The latest first: in the nested tree, below it, below the main one.
        let mut history = History::default();
        for (i, cwd) in [&nested, &nested.join("src"), &docs]
            .into_iter()
            .enumerate()
        {
            history.prompted(Record {
                agent: "claude".into(),
                session: format!("s{i}"),
                title: format!("task {i}"),
                titled: true,
                cwd: cwd.clone(),
                transcript: None,
                used: 1000 - i as u64,
                seen: 1000 - i as u64,
            });
        }
        s.set_sessions(&Arc::new(history), &Arc::default());
        let look = |s: &mut State| {
            s.session_folders = still_there(s.folders_below());
            for c in &mut s.cards {
                c.born = Some(SystemTime::UNIX_EPOCH);
            }
        };
        let last = |s: &State, path: &Path| {
            s.last_session(s.card_at(path).expect("card"))
                .and_then(|p| p.title())
                .map(str::to_owned)
        };
        look(&mut s);
        assert_eq!(last(&s, &nested).as_deref(), Some("task 0"));
        assert_eq!(last(&s, &main).as_deref(), Some("task 2"));

        std::fs::remove_dir_all(&nested).expect("removed");
        s.set_worktrees(&trees[..1]);
        assert_eq!(s.sessions_in(&main).len(), 3, "still in the menu");
        assert_eq!(last(&s, &main).as_deref(), Some("task 2"), "at once");
        look(&mut s);
        assert_eq!(last(&s, &main).as_deref(), Some("task 2"), "once read");
    }

    #[test]
    fn a_card_lists_the_sessions_run_outside_gf_too() {
        let mut s = state();
        s.set_starters(vec!["claude"]);
        let session = |id: &str, title: &str, cwd: &str, used| Record {
            agent: "claude".into(),
            session: id.into(),
            title: title.into(),
            titled: true,
            cwd: cwd.into(),
            transcript: None,
            used,
            seen: used,
        };
        let mut history = History::default();
        history.prompted(session("ours", "in gf", "/a", 20));
        history.forget("claude", "forgotten");
        let outside = Arc::new(vec![
            session("old", "older", "/a/src", 10),
            session("new", "newer", "/a", 30),
            session("ours", "found again", "/a", 40),
            session("forgotten", "forgotten", "/a", 50),
            session("else", "elsewhere", "/removed", 60),
        ]);
        s.set_sessions(&Arc::new(history), &outside);
        let menu = s.sessions_menu(Path::new("/a")).expect("a menu");
        assert_eq!(
            labels(&menu),
            // Used outside gf after gf's last prompt: that counts.
            ["1 Claude", "2 in gf", "3 newer", "4 older"]
        );
        let marked: Vec<_> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item { shortcut, .. } => shortcut.as_deref(),
                Entry::Separator | Entry::Heading(_) => None,
            })
            .map(|age| age.starts_with("external · "))
            .collect();
        assert_eq!(marked, [false, true, true]);
    }

    #[test]
    fn keys_move_and_act_on_the_selection() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        s.selected = None;
        let m = s.nav(Nav::plain(Key::Down), &t).expect("moves");
        assert!(matches!(m.message, Some(Message::Select(p)) if p.as_path() == Path::new("/r")));
        let m = s.nav(Nav::plain(Key::Char('l')), &t).expect("used");
        assert!(m.message.is_none(), "nothing selected yet");
        let _ = s.update(Message::Select("/a".into()));
        let m = s.nav(Nav::plain(Key::Char('d')), &t).expect("used");
        assert!(matches!(m.message, Some(Message::Act(Action::Remove))));
        let m = s.nav(Nav::plain(Key::Char('l')), &t).expect("used");
        assert!(matches!(m.message, Some(Message::Act(Action::Lock))));
        assert!(
            s.nav(Nav::plain(Key::Left), &t).is_none(),
            "left moves panes"
        );
    }

    #[test]
    fn a_dragged_card_keeps_its_place_through_refreshes() {
        let mut s = state();
        let order = |s: &State| s.cards().iter().map(Card::name).collect::<Vec<_>>();
        let up = s.update(Message::Moved(2, 1));
        assert!(matches!(
            up.output,
            Some(Output::Reordered(ref o)) if *o == paths(&["/r", "/b", "/a"])
        ));
        assert_eq!(order(&s), ["main", "b", "a"]);
        for (from, to) in [(2, 0), (0, 1)] {
            let up = s.update(Message::Moved(from, to));
            assert!(up.output.is_none(), "the main tree stays on top");
        }
        assert!(
            s.update(Message::Moved(1, 1)).output.is_none(),
            "nothing moved"
        );
        // A refresh keeps the order and puts a new tree after it.
        s.set_worktrees(&[
            tree("/r", "main"),
            tree("/c", "c"),
            tree("/a", "a"),
            tree("/b", "b"),
        ]);
        assert_eq!(order(&s), ["main", "b", "a", "c"]);
        // The order kept for the repository, in another tab; one kept
        // before the main tree was pinned has it elsewhere.
        let mut other = State::default();
        other.set_worktrees(&[tree("/r", "main"), tree("/a", "a"), tree("/b", "b")]);
        other.set_order(paths(&["/b", "/r", "/a"]));
        assert_eq!(order(&other), ["main", "b", "a"]);
        other.set_order(Vec::new());
        assert_eq!(
            order(&other),
            ["main", "a", "b"],
            "no order: main, then by name"
        );
    }

    #[test]
    fn only_trees_outside_the_usual_folder_say_where_they_are() {
        let mut s = State::default();
        s.set_worktrees(&[
            tree("/w/gf", "main"),
            tree("/w/gf-worktrees/a", "a"),
            tree("/w/gf/.claude/b", "b"),
            tree("/x/c", "c"),
            tree("/x/y/z/d", "d"),
        ]);
        s.set_home("/w/gf-worktrees".into());
        let places: Vec<_> = s.cards().iter().map(|c| s.elsewhere(c)).collect();
        let elsewhere = format::tilde(Path::new("/x/c"));
        assert_eq!(
            places,
            [
                None,
                None,
                Some(".claude/b".into()),
                Some(elsewhere),
                Some("…/z/d".into())
            ]
        );
    }

    #[test]
    fn shift_arrows_move_the_selected_card() {
        let t = crate::theme::preset("dark");
        let mut s = state();
        let shift = |key| Nav { key, shift: true };
        let _ = s.update(Message::Select("/a".into()));
        let m = s.nav(shift(Key::Down), &t).expect("used");
        assert!(matches!(m.message, Some(Message::Moved(1, 2))));
        let m = s.nav(shift(Key::Up), &t).expect("used");
        assert!(m.message.is_none(), "the main tree stays on top");
        let _ = s.update(Message::Select("/r".into()));
        let m = s.nav(shift(Key::Down), &t).expect("used");
        assert!(m.message.is_none(), "and is not moved itself");
        let _ = s.update(Message::Select("/b".into()));
        let m = s.nav(shift(Key::Down), &t).expect("used");
        assert!(m.message.is_none(), "already last");
    }

    #[test]
    fn merges_into_the_base_in_the_tree_that_has_it() {
        let mut s = State::default();
        s.set_worktrees(&[tree("/r", "develop"), tree("/a", "a"), tree("/b", "b")]);
        s.set_tabs(vec!["/r".into()], "/r".into());
        let mut work = status(1);
        work.base = Some("develop".into());
        work.ahead_of_base = 3;
        let mut elsewhere = work.clone();
        elsewhere.base = Some("release".into());
        loaded(&mut s, vec![("/a", work), ("/b", elsewhere)]);

        let _ = s.update(Message::Select("/a".into()));
        assert!(matches!(
            s.output_for(Action::Merge),
            Some(Output::Merge { ref branch, ref base, ref into, count: 3, .. })
                if branch == "a" && base == "develop" && into == Path::new("/r")
        ));
        assert!(matches!(
            s.output_for(Action::SetBase),
            Some(Output::SetBase { ref base, guessed: false, .. }) if base.as_deref() == Some("develop")
        ));
        // No tree has `release` checked out: nowhere to merge.
        let _ = s.update(Message::Select("/b".into()));
        assert!(s.output_for(Action::Merge).is_none());
        assert!(s.output_for(Action::SetBase).is_some());
    }

    #[test]
    fn squashed_work_is_merged_and_not_offered_to_merge_again() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let mut s = State::default();
        s.set_worktrees(&[tree("/r", "main"), tree("/a", "a")]);
        s.set_tabs(vec!["/r".into()], "/r".into());
        let mut st = status(1);
        st.base = Some("main".into());
        st.ahead_of_base = 2;
        st.behind_base = 1;
        st.squashed = true;
        loaded(&mut s, vec![("/a", st)]);
        let _ = s.update(Message::Select("/a".into()));
        assert_eq!(phase(&s.cards()[1], now), Some(Phase::Merged));
        assert!(s.output_for(Action::Merge).is_none());
        assert_eq!(text(title_parts(&s.cards()[1])), "⎇ main ← all merged");
    }

    #[test]
    fn menu_offers_only_what_applies() {
        let mut s = state();
        let _ = s.update(Message::Select("/a".into()));
        let menu = s.menu().expect("menu");
        let labels: Vec<_> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item { label, .. } => Some(label.as_str()),
                Entry::Separator | Entry::Heading(_) => None,
            })
            .collect();
        assert!(labels.contains(&"open in tab") && labels.contains(&"remove…"));
        assert!(!labels.contains(&"unlock") && !labels.contains(&"compare with base"));
    }
}
