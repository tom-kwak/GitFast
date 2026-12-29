//! Bringing a pull or merge request's commits here: to show its diff, or
//! to work on it in a local branch.

use gf_core::model::Oid;
use gf_core::{GfError, Result};

use crate::backend::CliBackend;
use crate::cli::RunOptions;

/// A pull or merge request's commits, as its server tells them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    /// The remote of the project it is in.
    pub remote: String,
    /// The ref there with its head (`refs/pull/12/head`).
    pub head_ref: String,
    pub head: Oid,
    /// The branch it goes into.
    pub base_branch: String,
    /// A commit of that branch from before it was merged; `None`: its tip.
    pub base: Option<Oid>,
}

/// A local branch for a pull or merge request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingBranch {
    pub remote: String,
    /// The ref on `remote` to take (`refs/heads/topic`, `refs/pull/12/head`).
    pub source: String,
    /// The local branch's short name.
    pub branch: String,
}

/// What [`CliBackend::bring_branch`] did with the local branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brought {
    /// It has everything the server has, or is the user's own to keep.
    Ready,
    /// It has commits of its own and the server others: left as it was.
    Diverged,
}

impl CliBackend {
    /// Where the change starts (the merge base) and its head. Writes no ref
    /// but the remote-tracking ones, and not `FETCH_HEAD`, which says when
    /// the user last fetched.
    pub(crate) async fn incoming_range(&self, change: &Incoming) -> Result<(Oid, Oid)> {
        let remote = &change.remote;
        let opts = RunOptions::default;
        if !self.has_commit(&change.head).await {
            self.fetch_refs(remote, std::slice::from_ref(&change.head_ref), opts())
                .await?;
            if !self.has_commit(&change.head).await {
                return Err(GfError::Other(
                    "it changed on the server since it was read: refresh to see the new version"
                        .into(),
                ));
            }
        }
        let base_ref = format!("refs/heads/{}", change.base_branch);
        let tracking = format!("refs/remotes/{remote}/{}", change.base_branch);
        let base = match &change.base {
            Some(base) if self.has_commit(base).await => base.to_string(),
            Some(base) => {
                self.fetch_refs(remote, &[base_ref], opts()).await?;
                if !self.has_commit(base).await {
                    // The base branch was rewritten: ask for the commit itself.
                    self.fetch_refs(remote, &[base.to_string()], opts()).await?;
                }
                base.to_string()
            }
            None => {
                self.fetch_refs(remote, &[format!("+{base_ref}:{tracking}")], opts())
                    .await?;
                tracking
            }
        };
        let head = change.head.to_string();
        let args = ["merge-base", "--end-of-options", &base, &head];
        match self.line_in(self.cwd(), &args).await {
            Some(from) => Ok((from.parse()?, change.head.clone())),
            None => Err(GfError::Other(format!(
                "no common history with {} (a shallow clone?)",
                change.base_branch
            ))),
        }
    }

    /// Creates the branch where the source is and has it track that, so
    /// pull follows later pushes. One that exists only moves forward, or
    /// stays where it is ([`Brought::Diverged`]). A local branch of the same
    /// name as the source is always left as it is: it may hold work of the
    /// user's own.
    pub(crate) async fn bring_branch(
        &self,
        incoming: &IncomingBranch,
        opts: RunOptions,
    ) -> Result<Brought> {
        let IncomingBranch {
            remote,
            source,
            branch,
        } = incoming;
        let local = format!("refs/heads/{branch}");
        let exists = self
            .line_in(self.cwd(), &["rev-parse", "--verify", "-q", &local])
            .await
            .is_some();
        if exists {
            if *source == local {
                return Ok(Brought::Ready);
            }
            // Asked before the fetch: git's refusal to move the branch
            // cannot be told from other failures.
            if let Some(tip) = self.tip_on(remote, source, opts.clone()).await? {
                if !self.has_commit(&tip).await {
                    self.fetch_refs(remote, std::slice::from_ref(source), opts.clone())
                        .await?;
                }
                if self.contains(&local, tip.as_str()).await {
                    return Ok(Brought::Ready);
                }
                if !self.contains(tip.as_str(), &local).await {
                    return Ok(Brought::Diverged);
                }
            }
        }
        let mut refspecs = vec![format!("{source}:{local}")];
        if *source == local {
            refspecs.push(format!("+{source}:refs/remotes/{remote}/{branch}"));
        }
        self.fetch_refs(remote, &refspecs, opts).await?;
        if !exists {
            for (key, value) in [("remote", remote), ("merge", source)] {
                let key = format!("branch.{branch}.{key}");
                self.write_config(self.command(["config", &key, value]))
                    .await?;
            }
        }
        Ok(Brought::Ready)
    }

    /// The commit `reference` is at on the server; `None` when it is gone.
    async fn tip_on(&self, remote: &str, reference: &str, opts: RunOptions) -> Result<Option<Oid>> {
        let cmd = self
            .command(["ls-remote", "--end-of-options", remote, reference])
            .read_only();
        let out = self.exec_with(cmd, opts).await?;
        // The name is a pattern: longer refs that end in it are listed too.
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == reference)
            .map(|(id, _)| id.parse())
            .transpose()
    }

    /// Whether `commit` is in the history of `of`.
    async fn contains(&self, of: &str, commit: &str) -> bool {
        let args = ["merge-base", "--is-ancestor", commit, of];
        self.read_in(self.cwd(), &args).await.is_some()
    }

    async fn has_commit(&self, commit: &Oid) -> bool {
        let object = format!("{commit}^{{commit}}");
        self.line_in(self.cwd(), &["rev-parse", "--verify", "-q", &object])
            .await
            .is_some()
    }

    async fn fetch_refs(&self, remote: &str, refspecs: &[String], opts: RunOptions) -> Result<()> {
        let cmd = self
            .command(["fetch", "--no-tags", "--no-write-fetch-head", "--progress"])
            .args(["--end-of-options", remote])
            .args(refspecs);
        self.exec_with(cmd, opts).await?;
        Ok(())
    }
}
