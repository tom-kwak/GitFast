//! What only GitLab offers.

use gf_hosting::HostingError;
use gf_hosting::model::*;
use reqwest::Method;
use serde::Deserialize;

use crate::not_outdated;
use crate::project::Project;
use crate::wire::WireMergeRequest;

const REBASE: &str = "rebase";
const RUN: &str = "run";

impl Project {
    pub(crate) async fn list_actions(
        &self,
        target: &ActionTarget,
    ) -> Result<Vec<HostAction>, HostingError> {
        #[derive(Deserialize)]
        struct Job {
            status: String,
        }
        let action = match target {
            ActionTarget::Change(change) => {
                let request: WireMergeRequest = self
                    .call_change(Method::GET, *change, &[])
                    .query("include_diverged_commits_count", "true")
                    .fetch()
                    .await?;
                let behind = request.diverged_commits_count.is_none_or(|count| count > 0);
                (request.state() == ChangeState::Open && behind).then(|| HostAction {
                    id: ActionId::new(REBASE),
                    label: "rebase on the server".into(),
                    hint: format!(
                        "replay {} on {}; its commits get new IDs",
                        request.source_branch, request.target_branch
                    ),
                    risk: Risk::Change,
                    fields: Vec::new(),
                })
            }
            ActionTarget::Job(job) => {
                let job: Job = self.call_job(Method::GET, job, &[]).fetch().await?;
                (job.status == "manual").then(|| HostAction {
                    id: ActionId::new(RUN),
                    label: "run manual job".into(),
                    hint: "start the job that waits for someone".into(),
                    risk: Risk::Change,
                    fields: Vec::new(),
                })
            }
        };
        Ok(action.into_iter().collect())
    }

    pub(crate) async fn run(
        &self,
        target: &ActionTarget,
        action: &ActionId,
    ) -> Result<String, HostingError> {
        match (target, action.as_str()) {
            (ActionTarget::Change(change), REBASE) => {
                self.call_change(Method::PUT, *change, &["rebase"])
                    .send()
                    .await
                    .map_err(not_outdated)?;
                Ok("GitLab is rebasing it; fetch to get the new commits".into())
            }
            (ActionTarget::Job(job), RUN) => {
                self.call_job(Method::POST, job, &["play"]).send().await?;
                Ok("the job was started".into())
            }
            (_, other) => Err(HostingError::Unsupported(format!(
                "GitLab has no action {other}"
            ))),
        }
    }
}
