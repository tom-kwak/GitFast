//! One GitLab project behind the [`Hosting`] contract. The work is in the
//! modules named after its parts.

use gf_hosting::http::{Api, Call};
use gf_hosting::model::*;
use gf_hosting::{Hosting, HostingError, Reply};
use reqwest::Method;
use serde::Deserialize;

use crate::reply;
use crate::web::WebPages;
use crate::wire::{WireLabel, WireMergeRequest, WireMilestone, WireProject, WireUser};

/// The largest page GitLab gives.
pub const FULL_PAGE: &str = "100";

#[derive(Debug)]
pub struct Project {
    pub(crate) api: Api,
    web: WebPages,
    /// `group/subgroup/name`.
    pub(crate) path: String,
}

impl Project {
    pub fn new(api: Api, server: &str, path: &str) -> Result<Self, HostingError> {
        let valid = path.contains('/')
            && path
                .split('/')
                .all(|part| !matches!(part, "" | "." | ".." | "-"));
        if !valid {
            return Err(HostingError::Unexpected(format!(
                "not a GitLab project: {path}"
            )));
        }
        Ok(Self {
            api,
            web: WebPages::new(server, path)?,
            path: path.to_owned(),
        })
    }

    /// A request under `/projects/:id`.
    pub(crate) fn call(&self, method: Method, rest: &[&str]) -> Call<'_> {
        self.call_in(&self.path, method, rest)
    }

    /// The same for another project, by path or ID.
    pub(crate) fn call_in(&self, project: &str, method: Method, rest: &[&str]) -> Call<'_> {
        self.api.call(
            method,
            ["projects", project]
                .into_iter()
                .chain(rest.iter().copied()),
        )
    }

    /// A request under `/projects/:id/merge_requests/:iid`.
    pub(crate) fn call_change(
        &self,
        method: Method,
        change: ChangeNumber,
        rest: &[&str],
    ) -> Call<'_> {
        let iid = change.to_string();
        let path: Vec<&str> = ["merge_requests", &iid]
            .into_iter()
            .chain(rest.iter().copied())
            .collect();
        self.call(method, &path)
    }

    pub(crate) async fn merge_request(
        &self,
        change: ChangeNumber,
    ) -> Result<WireMergeRequest, HostingError> {
        self.call_change(Method::GET, change, &[])
            .fetch()
            .await
            .map_err(crate::not_outdated)
    }

    /// The merge request, if its head still is `head_sha`.
    pub(crate) async fn merge_request_at(
        &self,
        change: ChangeNumber,
        head_sha: &str,
    ) -> Result<WireMergeRequest, HostingError> {
        let request = self.merge_request(change).await?;
        if request.sha.as_deref() != Some(head_sha) {
            return Err(HostingError::Outdated(
                "the source branch has new commits".into(),
            ));
        }
        Ok(request)
    }

    pub(crate) async fn project(&self) -> Result<WireProject, HostingError> {
        self.call(Method::GET, &[]).fetch().await
    }

    async fn read_people(&self) -> Result<Vec<User>, HostingError> {
        let members: Vec<WireUser> = self
            .call(Method::GET, &["members", "all"])
            .query("per_page", FULL_PAGE)
            .all()
            .await?;
        let mut seen = std::collections::HashSet::new();
        Ok(members
            .into_iter()
            .filter(|user| user.state.as_deref().is_none_or(|state| state == "active"))
            .filter(|user| seen.insert(user.id))
            .map(User::from)
            .collect())
    }

    /// Only asking for changes depends on the server: before 19.7 it can
    /// only be done by publishing every pending draft of the user, those
    /// begun on the website included.
    pub(crate) async fn read_support(&self) -> Result<Support, HostingError> {
        #[derive(Deserialize)]
        struct Metadata {
            version: String,
        }
        let metadata = self
            .api
            .call(Method::GET, ["version"])
            .fetch::<Metadata>()
            .await;
        let version = match metadata {
            Ok(metadata) => version_of(&metadata.version),
            // Not told: assume the oldest.
            Err(
                HostingError::Forbidden(_) | HostingError::NotFound | HostingError::Unexpected(_),
            ) => None,
            Err(error) => return Err(error),
        };
        Ok(if version >= Some(SELECTIVE_PUBLISH) {
            Support::full()
        } else {
            Support::full().without(
                Capability::RequestChanges,
                "gf needs GitLab 19.7 to ask for changes",
            )
        })
    }
}

/// The release whose `bulk_publish` takes `ids`.
const SELECTIVE_PUBLISH: (u32, u32) = (19, 7);

/// The feature release a version is sure to have: `18.1.1-ee` → 18.1. A
/// `-pre` build of `x.y.0` may lack part of x.y, so it counts as the one
/// before.
fn version_of(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split(['.', '-']);
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    if text.contains("-pre") {
        return Some(match minor.checked_sub(1) {
            Some(minor) => (major, minor),
            None => (major.checked_sub(1)?, u32::MAX),
        });
    }
    Some((major, minor))
}

impl Hosting for Project {
    fn terms(&self) -> Terms {
        Terms {
            change: "merge request",
            short: "MR",
            sigil: '!',
        }
    }

    fn support(&self) -> Reply<'_, Support> {
        reply(self.read_support())
    }

    fn web_url(&self, target: &WebTarget) -> String {
        self.web.url(target)
    }

    fn head_ref(&self, change: ChangeNumber) -> String {
        format!("refs/merge-requests/{change}/head")
    }

    fn repository(&self) -> Reply<'_, Repository> {
        reply(async move { Ok(self.project().await?.into()) })
    }

    fn labels(&self) -> Reply<'_, Vec<Label>> {
        reply(async move {
            let labels: Vec<WireLabel> = self
                .call(Method::GET, &["labels"])
                .query("per_page", FULL_PAGE)
                .all()
                .await?;
            Ok(labels.into_iter().map(Label::from).collect())
        })
    }

    fn milestones(&self) -> Reply<'_, Vec<Milestone>> {
        reply(async move {
            let milestones: Vec<WireMilestone> = self
                .call(Method::GET, &["milestones"])
                .query("state", "active")
                .query("per_page", FULL_PAGE)
                .all()
                .await?;
            Ok(milestones.into_iter().map(Milestone::from).collect())
        })
    }

    fn people(&self) -> Reply<'_, Vec<User>> {
        reply(self.read_people())
    }

    fn changes<'a>(
        &'a self,
        filter: &'a ChangeFilter,
        page: Option<&'a PageToken>,
    ) -> Reply<'a, Page<ChangeSummary>> {
        reply(self.list_changes(filter, page))
    }

    fn change(&self, change: ChangeNumber) -> Reply<'_, ChangeDetail> {
        reply(self.read_change(change))
    }

    fn create_change<'a>(&'a self, new: &'a NewChange) -> Reply<'a, Done<ChangeNumber>> {
        reply(self.create(new))
    }

    fn edit_change<'a>(
        &'a self,
        change: ChangeNumber,
        edit: &'a ChangeEdit,
    ) -> Reply<'a, Done<()>> {
        reply(self.edit(change, edit))
    }

    fn set_draft(&self, change: ChangeNumber, state: DraftState) -> Reply<'_, ()> {
        reply(self.mark_draft(change, state))
    }

    fn merge_options(&self) -> Reply<'_, MergeOptions> {
        reply(async move { Ok(crate::merging::options_of(&self.project().await?)) })
    }

    fn merge<'a>(
        &'a self,
        change: ChangeNumber,
        spec: &'a MergeSpec,
    ) -> Reply<'a, Done<MergeOutcome>> {
        reply(self.merge_now(change, spec))
    }

    fn enable_auto_merge<'a>(
        &'a self,
        change: ChangeNumber,
        spec: &'a MergeSpec,
    ) -> Reply<'a, Done<()>> {
        reply(self.merge_later(change, spec))
    }

    fn cancel_auto_merge(&self, change: ChangeNumber) -> Reply<'_, ()> {
        reply(self.cancel_merge(change))
    }

    fn threads(&self, change: ChangeNumber) -> Reply<'_, Vec<Thread>> {
        reply(self.read_threads(change))
    }

    fn comment<'a>(&'a self, change: ChangeNumber, body: &'a str) -> Reply<'a, ()> {
        reply(self.post_comment(change, body))
    }

    fn reply<'a>(
        &'a self,
        change: ChangeNumber,
        thread: &'a ThreadId,
        body: &'a str,
    ) -> Reply<'a, ()> {
        reply(self.post_reply(change, thread, body))
    }

    fn submit_review<'a>(
        &'a self,
        change: ChangeNumber,
        review: &'a NewReview,
    ) -> Reply<'a, Done<()>> {
        reply(self.send_review(change, review))
    }

    fn withdraw_approval(&self, change: ChangeNumber) -> Reply<'_, ()> {
        reply(self.unapprove(change))
    }

    fn resolve_thread<'a>(&'a self, change: ChangeNumber, thread: &'a ThreadId) -> Reply<'a, ()> {
        reply(self.set_resolved(change, thread, true))
    }

    fn reopen_thread<'a>(&'a self, change: ChangeNumber, thread: &'a ThreadId) -> Reply<'a, ()> {
        reply(self.set_resolved(change, thread, false))
    }

    fn checks<'a>(&'a self, sha: &'a str) -> Reply<'a, CheckReport> {
        reply(self.read_checks(sha))
    }

    fn job_log<'a>(&'a self, job: &'a JobId) -> Reply<'a, String> {
        reply(self.read_log(job))
    }

    fn retry_job<'a>(&'a self, job: &'a JobId) -> Reply<'a, ()> {
        reply(async move { self.call_job(Method::POST, job, &["retry"]).send().await })
    }

    fn actions<'a>(&'a self, target: &'a ActionTarget) -> Reply<'a, Vec<HostAction>> {
        reply(self.list_actions(target))
    }

    fn run_action<'a>(
        &'a self,
        target: &'a ActionTarget,
        action: &'a ActionId,
        _inputs: &'a ActionInputs,
    ) -> Reply<'a, String> {
        reply(self.run(target, action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_counts_as_the_release_it_surely_has() {
        for (text, version) in [
            ("18.1.1-ee", Some((18, 1))),
            ("19.7.0", Some((19, 7))),
            ("19.7.0-pre", Some((19, 6))),
            ("20.0.0-pre", Some((19, u32::MAX))),
            ("unknown", None),
        ] {
            assert_eq!(version_of(text), version, "{text}");
        }
    }
}
