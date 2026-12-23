//! Merging, now or once everything passes.

use gf_hosting::HostingError;
use gf_hosting::model::*;
use reqwest::Method;
use serde_json::{Value, json};

use crate::project::Project;
use crate::wire::{WireMergeRequest, WireProject};
use crate::{not_allowed, not_outdated};

/// A GitLab project has one merge method; a merge only chooses whether to
/// squash.
pub fn options_of(project: &WireProject) -> MergeOptions {
    let plain = match project.merge_method.as_deref() {
        Some("ff") => MergeMethod::FastForward,
        // `rebase_merge` too: a merge commit, on a head that is up to date.
        _ => MergeMethod::Merge,
    };
    let methods = match project.squash_option.as_deref() {
        Some("always") => vec![MergeMethod::Squash],
        Some("never") => vec![plain],
        Some("default_on") => vec![MergeMethod::Squash, plain],
        _ => vec![plain, MergeMethod::Squash],
    };
    MergeOptions {
        methods,
        deletes_branch: project.remove_source_branch_after_merge.unwrap_or(false),
    }
}

impl Project {
    pub(crate) async fn merge_now(
        &self,
        change: ChangeNumber,
        spec: &MergeSpec,
    ) -> Result<Done<MergeOutcome>, HostingError> {
        let merged = self.accept(change, spec, json!({})).await?;
        Ok(Done::all(if merged.state() == ChangeState::Merged {
            MergeOutcome::Merged {
                // A fast-forward makes no commit: the base is at the head.
                sha: merged
                    .merge_commit_sha
                    .or(merged.squash_commit_sha)
                    .or(merged.sha),
            }
        } else {
            // Put on a merge train.
            MergeOutcome::Queued
        }))
    }

    pub(crate) async fn merge_later(
        &self,
        change: ChangeNumber,
        spec: &MergeSpec,
    ) -> Result<Done<()>, HostingError> {
        // Both names: a server before 17.11 ignores `auto_merge` and would
        // merge at once.
        let later = json!({ "auto_merge": true, "merge_when_pipeline_succeeds": true });
        self.accept(change, spec, later).await?;
        Ok(Done::all(()))
    }

    async fn accept(
        &self,
        change: ChangeNumber,
        spec: &MergeSpec,
        mut body: Value,
    ) -> Result<WireMergeRequest, HostingError> {
        if spec.method == MergeMethod::Rebase {
            return Err(HostingError::Unsupported(
                "GitLab merges with the project's own method; use the rebase action first".into(),
            ));
        }
        let squash = spec.method == MergeMethod::Squash;
        let request = self.merge_request_at(change, &spec.head_sha).await?;
        if request.squash && !squash {
            // The merge endpoint ignores `squash: false` and squashes when
            // the merge request itself is set to.
            self.call_change(Method::PUT, change, &[])
                .json(&json!({ "squash": false }))
                .send()
                .await
                .map_err(not_outdated)?;
        }
        body["sha"] = json!(spec.head_sha);
        body["squash"] = json!(squash);
        body["should_remove_source_branch"] = json!(spec.head_branch == AfterMerge::Delete);
        if let Some(message) = &spec.message {
            match spec.method {
                MergeMethod::Squash => body["squash_commit_message"] = json!(message),
                MergeMethod::Merge => body["merge_commit_message"] = json!(message),
                MergeMethod::Rebase | MergeMethod::FastForward => {}
            }
        }
        let merged = self
            .call_change(Method::PUT, change, &["merge"])
            .json(&body)
            .fetch()
            .await
            .map_err(not_allowed("merge into this branch"));
        match merged {
            // A bare "405 Method Not Allowed": find out what is in the way.
            Err(HostingError::Rejected(why)) => {
                let status = self
                    .merge_request(change)
                    .await
                    .ok()
                    .and_then(|request| request.detailed_merge_status)
                    .filter(|status| status != "mergeable");
                Err(HostingError::Rejected(match status {
                    Some(status) => format!("it cannot be merged now ({status}): {why}"),
                    None => format!("it cannot be merged now: {why}"),
                }))
            }
            other => other,
        }
    }

    pub(crate) async fn cancel_merge(&self, change: ChangeNumber) -> Result<(), HostingError> {
        let cancelled = self
            .call_change(Method::POST, change, &["cancel_auto_merge"])
            .send()
            .await;
        match cancelled {
            // Before 19.5 it has another name.
            Err(HostingError::NotFound) => {
                self.call_change(
                    Method::POST,
                    change,
                    &["cancel_merge_when_pipeline_succeeds"],
                )
                .send()
                .await
            }
            other => other,
        }
        // 409: it is not set to auto-merge.
        .map_err(not_outdated)
    }
}
