//! Pull requests: listing, reading, opening, editing and merging them.

use std::collections::BTreeSet;

use gf_hosting::HostingError;
use gf_hosting::model::*;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::graphql;
use crate::project::{PAGE_SIZE, PER_PAGE, Project};
use crate::wire;

/// GitHub finds no more than this many, however many match.
const SEARCH_LIMIT: usize = 1000;

/// Why a pull request is `blocked`.
const BLOCKED_BY: &str = "query($id: ID!) {
  node(id: $id) { ... on PullRequest { reviewDecision statusCheckRollup { state } } }
}";

#[derive(Deserialize)]
struct SearchPage {
    total_count: usize,
    items: Vec<wire::FoundIssue>,
}

#[derive(Deserialize)]
struct BlockedAnswer {
    node: Option<BlockedNode>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockedNode {
    review_decision: Option<String>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    state: String,
}

#[derive(Deserialize)]
struct MergeAnswer {
    sha: Option<String>,
}

/// What an issue looks like after an edit. GitHub drops labels, assignees
/// and milestones without a word when the account may not set them.
#[derive(Deserialize)]
struct EditedIssue {
    #[serde(default)]
    labels: Vec<wire::Label>,
    #[serde(default)]
    assignees: Vec<wire::User>,
    milestone: Option<wire::Milestone>,
}

#[derive(Deserialize)]
struct RequestedReviewers {
    users: Vec<wire::User>,
}

impl Project {
    pub(crate) async fn list_changes(
        &self,
        filter: &ChangeFilter,
        page: Option<&PageToken>,
    ) -> Result<Page<ChangeSummary>, HostingError> {
        // The plain list knows neither the reviewer nor words, but it tells
        // the branches and is not held to the search's low request limit.
        let words = filter.search.as_deref().map(quoted_words);
        if filter.scope != ChangeScope::All || words.as_ref().is_some_and(|w| !w.is_empty()) {
            return self
                .search_changes(filter, words.as_deref().unwrap_or_default(), page)
                .await;
        }
        let call = match page {
            Some(page) => self.rest.follow(page),
            None => {
                let call = self
                    .call(Method::GET, &["pulls"])
                    .query(
                        "state",
                        match filter.state {
                            None => "all",
                            Some(ChangeState::Open) => "open",
                            Some(ChangeState::Merged | ChangeState::Closed) => "closed",
                        },
                    )
                    .query("sort", "updated")
                    .query("direction", "desc")
                    .query("per_page", PER_PAGE);
                match &filter.head_branch {
                    Some(branch) => call.query("head", format!("{}:{branch}", self.owner)),
                    None => call,
                }
            }
        };
        let page: Page<wire::Pull> = call.page().await?;
        Ok(Page {
            items: page
                .items
                .iter()
                .map(wire::Pull::summary)
                .filter(|change| filter.state.is_none_or(|state| state == change.state))
                .collect(),
            next: page.next,
        })
    }

    /// The search wraps its items, so its pages are counted here; the token
    /// is the page's number.
    async fn search_changes(
        &self,
        filter: &ChangeFilter,
        words: &str,
        page: Option<&PageToken>,
    ) -> Result<Page<ChangeSummary>, HostingError> {
        let number = match page {
            None => 1,
            Some(token) => token
                .as_str()
                .parse::<usize>()
                .ok()
                .filter(|number| *number > 0)
                .ok_or_else(|| HostingError::Unexpected("not a page of this list".into()))?,
        };
        let mut query = format!("is:pr repo:{}", self.path());
        query.push_str(match filter.state {
            None => "",
            Some(ChangeState::Open) => " is:open",
            Some(ChangeState::Merged) => " is:merged",
            Some(ChangeState::Closed) => " is:closed is:unmerged",
        });
        query.push_str(match filter.scope {
            ChangeScope::All => "",
            ChangeScope::Mine => " author:@me",
            ChangeScope::ReviewRequested => " review-requested:@me",
        });
        if let Some(branch) = &filter.head_branch {
            query.push_str(&format!(" head:{}", quoted(branch)));
        }
        if !words.is_empty() {
            query.push_str(&format!(" in:title,body {words}"));
        }
        let found: SearchPage = self
            .rest
            .call(Method::GET, ["search", "issues"])
            .query("q", query)
            .query("sort", "updated")
            .query("order", "desc")
            .query("per_page", PER_PAGE)
            .query("page", number.to_string())
            .fetch()
            .await?;
        let more =
            !found.items.is_empty() && number * PAGE_SIZE < found.total_count.min(SEARCH_LIMIT);
        Ok(Page {
            items: found.items.into_iter().map(Into::into).collect(),
            next: more.then(|| PageToken::new((number + 1).to_string())),
        })
    }

    pub(crate) async fn change_detail(
        &self,
        change: ChangeNumber,
    ) -> Result<ChangeDetail, HostingError> {
        let pull = self.pull(change).await?;
        let reviews = self.reviews(change).await?;
        let mut mergeability = pull.mergeability();
        if mergeability == Mergeability::Blocked(Blocker::Other("blocked".into()))
            && let Some(blocker) = self.blocked_by(&pull.node_id).await
        {
            mergeability = Mergeability::Blocked(blocker);
        }
        Ok(pull.detail(reviews, mergeability))
    }

    /// Every review, oldest first.
    pub(crate) async fn reviews(
        &self,
        change: ChangeNumber,
    ) -> Result<Vec<wire::Review>, HostingError> {
        self.call(Method::GET, &["pulls", &change.to_string(), "reviews"])
            .query("per_page", PER_PAGE)
            .all()
            .await
    }

    /// The rule in the way, when GitHub tells. A failure is left out: the
    /// caller already knows that it is blocked.
    async fn blocked_by(&self, id: &str) -> Option<Blocker> {
        let answer: BlockedAnswer = self.query(BLOCKED_BY, json!({ "id": id })).await.ok()?;
        let node = answer.node?;
        match (
            node.review_decision.as_deref(),
            node.status_check_rollup.as_ref().map(|r| r.state.as_str()),
        ) {
            (Some("CHANGES_REQUESTED"), _) => Some(Blocker::ChangesRequested),
            (_, Some("FAILURE" | "ERROR")) => Some(Blocker::ChecksFailed),
            (Some("REVIEW_REQUIRED"), _) => Some(Blocker::NeedsApproval),
            (_, Some("PENDING" | "EXPECTED")) => Some(Blocker::ChecksRunning),
            _ => None,
        }
    }

    pub(crate) async fn open_change(
        &self,
        new: &NewChange,
    ) -> Result<Done<ChangeNumber>, HostingError> {
        let mut request = json!({
            "title": new.title,
            "body": new.body,
            "head": new.head,
            "base": new.base,
            "draft": new.draft,
        });
        if let Some(fork) = &new.head_repo {
            let owner = fork.split('/').next().unwrap_or_default();
            request["head"] = json!(format!("{owner}:{}", new.head));
            // Only this tells apart two repositories of one owner.
            if owner.eq_ignore_ascii_case(&self.owner) {
                request["head_repo"] = json!(fork);
            }
        }
        let pull: wire::Pull = self
            .call(Method::POST, &["pulls"])
            .json(&request)
            .fetch()
            .await?;
        let number = ChangeNumber(pull.number);

        let mut problems = Vec::new();
        let mut note = |what, result: Result<(), HostingError>| {
            if let Err(error) = result {
                problems.push(Problem {
                    what,
                    error,
                    unsent: None,
                });
            }
        };
        if !new.labels.is_empty() {
            note(SET_LABELS, self.set_labels(number, &new.labels).await);
        }
        if !new.assignees.is_empty() {
            note(
                SET_ASSIGNEES,
                self.set_assignees(number, &new.assignees).await,
            );
        }
        if let Some(milestone) = &new.milestone {
            note(
                SET_MILESTONE,
                self.set_milestone(number, Some(milestone)).await,
            );
        }
        if !new.reviewers.is_empty() {
            note(
                SET_REVIEWERS,
                self.request_reviews(number, Method::POST, &logins(&new.reviewers))
                    .await,
            );
        }
        Ok(Done {
            value: number,
            problems,
        })
    }

    pub(crate) async fn apply_edit(
        &self,
        change: ChangeNumber,
        edit: &ChangeEdit,
    ) -> Result<Done<()>, HostingError> {
        let mut fields = serde_json::Map::new();
        for (name, value) in [
            ("title", &edit.title),
            ("body", &edit.body),
            ("base", &edit.base),
        ] {
            if let Some(value) = value {
                fields.insert(name.into(), json!(value));
            }
        }
        match edit.state {
            None => {}
            Some(ChangeState::Open) => {
                fields.insert("state".into(), json!("open"));
            }
            Some(ChangeState::Closed) => {
                fields.insert("state".into(), json!("closed"));
            }
            Some(ChangeState::Merged) => {
                return Err(HostingError::Rejected(
                    "a pull request is merged, not set to merged".into(),
                ));
            }
        }

        let mut done = 0;
        let mut problems = Vec::new();
        let mut note = |what, result: Result<(), HostingError>| match result {
            Ok(()) => done += 1,
            Err(error) => problems.push(Problem {
                what,
                error,
                unsent: None,
            }),
        };
        if !fields.is_empty() {
            let result = self
                .call(Method::PATCH, &["pulls", &change.to_string()])
                .json(&Value::Object(fields))
                .send()
                .await;
            note("change the pull request", result);
        }
        if let Some(labels) = &edit.labels {
            note(SET_LABELS, self.set_labels(change, labels).await);
        }
        if let Some(assignees) = &edit.assignees {
            note(SET_ASSIGNEES, self.set_assignees(change, assignees).await);
        }
        if let Some(milestone) = &edit.milestone {
            note(
                SET_MILESTONE,
                self.set_milestone(change, milestone.as_ref()).await,
            );
        }
        if let Some(reviewers) = &edit.reviewers {
            for (what, result) in self.replace_reviewers(change, reviewers).await {
                note(what, result);
            }
        }
        if done == 0 && !problems.is_empty() {
            return Err(problems.remove(0).error);
        }
        Ok(Done {
            value: (),
            problems,
        })
    }

    async fn edit_issue(
        &self,
        change: ChangeNumber,
        fields: &Value,
    ) -> Result<EditedIssue, HostingError> {
        self.call(Method::PATCH, &["issues", &change.to_string()])
            .json(fields)
            .fetch()
            .await
    }

    async fn set_labels(
        &self,
        change: ChangeNumber,
        labels: &[String],
    ) -> Result<(), HostingError> {
        let issue = self
            .edit_issue(change, &json!({ "labels": labels }))
            .await?;
        taken(same_names(
            issue.labels.iter().map(|label| label.name.as_str()),
            labels.iter().map(String::as_str),
        ))
    }

    async fn set_assignees(
        &self,
        change: ChangeNumber,
        assignees: &[UserId],
    ) -> Result<(), HostingError> {
        let logins = logins(assignees);
        let issue = self
            .edit_issue(change, &json!({ "assignees": logins }))
            .await?;
        taken(same_names(
            issue.assignees.iter().map(|user| user.login.as_str()),
            logins.iter().copied(),
        ))
    }

    async fn set_milestone(
        &self,
        change: ChangeNumber,
        milestone: Option<&MilestoneId>,
    ) -> Result<(), HostingError> {
        let number = milestone
            .map(|id| {
                id.as_str()
                    .parse::<u64>()
                    .map_err(|_| HostingError::Unexpected("not a GitHub milestone".into()))
            })
            .transpose()?;
        let issue = self
            .edit_issue(change, &json!({ "milestone": number }))
            .await?;
        taken(issue.milestone.map(|m| m.number) == number)
    }

    /// Asks (`POST`) for reviews or takes the request back (`DELETE`).
    async fn request_reviews(
        &self,
        change: ChangeNumber,
        method: Method,
        logins: &[&str],
    ) -> Result<(), HostingError> {
        self.call(
            method,
            &["pulls", &change.to_string(), "requested_reviewers"],
        )
        .json(&json!({ "reviewers": logins }))
        .send()
        .await
    }

    /// Asks those not asked now and takes back the requests of the others.
    /// One who reviewed is no longer asked: naming them asks again.
    async fn replace_reviewers(
        &self,
        change: ChangeNumber,
        wanted: &[UserId],
    ) -> Vec<(&'static str, Result<(), HostingError>)> {
        let number = change.to_string();
        let asked = self
            .call(Method::GET, &["pulls", &number, "requested_reviewers"])
            .fetch::<RequestedReviewers>()
            .await;
        let asked = match asked {
            Ok(asked) => asked.users,
            Err(error) => return vec![(SET_REVIEWERS, Err(error))],
        };
        let wanted = logins(wanted);
        let add: Vec<&str> = wanted
            .iter()
            .copied()
            .filter(|login| {
                !asked
                    .iter()
                    .any(|user| user.login.eq_ignore_ascii_case(login))
            })
            .collect();
        let remove: Vec<&str> = asked
            .iter()
            .map(|user| user.login.as_str())
            .filter(|login| !wanted.iter().any(|w| w.eq_ignore_ascii_case(login)))
            .collect();
        let mut results = Vec::new();
        if !add.is_empty() {
            let result = self.request_reviews(change, Method::POST, &add).await;
            results.push((SET_REVIEWERS, result));
        }
        if !remove.is_empty() {
            let result = self.request_reviews(change, Method::DELETE, &remove).await;
            results.push(("take review requests back", result));
        }
        results
    }

    pub(crate) async fn merge_change(
        &self,
        change: ChangeNumber,
        spec: &MergeSpec,
    ) -> Result<Done<MergeOutcome>, HostingError> {
        let method = match spec.method {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
            MergeMethod::FastForward => return Err(no_fast_forward()),
        };
        // Read before the merge: a failure here must not look like one there.
        let pull = match spec.head_branch {
            AfterMerge::Keep => None,
            AfterMerge::Delete => Some(self.pull(change).await?),
        };
        let mut request = json!({ "sha": spec.head_sha, "merge_method": method });
        if let Some((title, body)) = spec.message.as_deref().map(split_message) {
            request["commit_title"] = json!(title);
            request["commit_message"] = json!(body);
        }
        let merged: MergeAnswer = self
            .call(Method::PUT, &["pulls", &change.to_string(), "merge"])
            .json(&request)
            .fetch()
            .await?;
        let mut problems = Vec::new();
        if let Some(pull) = pull
            && let Err(error) = self.delete_head(&pull).await
        {
            problems.push(Problem {
                what: "delete the branch",
                error,
                unsent: None,
            });
        }
        Ok(Done {
            value: MergeOutcome::Merged { sha: merged.sha },
            problems,
        })
    }

    /// Deletes a merged pull request's branch, unless that is a fork's or
    /// one the repository lives on.
    async fn delete_head(&self, pull: &wire::Pull) -> Result<(), HostingError> {
        let branches = pull.branches();
        let default = pull
            .base
            .repo
            .as_ref()
            .and_then(|repo| repo.default_branch.as_deref());
        if branches.head_repo != HeadRepo::Same {
            return Err(HostingError::Unsupported(
                "the branch belongs to a fork".into(),
            ));
        }
        if branches.head == branches.base || default == Some(branches.head.as_str()) {
            return Err(HostingError::Unsupported(format!(
                "{} is a main branch of the repository",
                branches.head
            )));
        }
        let segments: Vec<&str> = ["git", "refs", "heads"]
            .into_iter()
            .chain(branches.head.split('/'))
            .collect();
        match self.call(Method::DELETE, &segments).send().await {
            // The repository's own setting was faster.
            Err(HostingError::Rejected(why)) if why.contains("Reference does not exist") => Ok(()),
            result => result,
        }
    }

    pub(crate) async fn start_auto_merge(
        &self,
        change: ChangeNumber,
        spec: &MergeSpec,
    ) -> Result<Done<()>, HostingError> {
        let method = match spec.method {
            MergeMethod::Merge => "MERGE",
            MergeMethod::Squash => "SQUASH",
            MergeMethod::Rebase => "REBASE",
            MergeMethod::FastForward => return Err(no_fast_forward()),
        };
        let pull = self.pull(change).await?;
        expect_head(&pull, &spec.head_sha)?;
        // Read first: a failure after the mutation would look like one of it.
        let deletes = self.settings().await?.merge_options().deletes_branch;
        let (title, body) = spec.message.as_deref().map(split_message).unzip();
        self.mutate(
            graphql::AUTO_MERGE_ON,
            json!({
                "id": pull.node_id,
                "head": spec.head_sha,
                "method": method,
                "title": title,
                "body": body,
            }),
        )
        .await?;
        // Auto-merge takes no word on the branch: the repository's setting
        // decides. Say so when it differs from what was asked.
        let (what, why) = match (spec.head_branch, deletes) {
            (AfterMerge::Delete, false) => (
                "delete the branch",
                "the repository does not delete merged branches; delete it after the merge",
            ),
            (AfterMerge::Keep, true) => {
                ("keep the branch", "the repository deletes merged branches")
            }
            _ => return Ok(Done::all(())),
        };
        Ok(Done {
            value: (),
            problems: vec![Problem {
                what,
                error: HostingError::Unsupported(why.into()),
                unsent: None,
            }],
        })
    }
}

const SET_LABELS: &str = "set the labels";
const SET_ASSIGNEES: &str = "set the assignees";
const SET_MILESTONE: &str = "set the milestone";
const SET_REVIEWERS: &str = "request the reviews";

/// Fails when the pull request is no longer at the commit the user saw.
pub(crate) fn expect_head(pull: &wire::Pull, sha: &str) -> Result<(), HostingError> {
    if pull.head.sha == sha {
        return Ok(());
    }
    Err(HostingError::Outdated("new commits were pushed".into()))
}

fn no_fast_forward() -> HostingError {
    HostingError::Unsupported("GitHub does not fast-forward pull requests".into())
}

fn taken(applied: bool) -> Result<(), HostingError> {
    if applied {
        return Ok(());
    }
    Err(HostingError::Forbidden(
        "the server left it as it was; it needs write access to the repository".into(),
    ))
}

fn logins(users: &[UserId]) -> Vec<&str> {
    users.iter().map(UserId::as_str).collect()
}

/// Whether both name the same things, in any order and case.
fn same_names<'a>(
    left: impl Iterator<Item = &'a str>,
    right: impl Iterator<Item = &'a str>,
) -> bool {
    let left: BTreeSet<String> = left.map(str::to_lowercase).collect();
    let right: BTreeSet<String> = right.map(str::to_lowercase).collect();
    left == right
}

/// A commit message's title and the rest.
fn split_message(message: &str) -> (&str, &str) {
    let (title, body) = message.split_once('\n').unwrap_or((message, ""));
    (title.trim_end(), body.trim_start_matches(['\r', '\n']))
}

/// The user's words for a search, each quoted: `is:closed` is then looked
/// for as text, not taken as a filter.
fn quoted_words(text: &str) -> String {
    text.replace(['"', '\\'], " ")
        .split_whitespace()
        .map(quoted)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quoted(word: &str) -> String {
    format!("\"{}\"", word.replace(['"', '\\'], " "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searched_words_cannot_add_filters() {
        assert_eq!(
            quoted_words("fix\" is:closed  repo:a/b\\"),
            r#""fix" "is:closed" "repo:a/b""#
        );
        assert_eq!(quoted_words(" \" "), "");
    }

    #[test]
    fn a_message_s_first_line_is_the_title() {
        assert_eq!(split_message("T"), ("T", ""));
        assert_eq!(split_message("T\r\n\r\nB\nC"), ("T", "B\nC"));
    }
}
