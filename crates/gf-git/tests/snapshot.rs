#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::open;
use gf_git::{DiffOptions, DiffTarget};
use gf_test_support::TestRepo;

#[tokio::test]
async fn snapshots_show_what_changed_between_them_without_touching_the_index() {
    let repo = TestRepo::new();
    repo.write("kept.txt", "same\n");
    repo.write("edited.txt", "before\n");
    repo.commit_all("base");
    // Changes from before the turn are in both snapshots: not the turn's.
    repo.write("mine.txt", "the user's own\n");
    repo.git(&["add", "mine.txt"]);
    let index_before = repo.git(&["ls-files", "-s"]);
    let r = open(&repo).await;

    let start = r.snapshot_tree(repo.path()).await.unwrap().unwrap();
    repo.write("edited.txt", "after\n");
    repo.write("src/new.rs", "fn new() {}\n");
    let end = r.snapshot_tree(repo.path()).await.unwrap().unwrap();

    let target = DiffTarget::Range {
        from: start.to_string(),
        to: end.to_string(),
    };
    let files = r.diff(&target, &DiffOptions::default()).await.unwrap();
    let mut changed: Vec<PathBuf> = files
        .iter()
        .filter_map(|f| f.new_path.clone().or_else(|| f.old_path.clone()))
        .collect();
    changed.sort();
    assert_eq!(
        changed,
        [PathBuf::from("edited.txt"), PathBuf::from("src/new.rs")]
    );
    // The user's index and status are as they were.
    assert_eq!(repo.git(&["ls-files", "-s"]), index_before);
    assert!(repo.git(&["status", "--porcelain"]).contains("?? src/"));
    // Nothing changed: the same tree.
    let again = r.snapshot_tree(repo.path()).await.unwrap().unwrap();
    assert_eq!(again, end);
}

#[tokio::test]
async fn no_snapshot_when_untracked_files_are_too_large() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit_all("base");
    let big = repo.path().join("build.bin");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(gf_git::ops::undo::MAX_SAVED_BYTES + 1)
        .unwrap();
    let r = open(&repo).await;
    assert_eq!(r.snapshot_tree(repo.path()).await.unwrap(), None);
    // Ignored, it is no longer counted.
    repo.write(".gitignore", "build.bin\n");
    assert!(r.snapshot_tree(repo.path()).await.unwrap().is_some());
}

#[tokio::test]
async fn a_snapshot_of_a_repository_without_commits() {
    let repo = TestRepo::new();
    repo.write("first.txt", "1\n");
    let r = open(&repo).await;
    assert!(r.snapshot_tree(repo.path()).await.unwrap().is_some());
}
