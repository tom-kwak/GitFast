//! Check runs, commit statuses, Actions jobs and what only GitHub does.

use gf_hosting::HostingError;
use gf_hosting::model::*;
use reqwest::{Method, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::project::{PAGE_SIZE, PER_PAGE, Project};

/// How much of a job's log is kept.
const LOG_TAIL: usize = 1024 * 1024;
/// A guard against a server whose pages never end.
const MAX_PAGES: usize = 50;

const UPDATE_BRANCH: &str = "update-branch";
const CANCEL_RUN: &str = "cancel-run";

/// A list that GitHub wraps in an object with its size.
trait Wrapped: DeserializeOwned {
    type Item;
    fn open(self) -> (usize, Vec<Self::Item>);
}

#[derive(Deserialize)]
struct CheckRuns {
    total_count: usize,
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct Statuses {
    total_count: usize,
    statuses: Vec<Status>,
}

impl Wrapped for CheckRuns {
    type Item = CheckRun;
    fn open(self) -> (usize, Vec<CheckRun>) {
        (self.total_count, self.check_runs)
    }
}

impl Wrapped for Statuses {
    type Item = Status;
    fn open(self) -> (usize, Vec<Status>) {
        (self.total_count, self.statuses)
    }
}

#[derive(Deserialize)]
struct CheckRun {
    name: String,
    status: String,
    conclusion: Option<String>,
    html_url: Option<String>,
    details_url: Option<String>,
    app: Option<App>,
}

#[derive(Deserialize)]
struct App {
    slug: Option<String>,
}

impl CheckRun {
    fn state(&self) -> CheckState {
        match (self.status.as_str(), self.conclusion.as_deref()) {
            ("completed", Some("success" | "neutral")) => CheckState::Passed,
            ("completed", Some("skipped")) => CheckState::Skipped,
            ("completed", Some("cancelled" | "stale")) => CheckState::Cancelled,
            ("completed", Some("action_required")) | ("waiting", _) => CheckState::Manual,
            // `failure`, `timed_out`, and whatever is added later: better a
            // look too many than a failure shown as passed.
            ("completed", _) => CheckState::Failed,
            _ => CheckState::Running,
        }
    }

    /// The Actions job behind it. Other apps' checks have none, and nor do
    /// those a workflow step creates itself, though they carry the Actions
    /// app too: only a job's own check links to `…/runs/<run>/job/<job>`.
    fn job(&self) -> Option<JobId> {
        let app = self.app.as_ref()?.slug.as_deref()?;
        if app != "github-actions" {
            return None;
        }
        let url = Url::parse(self.details_url.as_deref()?).ok()?;
        let segments: Vec<&str> = url.path_segments()?.collect();
        match segments.as_slice() {
            [.., "runs", _, "job", job]
                if !job.is_empty() && job.bytes().all(|b| b.is_ascii_digit()) =>
            {
                Some(JobId::new(*job))
            }
            _ => None,
        }
    }
}

impl From<CheckRun> for Check {
    fn from(run: CheckRun) -> Self {
        Self {
            state: run.state(),
            job: run.job(),
            importance: Importance::Required,
            web_url: run.html_url.or(run.details_url),
            name: run.name,
        }
    }
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
    target_url: Option<String>,
}

impl From<Status> for Check {
    fn from(status: Status) -> Self {
        Self {
            state: match status.state.as_str() {
                "success" => CheckState::Passed,
                "pending" => CheckState::Running,
                _ => CheckState::Failed,
            },
            name: status.context,
            importance: Importance::Required,
            web_url: status.target_url.filter(|url| !url.is_empty()),
            job: None,
        }
    }
}

#[derive(Deserialize)]
struct Job {
    run_id: u64,
    status: String,
}

impl Project {
    pub(crate) async fn read_checks(&self, sha: &str) -> Result<CheckReport, HostingError> {
        let runs = self
            .wrapped::<CheckRuns>(&["commits", sha, "check-runs"])
            .await?;
        let statuses = self
            .wrapped::<Statuses>(&["commits", sha, "status"])
            .await?;
        let checks = runs
            .into_iter()
            .map(Check::from)
            .chain(statuses.into_iter().map(Check::from))
            .collect();
        Ok(CheckReport::new(checks))
    }

    async fn wrapped<T: Wrapped>(&self, segments: &[&str]) -> Result<Vec<T::Item>, HostingError> {
        let mut items = Vec::new();
        for number in 1..=MAX_PAGES {
            let (total, page) = self
                .call(Method::GET, segments)
                .query("per_page", PER_PAGE)
                .query("page", number.to_string())
                .fetch::<T>()
                .await?
                .open();
            let last = page.is_empty() || number * PAGE_SIZE >= total;
            items.extend(page);
            if last {
                return Ok(items);
            }
        }
        Err(HostingError::Unexpected(
            "the list has too many pages".into(),
        ))
    }

    pub(crate) async fn read_log(&self, job: &JobId) -> Result<String, HostingError> {
        self.call(Method::GET, &["actions", "jobs", job.as_str(), "logs"])
            .text_tail(LOG_TAIL)
            .await
    }

    async fn job(&self, job: &JobId) -> Result<Job, HostingError> {
        self.call(Method::GET, &["actions", "jobs", job.as_str()])
            .fetch()
            .await
    }

    pub(crate) async fn list_actions(
        &self,
        target: &ActionTarget,
    ) -> Result<Vec<HostAction>, HostingError> {
        let action = |id: &str, label: &str, hint: &str| HostAction {
            id: ActionId::new(id),
            label: label.into(),
            hint: hint.into(),
            risk: Risk::Change,
            fields: Vec::new(),
        };
        Ok(match target {
            ActionTarget::Change(change) => {
                let pull = self.pull(*change).await?;
                if pull.mergeability() == Mergeability::Blocked(Blocker::Behind) {
                    vec![action(
                        UPDATE_BRANCH,
                        "update branch",
                        "merge the base into it on the server",
                    )]
                } else {
                    Vec::new()
                }
            }
            ActionTarget::Job(job) => {
                if self.job(job).await?.status == "completed" {
                    Vec::new()
                } else {
                    vec![action(
                        CANCEL_RUN,
                        "cancel workflow run",
                        "stop every job of its run",
                    )]
                }
            }
        })
    }

    pub(crate) async fn perform(
        &self,
        target: &ActionTarget,
        action: &ActionId,
    ) -> Result<String, HostingError> {
        match (target, action.as_str()) {
            (ActionTarget::Change(change), UPDATE_BRANCH) => {
                let head = self.pull(*change).await?.head.sha;
                self.call(
                    Method::PUT,
                    &["pulls", &change.to_string(), "update-branch"],
                )
                .json(&json!({ "expected_head_sha": head }))
                .send()
                .await?;
                Ok("the server is merging the base into the branch".into())
            }
            (ActionTarget::Job(job), CANCEL_RUN) => {
                let run = self.job(job).await?.run_id.to_string();
                self.call(Method::POST, &["actions", "runs", &run, "cancel"])
                    .send()
                    .await?;
                Ok("the workflow run is being cancelled".into())
            }
            _ => Err(HostingError::Unsupported(format!(
                "no such action: {}",
                action.as_str()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(app: &str, details_url: &str) -> CheckRun {
        CheckRun {
            name: "test".into(),
            status: "completed".into(),
            conclusion: Some("success".into()),
            html_url: None,
            details_url: Some(details_url.into()),
            app: Some(App {
                slug: Some(app.into()),
            }),
        }
    }

    #[test]
    fn only_an_actions_job_can_be_read_or_run_again() {
        let job = "https://github.com/o/r/actions/runs/29679449/job/399444496";
        assert_eq!(
            run("github-actions", job).job(),
            Some(JobId::new("399444496"))
        );
        assert_eq!(run("octoapp", job).job(), None);
        // A report that a step published with the workflow's token.
        let report = "https://github.com/o/r/runs/4";
        assert_eq!(run("github-actions", report).job(), None);
    }

    #[test]
    fn a_check_waits_runs_or_ends() {
        let state = |status: &str, conclusion: Option<&str>| {
            CheckRun {
                status: status.into(),
                conclusion: conclusion.map(str::to_owned),
                ..run("a", "b")
            }
            .state()
        };
        assert_eq!(state("queued", None), CheckState::Running);
        assert_eq!(state("waiting", None), CheckState::Manual);
        assert_eq!(state("completed", Some("neutral")), CheckState::Passed);
        assert_eq!(state("completed", Some("timed_out")), CheckState::Failed);
        assert_eq!(
            state("completed", Some("startup_failure")),
            CheckState::Failed
        );
    }
}
