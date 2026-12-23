//! Listing, reading, opening, editing and merging pull requests.

mod common;

use common::*;
use gf_hosting::model::*;
use gf_hosting::testing::FakeServer;
use gf_hosting::{HostingError, HostingProvider};
use gf_hosting_github::GitHub;
use serde_json::json;

const PULL: ChangeNumber = ChangeNumber(1347);
const LIST: &str = "&sort=updated&direction=desc&per_page=100";

#[tokio::test]
async fn a_plain_list_tells_branches_and_pages() {
    let server = FakeServer::start();
    let next = format!("http://{}{}", server.host(), at("/pulls?page=2"));
    server.on_with(
        "GET",
        &at(&format!(
            "/pulls?state=open{LIST}&head=octocat%3Anew%2Ftopic"
        )),
        200,
        vec![("Link", format!("<{next}>; rel=\"next\""))],
        json!([pull()]),
    );
    server.on("GET", &at("/pulls?page=2"), 200, json!([]));
    let project = project(&server);
    let filter = ChangeFilter {
        state: Some(ChangeState::Open),
        head_branch: Some("new/topic".into()),
        ..Default::default()
    };
    let page = project.changes(&filter, None).await.expect("a page");
    let change = &page.items[0];
    assert_eq!(change.number, PULL);
    assert_eq!(change.updated_at, Some(1_296_068_472));
    assert_eq!(
        change.branches,
        Some(ChangeBranches {
            head: "new/topic".into(),
            head_sha: HEAD.into(),
            head_repo: HeadRepo::Same,
            base: "master".into(),
        })
    );
    let page = project
        .changes(&filter, page.next.as_ref())
        .await
        .expect("the next page");
    assert_eq!((page.items.len(), page.next), (0, None));
    let request = last(&server);
    assert_eq!(request.header("authorization"), Some("Bearer tok"));
    assert_eq!(request.header("x-github-api-version"), Some("2022-11-28"));
}

#[tokio::test]
async fn closed_and_merged_are_told_apart() {
    let server = FakeServer::start();
    let merged = with(
        pull(),
        json!({"number": 1, "state": "closed", "merged_at": "2011-01-26T19:01:12Z"}),
    );
    let closed = with(
        pull(),
        json!({"number": 2, "state": "closed", "head": {"ref": "x", "sha": "1", "repo": null}}),
    );
    server.on(
        "GET",
        &at(&format!("/pulls?state=closed{LIST}")),
        200,
        json!([merged, closed]),
    );
    let project = project(&server);
    for (state, number) in [(ChangeState::Merged, 1), (ChangeState::Closed, 2)] {
        let filter = ChangeFilter {
            state: Some(state),
            ..Default::default()
        };
        let page = project.changes(&filter, None).await.expect("a page");
        assert_eq!(page.items.len(), 1, "{state:?}");
        assert_eq!(page.items[0].number, ChangeNumber(number));
        if number == 2 {
            let branches = page.items[0].branches.as_ref().expect("branches");
            assert_eq!(branches.head_repo, HeadRepo::Gone);
        }
    }
}

#[tokio::test]
async fn a_scope_or_words_go_through_the_search() {
    let server = FakeServer::start();
    let target = |page: u32| {
        let query = "is%3Apr+repo%3Aoctocat%2FHello-World+is%3Aopen\
                     +review-requested%3A%40me+in%3Atitle%2Cbody+%22fix%22+%22is%3Aclosed%22";
        format!("/api/v3/search/issues?q={query}&sort=updated&order=desc&per_page=100&page={page}")
    };
    let item = json!({
        "number": 7, "title": "T", "state": "closed", "draft": true, "user": null,
        "labels": [], "updated_at": "2011-01-26T19:01:12Z", "html_url": "https://h/7",
        "pull_request": {"merged_at": "2011-01-26T19:01:12Z"},
    });
    let answer = json!({"total_count": 101, "incomplete_results": false, "items": [item]});
    server.on("GET", &target(1), 200, &answer);
    server.on("GET", &target(2), 200, &answer);
    let project = project(&server);
    let filter = ChangeFilter {
        state: Some(ChangeState::Open),
        scope: ChangeScope::ReviewRequested,
        search: Some("fix is:closed".into()),
        ..Default::default()
    };
    let page = project.changes(&filter, None).await.expect("a page");
    assert_eq!(page.items[0].state, ChangeState::Merged);
    assert_eq!(page.items[0].branches, None);
    assert_eq!(page.items[0].author.login, "ghost");
    let page = project
        .changes(&filter, page.next.as_ref())
        .await
        .expect("the second page");
    assert_eq!(page.next, None);
}

#[tokio::test]
async fn details_combine_the_pull_request_and_its_reviews() {
    let server = FakeServer::start();
    server.on("GET", &at("/pulls/1347"), 200, pull());
    server.on(
        "GET",
        &at("/pulls/1347/reviews?per_page=100"),
        200,
        json!([{"id": 80, "user": {"login": "reviewer"}, "state": "APPROVED"}]),
    );
    let detail = project(&server).change(PULL).await.expect("a change");
    assert_eq!(detail.mergeability, Mergeability::Ready);
    assert_eq!(detail.auto_merge, AutoMergeState::Off);
    assert_eq!(detail.milestone.expect("milestone").title, "v1.0");
    let reviewers: Vec<_> = detail
        .reviewers
        .iter()
        .map(|r| (r.user.login.as_str(), r.verdict))
        .collect();
    assert_eq!(
        reviewers,
        [
            ("reviewer", ReviewState::Approved),
            ("other_user", ReviewState::Waiting)
        ]
    );
}

#[tokio::test]
async fn what_blocks_a_merge_is_named() {
    let blocked = |word: &str| Mergeability::Blocked(Blocker::Other(word.into()));
    let answer = |decision: &str, checks: &str| {
        json!({"data": {"node": {
            "reviewDecision": decision, "statusCheckRollup": {"state": checks},
        }}})
    };
    for (fields, graph, expected) in [
        (
            json!({"mergeable": null, "mergeable_state": "unknown"}),
            None,
            Mergeability::Checking,
        ),
        (
            json!({"mergeable": false, "mergeable_state": "dirty"}),
            None,
            Mergeability::Blocked(Blocker::Conflicts),
        ),
        (
            json!({"mergeable_state": "unstable"}),
            None,
            Mergeability::Ready,
        ),
        (json!({"mergeable_state": "novel"}), None, blocked("novel")),
        (
            json!({"draft": true}),
            None,
            Mergeability::Blocked(Blocker::Draft),
        ),
        (
            json!({"state": "closed"}),
            None,
            Mergeability::Blocked(Blocker::NotOpen),
        ),
        (
            json!({"mergeable_state": "blocked"}),
            Some(answer("REVIEW_REQUIRED", "SUCCESS")),
            Mergeability::Blocked(Blocker::NeedsApproval),
        ),
        (
            json!({"mergeable_state": "blocked"}),
            Some(answer("APPROVED", "PENDING")),
            Mergeability::Blocked(Blocker::ChecksRunning),
        ),
        (
            json!({"mergeable_state": "blocked"}),
            Some(json!({"data": null, "errors": [{"message": "old server"}]})),
            blocked("blocked"),
        ),
    ] {
        let server = FakeServer::start();
        server.on("GET", &at("/pulls/1347"), 200, with(pull(), fields.clone()));
        server.on(
            "GET",
            &at("/pulls/1347/reviews?per_page=100"),
            200,
            json!([]),
        );
        if let Some(graph) = graph {
            server.on("POST", GRAPHQL, 200, graph);
        }
        let detail = project(&server).change(PULL).await.expect("a change");
        assert_eq!(detail.mergeability, expected, "{fields}");
    }
}

fn new_change() -> NewChange {
    NewChange {
        title: "T".into(),
        body: "B".into(),
        head: "topic".into(),
        base: "master".into(),
        draft: true,
        labels: vec!["bug".into()],
        assignees: vec![UserId::new("hubot")],
        reviewers: vec![UserId::new("other_user")],
        milestone: Some(MilestoneId::new("1")),
        head_repo: None,
    }
}

#[tokio::test]
async fn opening_reports_the_parts_that_failed() {
    let server = FakeServer::start();
    server.on("POST", &at("/pulls"), 201, pull());
    // Labels are dropped silently, assignees set, the milestone refused.
    server.on("PATCH", &at("/issues/1347"), 200, json!({"labels": []}));
    server.on(
        "PATCH",
        &at("/issues/1347"),
        200,
        json!({"assignees": [{"login": "Hubot"}]}),
    );
    server.on(
        "PATCH",
        &at("/issues/1347"),
        422,
        json!({"message": "Validation Failed"}),
    );
    server.on(
        "POST",
        &at("/pulls/1347/requested_reviewers"),
        201,
        json!({}),
    );
    let done = project(&server)
        .create_change(&new_change())
        .await
        .expect("created");
    assert_eq!(done.value, PULL);
    assert_eq!(done.problems.len(), 2, "{:?}", done.problems);
    assert_eq!(done.problems[0].what, "set the labels");
    assert!(matches!(done.problems[0].error, HostingError::Forbidden(_)));
    assert_eq!(
        done.problems[1].error,
        HostingError::Rejected("Validation Failed".into())
    );
    let requests = server.requests();
    assert_eq!(
        requests[0].json(),
        json!({"title": "T", "body": "B", "head": "topic", "base": "master", "draft": true})
    );
    assert_eq!(requests[3].json(), json!({"milestone": 1}));
    assert_eq!(requests[4].json(), json!({"reviewers": ["other_user"]}));
}

#[tokio::test]
async fn a_fork_s_branch_is_named_with_its_owner() {
    let server = FakeServer::start();
    server.on(
        "POST",
        &at("/pulls"),
        422,
        json!({"message": "Validation Failed", "errors": [{"message": "No commits between master and topic"}]}),
    );
    let project = project(&server);
    for (fork, head_repo) in [
        ("me/Hello-World", json!(null)),
        ("octocat/fork", json!("octocat/fork")),
    ] {
        let new = NewChange {
            head_repo: Some(fork.into()),
            ..new_change()
        };
        let error = project.create_change(&new).await.expect_err("refused");
        assert!(error.to_string().contains("No commits"), "{error}");
        let body = last(&server).json();
        let owner = fork.split('/').next().expect("an owner");
        assert_eq!(body["head"], json!(format!("{owner}:topic")));
        assert_eq!(body["head_repo"], head_repo);
    }
}

#[tokio::test]
async fn editing_replaces_reviewers_by_asking_and_taking_back() {
    let server = FakeServer::start();
    server.on("PATCH", &at("/pulls/1347"), 200, pull());
    server.on(
        "PATCH",
        &at("/issues/1347"),
        200,
        json!({"milestone": null}),
    );
    let reviewers = at("/pulls/1347/requested_reviewers");
    server.on(
        "GET",
        &reviewers,
        200,
        json!({"users": [{"login": "stay"}, {"login": "go"}], "teams": []}),
    );
    server.on(
        "GET",
        &at("/pulls/1347/reviews?per_page=100"),
        200,
        json!([{"id": 1, "user": {"login": "reviewed"}, "state": "APPROVED"}]),
    );
    server.on("POST", &reviewers, 201, json!({}));
    server.on("DELETE", &reviewers, 200, json!({}));
    let edit = ChangeEdit {
        title: Some("New".into()),
        state: Some(ChangeState::Closed),
        milestone: Some(None),
        reviewers: Some(["stay", "new", "reviewed"].map(UserId::new).to_vec()),
        ..Default::default()
    };
    let done = project(&server)
        .edit_change(PULL, &edit)
        .await
        .expect("edited");
    assert_eq!(done, Done::all(()));
    let requests = server.requests();
    assert_eq!(
        requests[0].json(),
        json!({"title": "New", "state": "closed"})
    );
    assert_eq!(requests[1].json(), json!({"milestone": null}));
    assert_eq!(requests[4].json(), json!({"reviewers": ["new"]}));
    assert_eq!(requests[5].json(), json!({"reviewers": ["go"]}));
}

#[tokio::test]
async fn an_edit_that_changed_nothing_fails() {
    let server = FakeServer::start();
    server.on("PATCH", &at("/pulls/1347"), 404, json!({}));
    let project = project(&server);
    let edit = ChangeEdit {
        title: Some("New".into()),
        ..Default::default()
    };
    assert_eq!(
        project.edit_change(PULL, &edit).await,
        Err(HostingError::NotFound)
    );
    let merged = ChangeEdit {
        state: Some(ChangeState::Merged),
        ..Default::default()
    };
    assert!(project.edit_change(PULL, &merged).await.is_err());
    assert_eq!(server.requests().len(), 1);
}

fn spec(head_branch: AfterMerge) -> MergeSpec {
    MergeSpec {
        head_sha: HEAD.into(),
        method: MergeMethod::Squash,
        message: Some("Title\n\nBody".into()),
        head_branch,
    }
}

#[tokio::test]
async fn merging_checks_the_head_and_deletes_the_branch() {
    let server = FakeServer::start();
    server.on("GET", &at("/pulls/1347"), 200, pull());
    server.on(
        "PUT",
        &at("/pulls/1347/merge"),
        200,
        json!({"sha": "merged", "merged": true, "message": "Pull Request successfully merged"}),
    );
    let branch = at("/git/refs/heads/new/topic");
    server.on(
        "DELETE",
        &branch,
        422,
        json!({"message": "Reference does not exist"}),
    );
    server.on("DELETE", &branch, 403, json!({"message": "no"}));
    let project = project(&server);
    let merged = MergeOutcome::Merged {
        sha: Some("merged".into()),
    };
    let done = project.merge(PULL, &spec(AfterMerge::Delete)).await;
    assert_eq!(done, Ok(Done::all(merged.clone())));
    assert_eq!(
        server.requests()[1].json(),
        json!({"sha": HEAD, "merge_method": "squash", "commit_title": "Title", "commit_message": "Body"})
    );
    let done = project
        .merge(PULL, &spec(AfterMerge::Delete))
        .await
        .expect("merged all the same");
    assert_eq!(done.value, merged);
    assert_eq!(done.problems[0].what, "delete the branch");
}

#[tokio::test]
async fn a_fork_s_or_a_main_branch_is_never_deleted() {
    for head in [
        json!({"ref": "topic", "sha": HEAD, "repo": repo("me/Hello-World")}),
        json!({"ref": "topic", "sha": HEAD, "repo": null}),
        json!({"ref": "master", "sha": HEAD, "repo": repo("octocat/Hello-World")}),
    ] {
        let server = FakeServer::start();
        let base = json!({"ref": "release", "sha": "1", "repo": repo("octocat/Hello-World")});
        let pull = with(pull(), json!({"head": head, "base": base}));
        server.on("GET", &at("/pulls/1347"), 200, pull);
        server.on("PUT", &at("/pulls/1347/merge"), 200, json!({"sha": "m"}));
        let done = project(&server)
            .merge(PULL, &spec(AfterMerge::Delete))
            .await
            .expect("merged");
        assert_eq!(done.problems.len(), 1);
        assert_eq!(calls(&server), ["GET /pulls/1347", "PUT /pulls/1347/merge"]);
    }
}

#[tokio::test]
async fn a_refused_merge_says_why() {
    let server = FakeServer::start();
    let merge = at("/pulls/1347/merge");
    let moved = "Head branch was modified. Review and try the merge again.";
    server.on("PUT", &merge, 409, json!({"message": moved}));
    let refused = "Pull Request is not mergeable";
    server.on("PUT", &merge, 405, json!({"message": refused}));
    let project = project(&server);
    let spec = spec(AfterMerge::Keep);
    assert_eq!(
        project.merge(PULL, &spec).await,
        Err(HostingError::Outdated(moved.into()))
    );
    assert_eq!(
        project.merge(PULL, &spec).await,
        Err(HostingError::Rejected(refused.into()))
    );
}

#[tokio::test]
async fn auto_merge_and_draft_go_through_graphql() {
    let server = FakeServer::start();
    server.on("GET", &at("/pulls/1347"), 200, pull());
    server.on("POST", GRAPHQL, 200, json!({"data": {}}));
    server.on("GET", REPO, 200, repo("octocat/Hello-World"));
    let project = project(&server);
    let on = project
        .enable_auto_merge(PULL, &spec(AfterMerge::Keep))
        .await
        .expect("turned on");
    assert_eq!(on, Done::all(()));
    let sent = last(&server).json();
    assert!(
        sent["query"]
            .as_str()
            .is_some_and(|q| q.contains("enablePullRequestAutoMerge"))
    );
    assert_eq!(
        sent["variables"],
        json!({"id": "PR_1", "head": HEAD, "method": "SQUASH", "title": "Title", "body": "Body"})
    );
    let moved = MergeSpec {
        head_sha: "old".into(),
        ..spec(AfterMerge::Keep)
    };
    assert!(matches!(
        project.enable_auto_merge(PULL, &moved).await,
        Err(HostingError::Outdated(_))
    ));
    for (state, mutation) in [
        (DraftState::Draft, "convertPullRequestToDraft"),
        (DraftState::Ready, "markPullRequestReadyForReview"),
    ] {
        project.set_draft(PULL, state).await.expect("set");
        assert!(last(&server).body.contains(mutation));
    }
}

#[tokio::test]
async fn auto_merge_says_when_it_cannot_delete_the_branch() {
    let server = FakeServer::start();
    server.on("GET", &at("/pulls/1347"), 200, pull());
    server.on("POST", GRAPHQL, 200, json!({"data": {}}));
    server.on("GET", REPO, 200, repo("octocat/Hello-World"));
    let done = project(&server)
        .enable_auto_merge(PULL, &spec(AfterMerge::Delete))
        .await
        .expect("turned on");
    assert_eq!(done.problems.len(), 1);
    assert_eq!(done.problems[0].what, "delete the branch");
}

#[tokio::test]
async fn a_graphql_error_is_an_error_despite_status_200() {
    let server = FakeServer::start();
    server.on("GET", &at("/pulls/1347"), 200, pull());
    server.on("GET", REPO, 200, repo("octocat/Hello-World"));
    server.on(
        "POST",
        GRAPHQL,
        200,
        json!({
            "data": {"enablePullRequestAutoMerge": null},
            "errors": [{"type": "UNPROCESSABLE", "message": "Pull request is in clean status"}],
        }),
    );
    assert_eq!(
        project(&server)
            .enable_auto_merge(PULL, &spec(AfterMerge::Keep))
            .await,
        Err(HostingError::Rejected(
            "Pull request is in clean status".into()
        ))
    );
}

#[tokio::test]
async fn support_and_merge_options_follow_the_repository() {
    let support = async |fields| {
        let server = FakeServer::start();
        server.on("GET", REPO, 200, with(repo("octocat/Hello-World"), fields));
        project(&server).support().await.expect("support")
    };
    let push = json!({"admin": false, "push": true, "pull": true});
    let full = support(json!({"permissions": push, "allow_auto_merge": true})).await;
    assert_eq!(full, Support::full());
    let off = support(json!({"permissions": push, "allow_auto_merge": false})).await;
    assert!(!off.has(Capability::AutoMerge) && off.has(Capability::RetryJobs));
    let reader = support(json!({"permissions": {"push": false}})).await;
    assert!(!reader.has(Capability::RetryJobs) && reader.has(Capability::JobLogs));
    let archived = support(json!({"archived": true})).await;
    assert!(!archived.has(Capability::ResolveThreads) && archived.has(Capability::JobLogs));

    let server = FakeServer::start();
    let fields = json!({
        "allow_merge_commit": false, "allow_squash_merge": true,
        "allow_rebase_merge": true, "delete_branch_on_merge": true,
    });
    server.on("GET", REPO, 200, with(repo("octocat/Hello-World"), fields));
    assert_eq!(
        project(&server).merge_options().await,
        Ok(MergeOptions {
            methods: vec![MergeMethod::Squash, MergeMethod::Rebase],
            deletes_branch: true,
        })
    );
}

#[tokio::test]
async fn an_account_s_repositories_are_searched_page_by_page() {
    let server = FakeServer::start();
    let first = "/api/v3/user/repos?sort=pushed&direction=desc&per_page=100";
    let second = "/api/v3/user/repos?page=2";
    let next = format!("<http://{}{second}>; rel=\"next\"", server.host());
    server.on_with(
        "GET",
        first,
        200,
        vec![("Link", next)],
        json!([repo("a/other")]),
    );
    server.on("GET", second, 200, json!([repo("a/Wanted")]));
    server.on(
        "GET",
        "/api/v3/user",
        200,
        json!({"login": "octocat", "name": "The Octocat"}),
    );
    let account = GitHub.account(server.connection()).expect("an account");
    let page = account
        .repositories(Some("want"), None)
        .await
        .expect("a page");
    assert_eq!(page.items[0].path, "a/Wanted");
    assert_eq!(page.next, None);
    assert_eq!(account.me().await.expect("me").name, "The Octocat");
}

#[test]
fn only_owner_and_name_make_a_repository() {
    let server = FakeServer::start();
    for path in ["", "a", "a/", "/b", "a/b/c", "../b"] {
        assert!(GitHub.project(server.connection(), path).is_err(), "{path}");
    }
}
