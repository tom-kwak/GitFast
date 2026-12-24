//! Merge requests: lists, details, creating and editing.

use std::collections::BTreeSet;

use gf_hosting::HostingError;
use gf_hosting::model::*;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::not_outdated;
use crate::project::Project;
use crate::wire::{WireLabel, WireMergeRequest, WireUser, with_draft, without_draft};

#[derive(Debug, Deserialize)]
struct WireReviewer {
    user: WireUser,
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireApprovals {
    #[serde(default)]
    approved_by: Vec<WireApproval>,
}

#[derive(Debug, Deserialize)]
struct WireApproval {
    user: WireUser,
}

impl Project {
    pub(crate) async fn list_changes(
        &self,
        filter: &ChangeFilter,
        page: Option<&PageToken>,
    ) -> Result<Page<ChangeSummary>, HostingError> {
        let call = match page {
            Some(page) => self.api.follow(page),
            None => {
                let state = match filter.state {
                    None => "all",
                    Some(ChangeState::Open) => "opened",
                    Some(ChangeState::Merged) => "merged",
                    Some(ChangeState::Closed) => "closed",
                };
                let scope = match filter.scope {
                    ChangeScope::All => "all",
                    ChangeScope::Mine => "created_by_me",
                    ChangeScope::ReviewRequested => "reviews_for_me",
                };
                let mut call = self
                    .call(Method::GET, &["merge_requests"])
                    .query("state", state)
                    .query("scope", scope)
                    .query("order_by", "updated_at")
                    .query("sort", "desc")
                    .query("with_labels_details", "true")
                    .query("per_page", "50");
                if let Some(branch) = &filter.head_branch {
                    call = call.query("source_branch", branch);
                }
                if let Some(text) = &filter.search {
                    call = call.query("search", text);
                }
                call
            }
        };
        let page = call.page::<WireMergeRequest>().await?;
        Ok(Page {
            items: page
                .items
                .iter()
                // A fork may have a branch of the same name.
                .filter(|request| filter.head_branch.is_none() || request.fork().is_none())
                .map(WireMergeRequest::summary)
                .collect(),
            next: page.next,
        })
    }

    pub(crate) async fn read_change(
        &self,
        change: ChangeNumber,
    ) -> Result<ChangeDetail, HostingError> {
        let request = self.merge_request(change).await?;
        let reviewers = self.read_reviewers(change, &request).await?;
        let mut branches = request.branches();
        if let Some(Some(fork)) = request.fork() {
            branches.head_repo = HeadRepo::Fork(self.path_of(fork).await?);
        }
        let mut summary = request.summary();
        summary.branches = Some(branches.clone());
        Ok(ChangeDetail {
            summary,
            branches,
            mergeability: request.mergeability(),
            auto_merge: request.auto_merge(),
            body: request.description.unwrap_or_default(),
            base_sha: request.diff_refs.and_then(|refs| refs.base_sha),
            assignees: request.assignees.into_iter().map(User::from).collect(),
            reviewers,
            milestone: request.milestone.map(Milestone::from),
        })
    }

    /// The path of the project with this ID; `None` when the account
    /// cannot see it.
    async fn path_of(&self, project: u64) -> Result<Option<String>, HostingError> {
        #[derive(Deserialize)]
        struct Path {
            path_with_namespace: String,
        }
        let found = self
            .call_in(&project.to_string(), Method::GET, &[])
            .fetch::<Path>()
            .await;
        match found {
            Ok(project) => Ok(Some(project.path_with_namespace)),
            Err(HostingError::NotFound | HostingError::Forbidden(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Those asked to review, then those who approved without being asked.
    async fn read_reviewers(
        &self,
        change: ChangeNumber,
        request: &WireMergeRequest,
    ) -> Result<Vec<Reviewer>, HostingError> {
        let asked: Vec<WireReviewer> = if request.reviewers.is_empty() {
            Vec::new()
        } else {
            let listed = self
                .call_change(Method::GET, change, &["reviewers"])
                .fetch()
                .await;
            match listed {
                Ok(reviewers) => reviewers,
                // An older server: who, but not what they said.
                Err(HostingError::NotFound) => request
                    .reviewers
                    .iter()
                    .cloned()
                    .map(|user| WireReviewer { user, state: None })
                    .collect(),
                Err(error) => return Err(error),
            }
        };
        let approvals: Result<WireApprovals, _> = self
            .call_change(Method::GET, change, &["approvals"])
            .fetch()
            .await;
        let approvers = match approvals {
            Ok(approvals) => approvals.approved_by,
            Err(HostingError::NotFound | HostingError::Forbidden(_)) => Vec::new(),
            Err(error) => return Err(error),
        };
        let approved: BTreeSet<u64> = approvers.iter().map(|a| a.user.id).collect();
        let asked_ids: BTreeSet<u64> = asked.iter().map(|r| r.user.id).collect();
        let unasked = approvers
            .into_iter()
            .filter(|approval| !asked_ids.contains(&approval.user.id))
            .map(|approval| Reviewer {
                user: approval.user.into(),
                verdict: ReviewState::Approved,
                asked: false,
            });
        Ok(asked
            .into_iter()
            .map(|reviewer| Reviewer {
                verdict: match reviewer.state.as_deref() {
                    Some("requested_changes") => ReviewState::ChangesRequested,
                    _ if approved.contains(&reviewer.user.id) => ReviewState::Approved,
                    Some("approved") => ReviewState::Approved,
                    Some("reviewed") => ReviewState::Commented,
                    _ => ReviewState::Waiting,
                },
                user: reviewer.user.into(),
                asked: true,
            })
            .chain(unasked)
            .collect())
    }

    pub(crate) async fn create(&self, new: &NewChange) -> Result<Done<ChangeNumber>, HostingError> {
        let title = if new.draft {
            with_draft(&new.title)
        } else {
            new.title.clone()
        };
        let mut body = Map::from_iter([
            ("title".to_owned(), json!(title)),
            ("description".to_owned(), json!(new.body)),
            ("source_branch".to_owned(), json!(new.head)),
            ("target_branch".to_owned(), json!(new.base)),
        ]);
        let wanted = People {
            labels: (!new.labels.is_empty()).then_some(new.labels.as_slice()),
            assignees: (!new.assignees.is_empty()).then_some(new.assignees.as_slice()),
            reviewers: (!new.reviewers.is_empty()).then_some(new.reviewers.as_slice()),
        };
        wanted.write(&mut body)?;
        if let Some(milestone) = &new.milestone {
            body.insert("milestone_id".into(), number(milestone.as_str())?);
        }
        // A merge request from a fork is posted to the fork.
        let source = match new.head_repo.as_deref() {
            Some(fork) if fork != self.path => {
                body.insert("target_project_id".into(), json!(self.project().await?.id));
                fork
            }
            _ => &self.path,
        };
        let created: WireMergeRequest = self
            .call_in(source, Method::POST, &["merge_requests"])
            .json(&body)
            .fetch()
            .await
            .map_err(not_outdated)?;
        Ok(Done {
            value: ChangeNumber(created.iid),
            problems: wanted.missing(&created),
        })
    }

    pub(crate) async fn edit(
        &self,
        change: ChangeNumber,
        edit: &ChangeEdit,
    ) -> Result<Done<()>, HostingError> {
        let mut body = Map::new();
        if let Some(title) = &edit.title {
            // The draft mark is part of the title: a new title must not
            // take the merge request out of draft.
            let draft = self.merge_request(change).await?.is_draft();
            let title = if draft {
                with_draft(title)
            } else {
                title.clone()
            };
            body.insert("title".into(), json!(title));
        }
        if let Some(text) = &edit.body {
            body.insert("description".into(), json!(text));
        }
        if let Some(base) = &edit.base {
            body.insert("target_branch".into(), json!(base));
        }
        match edit.state {
            None => {}
            Some(ChangeState::Open) => {
                body.insert("state_event".into(), json!("reopen"));
            }
            Some(ChangeState::Closed) => {
                body.insert("state_event".into(), json!("close"));
            }
            Some(ChangeState::Merged) => {
                return Err(HostingError::Rejected(
                    "a merge request is merged, not set to merged".into(),
                ));
            }
        }
        let wanted = People {
            labels: edit.labels.as_deref(),
            assignees: edit.assignees.as_deref(),
            reviewers: edit.reviewers.as_deref(),
        };
        wanted.write(&mut body)?;
        match &edit.milestone {
            None => {}
            Some(None) => {
                body.insert("milestone_id".into(), json!(0));
            }
            Some(Some(milestone)) => {
                body.insert("milestone_id".into(), number(milestone.as_str())?);
            }
        }
        if body.is_empty() {
            return Ok(Done::all(()));
        }
        let edited: WireMergeRequest = self
            .call_change(Method::PUT, change, &[])
            .json(&body)
            .fetch()
            .await
            .map_err(not_outdated)?;
        Ok(Done {
            value: (),
            problems: wanted.missing(&edited),
        })
    }

    pub(crate) async fn mark_draft(
        &self,
        change: ChangeNumber,
        state: DraftState,
    ) -> Result<(), HostingError> {
        let request = self.merge_request(change).await?;
        let title = match (state, request.is_draft()) {
            (DraftState::Draft, false) => with_draft(&request.title),
            (DraftState::Ready, true) => without_draft(&request.title).to_owned(),
            _ => return Ok(()),
        };
        self.call_change(Method::PUT, change, &[])
            .json(&json!({ "title": title }))
            .send()
            .await
            .map_err(not_outdated)
    }
}

/// The lists GitLab may keep only part of without an error: the Free plan
/// takes one assignee and one reviewer, and labels need a role.
struct People<'a> {
    labels: Option<&'a [String]>,
    assignees: Option<&'a [UserId]>,
    reviewers: Option<&'a [UserId]>,
}

impl People<'_> {
    fn write(&self, body: &mut Map<String, Value>) -> Result<(), HostingError> {
        if let Some(labels) = self.labels {
            if let Some(label) = labels.iter().find(|label| label.contains(',')) {
                return Err(HostingError::Rejected(format!(
                    "GitLab cannot set a label with a comma: {label}"
                )));
            }
            body.insert("labels".into(), json!(labels.join(",")));
        }
        for (key, ids) in [
            ("assignee_ids", self.assignees),
            ("reviewer_ids", self.reviewers),
        ] {
            let Some(ids) = ids else { continue };
            let ids = if ids.is_empty() {
                // "Nobody" is written as user 0.
                vec![json!(0)]
            } else {
                ids.iter()
                    .map(|id| number(id.as_str()))
                    .collect::<Result<_, _>>()?
            };
            body.insert(key.into(), Value::Array(ids));
        }
        Ok(())
    }

    /// What was asked for and is not in the answer.
    fn missing(&self, got: &WireMergeRequest) -> Vec<Problem> {
        let labels: BTreeSet<&str> = got
            .labels
            .iter()
            .map(|label| match label {
                WireLabel::Name(name) | WireLabel::Full { name, .. } => name.as_str(),
            })
            .collect();
        let has = |users: &[WireUser], id: &UserId| {
            users.iter().any(|user| user.id.to_string() == id.as_str())
        };
        let kept = [
            (
                "set every label",
                self.labels.map(|wanted| {
                    let kept = wanted.iter().filter(|l| labels.contains(l.as_str()));
                    (kept.count(), wanted.len())
                }),
            ),
            (
                "set every assignee",
                self.assignees.map(|wanted| {
                    let kept = wanted.iter().filter(|id| has(&got.assignees, id));
                    (kept.count(), wanted.len())
                }),
            ),
            (
                "ask every reviewer",
                self.reviewers.map(|wanted| {
                    let kept = wanted.iter().filter(|id| has(&got.reviewers, id));
                    (kept.count(), wanted.len())
                }),
            ),
        ];
        kept.into_iter()
            .filter_map(|(what, counts)| {
                let (kept, wanted) = counts?;
                (kept < wanted).then(|| Problem {
                    what,
                    error: HostingError::Rejected(format!("GitLab kept {kept} of {wanted}")),
                    unsent: None,
                })
            })
            .collect()
    }
}

/// An ID as the number GitLab wants.
fn number(id: &str) -> Result<Value, HostingError> {
    id.parse::<u64>()
        .map(Value::from)
        .map_err(|_| HostingError::Unexpected(format!("not a GitLab ID: {id}")))
}
