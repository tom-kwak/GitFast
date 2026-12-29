//! Linked working trees (`git worktree`): the list, what each one is doing
//! right now ([`WorktreeStatus`]) and add / remove / lock / prune.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gf_core::model::{Oid, StatusEntry, StatusReport};
use gf_core::{GfError, Result};
use gix_imara_diff::{Algorithm, Diff, InternedInput};

use crate::backend::{CliBackend, WorktreeOps};
use crate::cli::parse::bytes_to_path;
use crate::cli::parse::status::parse_status;
use crate::ops::both_changed::TreePair;
use crate::{DIFF_LIMIT, RunOptions};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<Oid>,
    /// Short branch name; `None` when detached.
    pub branch: Option<String>,
    pub bare: bool,
    pub locked: bool,
    /// Its directory is gone; `prune` cleans it up.
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain` (blank-line separated records).
pub fn parse_worktrees(out: &[u8]) -> Result<Vec<Worktree>> {
    let text = String::from_utf8_lossy(out);
    let mut list = Vec::new();
    for record in text.split("\n\n").filter(|r| !r.trim().is_empty()) {
        let mut wt = Worktree {
            path: PathBuf::new(),
            head: None,
            branch: None,
            bare: false,
            locked: false,
            prunable: false,
        };
        for line in record.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => wt.path = PathBuf::from(value),
                "HEAD" => wt.head = value.parse().ok(),
                "branch" => wt.branch = Some(value.trim_start_matches("refs/heads/").to_owned()),
                "bare" => wt.bare = true,
                "locked" => wt.locked = true,
                "prunable" => wt.prunable = true,
                _ => {}
            }
        }
        if wt.path.as_os_str().is_empty() {
            return Err(GfError::parse("worktree list", record.to_owned()));
        }
        list.push(wt);
    }
    Ok(list)
}

/// What one working tree is doing: the summary on its card in the
/// worktrees view. Read in that tree's folder, so it sees its own HEAD,
/// index and files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeStatus {
    /// Files with staged changes.
    pub staged: usize,
    /// Tracked files with unstaged changes.
    pub unstaged: usize,
    /// Untracked files.
    pub untracked: usize,
    pub conflicts: usize,
    /// Upstream short name and how far HEAD is ahead of / behind it.
    pub upstream: Option<String>,
    /// See [`HeadInfo::upstream_gone`](gf_core::model::HeadInfo::upstream_gone).
    pub upstream_gone: bool,
    pub ahead: u32,
    pub behind: u32,
    /// The branch the work goes into: the one this branch was made from
    /// (see [`CliBackend::base_of`]), when there is one and HEAD is not on
    /// the default base itself.
    pub base: Option<String>,
    /// Nothing records where the branch came from: [`Self::base`] is the
    /// nearest of the usual branches, a guess the user can correct.
    pub base_guessed: bool,
    /// Commits on HEAD that the base does not have: the work done here.
    /// Merge commits are left out: bringing the base in is not work.
    pub ahead_of_base: u32,
    /// Commits on the base that HEAD does not have.
    pub behind_base: u32,
    /// Where HEAD left the base: comparing from here shows only the work
    /// done in this tree.
    pub merge_base: Option<Oid>,
    /// A commit the branch made itself (see [`made_here`]) is in the base:
    /// with nothing ahead, its work was merged. A branch that only took in
    /// the base (fast-forwards, rebases that carried nothing, resets) or
    /// whose commits were thrown away made nothing that got there.
    pub work_in_base: bool,
    /// Its commits are not in the base, but their changes are already
    /// present there: merged by squash, rebase or cherry-pick.
    pub squashed: bool,
    pub last_commit: Option<LastCommit>,
    /// Newest sampled modification time among the changed files.
    pub last_activity: Option<SystemTime>,
    /// Order-independent fingerprint of dirty paths and their status kinds.
    pub dirty_fingerprint: u64,
    /// Sorted paths changed by pending commits (both paths of a rename)
    /// or by uncommitted changes, including individual untracked files.
    /// `None` when the committed paths could not be read.
    pub touched: Option<Vec<PathBuf>>,
    /// Sorted paths of the uncommitted changes alone (both paths of a
    /// rename, individual untracked files): what a tree whose base is
    /// checked out here would collide with besides the base's commits.
    pub uncommitted: Vec<PathBuf>,
    /// HEAD is detached by a rebase or bisect: the branch it returns to and
    /// that branch's commit.
    pub held: Option<(String, Oid)>,
}

/// Sorted, unique paths of the uncommitted changes in `report`.
pub(crate) fn uncommitted_paths(report: &StatusReport) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for e in &report.entries {
        match e {
            StatusEntry::Ignored { .. } => {}
            StatusEntry::Changed {
                path, orig_path, ..
            } => {
                paths.push(path.clone());
                paths.extend(orig_path.clone());
            }
            other => paths.push(other.path().clone()),
        }
    }
    paths.sort_unstable();
    paths.dedup();
    paths
}

/// Joins pending commits and uncommitted changes into sorted, unique paths.
pub(crate) fn touched(report: &StatusReport, mut committed: Vec<PathBuf>) -> Vec<PathBuf> {
    committed.extend(uncommitted_paths(report));
    committed.sort_unstable();
    committed.dedup();
    committed
}

impl WorktreeStatus {
    /// Uncommitted entries of any kind.
    pub fn changed(&self) -> usize {
        self.staged + self.unstaged + self.untracked + self.conflicts
    }

    pub fn is_clean(&self) -> bool {
        self.changed() == 0
    }

    /// The branch had work of its own and all of it is in the base (merged,
    /// fast-forwarded, or squashed into it): the tree can go.
    pub fn merged(&self) -> bool {
        self.base.is_some() && ((self.ahead_of_base == 0 && self.work_in_base) || self.squashed)
    }

    /// Nothing here the base lacks: no commit of its own outside it, or
    /// only ones whose changes it has. Removing the branch loses nothing.
    pub fn all_in_base(&self) -> bool {
        self.ahead_of_base == 0 || self.squashed
    }
}

/// The work a branch holds of its own: the commits made on its own line
/// (first parents from its tip, merges left out) before that line meets
/// its base's line. A branch merged into its base keeps them: a merge puts
/// them on the base's second-parent side, not on its line. A fast-forward
/// puts them on the base's line, and then nothing is told apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchWork {
    /// The branch the work goes into (see [`CliBackend::base_of`]); `None`
    /// for a base branch itself (the default, `develop` …), or when no base
    /// shares a line with it: no work of its own to tell apart.
    pub base: Option<String>,
    /// Nothing records where the branch came from: [`Self::base`] is a
    /// guess.
    pub base_guessed: bool,
    /// The newest commit of the branch's line that is also on its base's
    /// line: the work is the commits after it. `None` exactly when
    /// [`Self::base`] is.
    pub meets: Option<Oid>,
}

impl BranchWork {
    /// What to walk, with `--first-parent --no-merges`, for the work of
    /// the branch `full` (its full ref name): a range that follows the ref,
    /// so a new commit on it shows on the next load.
    pub fn revision(&self, full: &str) -> String {
        match &self.meets {
            Some(meets) => format!("{meets}..{full}"),
            // Nothing of its own: an empty range.
            None => format!("{full}..{full}"),
        }
    }
}

/// The commit HEAD points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCommit {
    pub id: Oid,
    pub subject: String,
    /// Committer time, seconds since the epoch.
    pub time: i64,
}

/// Counts of a status report, without the ignored entries.
pub fn status_counts(report: &StatusReport) -> WorktreeStatus {
    let mut s = WorktreeStatus {
        upstream: report.head.upstream.clone(),
        upstream_gone: report.head.upstream_gone,
        ahead: report.head.ahead,
        behind: report.head.behind,
        uncommitted: uncommitted_paths(report),
        ..WorktreeStatus::default()
    };
    for e in &report.entries {
        match e {
            StatusEntry::Changed { .. } => {
                s.staged += usize::from(e.is_staged());
                s.unstaged += usize::from(e.has_unstaged_changes());
            }
            StatusEntry::Conflicted { .. } => s.conflicts += 1,
            StatusEntry::Untracked { .. } => s.untracked += 1,
            StatusEntry::Ignored { .. } => continue,
        }
        let mut hasher = DefaultHasher::new();
        e.hash(&mut hasher);
        // Backends can return entries in different orders. Addition also
        // keeps both entries of a staged deletion with an untracked replacement.
        s.dirty_fingerprint = s.dirty_fingerprint.wrapping_add(hasher.finish());
    }
    s
}

/// Parses `git log -1 --format=%H%x00%ct%x00%s`; `None` on an unborn branch.
pub fn parse_last_commit(out: &[u8]) -> Option<LastCommit> {
    let text = String::from_utf8_lossy(out);
    let mut parts = text.trim_end_matches('\n').splitn(3, '\0');
    Some(LastCommit {
        id: parts.next()?.parse().ok()?,
        time: parts.next()?.parse().ok()?,
        subject: parts.next().unwrap_or_default().to_owned(),
    })
}

/// Parses `git reflog show --format=%H%x00%gs`: `(new id, message)`,
/// newest first, without entries that have no message.
pub fn parse_reflog(out: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(out)
        .lines()
        .filter_map(|l| {
            let (id, message) = l.split_once('\0')?;
            (!message.is_empty()).then(|| (id.to_owned(), message.to_owned()))
        })
        .collect()
}

/// Only small text blobs are eligible for a line comparison during polling.
pub(crate) const SQUASH_TEXT_LIMIT: usize = 1024 * 1024;

/// Every topic hunk must replace the same ancestor range with the same lines.
/// An edit elsewhere in the target can shift the output line numbers.
/// Adjacent replacements can coalesce into a longer target hunk. Within
/// such a hunk, only compare offsets when both edits preserve line counts.
pub(crate) fn contains_text_changes(fork: &[u8], topic: &[u8], target: &[u8]) -> bool {
    if [fork, topic, target]
        .into_iter()
        .any(|blob| blob.contains(&0))
    {
        return false;
    }

    let mut input = InternedInput::new(fork, topic);
    let topic_diff = Diff::compute(Algorithm::Histogram, &input);
    let topic_lines = std::mem::take(&mut input.after);
    input.update_after(gix_imara_diff::sources::byte_lines(target));
    let target_diff = Diff::compute(Algorithm::Histogram, &input);
    let mut target_hunks = target_diff.hunks().peekable();

    topic_diff.hunks().all(|topic| {
        while target_hunks.peek().is_some_and(|hunk| {
            hunk.before.end < topic.before.end
                || (hunk.before.end == topic.before.start && hunk.before != topic.before)
        }) {
            target_hunks.next();
        }
        let Some(target) = target_hunks.peek() else {
            return false;
        };
        let lines = &topic_lines[topic.after.start as usize..topic.after.end as usize];
        if topic.before == target.before {
            let matches =
                lines == &input.after[target.after.start as usize..target.after.end as usize];
            target_hunks.next();
            return matches;
        }
        if target.before.start > topic.before.start
            || topic.before.is_empty()
            || topic.before.len() != topic.after.len()
            || target.before.len() != target.after.len()
        {
            return false;
        }
        let start = (target.after.start + topic.before.start - target.before.start) as usize;
        lines == &input.after[start..start + lines.len()]
    })
}

/// A path and, for text comparison, the two blob IDs of a regular file
/// whose mode did not change. Paths are kept as bytes for matching.
struct TreeChange<'a> {
    path: &'a [u8],
    blobs: Option<(&'a str, &'a str, &'a str)>,
}

/// `git diff --raw -z --no-abbrev --no-renames` emits a header and path per change.
fn tree_changes(output: &[u8]) -> Option<Vec<TreeChange<'_>>> {
    let mut changes = Vec::new();
    if output.is_empty() {
        return Some(changes);
    }
    let mut fields = output.strip_suffix(b"\0")?.split(|b| *b == 0);
    while let Some(header) = fields.next() {
        let path = fields.next()?;
        let mut header = std::str::from_utf8(header)
            .ok()?
            .strip_prefix(':')?
            .split_ascii_whitespace();
        let [old_mode, new_mode, old_id, new_id, status] = [
            header.next()?,
            header.next()?,
            header.next()?,
            header.next()?,
            header.next()?,
        ];
        let blobs =
            (status == "M" && old_mode == new_mode && matches!(old_mode, "100644" | "100755"))
                .then_some((old_mode, old_id, new_id));
        changes.push(TreeChange { path, blobs });
    }
    Some(changes)
}

/// Read one blob record from `git cat-file --batch`, whose payload can contain
/// newlines. A missing, oversized or malformed object cannot prove a match.
fn next_squash_blob<'a>(output: &mut &'a [u8], id: &str) -> Option<&'a [u8]> {
    let newline = output.iter().position(|b| *b == b'\n')?;
    let (header, payload) = output.split_at(newline);
    let payload = &payload[1..];
    let size: usize = std::str::from_utf8(header)
        .ok()?
        .strip_prefix(id)?
        .strip_prefix(" blob ")?
        .parse()
        .ok()?;
    if size > SQUASH_TEXT_LIMIT {
        return None;
    }
    let (blob, rest) = payload.split_at_checked(size)?;
    *output = rest.strip_prefix(b"\n")?;
    Some(blob)
}

/// Parses `git rev-list --left-right --count A...B`: (only in A, only in B).
pub fn parse_left_right(out: &[u8]) -> Option<(u32, u32)> {
    let text = String::from_utf8_lossy(out);
    let mut n = text.split_whitespace().map(str::parse);
    Some((n.next()?.ok()?, n.next()?.ok()?))
}

/// How many of the newest commits [`made_here`] lists are looked for in the
/// base: enough for any branch a tree is made for.
pub(crate) const MADE_HERE_CHECKED: usize = 64;

/// Commits a branch made itself, newest first, from its reflog (`(new id,
/// message)`, newest first): commits (with amends, merges it concluded),
/// cherry-picks, reverts, and the tip of a rebase that carried commits
/// onto its target. Fast-forwards, merges from the base, resets and
/// rebases that carried nothing only took in what was already there.
pub(crate) fn made_here(reflog: &[(String, String)]) -> impl Iterator<Item = &str> {
    reflog.iter().filter_map(|(to, message)| {
        let own = ["commit", "cherry-pick", "revert"]
            .iter()
            .any(|p| message.starts_with(p))
            || (message.starts_with("rebase")
                && message.contains("(finish)")
                && message
                    .rsplit_once(" onto ")
                    .is_some_and(|(_, onto)| onto.trim() != to));
        own.then_some(to.as_str())
    })
}

/// Branches work usually goes into, tried after the default base when
/// nothing records where a branch came from.
pub(crate) const USUAL_BASES: [&str; 6] =
    ["main", "master", "develop", "development", "dev", "trunk"];

/// The git config key gf keeps a branch's base under (`branch.<b>.gf-base`);
/// `git branch -d` drops it with the branch.
pub fn base_key(branch: &str) -> String {
    format!("branch.{branch}.gf-base")
}

/// The branch the oldest reflog entry of a branch says it was made from
/// (`branch: Created from develop`); `None` for HEAD or a commit id, which
/// do not tell.
pub fn parse_created_from(subject: &str) -> Option<&str> {
    let from = subject.trim().strip_prefix("branch: Created from ")?.trim();
    let is_id = from.len() >= 7 && from.chars().all(|c| c.is_ascii_hexdigit());
    (!from.is_empty() && from != "HEAD" && !from.starts_with("refs/tags/") && !is_id)
        .then_some(from)
}

/// Changed files whose modification time is read for
/// [`WorktreeStatus::last_activity`]; more are not worth the stat calls.
pub(crate) const ACTIVITY_SAMPLE: usize = 256;

impl CliBackend {
    /// Reads a command's stdout in `dir`, up to the byte limit used for
    /// diffs. A failed or truncated read yields no paths.
    pub(crate) async fn read_in(&self, dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
        self.read_command_in(dir, self.command(args.iter().copied()), DIFF_LIMIT)
            .await
    }

    pub(crate) async fn read_command_in(
        &self,
        dir: &Path,
        cmd: crate::GitCommand,
        limit: usize,
    ) -> Option<Vec<u8>> {
        let cmd = cmd.current_dir(dir).read_only().allow_failure();
        let opts = RunOptions {
            max_stdout: Some(limit),
            ..RunOptions::default()
        };
        let out = self.runner().run_with(&cmd, opts).await.ok()?;
        out.success().then_some(out.stdout)
    }

    async fn tree_diff(&self, path: &Path, from: &str, format: &str) -> Option<Vec<u8>> {
        self.read_in(
            path,
            &[
                "diff",
                format,
                "-z",
                "--no-abbrev",
                "--no-relative",
                "--no-renames",
                "--no-ext-diff",
                "--end-of-options",
                from,
                "HEAD",
            ],
        )
        .await
    }

    async fn squash_changes_present(
        &self,
        path: &Path,
        base: &str,
        topic: &[TreeChange<'_>],
    ) -> Option<bool> {
        let output = self.tree_diff(path, base, "--raw").await?;
        let target_to_topic: HashMap<_, _> = tree_changes(&output)?
            .into_iter()
            .map(|change| (change.path, change.blobs))
            .collect();
        for change in topic {
            let Some(target_change) = target_to_topic.get(change.path) else {
                continue;
            };
            let (Some((mode, fork, head)), Some((target_mode, target, compared_head))) =
                (change.blobs, *target_change)
            else {
                return Some(false);
            };
            if mode != target_mode || head != compared_head || fork == target {
                return Some(false);
            }
            let cmd = self
                .command(["cat-file", "--batch"])
                .stdin(format!("{fork}\n{head}\n{target}\n"));
            let output = self
                .read_command_in(path, cmd, 3 * (SQUASH_TEXT_LIMIT + 128))
                .await?;
            let mut output = output.as_slice();
            let fork = next_squash_blob(&mut output, fork)?;
            let head = next_squash_blob(&mut output, head)?;
            let target = next_squash_blob(&mut output, target)?;
            if !contains_text_changes(fork, head, target) {
                return Some(false);
            }
        }
        Some(true)
    }

    async fn committed_changes(
        &self,
        path: &Path,
        fork: &str,
        target: Option<&str>,
    ) -> (Option<Vec<PathBuf>>, bool) {
        let raw = self.tree_diff(path, fork, "--raw").await;
        let changes = raw.as_deref().and_then(tree_changes);
        let paths = match &changes {
            Some(changes) => Some(
                changes
                    .iter()
                    .map(|change| bytes_to_path(change.path))
                    .collect(),
            ),
            // Raw records are larger than names. Keep overlap and exact-match
            // checks available when only the names fit the output limit.
            None => self
                .tree_diff(path, fork, "--name-only")
                .await
                .as_deref()
                .map(crate::ops::log::parse_tree_paths),
        };
        let (target, paths) = match (target, paths) {
            (Some(target), Some(paths)) if !paths.is_empty() => (target, paths),
            (_, paths) => return (paths, false),
        };
        if let Some(changes) = changes
            && let Some(squashed) = self.squash_changes_present(path, target, &changes).await
        {
            return (Some(paths), squashed);
        }

        let squashed = self
            .tree_diff(path, target, "--name-only")
            .await
            .as_deref()
            .is_some_and(|output| {
                let differ: HashSet<_> = crate::ops::log::parse_tree_paths(output)
                    .into_iter()
                    .collect();
                paths.iter().all(|path| !differ.contains(path))
            });
        (Some(paths), squashed)
    }

    /// A command's first output line in `dir`, when git succeeds and it
    /// is not empty.
    pub(crate) async fn line_in(&self, dir: &Path, args: &[&str]) -> Option<String> {
        let out = self.read_in(dir, args).await?;
        let line = String::from_utf8_lossy(&out)
            .lines()
            .next()?
            .trim()
            .to_owned();
        (!line.is_empty()).then_some(line)
    }

    /// The local branch for `name` (`develop`, or `origin/develop` when a
    /// local `develop` exists); the remote branch itself when there is no
    /// local one; `None` when it is neither.
    async fn branch_named(&self, dir: &Path, name: &str) -> Option<String> {
        let exists = |full: String| async move {
            self.read_in(dir, &["rev-parse", "--verify", "-q", &full])
                .await
                .is_some()
        };
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        if exists(format!("refs/heads/{name}")).await {
            return Some(name.to_owned());
        }
        let remote = name.strip_prefix("refs/remotes/").unwrap_or(name);
        if !exists(format!("refs/remotes/{remote}")).await {
            return None;
        }
        if let Some((_, local)) = remote.split_once('/')
            && exists(format!("refs/heads/{local}")).await
        {
            return Some(local.to_owned());
        }
        Some(remote.to_owned())
    }

    /// The full name of the branch `name` (`x`, `origin/x`, or already in
    /// full), the local one first; `None` when it is no branch.
    async fn full_branch_name(&self, name: &str) -> Option<String> {
        if name.starts_with("refs/heads/") || name.starts_with("refs/remotes/") {
            return Some(name.to_owned());
        }
        for full in [format!("refs/heads/{name}"), format!("refs/remotes/{name}")] {
            let args = ["rev-parse", "--verify", "-q", &full];
            if self.read_in(self.cwd(), &args).await.is_some() {
                return Some(full);
            }
        }
        None
    }

    /// The commits on `rev`'s first-parent line, newest first (ids).
    /// An error when it cannot be read whole (failed, or past the read
    /// limit): a cut line would put the meeting point nowhere and show the
    /// whole branch as its work.
    async fn first_parent_line(&self, dir: &Path, rev: &str) -> Result<Vec<u8>> {
        let args = ["rev-list", "--first-parent", "--end-of-options", rev];
        self.read_in(dir, &args).await.ok_or_else(|| {
            GfError::parse(
                "branch line",
                format!("cannot read the first-parent line of {rev} whole"),
            )
        })
    }

    /// Where `tip`'s first-parent line meets `base`'s: how many of its
    /// commits come before, and the commit it meets. `None` when the lines
    /// never meet.
    ///
    /// Reads only what it needs, not both lines whole: the commits only
    /// `tip` has (its own work), then `base`'s line down to the next commit
    /// of `tip`'s, which is where they meet in the usual case. Only when
    /// that commit is reached from `base` through a merge and not on its
    /// line (the branch was merged in and went on) are the lines compared
    /// whole from there.
    async fn meets_line(&self, dir: &Path, tip: &str, base: &str) -> Result<Option<(usize, Oid)>> {
        let not_base = format!("^{base}");
        let own_args = [
            "rev-list",
            "--first-parent",
            "--end-of-options",
            tip,
            not_base.as_str(),
        ];
        let own = self.read_in(dir, &own_args).await.ok_or_else(|| {
            GfError::parse(
                "branch line",
                format!("cannot read the commits {tip} has and {base} has not"),
            )
        })?;
        let ahead = own.split(|b| *b == b'\n').filter(|l| !l.is_empty()).count();
        // The next commit on `tip`'s line: the first that `base` has.
        let skip = format!("--skip={ahead}");
        let next_args = [
            "rev-list",
            "--first-parent",
            "--max-count=1",
            skip.as_str(),
            "--end-of-options",
            tip,
        ];
        let Some(next) = self.line_in(dir, &next_args).await else {
            // Its line ended first: no history shared.
            return Ok(None);
        };
        let next_id: Oid = next
            .parse()
            .map_err(|_| GfError::parse("branch line", "not a commit id"))?;
        let base_args = ["rev-list", "--first-parent", "--end-of-options", base];
        let cmd = self.command(base_args).current_dir(dir).read_only();
        let opts = RunOptions {
            max_stdout: Some(DIFF_LIMIT),
            stop_at: Some(next.clone().into_bytes()),
            ..RunOptions::default()
        };
        let base_line = self
            .runner()
            .run_with(&cmd, opts)
            .await
            .map_err(|e| {
                GfError::parse(
                    "branch line",
                    format!("cannot read the first-parent line of {base}: {e}"),
                )
            })?
            .stdout;
        let on_base = |line: &[u8]| base_line.split(|b| *b == b'\n').any(|l| l == line);
        if on_base(next.as_bytes()) {
            return Ok(Some((ahead, next_id)));
        }
        // Reached through a merge only: `base_line` is its whole line; go
        // down `tip`'s from there to the first commit on it.
        let on_base: HashSet<&[u8]> = base_line
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .collect();
        let rest = self.first_parent_line(dir, &next).await?;
        let Some((at, line)) = rest
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .enumerate()
            .find(|(_, l)| on_base.contains(l))
        else {
            return Ok(None);
        };
        let id = std::str::from_utf8(line)
            .ok()
            .and_then(|l| l.parse().ok())
            .ok_or_else(|| GfError::parse("branch line", "not a commit id"))?;
        Ok(Some((ahead + at, id)))
    }

    /// The revision to measure a branch against for the base `name`: the
    /// same remote's copy for a remote branch when it has one, else `name`
    /// itself; `None` when neither exists.
    async fn base_rev(&self, dir: &Path, name: &str, remote: Option<&str>) -> Option<String> {
        let exists = |rev: String| async move {
            let commit = format!("{rev}^{{commit}}");
            self.line_in(dir, &["rev-parse", "--verify", "-q", &commit])
                .await
                .map(|_| rev)
        };
        if let Some(remote) = remote
            && let Some(theirs) = exists(format!("refs/remotes/{remote}/{name}")).await
        {
            return Some(theirs);
        }
        exists(name.to_owned()).await
    }

    /// The branch `branch` (at `tip`: `HEAD` in its own tree, or its full
    /// ref) was made from, and whether that is a guess:
    ///
    /// 1. the one recorded for it: `branch.<b>.gf-base` (set by gf when it
    ///    makes the branch, or by the user), else gh's `gh-merge-base`;
    /// 2. the one its creation names (`created`, the oldest reflog entry);
    /// 3. a guess: of the default and the usual branches, the one `tip` has
    ///    the fewest own commits against (then the fewest missing ones) —
    ///    where it most likely left. Last, the default itself.
    pub(crate) async fn base_of(
        &self,
        dir: &Path,
        branch: &str,
        tip: &str,
        created: Option<&str>,
        default: Option<&str>,
    ) -> (Option<String>, bool) {
        let (gf_key, gh_key) = (base_key(branch), format!("branch.{branch}.gh-merge-base"));
        let gf_args = ["config", "--get", gf_key.as_str()];
        let gh_args = ["config", "--get", gh_key.as_str()];
        let (gf, gh) = tokio::join!(self.line_in(dir, &gf_args), self.line_in(dir, &gh_args));
        if let Some(base) = gf.or(gh).filter(|b| b != branch) {
            return (Some(base), false);
        }
        if let Some(from) = created.and_then(parse_created_from)
            && let Some(base) = self.branch_named(dir, from).await
            && base != branch
        {
            return (Some(base), false);
        }
        let mut best: Option<((u32, u32), String)> = None;
        let mut tried: Vec<&str> = Vec::new();
        for name in default.into_iter().chain(USUAL_BASES) {
            if name == branch || tried.contains(&name) {
                continue;
            }
            tried.push(name);
            // The default may be a remote branch; the others are local.
            let rev = if Some(name) == default {
                name.to_owned()
            } else {
                format!("refs/heads/{name}")
            };
            let range = format!("{rev}...{tip}");
            let args = [
                "rev-list",
                "--left-right",
                "--count",
                "--end-of-options",
                &range,
            ];
            if let Some((behind, ahead)) = self
                .read_in(dir, &args)
                .await
                .as_deref()
                .and_then(parse_left_right)
                && best.as_ref().is_none_or(|(key, _)| (ahead, behind) < *key)
            {
                best = Some(((ahead, behind), name.to_owned()));
            }
        }
        (
            best.map(|(_, name)| name).or(default.map(str::to_owned)),
            true,
        )
    }
}

/// The file at a repository's root that lists, in `.gitignore` syntax, the
/// git-ignored files each new worktree gets a copy of (`.env` …). The same
/// file Claude Code, Conductor and `git-worktreeinclude` read.
pub const INCLUDE_FILE: &str = ".worktreeinclude";

/// What [`WorktreeOps::copy_included`] did. Paths are relative to the trees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IncludedCopy {
    /// The source tree has an [`INCLUDE_FILE`]; without one nothing is read.
    pub listed: bool,
    pub copied: Vec<PathBuf>,
    /// Already in the new tree: left as they are.
    pub kept: Vec<PathBuf>,
    /// With the reason.
    pub failed: Vec<(PathBuf, String)>,
}

impl IncludedCopy {
    /// The files that are there, one line each, for the command log.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .copied
            .iter()
            .map(|p| format!("copied {}", p.display()))
            .chain(
                self.kept
                    .iter()
                    .map(|p| format!("kept {}: already in the worktree", p.display())),
            )
            .collect();
        if lines.is_empty() && self.failed.is_empty() && self.listed {
            lines.push(format!("{INCLUDE_FILE} matched no ignored file"));
        }
        lines
    }

    /// The files that could not be copied, one line each with the reason.
    pub fn failure_lines(&self) -> Vec<String> {
        self.failed
            .iter()
            .map(|(p, e)| format!("could not copy {}: {e}", p.display()))
            .collect()
    }
}

/// Copies the files at `paths` (relative) from the tree at `source` into the
/// one at `dest`, making their folders. Only regular files, and never over
/// something already in `dest` or through a link on the way there.
pub fn copy_included(source: &Path, dest: &Path, paths: &[PathBuf]) -> IncludedCopy {
    let mut copy = IncludedCopy::default();
    for rel in paths {
        let from = source.join(rel);
        if !std::fs::symlink_metadata(&from).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let to = dest.join(rel);
        if std::fs::symlink_metadata(&to).is_ok() {
            copy.kept.push(rel.clone());
            continue;
        }
        // A linked folder in the new tree would put the file somewhere else.
        let linked = rel
            .ancestors()
            .skip(1)
            .filter(|a| !a.as_os_str().is_empty())
            .any(|a| std::fs::symlink_metadata(dest.join(a)).is_ok_and(|m| m.is_symlink()));
        if linked {
            copy.failed
                .push((rel.clone(), "a folder on the way is a link".into()));
            continue;
        }
        let made = to
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(&from, &to).map(drop));
        match made {
            Ok(()) => copy.copied.push(rel.clone()),
            Err(e) => copy.failed.push((rel.clone(), e.to_string())),
        }
    }
    copy
}

impl WorktreeOps for CliBackend {
    async fn worktrees(&self) -> Result<Vec<Worktree>> {
        parse_worktrees(
            &self
                .read(self.command(["worktree", "list", "--porcelain"]))
                .await?,
        )
    }

    async fn add_worktree(
        &self,
        path: &Path,
        branch: &str,
        new_branch: bool,
        start: Option<&str>,
    ) -> Result<()> {
        let mut cmd = self.command(["worktree", "add"]);
        if new_branch {
            cmd = cmd.args(["-b", branch]);
            // In full: git refuses a short name that a tag has too.
            let full = match start {
                Some(start) => self.full_branch_name(start).await,
                None => None,
            };
            // From `origin/develop` git would make that the upstream, and
            // pushes of the new branch would aim at develop.
            if full
                .as_deref()
                .is_some_and(|f| f.starts_with("refs/remotes/"))
            {
                cmd = cmd.arg("--no-track");
            }
            cmd = cmd.arg(path);
            if let Some(start) = full.as_deref().or(start) {
                cmd = cmd.arg(start);
            }
        } else {
            cmd = cmd.arg(path).arg(branch);
        }
        // Where a new branch starts is where its work goes back to: keep it,
        // since git's own record says only "Created from HEAD".
        let from = match (new_branch, start) {
            (false, _) => None,
            (true, Some(start)) => Some(start.to_owned()),
            (true, None) => {
                self.line_in(self.cwd(), &["symbolic-ref", "-q", "--short", "HEAD"])
                    .await
            }
        };
        let from = match from {
            Some(from) => self.branch_named(self.cwd(), &from).await,
            None => None,
        };
        self.exec(cmd).await?;
        if let Some(base) = from.filter(|f| f != branch) {
            let kept = self.set_branch_base(branch, Some(&base)).await;
            return kept.map_err(|e| GfError::BaseNotKept {
                base,
                why: e.to_string(),
            });
        }
        Ok(())
    }

    async fn set_branch_base(&self, branch: &str, base: Option<&str>) -> Result<()> {
        let key = base_key(branch);
        match base {
            Some(base) => {
                self.write_config(self.command(["config", &key, base]))
                    .await?;
            }
            // Nothing to unset is fine: back to guessing either way.
            None => {
                self.write_config(self.command(["config", "--unset", &key]).allow_failure())
                    .await?;
            }
        }
        Ok(())
    }

    async fn worktree_status(&self, path: &Path, base: Option<&str>) -> Result<WorktreeStatus> {
        let status_args = [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ];
        let log_args = ["log", "-1", "--format=%H%x00%ct%x00%s"];
        let (status, last) = tokio::join!(
            self.read_in(path, &status_args),
            self.read_in(path, &log_args)
        );
        let status = status.ok_or_else(|| {
            GfError::parse("worktree status", format!("cannot read {}", path.display()))
        })?;
        let report = parse_status(&status)?;
        let mut s = status_counts(&report);
        s.last_commit = last.as_deref().and_then(parse_last_commit);
        if report.head.branch.is_none()
            && let Some(dir) = self
                .line_in(path, &["rev-parse", "--absolute-git-dir"])
                .await
            && let Some(branch) = super::state::held_branch(Path::new(&dir))
        {
            let full = format!("refs/heads/{branch}");
            s.held = self
                .line_in(path, &["rev-parse", "--verify", "-q", &full])
                .await
                .and_then(|id| id.parse().ok())
                .map(|id| (branch, id));
        }
        // The branch's reflog, newest first: its creation is the last line.
        let reflog: Vec<(String, String)> = match report.head.branch.as_deref() {
            Some(branch) => {
                let full = format!("refs/heads/{branch}");
                let args = [
                    "reflog",
                    "show",
                    "--format=%H%x00%gs",
                    "--end-of-options",
                    &full,
                ];
                self.read_in(path, &args)
                    .await
                    .map_or_else(Vec::new, |o| parse_reflog(&o))
            }
            None => Vec::new(),
        };
        // The default base itself goes nowhere; nor does a tree without
        // commits.
        let on_default = base.is_some_and(|b| {
            report.head.branch.as_deref() == Some(b) || report.head.upstream.as_deref() == Some(b)
        });
        let (tree_base, guessed) = match report.head.branch.as_deref() {
            _ if on_default || s.last_commit.is_none() => (None, false),
            Some(branch) => {
                let created = reflog.last().map(|(_, m)| m.as_str());
                self.base_of(path, branch, "HEAD", created, base).await
            }
            None => (base.map(str::to_owned), true),
        };
        if let Some(base) = tree_base {
            let range = format!("{base}...HEAD");
            let count = [
                "rev-list",
                "--left-right",
                "--count",
                "--end-of-options",
                &range,
            ];
            let fork = ["merge-base", "--end-of-options", &base, "HEAD"];
            let (count, fork) = tokio::join!(self.read_in(path, &count), self.read_in(path, &fork));
            if let Some((behind, ahead)) = count.as_deref().and_then(parse_left_right) {
                s.behind_base = behind;
                s.ahead_of_base = ahead;
                if ahead > 0 {
                    // Without the merges that brought the base in.
                    let range = format!("{base}..HEAD");
                    let args = [
                        "rev-list",
                        "--count",
                        "--no-merges",
                        "--end-of-options",
                        &range,
                    ];
                    if let Some(n) = self.line_in(path, &args).await.and_then(|l| l.parse().ok()) {
                        s.ahead_of_base = n;
                    }
                }
                s.merge_base = fork.and_then(|o| String::from_utf8_lossy(&o).trim().parse().ok());
                if s.ahead_of_base == 0 {
                    for id in made_here(&reflog).take(MADE_HERE_CHECKED) {
                        let args = ["merge-base", "--is-ancestor", id, &base];
                        if self.read_in(path, &args).await.is_some() {
                            s.work_in_base = true;
                            break;
                        }
                    }
                }
                s.base = Some(base);
                s.base_guessed = guessed;
            }
        }
        let target = s.base.as_deref().filter(|_| s.behind_base > 0);
        let (committed, squashed) = match (&s.merge_base, s.ahead_of_base) {
            (Some(fork), 1..) => self.committed_changes(path, fork.as_str(), target).await,
            _ => (Some(Vec::new()), false),
        };
        s.squashed = squashed;
        s.touched = committed.map(|paths| {
            let committed = if s.squashed { Vec::new() } else { paths };
            touched(&report, committed)
        });
        let mut newest = None;
        for e in report
            .entries
            .iter()
            .filter(|e| !matches!(e, StatusEntry::Ignored { .. }))
            .take(ACTIVITY_SAMPLE)
        {
            if let Ok(t) = tokio::fs::symlink_metadata(path.join(e.path()))
                .await
                .and_then(|m| m.modified())
            {
                newest = newest.max(Some(t));
            }
        }
        s.last_activity = newest;
        Ok(s)
    }

    async fn pull_rebases(&self, path: &Path, branch: &str) -> Result<bool> {
        let key = format!("branch.{branch}.rebase");
        let value = match self.line_in(path, &["config", "--get", &key]).await {
            Some(v) => Some(v),
            None => {
                self.line_in(path, &["config", "--get", "pull.rebase"])
                    .await
            }
        };
        Ok(value.as_deref().is_some_and(rebases))
    }

    async fn branch_work(&self, full: &str) -> Result<Option<BranchWork>> {
        let cwd = self.cwd().to_path_buf();
        let (short, remote) = if let Some(short) = full.strip_prefix("refs/heads/") {
            (short, None)
        } else if let Some((remote, short)) = full
            .strip_prefix("refs/remotes/")
            .and_then(|r| r.split_once('/'))
        {
            (short, Some(remote))
        } else {
            return Ok(None);
        };
        let commit = format!("{full}^{{commit}}");
        if self
            .line_in(&cwd, &["rev-parse", "--verify", "-q", &commit])
            .await
            .is_none()
        {
            return Ok(None);
        }
        let none = BranchWork {
            base: None,
            base_guessed: false,
            meets: None,
        };
        let default = self.default_base().await?;
        // A base branch (or its remote copy) has no work of its own: what
        // it holds came in from the branches made from it.
        let remote_name = remote.map(|r| format!("{r}/{short}"));
        let is_default = default
            .as_deref()
            .is_some_and(|d| d == short || Some(d) == remote_name.as_deref());
        // A branch recorded as another's base is not one of these: a
        // stacked branch has work of its own.
        if is_default || USUAL_BASES.contains(&short) {
            return Ok(Some(none));
        }
        let created = if remote.is_none() {
            let reflog_args = [
                "reflog",
                "show",
                "--format=%H%x00%gs",
                "--end-of-options",
                full,
            ];
            let reflog = self
                .read_in(&cwd, &reflog_args)
                .await
                .map_or_else(Vec::new, |o| parse_reflog(&o));
            reflog.last().map(|(_, m)| m.clone())
        } else {
            None
        };
        let (base, base_guessed) = self
            .base_of(&cwd, short, full, created.as_deref(), default.as_deref())
            .await;
        let Some(base) = base else {
            return Ok(Some(none));
        };
        // A recorded or named base is the one; a guess is the base whose
        // line the branch's meets soonest. Counting commits ahead / behind
        // cannot tell a merged branch's bases apart (none ahead of either),
        // and the wrong one shows the other's commits as the branch's.
        let mut candidates = vec![base.clone()];
        if base_guessed {
            for name in default.iter().map(String::as_str).chain(USUAL_BASES) {
                let theirs = remote.map(|r| format!("{r}/{short}"));
                if name != short
                    && Some(name) != theirs.as_deref()
                    && !candidates.iter().any(|c| c == name)
                {
                    candidates.push(name.to_owned());
                }
            }
        }
        // Measured side by side; the results are taken in the candidates'
        // order.
        let mut measures = tokio::task::JoinSet::new();
        for (i, name) in candidates.into_iter().enumerate() {
            let (me, cwd, full) = (self.clone(), cwd.clone(), full.to_owned());
            let remote = remote.map(str::to_owned);
            measures.spawn(async move {
                // Gone (a deleted base still recorded): not one to measure by.
                let Some(rev) = me.base_rev(&cwd, &name, remote.as_deref()).await else {
                    return (i, name, Ok(None));
                };
                let meets = me.meets_line(&cwd, &full, &rev).await;
                (i, name, meets)
            });
        }
        let mut measured = Vec::new();
        while let Some(done) = measures.join_next().await {
            measured.push(done.map_err(|e| GfError::Other(e.to_string()))?);
        }
        measured.sort_by_key(|(i, ..)| *i);
        let mut best: Option<(usize, String, Oid)> = None;
        for (_, name, meets) in measured {
            let Some((at, meets)) = meets? else {
                continue;
            };
            // Sooner wins; ties keep the earlier (base_of's pick, then the
            // default).
            if best.as_ref().is_none_or(|(d, ..)| at < *d) {
                best = Some((at, name, meets));
            }
        }
        // No base to tell its work from (none left, or no history shared):
        // nothing of its own, not all of it.
        let Some((_, base, meets)) = best else {
            return Ok(Some(none));
        };
        Ok(Some(BranchWork {
            base: Some(base),
            base_guessed,
            meets: Some(meets),
        }))
    }

    async fn changed_between(&self, from: &Oid, to: &Oid) -> Result<Vec<PathBuf>> {
        let args = [
            "diff",
            "--name-only",
            "-z",
            "--no-relative",
            "--no-renames",
            "--no-ext-diff",
            "--end-of-options",
            from.as_str(),
            to.as_str(),
        ];
        let out = self
            .read_in(self.cwd(), &args)
            .await
            .ok_or_else(|| GfError::parse("changed paths", format!("cannot diff {from} {to}")))?;
        let mut paths = crate::ops::log::parse_tree_paths(&out);
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }

    async fn both_changed(&self, pairs: &[TreePair]) -> Result<Vec<Vec<PathBuf>>> {
        self.both_changed_cli(pairs).await
    }

    async fn default_base(&self) -> Result<Option<String>> {
        let cwd = self.cwd().to_path_buf();
        let exists = |name: String| {
            let cwd = cwd.clone();
            async move {
                let full = format!("refs/heads/{name}");
                self.read_in(&cwd, &["rev-parse", "--verify", "-q", &full])
                    .await
                    .map(|_| name)
            }
        };
        if let Some(remote_head) = self
            .read_in(
                &cwd,
                &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"],
            )
            .await
        {
            let remote_head = String::from_utf8_lossy(&remote_head).trim().to_owned();
            if let Some((_, short)) = remote_head.split_once('/')
                && let Some(local) = exists(short.to_owned()).await
            {
                return Ok(Some(local));
            }
            if !remote_head.is_empty() {
                return Ok(Some(remote_head));
            }
        }
        for name in ["main", "master"] {
            if let Some(local) = exists(name.to_owned()).await {
                return Ok(Some(local));
            }
        }
        Ok(None)
    }

    async fn lock_worktree(&self, path: &Path, locked: bool) -> Result<()> {
        let verb = if locked { "lock" } else { "unlock" };
        self.exec(self.command(["worktree", verb]).arg(path))
            .await?;
        Ok(())
    }

    async fn remove_worktree(&self, path: &Path, force: bool) -> Result<()> {
        let mut cmd = self.command(["worktree", "remove"]);
        if force {
            cmd = cmd.arg("--force");
        }
        self.exec(cmd.arg(path)).await?;
        Ok(())
    }

    async fn prune_worktrees(&self) -> Result<()> {
        self.exec(self.command(["worktree", "prune"])).await?;
        Ok(())
    }

    async fn copy_included(&self, dest: &Path) -> Result<IncludedCopy> {
        let source = self.cwd().to_path_buf();
        let include = source.join(INCLUDE_FILE);
        if !tokio::fs::metadata(&include)
            .await
            .is_ok_and(|m| m.is_file())
        {
            return Ok(IncludedCopy::default());
        }
        let started = std::time::Instant::now();
        // git's own matcher reads the patterns: the untracked files they
        // select…
        let mut exclude_from = std::ffi::OsString::from("--exclude-from=");
        exclude_from.push(&include);
        let selected = self
            .read(
                self.command(["ls-files", "-z", "--others", "--ignored"])
                    .arg(exclude_from),
            )
            .await?;
        // …that git ignores too, so a pattern never copies a file meant to
        // be committed.
        let paths = if selected.is_empty() {
            Vec::new()
        } else {
            let cmd = self
                .command(["check-ignore", "-z", "--stdin"])
                .stdin(selected)
                .read_only()
                .allow_failure();
            let out = self.runner().run(&cmd).await?;
            match out.exit_code {
                Some(0) => crate::ops::log::parse_tree_paths(&out.stdout),
                // None of them is ignored.
                Some(1) => Vec::new(),
                _ => {
                    return Err(GfError::Other(format!(
                        "git check-ignore: {}",
                        out.stderr.trim()
                    )));
                }
            }
        };
        let to = dest.to_path_buf();
        let mut copy = tokio::task::spawn_blocking(move || copy_included(&source, &to, &paths))
            .await
            .map_err(|e| GfError::Other(format!("copying {INCLUDE_FILE} files: {e}")))?;
        copy.listed = true;
        // Two entries, so the files that are there do not read as errors
        // next to the ones that failed.
        let argv = || vec!["gf".into(), INCLUDE_FILE.into(), dest.display().to_string()];
        let (lines, failures) = (copy.lines(), copy.failure_lines());
        if !lines.is_empty() {
            self.runner().report_in_process(
                Some(self.handle().id),
                argv(),
                &lines,
                0,
                started.elapsed(),
            );
        }
        if !failures.is_empty() {
            self.runner().report_in_process(
                Some(self.handle().id),
                argv(),
                &failures,
                1,
                started.elapsed(),
            );
        }
        Ok(copy)
    }
}

/// A `pull.rebase` / `branch.<b>.rebase` value asks for a rebase: any but
/// git's false (`false`, `no`, `off`, `0`).
pub(crate) fn rebases(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "false" | "no" | "off" | "0" | ""
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn included_files_are_copied_once_and_never_over_others() {
        use super::copy_included;
        use std::path::PathBuf;
        let source = tempfile::tempdir().expect("source");
        let dest = tempfile::tempdir().expect("dest");
        let write = |root: &std::path::Path, rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, text).expect("write");
        };
        write(source.path(), ".env", "A=1\n");
        write(source.path(), "config/local/db.toml", "url = 1\n");
        write(source.path(), "taken", "mine\n");
        write(dest.path(), "taken", "theirs\n");
        std::fs::create_dir_all(source.path().join("a-folder")).expect("folder");
        let paths: Vec<PathBuf> = [".env", "config/local/db.toml", "taken", "gone", "a-folder"]
            .into_iter()
            .map(PathBuf::from)
            .collect();

        let copy = copy_included(source.path(), dest.path(), &paths);
        assert_eq!(
            copy.copied,
            vec![PathBuf::from(".env"), PathBuf::from("config/local/db.toml")]
        );
        assert_eq!(copy.kept, vec![PathBuf::from("taken")]);
        assert!(copy.failed.is_empty());
        let read = |rel: &str| std::fs::read_to_string(dest.path().join(rel)).expect("read");
        assert_eq!(read("config/local/db.toml"), "url = 1\n");
        assert_eq!(read("taken"), "theirs\n", "never copied over");

        // Again: everything is there already.
        let again = copy_included(source.path(), dest.path(), &paths);
        assert!(again.copied.is_empty());
        assert_eq!(again.kept.len(), 3);
    }

    #[test]
    fn included_copy_lines_say_what_happened() {
        use super::IncludedCopy;
        let copy = IncludedCopy {
            listed: true,
            copied: vec![".env".into()],
            kept: vec!["b".into()],
            failed: vec![("c".into(), "denied".into())],
        };
        assert_eq!(
            copy.lines(),
            vec!["copied .env", "kept b: already in the worktree"]
        );
        assert_eq!(copy.failure_lines(), vec!["could not copy c: denied"]);
        let only_failed = IncludedCopy {
            listed: true,
            failed: vec![("c".into(), "denied".into())],
            ..IncludedCopy::default()
        };
        assert!(only_failed.lines().is_empty(), "not 'matched nothing'");
        let none = IncludedCopy {
            listed: true,
            ..IncludedCopy::default()
        };
        assert_eq!(
            none.lines(),
            vec![".worktreeinclude matched no ignored file"]
        );
        assert!(IncludedCopy::default().lines().is_empty());
    }

    #[test]
    fn touched_joins_commits_and_changes_without_a_file_count_limit() {
        use gf_core::model::{StatusEntry, StatusReport};
        use std::path::PathBuf;
        let report = StatusReport {
            entries: vec![
                StatusEntry::Untracked {
                    path: "new/file".into(),
                },
                StatusEntry::Ignored {
                    path: "target/".into(),
                },
            ],
            ..StatusReport::default()
        };
        let committed = vec![PathBuf::from("b.rs"), PathBuf::from("a.rs")];
        assert_eq!(
            super::touched(&report, committed),
            vec![
                PathBuf::from("a.rs"),
                PathBuf::from("b.rs"),
                PathBuf::from("new/file")
            ]
        );
        let many = (0..2001).map(|i| PathBuf::from(format!("f{i}"))).collect();
        assert_eq!(super::touched(&report, many).len(), 2002);
    }

    #[test]
    fn pull_rebase_values_read_like_git() {
        for v in [
            "true",
            "merges",
            "interactive",
            "i",
            "m",
            "yes",
            "1",
            "TRUE",
        ] {
            assert!(super::rebases(v), "{v}");
        }
        for v in ["false", "no", "off", "0", " False "] {
            assert!(!super::rebases(v), "{v}");
        }
    }

    use super::*;

    #[test]
    fn parses_porcelain_records() {
        let id = "a".repeat(40);
        let out = format!(
            "worktree /repo\nHEAD {id}\nbranch refs/heads/main\n\n\
             worktree /repo-wt\nHEAD {id}\ndetached\nlocked reason\n\n\
             worktree /gone\nHEAD {id}\nbranch refs/heads/old\nprunable gitdir file points to non-existent location\n"
        );
        let w = parse_worktrees(out.as_bytes()).expect("parse");
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert!(w[1].branch.is_none() && w[1].locked);
        assert!(w[2].prunable);
    }

    #[test]
    fn reads_where_a_branch_was_made_from() {
        assert_eq!(
            parse_created_from("branch: Created from develop"),
            Some("develop")
        );
        assert_eq!(
            parse_created_from("branch: Created from origin/main\n"),
            Some("origin/main")
        );
        assert_eq!(parse_created_from("branch: Created from HEAD"), None);
        assert_eq!(parse_created_from("branch: Created from 2bd778b"), None);
        assert_eq!(parse_created_from("commit: fix"), None);
        assert_eq!(base_key("feature/x"), "branch.feature/x.gf-base");
    }

    #[test]
    fn parses_the_last_commit_and_left_right_counts() {
        let id = "b".repeat(40);
        let c = parse_last_commit(format!("{id}\x001700000000\x00fix: a\x00b\n").as_bytes())
            .expect("commit");
        assert_eq!(c.time, 1_700_000_000);
        assert_eq!(c.subject, "fix: a\0b", "the subject keeps what follows");
        assert!(parse_last_commit(b"").is_none(), "unborn branch");
        assert_eq!(parse_left_right(b"3\t5\n"), Some((3, 5)));
        assert_eq!(parse_left_right(b""), None);
    }

    #[test]
    fn dirty_fingerprint_tracks_paths_and_status_kinds_in_any_order() {
        use gf_core::model::ChangeKind::{Deleted, Modified, Unmodified};

        let entry = |path: &str, index, worktree| StatusEntry::Changed {
            path: path.into(),
            orig_path: None,
            index,
            worktree,
        };
        let untracked = StatusEntry::Untracked {
            path: "replacement".into(),
        };
        let deleted = entry("replacement", Deleted, Unmodified);
        let modified = entry("edited", Unmodified, Modified);
        let fingerprint = |entries| {
            status_counts(&StatusReport {
                entries,
                ..StatusReport::default()
            })
            .dirty_fingerprint
        };
        let initial = fingerprint(vec![deleted.clone(), modified.clone(), untracked.clone()]);
        assert_eq!(
            initial,
            fingerprint(vec![
                untracked.clone(),
                modified,
                StatusEntry::Ignored {
                    path: "ignored".into()
                },
                deleted.clone(),
            ])
        );
        assert_ne!(
            initial,
            fingerprint(vec![
                deleted.clone(),
                entry("another", Unmodified, Modified),
                untracked.clone(),
            ])
        );
        assert_ne!(
            initial,
            fingerprint(vec![
                deleted,
                entry("edited", Modified, Unmodified),
                untracked
            ])
        );
    }

    #[test]
    fn counts_status_entries_and_merged() {
        use gf_core::model::{ChangeKind, ConflictKind, HeadInfo};
        let changed = |index, worktree| StatusEntry::Changed {
            path: "f".into(),
            orig_path: None,
            index,
            worktree,
        };
        let report = StatusReport {
            head: HeadInfo {
                ahead: 2,
                ..HeadInfo::default()
            },
            entries: vec![
                changed(ChangeKind::Modified, ChangeKind::Modified),
                changed(ChangeKind::Unmodified, ChangeKind::Modified),
                StatusEntry::Untracked { path: "u".into() },
                StatusEntry::Ignored { path: "i".into() },
                StatusEntry::Conflicted {
                    path: "c".into(),
                    kind: ConflictKind::BothModified,
                },
            ],
        };
        let mut s = status_counts(&report);
        assert_eq!(
            (s.staged, s.unstaged, s.untracked, s.conflicts),
            (1, 2, 1, 1)
        );
        assert_eq!(s.changed(), 5);
        assert_eq!(s.ahead, 2);
        assert!(!s.merged(), "no base");
        s.base = Some("main".into());
        s.behind_base = 1;
        assert!(!s.merged(), "a fresh branch the base moved past");
        s.work_in_base = true;
        assert!(s.merged());
        s.behind_base = 0;
        assert!(s.merged(), "fast-forwarded into the base");
        s.ahead_of_base = 1;
        assert!(!s.merged(), "work not in main yet");
        assert!(!s.all_in_base());
        s.squashed = true;
        assert!(s.merged() && s.all_in_base(), "squashed into main");
    }

    #[test]
    fn made_here_keeps_commits_and_rebases_that_carried_work() {
        let log = super::parse_reflog(
            b"a1\0merge main: Fast-forward\n\
              a2\0rebase (finish): refs/heads/t onto a2\n\
              a3\0rebase -i (finish): refs/heads/t onto b9\n\
              a4\0reset: moving to main\n\
              a5\0commit (amend): w\n\
              a6\0cherry-pick: x\n\
              a7\0revert: y\n\
              a8\0merge main: Merge made by the 'ort' strategy.\n\
              a9\0gf: undo\n\
              b0\0\n\
              b1\0commit: w\n\
              b2\0branch: Created from main\n",
        );
        assert_eq!(log.len(), 11, "the entry without a message is dropped");
        assert_eq!(
            log.last().map(|(_, m)| m.as_str()),
            Some("branch: Created from main")
        );
        let own: Vec<&str> = super::made_here(&log).collect();
        assert_eq!(own, ["a3", "a5", "a6", "a7", "b1"]);
    }

    #[test]
    fn squash_text_requires_the_same_changes_at_the_same_ancestor_lines() {
        use super::contains_text_changes;
        let fork = b"before\nfirst\nkeep\nsecond\nlast\n";
        let topic = b"before\nFIRST\nkeep\nSECOND\nlast\n";
        assert!(contains_text_changes(
            fork,
            topic,
            b"extra\nbefore\nFIRST\nkeep\nSECOND\nlast\n"
        ));
        assert!(!contains_text_changes(
            fork,
            topic,
            b"before\nFIRST\nkeep\nsecond\nlast\n"
        ));
        assert!(!contains_text_changes(
            fork,
            topic,
            b"before\nfirst\nkeep\nSECOND\nFIRST\n"
        ));
        assert!(contains_text_changes(
            fork,
            topic,
            b"extra\nbefore\nFIRST\nKEEP\nSECOND\nlast\n"
        ));
        assert!(!contains_text_changes(
            fork,
            topic,
            b"before\nKEEP\nFIRST\nSECOND\nlast\n"
        ));
        assert!(!contains_text_changes(
            fork,
            topic,
            b"before\nFIRST\nEXTRA\nKEEP\nSECOND\nlast\n"
        ));
        assert!(!contains_text_changes(b"a\0", b"b\0", b"b\0c"));
    }
}
