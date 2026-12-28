//! `check_merge` (docs/AI_INTEGRATION.md §12.9): tells an agent which
//! branches of its repository would conflict, with what their worktrees have
//! not committed. It answers in time for the tool, or says that the result
//! follows and sends it as a notice.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gf_agent::call::{Replier, Reply};
use gf_agent::mail::AgentId;
use gf_agent::mcp::MAX_BRANCHES;
use gf_git::{BranchNow, MergeTry, Named, Repository, Taken, Worktree};
use iced::Task;
use iced::futures::{StreamExt as _, TryStreamExt as _, future, stream};

use super::App;

/// When the tool is told that the result follows. The transport drops a
/// reply after 5 s, and the call may have waited for the UI thread first.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// When gf gives up: the agent was promised to hear from it.
const GIVE_UP_AFTER: Duration = Duration::from_secs(120);
/// Merges tried at the same time.
const AT_ONCE: usize = 4;
/// Files named per conflict: the reply goes into the caller's context.
const FILES_NAMED: usize = 6;

#[derive(Debug, Clone)]
pub enum Message {
    /// The result for an agent, by its shell and session, that was told to
    /// go on meanwhile.
    Late(u64, AgentId, Result<String, String>),
}

/// The branches to try, the one they go into first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    /// `None`: the one the caller is on.
    into: Option<String>,
    branches: Vec<String>,
}

/// A branch and how much of its work was tried.
#[derive(Debug)]
struct Side {
    branch: String,
    taken: Taken,
}

/// What came of two of the sides, by their index.
#[derive(Debug)]
struct Tried {
    one: usize,
    other: usize,
    outcome: MergeTry,
}

impl App {
    /// Answers `check_merge` of the agent in `shell`, off the UI thread.
    pub(super) fn check_merge(
        &self,
        shell: u64,
        id: AgentId,
        branches: &[String],
        into: Option<&str>,
        replier: Replier,
    ) -> Task<super::Message> {
        let ready = wanted(branches, into).and_then(|wanted| {
            let place = self
                .messages
                .present(&id)
                .ok_or("gf does not know the repository you work in.")?;
            let mut tabs = self.tabs.iter();
            let tab = tabs
                .find(|tab| tab.repo.common_dir() == place.repository)
                .ok_or("The tab of your repository was closed in gf.")?;
            Ok((wanted, tab.repo.clone()))
        });
        let (wanted, repo) = match ready {
            Ok(ready) => ready,
            Err(why) => {
                replier.reply(Reply::Refused(why));
                return Task::none();
            }
        };
        let folder = self.folder_of(&id).unwrap_or_default();
        Task::future(async move {
            let work = check(repo, wanted, folder);
            answer(work, &replier, ANSWER_WITHIN, GIVE_UP_AFTER).await
        })
        .then(move |late| match late {
            Some(result) => {
                let late = Message::Late(shell, id.clone(), result);
                Task::done(super::Message::MergeCheck(late))
            }
            None => Task::none(),
        })
    }

    pub(super) fn on_merge_check(&mut self, message: Message) -> Task<super::Message> {
        let Message::Late(shell, id, result) = message;
        self.roll_agents();
        // Its session may have another name by now.
        let to = if self.messages.present(&id).is_some() {
            Some(id)
        } else {
            self.agent_in(shell).filter(|now| now.agent == id.agent)
        };
        if let Some(to) = to {
            let text = match result {
                Ok(told) => format!("The result of your check_merge.\n\n{told}"),
                Err(why) => format!("Your check_merge gave no result: {why}"),
            };
            self.messages.notify(&to, &text);
        }
        Task::none()
    }
}

/// Replies with what `work` comes to, or after `within` that it follows; it
/// is returned then.
async fn answer(
    work: impl Future<Output = Result<String, String>>,
    replier: &Replier,
    within: Duration,
    give_up: Duration,
) -> Option<Result<String, String>> {
    let mut work = std::pin::pin!(work);
    if let Ok(result) = tokio::time::timeout(within, &mut work).await {
        replier.reply(result.map_or_else(Reply::Refused, Reply::Done));
        return None;
    }
    replier.reply(Reply::Done(
        "This takes a while. The result arrives as a new prompt: do not wait, poll or call \
         check_merge again for it. Go on, or end your turn. Until then you do not know whether \
         the branches conflict."
            .into(),
    ));
    let late = tokio::time::timeout(give_up, work).await;
    Some(late.unwrap_or_else(|_| {
        Err(format!(
            "it was not done after {} seconds, and gf stopped it.",
            give_up.as_secs()
        ))
    }))
}

/// The names as gf looks them up, each once.
fn wanted(branches: &[String], into: Option<&str>) -> Result<Wanted, String> {
    let into = into.map(short_branch);
    let mut seen: HashSet<String> = into.iter().cloned().collect();
    let branches: Vec<_> = branches
        .iter()
        .map(|b| short_branch(b))
        .filter(|b| !b.is_empty() && seen.insert(b.clone()))
        .collect();
    if branches.is_empty() {
        return Err("Name at least one branch other than `into`.".into());
    }
    if branches.len() > MAX_BRANCHES {
        return Err(format!(
            "check_merge takes {MAX_BRANCHES} branches at most: each two of them are tried."
        ));
    }
    Ok(Wanted { into, branches })
}

fn short_branch(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/remotes/"))
        .unwrap_or(name)
        .to_owned()
}

/// Tries the merges and tells what came of them, or why it could not.
async fn check(repo: Repository, wanted: Wanted, folder: PathBuf) -> Result<String, String> {
    let trees = repo.worktrees().await.map_err(|e| e.to_string())?;
    let into = match wanted.into {
        Some(into) => into,
        None => own_branch(&trees, &folder)
            .await
            .ok_or("gf cannot tell which branch you are on: say it with `into`.")?,
    };
    let others = wanted.branches.into_iter().filter(|b| *b != into);
    let names: Vec<String> = std::iter::once(into.clone()).chain(others).collect();
    if names.len() == 1 {
        return Err(format!(
            "{into} is the branch to merge into: name at least one other."
        ));
    }
    let reads = names.iter().map(|name| repo.branch_now(name, &trees));
    let mut found: Vec<BranchNow> = Vec::with_capacity(names.len());
    let mut unknown = Vec::new();
    for (name, read) in names.iter().zip(future::join_all(reads).await) {
        match read {
            Ok(Named::Branch(now)) => found.push(now),
            // Not taken for it: elsewhere the two can be different branches.
            Ok(Named::OtherCase(other)) => {
                unknown.push(format!("no branch `{name}`, but there is `{other}`"));
            }
            Ok(Named::Nothing) => unknown.push(format!("no branch `{name}`")),
            Err(e) => return Err(format!("gf could not read the work on {name}: {e}")),
        }
    }
    if !unknown.is_empty() {
        return Err(format!("There is {}.", unknown.join("; there is ")));
    }
    let pairs = (0..names.len()).flat_map(|one| (one + 1..names.len()).map(move |o| (one, o)));
    let (repo, all) = (&repo, &found);
    let tried: Vec<Tried> = stream::iter(pairs)
        .map(|(one, other)| async move {
            let (ours, theirs) = (&all[one].commit, &all[other].commit);
            let outcome = repo.try_merge(ours, theirs, &all[0]).await?;
            Ok::<_, gf_core::GfError>(Tried {
                one,
                other,
                outcome,
            })
        })
        .buffered(AT_ONCE)
        .try_collect()
        .await
        .map_err(|e| format!("The merges could not be tried: {e}"))?;
    let sides: Vec<_> = (names.into_iter().zip(found))
        .map(|(branch, now)| Side {
            branch,
            taken: now.taken,
        })
        .collect();
    told(&sides, &tried)
}

/// The branch of the tree that `folder` is in, the deepest as trees nest.
async fn own_branch(trees: &[Worktree], folder: &Path) -> Option<String> {
    let real = tokio::fs::canonicalize(folder).await;
    let real = real.as_deref().unwrap_or(folder);
    trees
        .iter()
        .filter(|t| real.starts_with(&t.path) || folder.starts_with(&t.path))
        .max_by_key(|t| t.path.components().count())?
        .branch
        .clone()
}

/// The result in words for the agent. `sides` starts with the branch the
/// others go into. Refused when no two of them have a history in common.
fn told(sides: &[Side], tried: &[Tried]) -> Result<String, String> {
    let pair = |t: &Tried| {
        let (one, other) = (&sides[t.one].branch, &sides[t.other].branch);
        if t.one == 0 {
            format!("{other} into {one}")
        } else {
            format!("{one} with {other}")
        }
    };
    let those = |outcome: &MergeTry| {
        let same = tried.iter().filter(|t| t.outcome == *outcome).map(pair);
        same.collect::<Vec<_>>()
    };
    let (clean, unrelated) = (those(&MergeTry::Clean), those(&MergeTry::Unrelated));
    if unrelated.len() == tried.len() {
        return Err(format!(
            "These cannot be merged, they have no commit in common: {}.",
            unrelated.join(", ")
        ));
    }

    let mut text = String::from("Tried only: nothing was merged or changed.\n");
    let conflicts: Vec<_> = tried
        .iter()
        .filter_map(|t| match &t.outcome {
            MergeTry::Conflicts(files) => Some(format!("- {}: {}", pair(t), named(files))),
            MergeTry::Clean | MergeTry::Unrelated => None,
        })
        .collect();
    if conflicts.is_empty() {
        text.push_str("\nNo conflicts.\n");
    } else {
        let _ = write!(text, "\nConflicts:\n{}\n", conflicts.join("\n"));
    }
    if !clean.is_empty() {
        let _ = writeln!(text, "\nMerge without conflicts: {}.", clean.join(", "));
    }
    if !unrelated.is_empty() {
        let _ = writeln!(
            text,
            "\nCannot be merged, no commit in common: {}.",
            unrelated.join(", ")
        );
    }
    text.push_str("\nWhat was tried of each branch:\n");
    for side in sides {
        let _ = writeln!(text, "- {}: {}", side.branch, taken(&side.taken));
    }
    if (sides.iter()).any(|s| matches!(s.taken, Taken::Committed | Taken::Uncommitted)) {
        text.push_str(
            "A snapshot has no ignored files, and nothing that is uncommitted inside a submodule.\n",
        );
    }
    if !clean.is_empty() {
        text.push_str(
            "\nNo conflict does not mean that they work together: test the merged result for that.",
        );
    }
    Ok(text.trim_end().to_owned())
}

fn taken(taken: &Taken) -> &'static str {
    match taken {
        Taken::Committed => "its last commit; a snapshot of its worktree shows nothing more",
        Taken::Uncommitted => {
            "a snapshot of its worktree as it is now, with uncommitted and untracked files"
        }
        Taken::NoTree => "its last commit; no worktree has it checked out",
        Taken::TooLarge => {
            "ONLY its last commit. Its worktree has too many or too large untracked files for a \
             snapshot: what is uncommitted there was not tried"
        }
        Taken::Unfinished => {
            "ONLY its last commit. Its worktree is in the middle of a merge, rebase or the like, \
             or has conflicts left: what is there was not tried"
        }
    }
}

/// `a.rs, b.rs and 3 more files`.
fn named(files: &[PathBuf]) -> String {
    if files.is_empty() {
        return "git names no file".into();
    }
    // A file name may hold anything, a line break too.
    let shown = files.iter().take(FILES_NAMED).map(|file| {
        let name = file.to_string_lossy();
        name.replace(char::is_control, "?")
    });
    let mut text = shown.collect::<Vec<_>>().join(", ");
    match files.len().saturating_sub(FILES_NAMED) {
        0 => {}
        1 => text.push_str(" and 1 more file"),
        more => {
            let _ = write!(text, " and {more} more files");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(all: &[&str]) -> Vec<String> {
        all.iter().map(|&b| b.to_owned()).collect()
    }

    fn side(branch: &str, taken: Taken) -> Side {
        Side {
            branch: branch.into(),
            taken,
        }
    }

    fn tried(one: usize, other: usize, outcome: MergeTry) -> Tried {
        Tried {
            one,
            other,
            outcome,
        }
    }

    #[test]
    fn each_branch_is_tried_once_and_not_with_itself() {
        let asked = names(&[" a ", "refs/heads/a", "main", "", "b"]);
        let wanted = wanted(&asked, Some("main")).expect("two branches");
        assert_eq!(wanted.branches, ["a", "b"]);
        assert_eq!(wanted.into.as_deref(), Some("main"));
    }

    #[test]
    fn no_branch_and_too_many_are_refused() {
        assert!(wanted(&[], None).is_err());
        assert!(wanted(&names(&["main"]), Some("main")).is_err());
        let many = names(&["a", "b", "c", "d", "e", "f"]);
        let why = wanted(&many, None).expect_err("too many");
        assert!(why.contains("5 branches"), "{why}");
        assert!(wanted(&many[..MAX_BRANCHES], None).is_ok());
    }

    #[test]
    fn the_result_names_pairs_files_and_what_was_tried() {
        let files = (1..=8).map(|n| PathBuf::from(format!("{n}.rs"))).collect();
        let sides = [
            side("main", Taken::Committed),
            side("a", Taken::Uncommitted),
            side("b", Taken::TooLarge),
        ];
        let all = [
            tried(0, 1, MergeTry::Clean),
            tried(0, 2, MergeTry::Unrelated),
            tried(1, 2, MergeTry::Conflicts(files)),
        ];
        let text = told(&sides, &all).expect("a result");
        let conflict =
            "Conflicts:\n- a with b: 1.rs, 2.rs, 3.rs, 4.rs, 5.rs, 6.rs and 2 more files";
        assert!(text.contains(conflict), "{text}");
        assert!(text.contains("without conflicts: a into main."), "{text}");
        assert!(text.contains("in common: b into main."), "{text}");
        assert!(text.contains("- b: ONLY its last commit"), "{text}");
        assert!(text.contains("does not mean that they work"), "{text}");
    }

    /// git's snapshots leave out what is uncommitted inside a submodule.
    #[test]
    fn a_tree_is_not_said_to_have_nothing_uncommitted() {
        let all = [tried(0, 1, MergeTry::Clean)];
        let of = |taken| {
            let sides = [side("main", Taken::NoTree), side("a", taken)];
            told(&sides, &all).expect("a result")
        };
        for taken in [Taken::Committed, Taken::Uncommitted] {
            let text = of(taken);
            assert!(!text.contains("nothing uncommitted"), "{text}");
            assert!(text.contains("uncommitted inside a submodule"), "{text}");
        }
        assert!(!of(Taken::NoTree).contains("submodule"));
    }

    #[test]
    fn nothing_that_can_be_merged_is_a_refusal() {
        let sides = [
            side("main", Taken::Committed),
            side("island", Taken::NoTree),
        ];
        let why = told(&sides, &[tried(0, 1, MergeTry::Unrelated)]).expect_err("refused");
        assert!(why.contains("island into main"), "{why}");
    }

    #[test]
    fn a_conflict_without_a_file_is_not_called_clean() {
        let sides = [side("main", Taken::Committed), side("a", Taken::NoTree)];
        let all = [tried(0, 1, MergeTry::Conflicts(Vec::new()))];
        let text = told(&sides, &all).expect("a result");
        assert!(text.contains("- a into main: git names no file"), "{text}");
        assert!(!text.contains("No conflict"), "{text}");
        assert_eq!(named(&["a\nb".into()]), "a?b");
    }

    #[tokio::test]
    async fn a_slow_check_is_answered_in_time_and_its_result_follows() {
        const SOON: Duration = Duration::from_millis(20);
        const LONG: Duration = Duration::from_secs(60);
        let (replier, reply) = Replier::new();
        let (finish, finished) = tokio::sync::oneshot::channel::<()>();
        let work = async {
            finished.await.expect("told to finish");
            Ok("clean".to_owned())
        };
        let answered = async {
            let Ok(Reply::Done(text)) = reply.await else {
                panic!("no reply");
            };
            assert!(text.contains("arrives as a new prompt"), "{text}");
            finish.send(()).expect("still at work");
        };
        let (late, ()) = tokio::join!(answer(work, &replier, SOON, LONG), answered);
        assert_eq!(late, Some(Ok("clean".into())));

        let (replier, _reply) = Replier::new();
        let late = answer(future::pending(), &replier, SOON, SOON).await;
        assert!(matches!(late, Some(Err(why)) if why.contains("stopped it")));
    }

    #[tokio::test]
    async fn a_check_done_in_time_is_the_reply_itself() {
        let long = Duration::from_secs(60);
        for (result, wanted) in [
            (Ok("clean".to_owned()), Reply::Done("clean".into())),
            (Err("no".to_owned()), Reply::Refused("no".into())),
        ] {
            let (replier, reply) = Replier::new();
            let late = answer(future::ready(result), &replier, long, long).await;
            assert_eq!(late, None);
            assert_eq!(reply.await, Ok(wanted));
        }
    }
}
