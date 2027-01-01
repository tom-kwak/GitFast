//! What gf remembers by itself: the panels, the tabs, the recent
//! repositories and the like. What the user picks is in `settings.toml`
//! (`gf_config::Settings`); this is in the local database
//! ([`crate::store::app_state`]). The screens read the copy in memory, and
//! every change goes to the database as a [`Change`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gf_agent::limits::Limits;
use gf_agent::{history, role};

use crate::store::open_agents::Run;

/// Maximum number of remembered recent repositories.
pub const MAX_RECENT: usize = 100;

/// Default width of the file list beside the diff (character columns).
pub const DEFAULT_LIST_COLS: f32 = 34.0;

/// Default width of the refs panel (character columns).
pub const DEFAULT_REFS_COLS: f32 = 42.0;

/// Default share of the HISTORY mode's height the commit list takes.
pub const DEFAULT_HISTORY_SHARE: f32 = 0.6;

/// How the window is laid out: what is shown, and how large.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// Show the command log panel.
    pub show_command_log: bool,
    /// Show the refs sidebar (left).
    pub show_refs: bool,
    /// Show the commit list in History mode.
    pub show_history: bool,
    /// Width of the file list beside the diff, in character columns; the
    /// same in HISTORY and WORKING TREE. Dragged with the divider.
    pub list_cols: f32,
    /// Width of the refs panel (left), in character columns; the same in
    /// REFS and WORKTREES. Dragged with the divider.
    pub refs_cols: f32,
    /// Share of the HISTORY mode's height the commit list takes; the
    /// commit's changes get the rest. Dragged with the divider.
    pub history_share: f32,
    /// Preferred terminal panel height in font-size units.
    pub terminal_height: f32,
    /// The list of shells beside the terminal is narrowed to each shell's
    /// mark (its name on hover), leaving the width to the shells.
    pub terminal_list_narrow: bool,
    /// The terminal shows in the main area as its own TERMINAL tab (the
    /// default) or, moved there with ⇧F12, in the bottom panel; every
    /// repository tab follows it.
    pub terminal_in_tab: bool,
    /// Directory tree in the working tree's changes list.
    pub working_tree_dirs: bool,
    /// Directory tree in the history commit's file list.
    pub history_file_dirs: bool,
    /// The refs panel shows the worktrees view instead of the refs (⌘⇧B).
    pub worktrees_view: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            show_command_log: false,
            show_refs: true,
            show_history: true,
            list_cols: DEFAULT_LIST_COLS,
            refs_cols: DEFAULT_REFS_COLS,
            history_share: DEFAULT_HISTORY_SHARE,
            terminal_height: 14.0,
            terminal_list_narrow: false,
            terminal_in_tab: true,
            working_tree_dirs: false,
            history_file_dirs: true,
            worktrees_view: false,
        }
    }
}

/// The repository tabs, restored at the next start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenTabs {
    pub open: Vec<PathBuf>,
    /// Index into `open` of the tab in front.
    pub active: Option<usize>,
}

/// The agents open in the terminals of a tab, continued at the next start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTab {
    /// The tab's worktree.
    pub path: PathBuf,
    /// The terminal was on screen when the tab was in front.
    pub shown: bool,
    /// As the terminal lists them.
    pub agents: Vec<OpenAgent>,
}

/// An agent in a shell, by what continues its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAgent {
    /// The agent's provider key (`claude`).
    pub agent: String,
    pub session: String,
    /// The folder the session is continued in.
    pub cwd: PathBuf,
    /// The agent's file of the conversation, when it told.
    pub transcript: Option<PathBuf>,
    /// Its shell is the one its terminal shows.
    pub front: bool,
    /// Its shell is split off that of the agent before it.
    pub beside: bool,
}

/// A project on a hosting server.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProjectKey {
    pub host: String,
    pub path: String,
}

/// An agent role the user saved: a name and the instructions the agent gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRole {
    /// Never changes: sessions remember their role by it.
    pub id: String,
    pub name: String,
    pub instructions: String,
}

/// One change to what is stored. Applied to what is stored at that moment,
/// so that of another gf is kept where it can be.
#[derive(Debug, Clone)]
pub enum Change {
    Layout(Layout),
    Tabs(OpenTabs),
    RememberRepo(PathBuf),
    ForgetRepos(Vec<PathBuf>),
    UpdateChecked(u64),
    AgentsSeen,
    AgentGuideClosed,
    ProjectAccount(ProjectKey, String),
    SaveRole(SavedRole),
    DeleteRole(String),
    LastAgent(String),
    /// What an agent told of its plan's limits.
    AgentLimits(String, Limits),
    Sessions(Vec<history::Change>),
    /// All the agents open in this gf now.
    OpenAgents(Arc<Run>, Vec<AgentTab>),
    /// The order of a repository's worktree cards: kept in its git folder,
    /// not in the database.
    WorktreeOrder {
        common_dir: PathBuf,
        order: Vec<PathBuf>,
    },
}

/// What gf remembers, as this gf has it.
#[derive(Debug, Clone, Default)]
pub struct AppState {
    pub layout: Layout,
    /// As stored at start; the open tabs themselves are the truth after.
    pub tabs: OpenTabs,
    /// Most recently opened first.
    pub recent: Vec<PathBuf>,
    /// When GitHub last answered a check (seconds since the Unix epoch):
    /// the weekly check counts from it, across restarts and sleep.
    pub last_check_secs: Option<u64>,
    /// Settings → Connections has been shown, so the status line stops offering
    /// to connect an agent CLI that is installed but does not report to gf.
    pub agents_seen: bool,
    /// The banner that offers to connect the installed agents was closed
    /// ("not now"); the status line goes on offering it.
    pub agent_guide_closed: bool,
    /// Who asks for a project's pull or merge requests, where several
    /// accounts are saved for its server.
    pub project_accounts: BTreeMap<ProjectKey, String>,
    /// The agent roles the user saved, samples that were changed among them,
    /// the oldest first. Only gf-app's role module reads them.
    pub roles: Vec<SavedRole>,
    /// The ids of the sample roles the user deleted.
    pub deleted_samples: BTreeSet<String>,
    /// The agent the user started last (its provider's key): a new session
    /// is offered with it.
    pub last_agent: Option<String>,
    /// Changes no write has taken yet. The layout and the tabs are not
    /// here: they are compared with what was stored.
    changes: Vec<Change>,
}

impl AppState {
    pub fn remember_repo(&mut self, path: &Path) {
        move_to_front(&mut self.recent, path);
        self.changes.push(Change::RememberRepo(path.to_path_buf()));
    }

    pub fn forget_repos(&mut self, paths: &[PathBuf]) {
        let before = self.recent.len();
        self.recent.retain(|p| !paths.contains(p));
        if self.recent.len() != before {
            self.changes.push(Change::ForgetRepos(paths.to_vec()));
        }
    }

    pub fn update_checked(&mut self, now_secs: u64) {
        self.last_check_secs = Some(now_secs);
        self.changes.push(Change::UpdateChecked(now_secs));
    }

    pub fn see_agents(&mut self) {
        if !std::mem::replace(&mut self.agents_seen, true) {
            self.changes.push(Change::AgentsSeen);
        }
    }

    pub fn close_agent_guide(&mut self) {
        if !std::mem::replace(&mut self.agent_guide_closed, true) {
            self.changes.push(Change::AgentGuideClosed);
        }
    }

    pub fn use_account(&mut self, project: ProjectKey, username: String) {
        self.project_accounts
            .insert(project.clone(), username.clone());
        self.changes.push(Change::ProjectAccount(project, username));
    }

    pub fn save_role(&mut self, role: SavedRole) {
        match self.roles.iter_mut().find(|r| r.id == role.id) {
            Some(old) => old.clone_from(&role),
            None => self.roles.push(role.clone()),
        }
        self.changes.push(Change::SaveRole(role));
    }

    pub fn delete_role(&mut self, id: &str) {
        self.roles.retain(|role| role.id != id);
        if role::is_sample(id) {
            self.deleted_samples.insert(id.to_owned());
        }
        self.changes.push(Change::DeleteRole(id.to_owned()));
    }

    /// Writes everything again, into a database that was started over. What
    /// failed to be written before goes first, so each of these has to leave
    /// the same behind when it is made twice.
    pub fn resave(&mut self) {
        // By name, so that a new field cannot be forgotten here.
        let Self {
            // Compared with what is stored: see `changes`.
            layout: _,
            tabs: _,
            recent,
            last_check_secs,
            agents_seen,
            agent_guide_closed,
            project_accounts,
            roles,
            deleted_samples,
            last_agent,
            changes,
        } = self;
        // Each goes first in the list.
        changes.extend(recent.iter().rev().cloned().map(Change::RememberRepo));
        changes.extend(last_check_secs.map(Change::UpdateChecked));
        changes.extend(agents_seen.then_some(Change::AgentsSeen));
        changes.extend(agent_guide_closed.then_some(Change::AgentGuideClosed));
        changes.extend(
            project_accounts
                .iter()
                .map(|(project, user)| Change::ProjectAccount(project.clone(), user.clone())),
        );
        changes.extend(deleted_samples.iter().cloned().map(Change::DeleteRole));
        changes.extend(roles.iter().cloned().map(Change::SaveRole));
        changes.extend(last_agent.clone().map(Change::LastAgent));
    }

    pub fn use_agent(&mut self, key: &str) {
        if self.last_agent.as_deref() != Some(key) {
            self.last_agent = Some(key.to_owned());
            self.changes.push(Change::LastAgent(key.to_owned()));
        }
    }

    pub fn tell_limits(&mut self, agent: &str, limits: Limits) {
        self.changes
            .push(Change::AgentLimits(agent.to_owned(), limits));
    }

    pub fn set_worktree_order(&mut self, common_dir: PathBuf, order: Vec<PathBuf>) {
        self.changes
            .push(Change::WorktreeOrder { common_dir, order });
    }

    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }
}

/// Puts `path` first in the list of recent repositories.
pub fn move_to_front(recent: &mut Vec<PathBuf>, path: &Path) {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_path_buf());
    recent.truncate(MAX_RECENT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_repos_are_deduplicated_and_capped() {
        let mut state = AppState::default();
        for i in 0..MAX_RECENT + 5 {
            state.remember_repo(Path::new(&format!("/r{i}")));
        }
        state.remember_repo(Path::new("/r10"));
        assert_eq!(state.recent.len(), MAX_RECENT);
        assert_eq!(state.recent[0], Path::new("/r10"));
        let tens = state.recent.iter().filter(|p| *p == Path::new("/r10"));
        assert_eq!(tens.count(), 1);
    }
}
