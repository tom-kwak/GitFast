//! A GitHub repository behind [`Hosting`]: which module answers what.

use gf_hosting::http::{Api, Call, Connection};
use gf_hosting::model::*;
use gf_hosting::{Hosting, HostingError, Reply};
use reqwest::{Method, Url};

use crate::wire;
use crate::{graphql, web};

/// The most items GitHub puts on one page.
pub(crate) const PAGE_SIZE: usize = 100;
pub(crate) const PER_PAGE: &str = "100";

#[derive(Debug)]
pub(crate) struct Project {
    pub(crate) rest: Api,
    pub(crate) graphql: Api,
    web: Url,
    pub(crate) owner: String,
    pub(crate) name: String,
}

impl Project {
    pub(crate) fn new(connection: &Connection, path: &str) -> Result<Self, HostingError> {
        let (owner, name) = path
            .split_once('/')
            .filter(|(owner, name)| {
                [owner, name]
                    .iter()
                    .all(|part| !part.is_empty() && !matches!(**part, "." | ".."))
                    && !name.contains('/')
            })
            .ok_or_else(|| {
                HostingError::Unexpected(format!("not a GitHub repository (owner/name): {path}"))
            })?;
        let web = format!("{}://{}", connection.protocol, connection.host);
        Ok(Self {
            rest: crate::rest_api(connection)?,
            graphql: crate::graphql_api(connection)?,
            web: Url::parse(&web)
                .map_err(|_| HostingError::Unexpected(format!("not a server address: {web}")))?,
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// `owner/name`.
    pub(crate) fn path(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// A call below `/repos/{owner}/{name}`.
    pub(crate) fn call(&self, method: Method, segments: &[&str]) -> Call<'_> {
        let repo = ["repos", self.owner.as_str(), self.name.as_str()];
        self.rest
            .call(method, repo.into_iter().chain(segments.iter().copied()))
    }

    pub(crate) async fn settings(&self) -> Result<wire::Repo, HostingError> {
        self.call(Method::GET, &[]).fetch().await
    }

    pub(crate) async fn pull(&self, change: ChangeNumber) -> Result<wire::Pull, HostingError> {
        self.call(Method::GET, &["pulls", &change.to_string()])
            .fetch()
            .await
    }

    /// What the repository's settings and the account's role rule out.
    async fn find_support(&self) -> Result<Support, HostingError> {
        let repo = self.settings().await?;
        if repo.archived {
            return Ok(Capability::ALL
                .into_iter()
                .filter(|c| *c != Capability::JobLogs)
                .fold(Support::full(), |support, capability| {
                    support.without(capability, "the repository is archived")
                }));
        }
        let can_push = repo.permissions.is_none_or(|p| p.push);
        if !can_push {
            let why = "needs write access to the repository";
            return Ok([
                Capability::AutoMerge,
                Capability::WithdrawApproval,
                Capability::RetryJobs,
            ]
            .into_iter()
            .fold(Support::full(), |support, capability| {
                support.without(capability, why)
            }));
        }
        Ok(if repo.allow_auto_merge == Some(false) {
            Support::full().without(
                Capability::AutoMerge,
                "auto-merge is turned off in the repository's settings",
            )
        } else {
            Support::full()
        })
    }
}

impl Hosting for Project {
    fn terms(&self) -> Terms {
        Terms {
            change: "pull request",
            short: "PR",
            sigil: '#',
        }
    }

    fn support(&self) -> Reply<'_, Support> {
        Box::pin(self.find_support())
    }

    fn web_url(&self, target: &WebTarget) -> String {
        web::url(&self.web, &self.owner, &self.name, target)
    }

    fn head_ref(&self, change: ChangeNumber) -> String {
        format!("refs/pull/{change}/head")
    }

    fn repository(&self) -> Reply<'_, Repository> {
        Box::pin(async { Ok(self.settings().await?.into()) })
    }

    fn labels(&self) -> Reply<'_, Vec<Label>> {
        Box::pin(async {
            let labels: Vec<wire::Label> = self
                .call(Method::GET, &["labels"])
                .query("per_page", PER_PAGE)
                .all()
                .await?;
            Ok(labels.into_iter().map(Into::into).collect())
        })
    }

    fn milestones(&self) -> Reply<'_, Vec<Milestone>> {
        Box::pin(async {
            let milestones: Vec<wire::Milestone> = self
                .call(Method::GET, &["milestones"])
                .query("state", "open")
                .query("per_page", PER_PAGE)
                .all()
                .await?;
            Ok(milestones.into_iter().map(Into::into).collect())
        })
    }

    fn people(&self) -> Reply<'_, Vec<User>> {
        Box::pin(async {
            let users: Vec<wire::User> = self
                .call(Method::GET, &["assignees"])
                .query("per_page", PER_PAGE)
                .all()
                .await?;
            Ok(users.into_iter().map(Into::into).collect())
        })
    }

    fn changes<'a>(
        &'a self,
        filter: &'a ChangeFilter,
        page: Option<&'a PageToken>,
    ) -> Reply<'a, Page<ChangeSummary>> {
        Box::pin(self.list_changes(filter, page))
    }

    fn change(&self, change: ChangeNumber) -> Reply<'_, ChangeDetail> {
        Box::pin(self.change_detail(change))
    }

    fn create_change<'a>(&'a self, new: &'a NewChange) -> Reply<'a, Done<ChangeNumber>> {
        Box::pin(self.open_change(new))
    }

    fn edit_change<'a>(
        &'a self,
        change: ChangeNumber,
        edit: &'a ChangeEdit,
    ) -> Reply<'a, Done<()>> {
        Box::pin(self.apply_edit(change, edit))
    }

    fn set_draft(&self, change: ChangeNumber, state: DraftState) -> Reply<'_, ()> {
        Box::pin(async move {
            let id = self.pull(change).await?.node_id;
            let mutation = match state {
                DraftState::Draft => graphql::TO_DRAFT,
                DraftState::Ready => graphql::TO_READY,
            };
            self.mutate(mutation, serde_json::json!({ "id": id })).await
        })
    }

    fn merge_options(&self) -> Reply<'_, MergeOptions> {
        Box::pin(async { Ok(self.settings().await?.merge_options()) })
    }

    fn merge<'a>(
        &'a self,
        change: ChangeNumber,
        spec: &'a MergeSpec,
    ) -> Reply<'a, Done<MergeOutcome>> {
        Box::pin(self.merge_change(change, spec))
    }

    fn enable_auto_merge<'a>(
        &'a self,
        change: ChangeNumber,
        spec: &'a MergeSpec,
    ) -> Reply<'a, Done<()>> {
        Box::pin(self.start_auto_merge(change, spec))
    }

    fn cancel_auto_merge(&self, change: ChangeNumber) -> Reply<'_, ()> {
        Box::pin(async move {
            let id = self.pull(change).await?.node_id;
            self.mutate(graphql::AUTO_MERGE_OFF, serde_json::json!({ "id": id }))
                .await
        })
    }

    fn threads(&self, change: ChangeNumber) -> Reply<'_, Vec<Thread>> {
        Box::pin(self.read_threads(change))
    }

    fn comment<'a>(&'a self, change: ChangeNumber, body: &'a str) -> Reply<'a, ()> {
        Box::pin(self.add_comment(change, body))
    }

    fn reply<'a>(
        &'a self,
        change: ChangeNumber,
        thread: &'a ThreadId,
        body: &'a str,
    ) -> Reply<'a, ()> {
        Box::pin(self.reply_to(change, thread, body))
    }

    fn submit_review<'a>(
        &'a self,
        change: ChangeNumber,
        review: &'a NewReview,
    ) -> Reply<'a, Done<()>> {
        Box::pin(self.send_review(change, review))
    }

    fn withdraw_approval(&self, change: ChangeNumber) -> Reply<'_, ()> {
        Box::pin(self.dismiss_own_approval(change))
    }

    fn resolve_thread<'a>(&'a self, _change: ChangeNumber, thread: &'a ThreadId) -> Reply<'a, ()> {
        Box::pin(self.mark_thread(thread, graphql::RESOLVE))
    }

    fn reopen_thread<'a>(&'a self, _change: ChangeNumber, thread: &'a ThreadId) -> Reply<'a, ()> {
        Box::pin(self.mark_thread(thread, graphql::REOPEN))
    }

    fn checks<'a>(&'a self, sha: &'a str) -> Reply<'a, CheckReport> {
        Box::pin(self.read_checks(sha))
    }

    fn job_log<'a>(&'a self, job: &'a JobId) -> Reply<'a, String> {
        Box::pin(self.read_log(job))
    }

    fn retry_job<'a>(&'a self, job: &'a JobId) -> Reply<'a, ()> {
        Box::pin(async move {
            self.call(Method::POST, &["actions", "jobs", job.as_str(), "rerun"])
                .send()
                .await
        })
    }

    fn actions<'a>(&'a self, target: &'a ActionTarget) -> Reply<'a, Vec<HostAction>> {
        Box::pin(self.list_actions(target))
    }

    fn run_action<'a>(
        &'a self,
        target: &'a ActionTarget,
        action: &'a ActionId,
        _inputs: &'a ActionInputs,
    ) -> Reply<'a, String> {
        Box::pin(self.perform(target, action))
    }
}
