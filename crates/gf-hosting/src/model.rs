//! What every hosting service has in common, in gf's own words.
//!
//! A pull request (GitHub) and a merge request (GitLab) are both a *change*
//! here; [`Terms`] says what to call it on screen.

use std::fmt;

/// Declares identifiers that only the provider that made them can read.
macro_rules! opaque_ids {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            /// For providers: wraps the service's own identifier.
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            /// For providers: the identifier as given to [`Self::new`].
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    )+};
}

opaque_ids! {
    /// A review thread or a single general comment.
    ThreadId,
    /// A CI job whose log can be read or that can run again.
    JobId,
    /// A person, as the service wants them named in a request.
    UserId,
    MilestoneId,
    /// Where the next page of a list starts.
    PageToken,
    /// A [`HostAction`].
    ActionId,
}

/// A change's number in its project: `12` of `#12` or `!12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChangeNumber(pub u64);

impl fmt::Display for ChangeNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// How the service names things on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    /// `pull request`, `merge request`.
    pub change: &'static str,
    /// `PR`, `MR`.
    pub short: &'static str,
    /// What goes before the number: `#`, `!`.
    pub sigil: char,
}

/// One page of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// `None` on the last page.
    pub next: Option<PageToken>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct User {
    pub id: UserId,
    pub login: String,
    /// The display name; the login when the service gives none.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    /// `rrggbb` without `#`, when the service tells it.
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Milestone {
    pub id: MilestoneId,
    pub title: String,
}

/// A repository on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// `owner/name`, or `group/subgroup/name`.
    pub path: String,
    pub description: Option<String>,
    pub visibility: Visibility,
    pub default_branch: Option<String>,
    pub https_url: String,
    pub ssh_url: Option<String>,
    pub web_url: String,
    /// The repository this one was forked from (`owner/name`), if the
    /// answer says so; lists may leave it out.
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    /// Visible to everyone logged in to the server.
    Internal,
    Private,
}

// ── Changes ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChangeState {
    #[default]
    Open,
    Merged,
    Closed,
}

/// Which changes a list shows. Every field narrows it further.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeFilter {
    /// `None`: in any state.
    pub state: Option<ChangeState>,
    pub scope: ChangeScope,
    /// Only those from this branch of the project itself.
    pub head_branch: Option<String>,
    /// Words in the title or description.
    pub search: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChangeScope {
    #[default]
    All,
    /// Opened by the token's user.
    Mine,
    /// Waiting for the token's user to review.
    ReviewRequested,
}

/// What a list knows about a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSummary {
    pub number: ChangeNumber,
    pub title: String,
    pub state: ChangeState,
    pub draft: bool,
    pub author: User,
    /// `None` when the list does not tell (GitHub's search).
    pub branches: Option<ChangeBranches>,
    pub labels: Vec<Label>,
    /// Seconds since 1970 (UTC).
    pub updated_at: Option<i64>,
    pub web_url: String,
}

/// What is merged into what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeBranches {
    pub head: String,
    /// The commit the change is at; pass it on to merge or review what was
    /// shown.
    pub head_sha: String,
    /// Which project the head is in.
    pub head_repo: HeadRepo,
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadRepo {
    /// The project itself.
    Same,
    /// A fork, by path when the service tells it.
    Fork(Option<String>),
    /// The fork was deleted.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDetail {
    pub summary: ChangeSummary,
    /// Markdown.
    pub body: String,
    pub branches: ChangeBranches,
    /// A commit of the base: the diff starts where its history and the
    /// head's part. The base branch's tip will not do once the change is
    /// merged. `None` when the service does not know (yet).
    pub base_sha: Option<String>,
    pub assignees: Vec<User>,
    pub reviewers: Vec<Reviewer>,
    pub milestone: Option<Milestone>,
    pub mergeability: Mergeability,
    pub auto_merge: AutoMergeState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewer {
    pub user: User,
    pub verdict: ReviewState,
    /// Whether they are among those asked for a review, which is what
    /// [`ChangeEdit::reviewers`] replaces. Others reviewed on their own, or
    /// (GitHub) are done with what they were asked for.
    pub asked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
    Waiting,
    Commented,
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoMergeState {
    Off,
    On,
}

/// Whether the change can be merged now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mergeability {
    Ready,
    /// The server is still working it out: ask again shortly.
    Checking,
    Blocked(Blocker),
}

/// The first thing in the way of a merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    NotOpen,
    Draft,
    Conflicts,
    /// The head must take in the base first.
    Behind,
    ChecksRunning,
    ChecksFailed,
    NeedsApproval,
    ChangesRequested,
    UnresolvedThreads,
    /// Anything else, in the service's own word (`locked_paths`): services
    /// keep adding reasons.
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewChange {
    pub title: String,
    pub body: String,
    pub head: String,
    /// The fork holding `head` (`owner/name`); `None` for the project itself.
    pub head_repo: Option<String>,
    pub base: String,
    pub draft: bool,
    pub labels: Vec<String>,
    pub assignees: Vec<UserId>,
    pub reviewers: Vec<UserId>,
    pub milestone: Option<MilestoneId>,
}

/// What to change; `None` leaves a field as it is. Lists replace the old one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeEdit {
    pub title: Option<String>,
    pub body: Option<String>,
    pub base: Option<String>,
    /// Closes or reopens it. [`ChangeState::Merged`] is rejected: merge it
    /// with [`crate::Hosting::merge`].
    pub state: Option<ChangeState>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<UserId>>,
    /// Those to be asked for a review. One not asked now is asked (again).
    pub reviewers: Option<Vec<UserId>>,
    /// `Some(None)` takes the milestone off.
    pub milestone: Option<Option<MilestoneId>>,
}

/// Something done, though maybe not all of it: a service that needs several
/// requests can fail after the first. The caller shows `problems` and must
/// not simply try the whole again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done<T> {
    pub value: T,
    pub problems: Vec<Problem>,
}

impl<T> Done<T> {
    /// Done with nothing left over.
    pub fn all(value: T) -> Self {
        Self {
            value,
            problems: Vec::new(),
        }
    }
}

/// A part that was not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The part, to read after "could not" (`set the labels`).
    pub what: &'static str,
    pub error: crate::HostingError,
    /// The words of the user's that did not arrive, if it was about any:
    /// the caller must not lose them.
    pub unsent: Option<Unsent>,
}

/// A part of a [`NewReview`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsent {
    Body,
    /// By its place in [`NewReview::comments`].
    Comment(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftState {
    Draft,
    Ready,
}

// ── Merging ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MergeMethod {
    /// A merge commit.
    Merge,
    /// One commit on the base.
    Squash,
    /// The commits replayed on the base.
    Rebase,
    /// The base moved to the head; no merge commit.
    FastForward,
}

/// What the project lets a merge choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOptions {
    /// The allowed methods, the project's preferred one first.
    pub methods: Vec<MergeMethod>,
    /// Whether the project deletes merged branches unless told otherwise.
    pub deletes_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeSpec {
    /// The head the user looked at. The merge fails as
    /// [`crate::HostingError::Outdated`] when the change moved on.
    pub head_sha: String,
    /// One of [`MergeOptions::methods`].
    pub method: MergeMethod,
    /// The commit message; `None` for the service's own.
    pub message: Option<String>,
    pub head_branch: AfterMerge,
}

/// What happens to the head branch on the server after the merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterMerge {
    Keep,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    Merged {
        /// The commit it made, when the service tells it.
        sha: Option<String>,
    },
    /// Accepted, and merged later (a queue or merge train).
    Queued,
}

// ── Reviews ────────────────────────────────────────────────────────────

/// A review sent at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReview {
    pub verdict: Verdict,
    pub body: String,
    pub head_sha: String,
    pub comments: Vec<LineComment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Comment,
    Approve,
    /// Needs [`Capability::RequestChanges`].
    RequestChanges,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineComment {
    pub anchor: Anchor,
    pub body: String,
}

/// Lines of the change's diff (merge base against head).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    /// The file before the change; the same as `new_path` unless renamed.
    pub old_path: String,
    pub new_path: String,
    /// The first line of a range; `None` for a single line.
    pub start: Option<DiffLine>,
    pub line: DiffLine,
}

/// A line of a diff, by its number on each side that has it. GitLab wants
/// both numbers of an unchanged line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLine {
    Added { new: u32 },
    Removed { old: u32 },
    Context { old: u32, new: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: ThreadId,
    pub place: ThreadPlace,
    /// The code it was written on, as a diff hunk that ends with it, when
    /// the server keeps it. It is there even once the lines are gone.
    pub hunk: Option<String>,
    pub resolution: Resolution,
    /// Whether the server keeps an answer under it. Where it does not, an
    /// answer is one more comment on the change, tied to nothing.
    pub takes_answers: bool,
    /// At least one, oldest first.
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadPlace {
    /// About the change as a whole.
    Change,
    Line(Anchor),
    /// On a file, or on lines the change no longer has (a later push).
    File {
        path: String,
        outdated: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The service does not resolve this one (a general comment).
    None,
    Open,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub author: User,
    /// Markdown.
    pub body: String,
    pub created_at: Option<i64>,
    pub web_url: Option<String>,
}

// ── CI ─────────────────────────────────────────────────────────────────

/// Every check of a commit and what they come to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    /// `None` when the commit has no checks.
    pub state: Option<CheckState>,
    pub checks: Vec<Check>,
}

impl CheckReport {
    /// Sums `checks` up: a failure outweighs one still running, which
    /// outweighs one waiting for someone; skipped ones count as passed.
    pub fn new(checks: Vec<Check>) -> Self {
        let rank = |state: CheckState| match state {
            CheckState::Failed => 4,
            CheckState::Running => 3,
            CheckState::Manual => 2,
            CheckState::Cancelled => 1,
            CheckState::Passed | CheckState::Skipped => 0,
        };
        let state = checks
            .iter()
            .filter(|check| check.importance == Importance::Required)
            .map(|check| check.state)
            .max_by_key(|state| rank(*state))
            .or_else(|| (!checks.is_empty()).then_some(CheckState::Passed))
            .map(|state| match state {
                CheckState::Skipped => CheckState::Passed,
                other => other,
            });
        Self { state, checks }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    pub importance: Importance,
    pub web_url: Option<String>,
    /// Set when gf can read its log or run it again.
    pub job: Option<JobId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    /// Queued or running.
    Running,
    Passed,
    Failed,
    Cancelled,
    Skipped,
    /// Waiting for someone to start or approve it.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Importance {
    Required,
    /// Its failure does not count (GitLab's `allow_failure`).
    Optional,
}

// ── What differs ───────────────────────────────────────────────────────

/// Features not every server has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    ResolveThreads,
    ToggleDraft,
    AutoMerge,
    RequestChanges,
    WithdrawApproval,
    JobLogs,
    RetryJobs,
}

impl Capability {
    pub const ALL: [Self; 7] = [
        Self::ResolveThreads,
        Self::ToggleDraft,
        Self::AutoMerge,
        Self::RequestChanges,
        Self::WithdrawApproval,
        Self::JobLogs,
        Self::RetryJobs,
    ];
}

/// What this server cannot do for this project, and why. Anything not
/// listed is supported.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Support {
    missing: Vec<(Capability, String)>,
}

impl Support {
    /// Everything works.
    pub fn full() -> Self {
        Self::default()
    }

    /// Without `capability`; `why` is shown next to the disabled control.
    #[must_use]
    pub fn without(mut self, capability: Capability, why: impl Into<String>) -> Self {
        self.missing.push((capability, why.into()));
        self
    }

    pub fn has(&self, capability: Capability) -> bool {
        self.why_not(capability).is_none()
    }

    /// Why `capability` is missing; `None` when it is there.
    pub fn why_not(&self, capability: Capability) -> Option<&str> {
        self.missing
            .iter()
            .find(|(missing, _)| *missing == capability)
            .map(|(_, why)| why.as_str())
    }
}

/// Something only this service does with a CI job, described so that a menu, a form and
/// the shared confirmation can offer it without knowing what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAction {
    pub id: ActionId,
    /// Lower case, as menu entries are (`run manual job`).
    pub label: String,
    /// What it results in, as a short phrase.
    pub hint: String,
    pub risk: Risk,
    pub fields: Vec<ActionField>,
}

/// Which confirmation an action needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// None: nothing is lost or changed for others.
    Safe,
    /// It changes something on the server.
    Change,
    /// It removes something.
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionField {
    /// The name the value is handed back under.
    pub key: &'static str,
    pub label: String,
    pub placeholder: String,
    pub required: bool,
}

/// The values of an action's fields, by [`ActionField::key`].
pub type ActionInputs = std::collections::BTreeMap<String, String>;

/// A page on the service's website.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebTarget {
    Project,
    Branch(String),
    Commit(String),
    File {
        /// A branch or, for a link that stays right, a commit.
        revision: String,
        path: String,
        /// First and last line.
        lines: Option<(u32, u32)>,
    },
    Change(ChangeNumber),
    /// The form for a new change.
    NewChange {
        head: String,
        base: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(state: CheckState, importance: Importance) -> Check {
        Check {
            name: "ci".into(),
            state,
            importance,
            web_url: None,
            job: None,
        }
    }

    #[test]
    fn the_worst_required_check_decides() {
        use CheckState::*;
        let state = |states: &[CheckState]| {
            CheckReport::new(
                states
                    .iter()
                    .map(|s| check(*s, Importance::Required))
                    .collect(),
            )
            .state
        };
        assert_eq!(state(&[]), None);
        assert_eq!(state(&[Passed, Running, Failed]), Some(Failed));
        assert_eq!(state(&[Passed, Manual, Running]), Some(Running));
        assert_eq!(state(&[Skipped, Passed]), Some(Passed));
        assert_eq!(state(&[Skipped]), Some(Passed));
    }

    #[test]
    fn an_optional_failure_does_not_count() {
        let report = CheckReport::new(vec![
            check(CheckState::Failed, Importance::Optional),
            check(CheckState::Passed, Importance::Required),
        ]);
        assert_eq!(report.state, Some(CheckState::Passed));
        let only = CheckReport::new(vec![check(CheckState::Failed, Importance::Optional)]);
        assert_eq!(only.state, Some(CheckState::Passed));
    }

    #[test]
    fn a_missing_capability_says_why() {
        let support = Support::full().without(Capability::AutoMerge, "turned off");
        assert_eq!(support.why_not(Capability::AutoMerge), Some("turned off"));
        assert!(support.has(Capability::ToggleDraft));
    }
}
