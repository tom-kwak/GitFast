//! Staging area: stage, unstage, discard, and applying partial patches.

use std::path::PathBuf;

use gf_core::Result;

use crate::backend::{CliBackend, IndexOps, LogOps};
use crate::cli::GitCommand;

/// Paths of submodules (gitlinks, mode 160000) in `git ls-files -s -z`
/// output: `<mode> <oid> <stage>\t<path>\0`.
fn parse_gitlinks(out: &[u8]) -> Vec<PathBuf> {
    out.split(|b| *b == 0)
        .filter_map(|rec| {
            let rec = std::str::from_utf8(rec).ok()?;
            let (meta, path) = rec.split_once('\t')?;
            meta.starts_with("160000 ").then(|| PathBuf::from(path))
        })
        .collect()
}

impl CliBackend {
    /// A command over the user's paths, taken as they are: `app/[id]` is
    /// that folder, not a glob that also matches `app/i`.
    fn on_paths<I, S>(
        &self,
        args: I,
        paths: impl IntoIterator<Item = impl AsRef<std::path::Path>>,
    ) -> GitCommand
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        self.command(args)
            .paths(paths)
            .env("GIT_LITERAL_PATHSPECS", "1")
    }

    /// The submodules (gitlinks) among `paths`, as the index has them.
    async fn gitlinks(&self, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        Ok(parse_gitlinks(
            &self
                .read(self.on_paths(["ls-files", "-s", "-z"], paths))
                .await?,
        ))
    }

    /// Checks out the commit the index records in these submodules and the
    /// ones nested in them.
    async fn update_submodules(&self, gitlinks: &[PathBuf]) -> Result<()> {
        if !gitlinks.is_empty() {
            self.exec(self.on_paths(
                ["submodule", "update", "--init", "--recursive", "--force"],
                gitlinks,
            ))
            .await?;
        }
        Ok(())
    }
}

impl IndexOps for CliBackend {
    async fn stage(&self, paths: &[PathBuf]) -> Result<()> {
        self.exec(self.on_paths(["add", "-A"], paths)).await?;
        Ok(())
    }

    async fn stage_all(&self) -> Result<()> {
        self.exec(self.command(["add", "-A"])).await?;
        Ok(())
    }

    async fn unstage(&self, paths: &[PathBuf]) -> Result<()> {
        let cmd = if self.head_exists().await? {
            self.on_paths(["restore", "--staged"], paths)
        } else {
            // Before the first commit there is no HEAD to restore from.
            self.on_paths(["rm", "--cached", "-r", "--quiet"], paths)
        };
        self.exec(cmd).await?;
        Ok(())
    }

    async fn unstage_all(&self) -> Result<()> {
        if self.head_exists().await? {
            self.exec(self.command(["reset", "--quiet"])).await?;
        } else {
            self.exec(self.command(["rm", "--cached", "-r", "--quiet", "."]))
                .await?;
        }
        Ok(())
    }

    async fn discard(&self, tracked: &[PathBuf], untracked: &[PathBuf]) -> Result<()> {
        // `git restore` (and reverse-applying a `Subproject commit` patch)
        // succeeds on a submodule but leaves it as it is: a submodule is
        // put back by checking out the commit the superproject records,
        // in it and in the submodules nested inside it.
        let gitlinks = self.gitlinks(tracked).await?;
        let files: Vec<&PathBuf> = tracked.iter().filter(|p| !gitlinks.contains(p)).collect();
        if !files.is_empty() {
            self.exec(self.on_paths(["restore", "--worktree"], files))
                .await?;
        }
        self.update_submodules(&gitlinks).await?;
        if !untracked.is_empty() {
            self.exec(self.on_paths(["clean", "-f", "-d"], untracked))
                .await?;
        }
        Ok(())
    }

    async fn discard_staged(&self, paths: &[PathBuf]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        if !self.head_exists().await? {
            // Before the first commit everything staged is new.
            self.exec(self.on_paths(["rm", "-r", "-f", "--quiet"], paths))
                .await?;
            return Ok(());
        }
        // A path HEAD lacks (added in the index) leaves both. A submodule's
        // index entry goes back to HEAD's commit, but its checkout stays:
        // that commit is checked out in it next.
        self.exec(self.on_paths(
            ["restore", "--source=HEAD", "--staged", "--worktree"],
            paths,
        ))
        .await?;
        self.update_submodules(&self.gitlinks(paths).await?).await
    }

    async fn apply_patch(&self, patch: String, cached: bool, reverse: bool) -> Result<()> {
        let mut cmd = self.command(["apply", "--recount", "--whitespace=nowarn"]);
        if cached {
            cmd = cmd.arg("--cached");
        }
        if reverse {
            cmd = cmd.arg("--reverse");
        }
        self.exec(cmd.arg("-").stdin(patch)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitlinks_are_found_by_mode() {
        let out = b"100644 0123456789abcdef0123456789abcdef01234567 0\tsrc/a b.rs\0\
160000 89abcdef0123456789abcdef0123456789abcdef 0\tvendor/lib\0";
        assert_eq!(parse_gitlinks(out), [PathBuf::from("vendor/lib")]);
        assert!(parse_gitlinks(b"").is_empty());
    }
}
