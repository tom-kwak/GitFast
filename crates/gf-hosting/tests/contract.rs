//! One scenario against every provider: a caller that knows only the traits
//! must see the same thing whichever service answers.

use std::sync::Arc;

use gf_hosting::model::*;
use gf_hosting::testing::FakeServer;
use gf_hosting::{Hosting, HostingError, HostingProvider};
use gf_hosting_github::GitHub;
use gf_hosting_gitlab::GitLab;
use serde_json::json;

const HEAD: &str = "6dcb09b5b57875f334f61aebed695e2e4193db5e";
const N: ChangeNumber = ChangeNumber(7);

/// A service where change 7 (`topic` into `main`) is open, approved by
/// `bob` and has one failed job, 31. The first merge finds a new push.
fn github(server: &FakeServer) -> Arc<dyn Hosting> {
    let at = |path: &str| format!("/api/v3/repos/team/app{path}");
    let repo = json!({ "full_name": "team/app", "private": true, "default_branch": "main",
        "html_url": "https://h/team/app", "clone_url": "https://h/team/app.git",
        "ssh_url": "git@h:team/app.git", "archived": false, "allow_auto_merge": true,
        "allow_merge_commit": true, "allow_squash_merge": true, "allow_rebase_merge": false,
        "delete_branch_on_merge": false, "permissions": { "push": true } });
    let pull = json!({ "node_id": "PR_7", "number": 7, "state": "open", "title": "Fix it",
        "html_url": "https://h/7", "user": { "login": "ann" }, "body": "Why",
        "labels": [{ "name": "bug", "color": "ff0000" }], "milestone": null, "assignees": [],
        "updated_at": "2026-12-23T00:00:00Z", "merged_at": null, "draft": false,
        "requested_reviewers": [], "requested_teams": [], "auto_merge": null,
        "mergeable": true, "mergeable_state": "clean",
        "head": { "ref": "topic", "sha": HEAD, "repo": repo },
        "base": { "ref": "main", "sha": "abc", "repo": repo } });
    server.on("GET", &at(""), 200, &repo);
    let list = "/pulls?state=open&sort=updated&direction=desc&per_page=100";
    server.on("GET", &at(list), 200, json!([pull]));
    server.on("GET", &at("/pulls/7"), 200, &pull);
    let reviews = json!([{ "id": 1, "node_id": "R", "state": "APPROVED", "body": "",
        "user": { "login": "bob" }, "submitted_at": "2026-12-23T00:00:00Z" }]);
    server.on("GET", &at("/pulls/7/reviews?per_page=100"), 200, reviews);
    let commit = at(&format!("/commits/{HEAD}"));
    let runs = json!({ "total_count": 1, "check_runs": [{ "id": 9, "name": "test",
        "status": "completed", "conclusion": "failure", "html_url": "https://h/runs/3/job/31",
        "details_url": "https://h/team/app/actions/runs/3/job/31",
        "app": { "slug": "github-actions" } }] });
    server.on(
        "GET",
        &format!("{commit}/check-runs?per_page=100&page=1"),
        200,
        runs,
    );
    let none = json!({ "total_count": 0, "statuses": [] });
    server.on(
        "GET",
        &format!("{commit}/status?per_page=100&page=1"),
        200,
        none,
    );
    server.on("GET", &at("/actions/jobs/31/logs"), 200, "boom");
    let moved = json!({ "message": "Head branch was modified." });
    server.on("PUT", &at("/pulls/7/merge"), 409, moved);
    let merged = json!({ "sha": "merged", "merged": true, "message": "ok" });
    server.on("PUT", &at("/pulls/7/merge"), 200, merged);
    let exists =
        json!({ "message": "Validation Failed", "errors": [{ "message": "already exists" }] });
    server.on("POST", &at("/pulls"), 422, exists);
    server.on("POST", &at("/issues/7/comments"), 201, json!({}));
    server.on(
        "GET",
        &at("/pulls/8"),
        404,
        json!({ "message": "Not Found" }),
    );
    server.on(
        "GET",
        &at("/pulls/9"),
        401,
        json!({ "message": "Bad credentials" }),
    );
    GitHub
        .project(server.connection(), "team/app")
        .expect("a project")
}

/// The same as [`github`], as GitLab tells it.
fn gitlab(server: &FakeServer) -> Arc<dyn Hosting> {
    let at = |path: &str| format!("/api/v4/projects/team%2Fapp{path}");
    let user = |id: u64, login: &str| json!({ "id": id, "username": login, "name": login });
    let request = json!({ "id": 70, "iid": 7, "project_id": 1, "title": "Fix it",
        "description": "Why", "state": "opened", "updated_at": "2026-12-23T00:00:00Z",
        "target_branch": "main", "source_branch": "topic", "author": user(1, "ann"),
        "assignees": [], "reviewers": [], "source_project_id": 1, "target_project_id": 1,
        "labels": [{ "name": "bug", "color": "#ff0000" }], "draft": false, "milestone": null,
        "merge_when_pipeline_succeeds": false, "detailed_merge_status": "mergeable",
        "sha": HEAD, "web_url": "https://h/7", "squash": false, "diff_refs": null,
        "head_pipeline": null });
    let project = json!({ "id": 1, "path_with_namespace": "team/app", "visibility": "private",
        "default_branch": "main", "http_url_to_repo": "https://h/team/app.git",
        "ssh_url_to_repo": "git@h:team/app.git", "web_url": "https://h/team/app",
        "merge_method": "merge", "squash_option": "default_off",
        "remove_source_branch_after_merge": false });
    server.on("GET", &at(""), 200, project);
    let list = "/merge_requests?state=opened&scope=all&order_by=updated_at&sort=desc\
                &with_labels_details=true&per_page=50";
    server.on("GET", &at(list), 200, json!([request]));
    server.on("GET", &at("/merge_requests/7"), 200, &request);
    let approvals = json!({ "approved_by": [{ "user": user(2, "bob") }] });
    server.on("GET", &at("/merge_requests/7/approvals"), 200, approvals);
    let statuses = json!([{ "id": 31, "name": "test", "status": "failed",
        "allow_failure": false, "target_url": null, "pipeline_id": 3 }]);
    let path = format!("/repository/commits/{HEAD}/statuses?per_page=100");
    server.on("GET", &at(&path), 200, statuses);
    let jobs = json!([{ "id": 31, "name": "test", "status": "failed",
        "web_url": "https://h/runs/3/job/31" }]);
    server.on("GET", &at("/pipelines/3/jobs?per_page=100"), 200, jobs);
    server.on("GET", &at("/jobs/31/trace"), 200, "boom");
    let moved = json!({ "message": "SHA does not match HEAD of source branch" });
    server.on("PUT", &at("/merge_requests/7/merge"), 409, moved);
    let mut merged = request.clone();
    merged["state"] = json!("merged");
    merged["merge_commit_sha"] = json!("merged");
    server.on("PUT", &at("/merge_requests/7/merge"), 200, merged);
    let exists = json!({ "message": ["already exists"] });
    server.on("POST", &at("/merge_requests"), 409, exists);
    server.on("POST", &at("/merge_requests/7/notes"), 201, json!({}));
    let missing = json!({ "message": "404 Not found" });
    server.on("GET", &at("/merge_requests/8"), 404, missing);
    let refused = json!({ "message": "401 Unauthorized" });
    server.on("GET", &at("/merge_requests/9"), 401, refused);
    GitLab
        .project(server.connection(), "team/app")
        .expect("a project")
}

/// Runs the scenario and notes what the caller sees, but for users' IDs,
/// which are the service's own.
async fn story(host: &dyn Hosting) -> Vec<String> {
    let mut seen = Vec::new();
    seen.push(format!("{:?}", host.repository().await));
    seen.push(format!("{:?}", host.merge_options().await));

    let open = ChangeFilter {
        state: Some(ChangeState::Open),
        ..ChangeFilter::default()
    };
    let page = host.changes(&open, None).await.expect("list");
    assert_eq!(page.items.len(), 1);
    let detail = host.change(page.items[0].number).await.expect("detail");
    for summary in [&page.items[0], &detail.summary] {
        seen.push(format!(
            "{} {} {:?} draft={} {} {:?} {:?} {:?}",
            summary.number,
            summary.title,
            summary.state,
            summary.draft,
            summary.author.login,
            summary.branches,
            summary.labels,
            summary.updated_at,
        ));
    }
    seen.push(format!(
        "{} {:?} {:?} {:?}",
        detail.body, detail.branches, detail.mergeability, detail.auto_merge
    ));
    for reviewer in &detail.reviewers {
        seen.push(format!("{} {:?}", reviewer.user.login, reviewer.verdict));
    }

    let report = host
        .checks(&detail.branches.head_sha)
        .await
        .expect("checks");
    seen.push(format!("{report:?}"));
    let job = report.checks[0].job.as_ref().expect("a job");
    seen.push(host.job_log(job).await.expect("log"));

    host.comment(N, "Thanks").await.expect("comment");
    let spec = MergeSpec {
        head_sha: HEAD.into(),
        method: MergeMethod::Merge,
        message: None,
        head_branch: AfterMerge::Keep,
    };
    let moved = host.merge(N, &spec).await;
    assert!(matches!(moved, Err(HostingError::Outdated(_))), "{moved:?}");
    seen.push(format!("{:?}", host.merge(N, &spec).await));

    let new = NewChange {
        title: "Fix it".into(),
        head: "topic".into(),
        base: "main".into(),
        ..NewChange::default()
    };
    match host.create_change(&new).await {
        Err(HostingError::Rejected(why)) => assert!(why.contains("already exists"), "{why}"),
        other => panic!("{other:?}"),
    }
    let missing = host.change(ChangeNumber(8)).await;
    assert_eq!(missing, Err(HostingError::NotFound));
    let refused = host.change(ChangeNumber(9)).await;
    assert_eq!(refused, Err(HostingError::Refused));
    let target = ActionTarget::Change(N);
    let unknown = host
        .run_action(&target, &ActionId::new("nonsense"), &ActionInputs::new())
        .await;
    assert!(matches!(unknown, Err(HostingError::Unsupported(_))));
    seen
}

#[tokio::test]
async fn a_caller_sees_the_same_whichever_service_answers() {
    let (one, other) = (FakeServer::start(), FakeServer::start());
    let first = story(&*github(&one)).await;
    let second = story(&*gitlab(&other)).await;
    assert_eq!(first, second);
}
