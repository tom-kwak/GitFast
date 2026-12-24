//! Threads, comments and reviews.

use super::*;

fn note(id: u64, changes: Value) -> Value {
    let mut note = json!({ "id": id, "type": null, "body": "text", "author": user(1, "root"),
        "created_at": "2018-03-04T09:17:22.520Z", "system": false, "resolvable": false });
    for (key, value) in changes.as_object().expect("an object") {
        note[key] = value.clone();
    }
    note
}

#[tokio::test]
async fn threads_know_their_lines_and_whether_they_are_resolved() {
    let server = FakeServer::start();
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({})),
    );
    let diff_note = |id, head: &str, old: Option<u32>, new: Option<u32>, start: Value| {
        note(
            id,
            json!({ "type": "DiffNote", "resolvable": true, "resolved": id == 3,
                "position": { "base_sha": BASE, "start_sha": BASE, "head_sha": head,
                    "old_path": "a.rs", "new_path": "b.rs", "position_type": "text",
                    "old_line": old, "new_line": new,
                    "line_range": { "start": start, "end": start } } }),
        )
    };
    let start = json!({ "type": "new", "old_line": null, "new_line": 25 });
    server.on(
        "GET",
        &at("/merge_requests/133/discussions?per_page=100"),
        200,
        json!([
            { "id": "sys", "individual_note": true, "notes": [note(1, json!({ "system": true }))] },
            { "id": "general", "individual_note": true, "notes": [note(2, json!({}))] },
            { "id": "line", "individual_note": false,
              "notes": [diff_note(3, HEAD, Some(20), Some(27), start), note(4, json!({ "resolvable": true }))] },
            { "id": "old", "individual_note": false,
              "notes": [diff_note(3, "before", None, Some(27), Value::Null)] },
        ]),
    );
    let threads = connect(&server).threads(N).await.expect("threads");
    let read: Vec<_> = threads
        .iter()
        .map(|t| (t.id.as_str(), t.place.clone(), t.resolution))
        .collect();
    assert_eq!(
        read,
        [
            ("general", ThreadPlace::Change, Resolution::None),
            (
                "line",
                ThreadPlace::Line(Anchor {
                    old_path: "a.rs".into(),
                    new_path: "b.rs".into(),
                    start: Some(DiffLine::Added { new: 25 }),
                    line: DiffLine::Context { old: 20, new: 27 },
                }),
                Resolution::Open
            ),
            (
                "old",
                ThreadPlace::File {
                    path: "b.rs".into(),
                    outdated: true
                },
                Resolution::Resolved
            ),
        ]
    );
    assert!(
        threads[0].comments[0]
            .web_url
            .as_deref()
            .is_some_and(|url| url.ends_with("/merge_requests/133#note_2"))
    );
}

pub fn review(verdict: Verdict) -> NewReview {
    let on = |line, start| LineComment {
        anchor: Anchor {
            old_path: "a.rs".into(),
            new_path: "b.rs".into(),
            start,
            line,
        },
        body: "here".into(),
    };
    NewReview {
        verdict,
        body: "Summary".into(),
        head_sha: HEAD.into(),
        comments: vec![
            on(DiffLine::Context { old: 4, new: 5 }, None),
            on(
                DiffLine::Added { new: 9 },
                Some(DiffLine::Removed { old: 7 }),
            ),
        ],
    }
}

#[tokio::test]
async fn a_review_places_its_comments_and_tells_which_failed() {
    let server = FakeServer::start();
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({})),
    );
    server.on("POST", &at("/merge_requests/133/approve"), 201, json!({}));
    let discussions = at("/merge_requests/133/discussions");
    server.on("POST", &discussions, 201, json!({ "id": "x" }));
    server.on(
        "POST",
        &discussions,
        400,
        json!({ "message": "400 Bad request - Note {:line_code=>[\"can't be blank\"]}" }),
    );
    server.on("POST", &at("/merge_requests/133/notes"), 201, json!({}));
    let done = connect(&server)
        .submit_review(N, &review(Verdict::Approve))
        .await
        .expect("sent");
    let problems: Vec<_> = done.problems.iter().map(|p| (p.what, p.unsent)).collect();
    let second = Some(Unsent::Comment(1));
    assert_eq!(problems, [("post a comment on a line", second)]);

    let sent: Vec<Value> = server
        .requests()
        .iter()
        .filter(|r| r.method == "POST")
        .map(Request::json)
        .collect();
    assert_eq!(sent[0], json!({ "sha": HEAD }), "the verdict goes first");
    assert_eq!(
        sent[1]["position"],
        json!({ "position_type": "text", "base_sha": BASE, "start_sha": "5e6dffa2",
                "head_sha": HEAD, "old_path": "a.rs", "new_path": "b.rs",
                "old_line": 4, "new_line": 5 }),
        "an unchanged line has both numbers"
    );
    assert_eq!(sent[2]["position"]["new_line"], 9);
    assert_eq!(sent[2]["position"].get("old_line"), None);
    assert_eq!(
        sent[2]["position"]["line_range"],
        json!({ "start": { "type": "old", "old_line": 7 }, "end": { "type": "new", "new_line": 9 } })
    );
    assert_eq!(sent[3], json!({ "body": "Summary" }));
    assert!(
        server
            .requests()
            .iter()
            .all(|r| !r.target.contains("draft_notes")),
        "drafts begun on the website stay drafts"
    );
}

#[tokio::test]
async fn a_review_of_which_nothing_arrived_fails() {
    let server = FakeServer::start();
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({})),
    );
    let no = json!({ "message": "403 Forbidden" });
    server.on("POST", &at("/merge_requests/133/discussions"), 403, &no);
    server.on("POST", &at("/merge_requests/133/notes"), 403, &no);
    let sent = connect(&server)
        .submit_review(N, &review(Verdict::Comment))
        .await;
    assert_eq!(sent, Err(HostingError::Forbidden("403 Forbidden".into())));
}

#[tokio::test]
async fn asking_for_changes_publishes_no_draft() {
    let server = FakeServer::start();
    let host = connect(&server);
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({})),
    );
    server.on(
        "GET",
        "/api/v4/version",
        200,
        json!({ "version": "19.6.2-ee" }),
    );
    server.on(
        "GET",
        "/api/v4/version",
        200,
        json!({ "version": "19.7.0-ee" }),
    );
    server.on(
        "POST",
        &at("/merge_requests/133/draft_notes/bulk_publish"),
        204,
        "",
    );
    server.on("GET", "/api/v4/user", 200, user(1, "ann"));
    server.on(
        "GET",
        &at("/merge_requests/133/reviewers"),
        200,
        json!([{ "user": user(1, "ann"), "state": "reviewed" }]),
    );
    let ask = NewReview {
        comments: Vec::new(),
        body: String::new(),
        ..review(Verdict::RequestChanges)
    };
    let old = host.submit_review(N, &ask).await;
    assert!(matches!(old, Err(HostingError::Unsupported(_))), "{old:?}");
    assert_eq!(count(&server, "POST"), 0, "19.6 would publish every draft");

    let done = host.submit_review(N, &ask).await.expect("sent");
    assert_eq!(
        last(&server, "POST").json(),
        json!({ "ids": [], "reviewer_state": "requested_changes" })
    );
    assert_eq!(
        done.problems[0].what, "request changes",
        "taken as reviewed"
    );
}

#[tokio::test]
async fn support_follows_the_version_and_survives_its_absence() {
    for (status, body, has) in [
        (200, json!({ "version": "19.8.0-pre" }), true),
        (200, json!({ "version": "17.3.1" }), false),
        (403, json!({ "message": "403 Forbidden" }), false),
    ] {
        let server = FakeServer::start();
        server.on("GET", "/api/v4/version", status, &body);
        let support = connect(&server).support().await.expect("support");
        assert_eq!(support.has(Capability::RequestChanges), has, "{body}");
        assert!(support.has(Capability::ResolveThreads));
    }
}

#[tokio::test]
async fn threads_are_answered_resolved_and_approvals_taken_back() {
    let server = FakeServer::start();
    let host = connect(&server);
    let thread = ThreadId::new("6a9c");
    server.on(
        "POST",
        &at("/merge_requests/133/discussions/6a9c/notes"),
        201,
        json!({}),
    );
    server.on(
        "PUT",
        &at("/merge_requests/133/discussions/6a9c"),
        200,
        json!({}),
    );
    server.on(
        "POST",
        &at("/merge_requests/133/unapprove"),
        404,
        json!({ "message": "404 Not Found" }),
    );
    host.reply(N, &thread, "ok").await.expect("answered");
    assert_eq!(last(&server, "POST").json(), json!({ "body": "ok" }));
    host.resolve_thread(N, &thread).await.expect("resolved");
    assert_eq!(last(&server, "PUT").json(), json!({ "resolved": true }));
    host.reopen_thread(N, &thread).await.expect("reopened");
    assert_eq!(last(&server, "PUT").json(), json!({ "resolved": false }));
    let none = host.withdraw_approval(N).await;
    assert!(matches!(none, Err(HostingError::Rejected(_))));
}
