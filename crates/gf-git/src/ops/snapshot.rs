//! Snapshots of a working tree as a git tree object, for showing what
//! changed between two moments (an AI agent's turn: from its prompt to its
//! answer) with an ordinary `git diff <tree> <tree>`.
//!
//! The snapshot is what `git add -A && git write-tree` would record, built
//! in a temporary copy of the tree's index (`GIT_INDEX_FILE`), so the
//! user's index, HEAD and files are never touched. Copying the index keeps
//! its stat cache, so only files changed since the last `git add` / status
//! are hashed. The blobs written are unreferenced and go with `git gc`
//! like any other loose object (`gc.pruneExpire`, two weeks by default).
//!
//! Untracked files are included, as an agent's new files are part of its
//! work; ignored ones are not. When untracked files are many or large (a
//! build output nobody ignored), no snapshot is taken rather than hashing
//! them all into the repository.

use std::path::{Path, PathBuf};

use gf_core::model::Oid;
use gf_core::{GfError, Result};

use crate::backend::CliBackend;
use crate::ops::undo::{MAX_SAVED_BYTES, MAX_SAVED_FILES};

impl CliBackend {
    /// The working tree at `dir` as a tree object; `None` when its
    /// untracked files are past [`MAX_SAVED_FILES`] / [`MAX_SAVED_BYTES`].
    pub(crate) async fn snapshot_tree(&self, dir: &Path) -> Result<Option<Oid>> {
        let read = |args: &[&str]| self.command(args.iter().copied()).current_dir(dir);
        let untracked = self
            .runner()
            .run(&read(&["ls-files", "--others", "--exclude-standard", "-z"]).read_only())
            .await?
            .stdout;
        if !untracked_fit(dir, &untracked) {
            return Ok(None);
        }
        let index = self
            .runner()
            .run(&read(&["rev-parse", "--path-format=absolute", "--git-path", "index"]).read_only())
            .await?
            .stdout_str();
        let index = PathBuf::from(index.trim());
        let temp = tempfile::Builder::new()
            .prefix("gf-snapshot-")
            .tempfile()
            .map_err(|e| GfError::parse("snapshot", e.to_string()))?;
        let temp_path = temp.path().to_owned();
        if tokio::fs::copy(&index, &temp_path).await.is_err() {
            // No index yet (nothing ever added): git starts an empty one,
            // but not from an empty file.
            let _ = tokio::fs::remove_file(&temp_path).await;
        }
        // Background work in the command log: nothing the user sees changes.
        let with_index = |args: &[&str]| read(args).env("GIT_INDEX_FILE", &temp_path).read_only();
        self.runner().run(&with_index(&["add", "--all"])).await?;
        let tree = self
            .runner()
            .run(&with_index(&["write-tree"]))
            .await?
            .stdout_str();
        drop(temp);
        tree.trim()
            .parse()
            .map(Some)
            .map_err(|_| GfError::parse("write-tree", tree))
    }
}

/// Whether the untracked files git listed (`ls-files -z`, relative to
/// `dir`) are few and small enough to hash.
fn untracked_fit(dir: &Path, listed: &[u8]) -> bool {
    let mut files = 0;
    let mut bytes = 0u64;
    for path in listed.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        files += 1;
        if files > MAX_SAVED_FILES {
            return false;
        }
        let path = dir.join(String::from_utf8_lossy(path).as_ref());
        bytes += std::fs::symlink_metadata(path).map_or(0, |m| m.len());
        if bytes > MAX_SAVED_BYTES {
            return false;
        }
    }
    true
}
