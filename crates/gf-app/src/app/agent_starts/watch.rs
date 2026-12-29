//! What `list_agents` tells an agent of those it started, beyond what it
//! tells of any other (docs/AI_INTEGRATION.md §12.11): facts, and nothing of
//! what they, or the user with them, write.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gf_agent::Activity;
use gf_git::Repository;
use iced::futures::{StreamExt as _, stream};
use serde_json::{Value, json};

use super::{Changes, LIMIT, Start, changes, tree_holding};
use crate::app::App;
use crate::features::terminal::TurnStart;
use crate::widgets::format::age;

/// How long `list_agents` waits for git. The transport drops a reply after
/// 5 s, and the call may have waited for the UI thread first.
pub(in crate::app) const GIT_ANSWERS: Duration = Duration::from_secs(3);

/// In the place of what gf does not know: left out, it would read as none.
pub(in crate::app) const UNKNOWN: &str = "unknown";
/// So, as git did not answer within [`GIT_ANSWERS`].
pub(in crate::app) const SLOW: &str = "unknown: git is too slow now";

/// What git tells of the trees of started agents, by their shells.
pub type Seen = HashMap<u64, Files>;

#[derive(Debug, Clone)]
pub struct Files {
    /// Since the turn began. `None`: git was too slow.
    changed: Option<Changes>,
    /// How many are not as in the last commit, also from before the turn;
    /// or what to say in the place of the number.
    uncommitted: Result<usize, &'static str>,
}

/// Where to look for what a started agent did.
#[derive(Debug)]
pub(in crate::app) struct Look {
    shell: u64,
    repo: Repository,
    folder: PathBuf,
    /// Where its turn began, if gf has that.
    began: Option<TurnStart>,
}

impl App {
    /// Where the agents that the one in `leader` started work.
    pub(in crate::app) fn looks_of(&self, leader: u64) -> Vec<Look> {
        let led = self.agent_starts.all.iter();
        led.filter(|start| start.leader_shell == leader)
            .filter_map(Start::shell)
            .filter_map(|shell| {
                let tab = self.tabs.iter().find(|tab| tab.terminal.owns(shell))?;
                let (folder, began) = match tab.terminal.turn_start(shell) {
                    Some(began) => (began.folder.clone(), Some(began)),
                    None => (self.folder_of(&self.agent_in(shell)?)?, None),
                };
                Some(Look {
                    shell,
                    repo: tab.repo.clone(),
                    folder,
                    began,
                })
            })
            .collect()
    }

    /// Adds to `entry` what only its leader is told of the agent in `shell`.
    pub(in crate::app) fn add_watched(&self, entry: &mut Value, shell: u64, seen: &Seen) {
        let mut tabs = self.tabs.iter();
        if let Some(tab) = tabs.find(|tab| tab.terminal.owns(shell)) {
            let terminal = &tab.terminal;
            let now = Instant::now();
            let session = terminal.session(shell).and_then(|s| s.agent());
            // Without hooks, what it reports of itself.
            let (activity, turn) = match session {
                Some(agent) => (
                    Some(agent.activity.clone()),
                    terminal.agent_turn_age(shell, now),
                ),
                None => match terminal.reported(shell, now) {
                    Some((_, activity, turn)) => (Some(activity), turn),
                    None => (None, None),
                },
            };
            // After its turn, what it started in the background keeps it at
            // work for as long as that runs.
            let on_turn = session.is_none_or(gf_agent::Session::in_turn)
                && matches!(activity, Some(Activity::Working | Activity::Asking(_)));
            if let Some(turn) = turn.filter(|_| on_turn) {
                entry["turn_so_far"] = length(turn).into();
            }
            // Only their number, and in a name that says when: what became
            // of them since, gf is not told.
            let left = session.map_or(0, |s| s.left_running().len());
            if left > 0 {
                entry["background_tasks_at_turn_end"] = left.into();
            }
            // One that it asks for does not run yet.
            if activity == Some(Activity::Working)
                && let Some(tool) = session.and_then(gf_agent::Session::tool_name)
            {
                entry["runs_tool"] = tool.into();
            }
            if let Some(why) = self.holds_back(shell) {
                entry["messages_wait"] = why.into();
            } else if !terminal.takes_message(shell) {
                entry["messages_wait"] = UNKNOWN.into();
            }
        }
        // Two counts of different things: their names say of what.
        let seen = seen.get(&shell);
        let (count, first) = match seen.map(|files| &files.changed) {
            Some(Some(Changes::None)) => (0.into(), None),
            Some(Some(Changes::Made(files))) => (files.count.into(), Some(&files.named)),
            Some(None) => (SLOW.into(), None),
            // Also one that was started since.
            Some(Some(Changes::Unknown)) | None => (UNKNOWN.into(), None),
        };
        entry["files_changed_in_turn"] = count;
        if let Some(first) = first {
            entry["first_changed"] = json!(first);
        }
        entry["not_committed_in_worktree"] = match seen.map_or(Err(UNKNOWN), |f| f.uncommitted) {
            Ok(count) => count.into(),
            Err(why) => why.into(),
        };
    }
}

fn length(turn: Duration) -> String {
    match turn.as_secs() {
        0..10 => "a few seconds".into(),
        _ => age(turn),
    }
}

/// What git tells of the files there `within` that time.
pub(in crate::app) async fn look(at: Vec<Look>, within: Duration) -> Seen {
    let until = tokio::time::Instant::now() + within;
    let looks = at.into_iter().map(|at| async move {
        let changed = async {
            match &at.began {
                Some(began) => {
                    let told = changes(&at.repo, began);
                    tokio::time::timeout_at(until, told).await.ok()
                }
                None => Some(Changes::Unknown),
            }
        };
        let uncommitted = async {
            let count = uncommitted_from(&at.repo, &at.folder);
            let count = tokio::time::timeout_at(until, count).await;
            count.unwrap_or(Err(SLOW))
        };
        let (changed, uncommitted) = tokio::join!(changed, uncommitted);
        let files = Files {
            changed,
            uncommitted,
        };
        (at.shell, files)
    });
    stream::iter(looks).buffer_unordered(LIMIT).collect().await
}

/// How many files are not committed in the tree of `repo` that holds
/// `folder`. From that folder git may find another repository (a submodule).
pub(super) async fn uncommitted_from(
    repo: &Repository,
    folder: &Path,
) -> Result<usize, &'static str> {
    let status = async {
        let trees = repo.worktrees().await?;
        match tree_holding(&trees, folder).await {
            Some(tree) => repo.worktree_status(&tree.path, None).await.map(Some),
            None => Ok(None),
        }
    };
    match status.await {
        Ok(Some(status)) => Ok(status.uncommitted.len()),
        Ok(None) => Err(UNKNOWN),
        Err(error) => {
            tracing::debug!(%error, "what a started agent did not commit is not known");
            Err(UNKNOWN)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_told_by_its_length_in_one_unit() {
        let told = |secs| length(Duration::from_secs(secs));
        assert_eq!(told(3), "a few seconds");
        assert_eq!(told(42), "42s");
        assert_eq!(told(47 * 60 + 5), "47m");
    }
}
