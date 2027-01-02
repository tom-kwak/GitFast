//! Writing files edited in the app back to the work tree.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use gf_core::{GfError, IoResultExt, Result};

use crate::backend::{CliBackend, FileOps};
use crate::ops::diff::FILE_PREVIEW_LIMIT;

impl FileOps for CliBackend {
    async fn save_file(&self, path: &Path, expected: &str, text: &str) -> Result<()> {
        if text.len() > FILE_PREVIEW_LIMIT {
            return Err(GfError::FilePreviewTooLarge);
        }
        let full = self.edited_path(path).await?;
        let (expected, text) = (expected.as_bytes().to_vec(), text.as_bytes().to_vec());
        tokio::task::spawn_blocking(move || replace_file(&full, &expected, &text))
            .await
            .map_err(|e| GfError::Other(e.to_string()))?
    }

    async fn create_file(&self, path: &Path) -> Result<()> {
        let full = self.new_path(path).await?;
        tokio::task::spawn_blocking(move || new_entry(&full, false))
            .await
            .map_err(|e| GfError::Other(e.to_string()))?
    }

    async fn create_folder(&self, path: &Path) -> Result<()> {
        let full = self.new_path(path).await?;
        tokio::task::spawn_blocking(move || new_entry(&full, true))
            .await
            .map_err(|e| GfError::Other(e.to_string()))?
    }
}

/// Makes an empty file or folder, and the folders around it.
fn new_entry(full: &Path, folder: bool) -> Result<()> {
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).at(parent)?;
    }
    let made = if folder {
        std::fs::create_dir(full)
    } else {
        std::fs::File::create_new(full).map(drop)
    };
    match made {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(GfError::Other("it is there already".into()))
        }
        made => made.at(full),
    }
}

impl CliBackend {
    /// Where `path` is on disk, refusing one that leaves the repository
    /// (`..`, or a folder that is a link).
    pub(crate) async fn edited_path(&self, path: &Path) -> Result<PathBuf> {
        if path.as_os_str().is_empty()
            || !path.components().all(|p| matches!(p, Component::Normal(_)))
        {
            return Err(GfError::Other(
                "expected a repository-relative file path".into(),
            ));
        }
        let full = self.workdir_path(path)?;
        let root = tokio::fs::canonicalize(self.cwd()).await?;
        let relative_parent = path.parent().unwrap_or_else(|| Path::new(""));
        let mut parent = root;
        for part in relative_parent.components() {
            parent.push(part);
            match tokio::fs::symlink_metadata(&parent).await {
                Ok(meta) if !meta.is_dir() => {
                    return Err(GfError::Unsupported(
                        "the path passes through a link or file",
                    ));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                Ok(_) | Err(_) => {}
            }
        }
        Ok(full)
    }

    /// [`Self::edited_path`] for something to be made.
    async fn new_path(&self, path: &Path) -> Result<PathBuf> {
        // Git's own folder is not part of the work tree, whatever the case.
        let git = |part: Component<'_>| part.as_os_str().eq_ignore_ascii_case(".git");
        if path.components().any(git) {
            return Err(GfError::Other("`.git` belongs to Git".into()));
        }
        self.edited_path(path).await
    }
}

/// Replaces the regular file at `full` in one step, keeping its
/// permissions, if it still holds `expected`.
pub(crate) fn replace_file(full: &Path, expected: &[u8], text: &[u8]) -> Result<()> {
    let meta = match std::fs::symlink_metadata(full) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(GfError::ChangedOnDisk),
        meta => meta.at(full)?,
    };
    let parent = full
        .parent()
        .ok_or(GfError::Unsupported("file has no parent"))?;
    if !meta.is_file() || meta.len() > FILE_PREVIEW_LIMIT as u64 {
        return Err(GfError::ChangedOnDisk);
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(text)?;
    temp.as_file().set_permissions(meta.permissions())?;
    let mut current = Vec::new();
    std::fs::File::open(full)
        .and_then(|f| {
            f.take(FILE_PREVIEW_LIMIT as u64 + 1)
                .read_to_end(&mut current)
        })
        .at(full)?;
    if current != expected {
        return Err(GfError::ChangedOnDisk);
    }
    temp.persist(full).map_err(|e| e.error).at(full)?;
    Ok(())
}
