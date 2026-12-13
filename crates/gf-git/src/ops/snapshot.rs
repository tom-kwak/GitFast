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
use gf_core::{GfError, IoResultExt, Result};

use crate::backend::CliBackend;
use crate::ops::undo::{MAX_SAVED_BYTES, MAX_SAVED_FILES};

impl CliBackend {
    /// The whole working tree that holds `dir` as a tree object; `None`
    /// when its untracked files are past [`MAX_SAVED_FILES`] /
    /// [`MAX_SAVED_BYTES`]. Fails when `dir` belongs to another repository
    /// (a submodule): its trees would not be in this one.
    pub(crate) async fn snapshot_tree(&self, dir: &Path) -> Result<Option<Oid>> {
        let at = |folder: &Path, args: &[&str]| {
            self.command(args.iter().copied())
                .current_dir(folder)
                .read_only()
        };
        let found = self
            .runner()
            .run(&at(
                dir,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--show-toplevel",
                    "--git-common-dir",
                    "--git-path",
                    "index",
                ],
            ))
            .await?
            .stdout_str();
        let mut lines = found.lines();
        let (Some(top), Some(common), Some(index)) = (lines.next(), lines.next(), lines.next())
        else {
            return Err(GfError::parse("rev-parse", found));
        };
        let ours = self
            .runner()
            .run(&at(
                self.cwd(),
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            ))
            .await?
            .stdout_str();
        if !same_path(Path::new(common), Path::new(ours.trim())).await {
            return Err(GfError::NotARepository(dir.to_path_buf()));
        }
        // From the top, as `add --all` takes in the whole tree whatever
        // folder it runs in.
        let top = PathBuf::from(top);
        let untracked = self
            .runner()
            .run(&at(
                &top,
                &["ls-files", "--others", "--exclude-standard", "-z"],
            ))
            .await?
            .stdout;
        let root = top.clone();
        let fit = tokio::task::spawn_blocking(move || untracked_fit(&root, &untracked))
            .await
            .map_err(|e| GfError::parse("snapshot", e.to_string()))?;
        if !fit {
            return Ok(None);
        }
        let index = PathBuf::from(index);
        let temp = tempfile::Builder::new()
            .prefix("gf-snapshot-")
            .tempfile()
            .map_err(|e| GfError::parse("snapshot", e.to_string()))?;
        let temp_path = temp.path().to_owned();
        match tokio::fs::copy(&index, &temp_path).await {
            Ok(_) => {}
            // No index yet (nothing ever added): git starts an empty one,
            // but not from an empty file.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = tokio::fs::remove_file(&temp_path).await;
            }
            // Without its stat cache every tracked file would be hashed again.
            Err(e) => return Err(e).at(&index),
        }
        // Background work in the command log: nothing the user sees changes.
        let with_index = |args: &[&str]| at(&top, args).env("GIT_INDEX_FILE", &temp_path);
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

/// Whether two paths git printed name the same folder (one may go
/// through a symlink, as macOS's `/tmp`).
async fn same_path(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| {
        let p = p.to_owned();
        async move { tokio::fs::canonicalize(&p).await.unwrap_or(p) }
    };
    real(a).await == real(b).await
}

/// Whether the untracked files git listed (`ls-files -z`, relative to
/// `dir`) are few and small enough to hash. Blocking: it reads each file's
/// size.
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
