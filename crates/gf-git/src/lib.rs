//! Git backend for gf.
//!
//! - [`cli`]: runs the system `git` executable. Every write and every git
//!   subcommand goes through [`GitRunner`], so hooks, credential helpers, LFS
//!   and signing behave exactly as in the user's terminal.
//! - [`cli::parse`]: parsers for git's machine-readable output formats.
//! - [`backend`]: the git interface, one trait per area, and
//!   [`backend::CliBackend`], which implements all of them with the git CLI
//!   (implementations in [`ops`], next to each area's types).
//! - [`Repository`]: the per-repository facade the UI uses. `routes.rs`
//!   decides which backend serves each command (`docs/GIX_MIGRATION.md`).
//! - `backend::GixBackend` (feature `gix`): in-process reads through
//!   gitoxide, with the CLI as fallback (`GF_GIT_BACKEND=cli` turns it off).

pub mod backend;
pub mod cli;
pub mod conflict;
pub mod encoding;
pub mod graph;
pub mod merge3;
pub mod ops;
pub mod patch;
mod remote_tags;
mod repository;
mod routes;

pub use cli::parse::numstat::LineCounts;
pub use cli::{
    GIT_MESSAGE_LANGUAGE, GitCommand, GitOutput, GitRunner, LineLimit, Progress, RunOptions,
};
pub use ops::bisect::{BisectProgress, Verdict};
pub use ops::blame::BlameLine;
pub use ops::both_changed::{TreeAt, TreePair};
pub use ops::branch::{left_on, left_on_branch, switch_blockers};
pub use ops::commit::CommitOptions;
pub use ops::conflict::{ConflictDocument, Content, Side};
pub use ops::diff::{
    DIFF_LIMIT, DiffOptions, DiffTarget, FILE_PREVIEW_LIMIT, FileVersion, IMAGE_PREVIEW_LIMIT,
};
pub use ops::grep::{
    FILE_LIST_LIMIT, FileList, GREP_LIMIT, GREP_LINE_BYTES, GrepMatch, GrepQuery, GrepResult,
    IgnoredFiles,
};
pub use ops::incoming::{Brought, Incoming, IncomingBranch};
pub use ops::integrate::{Integration, MergeStyle};
pub use ops::lfs::LfsFile;
pub use ops::log::{COMMIT_SEARCH_LIMIT, HIDDEN_REFS, LogOrder, LogQuery};
pub use ops::merge_check::{BranchNow, MergeTry, Named, Taken};
pub use ops::rebase_interactive::{
    SquashPreview, TodoAction, TodoItem, melds_into_nothing, squash_plan, squash_range,
};
pub use ops::reflog::{ReflogEntry, ResetMode};
pub use ops::remote::remote_branch;
pub use ops::stash::StashOptions;
pub use ops::state::{RepoState, incoming_commit};
pub use ops::submodule::{Submodule, SubmoduleStatus};
pub use ops::sync::{CONFIGURED_PUSH_REWRITES, PullMode, PushOptions};
pub use ops::undo::{Capture, FileContent, Head, HeadMode, Scope, undo_history_file};
pub use ops::worktree::{
    BranchWork, INCLUDE_FILE, IncludedCopy, LastCommit, Worktree, WorktreeStatus,
};
pub use repository::{MainTree, Repository, common_dir_of};
pub use tokio_util::sync::CancellationToken;
