//! The provider against a local server answering as GitLab's documentation
//! shows.

use std::sync::Arc;

use gf_hosting::model::*;
use gf_hosting::testing::{FakeServer, Request};
use gf_hosting::{Hosting, HostingError, HostingProvider};
use serde_json::{Value, json};

use crate::GitLab;

mod ci;
mod reviews;

const P: &str = "/api/v4/projects/group%2Fsub%2Fapp";
const HEAD: &str = "e82eb4a098e32c796079ca3915e07487fc4db24c";
const BASE: &str = "1162f719d711319a2efb2a35566f3bfdadee8bab";

fn at(rest: &str) -> String {
    format!("{P}{rest}")
}

fn connect(server: &FakeServer) -> Arc<dyn Hosting> {
    GitLab
        .project(server.connection(), "group/sub/app")
        .expect("a project")
}

fn user(id: u64, login: &str) -> Value {
    json!({ "id": id, "username": login, "name": login.to_uppercase(), "state": "active",
            "web_url": format!("https://gitlab.com/{login}") })
}

/// A merge request as `GET /merge_requests/:iid` answers, with `changes`.
fn merge_request(changes: Value) -> Value {
    let mut request = json!({
        "id": 155016530, "iid": 133, "project_id": 15,
        "title": "Manual job rules", "description": "Why", "state": "opened",
        "updated_at": "2022-05-14T03:38:31.354Z",
        "target_branch": "main", "source_branch": "manual-job-rules",
        "author": user(4155490, "marcel"),
        "assignees": [], "reviewers": [],
        "source_project_id": 15, "target_project_id": 15,
        "labels": [], "draft": false, "milestone": null,
        "merge_when_pipeline_succeeds": false,
        "merge_status": "can_be_merged", "detailed_merge_status": "mergeable",
        "sha": HEAD, "merge_commit_sha": null, "squash_commit_sha": null,
        "web_url": "https://gitlab.com/group/sub/app/-/merge_requests/133",
        "squash": false,
        "diff_refs": { "base_sha": BASE, "head_sha": HEAD, "start_sha": "5e6dffa2" },
        "head_pipeline": null,
    });
    for (key, value) in changes.as_object().expect("an object") {
        request[key] = value.clone();
    }
    request
}

/// The last request with this method.
fn last(server: &FakeServer, method: &str) -> Request {
    server
        .requests()
        .into_iter()
        .rfind(|r| r.method == method)
        .expect("such a request")
}

fn count(server: &FakeServer, method: &str) -> usize {
    server
        .requests()
        .iter()
        .filter(|r| r.method == method)
        .count()
}

fn spec(method: MergeMethod) -> MergeSpec {
    MergeSpec {
        head_sha: HEAD.into(),
        method,
        message: Some("Ship it".into()),
        head_branch: AfterMerge::Delete,
    }
}

const N: ChangeNumber = ChangeNumber(133);

#[test]
fn only_a_project_path_makes_a_project() {
    let server = FakeServer::start();
    for path in ["app", "group/", "/app", "a/../b", "a/-/b"] {
        assert!(GitLab.project(server.connection(), path).is_err(), "{path}");
    }
}

#[test]
fn pages_and_refs_are_gitlab_s() {
    let server = FakeServer::start();
    let host = connect(&server);
    let url = |target| {
        let url = host.web_url(&target);
        url.strip_prefix(&format!("http://{}/group/sub/app", server.host()))
            .expect("a page of the project")
            .to_owned()
    };
    assert_eq!(url(WebTarget::Project), "");
    assert_eq!(
        url(WebTarget::Branch("fix/a#1".into())),
        "/-/tree/fix/a%231"
    );
    assert_eq!(url(WebTarget::Commit("abc".into())), "/-/commit/abc");
    assert_eq!(url(WebTarget::Change(N)), "/-/merge_requests/133");
    let file = |lines| WebTarget::File {
        revision: "abc".into(),
        path: "src/a b?.rs".into(),
        lines,
    };
    assert_eq!(url(file(None)), "/-/blob/abc/src/a%20b%3F.rs");
    assert_eq!(url(file(Some((3, 3)))), "/-/blob/abc/src/a%20b%3F.rs#L3");
    assert_eq!(url(file(Some((3, 7)))), "/-/blob/abc/src/a%20b%3F.rs#L3-7");
    assert_eq!(
        url(WebTarget::NewChange {
            head: "fix/a&b".into(),
            base: Some("main".into())
        }),
        "/-/merge_requests/new?merge_request%5Bsource_branch%5D=fix%2Fa%26b&merge_request%5Btarget_branch%5D=main"
    );
    assert_eq!(host.head_ref(N), "refs/merge-requests/133/head");
}

#[tokio::test]
async fn a_list_is_filtered_by_the_server_and_paged() {
    let server = FakeServer::start();
    let host = connect(&server);
    let first = at(
        "/merge_requests?state=opened&scope=reviews_for_me&order_by=updated_at&sort=desc\
         &with_labels_details=true&per_page=50&search=job+rules",
    );
    let second = format!("http://{}{P}/merge_requests?page=2", server.host());
    server.on_with(
        "GET",
        &first,
        200,
        vec![("Link", format!("<{second}>; rel=\"next\""))],
        json!([merge_request(json!({
            "title": "Draft: Manual job rules", "draft": true,
            "labels": [{ "name": "ci", "color": "#ff0000" }],
        }))]),
    );
    server.on(
        "GET",
        &at("/merge_requests?page=2"),
        200,
        json!([merge_request(json!({ "iid": 7, "state": "locked" }))]),
    );
    let filter = ChangeFilter {
        state: Some(ChangeState::Open),
        scope: ChangeScope::ReviewRequested,
        search: Some("job rules".into()),
        ..ChangeFilter::default()
    };
    let page = host.changes(&filter, None).await.expect("a page");
    let change = &page.items[0];
    assert_eq!(
        change.title, "Manual job rules",
        "the mark is told by `draft`"
    );
    assert!(change.draft);
    assert_eq!(change.labels[0].color.as_deref(), Some("ff0000"));
    assert_eq!(change.updated_at, Some(1_652_499_511));
    let next = host
        .changes(&filter, page.next.as_ref())
        .await
        .expect("two");
    assert_eq!(
        next.items[0].state,
        ChangeState::Open,
        "locked: being merged"
    );
    assert_eq!(next.next, None);
    assert_eq!(last(&server, "GET").header("private-token"), Some("tok"));
}

#[tokio::test]
async fn a_branch_of_a_fork_is_not_the_project_s_own() {
    let server = FakeServer::start();
    server.on(
        "GET",
        &at(
            "/merge_requests?state=all&scope=all&order_by=updated_at&sort=desc\
             &with_labels_details=true&per_page=50&source_branch=fix",
        ),
        200,
        json!([
            merge_request(json!({ "iid": 1, "source_project_id": 99 })),
            merge_request(json!({ "iid": 2 })),
        ]),
    );
    let filter = ChangeFilter {
        head_branch: Some("fix".into()),
        ..ChangeFilter::default()
    };
    let page = connect(&server).changes(&filter, None).await.expect("page");
    let numbers: Vec<_> = page.items.iter().map(|c| c.number).collect();
    assert_eq!(numbers, [ChangeNumber(2)]);
}

#[tokio::test]
async fn details_name_the_fork_and_what_each_reviewer_said() {
    let server = FakeServer::start();
    let people = json!([
        user(1, "ann"),
        user(2, "bob"),
        user(3, "cid"),
        user(4, "dee")
    ]);
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({ "source_project_id": 99, "reviewers": people,
            "detailed_merge_status": "not_approved", "merge_when_pipeline_succeeds": true })),
    );
    let said = |id, login, state| json!({ "user": user(id, login), "state": state });
    server.on(
        "GET",
        &at("/merge_requests/133/reviewers"),
        200,
        json!([
            said(1, "ann", "requested_changes"),
            said(2, "bob", "reviewed"),
            said(3, "cid", "unreviewed"),
            said(4, "dee", "approved"),
        ]),
    );
    server.on(
        "GET",
        &at("/merge_requests/133/approvals"),
        200,
        json!({ "approved": true, "approved_by": [{ "user": user(4, "dee") }, { "user": user(5, "eve") }] }),
    );
    server.on(
        "GET",
        "/api/v4/projects/99",
        200,
        json!({ "path_with_namespace": "marcel/app" }),
    );
    let detail = connect(&server).change(N).await.expect("details");
    let verdicts: Vec<_> = detail
        .reviewers
        .iter()
        .map(|r| (r.user.login.as_str(), r.verdict))
        .collect();
    assert_eq!(
        verdicts,
        [
            ("ann", ReviewState::ChangesRequested),
            ("bob", ReviewState::Commented),
            ("cid", ReviewState::Waiting),
            ("dee", ReviewState::Approved),
            ("eve", ReviewState::Approved),
        ]
    );
    assert_eq!(
        detail.branches.head_repo,
        HeadRepo::Fork(Some("marcel/app".into()))
    );
    assert_eq!(
        detail.mergeability,
        Mergeability::Blocked(Blocker::NeedsApproval)
    );
    assert_eq!(detail.auto_merge, AutoMergeState::On);
}

#[test]
fn every_merge_status_reads_as_a_reason() {
    let read = |changes| {
        serde_json::from_value::<crate::wire::WireMergeRequest>(merge_request(changes))
            .expect("a merge request")
            .mergeability()
    };
    for (status, blocker) in [
        ("draft_status", Blocker::Draft),
        ("conflict", Blocker::Conflicts),
        ("need_rebase", Blocker::Behind),
        ("ci_still_running", Blocker::ChecksRunning),
        ("ci_must_pass", Blocker::ChecksFailed),
        ("requested_changes", Blocker::ChangesRequested),
        ("discussions_not_resolved", Blocker::UnresolvedThreads),
        ("locked_paths", Blocker::Other("locked_paths".into())),
        ("from_the_future", Blocker::Other("from_the_future".into())),
    ] {
        assert_eq!(
            read(json!({ "detailed_merge_status": status })),
            Mergeability::Blocked(blocker),
            "{status}"
        );
    }
    assert_eq!(read(json!({})), Mergeability::Ready);
    assert_eq!(
        read(json!({ "detailed_merge_status": "preparing" })),
        Mergeability::Checking
    );
    assert_eq!(
        read(json!({ "state": "merged" })),
        Mergeability::Blocked(Blocker::NotOpen)
    );
    // Before 15.6.
    assert_eq!(
        read(json!({ "detailed_merge_status": null, "merge_status": "cannot_be_merged" })),
        Mergeability::Blocked(Blocker::Conflicts)
    );
}

#[tokio::test]
async fn creating_tells_what_gitlab_left_out() {
    let server = FakeServer::start();
    server.on(
        "POST",
        &at("/merge_requests"),
        201,
        merge_request(json!({ "labels": ["ci"], "reviewers": [user(1, "ann")] })),
    );
    let new = NewChange {
        title: "Fix".into(),
        body: "Why".into(),
        head: "fix".into(),
        base: "main".into(),
        draft: true,
        labels: vec!["ci".into()],
        reviewers: vec![UserId::new("1"), UserId::new("2")],
        milestone: Some(MilestoneId::new("12")),
        ..NewChange::default()
    };
    let done = connect(&server).create_change(&new).await.expect("created");
    assert_eq!(done.value, N);
    let problems: Vec<_> = done.problems.iter().map(|p| p.what).collect();
    assert_eq!(problems, ["ask every reviewer"], "Free takes only one");
    assert_eq!(
        last(&server, "POST").json(),
        json!({ "title": "Draft: Fix", "description": "Why", "source_branch": "fix",
                "target_branch": "main", "labels": "ci", "reviewer_ids": [1, 2], "milestone_id": 12 })
    );
}

#[tokio::test]
async fn a_change_from_a_fork_is_posted_to_the_fork() {
    let server = FakeServer::start();
    server.on(
        "GET",
        P,
        200,
        json!({ "id": 15, "path_with_namespace": "group/sub/app",
                "http_url_to_repo": "https://x/app.git", "web_url": "https://x/app" }),
    );
    server.on(
        "POST",
        "/api/v4/projects/me%2Fapp/merge_requests",
        201,
        merge_request(json!({ "source_project_id": 99 })),
    );
    let new = NewChange {
        title: "Fix".into(),
        head: "fix".into(),
        head_repo: Some("me/app".into()),
        base: "main".into(),
        ..NewChange::default()
    };
    connect(&server).create_change(&new).await.expect("created");
    assert_eq!(last(&server, "POST").json()["target_project_id"], 15);
}

#[tokio::test]
async fn a_second_change_for_a_branch_is_rejected_not_outdated() {
    let server = FakeServer::start();
    let why = "Another open merge request already exists for this source branch: !5";
    server.on(
        "POST",
        &at("/merge_requests"),
        409,
        json!({ "message": [why] }),
    );
    let refused = connect(&server).create_change(&NewChange::default()).await;
    assert_eq!(refused, Err(HostingError::Rejected(why.into())));
}

#[tokio::test]
async fn other_conflicts_do_not_ask_to_reload() {
    let server = FakeServer::start();
    let host = connect(&server);
    let conflict = json!({ "message": "409 Conflict" });
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({})),
    );
    server.on("PUT", &at("/merge_requests/133"), 409, &conflict);
    server.on("PUT", &at("/merge_requests/133/rebase"), 409, &conflict);
    server.on(
        "POST",
        &at("/merge_requests/133/cancel_auto_merge"),
        409,
        &conflict,
    );
    let rejected = HostingError::Rejected("409 Conflict".into());
    let edit = ChangeEdit {
        state: Some(ChangeState::Open),
        ..ChangeEdit::default()
    };
    assert_eq!(host.edit_change(N, &edit).await, Err(rejected.clone()));
    assert_eq!(
        host.set_draft(N, DraftState::Draft).await,
        Err(rejected.clone())
    );
    assert_eq!(host.cancel_auto_merge(N).await, Err(rejected.clone()));
    let rebase = host
        .run_action(
            &ActionTarget::Change(N),
            &ActionId::new("rebase"),
            &ActionInputs::new(),
        )
        .await;
    assert_eq!(rebase, Err(rejected));
}

#[tokio::test]
async fn a_new_title_keeps_the_draft_and_nobody_is_user_zero() {
    let server = FakeServer::start();
    let draft = merge_request(json!({ "title": "[Draft] Old", "draft": true }));
    server.on("GET", &at("/merge_requests/133"), 200, &draft);
    server.on("PUT", &at("/merge_requests/133"), 200, &draft);
    let edit = ChangeEdit {
        title: Some("New".into()),
        state: Some(ChangeState::Closed),
        labels: Some(Vec::new()),
        assignees: Some(Vec::new()),
        milestone: Some(None),
        ..ChangeEdit::default()
    };
    let done = connect(&server)
        .edit_change(N, &edit)
        .await
        .expect("edited");
    assert_eq!(done.problems, []);
    assert_eq!(
        last(&server, "PUT").json(),
        json!({ "title": "Draft: New", "state_event": "close", "labels": "",
                "assignee_ids": [0], "milestone_id": 0 })
    );
}

#[tokio::test]
async fn a_draft_is_marked_in_the_title() {
    for (title, draft, state, sent) in [
        ("Fix", false, DraftState::Draft, Some("Draft: Fix")),
        ("Draft: Fix", true, DraftState::Draft, None),
        ("[Draft] draft: Fix", true, DraftState::Ready, Some("Fix")),
        ("(Draft) Fix", true, DraftState::Ready, Some("Fix")),
        ("Drafting rules", false, DraftState::Ready, None),
    ] {
        let server = FakeServer::start();
        let request = merge_request(json!({ "title": title, "draft": draft }));
        server.on("GET", &at("/merge_requests/133"), 200, &request);
        server.on("PUT", &at("/merge_requests/133"), 200, &request);
        connect(&server).set_draft(N, state).await.expect("set");
        match sent {
            Some(sent) => assert_eq!(last(&server, "PUT").json(), json!({ "title": sent })),
            None => assert_eq!(count(&server, "PUT"), 0, "{title}"),
        }
    }
}

#[tokio::test]
async fn merge_choices_come_from_the_project() {
    use MergeMethod::{FastForward, Merge, Squash};
    for (method, squash, methods) in [
        ("merge", "default_off", vec![Merge, Squash]),
        ("rebase_merge", "default_on", vec![Squash, Merge]),
        ("ff", "never", vec![FastForward]),
        ("ff", "always", vec![Squash]),
    ] {
        let server = FakeServer::start();
        server.on(
            "GET",
            P,
            200,
            json!({ "id": 15, "path_with_namespace": "group/sub/app", "merge_method": method,
                    "squash_option": squash, "remove_source_branch_after_merge": true,
                    "http_url_to_repo": "https://x/app.git", "web_url": "https://x/app" }),
        );
        let options = connect(&server).merge_options().await.expect("options");
        assert_eq!(options.methods, methods, "{method} {squash}");
        assert!(options.deletes_branch);
    }
}

#[tokio::test]
async fn a_merge_names_the_head_and_overrides_the_squash_setting() {
    let server = FakeServer::start();
    let open = merge_request(json!({ "squash": true }));
    server.on("GET", &at("/merge_requests/133"), 200, &open);
    server.on("PUT", &at("/merge_requests/133"), 200, &open);
    server.on(
        "PUT",
        &at("/merge_requests/133/merge"),
        200,
        merge_request(json!({ "state": "merged", "merge_commit_sha": "9999" })),
    );
    let done = connect(&server)
        .merge(N, &spec(MergeMethod::Merge))
        .await
        .expect("merged");
    assert_eq!(
        done.value,
        MergeOutcome::Merged {
            sha: Some("9999".into())
        }
    );
    let puts: Vec<Value> = server
        .requests()
        .iter()
        .filter(|r| r.method == "PUT")
        .map(Request::json)
        .collect();
    assert_eq!(
        puts,
        [
            json!({ "squash": false }),
            json!({ "sha": HEAD, "squash": false, "should_remove_source_branch": true,
                    "merge_commit_message": "Ship it" }),
        ],
        "`squash: false` alone is ignored by the merge"
    );
}

#[tokio::test]
async fn a_merge_that_waits_for_a_train_is_queued() {
    let server = FakeServer::start();
    let open = merge_request(json!({}));
    server.on("GET", &at("/merge_requests/133"), 200, &open);
    server.on("PUT", &at("/merge_requests/133/merge"), 200, &open);
    let done = connect(&server)
        .merge(N, &spec(MergeMethod::Squash))
        .await
        .expect("queued");
    assert_eq!(done.value, MergeOutcome::Queued);
    assert_eq!(
        last(&server, "PUT").json()["squash_commit_message"],
        "Ship it"
    );
}

#[tokio::test]
async fn a_new_push_makes_merging_and_approving_outdated() {
    // Seen before asking.
    let server = FakeServer::start();
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({ "sha": "other" })),
    );
    let result = connect(&server).merge(N, &spec(MergeMethod::Merge)).await;
    assert!(matches!(result, Err(HostingError::Outdated(_))));
    assert_eq!(count(&server, "PUT"), 0);

    // Pushed in between: the server's own 409.
    let server = FakeServer::start();
    let host = connect(&server);
    let conflict = json!({ "message": "SHA does not match HEAD of source branch: ff" });
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({})),
    );
    server.on("PUT", &at("/merge_requests/133/merge"), 409, &conflict);
    server.on("POST", &at("/merge_requests/133/approve"), 409, &conflict);
    let merged = host.merge(N, &spec(MergeMethod::Merge)).await;
    assert!(
        matches!(merged, Err(HostingError::Outdated(_))),
        "{merged:?}"
    );
    let approved = host
        .submit_review(N, &reviews::review(Verdict::Approve))
        .await;
    assert!(
        matches!(approved, Err(HostingError::Outdated(_))),
        "{approved:?}"
    );
    assert_eq!(count(&server, "POST"), 1, "no comment went out");
}

#[tokio::test]
async fn a_refused_merge_says_what_is_in_the_way() {
    let server = FakeServer::start();
    let host = connect(&server);
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({ "detailed_merge_status": "need_rebase" })),
    );
    let target = at("/merge_requests/133/merge");
    server.on(
        "PUT",
        &target,
        405,
        json!({ "message": "405 Method Not Allowed" }),
    );
    server.on(
        "PUT",
        &target,
        401,
        json!({ "message": "401 Unauthorized" }),
    );
    let blocked = host.merge(N, &spec(MergeMethod::Merge)).await;
    assert!(
        matches!(&blocked, Err(HostingError::Rejected(why)) if why.contains("need_rebase")),
        "{blocked:?}"
    );
    let not_allowed = host.merge(N, &spec(MergeMethod::Merge)).await;
    assert!(
        matches!(not_allowed, Err(HostingError::Forbidden(_))),
        "401 after a good answer is no bad token"
    );
}

#[tokio::test]
async fn auto_merge_is_asked_for_by_both_names() {
    let server = FakeServer::start();
    let host = connect(&server);
    let open = merge_request(json!({}));
    server.on("GET", &at("/merge_requests/133"), 200, &open);
    server.on("PUT", &at("/merge_requests/133/merge"), 200, &open);
    host.enable_auto_merge(N, &spec(MergeMethod::Squash))
        .await
        .expect("on");
    let sent = last(&server, "PUT").json();
    assert_eq!(sent["auto_merge"], true);
    assert_eq!(sent["merge_when_pipeline_succeeds"], true, "before 17.11");

    let missing = json!({ "error": "404 Not Found" });
    server.on(
        "POST",
        &at("/merge_requests/133/cancel_auto_merge"),
        404,
        missing,
    );
    server.on(
        "POST",
        &at("/merge_requests/133/cancel_merge_when_pipeline_succeeds"),
        201,
        json!({ "status": "success" }),
    );
    host.cancel_auto_merge(N).await.expect("off, before 19.5");
}

#[tokio::test]
async fn a_token_for_git_alone_is_told_what_it_lacks() {
    let server = FakeServer::start();
    server.on(
        "GET",
        &at("/merge_requests/133"),
        403,
        json!({ "error": "insufficient_scope", "scope": "api read_api",
                "error_description": "The request requires higher privileges than provided by the access token." }),
    );
    let refused = connect(&server).change(N).await;
    assert!(
        matches!(&refused, Err(HostingError::Forbidden(why)) if why.contains("`api` scope")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_project_s_people_labels_and_milestones() {
    let server = FakeServer::start();
    let host = connect(&server);
    let mut gone = user(2, "bob");
    gone["state"] = json!("blocked");
    server.on(
        "GET",
        &at("/members/all?per_page=100"),
        200,
        json!([user(1, "ann"), gone, user(1, "ann")]),
    );
    server.on(
        "GET",
        &at("/labels?per_page=100"),
        200,
        json!([{ "id": 1, "name": "bug", "color": "#d9534f" }]),
    );
    server.on(
        "GET",
        &at("/milestones?state=active&per_page=100"),
        200,
        json!([{ "id": 12, "iid": 3, "title": "10.0" }]),
    );
    let people = host.people().await.expect("people");
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].name, "ANN");
    assert_eq!(host.labels().await.expect("labels")[0].name, "bug");
    let milestones = host.milestones().await.expect("milestones");
    assert_eq!(milestones[0].id.as_str(), "12", "the ID, not the iid");
}

#[tokio::test]
async fn an_account_lists_what_it_can_clone() {
    let server = FakeServer::start();
    let account = GitLab.account(server.connection()).expect("an account");
    server.on("GET", "/api/v4/user", 200, user(1, "ann"));
    server.on(
        "GET",
        "/api/v4/projects?membership=true&archived=false&order_by=last_activity_at&sort=desc\
         &per_page=50&search=me%2Fapp&search_namespaces=true",
        200,
        json!([{ "id": 4, "path_with_namespace": "me/app", "description": "",
                 "visibility": "internal", "default_branch": "main",
                 "http_url_to_repo": "https://x/me/app.git", "ssh_url_to_repo": "git@x:me/app.git",
                 "web_url": "https://x/me/app",
                 "forked_from_project": { "id": 1, "path_with_namespace": "group/app" } }]),
    );
    assert_eq!(account.me().await.expect("me").login, "ann");
    let page = account
        .repositories(Some("me/app"), None)
        .await
        .expect("repositories");
    let repository = &page.items[0];
    assert_eq!(repository.visibility, Visibility::Internal);
    assert_eq!(repository.description, None);
    assert_eq!(repository.parent.as_deref(), Some("group/app"));
}

#[test]
fn a_self_hosted_gitlab_answers_on_its_own_host() {
    let api = GitLab.user_api("http", "gitlab.local:8080").expect("api");
    assert_eq!(api.url, "http://gitlab.local:8080/api/v4/user");
    assert!(
        api.forbidden_is_valid,
        "a token for Git alone still logs in"
    );
}
