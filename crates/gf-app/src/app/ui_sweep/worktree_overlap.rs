//! Shared-file badges with real linked worktrees and background status reads.

use std::path::Path;

use super::{Message, Ui, two_trees, worktrees};

fn card<'a>(ui: &'a Ui, path: &Path) -> &'a worktrees::Card {
    ui.app.tabs[0]
        .worktrees
        .cards()
        .iter()
        .find(|c| c.tree.path == path)
        .expect("worktree card")
}

fn assert_shared_file(ui: &Ui, a: &Path, b: &Path, path: &str) {
    for (tree, other) in [(a, "fix"), (b, "feat")] {
        let overlap = card(ui, tree).overlap.as_ref().expect("shared file");
        assert_eq!(overlap.files, 1);
        assert!(overlap.tip.contains(&format!("{other}: {path}\n")));
    }
}

#[tokio::test]
async fn untracked_worktree_files_match_by_path_before_and_after_commit() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    for (tree, name) in [(&a, "left.txt"), (&b, "right.txt")] {
        std::fs::create_dir(tree.join("pkg")).expect("folder");
        std::fs::write(tree.join("pkg").join(name), "change\n").expect("file");
    }
    let _ = ui.send(Message::WorktreePoll).await;
    assert!(card(&ui, &a).overlap.is_none());
    assert!(card(&ui, &b).overlap.is_none());

    std::fs::write(b.join("pkg/left.txt"), "other change\n").expect("shared file");
    let _ = ui.send(Message::WorktreePoll).await;
    assert_shared_file(&ui, &a, &b, "pkg/left.txt");

    let dir = b.to_str().expect("worktree path");
    ui.fixture.repo.git(&["-C", dir, "add", "pkg"]);
    ui.fixture
        .repo
        .git(&["-C", dir, "commit", "-qm", "add pkg files"]);
    let _ = ui.send(Message::WorktreePoll).await;
    assert_shared_file(&ui, &a, &b, "pkg/left.txt");

    // This config routes worktree status through the CLI.
    ui.fixture
        .repo
        .git(&["config", "diff.ignoreSubmodules", "none"]);
    let _ = ui.send(Message::WorktreePoll).await;
    assert_shared_file(&ui, &a, &b, "pkg/left.txt");
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

#[tokio::test]
async fn a_worktree_read_error_clears_both_shared_badges() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    for (tree, text) in [(&a, "feat\n"), (&b, "fix\n")] {
        std::fs::write(tree.join("shared.txt"), text).expect("file");
    }
    let _ = ui.send(Message::WorktreePoll).await;
    assert_shared_file(&ui, &a, &b, "shared.txt");

    let moved = tempfile::tempdir().expect("temporary folder");
    let away = moved.path().join("feat");
    std::fs::rename(&a, &away).expect("move worktree away");
    let _ = ui.send(Message::WorktreePoll).await;
    assert!(card(&ui, &a).error.is_some());
    assert!(card(&ui, &a).status.is_none());
    assert!(card(&ui, &a).overlap.is_none());
    assert!(card(&ui, &b).overlap.is_none());

    std::fs::rename(away, &a).expect("restore worktree");
    let _ = ui.send(Message::WorktreePoll).await;
    assert!(card(&ui, &a).error.is_none());
    assert_shared_file(&ui, &a, &b, "shared.txt");
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

#[tokio::test]
async fn shared_files_are_detected_in_worktrees_with_more_than_two_thousand_changes() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    std::fs::write(a.join("shared.txt"), "feat\n").expect("file");
    std::fs::write(b.join("shared.txt"), "fix\n").expect("file");
    for i in 0..2000 {
        std::fs::write(b.join(format!("fix-{i}.txt")), "fix\n").expect("file");
    }
    let dir = b.to_str().expect("worktree path");
    ui.fixture.repo.git(&["-C", dir, "add", "-A"]);
    ui.fixture
        .repo
        .git(&["-C", dir, "commit", "-qm", "many files"]);
    let _ = ui.send(Message::WorktreePoll).await;
    assert_shared_file(&ui, &a, &b, "shared.txt");
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

fn commit(ui: &Ui, tree: &Path, file: &str, text: &str) {
    std::fs::write(tree.join(file), text).expect("file");
    git(ui, tree, &["add", "-A"]);
    // The folder too: the same commit made in two trees would be one commit.
    let message = format!("{file} in {}", tree.display());
    git(ui, tree, &["commit", "-qm", &message]);
}

fn git(ui: &Ui, tree: &Path, args: &[&str]) {
    let mut all = vec!["-C", tree.to_str().expect("worktree path")];
    all.extend(args);
    ui.fixture.repo.git(&all);
}

/// Reads the trees again, through gix and then through the CLI, and checks
/// the number of shared files on the cards of `a` and `b`.
async fn assert_shared(ui: &mut Ui, (a, b): (&Path, &Path), want: (usize, usize), what: &str) {
    for cli in [false, true] {
        if cli {
            let set = ["config", "diff.ignoreSubmodules", "none"];
            ui.fixture.repo.git(&set);
        }
        let _ = ui.send(Message::WorktreePoll).await;
        let shared = |tree| {
            let card = card(ui, tree);
            assert!(card.status.is_some(), "{what}: read");
            card.overlap.as_ref().map_or(0, |o| o.files)
        };
        assert_eq!((shared(a), shared(b)), want, "{what} (cli status: {cli})");
    }
    let unset = ["config", "--unset", "diff.ignoreSubmodules"];
    ui.fixture.repo.git(&unset);
}

#[tokio::test]
async fn commits_one_tree_took_from_the_other_are_not_shared() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    let trees = (a.as_path(), b.as_path());
    commit(&ui, &a, "f.txt", "feat\n");
    git(&ui, &b, &["merge", "-q", "feat"]);
    assert_shared(&mut ui, trees, (0, 0), "fix has feat's commit").await;
    commit(&ui, &b, "f.txt", "fix\n");
    assert_shared(&mut ui, trees, (0, 0), "only fix went on").await;
    std::fs::write(a.join("f.txt"), "feat again\n").expect("file");
    assert_shared(&mut ui, trees, (1, 1), "both went on").await;
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

/// `fix` is made from `mid`, made from `feat`; no tree has `mid`.
#[tokio::test]
async fn commits_from_the_base_of_the_base_are_not_shared() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    let trees = (a.as_path(), b.as_path());
    commit(&ui, &a, "f.txt", "feat\n");
    ui.fixture.repo.git(&["branch", "mid", "feat"]);
    ui.fixture
        .repo
        .git(&["config", "branch.fix.gf-base", "mid"]);
    git(&ui, &b, &["reset", "-q", "--hard", "mid"]);
    std::fs::write(b.join("f.txt"), "fix\n").expect("file");
    assert_shared(&mut ui, trees, (0, 0), "feat did not go on").await;
    commit(&ui, &a, "f.txt", "feat again\n");
    assert_shared(&mut ui, trees, (1, 1), "feat went on").await;
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

#[tokio::test]
async fn files_that_are_the_same_in_both_trees_are_not_shared() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    let trees = (a.as_path(), b.as_path());
    for tree in [&a, &b] {
        std::fs::write(tree.join("f.txt"), "same\n").expect("file");
    }
    assert_shared(&mut ui, trees, (0, 0), "both uncommitted").await;
    commit(&ui, &a, "f.txt", "same\n");
    assert_shared(&mut ui, trees, (0, 0), "one committed").await;
    commit(&ui, &b, "f.txt", "same\n");
    assert_shared(&mut ui, trees, (0, 0), "both committed").await;
    std::fs::write(b.join("f.txt"), "fix\n").expect("file");
    assert_shared(&mut ui, trees, (1, 1), "fix changed it").await;
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

#[tokio::test]
async fn work_already_squashed_into_the_base_is_not_shared_with_it() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    let trees = (a.as_path(), b.as_path());
    let main = ui.fixture.repo.path().to_path_buf();
    commit(&ui, &a, "f.txt", "feat\n");
    ui.fixture.repo.git(&["merge", "-q", "--squash", "feat"]);
    ui.fixture.repo.git(&["commit", "-qm", "squash feat"]);
    commit(&ui, &a, "more.txt", "more\n");
    assert_shared(&mut ui, trees, (0, 0), "main has the same file").await;
    commit(&ui, &main, "f.txt", "main\n");
    assert_shared(&mut ui, trees, (1, 0), "main changed it after").await;
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

#[tokio::test]
async fn a_base_tree_in_a_bisect_or_rebase_still_counts_as_the_base() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    let trees = (a.as_path(), b.as_path());
    let main = ui.fixture.repo.path().to_path_buf();
    commit(&ui, &main, "f.txt", "main\n");
    commit(&ui, &main, "last.txt", "last\n");
    std::fs::write(a.join("f.txt"), "feat\n").expect("file");
    assert_shared(&mut ui, trees, (1, 0), "main went on").await;

    ui.fixture.repo.git(&["bisect", "start", "HEAD", "HEAD~2"]);
    let _ = ui.send(Message::Key(super::Shortcut::Refresh)).await;
    assert_shared(&mut ui, trees, (1, 0), "bisecting main").await;
    let tip = &card(&ui, &a).overlap.as_ref().expect("feat").tip;
    assert!(tip.contains("since this branch split off: f.txt"), "{tip}");
    ui.fixture.repo.git(&["bisect", "reset"]);

    // Stopped on its first commit, before the one that changes f.txt.
    ui.fixture.repo.git(&[
        "-c",
        "sequence.editor=sed -i.bak '1s/^/break\\n/'",
        "rebase",
        "-q",
        "-i",
        "HEAD~2",
    ]);
    let _ = ui.send(Message::Key(super::Shortcut::Refresh)).await;
    assert_shared(&mut ui, trees, (1, 0), "rebasing main").await;
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}
