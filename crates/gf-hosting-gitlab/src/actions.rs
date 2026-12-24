//! What only GitLab offers.

use gf_hosting::HostingError;
use gf_hosting::model::*;
use reqwest::Method;
use serde::Deserialize;

use crate::project::Project;

const RUN: &str = "run";

impl Project {
    pub(crate) async fn list_actions(&self, job: &JobId) -> Result<Vec<HostAction>, HostingError> {
        #[derive(Deserialize)]
        struct Job {
            status: String,
        }
        let job: Job = self.call_job(Method::GET, job, &[]).fetch().await?;
        let action = (job.status == "manual").then(|| HostAction {
            id: ActionId::new(RUN),
            label: "run manual job".into(),
            hint: "start the job that waits for someone".into(),
            risk: Risk::Change,
            fields: Vec::new(),
        });
        Ok(action.into_iter().collect())
    }

    pub(crate) async fn run(&self, job: &JobId, action: &ActionId) -> Result<String, HostingError> {
        match action.as_str() {
            RUN => {
                self.call_job(Method::POST, job, &["play"]).send().await?;
                Ok("the job was started".into())
            }
            other => Err(HostingError::Unsupported(format!(
                "GitLab has no action {other}"
            ))),
        }
    }
}
