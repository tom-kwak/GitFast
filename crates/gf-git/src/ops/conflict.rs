//! Resolving conflicted files: whole-file sides, or block-by-block choices
//! written back from [`crate::conflict`].

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use gf_core::{GfError, IoResultExt, Result};

use crate::backend::{CliBackend, ConflictOps, DiffOps, IndexOps};
use crate::cli::RunOptions;
use crate::conflict::{self, Choice, Segment};
use crate::encoding::TextEncoding;
use crate::ops::diff::{FILE_PREVIEW_LIMIT, FileVersion};

/// Whole-file side to take for a conflicted path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

/// Inputs of a conflict resolution session. The index bytes identify exactly
/// the stages that were present when the draft was opened.
#[derive(Debug, PartialEq, Eq)]
pub struct ConflictDocument {
    index: Vec<u8>,
    pub worktree: Option<String>,
    /// Base, ours and theirs, in index stage order. An absent entry can
    /// represent a deletion, or a file that cannot be shown as text.
    pub sources: [Option<String>; 3],
    pub present: [bool; 3],
    /// What each of `sources` is, for the ones that are no text.
    pub contents: [Content; 3],
    /// The same for the file in the work tree.
    pub on_disk: Content,
    /// It has conflict markers, also when its text could not be read.
    pub marked: bool,
    /// How the text of all versions is stored.
    pub encoding: TextEncoding,
    pub marker_width: usize,
}

/// What a version of a conflicted path holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Missing,
    Text,
    /// Its size in bytes, as in the following ones.
    Binary(u64),
    /// Git has no text merge for it: every other byte can be a zero.
    Utf16(u64),
    /// Text in no encoding known to fit all versions.
    UnknownEncoding(u64),
    /// Past [`FILE_PREVIEW_LIMIT`].
    TooLarge(u64),
    /// A symbolic link and where it points.
    Link(String),
    /// A submodule and its commit.
    Submodule(String),
    /// A folder, or something else that is no file.
    Other,
}

/// A version of a file as read.
#[derive(Debug)]
enum Raw {
    Bytes(Vec<u8>),
    Not(Content),
}

impl Raw {
    fn text_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) if !bytes.contains(&0) => Some(bytes),
            _ => None,
        }
    }

    /// The text in `encoding`, and what the version is.
    fn read(self, encoding: Option<TextEncoding>) -> (Option<String>, Content) {
        let bytes = match self {
            Self::Bytes(bytes) => bytes,
            Self::Not(content) => return (None, content),
        };
        let size = bytes.len() as u64;
        if bytes.contains(&0) {
            let utf16 = bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff");
            let content = if utf16 {
                Content::Utf16(size)
            } else {
                Content::Binary(size)
            };
            return (None, content);
        }
        match encoding.unwrap_or_default().decode(&bytes) {
            Some(text) => (Some(text), Content::Text),
            None => (None, Content::UnknownEncoding(size)),
        }
    }
}

impl ConflictDocument {
    /// True when the same set of unmerged index entries still exists.
    pub fn same_index(&self, other: &Self) -> bool {
        self.index == other.index
    }

    /// Whether `text` can be written in this file's encoding.
    pub fn check_encoding(&self, text: &str) -> Result<()> {
        self.encoding.encode(text).map(drop)
    }
}

impl ConflictOps for CliBackend {
    async fn conflict_document(&self, path: &Path) -> Result<ConflictDocument> {
        self.conflict_path(path).await?;
        let (index, disk, attributes) = tokio::try_join!(
            self.unmerged(path),
            self.conflict_file(path),
            self.conflict_attributes(path)
        )?;
        let stages = stage_blobs(&index)?;
        let (base, ours, theirs) = tokio::try_join!(
            self.conflict_blob(stages[0]),
            self.conflict_blob(stages[1]),
            self.conflict_blob(stages[2]),
        )?;
        let present = stages.map(|entry| entry.is_some());
        let texts: Vec<_> = [&disk, &base, &ours, &theirs]
            .into_iter()
            .filter_map(Raw::text_bytes)
            .collect();
        // The work tree file is what is edited and saved: when it is UTF-8,
        // so is the document, whatever an older version was.
        let encoding = if disk
            .text_bytes()
            .is_some_and(|bytes| std::str::from_utf8(bytes).is_ok())
        {
            Some(TextEncoding::default())
        } else if attributes.converted {
            // Stored in another encoding than it is checked out in.
            None
        } else {
            TextEncoding::of(&texts, attributes.encoding.as_deref())
        };
        let marked = marked(&disk, attributes.marker_width);
        let (worktree, on_disk) = disk.read(encoding);
        let [base, ours, theirs] = [base, ours, theirs].map(|raw| raw.read(encoding));
        Ok(ConflictDocument {
            index,
            worktree,
            sources: [base.0, ours.0, theirs.0],
            present,
            contents: [base.1, ours.1, theirs.1],
            on_disk,
            marked,
            encoding: encoding.unwrap_or_default(),
            marker_width: attributes.marker_width,
        })
    }

    async fn save_conflict_result(
        &self,
        path: &Path,
        original: &ConflictDocument,
        result: &str,
    ) -> Result<()> {
        let full = self.conflict_path(path).await?;
        let bytes = original.encoding.encode(result)?;
        if bytes.len() > FILE_PREVIEW_LIMIT || conflict::has_markers(result, original.marker_width)
        {
            return Err(GfError::Other(
                "result is too large or still has conflict markers".into(),
            ));
        }
        let changed = || GfError::Other("conflict changed on disk; reopen it before saving".into());
        let read = original
            .worktree
            .as_deref()
            .map(|text| original.encoding.encode(text))
            .transpose()?;
        let (index, current) = tokio::try_join!(self.unmerged(path), self.conflict_file(path))?;
        let Raw::Bytes(current) = current else {
            return Err(changed());
        };
        if index.is_empty()
            || index != original.index
            || (Some(&current) != read.as_ref() && current != bytes)
        {
            return Err(changed());
        }
        if current != bytes {
            let bytes = bytes.clone();
            tokio::task::spawn_blocking(move || write_result(&full, &current, &bytes))
                .await
                .map_err(|e| GfError::Other(e.to_string()))??;
        }
        // The first write may succeed even if the index is temporarily locked.
        // A retry with the same result and unchanged stages can stage it.
        if self.unmerged(path).await? != original.index
            || !matches!(self.conflict_file(path).await?, Raw::Bytes(now) if now == bytes)
        {
            return Err(GfError::Other(
                "file or index changed before staging".into(),
            ));
        }
        self.stage_conflict_path(path).await
    }

    async fn mark_conflict_resolved(&self, path: &Path) -> Result<()> {
        self.conflict_path(path).await?;
        let (index, file, attributes) = tokio::try_join!(
            self.unmerged(path),
            self.conflict_file(path),
            self.conflict_attributes(path)
        )?;
        if index.is_empty() || marked(&file, attributes.marker_width) {
            return Err(GfError::Other(
                "path is no longer conflicted or still contains markers".into(),
            ));
        }
        self.stage_conflict_path(path).await
    }

    async fn conflict_segments(&self, path: &Path) -> Result<Option<Vec<Segment>>> {
        let full = self.workdir_path(path)?;
        let text = tokio::fs::read(&full).await?;
        Ok(String::from_utf8(text)
            .ok()
            .and_then(|t| conflict::parse(&t)))
    }

    async fn resolve_blocks(
        &self,
        path: &Path,
        segments: &[Segment],
        choices: &[Option<Choice>],
    ) -> Result<usize> {
        let full = self.workdir_path(path)?;
        let text = conflict::render(segments, choices);
        tokio::fs::write(&full, &text).await?;
        let left = conflict::parse(&text).map_or(0, |s| conflict::conflict_count(&s));
        if left == 0 {
            self.stage(&[path.to_path_buf()]).await?;
        }
        Ok(left)
    }

    async fn take_side(&self, path: &Path, side: Side) -> Result<()> {
        self.conflict_path(path).await?;
        let index = self.unmerged(path).await?;
        let entries = stage_blobs(&index)?;
        let (flag, slot) = match side {
            Side::Ours => ("--ours", 1),
            Side::Theirs => ("--theirs", 2),
        };
        match (entries[slot], entries[3 - slot]) {
            // `add` would stage the commit checked out in the submodule,
            // whichever side that is. Its folder is left as it is.
            (Some(("160000", oid)), _) => {
                let mut entry = format!("160000 {oid} 0\t").into_bytes();
                entry.extend(path.as_os_str().as_encoded_bytes());
                entry.push(0);
                self.replace_entries(path, &entry).await
            }
            (Some(_), _) => {
                self.exec(
                    self.command(["--literal-pathspecs", "checkout", flag])
                        .paths([path]),
                )
                .await?;
                self.stage_conflict_path(path).await
            }
            (None, Some(_)) => {
                self.exec(
                    self.command(["--literal-pathspecs", "rm", "--force"])
                        .paths([path]),
                )
                .await?;
                Ok(())
            }
            (None, None) => Err(GfError::Other(
                "no conflicting version remains for this path".into(),
            )),
        }
    }

    async fn restore_conflict(&self, path: &Path) -> Result<()> {
        self.conflict_path(path).await?;
        let mut stages = self.unmerged(path).await?;
        // Staged: the versions Git set aside when it was (`resolve-undo`).
        // `checkout -m` could use them itself, but only when both sides have
        // the file.
        let staged = if stages.is_empty() {
            stages = self
                .read(
                    self.command(["--literal-pathspecs", "ls-files", "--resolve-undo", "-z"])
                        .paths([path]),
                )
                .await?;
            if stages.is_empty() {
                return Err(GfError::Other(
                    "Git no longer has the original conflict of this file".into(),
                ));
            }
            let staged = self
                .read(
                    self.command(["--literal-pathspecs", "ls-files", "--stage", "-z"])
                        .paths([path]),
                )
                .await?;
            self.replace_entries(path, &stages).await?;
            Some(staged)
        } else {
            None
        };
        let restored = self.checkout_conflict(path, &stages).await;
        // All or nothing: a file that could not be written stays staged.
        if restored.is_err()
            && let Some(staged) = staged
        {
            self.replace_entries(path, &staged).await?;
        }
        restored
    }
}

/// What `.gitattributes` says about a conflicted file.
struct Attributes {
    marker_width: usize,
    /// `encoding`: how to read the text.
    encoding: Option<String>,
    /// `working-tree-encoding`: checking out changes the encoding.
    converted: bool,
}

impl CliBackend {
    /// Makes `records` (as `ls-files` prints them) the index entries of
    /// `path`.
    async fn replace_entries(&self, path: &Path, records: &[u8]) -> Result<()> {
        // Any id of the right length: mode 0 removes the entries.
        let id = records.split(|b| *b == b' ').nth(1).map_or(40, <[u8]>::len);
        let mut input = format!("0 {}\t", "0".repeat(id)).into_bytes();
        input.extend(path.as_os_str().as_encoded_bytes());
        input.push(0);
        input.extend(records);
        self.exec(
            self.command(["update-index", "-z", "--index-info"])
                .stdin(input),
        )
        .await?;
        Ok(())
    }

    /// Writes the work tree file of a conflict from its index `stages`.
    async fn checkout_conflict(&self, path: &Path, stages: &[u8]) -> Result<()> {
        let [_, ours, theirs] = stage_blobs(stages)?;
        let is = |entry: Option<(&str, &str)>, kind: &str| {
            entry.is_some_and(|(mode, _)| mode.starts_with(kind))
        };
        let flag = match (ours, theirs) {
            // A submodule's folder is not ours to change.
            _ if is(ours, "160") || is(theirs, "160") => return Ok(()),
            (Some(_), Some(_)) if is(ours, "100") && is(theirs, "100") => "--merge",
            // As Git leaves links and deletions: the version there is.
            (Some(_), _) => "--ours",
            (None, Some(_)) => "--theirs",
            (None, None) => return Ok(()),
        };
        // `git checkout` would delete it with everything inside.
        if tokio::fs::symlink_metadata(self.workdir_path(path)?)
            .await
            .is_ok_and(|meta| meta.is_dir())
        {
            return Err(GfError::Other(
                "a folder has taken the place of this file; move it away first".into(),
            ));
        }
        self.exec(
            self.command(["--literal-pathspecs", "checkout", flag])
                .paths([path]),
        )
        .await?;
        Ok(())
    }

    async fn unmerged(&self, path: &Path) -> Result<Vec<u8>> {
        self.read(
            self.command(["--literal-pathspecs", "ls-files", "--unmerged", "-z"])
                .paths([path]),
        )
        .await
    }

    async fn stage_conflict_path(&self, path: &Path) -> Result<()> {
        self.exec(
            self.command(["--literal-pathspecs", "add", "-A"])
                .paths([path]),
        )
        .await?;
        Ok(())
    }

    async fn conflict_path(&self, path: &Path) -> Result<PathBuf> {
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
                        "conflict path passes through a link or file",
                    ));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                Ok(_) | Err(_) => {}
            }
        }
        Ok(full)
    }

    async fn conflict_attributes(&self, path: &Path) -> Result<Attributes> {
        let output = self
            .read(
                self.command([
                    "check-attr",
                    "-z",
                    "conflict-marker-size",
                    "encoding",
                    "working-tree-encoding",
                ])
                .paths([path]),
            )
            .await?;
        // `path NUL attribute NUL value NUL`, for each attribute.
        let fields: Vec<_> = output.split(|b| *b == 0).collect();
        let value = |name: &str| {
            fields
                .as_chunks::<3>()
                .0
                .iter()
                .find(|record| record[1] == name.as_bytes())
                .and_then(|record| std::str::from_utf8(record[2]).ok())
                .filter(|value| !matches!(*value, "unspecified" | "unset" | "set"))
        };
        Ok(Attributes {
            marker_width: value("conflict-marker-size")
                .and_then(|value| value.parse().ok())
                .filter(|width| *width > 0)
                .unwrap_or(7),
            encoding: value("encoding").map(str::to_owned),
            converted: value("working-tree-encoding").is_some(),
        })
    }

    /// The file in the work tree.
    async fn conflict_file(&self, path: &Path) -> Result<Raw> {
        let full = self.workdir_path(path)?;
        let meta = match tokio::fs::symlink_metadata(&full).await {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Raw::Not(Content::Missing));
            }
            Err(e) => return Err(e.into()),
        };
        if meta.is_symlink() {
            let target = tokio::fs::read_link(&full).await?;
            return Ok(Raw::Not(Content::Link(target.display().to_string())));
        }
        if !meta.is_file() {
            return Ok(Raw::Not(Content::Other));
        }
        match DiffOps::file_bytes(self, path, &FileVersion::WorkTree).await {
            Ok(bytes) => Ok(Raw::Bytes(bytes)),
            Err(GfError::FilePreviewTooLarge) => Ok(Raw::Not(Content::TooLarge(meta.len()))),
            Err(e) => Err(e),
        }
    }

    async fn conflict_blob(&self, entry: Option<(&str, &str)>) -> Result<Raw> {
        let Some((mode, oid)) = entry else {
            return Ok(Raw::Not(Content::Missing));
        };
        if mode == "160000" {
            return Ok(Raw::Not(Content::Submodule(oid.to_owned())));
        }
        let object = |args: [&str; 2]| {
            self.command(["--no-replace-objects", "cat-file"])
                .args(args)
                .arg(oid)
                .read_only()
        };
        let opts = RunOptions {
            max_stdout: Some(FILE_PREVIEW_LIMIT),
            ..RunOptions::default()
        };
        match self.runner().run_with(&object(["blob", "--"]), opts).await {
            Ok(output) if mode == "120000" => Ok(Raw::Not(Content::Link(output.stdout_str()))),
            Ok(output) => Ok(Raw::Bytes(output.stdout)),
            Err(GfError::OutputTooLarge { .. }) => {
                let size = self.read(object(["-s", "--"])).await?;
                let size = String::from_utf8_lossy(&size).trim().parse().unwrap_or(0);
                Ok(Raw::Not(Content::TooLarge(size)))
            }
            Err(e) => Err(e),
        }
    }

    fn workdir_path(&self, path: &Path) -> Result<PathBuf> {
        let root = self.handle().workdir.as_ref().ok_or(GfError::Unsupported(
            "bare repositories have no working tree",
        ))?;
        Ok(root.join(path))
    }
}

/// Whether `file` has conflict markers. They are plain ASCII: found whatever
/// the encoding.
fn marked(file: &Raw, width: usize) -> bool {
    file.text_bytes()
        .is_some_and(|bytes| conflict::has_markers(&String::from_utf8_lossy(bytes), width))
}

fn stage_blobs(index: &[u8]) -> Result<[Option<(&str, &str)>; 3]> {
    let mut stages = [None; 3];
    for record in index.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let header = record.split(|b| *b == b'\t').next().unwrap_or_default();
        let header = std::str::from_utf8(header)
            .map_err(|e| GfError::parse("unmerged index", e.to_string()))?;
        let mut fields = header.split_ascii_whitespace();
        if let (Some(mode), Some(id), Some(stage)) = (fields.next(), fields.next(), fields.next()) {
            let slot = match stage {
                "1" => 0,
                "2" => 1,
                "3" => 2,
                _ => return Err(GfError::parse("unmerged index", header)),
            };
            stages[slot] = Some((mode, id));
        } else {
            return Err(GfError::parse("unmerged index", header));
        }
    }
    Ok(stages)
}

fn write_result(full: &Path, expected: &[u8], result: &[u8]) -> Result<()> {
    let meta = std::fs::symlink_metadata(full).at(full)?;
    let parent = full
        .parent()
        .ok_or(GfError::Unsupported("file has no parent"))?;
    if !meta.is_file() || meta.len() > FILE_PREVIEW_LIMIT as u64 {
        return Err(GfError::Other(
            "conflict changed on disk; reopen it before saving".into(),
        ));
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(result)?;
    temp.as_file().set_permissions(meta.permissions())?;
    let mut current = Vec::new();
    use std::io::Read;
    std::fs::File::open(full)
        .and_then(|f| {
            f.take(FILE_PREVIEW_LIMIT as u64 + 1)
                .read_to_end(&mut current)
        })
        .at(full)?;
    if current != expected {
        return Err(GfError::Other(
            "conflict changed on disk; reopen it before saving".into(),
        ));
    }
    temp.persist(full).map_err(|e| e.error)?;
    Ok(())
}
