//! Which files two working trees really both changed. A path in the work of
//! both is only a candidate: one tree may have taken the other's commits
//! in, or both may have come to the same content. Neither can conflict.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use gf_core::model::Oid;
use gf_core::{GfError, Result};

use crate::backend::CliBackend;
use crate::cli::parse::bytes_to_path;
use crate::ops::undo::needs_own_hash;

/// Larger uncommitted files are not read: they count as different.
pub(crate) const CONTENT_LIMIT: u64 = 1024 * 1024;
/// Uncommitted files read per tree; the rest count as different.
const FILES_READ: usize = 500;

/// Two trees and the paths in the work of both.
#[derive(Debug, Clone)]
pub struct TreePair {
    pub ours: TreeAt,
    pub theirs: TreeAt,
    pub paths: Vec<PathBuf>,
}

/// A working tree, as [`TreePair`] compares it.
#[derive(Debug, Clone)]
pub struct TreeAt {
    /// Its folder.
    pub path: PathBuf,
    /// The commit its work is at; `None` before the first one.
    pub head: Option<Oid>,
    /// Those of [`TreePair::paths`] with uncommitted changes there.
    pub uncommitted: HashSet<PathBuf>,
}

/// What a tree has at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Content {
    Missing,
    /// The object ID, as git would store it.
    Object(String),
    /// Not read (too large, no regular file): different from anything.
    Unknown,
}

/// Object IDs by path in one commit's tree; absent when it has no such path.
pub(crate) type Objects = HashMap<PathBuf, String>;
/// Contents of uncommitted files, by tree folder and path in it.
pub(crate) type Files = HashMap<PathBuf, HashMap<PathBuf, Content>>;

/// The uncommitted files to read in each tree, each one once however many
/// pairs it is in.
pub(crate) fn files_to_read(pairs: &[TreePair]) -> BTreeMap<&Path, Vec<&Path>> {
    let mut trees: BTreeMap<&Path, BTreeSet<&Path>> = BTreeMap::new();
    for tree in pairs.iter().flat_map(|p| [&p.ours, &p.theirs]) {
        trees
            .entry(&tree.path)
            .or_default()
            .extend(tree.uncommitted.iter().map(PathBuf::as_path));
    }
    trees
        .into_iter()
        .map(|(tree, files)| (tree, files.into_iter().take(FILES_READ).collect()))
        .collect()
}

/// `Some` when the metadata alone tells the content at `file`.
pub(crate) fn content_without_reading(file: &Path) -> Option<Content> {
    match std::fs::symlink_metadata(file) {
        Ok(m) if m.is_file() && m.len() <= CONTENT_LIMIT => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Content::Missing),
        _ => Some(Content::Unknown),
    }
}

/// The paths of `pair` both trees changed since `fork` (`None`: no history
/// in common), without the ones that are the same in both now.
pub(crate) fn both_changed(
    pair: &TreePair,
    fork: Option<&Objects>,
    ours: &Objects,
    theirs: &Objects,
    files: &Files,
) -> Vec<PathBuf> {
    let now = |tree: &TreeAt, head: &Objects, path: &PathBuf| {
        if tree.uncommitted.contains(path) {
            files
                .get(&tree.path)
                .and_then(|f| f.get(path))
                .cloned()
                .unwrap_or(Content::Unknown)
        } else {
            head.get(path)
                .map_or(Content::Missing, |id| Content::Object(id.clone()))
        }
    };
    let changed = |tree: &TreeAt, head: &Objects, path: &PathBuf| {
        tree.uncommitted.contains(path) || fork.is_none_or(|f| f.get(path) != head.get(path))
    };
    pair.paths
        .iter()
        .filter(|path| {
            if !changed(&pair.ours, ours, path) || !changed(&pair.theirs, theirs, path) {
                return false;
            }
            let (a, b) = (now(&pair.ours, ours, path), now(&pair.theirs, theirs, path));
            a == Content::Unknown || a != b
        })
        .cloned()
        .collect()
}

impl CliBackend {
    pub(crate) async fn both_changed_cli(&self, pairs: &[TreePair]) -> Result<Vec<Vec<PathBuf>>> {
        let wanted: HashSet<&Path> = pairs
            .iter()
            .flat_map(|p| p.paths.iter().map(PathBuf::as_path))
            .collect();
        let mut files = Files::new();
        for (tree, paths) in files_to_read(pairs) {
            files.insert(tree.to_path_buf(), self.contents(tree, paths).await);
        }
        let mut commits: HashMap<String, Objects> = HashMap::new();
        let mut out = Vec::with_capacity(pairs.len());
        for pair in pairs {
            let heads = (pair.ours.head.as_ref(), pair.theirs.head.as_ref());
            let fork = match heads {
                (Some(a), Some(b)) => {
                    self.line_in(self.cwd(), &["merge-base", a.as_str(), b.as_str()])
                        .await
                }
                _ => None,
            };
            let revs = [
                fork.clone(),
                heads.0.map(|h| h.as_str().to_owned()),
                heads.1.map(|h| h.as_str().to_owned()),
            ];
            for rev in revs.iter().flatten() {
                if !commits.contains_key(rev) {
                    commits.insert(rev.clone(), self.objects_at(rev, &wanted).await?);
                }
            }
            let none = Objects::new();
            let at = |rev: &Option<String>| rev.as_ref().and_then(|r| commits.get(r));
            out.push(both_changed(
                pair,
                at(&revs[0]),
                at(&revs[1]).unwrap_or(&none),
                at(&revs[2]).unwrap_or(&none),
                &files,
            ));
        }
        Ok(out)
    }

    /// The object at each of `wanted` in commit `rev`. The whole tree is
    /// listed: paths as arguments would be patterns, and may be too many.
    async fn objects_at(&self, rev: &str, wanted: &HashSet<&Path>) -> Result<Objects> {
        let args = ["ls-tree", "-r", "-t", "-z", "--full-tree", rev];
        let out = self
            .read_in(self.cwd(), &args)
            .await
            .ok_or_else(|| GfError::parse("tree objects", format!("cannot list {rev}")))?;
        let mut objects = Objects::new();
        for line in out.split(|b| *b == 0) {
            let Some(tab) = line.iter().position(|b| *b == b'\t') else {
                continue;
            };
            let path = bytes_to_path(&line[tab + 1..]);
            if wanted.contains(path.as_path())
                && let Some(id) = String::from_utf8_lossy(&line[..tab]).split(' ').nth(2)
            {
                objects.insert(path, id.to_owned());
            }
        }
        Ok(objects)
    }

    /// What the files at `paths` in the tree at `dir` hold, through git's
    /// filters (line endings, LFS) so they compare with committed ones.
    async fn contents(&self, dir: &Path, paths: Vec<&Path>) -> HashMap<PathBuf, Content> {
        let mut found = HashMap::new();
        let mut to_hash = Vec::new();
        for path in paths {
            match content_without_reading(&dir.join(path)) {
                Some(content) => {
                    found.insert(path.to_path_buf(), content);
                }
                None if needs_own_hash(path) => {}
                None => to_hash.push(path),
            }
        }
        if to_hash.is_empty() {
            return found;
        }
        let input: String = to_hash
            .iter()
            .map(|p| format!("{}\n", p.display()))
            .collect();
        let cmd = self.command(["hash-object", "--stdin-paths"]).stdin(input);
        if let Some(out) = self.read_command_in(dir, cmd, crate::DIFF_LIMIT).await {
            let out = String::from_utf8_lossy(&out);
            let ids: Vec<&str> = out.lines().collect();
            if ids.len() == to_hash.len() {
                found.extend(
                    to_hash
                        .into_iter()
                        .zip(ids)
                        .map(|(p, id)| (p.to_path_buf(), Content::Object(id.to_owned()))),
                );
            }
        }
        found
    }
}
