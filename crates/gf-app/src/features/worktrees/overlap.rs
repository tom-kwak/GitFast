//! Files two worktrees both change: merging their work may conflict.
//!
//! Two trees can only conflict on files both changed since they split. A
//! tree is compared with each other tree in one of two ways:
//!
//! - **Its base is checked out there** (`feature/x` and `develop`): its
//!   own work (commits since the base and uncommitted changes) against what
//!   the base tree changed after `feature/x` split off (the base's newer
//!   commits and its uncommitted changes). The warning goes on `feature/x`
//!   only: that is the work which merges into the other, and updating it
//!   from the base is what the user does next. The base tree's own commits
//!   that `feature/x` already has are not counted: they cannot conflict.
//! - **Otherwise** (`feature/a` and `feature/b`, both from `develop`):
//!   each tree's own work against the other's, shown on both, since either
//!   may be merged first.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gf_core::model::Oid;
use gf_git::{Repository, WorktreeStatus};

use crate::widgets::format;

/// Files a tree changes that other trees change too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    /// Different files shared with any other tree.
    pub files: usize,
    /// Who changes them: the other tree's name when there is one, else
    /// `3 worktrees`.
    pub with: String,
    /// One line per other tree: its name and the shared files.
    pub tip: String,
}

impl Overlap {
    /// `⚠ 1 file also changed in develop`.
    pub fn badge(&self) -> String {
        let files = format::count(u64::try_from(self.files).unwrap_or(u64::MAX), "file");
        format!("⚠ {files} also changed in {}", self.with)
    }

    /// `⚠ 1 shared`: [`Self::badge`] where that does not fit.
    pub fn short_badge(&self) -> String {
        format!("⚠ {} shared", self.files)
    }
}

/// One tree, as [`overlaps`] compares it.
#[derive(Debug, Default)]
pub struct Side<'a> {
    pub name: &'a str,
    /// Its work: files changed by its commits since its base and by its
    /// uncommitted changes, sorted. `None` when unknown.
    pub touched: Option<&'a [PathBuf]>,
    /// The tree that has this tree's base checked out, and the sorted files
    /// that tree changed after this one split off from it.
    pub base: Option<BaseSide>,
}

type BaseSide = (usize, Arc<[PathBuf]>);

/// Shared files shown per other tree before `(+n)`.
const SHOWN: usize = 3;

/// For each tree, the exact paths it changes that other trees change too,
/// by tree (see the module docs for which changes count).
pub fn overlaps(sides: &[Side<'_>]) -> Vec<Option<Overlap>> {
    sides
        .iter()
        .enumerate()
        .map(|(i, side)| {
            let mine = side.touched?;
            let mut all = std::collections::HashSet::new();
            let mut lines = Vec::new();
            let mut base = None;
            for (j, other) in sides.iter().enumerate().filter(|(j, _)| *j != i) {
                let is_base = side.base.as_ref().is_some_and(|(b, _)| *b == j);
                let (shared, label) = match &side.base {
                    Some((_, theirs)) if is_base => {
                        let label = format!("{}, since this branch split off", other.name);
                        (shared_files(mine, theirs), label)
                    }
                    // `other` merges into this tree: the warning is its own.
                    _ if other.base.as_ref().is_some_and(|(b, _)| *b == i) => continue,
                    _ => match other.touched {
                        Some(theirs) => (shared_files(mine, theirs), other.name.to_owned()),
                        None => continue,
                    },
                };
                if shared.is_empty() {
                    continue;
                }
                if is_base {
                    base = Some(other.name);
                }
                let shown: Vec<String> = shared
                    .iter()
                    .take(SHOWN)
                    .map(|p| format::repo_path(p))
                    .collect();
                let more = match shared.len().saturating_sub(SHOWN) {
                    0 => String::new(),
                    n => format!(" (+{n})"),
                };
                lines.push((other.name, format!("{label}: {}{more}", shown.join(", "))));
                all.extend(shared);
            }
            if all.is_empty() {
                return None;
            }
            let with = match lines.as_slice() {
                [(name, _)] => (*name).to_owned(),
                _ => format!("{} worktrees", lines.len()),
            };
            let mut tip = vec!["other worktrees changed these files too".to_owned()];
            tip.extend(lines.into_iter().map(|(_, line)| line));
            tip.push(match base {
                Some(base) => format!("merging may conflict: update from {base} first"),
                None => "merging both may conflict".to_owned(),
            });
            Some(Overlap {
                files: all.len(),
                with,
                tip: tip.join("\n"),
            })
        })
        .collect()
}

/// For each tree whose base is checked out in another tree, that tree and
/// the files it changed after this one split off: its commits since the
/// merge base and its uncommitted changes. `branches` are the trees'
/// checked-out branches. Compatible comparisons share their path lists
/// for this poll, including a single diff per pair of commit IDs.
pub async fn base_sides(
    repo: &Repository,
    statuses: &[Result<WorktreeStatus, String>],
    branches: &[Option<String>],
) -> Vec<Option<BaseSide>> {
    read_base_sides(statuses, branches, |fork, head| async move {
        repo.changed_between(fork, head).await.ok()
    })
    .await
}

async fn read_base_sides<'a, Read>(
    statuses: &'a [Result<WorktreeStatus, String>],
    branches: &[Option<String>],
    read_diff: impl Fn(&'a Oid, &'a Oid) -> Read,
) -> Vec<Option<BaseSide>>
where
    Read: Future<Output = Option<Vec<PathBuf>>>,
{
    let comparisons: Vec<_> = statuses
        .iter()
        .map(|status| {
            let status = status.as_ref().ok()?;
            let fork = status.merge_base.as_ref()?;
            let base = status.base.as_deref()?;
            let index = branches
                .iter()
                .position(|branch| branch.as_deref() == Some(base))?;
            let there = statuses.get(index)?.as_ref().ok()?;
            let head = &there.last_commit.as_ref()?.id;
            Some((index, (fork, head), &there.uncommitted))
        })
        .collect();
    let pairs: HashSet<_> = comparisons
        .iter()
        .flatten()
        .map(|&(_, pair, _)| pair)
        .collect();
    let reads = pairs.into_iter().map(|(fork, head)| {
        let read_diff = &read_diff;
        async move {
            let paths = if fork == head {
                Some(Vec::new())
            } else {
                read_diff(fork, head).await
            };
            ((fork, head), paths)
        }
    });
    let diffs: HashMap<_, _> = iced::futures::future::join_all(reads)
        .await
        .into_iter()
        .collect();
    let mut combined: HashMap<_, Arc<[PathBuf]>> = HashMap::new();
    comparisons
        .into_iter()
        .map(|comparison| {
            let (index, pair, uncommitted) = comparison?;
            let paths = diffs.get(&pair)?.as_ref()?;
            let changed = combined.entry((index, pair)).or_insert_with(|| {
                let mut changed = paths.clone();
                changed.extend(uncommitted.iter().cloned());
                changed.sort_unstable();
                changed.dedup();
                changed.into()
            });
            Some((index, Arc::clone(changed)))
        })
        .collect()
}

/// Intersects two sorted file lists, scanning the smaller one.
fn shared_files<'a>(mine: &'a [PathBuf], theirs: &'a [PathBuf]) -> Vec<&'a Path> {
    let (smaller, larger) = if mine.len() <= theirs.len() {
        (mine, theirs)
    } else {
        (theirs, mine)
    };
    smaller
        .iter()
        .filter(|path| larger.binary_search(path).is_ok())
        .map(PathBuf::as_path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    fn side<'a>(name: &'a str, touched: &'a [PathBuf]) -> Side<'a> {
        Side {
            name,
            touched: Some(touched),
            base: None,
        }
    }

    #[tokio::test]
    async fn base_sides_share_reads_and_keep_each_base_trees_uncommitted_paths() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let fork: Oid = "1".repeat(40).parse().expect("valid oid");
        let head: Oid = "2".repeat(40).parse().expect("valid oid");
        let checked_out = |dirty: &str| {
            Ok(WorktreeStatus {
                last_commit: Some(gf_git::LastCommit {
                    id: head.clone(),
                    subject: String::new(),
                    time: 0,
                }),
                uncommitted: paths(&[dirty, "committed"]),
                ..WorktreeStatus::default()
            })
        };
        let topic = |base: &str| {
            Ok(WorktreeStatus {
                merge_base: Some(fork.clone()),
                base: Some(base.to_owned()),
                ..WorktreeStatus::default()
            })
        };
        let statuses = [
            checked_out("dirty-main"),
            checked_out("dirty-develop"),
            topic("main"),
            topic("main"),
            topic("develop"),
        ];
        let branches = [
            Some("main".into()),
            Some("develop".into()),
            None,
            None,
            None,
        ];
        let reads = AtomicUsize::new(0);
        let sides = read_base_sides(&statuses, &branches, |from, to| {
            let (fork, head, reads) = (&fork, &head, &reads);
            async move {
                assert_eq!(from, fork);
                assert_eq!(to, head);
                reads.fetch_add(1, Ordering::Relaxed);
                Some(paths(&["committed"]))
            }
        })
        .await;
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        let main = sides[2].as_ref().expect("main base side");
        let main_again = sides[3].as_ref().expect("second main base side");
        let develop = sides[4].as_ref().expect("develop base side");
        assert!(sides[..2].iter().all(Option::is_none));
        assert_eq!(main.0, 0);
        assert_eq!(main.1.as_ref(), paths(&["committed", "dirty-main"]));
        assert!(Arc::ptr_eq(&main.1, &main_again.1));
        assert_eq!(develop.0, 1);
        assert_eq!(develop.1.as_ref(), paths(&["committed", "dirty-develop"]));
    }

    #[test]
    fn only_identical_paths_are_shared() {
        let a = paths(&["new/left.rs", "src/a.rs", "src/b.rs"]);
        let b = paths(&["new/right.rs", "src/a.rs"]);
        assert_eq!(shared_files(&a, &b), [Path::new("src/a.rs")]);
        assert_eq!(shared_files(&b, &a), [Path::new("src/a.rs")]);
    }

    #[test]
    fn overlaps_count_files_once_and_name_each_other_tree() {
        let a = paths(&["f1", "f2", "f3", "f4", "f5"]);
        let b = paths(&["f1", "f2", "f3", "f4"]);
        let c = paths(&["f1", "x"]);
        let d = paths(&["y"]);
        let mut sides = vec![side("a", &a), side("b", &b), side("c", &c), side("d", &d)];
        sides.push(Side {
            name: "e",
            ..Side::default()
        });
        let found = overlaps(&sides);
        let a = found[0].as_ref().expect("a overlaps");
        assert_eq!(a.files, 4);
        assert_eq!(a.badge(), "⚠ 4 files also changed in 2 worktrees");
        assert_eq!(
            a.tip,
            "other worktrees changed these files too\n\
             b: f1, f2, f3 (+1)\n\
             c: f1\n\
             merging both may conflict"
        );
        let c = found[2].as_ref().expect("c overlaps");
        assert_eq!((c.files, c.with.as_str()), (1, "2 worktrees"));
        assert!(found[3].is_none(), "nothing shared");
        assert!(found[4].is_none(), "unknown: not compared");
    }

    /// `develop` is clean but its commits since `feature` split off change
    /// what `feature` edits; its older commits (`old.rs`, already in
    /// `feature`) and its work against `main` do not count, and `develop`
    /// itself shows nothing.
    #[test]
    fn a_tree_is_warned_about_its_base_and_the_base_is_not() {
        let develop = paths(&["new.rs", "old.rs", "term.rs"]);
        let feature = paths(&["old.rs", "term.rs"]);
        let sibling = paths(&["old.rs"]);
        let sides = [
            side("develop", &develop),
            Side {
                base: Some((0, paths(&["new.rs", "term.rs"]).into())),
                ..side("feature", &feature)
            },
            Side {
                base: Some((0, paths(&["new.rs"]).into())),
                ..side("sibling", &sibling)
            },
        ];
        let found = overlaps(&sides);
        assert!(found[0].is_none(), "the base is not warned: {:?}", found[0]);
        let feature = found[1].as_ref().expect("feature overlaps");
        assert_eq!(feature.badge(), "⚠ 2 files also changed in 2 worktrees");
        assert_eq!(
            feature.tip,
            "other worktrees changed these files too\n\
             develop, since this branch split off: term.rs\n\
             sibling: old.rs\n\
             merging may conflict: update from develop first"
        );
        let sibling = found[2].as_ref().expect("sibling overlaps feature");
        assert_eq!(sibling.badge(), "⚠ 1 file also changed in feature");
        assert!(sibling.tip.ends_with("merging both may conflict"));
    }

    #[test]
    fn nothing_new_on_the_base_means_no_warning() {
        let develop = paths(&["term.rs"]);
        let feature = paths(&["term.rs"]);
        let sides = [
            side("develop", &develop),
            Side {
                base: Some((0, Arc::default())),
                ..side("feature", &feature)
            },
        ];
        assert_eq!(overlaps(&sides), [None, None]);
    }
}
