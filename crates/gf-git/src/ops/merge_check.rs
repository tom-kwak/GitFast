//! Whether branches would merge without conflicts, tried without a merge:
//! `git merge-tree` does it in the object database, so no ref, index, file
//! or working tree changes.
//!
//! What a tree has not committed counts too. It is wrapped in a commit on
//! top of the branch's own ([`CliBackend::branch_now`]) that nothing refers
//! to, and that goes with `git gc` like its snapshot. With commits rather
//! than bare trees git finds the merge base itself, also where there are
//! several, just as `git merge` would.
//!
//! How files merge is also up to `.gitattributes` (`merge=union`, `binary`),
//! and `git merge` goes by those of the tree it runs in. So the branch that
//! the others go into decides, not whatever tree gf happens to be in
//! ([`CliBackend::try_merge`]).

use std::path::{Path, PathBuf};

use gf_core::model::Oid;
use gf_core::{GfError, Result};

use crate::backend::CliBackend;
use crate::cli::parse::bytes_to_path;
use crate::ops::state;
use crate::ops::worktree::Worktree;

/// The work on a branch, as a commit to try a merge with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchNow {
    pub commit: Oid,
    pub taken: Taken,
    /// The folder of its working tree, when the commit has all of its work.
    pub tree: Option<PathBuf>,
}

/// What there is under the name of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    Branch(BranchNow),
    /// Only a branch whose name differs in upper and lower case: this one.
    OtherCase(String),
    Nothing,
}

/// How much of a branch's work [`BranchNow::commit`] has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// The tip, as a snapshot of its working tree is the same. That has no
    /// ignored files, and of a submodule only the commit it is at: what is
    /// uncommitted inside one goes unseen.
    Committed,
    /// A snapshot of its working tree, with what that has not committed. It
    /// leaves out the same as [`Self::Committed`].
    Uncommitted,
    /// The branch's tip: no working tree has it checked out.
    NoTree,
    /// The tip only: its tree has too many or too large untracked files for
    /// a snapshot ([`CliBackend::snapshot_tree`]).
    TooLarge,
    /// The tip only: a merge, rebase or the like is under way in its tree,
    /// or conflicts are left there. Its files may hold conflict markers.
    Unfinished,
}

/// What came of trying to merge two commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeTry {
    Clean,
    /// The files in conflict. May be empty: git does not name one for each
    /// kind of conflict.
    Conflicts(Vec<PathBuf>),
    /// The two have no commit in common: git would not merge them.
    Unrelated,
}

/// The files in what `merge-tree --write-tree -z --name-only --no-messages`
/// prints about a conflict: the tree, then each file. `None` for anything
/// else.
fn parse_conflicts(out: &[u8]) -> Option<Vec<PathBuf>> {
    let mut parts = out.split(|b| *b == 0);
    let tree = std::str::from_utf8(parts.next()?).ok()?;
    tree.trim().parse::<Oid>().ok()?;
    let mut files: Vec<_> = parts
        .take_while(|part| !part.is_empty())
        .map(bytes_to_path)
        .collect();
    files.dedup();
    Some(files)
}

fn same_but_for_case(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

impl CliBackend {
    /// The work on `branch` (`feature/x`, or `origin/x`) as it is now, with
    /// what its tree among `trees` has not committed.
    pub(crate) async fn branch_now(&self, branch: &str, trees: &[Worktree]) -> Result<Named> {
        let (heads, remotes) = tokio::try_join!(
            self.named_like("refs/heads/", branch),
            self.named_like("refs/remotes/", branch)
        )?;
        let exact = |names: &[(String, Oid)]| {
            let mut names = names.iter();
            names
                .find(|(name, _)| name == branch)
                .map(|(_, tip)| tip.clone())
        };
        let Some(tip) = exact(&heads) else {
            return Ok(match exact(&remotes) {
                Some(commit) => Named::Branch(BranchNow {
                    commit,
                    taken: Taken::NoTree,
                    tree: None,
                }),
                None => (heads.into_iter().chain(remotes).next())
                    .map_or(Named::Nothing, |(name, _)| Named::OtherCase(name)),
            });
        };
        // Where files ignore case, git checks out `feature/a` as `Feature/A`
        // when asked to, and the tree says so. There is no such branch then.
        let is_it = |name: &str| {
            name == branch
                || (same_but_for_case(name, branch) && !heads.iter().any(|(head, _)| head == name))
        };
        let there = || trees.iter().filter(|t| !t.prunable && !t.bare);
        // One without a commit is on a branch that is yet to be.
        let tree = there().find(|t| t.head.is_some() && t.branch.as_deref().is_some_and(is_it));
        let (commit, taken) = match tree {
            Some(tree) => self.work_in(&tree.path, tip).await?,
            None => {
                let mut taken = Taken::NoTree;
                // A rebase detaches HEAD: git lists the tree without it.
                for tree in there().filter(|t| t.branch.is_none()) {
                    let git_dir = self.git_dir_of(&tree.path).await;
                    let held = git_dir.and_then(|dir| state::held_branch(&dir));
                    if held.as_deref().is_some_and(is_it) {
                        taken = Taken::Unfinished;
                        break;
                    }
                }
                (tip, taken)
            }
        };
        let whole = matches!(taken, Taken::Committed | Taken::Uncommitted);
        Ok(Named::Branch(BranchNow {
            commit,
            taken,
            tree: tree.filter(|_| whole).map(|tree| tree.path.clone()),
        }))
    }

    /// The branches under `prefix` called `branch`, in upper or lower case.
    /// By their listed names: where files ignore case, git finds `feature/a`
    /// when asked for `Feature/A` (`show-ref --verify`, `rev-parse`).
    async fn named_like(&self, prefix: &str, branch: &str) -> Result<Vec<(String, Oid)>> {
        let cmd = self.command([
            "for-each-ref",
            "--ignore-case",
            "--format=%(objectname) %(refname)",
            &format!("{prefix}{branch}"),
        ]);
        let out = self.read(cmd).await?;
        let out = String::from_utf8_lossy(&out);
        // A name with `*` in it is a pattern to git, and finds others.
        let named = out.lines().filter_map(|line| {
            let (tip, name) = line.split_once(' ')?;
            let name = name.strip_prefix(prefix)?;
            same_but_for_case(name, branch).then_some((name.to_owned(), tip.parse().ok()?))
        });
        Ok(named.collect())
    }

    async fn git_dir_of(&self, tree: &Path) -> Option<PathBuf> {
        self.line_in(tree, &["rev-parse", "--absolute-git-dir"])
            .await
            .map(PathBuf::from)
    }

    /// The work in the tree at `path`, whose branch is at `tip`.
    async fn work_in(&self, path: &Path, tip: Oid) -> Result<(Oid, Taken)> {
        let at = |args: &[&str]| {
            self.command(args.iter().copied())
                .current_dir(path)
                .read_only()
        };
        let under_way = self
            .git_dir_of(path)
            .await
            .is_some_and(|dir| !state::detect(&dir).is_clean());
        // `stash pop` leaves conflicts with nothing under way. From the top,
        // as the agent's folder may be any.
        let unmerged = at(&["ls-files", "--unmerged", "-z", "--", ":/"]);
        if under_way || !self.runner().run(&unmerged).await?.stdout.is_empty() {
            return Ok((tip, Taken::Unfinished));
        }
        let Some(tree) = self.snapshot_tree(path).await? else {
            return Ok((tip, Taken::TooLarge));
        };
        // Not `log`: the user's settings add lines to that.
        let last = at(&["rev-list", "-1", "--format=%T %ct", &tip.to_string()]);
        let last = self.runner().run(&last).await?.stdout_str();
        let (committed, date) = last
            .lines()
            .last()
            .and_then(|line| line.split_once(' '))
            .ok_or_else(|| GfError::parse("rev-list", last.as_str()))?;
        if committed == tree.to_string() {
            return Ok((tip, Taken::Committed));
        }
        // Always the same commit for the same work, whoever the user is and
        // whether git knows a name for them. Dated as the last one: from an
        // old date, git looks for the merge base through all of the history.
        let date = format!("@{date} +0000");
        let mut wrap = at(&[
            "commit-tree",
            &tree.to_string(),
            "-p",
            &tip.to_string(),
            "-m",
            "gf merge check",
        ]);
        for who in ["AUTHOR", "COMMITTER"] {
            wrap = wrap
                .env(format!("GIT_{who}_NAME"), "gf")
                .env(format!("GIT_{who}_EMAIL"), "gf")
                .env(format!("GIT_{who}_DATE"), &date);
        }
        let commit = self.runner().run(&wrap).await?.stdout_str();
        let commit = commit
            .trim()
            .parse()
            .map_err(|_| GfError::parse("commit-tree", commit))?;
        Ok((commit, Taken::Uncommitted))
    }

    /// Whether the two commits merge, by the attributes that a merge into
    /// `into` goes by. For two branches that both go there too: whichever
    /// comes second meets the other there.
    ///
    /// Needs git 2.38, and 2.41 when `into` has no tree to run in
    /// ([`GfError::Unsupported`]).
    pub(crate) async fn try_merge(
        &self,
        ours: &Oid,
        theirs: &Oid,
        into: &BranchNow,
    ) -> Result<MergeTry> {
        let (ours, theirs) = (ours.to_string(), theirs.to_string());
        let attributes = match into.tree {
            Some(_) => None,
            None => Some(format!("--attr-source={}", into.commit)),
        };
        let cmd = self
            .command(attributes)
            .args(["merge-tree", "--write-tree", "-z", "--name-only"])
            .args(["--no-messages", &ours, &theirs])
            .current_dir(into.tree.as_deref().unwrap_or(self.cwd()))
            .read_only()
            .allow_failure();
        let out = self.runner().run(&cmd).await?;
        match out.exit_code {
            Some(0) => return Ok(MergeTry::Clean),
            Some(1) => {
                if let Some(files) = parse_conflicts(&out.stdout) {
                    return Ok(MergeTry::Conflicts(files));
                }
            }
            // It does not know the options.
            Some(129) => {
                return Err(GfError::Unsupported(if into.tree.is_some() {
                    "trying a merge needs git 2.38 or newer"
                } else {
                    "trying a merge into a branch that no worktree has ready needs git 2.41 or newer"
                }));
            }
            _ => {
                let base = self
                    .command(["merge-base", &ours, &theirs])
                    .read_only()
                    .allow_failure();
                if self.runner().run(&base).await?.exit_code == Some(1) {
                    return Ok(MergeTry::Unrelated);
                }
            }
        }
        Err(GfError::Other(format!(
            "git merge-tree: {}",
            out.stderr.trim()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TREE: &str = "99c2f57129d20f6930c9c09eb1d0df0267afbd33";

    #[test]
    fn conflicts_are_the_files_after_the_tree() {
        let out = format!("{TREE}\0src/a b.rs\0ñ\n.txt\0");
        let files = parse_conflicts(out.as_bytes()).expect("conflicts");
        assert_eq!(files, [PathBuf::from("src/a b.rs"), "ñ\n.txt".into()]);
    }

    #[test]
    fn a_conflict_without_a_file_is_still_one_and_other_output_is_none() {
        let only_tree = format!("{TREE}\0");
        assert_eq!(parse_conflicts(only_tree.as_bytes()), Some(Vec::new()));
        assert_eq!(parse_conflicts(b""), None);
        assert_eq!(parse_conflicts(b"error: something\n"), None);
    }
}
