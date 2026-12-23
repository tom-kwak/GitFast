//! Bringing pull and merge requests here from a (local) server.
#![allow(clippy::unwrap_used)]

mod common;

use common::open;
use gf_git::{Brought, Incoming, IncomingBranch, RunOptions};
use gf_test_support::TestRepo;

const HEAD_REF: &str = "refs/pull/12/head";

/// A server where `main` moved on after request 12 left it, and a clone
/// from before the request was made. Returns the request's fork point and
/// head too.
fn served() -> (TestRepo, TestRepo, String, String) {
    let server = TestRepo::new();
    server.write("a.txt", "a\n");
    let fork = server.commit_all("base");
    let clone = server.clone_repo();
    server.git(&["switch", "-q", "-c", "topic"]);
    server.write("topic.txt", "t\n");
    let head = server.commit_all("topic");
    server.git(&["update-ref", HEAD_REF, &head]);
    server.git(&["switch", "-q", "main"]);
    server.write("b.txt", "b\n");
    server.commit_all("main moves on");
    (server, clone, fork, head)
}

fn change(head: &str, base: Option<&str>) -> Incoming {
    Incoming {
        remote: "origin".into(),
        head_ref: HEAD_REF.into(),
        head: head.parse().unwrap(),
        base_branch: "main".into(),
        base: base.map(|b| b.parse().unwrap()),
    }
}

fn branch(source: &str, name: &str) -> IncomingBranch {
    IncomingBranch {
        remote: "origin".into(),
        source: source.into(),
        branch: name.into(),
    }
}

#[tokio::test]
async fn a_request_s_diff_starts_where_it_left_its_base() {
    let (server, clone, fork, head) = served();
    let r = open(&clone).await;
    let tip = server.git(&["rev-parse", "main"]);
    for base in [None, Some(tip.trim())] {
        let (from, to) = r.incoming_range(&change(&head, base)).await.unwrap();
        assert_eq!(
            (from.to_string(), to.to_string()),
            (fork.clone(), head.clone())
        );
    }
    assert!(!clone.path().join(".git/FETCH_HEAD").exists());
}

#[tokio::test]
async fn a_merged_request_still_has_its_diff() {
    let (server, clone, fork, head) = served();
    let before = server.head();
    server.git(&["merge", "-q", "--no-ff", "-m", "merge", "topic"]);
    server.git(&["branch", "-q", "-D", "topic"]);
    let r = open(&clone).await;
    let range = r.incoming_range(&change(&head, Some(&before))).await;
    assert_eq!(range.unwrap().0.to_string(), fork);
}

#[tokio::test]
async fn a_head_that_is_gone_asks_for_a_refresh() {
    let (_server, clone, _, _) = served();
    let r = open(&clone).await;
    let gone = "1".repeat(40);
    let error = r.incoming_range(&change(&gone, None)).await.unwrap_err();
    assert!(error.to_string().contains("refresh"), "{error}");
}

#[tokio::test]
async fn a_fork_s_branch_is_made_then_moves_forward_and_tracks_the_request() {
    let (server, clone, _, head) = served();
    let r = open(&clone).await;
    let incoming = branch(HEAD_REF, "pr/12");
    r.bring_branch(&incoming, RunOptions::default())
        .await
        .unwrap();
    let at = || clone.git(&["rev-parse", "pr/12"]).trim().to_owned();
    assert_eq!(at(), head);
    assert_eq!(
        clone.git(&["config", "branch.pr/12.merge"]).trim(),
        HEAD_REF
    );

    server.git(&["switch", "-q", "topic"]);
    server.write("more.txt", "m\n");
    let newer = server.commit_all("more");
    server.git(&["update-ref", HEAD_REF, &newer]);
    r.bring_branch(&incoming, RunOptions::default())
        .await
        .unwrap();
    assert_eq!(at(), newer);
}

#[tokio::test]
async fn a_branch_with_work_of_its_own_stays_when_the_request_moved_apart() {
    let (server, clone, _, head) = served();
    let r = open(&clone).await;
    let incoming = branch(HEAD_REF, "pr/12");
    let bring = || r.bring_branch(&incoming, RunOptions::default());
    assert_eq!(bring().await.unwrap(), Brought::Ready);

    clone.git(&["switch", "-q", "pr/12"]);
    clone.write("mine.txt", "m\n");
    let mine = clone.commit_all("mine");
    clone.git(&["switch", "-q", "main"]);
    let at = || clone.git(&["rev-parse", "pr/12"]).trim().to_owned();
    assert_eq!(bring().await.unwrap(), Brought::Ready, "only ahead");
    assert_eq!(at(), mine);

    // The author rewrote it.
    server.git(&["switch", "-q", "topic"]);
    server.git(&["commit", "-q", "--amend", "-m", "rewritten"]);
    let rewritten = server.head();
    assert_ne!(rewritten, head);
    server.git(&["update-ref", HEAD_REF, &rewritten]);
    assert_eq!(bring().await.unwrap(), Brought::Diverged);
    assert_eq!(at(), mine, "left as it was");
    assert!(!clone.path().join(".git/FETCH_HEAD").exists());
}

#[tokio::test]
async fn the_project_s_own_branch_tracks_it_and_local_work_is_left_alone() {
    let (_server, clone, fork, head) = served();
    let r = open(&clone).await;
    let incoming = branch("refs/heads/topic", "topic");
    r.bring_branch(&incoming, RunOptions::default())
        .await
        .unwrap();
    let upstream = clone.git(&["rev-parse", "--abbrev-ref", "topic@{upstream}"]);
    assert_eq!(upstream.trim(), "origin/topic");
    assert_eq!(clone.git(&["rev-parse", "topic"]).trim(), head);

    clone.git(&["branch", "-q", "-f", "topic", &fork]);
    r.bring_branch(&incoming, RunOptions::default())
        .await
        .unwrap();
    assert_eq!(clone.git(&["rev-parse", "topic"]).trim(), fork);
}
