//! Threads, comments, verdicts, checks and GitHub's own actions.

mod common;

use common::*;
use gf_hosting::HostingError;
use gf_hosting::model::*;
use gf_hosting::testing::FakeServer;
use serde_json::{Value, json};

const PULL: ChangeNumber = ChangeNumber(1347);

fn list(nodes: Value, next: Option<&str>) -> Value {
    json!({"pageInfo": {"hasNextPage": next.is_some(), "endCursor": next}, "nodes": nodes})
}

fn comment(id: &str, state: &str, body: &str, second: u32) -> Value {
    json!({
        "fullDatabaseId": id, "state": state, "body": body,
        "createdAt": format!("2011-01-26T19:01:{second:02}Z"),
        "url": "https://github.com/x", "author": {"login": "octocat"},
    })
}

fn thread(fields: Value) -> Value {
    with(
        json!({
            "id": "T1", "isResolved": false, "isOutdated": false, "path": "src/a.rs",
            "line": 8, "startLine": null, "diffSide": "RIGHT", "startDiffSide": null,
            "subjectType": "LINE",
            "comments": list(json!([comment("10", "SUBMITTED", "first", 5)]), None),
        }),
        fields,
    )
}

fn conversation(pull: Value) -> Value {
    json!({"data": {"repository": {"pullRequest": pull}}})
}

#[tokio::test]
async fn a_thread_keeps_the_code_it_was_written_on() {
    let server = FakeServer::start();
    let hunk = "@@ -1,2 +1,2 @@\n a\n+b";
    let first = with(
        comment("10", "SUBMITTED", "first", 5),
        json!({ "diffHunk": hunk }),
    );
    let gone = thread(json!({
        "isOutdated": true, "line": null, "comments": list(json!([first]), None),
    }));
    server.on(
        "POST",
        GRAPHQL,
        200,
        conversation(json!({
            "reviewThreads": list(json!([gone]), None),
            "comments": list(json!([]), None),
            "reviews": list(json!([]), None),
        })),
    );
    let threads = project(&server).threads(PULL).await.expect("threads");
    assert_eq!(threads[0].hunk.as_deref(), Some(hunk));
}

#[tokio::test]
async fn every_page_of_the_conversation_is_read_in_order() {
    let server = FakeServer::start();
    let long = thread(json!({
        "comments": list(json!([comment("10", "SUBMITTED", "first", 5)]), Some("c1")),
        "startLine": 6, "startDiffSide": "LEFT", "isResolved": true,
    }));
    let general = json!([{
        "id": "IC1", "body": "hello", "createdAt": "2011-01-26T19:01:01Z",
        "url": null, "author": null,
    }]);
    let reviews = json!([
        {"id": "R1", "state": "APPROVED", "body": "", "createdAt": null, "url": null, "author": null},
        {"id": "R2", "state": "PENDING", "body": "mine", "createdAt": null, "url": null, "author": null},
        {"id": "R3", "state": "COMMENTED", "body": "text", "createdAt": "2011-01-26T19:01:30Z", "url": null, "author": null},
    ]);
    server.on(
        "POST",
        GRAPHQL,
        200,
        conversation(json!({
            "reviewThreads": list(json!([long]), Some("t1")),
            "comments": list(general, None),
            "reviews": list(reviews, None),
        })),
    );
    server.on(
        "POST",
        GRAPHQL,
        200,
        json!({"data": {"node": {"comments": list(json!([comment("11", "SUBMITTED", "second", 6)]), None)}}}),
    );
    let draft = thread(json!({
        "id": "T2", "comments": list(json!([comment("12", "PENDING", "draft", 7)]), None),
    }));
    let outdated = thread(json!({"id": "T3", "isOutdated": true, "line": null}));
    let file = thread(json!({"id": "T4", "subjectType": "FILE", "line": null}));
    server.on(
        "POST",
        GRAPHQL,
        200,
        conversation(json!({"reviewThreads": list(json!([draft, outdated, file]), None)})),
    );

    let threads = project(&server).threads(PULL).await.expect("threads");
    let bodies: Vec<Vec<&str>> = threads
        .iter()
        .map(|t| t.comments.iter().map(|c| c.body.as_str()).collect())
        .collect();
    assert_eq!(
        bodies,
        [
            vec!["hello"],
            vec!["first", "second"],
            vec!["first"],
            vec!["first"],
            vec!["text"],
        ]
    );
    assert_eq!(threads[0].resolution, Resolution::None);
    let answers: Vec<bool> = threads.iter().map(|t| t.takes_answers).collect();
    assert_eq!(answers, [false, true, true, true, false]);
    assert_eq!(threads[0].comments[0].author.login, "ghost");
    assert_eq!(threads[1].resolution, Resolution::Resolved);
    assert_eq!(
        threads[1].place,
        ThreadPlace::Line(Anchor {
            old_path: "src/a.rs".into(),
            new_path: "src/a.rs".into(),
            start: Some(DiffLine::Removed { old: 6 }),
            line: DiffLine::Added { new: 8 },
        })
    );
    let places: Vec<bool> = threads[2..4]
        .iter()
        .map(|t| matches!(t.place, ThreadPlace::File { outdated: true, .. }))
        .collect();
    assert_eq!(places, [true, false]);

    let last = last(&server).json();
    assert_eq!(last["variables"]["threadsAfter"], "t1");
    assert_eq!(last["variables"]["comments"], false);
}

#[tokio::test]
async fn threads_are_answered_over_rest_and_resolved_over_graphql() {
    let server = FakeServer::start();
    let general = json!([{
        "id": "IC1", "body": "hello", "createdAt": "2011-01-26T19:01:09Z",
        "url": null, "author": null,
    }]);
    server.on(
        "POST",
        GRAPHQL,
        200,
        conversation(json!({
            "reviewThreads": list(json!([thread(json!({}))]), None),
            "comments": list(general, None),
            "reviews": list(json!([]), None),
        })),
    );
    server.on(
        "POST",
        GRAPHQL,
        200,
        json!({"data": {"resolveReviewThread": {}}}),
    );
    server.on(
        "POST",
        GRAPHQL,
        200,
        json!({"data": null, "errors": [{"type": "FORBIDDEN", "message": "no"}]}),
    );
    server.on("POST", &at("/pulls/1347/comments/10/replies"), 201, "{}");
    server.on("POST", &at("/issues/1347/comments"), 201, "{}");
    let project = project(&server);
    let threads = project.threads(PULL).await.expect("threads");
    let (lines, general) = (&threads[0].id, &threads[1].id);
    project.reply(PULL, lines, "yes").await.expect("answered");
    assert_eq!(last(&server).json(), json!({"body": "yes"}));
    project.reply(PULL, general, "yes").await.expect("answered");
    assert_eq!(last(&server).target, at("/issues/1347/comments"));

    project.resolve_thread(PULL, lines).await.expect("resolved");
    let sent = last(&server).json();
    assert_eq!(sent["variables"], json!({"id": "T1"}));
    assert_eq!(
        project.reopen_thread(PULL, lines).await,
        Err(HostingError::Forbidden("no".into()))
    );
    assert!(last(&server).body.contains("unresolveReviewThread"));
    assert!(matches!(
        project.resolve_thread(PULL, general).await,
        Err(HostingError::Unsupported(_))
    ));
}

fn review(verdict: Verdict, head_sha: &str) -> NewReview {
    let anchor = |start, line| Anchor {
        old_path: "old.rs".into(),
        new_path: "new.rs".into(),
        start,
        line,
    };
    NewReview {
        verdict,
        body: "Nice".into(),
        head_sha: head_sha.into(),
        comments: vec![
            LineComment {
                anchor: anchor(
                    Some(DiffLine::Removed { old: 3 }),
                    DiffLine::Context { old: 5, new: 6 },
                ),
                body: "range".into(),
            },
            LineComment {
                anchor: anchor(None, DiffLine::Removed { old: 9 }),
                body: "gone".into(),
            },
        ],
    }
}

#[tokio::test]
async fn a_review_is_one_request_with_its_comments() {
    let server = FakeServer::start();
    server.on("GET", &at("/pulls/1347"), 200, pull());
    server.on("POST", &at("/pulls/1347/reviews"), 200, "{}");
    let project = project(&server);
    project
        .submit_review(PULL, &review(Verdict::Approve, HEAD))
        .await
        .expect("sent");
    assert_eq!(
        last(&server).json(),
        json!({
            "commit_id": HEAD, "event": "APPROVE", "body": "Nice",
            "comments": [
                {"path": "new.rs", "body": "range", "line": 6, "side": "RIGHT",
                 "start_line": 3, "start_side": "LEFT"},
                {"path": "new.rs", "body": "gone", "line": 9, "side": "LEFT"},
            ],
        })
    );
    // Approving what the user has not seen is refused before it is sent.
    assert!(matches!(
        project
            .submit_review(PULL, &review(Verdict::Approve, "old"))
            .await,
        Err(HostingError::Outdated(_))
    ));
    assert_eq!(last(&server).method, "GET");
}

#[tokio::test]
async fn only_the_user_s_own_approvals_are_withdrawn() {
    let server = FakeServer::start();
    server.on("GET", "/api/v3/user", 200, json!({"login": "me"}));
    let reviews = at("/pulls/1347/reviews?per_page=100");
    let given = |login: &str, state: &str, id: u32| json!({"id": id, "user": {"login": login}, "state": state});
    server.on(
        "GET",
        &reviews,
        200,
        json!([
            given("other", "APPROVED", 1),
            given("me", "APPROVED", 2),
            given("me", "COMMENTED", 3)
        ]),
    );
    server.on("GET", &reviews, 200, json!([given("me", "DISMISSED", 2)]));
    server.on("PUT", &at("/pulls/1347/reviews/2/dismissals"), 200, "{}");
    let project = project(&server);
    project.withdraw_approval(PULL).await.expect("withdrawn");
    assert_eq!(last(&server).json()["event"], "DISMISS");
    assert!(matches!(
        project.withdraw_approval(PULL).await,
        Err(HostingError::Rejected(_))
    ));
}

#[tokio::test]
async fn checks_and_statuses_are_one_report() {
    let server = FakeServer::start();
    let runs = |page: u32| {
        at(&format!(
            "/commits/{HEAD}/check-runs?per_page=100&page={page}"
        ))
    };
    let run = |name: &str, conclusion: Value| {
        json!({
            "name": name, "status": "completed", "conclusion": conclusion,
            "html_url": "https://github.com/o/r/runs/4",
            "details_url": "https://github.com/o/r/actions/runs/1/job/4",
            "app": {"slug": "github-actions"},
        })
    };
    server.on(
        "GET",
        &runs(1),
        200,
        json!({"total_count": 101, "check_runs": [run("build", json!("success"))]}),
    );
    server.on(
        "GET",
        &runs(2),
        200,
        json!({"total_count": 101, "check_runs": [run("lint", json!("skipped"))]}),
    );
    server.on(
        "GET",
        &at(&format!("/commits/{HEAD}/status?per_page=100&page=1")),
        200,
        json!({"state": "failure", "total_count": 1, "statuses": [
            {"context": "ci/jenkins", "state": "error", "target_url": "https://ci"},
        ]}),
    );
    let report = project(&server).checks(HEAD).await.expect("a report");
    assert_eq!(report.state, Some(CheckState::Failed));
    let names: Vec<_> = report
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state, c.job.is_some()))
        .collect();
    assert_eq!(
        names,
        [
            ("build", CheckState::Passed, true),
            ("lint", CheckState::Skipped, true),
            ("ci/jenkins", CheckState::Failed, false),
        ]
    );
}

#[tokio::test]
async fn a_job_s_log_is_fetched_from_storage_without_the_token() {
    let server = FakeServer::start();
    let storage = FakeServer::start();
    // Only the time GitHub itself puts before a line is left out.
    let log = "\u{feff}2026-01-31T09:13:59.5984020Z all good\n\
               2026-01-31T09:13:59.5984260Z \n\
               2026-01-31 a date\n";
    storage.on("GET", "/log?sig=1", 200, log);
    server.on_with(
        "GET",
        &at("/actions/jobs/4/logs"),
        302,
        vec![("Location", format!("http://{}/log?sig=1", storage.host()))],
        "",
    );
    server.on("POST", &at("/actions/jobs/4/rerun"), 201, "{}");
    let project = project(&server);
    let job = JobId::new("4");
    assert_eq!(
        project.job_log(&job).await,
        Ok("all good\n\n2026-01-31 a date\n".into())
    );
    assert_eq!(last(&storage).header("authorization"), None);
    project.retry_job(&job).await.expect("run again");
}

#[tokio::test]
async fn actions_are_offered_only_when_they_do_something() {
    let server = FakeServer::start();
    server.on(
        "GET",
        &at("/actions/jobs/4"),
        200,
        json!({"run_id": 9, "status": "in_progress"}),
    );
    server.on("POST", &at("/actions/runs/9/cancel"), 202, "{}");
    let project = project(&server);
    let inputs = ActionInputs::new();
    let job = JobId::new("4");
    let actions = project.actions(&job).await.expect("actions");
    project
        .run_action(&job, &actions[0].id, &inputs)
        .await
        .expect("cancelled");
    assert_eq!(last(&server).target, at("/actions/runs/9/cancel"));
    // What it does not offer is not run.
    assert!(
        project
            .run_action(&job, &ActionId::new("update-branch"), &inputs)
            .await
            .is_err()
    );
}
