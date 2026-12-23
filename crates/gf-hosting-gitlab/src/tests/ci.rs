//! Checks, logs and what only GitLab offers.

use super::*;

fn status(id: u64, name: &str, state: &str, allow_failure: bool, url: &str) -> Value {
    json!({ "id": id, "name": name, "status": state, "allow_failure": allow_failure,
            "target_url": url, "sha": HEAD, "ref": "main" })
}

#[tokio::test]
async fn checks_count_the_newest_of_each_job() {
    let server = FakeServer::start();
    let job = |id| format!("https://gitlab.example.com/group/sub/app/-/jobs/{id}");
    server.on(
        "GET",
        &at(&format!("/repository/commits/{HEAD}/statuses?per_page=100")),
        200,
        json!([
            status(90, "test", "failed", false, &job(90)),
            status(91, "audit", "failed", true, &job(91)),
            status(92, "deploy", "manual", true, &job(92)),
            status(
                93,
                "external",
                "success",
                false,
                "https://ci.example.com/jobs/93"
            ),
            status(95, "test", "success", false, &job(95)),
        ]),
    );
    let report = connect(&server).checks(HEAD).await.expect("checks");
    assert_eq!(report.state, Some(CheckState::Passed));
    let read: Vec<_> = report
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state, c.job.as_ref().map(JobId::as_str)))
        .collect();
    assert_eq!(
        read,
        [
            ("audit", CheckState::Failed, Some("91")),
            ("deploy", CheckState::Manual, Some("92")),
            ("external", CheckState::Passed, None),
            ("test", CheckState::Passed, Some("95")),
        ]
    );
    assert_eq!(report.checks[0].importance, Importance::Optional);
}

#[tokio::test]
async fn a_merged_results_pipeline_is_found_through_its_change() {
    let server = FakeServer::start();
    let host = connect(&server);
    let commit = at(&format!("/repository/commits/{HEAD}"));
    server.on("GET", &format!("{commit}/statuses?per_page=100"), 200, "[]");
    server.on(
        "GET",
        &format!("{commit}/merge_requests"),
        200,
        json!([
            merge_request(json!({ "iid": 1, "state": "closed" })),
            merge_request(json!({}))
        ]),
    );
    server.on(
        "GET",
        &at("/merge_requests/133"),
        200,
        merge_request(json!({ "head_pipeline": { "id": 5, "project_id": 99,
            "sha": "a-merge-commit", "status": "failed" } })),
    );
    let jobs = "/api/v4/projects/99/pipelines/5/jobs?per_page=100";
    server.on(
        "GET",
        jobs,
        200,
        json!([{ "id": 8, "name": "rubocop", "status": "failed", "web_url": "https://x/-/jobs/8" }]),
    );
    server.on("GET", jobs, 403, json!({ "message": "403 Forbidden" }));
    server.on("GET", "/api/v4/projects/99/jobs/8/trace", 200, "boom");
    server.on("POST", "/api/v4/projects/99/jobs/8/retry", 201, json!({}));

    let report = host.checks(HEAD).await.expect("checks");
    assert_eq!(report.state, Some(CheckState::Failed));
    let job = report.checks[0].job.as_ref().expect("a job");
    assert_eq!(host.job_log(job).await.as_deref(), Ok("boom"));
    host.retry_job(job).await.expect("again");

    let hidden = host.checks(HEAD).await.expect("checks");
    assert_eq!(hidden.checks[0].name, "pipeline");
    assert_eq!(hidden.checks[0].job, None);
}

#[tokio::test]
async fn only_a_commit_without_any_pipeline_has_no_checks() {
    let server = FakeServer::start();
    let commit = at(&format!("/repository/commits/{HEAD}"));
    server.on("GET", &format!("{commit}/statuses?per_page=100"), 200, "[]");
    server.on("GET", &format!("{commit}/merge_requests"), 200, "[]");
    let report = connect(&server).checks(HEAD).await.expect("checks");
    assert_eq!(report.state, None);
}

#[tokio::test]
async fn actions_are_offered_when_they_can_be_done() {
    let server = FakeServer::start();
    let host = connect(&server);
    let request = at("/merge_requests/133?include_diverged_commits_count=true");
    server.on(
        "GET",
        &request,
        200,
        merge_request(json!({ "diverged_commits_count": 0 })),
    );
    server.on(
        "GET",
        &request,
        200,
        merge_request(json!({ "diverged_commits_count": 2 })),
    );
    server.on(
        "PUT",
        &at("/merge_requests/133/rebase"),
        202,
        json!({ "rebase_in_progress": true }),
    );
    let target = ActionTarget::Change(N);
    assert_eq!(host.actions(&target).await, Ok(Vec::new()), "up to date");
    let actions = host.actions(&target).await.expect("actions");
    assert_eq!(actions[0].risk, Risk::Change);
    let inputs = ActionInputs::new();
    host.run_action(&target, &actions[0].id, &inputs)
        .await
        .expect("rebasing");

    let job = ActionTarget::Job(JobId::new("8"));
    server.on(
        "GET",
        &at("/jobs/8"),
        200,
        json!({ "id": 8, "status": "manual" }),
    );
    server.on("POST", &at("/jobs/8/play"), 200, json!({}));
    let actions = host.actions(&job).await.expect("actions");
    host.run_action(&job, &actions[0].id, &inputs)
        .await
        .expect("started");
    let wrong = host.run_action(&target, &actions[0].id, &inputs).await;
    assert!(matches!(wrong, Err(HostingError::Unsupported(_))));
}

/// What GitLab 19.5 really answers: its documentation shows a link for
/// each job, the server sends null.
#[tokio::test]
async fn a_job_without_a_link_is_known_by_its_pipeline() {
    let server = FakeServer::start();
    let status = |id: u64, name: &str, state: &str| {
        json!({ "id": id, "name": name, "status": state, "allow_failure": false,
                "target_url": null, "pipeline_id": 2 })
    };
    server.on(
        "GET",
        &at(&format!("/repository/commits/{HEAD}/statuses?per_page=100")),
        200,
        json!([status(3, "test", "failed"), status(5, "outside", "success")]),
    );
    server.on(
        "GET",
        &at("/pipelines/2/jobs?per_page=100"),
        200,
        json!([{ "id": 3, "name": "test", "status": "failed", "web_url": "https://x/-/jobs/3" }]),
    );
    let report = connect(&server).checks(HEAD).await.expect("checks");
    let read: Vec<_> = report
        .checks
        .iter()
        .map(|c| (c.job.as_ref().map(JobId::as_str), c.web_url.as_deref()))
        .collect();
    assert_eq!(
        read,
        [(Some("3"), Some("https://x/-/jobs/3")), (None, None)]
    );
}
