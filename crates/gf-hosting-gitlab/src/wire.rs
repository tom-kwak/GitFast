//! GitLab's JSON, and how it reads in gf's terms.

use gf_hosting::model::{
    AutoMergeState, Blocker, ChangeBranches, ChangeNumber, ChangeState, ChangeSummary, HeadRepo,
    Label, Mergeability, Milestone, MilestoneId, Repository, User, UserId, Visibility,
};
use gf_hosting::time::unix_seconds;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct WireUser {
    pub id: u64,
    pub username: String,
    pub name: Option<String>,
    /// `active`, `blocked`, …; not on every answer.
    pub state: Option<String>,
}

impl From<WireUser> for User {
    fn from(user: WireUser) -> Self {
        Self {
            id: UserId::new(user.id.to_string()),
            name: user
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| user.username.clone()),
            login: user.username,
        }
    }
}

/// A name, or the whole label when asked `with_labels_details`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum WireLabel {
    Name(String),
    Full { name: String, color: Option<String> },
}

impl From<WireLabel> for Label {
    fn from(label: WireLabel) -> Self {
        let (name, color) = match label {
            WireLabel::Name(name) => (name, None),
            WireLabel::Full { name, color } => (name, color),
        };
        Self {
            name,
            color: color.map(|c| c.trim_start_matches('#').to_owned()),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireMilestone {
    pub id: u64,
    pub title: String,
}

impl From<WireMilestone> for Milestone {
    fn from(milestone: WireMilestone) -> Self {
        Self {
            id: MilestoneId::new(milestone.id.to_string()),
            title: milestone.title,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireProject {
    pub id: u64,
    pub path_with_namespace: String,
    pub description: Option<String>,
    pub visibility: Option<String>,
    pub default_branch: Option<String>,
    pub http_url_to_repo: String,
    pub ssh_url_to_repo: Option<String>,
    pub web_url: String,
    pub forked_from_project: Option<WireParent>,
    /// `merge`, `rebase_merge` or `ff`.
    pub merge_method: Option<String>,
    /// `never`, `always`, `default_on` or `default_off`.
    pub squash_option: Option<String>,
    pub remove_source_branch_after_merge: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireParent {
    pub path_with_namespace: Option<String>,
}

impl From<WireProject> for Repository {
    fn from(project: WireProject) -> Self {
        Self {
            path: project.path_with_namespace,
            description: project.description.filter(|text| !text.is_empty()),
            visibility: match project.visibility.as_deref() {
                Some("public") => Visibility::Public,
                Some("internal") => Visibility::Internal,
                _ => Visibility::Private,
            },
            default_branch: project.default_branch,
            https_url: project.http_url_to_repo,
            ssh_url: project.ssh_url_to_repo.filter(|url| !url.is_empty()),
            web_url: project.web_url,
            parent: project
                .forked_from_project
                .and_then(|parent| parent.path_with_namespace),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireDiffRefs {
    pub base_sha: Option<String>,
    pub head_sha: Option<String>,
    pub start_sha: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WirePipeline {
    pub id: u64,
    pub project_id: Option<u64>,
    pub status: String,
    pub web_url: Option<String>,
}

/// A merge request, from a list or by itself; lists leave the last fields out.
#[derive(Debug, Clone, Deserialize)]
pub struct WireMergeRequest {
    pub iid: u64,
    pub title: String,
    pub description: Option<String>,
    pub state: String,
    pub draft: Option<bool>,
    pub author: WireUser,
    pub source_branch: String,
    pub target_branch: String,
    pub source_project_id: Option<u64>,
    pub target_project_id: u64,
    pub sha: Option<String>,
    #[serde(default)]
    pub labels: Vec<WireLabel>,
    #[serde(default)]
    pub assignees: Vec<WireUser>,
    #[serde(default)]
    pub reviewers: Vec<WireUser>,
    pub milestone: Option<WireMilestone>,
    pub updated_at: Option<String>,
    pub web_url: String,
    pub detailed_merge_status: Option<String>,
    /// What servers before 15.6 tell instead.
    pub merge_status: Option<String>,
    #[serde(default)]
    pub merge_when_pipeline_succeeds: bool,
    #[serde(default)]
    pub squash: bool,
    pub merge_commit_sha: Option<String>,
    pub squash_commit_sha: Option<String>,
    pub diff_refs: Option<WireDiffRefs>,
    pub head_pipeline: Option<WirePipeline>,
    pub diverged_commits_count: Option<u64>,
}

impl WireMergeRequest {
    pub fn state(&self) -> ChangeState {
        match self.state.as_str() {
            "merged" => ChangeState::Merged,
            "closed" => ChangeState::Closed,
            // `locked` lasts for the moment a merge takes.
            _ => ChangeState::Open,
        }
    }

    pub fn is_draft(&self) -> bool {
        self.draft
            .unwrap_or_else(|| without_draft(&self.title).len() != self.title.len())
    }

    /// `None` for a head in this project, else the fork's project ID.
    pub fn fork(&self) -> Option<Option<u64>> {
        (self.source_project_id != Some(self.target_project_id)).then_some(self.source_project_id)
    }

    pub fn branches(&self) -> ChangeBranches {
        ChangeBranches {
            head: self.source_branch.clone(),
            head_sha: self.sha.clone().unwrap_or_default(),
            head_repo: match self.fork() {
                None => HeadRepo::Same,
                Some(Some(_)) => HeadRepo::Fork(None),
                Some(None) => HeadRepo::Gone,
            },
            base: self.target_branch.clone(),
        }
    }

    /// The title comes without its draft mark, which [`ChangeSummary::draft`]
    /// tells.
    pub fn summary(&self) -> ChangeSummary {
        let draft = self.is_draft();
        ChangeSummary {
            number: ChangeNumber(self.iid),
            title: if draft {
                without_draft(&self.title).to_owned()
            } else {
                self.title.clone()
            },
            state: self.state(),
            draft,
            author: self.author.clone().into(),
            branches: Some(self.branches()),
            labels: self.labels.iter().cloned().map(Label::from).collect(),
            updated_at: self.updated_at.as_deref().and_then(unix_seconds),
            web_url: self.web_url.clone(),
        }
    }

    pub fn auto_merge(&self) -> AutoMergeState {
        if self.merge_when_pipeline_succeeds {
            AutoMergeState::On
        } else {
            AutoMergeState::Off
        }
    }

    pub fn mergeability(&self) -> Mergeability {
        if self.state() != ChangeState::Open {
            return Mergeability::Blocked(Blocker::NotOpen);
        }
        let Some(status) = self.detailed_merge_status.as_deref() else {
            return match self.merge_status.as_deref() {
                Some("cannot_be_merged") => Mergeability::Blocked(Blocker::Conflicts),
                Some("can_be_merged") if self.is_draft() => Mergeability::Blocked(Blocker::Draft),
                Some("can_be_merged") => Mergeability::Ready,
                _ => Mergeability::Checking,
            };
        };
        let blocker = match status {
            "mergeable" => return Mergeability::Ready,
            "checking" | "unchecked" | "preparing" | "approvals_syncing" => {
                return Mergeability::Checking;
            }
            "not_open" => Blocker::NotOpen,
            "draft_status" => Blocker::Draft,
            "conflict" => Blocker::Conflicts,
            "need_rebase" => Blocker::Behind,
            "ci_still_running" => Blocker::ChecksRunning,
            "ci_must_pass" => Blocker::ChecksFailed,
            "not_approved" => Blocker::NeedsApproval,
            "requested_changes" => Blocker::ChangesRequested,
            "discussions_not_resolved" => Blocker::UnresolvedThreads,
            // `commits_status`, `locked_paths`, `status_checks_must_pass`,
            // `security_policy_violations`, … and whatever comes next.
            other => Blocker::Other(other.to_owned()),
        };
        Mergeability::Blocked(blocker)
    }
}

/// The marks that make a merge request a draft, at the start of its title.
const DRAFT_MARKS: [&str; 3] = ["draft:", "[draft]", "(draft)"];

/// `title` without its draft marks, however many there are.
pub fn without_draft(title: &str) -> &str {
    let mut rest = title.trim_start();
    while let Some(mark) = DRAFT_MARKS.iter().find(|mark| {
        rest.get(..mark.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(mark))
    }) {
        rest = rest[mark.len()..].trim_start();
    }
    // Nothing but a mark is a title too.
    if rest.is_empty() { title } else { rest }
}

/// `title` with one draft mark.
pub fn with_draft(title: &str) -> String {
    format!("Draft: {}", without_draft(title))
}
