//! The contract the app works against. It never learns which service, or
//! which kind of API, is behind it.

use std::fmt::Debug;
use std::pin::Pin;

use crate::HostingError;
use crate::model::*;

/// A pending answer. Boxed so [`Hosting`] can be a trait object; next to a
/// network round trip the allocation is nothing.
pub type Reply<'a, T> = Pin<Box<dyn Future<Output = Result<T, HostingError>> + Send + 'a>>;

/// A server seen by one account, without a project.
pub trait HostingAccount: Debug + Send + Sync {
    /// The token's user.
    fn me(&self) -> Reply<'_, User>;

    /// Repositories the account can clone, last used first. `search`
    /// narrows them by name.
    fn repositories<'a>(
        &'a self,
        search: Option<&'a str>,
        page: Option<&'a PageToken>,
    ) -> Reply<'a, Page<Repository>>;
}

/// One project on a hosting service.
///
/// Methods say what is wanted, not which endpoint does it: a provider may
/// need several requests, or another API, for one of them. What a server
/// cannot do is told by [`support`](Self::support) up front and fails as
/// [`HostingError::Unsupported`] when tried anyway.
pub trait Hosting: Debug + Send + Sync {
    fn terms(&self) -> Terms;

    /// What this server cannot do. Ask once per connection and keep it.
    fn support(&self) -> Reply<'_, Support>;

    fn web_url(&self, target: &WebTarget) -> String;

    /// The ref on the project's own remote holding a change's head, forks
    /// included (`refs/pull/12/head`).
    fn head_ref(&self, change: ChangeNumber) -> String;

    // ── The project ────────────────────────────────────────────────────
    fn repository(&self) -> Reply<'_, Repository>;
    /// All of them, every page read.
    fn labels(&self) -> Reply<'_, Vec<Label>>;
    /// Open milestones.
    fn milestones(&self) -> Reply<'_, Vec<Milestone>>;
    /// Who can be assigned or asked to review.
    fn people(&self) -> Reply<'_, Vec<User>>;

    // ── Changes ────────────────────────────────────────────────────────
    /// Last updated first.
    fn changes<'a>(
        &'a self,
        filter: &'a ChangeFilter,
        page: Option<&'a PageToken>,
    ) -> Reply<'a, Page<ChangeSummary>>;
    fn change(&self, change: ChangeNumber) -> Reply<'_, ChangeDetail>;
    /// Fails only when nothing was created.
    fn create_change<'a>(&'a self, new: &'a NewChange) -> Reply<'a, Done<ChangeNumber>>;
    /// Fails only when nothing was changed.
    fn edit_change<'a>(&'a self, change: ChangeNumber, edit: &'a ChangeEdit)
    -> Reply<'a, Done<()>>;
    /// Needs [`Capability::ToggleDraft`].
    fn set_draft(&self, change: ChangeNumber, state: DraftState) -> Reply<'_, ()>;

    // ── Merging ────────────────────────────────────────────────────────
    fn merge_options(&self) -> Reply<'_, MergeOptions>;
    fn merge<'a>(
        &'a self,
        change: ChangeNumber,
        spec: &'a MergeSpec,
    ) -> Reply<'a, Done<MergeOutcome>>;
    /// Merges once every requirement is met. Needs [`Capability::AutoMerge`].
    /// A part of `spec` the service cannot keep until then (GitHub: what
    /// happens to the branch) comes back as a problem.
    fn enable_auto_merge<'a>(
        &'a self,
        change: ChangeNumber,
        spec: &'a MergeSpec,
    ) -> Reply<'a, Done<()>>;
    /// Needs [`Capability::AutoMerge`].
    fn cancel_auto_merge(&self, change: ChangeNumber) -> Reply<'_, ()>;

    // ── Reviews ────────────────────────────────────────────────────────
    /// Every thread and general comment, oldest first.
    fn threads(&self, change: ChangeNumber) -> Reply<'_, Vec<Thread>>;
    /// A comment about the change as a whole.
    fn comment<'a>(&'a self, change: ChangeNumber, body: &'a str) -> Reply<'a, ()>;
    fn reply<'a>(
        &'a self,
        change: ChangeNumber,
        thread: &'a ThreadId,
        body: &'a str,
    ) -> Reply<'a, ()>;
    /// Fails only when nothing was sent. Never sends drafts the user
    /// started elsewhere.
    fn submit_review<'a>(
        &'a self,
        change: ChangeNumber,
        review: &'a NewReview,
    ) -> Reply<'a, Done<()>>;
    /// Takes the token's user's approval back. Needs
    /// [`Capability::WithdrawApproval`].
    fn withdraw_approval(&self, change: ChangeNumber) -> Reply<'_, ()>;
    /// Needs [`Capability::ResolveThreads`].
    fn resolve_thread<'a>(&'a self, change: ChangeNumber, thread: &'a ThreadId) -> Reply<'a, ()>;
    /// Needs [`Capability::ResolveThreads`].
    fn reopen_thread<'a>(&'a self, change: ChangeNumber, thread: &'a ThreadId) -> Reply<'a, ()>;

    // ── CI ─────────────────────────────────────────────────────────────
    fn checks<'a>(&'a self, sha: &'a str) -> Reply<'a, CheckReport>;
    /// The end of the log when it is long. Needs [`Capability::JobLogs`].
    fn job_log<'a>(&'a self, job: &'a JobId) -> Reply<'a, String>;
    /// Needs [`Capability::RetryJobs`].
    fn retry_job<'a>(&'a self, job: &'a JobId) -> Reply<'a, ()>;

    // ── Only on this service ───────────────────────────────────────────
    /// What else can be done with `target` right now.
    fn actions<'a>(&'a self, target: &'a ActionTarget) -> Reply<'a, Vec<HostAction>>;
    /// Returns what happened, to show the user.
    fn run_action<'a>(
        &'a self,
        target: &'a ActionTarget,
        action: &'a ActionId,
        inputs: &'a ActionInputs,
    ) -> Reply<'a, String>;
}
