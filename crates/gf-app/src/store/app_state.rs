//! [`AppState`] in the database. Every collection but the accounts has one
//! row. A path that is not UTF-8 cannot be stored: it is left out, so that
//! it does not fail every write after it.

use std::path::PathBuf;

use gf_store::{Collection, Key, KeyError, KeyReader, KeyWriter, ReadTx, StoreError, WriteTx};
use serde::{Deserialize, Serialize};

use super::{OnlyKey, readable, readable_rows};
use crate::app_state::{AppState, Change, Layout, OpenTabs, ProjectKey, move_to_front};

pub(super) const LAYOUT: Collection<OnlyKey, StoredLayout> = Collection::new("layout", 1);

/// As many as there are tabs; the last gf that changed them wins.
pub(super) const OPEN_TABS: Collection<OnlyKey, StoredTabs> = Collection::new("open-tabs", 1);

/// At most [`crate::app_state::MAX_RECENT`] paths: [`move_to_front`].
pub(super) const RECENT_REPOS: Collection<OnlyKey, StoredRecent> =
    Collection::new("recent-repos", 1);

pub(super) const UPDATE_CHECKS: Collection<OnlyKey, StoredUpdateCheck> =
    Collection::new("update-checks", 1);

pub(super) const AGENT_GUIDE: Collection<OnlyKey, StoredGuide> = Collection::new("agent-guide", 1);

/// One for each project whose account the user picked.
pub(super) const PROJECT_ACCOUNTS: Collection<ProjectKey, StoredAccount> =
    Collection::new("project-accounts", 1);

impl Key for ProjectKey {
    fn write(&self, w: &mut KeyWriter) {
        w.text(&self.host).text(&self.path);
    }

    fn read(r: &mut KeyReader<'_>) -> Result<Self, KeyError> {
        Ok(Self {
            host: r.text()?,
            path: r.text()?,
        })
    }
}

/// [`Layout`] as stored: a field a row does not have is as by default.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct StoredLayout {
    show_command_log: bool,
    show_refs: bool,
    show_history: bool,
    list_cols: f32,
    refs_cols: f32,
    history_share: f32,
    terminal_height: f32,
    terminal_list_narrow: bool,
    terminal_in_tab: bool,
    working_tree_dirs: bool,
    history_file_dirs: bool,
    worktrees_view: bool,
}

impl Default for StoredLayout {
    fn default() -> Self {
        Self::from(Layout::default())
    }
}

impl From<Layout> for StoredLayout {
    fn from(l: Layout) -> Self {
        Self {
            show_command_log: l.show_command_log,
            show_refs: l.show_refs,
            show_history: l.show_history,
            list_cols: l.list_cols,
            refs_cols: l.refs_cols,
            history_share: l.history_share,
            terminal_height: l.terminal_height,
            terminal_list_narrow: l.terminal_list_narrow,
            terminal_in_tab: l.terminal_in_tab,
            working_tree_dirs: l.working_tree_dirs,
            history_file_dirs: l.history_file_dirs,
            worktrees_view: l.worktrees_view,
        }
    }
}

impl From<StoredLayout> for Layout {
    fn from(l: StoredLayout) -> Self {
        Self {
            show_command_log: l.show_command_log,
            show_refs: l.show_refs,
            show_history: l.show_history,
            list_cols: l.list_cols,
            refs_cols: l.refs_cols,
            history_share: l.history_share,
            terminal_height: l.terminal_height,
            terminal_list_narrow: l.terminal_list_narrow,
            terminal_in_tab: l.terminal_in_tab,
            working_tree_dirs: l.working_tree_dirs,
            history_file_dirs: l.history_file_dirs,
            worktrees_view: l.worktrees_view,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct StoredTabs {
    open: Vec<PathBuf>,
    active: Option<usize>,
}

impl StoredTabs {
    fn new(tabs: &OpenTabs) -> Self {
        let storable = |path: &&PathBuf| path.to_str().is_some();
        let active = tabs.active.and_then(|i| {
            let path = tabs.open.get(i)?;
            storable(&path).then(|| tabs.open[..i].iter().filter(storable).count())
        });
        Self {
            open: tabs.open.iter().filter(storable).cloned().collect(),
            active,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct StoredRecent {
    paths: Vec<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct StoredUpdateCheck {
    last_check_secs: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct StoredGuide {
    agents_seen: bool,
    agent_guide_closed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct StoredAccount {
    username: String,
}

/// Everything stored; what is not, or cannot be read, is as by default.
pub(crate) fn load(tx: &ReadTx<'_>) -> Result<AppState, StoreError> {
    let layout = readable(tx, &LAYOUT, &OnlyKey)?.unwrap_or_default();
    let tabs = readable(tx, &OPEN_TABS, &OnlyKey)?.unwrap_or_default();
    let recent = readable(tx, &RECENT_REPOS, &OnlyKey)?.unwrap_or_default();
    let check = readable(tx, &UPDATE_CHECKS, &OnlyKey)?.unwrap_or_default();
    let guide = readable(tx, &AGENT_GUIDE, &OnlyKey)?.unwrap_or_default();
    let accounts = readable_rows(tx, &PROJECT_ACCOUNTS)?;
    let mut state = AppState::default();
    state.layout = layout.into();
    state.tabs = OpenTabs {
        open: tabs.open,
        active: tabs.active,
    };
    state.recent = recent.paths;
    state.last_check_secs = check.last_check_secs;
    state.agents_seen = guide.agents_seen;
    state.agent_guide_closed = guide.agent_guide_closed;
    state.project_accounts = accounts
        .into_iter()
        .map(|(key, stored)| (key, stored.username))
        .collect();
    Ok(state)
}

/// Makes `change` to what is stored. Sessions and worktree orders are not
/// this module's.
pub(crate) fn apply(tx: &mut WriteTx<'_>, change: &Change) -> Result<(), StoreError> {
    match change {
        Change::Layout(layout) => tx.put(&LAYOUT, &OnlyKey, &StoredLayout::from(*layout)),
        Change::Tabs(tabs) => tx.put(&OPEN_TABS, &OnlyKey, &StoredTabs::new(tabs)),
        Change::RememberRepo(path) if path.to_str().is_none() => Ok(()),
        Change::RememberRepo(path) => {
            let mut stored = readable(&tx.reading(), &RECENT_REPOS, &OnlyKey)?.unwrap_or_default();
            move_to_front(&mut stored.paths, path);
            tx.put(&RECENT_REPOS, &OnlyKey, &stored)
        }
        Change::ForgetRepos(paths) => {
            let mut stored = readable(&tx.reading(), &RECENT_REPOS, &OnlyKey)?.unwrap_or_default();
            stored.paths.retain(|p| !paths.contains(p));
            tx.put(&RECENT_REPOS, &OnlyKey, &stored)
        }
        // Not the later of the two: a clock that was ahead once would
        // stop the checks.
        Change::UpdateChecked(secs) => {
            let stored = StoredUpdateCheck {
                last_check_secs: Some(*secs),
            };
            tx.put(&UPDATE_CHECKS, &OnlyKey, &stored)
        }
        Change::AgentsSeen | Change::AgentGuideClosed => {
            let mut stored = readable(&tx.reading(), &AGENT_GUIDE, &OnlyKey)?.unwrap_or_default();
            stored.agents_seen |= matches!(change, Change::AgentsSeen);
            stored.agent_guide_closed |= matches!(change, Change::AgentGuideClosed);
            tx.put(&AGENT_GUIDE, &OnlyKey, &stored)
        }
        Change::ProjectAccount(project, username) => {
            let stored = StoredAccount {
                username: username.clone(),
            };
            tx.put(&PROJECT_ACCOUNTS, project, &stored)
        }
        Change::Sessions(_) | Change::WorktreeOrder { .. } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gf_store::Store;
    use serde_json::Value;

    use super::*;

    fn write(store: &Store, changes: &[Change]) {
        store
            .write(|tx| changes.iter().try_for_each(|c| apply(tx, c)))
            .expect("write");
    }

    fn read(store: &Store) -> AppState {
        store.read(load).expect("read")
    }

    #[test]
    fn two_gfs_keep_each_others_recent_repos_accounts_and_flags() {
        let dir = tempfile::tempdir().expect("dir");
        let store = || Store::new(dir.path().join("store.redb"));
        let (one, two) = (store(), store());
        let project = |path: &str| ProjectKey {
            host: "github.com".into(),
            path: path.into(),
        };
        write(
            &one,
            &[
                Change::RememberRepo("/a".into()),
                Change::ProjectAccount(project("o/a"), "one".into()),
                Change::AgentsSeen,
                Change::UpdateChecked(u64::MAX / 2),
            ],
        );
        write(
            &two,
            &[
                Change::RememberRepo("/b".into()),
                Change::ProjectAccount(project("o/b"), "two".into()),
                Change::AgentGuideClosed,
                Change::UpdateChecked(7),
            ],
        );
        let state = read(&one);
        assert_eq!(state.recent, [Path::new("/b"), Path::new("/a")]);
        assert_eq!(state.project_accounts.len(), 2);
        assert!(state.agents_seen && state.agent_guide_closed);
        assert_eq!(state.last_check_secs, Some(7));

        write(&two, &[Change::ForgetRepos(vec!["/a".into()])]);
        assert_eq!(read(&one).recent, [Path::new("/b")]);
    }

    #[test]
    fn a_row_that_cannot_be_read_is_as_by_default_and_saved_over() {
        const RAW: Collection<OnlyKey, Value> = Collection::new("layout", 1);
        let dir = tempfile::tempdir().expect("dir");
        let store = Store::new(dir.path().join("store.redb"));
        store
            .write(|tx| tx.put(&RAW, &OnlyKey, &Value::from("odd")))
            .expect("odd");
        assert_eq!(read(&store).layout, Layout::default());
        let layout = Layout {
            show_refs: false,
            ..Layout::default()
        };
        write(&store, &[Change::Layout(layout)]);
        assert_eq!(read(&store).layout, layout);
    }
}
