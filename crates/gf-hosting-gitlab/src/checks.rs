//! CI: what ran for a commit, logs and retries.

use std::collections::{BTreeSet, HashMap};

use gf_hosting::HostingError;
use gf_hosting::http::Call;
use gf_hosting::model::*;
use reqwest::Method;
use serde::Deserialize;

use crate::project::{FULL_PAGE, Project};
use crate::wire::{WireMergeRequest, WirePipeline};

/// How much of a job log is kept: its end, where failures are.
const LOG_TAIL: usize = 512 * 1024;

/// A commit status: a CI job, or what an outside system reported.
#[derive(Debug, Deserialize)]
struct WireStatus {
    id: u64,
    name: String,
    status: String,
    #[serde(default)]
    allow_failure: bool,
    target_url: Option<String>,
    pipeline_id: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WireJob {
    id: u64,
    name: String,
    status: String,
    #[serde(default)]
    allow_failure: bool,
    web_url: Option<String>,
}

fn state_of(status: &str) -> CheckState {
    match status {
        "success" => CheckState::Passed,
        "failed" => CheckState::Failed,
        "canceled" => CheckState::Cancelled,
        "skipped" => CheckState::Skipped,
        "manual" => CheckState::Manual,
        // created, waiting_for_resource, preparing, waiting_for_callback,
        // pending, running, canceling, scheduled
        _ => CheckState::Running,
    }
}

fn importance_of(allow_failure: bool) -> Importance {
    if allow_failure {
        Importance::Optional
    } else {
        Importance::Required
    }
}

/// Keeps the newest of each name (a retried job has a new ID), in the order
/// the names came.
fn newest<T>(items: Vec<T>, key: impl Fn(&T) -> (String, u64)) -> Vec<T> {
    let mut last: HashMap<String, u64> = HashMap::new();
    for item in &items {
        let (name, id) = key(item);
        let newest = last.entry(name).or_insert(id);
        *newest = id.max(*newest);
    }
    items
        .into_iter()
        .filter(|item| {
            let (name, id) = key(item);
            last.get(&name) == Some(&id)
        })
        .collect()
}

/// Whether a status links to itself as a CI job. Older servers fill the
/// link in; others leave it empty, for which there is
/// [`Project::jobs_among`].
fn links_to_job(status: &WireStatus) -> bool {
    status.target_url.as_deref().is_some_and(|url| {
        [
            format!("/-/jobs/{}", status.id),
            // Before GitLab 12.
            format!("/builds/{}", status.id),
        ]
        .iter()
        .any(|page| url.ends_with(page.as_str()))
    })
}

impl Project {
    pub(crate) async fn read_checks(&self, sha: &str) -> Result<CheckReport, HostingError> {
        let statuses: Vec<WireStatus> = self
            .call(Method::GET, &["repository", "commits", sha, "statuses"])
            .query("per_page", FULL_PAGE)
            .all()
            .await?;
        let statuses = newest(statuses, |s| (s.name.clone(), s.id));
        let jobs = self.jobs_among(&statuses).await?;
        let mut has_jobs = false;
        let mut checks: Vec<Check> = statuses
            .into_iter()
            .map(|status| {
                let listed = jobs.get(&status.id);
                let job = (listed.is_some() || links_to_job(&status))
                    .then(|| JobId::new(status.id.to_string()));
                has_jobs |= job.is_some();
                Check {
                    state: state_of(&status.status),
                    importance: importance_of(status.allow_failure),
                    web_url: status
                        .target_url
                        .or_else(|| listed.and_then(|job| job.web_url.clone())),
                    name: status.name,
                    job,
                }
            })
            .collect();
        if !has_jobs && let Some(pipeline) = self.merged_pipeline(sha).await? {
            checks.extend(self.pipeline_checks(pipeline).await?);
        }
        Ok(CheckReport::new(checks))
    }

    /// The CI jobs among `statuses`, by ID. A status without a link may be
    /// a job or an outside system's report (GitLab 19.5 links neither, against
    /// its documentation): only the pipeline knows its jobs.
    async fn jobs_among(
        &self,
        statuses: &[WireStatus],
    ) -> Result<HashMap<u64, WireJob>, HostingError> {
        let pipelines: BTreeSet<u64> = statuses
            .iter()
            .filter(|status| status.target_url.is_none())
            .filter_map(|status| status.pipeline_id)
            .collect();
        let mut jobs = HashMap::new();
        for pipeline in pipelines {
            let listed = self
                .call(Method::GET, &["pipelines", &pipeline.to_string(), "jobs"])
                .query("per_page", FULL_PAGE)
                .all::<WireJob>()
                .await;
            match listed {
                Ok(listed) => jobs.extend(listed.into_iter().map(|job| (job.id, job))),
                // The account may see states but not jobs.
                Err(HostingError::NotFound | HostingError::Forbidden(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(jobs)
    }

    /// The pipeline of the open merge request at `sha`. A pipeline for
    /// merged results runs on a commit GitLab makes, and one of a fork in
    /// the fork, so neither shows among the statuses of `sha`.
    async fn merged_pipeline(&self, sha: &str) -> Result<Option<WirePipeline>, HostingError> {
        let listed = self
            .call(
                Method::GET,
                &["repository", "commits", sha, "merge_requests"],
            )
            .fetch::<Vec<WireMergeRequest>>()
            .await;
        let requests = match listed {
            Ok(requests) => requests,
            Err(HostingError::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        let at_head = requests
            .iter()
            .find(|r| r.sha.as_deref() == Some(sha) && r.state() == ChangeState::Open);
        match at_head {
            Some(request) => Ok(self
                .merge_request(ChangeNumber(request.iid))
                .await?
                .head_pipeline),
            None => Ok(None),
        }
    }

    async fn pipeline_checks(&self, pipeline: WirePipeline) -> Result<Vec<Check>, HostingError> {
        let id = pipeline.id.to_string();
        let project = pipeline.project_id.map(|project| project.to_string());
        let jobs = self
            .call_in(
                project.as_deref().unwrap_or(&self.path),
                Method::GET,
                &["pipelines", &id, "jobs"],
            )
            .query("per_page", FULL_PAGE)
            .all::<WireJob>()
            .await;
        match jobs {
            Ok(jobs) => Ok(newest(jobs, |job| (job.name.clone(), job.id))
                .into_iter()
                .map(|job| Check {
                    state: state_of(&job.status),
                    importance: importance_of(job.allow_failure),
                    web_url: job.web_url,
                    job: Some(JobId::new(match &project {
                        Some(project) => format!("{project}:{}", job.id),
                        None => job.id.to_string(),
                    })),
                    name: job.name,
                })
                .collect()),
            // A fork whose jobs this account may not see.
            Err(HostingError::NotFound | HostingError::Forbidden(_)) => Ok(vec![Check {
                name: "pipeline".into(),
                state: state_of(&pipeline.status),
                importance: Importance::Required,
                web_url: pipeline.web_url,
                job: None,
            }]),
            Err(error) => Err(error),
        }
    }

    /// A request under `/projects/:id/jobs/:job_id`. A job of another
    /// project (a fork) has that project's ID before a colon.
    pub(crate) fn call_job(&self, method: Method, job: &JobId, rest: &[&str]) -> Call<'_> {
        let (project, id) = job
            .as_str()
            .split_once(':')
            .unwrap_or((&self.path, job.as_str()));
        let path: Vec<&str> = ["jobs", id]
            .into_iter()
            .chain(rest.iter().copied())
            .collect();
        self.call_in(project, method, &path)
    }

    pub(crate) async fn read_log(&self, job: &JobId) -> Result<String, HostingError> {
        self.call_job(Method::GET, job, &["trace"])
            .accept("text/plain")
            .text_tail(LOG_TAIL)
            .await
    }
}
