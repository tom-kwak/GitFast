//! GitHub's REST payloads, only the fields gf reads, and what they mean.

use gf_hosting::model::{self, *};
use gf_hosting::time::unix_seconds;
use serde::Deserialize;

/// Who GitHub shows for a deleted account.
const GHOST: &str = "ghost";

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct User {
    pub(crate) login: String,
    #[serde(default)]
    name: Option<String>,
}

impl From<User> for model::User {
    fn from(user: User) -> Self {
        Self {
            // Requests name people by login.
            id: UserId::new(user.login.clone()),
            name: user
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| user.login.clone()),
            login: user.login,
        }
    }
}

pub(crate) fn user_or_ghost(user: Option<User>) -> model::User {
    user.unwrap_or_else(|| User {
        login: GHOST.into(),
        name: None,
    })
    .into()
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Label {
    pub(crate) name: String,
    #[serde(default)]
    color: Option<String>,
}

impl From<Label> for model::Label {
    fn from(label: Label) -> Self {
        Self {
            name: label.name,
            color: label.color.filter(|color| !color.is_empty()),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Milestone {
    pub(crate) number: u64,
    title: String,
}

impl From<Milestone> for model::Milestone {
    fn from(milestone: Milestone) -> Self {
        Self {
            id: MilestoneId::new(milestone.number.to_string()),
            title: milestone.title,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct Permissions {
    #[serde(default)]
    pub(crate) push: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Repo {
    pub(crate) full_name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    pub(crate) default_branch: Option<String>,
    clone_url: Option<String>,
    ssh_url: Option<String>,
    html_url: String,
    parent: Option<Box<Repo>>,
    #[serde(default)]
    pub(crate) archived: bool,
    pub(crate) permissions: Option<Permissions>,
    // Told only to those who can push.
    allow_merge_commit: Option<bool>,
    allow_squash_merge: Option<bool>,
    allow_rebase_merge: Option<bool>,
    pub(crate) allow_auto_merge: Option<bool>,
    delete_branch_on_merge: Option<bool>,
}

impl Repo {
    pub(crate) fn merge_options(&self) -> MergeOptions {
        MergeOptions {
            methods: [
                (MergeMethod::Merge, self.allow_merge_commit),
                (MergeMethod::Squash, self.allow_squash_merge),
                (MergeMethod::Rebase, self.allow_rebase_merge),
            ]
            .into_iter()
            .filter(|(_, allowed)| allowed.unwrap_or(true))
            .map(|(method, _)| method)
            .collect(),
            deletes_branch: self.delete_branch_on_merge.unwrap_or(false),
        }
    }
}

impl From<Repo> for Repository {
    fn from(repo: Repo) -> Self {
        Self {
            visibility: match repo.visibility.as_deref() {
                Some("internal") => Visibility::Internal,
                Some("private") => Visibility::Private,
                Some("public") => Visibility::Public,
                _ if repo.private => Visibility::Private,
                _ => Visibility::Public,
            },
            https_url: repo
                .clone_url
                .unwrap_or_else(|| format!("{}.git", repo.html_url)),
            path: repo.full_name,
            description: repo.description.filter(|text| !text.is_empty()),
            default_branch: repo.default_branch,
            ssh_url: repo.ssh_url,
            web_url: repo.html_url,
            parent: repo.parent.map(|parent| parent.full_name),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Side {
    #[serde(rename = "ref")]
    pub(crate) branch: String,
    pub(crate) sha: String,
    /// `null` once the fork is deleted.
    pub(crate) repo: Option<Repo>,
}

/// A pull request, from a list or by itself; what only the latter has is
/// optional.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Pull {
    pub(crate) number: u64,
    pub(crate) node_id: String,
    title: String,
    pub(crate) state: String,
    merged_at: Option<String>,
    #[serde(default)]
    draft: bool,
    pub(crate) user: Option<User>,
    body: Option<String>,
    #[serde(default)]
    labels: Vec<Label>,
    updated_at: Option<String>,
    html_url: String,
    pub(crate) head: Side,
    pub(crate) base: Side,
    #[serde(default)]
    assignees: Option<Vec<User>>,
    #[serde(default)]
    requested_reviewers: Option<Vec<User>>,
    milestone: Option<Milestone>,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
    auto_merge: Option<serde_json::Value>,
}

fn state_of(state: &str, merged_at: Option<&str>) -> ChangeState {
    match (state, merged_at) {
        (_, Some(_)) => ChangeState::Merged,
        ("open", _) => ChangeState::Open,
        _ => ChangeState::Closed,
    }
}

impl Pull {
    pub(crate) fn state(&self) -> ChangeState {
        state_of(&self.state, self.merged_at.as_deref())
    }

    pub(crate) fn branches(&self) -> ChangeBranches {
        let head_repo = match (&self.head.repo, &self.base.repo) {
            (None, _) => HeadRepo::Gone,
            (Some(head), Some(base)) if head.full_name == base.full_name => HeadRepo::Same,
            (Some(head), _) => HeadRepo::Fork(Some(head.full_name.clone())),
        };
        ChangeBranches {
            head: self.head.branch.clone(),
            head_sha: self.head.sha.clone(),
            head_repo,
            base: self.base.branch.clone(),
        }
    }

    pub(crate) fn summary(&self) -> ChangeSummary {
        ChangeSummary {
            number: ChangeNumber(self.number),
            title: self.title.clone(),
            state: self.state(),
            draft: self.draft,
            author: user_or_ghost(self.user.clone()),
            branches: Some(self.branches()),
            labels: self.labels.iter().cloned().map(Into::into).collect(),
            updated_at: self.updated_at.as_deref().and_then(unix_seconds),
            web_url: self.html_url.clone(),
        }
    }

    /// Whether it can be merged, as far as this answer tells: GitHub calls
    /// everything branch rules want `blocked`.
    pub(crate) fn mergeability(&self) -> Mergeability {
        let blocked = match (self.mergeable, self.mergeable_state.as_deref()) {
            _ if self.state() != ChangeState::Open => Blocker::NotOpen,
            _ if self.draft => Blocker::Draft,
            (Some(false), _) | (_, Some("dirty")) => Blocker::Conflicts,
            (None, _) | (_, None | Some("unknown")) => return Mergeability::Checking,
            // `unstable`: a check that is not required failed or runs.
            (_, Some("clean" | "has_hooks" | "unstable")) => return Mergeability::Ready,
            (_, Some("behind")) => Blocker::Behind,
            (_, Some("draft")) => Blocker::Draft,
            (_, Some(other)) => Blocker::Other(other.to_owned()),
        };
        Mergeability::Blocked(blocked)
    }

    pub(crate) fn detail(self, reviews: Vec<Review>, mergeability: Mergeability) -> ChangeDetail {
        let summary = self.summary();
        ChangeDetail {
            branches: self.branches(),
            // GitHub moves it with every push to the request, so it is never
            // older than a base commit merged into the head.
            base_sha: Some(self.base.sha),
            body: self.body.unwrap_or_default(),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(Into::into)
                .collect(),
            reviewers: reviewers(
                self.requested_reviewers.unwrap_or_default(),
                reviews,
                &summary.author.login,
            ),
            milestone: self.milestone.map(Into::into),
            mergeability,
            auto_merge: match self.auto_merge {
                Some(_) => AutoMergeState::On,
                None => AutoMergeState::Off,
            },
            summary,
        }
    }
}

/// A pull request as the issue search shows it.
#[derive(Debug, Deserialize)]
pub(crate) struct FoundIssue {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    user: Option<User>,
    #[serde(default)]
    labels: Vec<Label>,
    updated_at: Option<String>,
    html_url: String,
    pull_request: Option<FoundPull>,
}

#[derive(Debug, Deserialize)]
struct FoundPull {
    merged_at: Option<String>,
}

impl From<FoundIssue> for ChangeSummary {
    fn from(found: FoundIssue) -> Self {
        let merged_at = found.pull_request.and_then(|pull| pull.merged_at);
        Self {
            number: ChangeNumber(found.number),
            title: found.title,
            state: state_of(&found.state, merged_at.as_deref()),
            draft: found.draft,
            author: user_or_ghost(found.user),
            branches: None,
            labels: found.labels.into_iter().map(Into::into).collect(),
            updated_at: found.updated_at.as_deref().and_then(unix_seconds),
            web_url: found.html_url,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Review {
    pub(crate) id: u64,
    pub(crate) user: Option<User>,
    pub(crate) state: String,
}

/// Everyone asked or heard, each with what they last decided. `reviews` are
/// oldest first. A later plain comment does not take a decision back; a
/// dismissal does; being asked again waits for a new one.
fn reviewers(requested: Vec<User>, reviews: Vec<Review>, author: &str) -> Vec<Reviewer> {
    let mut found: Vec<Reviewer> = Vec::new();
    for review in reviews {
        let verdict = match review.state.as_str() {
            "APPROVED" => ReviewState::Approved,
            "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
            "COMMENTED" | "DISMISSED" => ReviewState::Commented,
            _ => continue,
        };
        let Some(user) = review.user.filter(|user| user.login != author) else {
            continue;
        };
        match found.iter_mut().find(|r| r.user.login == user.login) {
            Some(_) if review.state == "COMMENTED" => {}
            Some(known) => known.verdict = verdict,
            None => found.push(Reviewer {
                user: user.into(),
                verdict,
                asked: false,
            }),
        }
    }
    for user in requested {
        match found.iter_mut().find(|r| r.user.login == user.login) {
            Some(known) => {
                known.verdict = ReviewState::Waiting;
                known.asked = true;
            }
            None => found.push(Reviewer {
                user: user.into(),
                verdict: ReviewState::Waiting,
                asked: true,
            }),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(login: &str) -> User {
        User {
            login: login.into(),
            name: None,
        }
    }

    #[test]
    fn a_reviewer_s_last_decision_counts() {
        let review = |login: &str, state: &str| Review {
            id: 1,
            user: Some(user(login)),
            state: state.into(),
        };
        let reviewers = reviewers(
            vec![user("again"), user("new")],
            vec![
                review("a", "CHANGES_REQUESTED"),
                review("a", "APPROVED"),
                review("a", "COMMENTED"),
                review("dismissed", "APPROVED"),
                review("dismissed", "DISMISSED"),
                review("again", "APPROVED"),
                review("author", "COMMENTED"),
                review("drafting", "PENDING"),
            ],
            "author",
        );
        let got: Vec<_> = reviewers
            .iter()
            .map(|r| (r.user.login.as_str(), r.verdict, r.asked))
            .collect();
        assert_eq!(
            got,
            [
                ("a", ReviewState::Approved, false),
                ("dismissed", ReviewState::Commented, false),
                ("again", ReviewState::Waiting, true),
                ("new", ReviewState::Waiting, true),
            ]
        );
    }
}
