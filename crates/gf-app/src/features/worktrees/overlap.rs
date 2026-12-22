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
//!
//! The paths found so are candidates. [`Repository::both_changed`] then
//! compares the two trees with each other: a file counts only when both
//! changed it since *their* commits split (not when one tree has the
//! other's commits) and it is not the same in both by now.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gf_core::model::Oid;
use gf_git::{Repository, TreeAt, TreePair, WorktreeStatus};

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

/// One tree, as [`pairs`] compares it.
#[derive(Debug, Default)]
struct Side<'a> {
    /// Its work: files changed by its commits since its base and by its
    /// uncommitted changes, sorted. `None` when unknown.
    touched: Option<&'a [PathBuf]>,
    /// The tree that has this tree's base checked out, and the sorted files
    /// that tree changed after this one split off from it.
    base: Option<BaseSide>,
}

type BaseSide = (usize, Arc<[PathBuf]>);

/// Shared files shown per other tree before `(+n)`.
const SHOWN: usize = 3;

/// Two trees whose work has paths in common.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pair {
    ours: usize,
    theirs: usize,
    /// `theirs` has the base of `ours` checked out: only `ours` is warned.
    base: bool,
    paths: Vec<PathBuf>,
}

/// Every two trees that change the same paths (see the module docs for
/// which changes count).
fn pairs(sides: &[Side<'_>]) -> Vec<Pair> {
    let base_of = |i: usize| sides[i].base.as_ref().map(|(b, _)| *b);
    let mut pairs = Vec::new();
    for (i, side) in sides.iter().enumerate() {
        let Some(mine) = side.touched else {
            continue;
        };
        for (j, other) in sides.iter().enumerate().filter(|(j, _)| *j != i) {
            let (theirs, base) = match &side.base {
                Some((b, theirs)) if *b == j => (Some(&**theirs), true),
                // `other` merges into this tree: the warning is its own.
                _ if base_of(j) == Some(i) => continue,
                // Seen from the other side already.
                _ if j < i => continue,
                _ => (other.touched, false),
            };
            let paths = theirs.map_or_else(Vec::new, |theirs| shared_files(mine, theirs));
            if !paths.is_empty() {
                pairs.push(Pair {
                    ours: i,
                    theirs: j,
                    base,
                    paths: paths.into_iter().map(Path::to_path_buf).collect(),
                });
            }
        }
    }
    pairs
}

/// The warning of each tree in `names`, from the pairs it is in.
fn overlaps(names: &[String], pairs: &[Pair]) -> Vec<Option<Overlap>> {
    names
        .iter()
        .enumerate()
        .map(|(i, _)| {
            // The other tree, whether it is the base, and the files.
            let mut others: Vec<_> = pairs
                .iter()
                .filter(|p| !p.paths.is_empty())
                .filter_map(|p| match p {
                    p if p.ours == i => Some((p.theirs, p.base, &p.paths)),
                    p if p.theirs == i && !p.base => Some((p.ours, false, &p.paths)),
                    _ => None,
                })
                .collect();
            others.sort_unstable_by_key(|(other, ..)| *other);
            let with = match others.as_slice() {
                [] => return None,
                [(other, ..)] => names[*other].clone(),
                _ => format!("{} worktrees", others.len()),
            };
            let mut all = HashSet::new();
            let mut base = None;
            let mut tip = vec!["other worktrees changed these files too".to_owned()];
            for (other, is_base, paths) in others {
                let name = &names[other];
                let shown: Vec<String> = paths
                    .iter()
                    .take(SHOWN)
                    .map(|p| format::repo_path(p))
                    .collect();
                let more = match paths.len().saturating_sub(SHOWN) {
                    0 => String::new(),
                    n => format!(" (+{n})"),
                };
                let since = if is_base {
                    base = Some(name);
                    ", since this branch split off"
                } else {
                    ""
                };
                tip.push(format!("{name}{since}: {}{more}", shown.join(", ")));
                all.extend(paths);
            }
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

/// A tree read for its card.
pub struct Tree {
    pub path: PathBuf,
    pub name: String,
    /// The branch checked out there.
    pub branch: Option<String>,
    pub status: Result<WorktreeStatus, String>,
}

/// The warning of each tree, in the order of `trees`, which it hands back.
pub async fn find(repo: &Repository, trees: Vec<Tree>) -> (Vec<Tree>, Vec<Option<Overlap>>) {
    let bases = base_sides(repo, &trees).await;
    let count = trees.len();
    // Large trees have long lists: not on the async threads.
    let found = tokio::task::spawn_blocking(move || {
        let sides: Vec<_> = trees
            .iter()
            .zip(bases)
            .map(|(t, base)| Side {
                touched: t.status.as_ref().ok().and_then(|s| s.touched.as_deref()),
                base,
            })
            .collect();
        let pairs = pairs(&sides);
        let compare: Vec<_> = pairs.iter().map(|p| tree_pair(&trees, p)).collect();
        (trees, pairs, compare)
    })
    .await;
    let Ok((trees, mut pairs, compare)) = found else {
        return (Vec::new(), vec![None; count]);
    };
    if !pairs.is_empty() {
        match repo.both_changed(&compare).await {
            Ok(paths) => {
                for (pair, paths) in pairs.iter_mut().zip(paths) {
                    pair.paths = paths;
                }
            }
            // Warn about too many files rather than none.
            Err(e) => tracing::warn!(error = %e, "shared files compared by path only"),
        }
    }
    let names: Vec<_> = trees.iter().map(|t| t.name.clone()).collect();
    let overlaps = overlaps(&names, &pairs);
    (trees, overlaps)
}

fn tree_pair(trees: &[Tree], pair: &Pair) -> TreePair {
    let at = |i: usize, as_base: bool| {
        let status = trees[i].status.as_ref().ok();
        let head = status.and_then(|s| {
            if as_base {
                base_tip(s)
            } else {
                s.last_commit.as_ref().map(|c| &c.id)
            }
        });
        TreeAt {
            path: trees[i].path.clone(),
            head: head.cloned(),
            uncommitted: status.map_or_else(HashSet::new, |s| {
                shared_files(&pair.paths, &s.uncommitted)
                    .into_iter()
                    .map(Path::to_path_buf)
                    .collect()
            }),
        }
    };
    TreePair {
        ours: at(pair.ours, false),
        theirs: at(pair.theirs, pair.base),
        paths: pair.paths.clone(),
    }
}

/// The commit of the branch a tree has checked out. During a rebase or
/// bisect HEAD is elsewhere for a while, but the branch is not.
fn base_tip(status: &WorktreeStatus) -> Option<&Oid> {
    status
        .held
        .as_ref()
        .map(|(_, tip)| tip)
        .or_else(|| status.last_commit.as_ref().map(|c| &c.id))
}

/// For each tree whose base is checked out in another tree, that tree and
/// the files it changed after this one split off: its commits since the
/// merge base and its uncommitted changes. Compatible comparisons share
/// their path lists for this poll, including a single diff per pair of
/// commit IDs.
async fn base_sides(repo: &Repository, trees: &[Tree]) -> Vec<Option<BaseSide>> {
    read_base_sides(trees, |fork, head| async move {
        repo.changed_between(fork, head).await.ok()
    })
    .await
}

async fn read_base_sides<'a, Read>(
    trees: &'a [Tree],
    read_diff: impl Fn(&'a Oid, &'a Oid) -> Read,
) -> Vec<Option<BaseSide>>
where
    Read: Future<Output = Option<Vec<PathBuf>>>,
{
    let holds = |tree: &Tree, base: &str| {
        let held = tree.status.as_ref().ok().and_then(|s| s.held.as_ref());
        held.is_some_and(|(branch, _)| branch == base)
    };
    let comparisons: Vec<_> = trees
        .iter()
        .enumerate()
        .map(|(i, tree)| {
            let status = tree.status.as_ref().ok()?;
            let fork = status.merge_base.as_ref()?;
            let base = status.base.as_deref()?;
            let index = trees
                .iter()
                .position(|t| t.branch.as_deref() == Some(base) || holds(t, base))
                .filter(|index| *index != i)?;
            let there = trees[index].status.as_ref().ok()?;
            let head = base_tip(there)?;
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

    /// The warnings when every candidate stands.
    fn overlaps_of(sides: &[(&str, Side<'_>)]) -> Vec<Option<Overlap>> {
        let names: Vec<_> = sides.iter().map(|(name, _)| (*name).to_owned()).collect();
        let sides: Vec<_> = sides
            .iter()
            .map(|(_, s)| Side {
                touched: s.touched,
                base: s.base.clone(),
            })
            .collect();
        overlaps(&names, &pairs(&sides))
    }

    fn side(touched: &[PathBuf]) -> Side<'_> {
        Side {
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
        let branches = [Some("main"), Some("develop"), None, None, None];
        let trees: Vec<_> = statuses
            .into_iter()
            .zip(branches)
            .map(|(status, branch)| Tree {
                path: PathBuf::new(),
                name: String::new(),
                branch: branch.map(str::to_owned),
                status,
            })
            .collect();
        let reads = AtomicUsize::new(0);
        let sides = read_base_sides(&trees, |from, to| {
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
        let mut sides = vec![
            ("a", side(&a)),
            ("b", side(&b)),
            ("c", side(&c)),
            ("d", side(&d)),
        ];
        sides.push(("e", Side::default()));
        let found = overlaps_of(&sides);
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
            ("develop", side(&develop)),
            (
                "feature",
                Side {
                    base: Some((0, paths(&["new.rs", "term.rs"]).into())),
                    ..side(&feature)
                },
            ),
            (
                "sibling",
                Side {
                    base: Some((0, paths(&["new.rs"]).into())),
                    ..side(&sibling)
                },
            ),
        ];
        let found = overlaps_of(&sides);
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
            ("develop", side(&develop)),
            (
                "feature",
                Side {
                    base: Some((0, Arc::default())),
                    ..side(&feature)
                },
            ),
        ];
        assert_eq!(overlaps_of(&sides), [None, None]);
    }
}
