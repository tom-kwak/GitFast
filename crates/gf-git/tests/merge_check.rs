//! Merges tried with real git, without making them.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::open;
use gf_git::{BranchNow, MergeTry, Named, Repository, Taken};
use gf_test_support::TestRepo;

const LINES: &str = "one\ntwo\nthree\n";

/// main with `shared.txt`, and the branches `a` and `b` at the same commit,
/// each in a tree of its own.
struct Trees {
    repo: TestRepo,
    r: Repository,
    _folder: tempfile::TempDir,
    a: PathBuf,
    b: PathBuf,
}

impl Trees {
    async fn new() -> Self {
        let repo = TestRepo::new();
        repo.write("shared.txt", LINES);
        repo.commit_all("base");
        let folder = tempfile::tempdir().unwrap();
        let (a, b) = (folder.path().join("a"), folder.path().join("b"));
        for (branch, path) in [("a", &a), ("b", &b)] {
            let path = path.to_str().unwrap();
            repo.git(&["worktree", "add", "-q", "-b", branch, path]);
        }
        let r = open(&repo).await;
        Self {
            repo,
            r,
            _folder: folder,
            a,
            b,
        }
    }

    async fn now(&self, branch: &str) -> BranchNow {
        let trees = self.r.worktrees().await.unwrap();
        match self.r.branch_now(branch, &trees).await.unwrap() {
            Named::Branch(now) => now,
            other => panic!("{branch}: {other:?}"),
        }
    }

    /// `other` into `one`.
    async fn merge(&self, one: &str, other: &str) -> MergeTry {
        let into = self.now(one).await;
        let other = self.now(other).await;
        let tried = self.r.try_merge(&into.commit, &other.commit, &into);
        tried.await.unwrap()
    }

    /// Git in the tree at `path`.
    fn git_in(&self, path: &std::path::Path, args: &[&str]) -> std::process::Output {
        let mut all = vec!["-C", path.to_str().unwrap()];
        all.extend(args);
        self.repo.git_output(&all)
    }
}

#[tokio::test]
async fn work_nobody_committed_conflicts_and_nothing_the_user_has_changes() {
    let t = Trees::new().await;
    std::fs::write(t.a.join("shared.txt"), "ONE\ntwo\nthree\n").unwrap();
    std::fs::write(t.a.join("new.txt"), "from a\n").unwrap();
    std::fs::write(t.b.join("shared.txt"), "1\ntwo\nthree\n").unwrap();
    std::fs::write(t.b.join("new.txt"), "from b\n").unwrap();
    let state = || {
        let refs = t.repo.git(&["for-each-ref"]);
        let of = |tree| {
            let status = t.git_in(tree, &["status", "--porcelain"]).stdout;
            let index = t.git_in(tree, &["ls-files", "-s"]).stdout;
            (
                status,
                index,
                std::fs::read(tree.join("shared.txt")).unwrap(),
            )
        };
        (refs, of(&t.a), of(&t.b))
    };
    let before = state();

    assert_eq!(t.now("a").await.taken, Taken::Uncommitted);
    let files = vec![PathBuf::from("new.txt"), PathBuf::from("shared.txt")];
    assert_eq!(t.merge("a", "b").await, MergeTry::Conflicts(files));
    assert_eq!(t.merge("a", "main").await, MergeTry::Clean);
    assert_eq!(state(), before);
    // The same work is the same commit: asking again adds no objects.
    assert_eq!(t.now("a").await, t.now("a").await);
}

#[tokio::test]
async fn changes_to_different_lines_and_files_merge() {
    let t = Trees::new().await;
    let far = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
    std::fs::write(t.a.join("shared.txt"), far).unwrap();
    std::fs::write(t.b.join("other.txt"), "b\n").unwrap();
    assert_eq!(t.merge("a", "b").await, MergeTry::Clean);
}

#[tokio::test]
async fn each_branch_tells_how_much_of_its_work_was_taken() {
    let t = Trees::new().await;
    let tip = t.repo.head();
    let now = t.now("a").await;
    assert_eq!((now.commit.to_string(), now.taken), (tip, Taken::Committed));

    t.repo.git(&["branch", "bare-tip"]);
    assert_eq!(t.now("bare-tip").await.taken, Taken::NoTree);

    let big = std::fs::File::create(t.a.join("build.bin")).unwrap();
    big.set_len(gf_git::ops::undo::MAX_SAVED_BYTES + 1).unwrap();
    assert_eq!(t.now("a").await.taken, Taken::TooLarge);
}

#[tokio::test]
async fn files_with_conflict_markers_are_not_taken_for_work() {
    let t = Trees::new().await;
    for (tree, line) in [(&t.a, "A"), (&t.b, "B")] {
        std::fs::write(tree.join("shared.txt"), format!("{line}\ntwo\nthree\n")).unwrap();
        assert!(t.git_in(tree, &["commit", "-qam", line]).status.success());
    }
    let tip = |branch: &str| t.repo.git(&["rev-parse", branch]).trim().to_owned();
    // A rebase that stops leaves HEAD on no branch.
    assert!(!t.git_in(&t.a, &["rebase", "b"]).status.success());
    let now = t.now("a").await;
    let unfinished = |branch| (tip(branch), Taken::Unfinished);
    assert_eq!((now.commit.to_string(), now.taken), unfinished("a"));
    assert!(t.git_in(&t.a, &["rebase", "--abort"]).status.success());

    assert!(!t.git_in(&t.b, &["merge", "a"]).status.success());
    let now = t.now("b").await;
    assert_eq!((now.commit.to_string(), now.taken), unfinished("b"));
    assert!(t.git_in(&t.b, &["merge", "--abort"]).status.success());

    // Conflicts with nothing under way.
    std::fs::write(t.b.join("shared.txt"), "stashed\ntwo\nthree\n").unwrap();
    assert!(t.git_in(&t.b, &["stash", "-q"]).status.success());
    std::fs::write(t.b.join("shared.txt"), "later\ntwo\nthree\n").unwrap();
    assert!(
        t.git_in(&t.b, &["commit", "-qam", "later"])
            .status
            .success()
    );
    assert!(!t.git_in(&t.b, &["stash", "pop"]).status.success());
    let now = t.now("b").await;
    assert_eq!((now.commit.to_string(), now.taken), unfinished("b"));
}

#[tokio::test]
async fn only_the_exact_name_of_a_branch_is_one() {
    let t = Trees::new().await;
    t.repo
        .git(&["update-ref", "refs/remotes/origin/far", "HEAD"]);
    t.repo.git(&["tag", "v1"]);
    let trees = t.r.worktrees().await.unwrap();
    for name in [
        "nope",
        "main~0",
        "main^{commit}",
        "v1",
        "HEAD",
        "",
        "-h",
        "../tags/v1",
    ] {
        let there = t.r.branch_now(name, &trees).await.unwrap();
        assert_eq!(there, Named::Nothing, "{name}");
    }
    assert_eq!(t.now("origin/far").await.taken, Taken::NoTree);
}

#[tokio::test]
async fn histories_with_nothing_in_common_are_told_apart_from_clean() {
    let t = Trees::new().await;
    t.repo.git(&["switch", "-q", "--orphan", "island"]);
    t.repo.write("island.txt", "alone\n");
    t.repo.commit_all("island");
    assert_eq!(t.merge("island", "a").await, MergeTry::Unrelated);
}

#[cfg(unix)]
#[tokio::test]
async fn a_git_too_old_for_it_is_an_error_and_never_clean() {
    use std::os::unix::fs::PermissionsExt;

    let t = Trees::new().await;
    let folder = tempfile::tempdir().unwrap();
    let old = folder.path().join("git");
    // What git before 2.38 does with options it does not know.
    let script = "#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = merge-tree ] && exit 129; done\nexec git \"$@\"\n";
    std::fs::write(&old, script).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    let runner = common::runner(&t.repo).with_git_path(&old);
    let r = Repository::open(t.repo.path(), runner).await.unwrap();
    let tip = t.now("a").await.commit;
    t.repo.git(&["branch", "no-tree"]);
    for (into, needs) in [("a", "git 2.38"), ("no-tree", "git 2.41")] {
        let into = t.now(into).await;
        let refused = r.try_merge(&tip, &tip, &into).await.unwrap_err();
        assert!(refused.to_string().contains(needs), "{refused}");
    }
}

#[tokio::test]
async fn a_branch_is_not_taken_for_one_in_another_case() {
    let t = Trees::new().await;
    std::fs::write(t.a.join("shared.txt"), "ONE\ntwo\nthree\n").unwrap();
    let trees = t.r.worktrees().await.unwrap();
    t.repo
        .git(&["update-ref", "refs/remotes/origin/far", "HEAD"]);
    for (asked, there) in [("A", "a"), ("Origin/Far", "origin/far")] {
        let found = t.r.branch_now(asked, &trees).await.unwrap();
        assert_eq!(found, Named::OtherCase(there.into()));
    }
}

#[tokio::test]
async fn a_tree_that_has_its_branch_in_another_case_is_still_its_tree() {
    let t = Trees::new().await;
    if !t.repo.path().join(".GIT").exists() {
        return; // Files do not ignore case here: git would not do it.
    }
    t.repo.git(&["branch", "feature/c"]);
    let folder = tempfile::tempdir().unwrap();
    let tree = folder.path().join("c");
    let path = tree.to_str().unwrap();
    t.repo.git(&["worktree", "add", "-q", path, "Feature/C"]);
    std::fs::write(tree.join("shared.txt"), "ONE\ntwo\nthree\n").unwrap();
    assert_eq!(t.now("feature/c").await.taken, Taken::Uncommitted);
}

#[tokio::test]
async fn the_attributes_are_those_of_the_branch_the_others_go_into() {
    let t = Trees::new().await;
    std::fs::write(t.a.join("shared.txt"), "A\ntwo\nthree\n").unwrap();
    std::fs::write(t.b.join("shared.txt"), "B\ntwo\nthree\n").unwrap();
    let conflict = MergeTry::Conflicts(vec!["shared.txt".into()]);
    let union = |tree: &std::path::Path| {
        std::fs::write(tree.join(".gitattributes"), "shared.txt merge=union\n").unwrap();
    };
    // Those of the tab's tree have no say.
    union(t.repo.path());
    t.repo.commit_all("union");
    assert_eq!(t.merge("a", "b").await, conflict);
    // `a` with `b` on their way into main meet there.
    let (main, a, b) = (t.now("main").await, t.now("a").await, t.now("b").await);
    let there = |into| t.r.try_merge(&a.commit, &b.commit, into);
    assert_eq!(there(&main).await.unwrap(), MergeTry::Clean);
    // The same with no tree on it.
    t.repo.git(&["branch", "union"]);
    t.repo.git(&["branch", "plain", "HEAD~1"]);
    let (union_tip, plain) = (t.now("union").await, t.now("plain").await);
    assert_eq!((&union_tip.tree, &plain.tree), (&None, &None));
    assert_eq!(there(&union_tip).await.unwrap(), MergeTry::Clean);
    assert_eq!(there(&plain).await.unwrap(), conflict);
    // Not committed yet, but a merge there goes by them.
    union(&t.a);
    assert_eq!(t.merge("a", "b").await, MergeTry::Clean);
}

/// Dated 1970, git would look for the merge base through all of the history.
#[tokio::test]
async fn work_nobody_committed_is_dated_as_the_last_commit() {
    let t = Trees::new().await;
    // It adds lines to what `git log` says.
    t.repo.git(&["config", "log.showSignature", "true"]);
    std::fs::write(t.a.join("new.txt"), "new\n").unwrap();
    let now = t.now("a").await;
    assert_eq!(now.taken, Taken::Uncommitted);
    let date = |of: &str| {
        let line = t.git_in(&t.a, &["rev-list", "-1", "--format=%ct", of]);
        String::from_utf8(line.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap()
            .to_owned()
    };
    assert_eq!(date(&now.commit.to_string()), date("a"));
    assert_eq!(t.now("a").await.commit, now.commit, "the same work again");
}

/// Why nobody may be told that a tree has nothing uncommitted.
#[tokio::test]
async fn changes_inside_a_submodule_are_not_in_a_snapshot() {
    let t = Trees::new().await;
    let inner = TestRepo::new();
    inner.write("in.txt", "in\n");
    inner.commit_all("inner");
    let from = inner.path().to_str().unwrap();
    let add = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        from,
        "sub",
    ];
    let added = t.git_in(&t.a, &add);
    assert!(added.status.success(), "{added:?}");
    assert!(t.git_in(&t.a, &["commit", "-qam", "sub"]).status.success());
    std::fs::write(t.a.join("sub/in.txt"), "changed\n").unwrap();
    assert_eq!(t.now("a").await.taken, Taken::Committed);
}
