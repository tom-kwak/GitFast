//! Against a real GitLab (`--ignored`, and only when `GF_GITLAB_URL` is
//! set). Each test makes a project of its own and deletes it, so they run
//! side by side.
//!
//! ```text
//! GF_GITLAB_URL=http://localhost:8929 GF_GITLAB_TOKEN=glpat-… GF_GITLAB_DEV_TOKEN=glpat-… \
//!   cargo test -p gf-hosting-gitlab --test live -- --ignored
//! ```
//!
//! Both tokens need the `api` scope. The first is an administrator's, the
//! second another user's.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gf_hosting::http::{Api, Client, Connection};
use gf_hosting::model::*;
use gf_hosting::{Hosting, HostingError, HostingProvider};
use gf_hosting_gitlab::GitLab;
use reqwest::Method;
use serde_json::{Value, json};

/// Longest wait for GitLab's background work.
const PATIENCE: Duration = Duration::from_secs(50);

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

struct Server {
    protocol: String,
    host: String,
}

impl Server {
    fn api(&self, token: &str) -> Api {
        let base = format!("{}://{}/api/v4", self.protocol, self.host);
        let client = Client::new("gf-live-test").expect("client");
        Api::new(client, &base, ("PRIVATE-TOKEN", token.into()), &[]).expect("api")
    }

    fn project(&self, token: &str, path: &str) -> Arc<dyn Hosting> {
        let connection = Connection {
            client: Client::new("gf-live-test").expect("client"),
            protocol: self.protocol.clone(),
            host: self.host.clone(),
            token: token.into(),
        };
        GitLab.project(connection, path).expect("project")
    }
}

/// A project with `main` and a merge request's branch `topic`.
struct Fixture {
    server: Server,
    api: Api,
    dev: String,
    id: u64,
    path: String,
    host: Arc<dyn Hosting>,
}

const FILE: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
/// `two` is gone, `five` changed, `nine` and `ten` are new.
const EDITED: &str = "one\nthree\nfour\nFIVE\nsix\nseven\neight\nnine\nten\n";

impl Fixture {
    async fn new(name: &str) -> Option<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let Some(url) = var("GF_GITLAB_URL") else {
            eprintln!("GF_GITLAB_URL not set: skipped");
            return None;
        };
        let token = var("GF_GITLAB_TOKEN").expect("GF_GITLAB_TOKEN");
        let dev = var("GF_GITLAB_DEV_TOKEN").expect("GF_GITLAB_DEV_TOKEN");
        let (protocol, host) = url.trim_end_matches('/').split_once("://").expect("url");
        let server = Server {
            protocol: protocol.into(),
            host: host.into(),
        };
        let api = server.api(&token);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after 1970")
            .as_millis();
        let name = format!("gf-{name}-{stamp}-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let project: Value = api
            .call(Method::POST, ["projects"])
            .json(
                &json!({ "name": name, "initialize_with_readme": true, "default_branch": "main",
                           "visibility": "public" }),
            )
            .fetch()
            .await
            .expect("project created");
        let id = project["id"].as_u64().expect("id");
        let path = project["path_with_namespace"]
            .as_str()
            .expect("path")
            .to_owned();
        let fixture = Self {
            host: server.project(&token, &path),
            server,
            api,
            dev,
            id,
            path,
        };
        let member: Value = fixture
            .server
            .api(&fixture.dev)
            .call(Method::GET, ["user"])
            .fetch()
            .await
            .expect("dev");
        fixture
            .post(
                &["members"],
                json!({ "user_id": member["id"], "access_level": 40 }),
            )
            .await;
        fixture
            .commit("main", None, &[("create", "src/a b.txt", FILE)])
            .await;
        Some(fixture)
    }

    async fn post(&self, rest: &[&str], body: Value) -> Value {
        let id = self.id.to_string();
        let path: Vec<&str> = ["projects", &id]
            .into_iter()
            .chain(rest.iter().copied())
            .collect();
        self.api
            .call(Method::POST, path)
            .json(&body)
            .fetch()
            .await
            .unwrap_or_else(|e| panic!("POST {rest:?}: {e}"))
    }

    async fn commit(
        &self,
        branch: &str,
        from: Option<&str>,
        files: &[(&str, &str, &str)],
    ) -> String {
        let actions: Vec<Value> = files
            .iter()
            .map(|(action, path, content)| json!({ "action": action, "file_path": path, "content": content }))
            .collect();
        let mut body = json!({ "branch": branch, "commit_message": format!("edit {branch}"), "actions": actions });
        if let Some(from) = from {
            body["start_branch"] = json!(from);
        }
        let commit = self.post(&["repository", "commits"], body).await;
        commit["id"].as_str().expect("sha").to_owned()
    }

    fn new_change(&self) -> NewChange {
        NewChange {
            title: "Edit a file".into(),
            body: "Why **so**".into(),
            head: "topic".into(),
            base: "main".into(),
            ..NewChange::default()
        }
    }

    /// `topic` with an edited file and a merge request ready to merge.
    async fn change(&self) -> (ChangeNumber, ChangeDetail) {
        self.commit("topic", Some("main"), &[("update", "src/a b.txt", EDITED)])
            .await;
        let done = self
            .host
            .create_change(&self.new_change())
            .await
            .expect("created");
        assert_eq!(done.problems, []);
        let detail = self
            .until(done.value, |d| d.mergeability != Mergeability::Checking)
            .await;
        (done.value, detail)
    }

    async fn until(&self, n: ChangeNumber, ready: impl Fn(&ChangeDetail) -> bool) -> ChangeDetail {
        let start = std::time::Instant::now();
        loop {
            let detail = self.host.change(n).await.expect("detail");
            if ready(&detail) {
                return detail;
            }
            assert!(start.elapsed() < PATIENCE, "still {detail:?}");
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    }

    fn as_dev(&self) -> Arc<dyn Hosting> {
        self.server.project(&self.dev, &self.path)
    }

    fn spec(&self, detail: &ChangeDetail, method: MergeMethod, after: AfterMerge) -> MergeSpec {
        MergeSpec {
            head_sha: detail.branches.head_sha.clone(),
            method,
            message: Some("Merged by gf\n\nBody".into()),
            head_branch: after,
        }
    }

    async fn has_branch(&self, name: &str) -> bool {
        let id = self.id.to_string();
        let found = self
            .api
            .call(
                Method::GET,
                ["projects", &id, "repository", "branches", name],
            )
            .fetch::<Value>()
            .await;
        match found {
            Ok(_) => true,
            Err(HostingError::NotFound) => false,
            Err(error) => panic!("branch {name}: {error}"),
        }
    }

    async fn drop_project(self) {
        let id = self.id.to_string();
        self.api
            .call(Method::DELETE, ["projects", &id])
            .send()
            .await
            .expect("deleted");
    }
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn a_change_is_opened_edited_drafted_and_found() {
    let Some(f) = Fixture::new("edit").await else {
        return;
    };
    let label = f
        .post(&["labels"], json!({ "name": "bug", "color": "#ff0000" }))
        .await;
    assert_eq!(label["name"], "bug");
    let milestone = f.post(&["milestones"], json!({ "title": "v1" })).await;
    let people = f.host.people().await.expect("people");
    let dev = people
        .iter()
        .find(|p| p.login == "dev")
        .expect("dev is a member")
        .clone();
    f.commit("topic", Some("main"), &[("update", "src/a b.txt", EDITED)])
        .await;
    let new = NewChange {
        draft: true,
        labels: vec!["bug".into()],
        assignees: vec![dev.id.clone()],
        reviewers: vec![dev.id.clone()],
        milestone: Some(MilestoneId::new(milestone["id"].to_string())),
        ..f.new_change()
    };
    let done = f.host.create_change(&new).await.expect("created");
    assert_eq!(done.problems, []);
    let n = done.value;
    let detail = f
        .until(n, |d| d.mergeability != Mergeability::Checking)
        .await;
    assert!(detail.summary.draft);
    assert_eq!(detail.summary.title, "Edit a file");
    assert_eq!(detail.mergeability, Mergeability::Blocked(Blocker::Draft));
    assert_eq!(detail.reviewers.len(), 1);
    assert_eq!(detail.milestone.expect("milestone").title, "v1");

    // A second one for the same branches is refused with the reason.
    match f.host.create_change(&f.new_change()).await {
        Err(HostingError::Rejected(why)) => assert!(why.contains("already exists"), "{why}"),
        other => panic!("{other:?}"),
    }

    let edit = ChangeEdit {
        title: Some("Renamed".into()),
        labels: Some(vec![]),
        milestone: Some(None),
        ..ChangeEdit::default()
    };
    assert_eq!(
        f.host.edit_change(n, &edit).await.expect("edited").problems,
        []
    );
    let detail = f.host.change(n).await.expect("detail");
    assert_eq!(
        (detail.summary.title.as_str(), detail.summary.draft),
        ("Renamed", true)
    );
    assert!(detail.summary.labels.is_empty() && detail.milestone.is_none());
    f.host.set_draft(n, DraftState::Ready).await.expect("ready");
    let detail = f
        .until(n, |d| d.mergeability != Mergeability::Checking)
        .await;
    assert!(!detail.summary.draft);
    assert_eq!(detail.summary.title, "Renamed");

    let list = |filter: ChangeFilter| {
        let host = Arc::clone(&f.host);
        async move { host.changes(&filter, None).await.expect("list").items.len() }
    };
    let open = ChangeFilter {
        state: Some(ChangeState::Open),
        ..ChangeFilter::default()
    };
    assert_eq!(
        list(ChangeFilter {
            scope: ChangeScope::Mine,
            ..open.clone()
        })
        .await,
        1
    );
    assert_eq!(
        list(ChangeFilter {
            scope: ChangeScope::ReviewRequested,
            ..open.clone()
        })
        .await,
        0
    );
    assert_eq!(
        list(ChangeFilter {
            head_branch: Some("topic".into()),
            ..open.clone()
        })
        .await,
        1
    );
    assert_eq!(
        list(ChangeFilter {
            head_branch: Some("other".into()),
            ..open.clone()
        })
        .await,
        0
    );
    let asked = ChangeFilter {
        scope: ChangeScope::ReviewRequested,
        ..open.clone()
    };
    assert_eq!(
        f.as_dev()
            .changes(&asked, None)
            .await
            .expect("list")
            .items
            .len(),
        1
    );

    let closed = ChangeEdit {
        state: Some(ChangeState::Closed),
        ..ChangeEdit::default()
    };
    f.host.edit_change(n, &closed).await.expect("closed");
    assert_eq!(list(open).await, 0);
    f.drop_project().await;
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn line_comments_land_on_their_lines_and_threads_resolve() {
    let Some(f) = Fixture::new("review").await else {
        return;
    };
    let (n, detail) = f.change().await;
    let anchor = |line, start| Anchor {
        old_path: "src/a b.txt".into(),
        new_path: "src/a b.txt".into(),
        start,
        line,
    };
    let anchors = [
        anchor(DiffLine::Added { new: 8 }, None),
        anchor(DiffLine::Removed { old: 2 }, None),
        anchor(DiffLine::Context { old: 3, new: 2 }, None),
        anchor(DiffLine::Added { new: 9 }, Some(DiffLine::Added { new: 8 })),
        anchor(
            DiffLine::Context { old: 4, new: 3 },
            Some(DiffLine::Context { old: 3, new: 2 }),
        ),
        anchor(
            DiffLine::Added { new: 4 },
            Some(DiffLine::Removed { old: 5 }),
        ),
    ];
    // A draft begun on the website must stay one.
    let iid = n.to_string();
    let draft = f
        .post(
            &["merge_requests", &iid, "draft_notes"],
            json!({ "note": "my unsent draft" }),
        )
        .await;
    let review = NewReview {
        verdict: Verdict::Comment,
        body: "Summary".into(),
        head_sha: detail.branches.head_sha.clone(),
        comments: anchors
            .iter()
            .enumerate()
            .map(|(i, a)| LineComment {
                anchor: a.clone(),
                body: format!("comment {i}"),
            })
            .collect(),
    };
    let done = f.host.submit_review(n, &review).await.expect("sent");
    assert_eq!(done.problems, []);
    let threads = f.host.threads(n).await.expect("threads");
    for (i, expected) in anchors.iter().enumerate() {
        let thread = threads
            .iter()
            .find(|t| t.comments[0].body == format!("comment {i}"))
            .unwrap_or_else(|| panic!("comment {i} is missing"));
        assert_eq!(
            thread.place,
            ThreadPlace::Line(expected.clone()),
            "comment {i}"
        );
        assert_eq!(thread.resolution, Resolution::Open);
    }
    assert!(threads.iter().any(|t| t.comments[0].body == "Summary"));
    assert!(
        !threads
            .iter()
            .any(|t| t.comments[0].body.contains("unsent"))
    );
    let id = f.id.to_string();
    let drafts: Vec<Value> = f
        .api
        .call(
            Method::GET,
            ["projects", &id, "merge_requests", &iid, "draft_notes"],
        )
        .fetch()
        .await
        .expect("drafts");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0]["id"], draft["id"]);

    let first = &threads
        .iter()
        .find(|t| t.comments[0].body == "comment 0")
        .expect("it")
        .id;
    f.host.reply(n, first, "an answer").await.expect("reply");
    f.host.resolve_thread(n, first).await.expect("resolve");
    let find = |threads: Vec<Thread>| threads.into_iter().find(|t| t.id == *first).expect("it");
    let thread = find(f.host.threads(n).await.expect("threads"));
    assert_eq!(
        (thread.resolution, thread.comments.len()),
        (Resolution::Resolved, 2)
    );
    f.host.reopen_thread(n, first).await.expect("reopen");
    let thread = find(f.host.threads(n).await.expect("threads"));
    assert_eq!(thread.resolution, Resolution::Open);

    // A push that takes the lines away leaves the thread, outdated.
    f.commit("topic", None, &[("update", "src/a b.txt", "all new\n")])
        .await;
    let stale = NewReview {
        verdict: Verdict::Approve,
        comments: vec![],
        ..review
    };
    f.until(n, |d| d.branches.head_sha != stale.head_sha).await;
    assert!(matches!(
        f.host.submit_review(n, &stale).await,
        Err(HostingError::Outdated(_))
    ));
    let start = std::time::Instant::now();
    loop {
        let thread = find(f.host.threads(n).await.expect("threads"));
        if matches!(thread.place, ThreadPlace::File { outdated: true, .. }) {
            break;
        }
        assert!(start.elapsed() < PATIENCE, "{:?}", thread.place);
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    f.drop_project().await;
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn approvals_and_what_this_version_cannot_do() {
    let Some(f) = Fixture::new("approve").await else {
        return;
    };
    let (n, detail) = f.change().await;
    let dev = f.as_dev();
    let review = |verdict| NewReview {
        verdict,
        body: String::new(),
        head_sha: detail.branches.head_sha.clone(),
        comments: vec![],
    };
    dev.submit_review(n, &review(Verdict::Approve))
        .await
        .expect("approved");
    let seen = f.host.change(n).await.expect("detail").reviewers;
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(
        (seen[0].user.login.as_str(), seen[0].verdict),
        ("dev", ReviewState::Approved)
    );
    dev.withdraw_approval(n).await.expect("withdrawn");
    let seen = f.host.change(n).await.expect("detail").reviewers;
    assert!(
        seen.iter().all(|r| r.verdict != ReviewState::Approved),
        "{seen:?}"
    );
    assert!(matches!(
        dev.withdraw_approval(n).await,
        Err(HostingError::Rejected(_))
    ));

    let support = dev.support().await.expect("support");
    let asked = dev.submit_review(n, &review(Verdict::RequestChanges)).await;
    if support.has(Capability::RequestChanges) {
        assert_eq!(asked.expect("sent").problems, []);
        let seen = f.host.change(n).await.expect("detail").reviewers;
        assert_eq!(seen[0].verdict, ReviewState::ChangesRequested);
    } else {
        assert!(
            matches!(asked, Err(HostingError::Unsupported(_))),
            "{asked:?}"
        );
    }
    f.drop_project().await;
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn a_merge_checks_the_head_and_keeps_or_deletes_the_branch() {
    for (method, after) in [
        (MergeMethod::Merge, AfterMerge::Delete),
        (MergeMethod::Squash, AfterMerge::Keep),
    ] {
        let Some(f) = Fixture::new("merge").await else {
            return;
        };
        let (n, detail) = f.change().await;
        // Set to delete and to squash: the spec must win.
        let id = f.id.to_string();
        f.api
            .call(
                Method::PUT,
                ["projects", &id, "merge_requests", &n.to_string()],
            )
            .json(&json!({ "remove_source_branch": true, "squash": true }))
            .send()
            .await
            .expect("set");
        assert_eq!(
            f.host.merge_options().await.expect("options").methods,
            [MergeMethod::Merge, MergeMethod::Squash]
        );
        let good = f.spec(&detail, method, after);
        let stale = MergeSpec {
            head_sha: "0".repeat(40),
            ..good.clone()
        };
        assert!(matches!(
            f.host.merge(n, &stale).await,
            Err(HostingError::Outdated(_))
        ));
        let done = f.host.merge(n, &good).await.expect("merged");
        let MergeOutcome::Merged { sha: Some(sha) } = &done.value else {
            panic!("{done:?}");
        };
        let commit: Value = f
            .api
            .call(
                Method::GET,
                ["projects", &id, "repository", "commits", "main"],
            )
            .fetch()
            .await
            .expect("main");
        assert_eq!(commit["id"], json!(sha), "{method:?}");
        let commits: Vec<Value> = f
            .api
            .call(Method::GET, ["projects", &id, "repository", "commits"])
            .query("ref_name", "main")
            .fetch()
            .await
            .expect("log");
        let titles: Vec<&str> = commits.iter().filter_map(|c| c["title"].as_str()).collect();
        assert!(titles.contains(&"Merged by gf"), "{method:?}: {titles:?}");
        assert_eq!(
            titles.contains(&"edit topic"),
            method == MergeMethod::Merge,
            "{titles:?}"
        );
        assert_eq!(
            f.host.change(n).await.expect("detail").summary.state,
            ChangeState::Merged
        );
        assert_eq!(done.problems, []);
        // The branch goes in the background: give it time either way.
        let start = std::time::Instant::now();
        let wait = if after == AfterMerge::Delete {
            PATIENCE
        } else {
            Duration::from_secs(8)
        };
        while f.has_branch("topic").await && start.elapsed() < wait {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert_eq!(
            f.has_branch("topic").await,
            after == AfterMerge::Keep,
            "{method:?}"
        );
        f.drop_project().await;
    }
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn a_fork_s_change_is_opened_and_read() {
    let Some(f) = Fixture::new("fork").await else {
        return;
    };
    let dev_api = f.server.api(&f.dev);
    let id = f.id.to_string();
    let fork: Value = dev_api
        .call(Method::POST, ["projects", &id, "fork"])
        .json(&json!({}))
        .fetch()
        .await
        .expect("forked");
    let fork_id = fork["id"].to_string();
    let fork_path = fork["path_with_namespace"]
        .as_str()
        .expect("path")
        .to_owned();
    let start = std::time::Instant::now();
    loop {
        let state: Value = dev_api
            .call(Method::GET, ["projects", &fork_id])
            .fetch()
            .await
            .expect("fork");
        if state["import_status"] == "finished" {
            break;
        }
        assert!(start.elapsed() < PATIENCE, "{}", state["import_status"]);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    dev_api
        .call(Method::POST, ["projects", &fork_id, "repository", "commits"])
        .json(&json!({ "branch": "topic", "start_branch": "main", "commit_message": "from a fork",
                       "actions": [{ "action": "update", "file_path": "src/a b.txt", "content": EDITED }] }))
        .send()
        .await
        .expect("commit");
    let new = NewChange {
        head_repo: Some(fork_path.clone()),
        ..f.new_change()
    };
    let n = f.as_dev().create_change(&new).await.expect("created").value;
    let detail = f.host.change(n).await.expect("detail");
    assert_eq!(detail.branches.head_repo, HeadRepo::Fork(Some(fork_path)));
    let parent = f
        .server
        .project(&f.dev, fork["path_with_namespace"].as_str().expect("path"));
    assert_eq!(
        parent.repository().await.expect("fork").parent,
        Some(f.path.clone())
    );
    dev_api
        .call(Method::DELETE, ["projects", &fork_id])
        .send()
        .await
        .expect("fork deleted");
    f.drop_project().await;
}

/// Plays a runner over GitLab's runner API: takes the next job, writes
/// `log` and ends it as `state`.
async fn run_next_job(f: &Fixture, runner: &str, log: &str, state: &str) {
    let http = reqwest::Client::new();
    let base = format!("{}://{}/api/v4", f.server.protocol, f.server.host);
    let start = std::time::Instant::now();
    let job: Value = loop {
        let response = http
            .post(format!("{base}/jobs/request"))
            .header("Content-Type", "application/json")
            .body(json!({ "token": runner, "info": { "features": {} } }).to_string())
            .send()
            .await
            .expect("asked");
        if response.status().as_u16() == 201 {
            break serde_json::from_slice(&response.bytes().await.expect("body")).expect("job");
        }
        assert!(start.elapsed() < PATIENCE, "no job: {}", response.status());
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let url = format!("{base}/jobs/{}", job["id"]);
    let token = job["token"].as_str().expect("job token");
    let traced = http
        .patch(format!("{url}/trace"))
        .header("JOB-TOKEN", token)
        .header("Content-Type", "text/plain")
        .header("Content-Range", format!("0-{}", log.len() - 1))
        .body(log.to_owned())
        .send()
        .await
        .expect("trace");
    assert!(traced.status().is_success(), "{}", traced.status());
    let ended = http
        .put(&url)
        .header("Content-Type", "application/json")
        .body(
            json!({ "token": token, "state": state, "failure_reason": "script_failure" })
                .to_string(),
        )
        .send()
        .await
        .expect("end");
    assert!(ended.status().is_success(), "{}", ended.status());
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn ci_is_read_retried_and_waited_for() {
    let Some(f) = Fixture::new("ci").await else {
        return;
    };
    let runner: Value = f
        .api
        .call(Method::POST, ["user", "runners"])
        .json(&json!({ "runner_type": "project_type", "project_id": f.id, "run_untagged": true }))
        .fetch()
        .await
        .expect("runner");
    let runner = runner["token"].as_str().expect("token").to_owned();
    let ci = "test:\n  script: [\"true\"]\nship:\n  stage: deploy\n  when: manual\n  script: [\"true\"]\n";
    f.commit("main", None, &[("create", ".gitlab-ci.yml", ci)])
        .await;
    // main's own pipeline is taken out of the way first.
    run_next_job(&f, &runner, "main\n", "success").await;
    let (n, detail) = f.change().await;
    let sha = detail.branches.head_sha.clone();
    f.post(
        &["statuses", &sha],
        json!({ "state": "success", "name": "outside", "target_url": "https://ci.example.com/1" }),
    )
    .await;
    let check = |report: &CheckReport, name: &str| {
        report
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("{name}: {report:?}"))
            .clone()
    };
    let report = f.host.checks(&sha).await.expect("checks");
    assert_eq!(report.state, Some(CheckState::Running), "{report:?}");
    assert_eq!(check(&report, "outside").job, None);

    run_next_job(&f, &runner, "line one\nit broke: 한글\n", "failed").await;
    let report = f.host.checks(&sha).await.expect("checks");
    assert_eq!(report.state, Some(CheckState::Failed), "{report:?}");
    let test = check(&report, "test").job.expect("a job");
    let log = f.host.job_log(&test).await.expect("log");
    assert!(log.contains("it broke: 한글"), "{log}");
    f.host.retry_job(&test).await.expect("retried");
    let report = f.host.checks(&sha).await.expect("checks");
    assert_eq!(check(&report, "test").state, CheckState::Running);
    assert_eq!(report.checks.iter().filter(|c| c.name == "test").count(), 1);

    // Only passing checks may merge: then auto-merge waits for them.
    let id = f.id.to_string();
    f.api
        .call(Method::PUT, ["projects", &id])
        .json(&json!({ "only_allow_merge_if_pipeline_succeeds": true }))
        .send()
        .await
        .expect("set");
    let spec = f.spec(&detail, MergeMethod::Merge, AfterMerge::Keep);
    assert!(matches!(
        f.host.merge(n, &spec).await,
        Err(HostingError::Rejected(_))
    ));
    f.host.enable_auto_merge(n, &spec).await.expect("on");
    let on = f.host.change(n).await.expect("detail");
    assert_eq!(
        (on.auto_merge, on.summary.state),
        (AutoMergeState::On, ChangeState::Open)
    );
    f.host.cancel_auto_merge(n).await.expect("off");
    assert_eq!(
        f.host.change(n).await.expect("detail").auto_merge,
        AutoMergeState::Off
    );
    f.host.enable_auto_merge(n, &spec).await.expect("on again");
    run_next_job(&f, &runner, "fine\n", "success").await;

    // The manual job is offered as an action of this service, once GitLab
    // has moved on to its stage.
    let start = std::time::Instant::now();
    let ship = loop {
        let ship = check(&f.host.checks(&sha).await.expect("checks"), "ship");
        if ship.state == CheckState::Manual {
            break ship;
        }
        assert!(start.elapsed() < PATIENCE, "{ship:?}");
        tokio::time::sleep(Duration::from_millis(400)).await;
    };
    let target = ActionTarget::Job(ship.job.expect("a job"));
    let actions = f.host.actions(&target).await.expect("actions");
    assert_eq!(actions.len(), 1);
    f.host
        .run_action(&target, &actions[0].id, &ActionInputs::new())
        .await
        .expect("started");
    assert_eq!(f.host.actions(&target).await.expect("actions"), []);
    f.until(n, |d| d.summary.state == ChangeState::Merged).await;
    f.drop_project().await;
}

#[tokio::test]
#[ignore = "needs a GitLab server (GF_GITLAB_URL)"]
async fn a_change_behind_is_rebased() {
    let Some(f) = Fixture::new("rebase").await else {
        return;
    };
    let (n, detail) = f.change().await;
    let target = ActionTarget::Change(n);
    assert_eq!(
        f.host.actions(&target).await.expect("actions"),
        [],
        "not behind"
    );
    f.commit("main", None, &[("create", "other.txt", "x\n")])
        .await;
    let actions = f.host.actions(&target).await.expect("actions");
    assert_eq!(actions.len(), 1);
    f.host
        .run_action(&target, &actions[0].id, &ActionInputs::new())
        .await
        .expect("asked");
    f.until(n, |d| d.branches.head_sha != detail.branches.head_sha)
        .await;
    f.drop_project().await;
}
