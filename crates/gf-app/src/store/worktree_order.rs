//! The order a repository's worktree cards were dragged into, in
//! `<common git dir>/gf/worktree-order.json`: it goes with the repository
//! when its folder is moved or deleted. Blocking: not for the UI thread.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Stored {
    /// Worktree folders, as git lists them.
    order: Vec<PathBuf>,
}

fn file(common_dir: &Path) -> PathBuf {
    common_dir.join("gf").join("worktree-order.json")
}

/// Empty when none was saved, or it cannot be read.
pub(crate) fn load(common_dir: &Path) -> Vec<PathBuf> {
    let path = file(common_dir);
    let read = std::fs::read(&path)
        .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).map_err(io::Error::other));
    match read {
        Ok(stored) => stored.order,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(%error, path = %path.display(), "worktree order not read");
            }
            Vec::new()
        }
    }
}

/// Writes aside and renames. A repository that is gone is not made again.
pub(crate) fn save(common_dir: &Path, order: &[PathBuf]) -> io::Result<()> {
    let path = file(common_dir);
    let order = order
        .iter()
        .filter(|p| p.to_str().is_some())
        .cloned()
        .collect();
    let text = serde_json::to_vec(&Stored { order })?;
    match std::fs::create_dir(common_dir.join("gf")) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_moves_with_the_repository_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        std::fs::create_dir_all(old.join(".git")).expect("repository");
        // A linked tree elsewhere keeps its path.
        let order = vec![PathBuf::from("/trees/b"), PathBuf::from("/trees/a")];
        save(&old.join(".git"), &order).expect("save");
        std::fs::rename(&old, &new).expect("move");
        assert_eq!(load(&new.join(".git")), order);
    }

    #[test]
    fn saved_orders_load_and_a_gone_repository_stays_gone() {
        let dir = tempfile::tempdir().expect("dir");
        let order = vec![PathBuf::from("/b"), PathBuf::from("/a")];
        assert!(load(dir.path()).is_empty());
        save(dir.path(), &order).expect("save");
        assert_eq!(load(dir.path()), order);
        let gone = dir.path().join("gone/.git");
        assert!(save(&gone, &order).is_err());
        assert!(!gone.exists());
    }

    #[test]
    fn a_save_that_fails_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().expect("dir");
        // A folder with something in it: nothing is renamed over it.
        std::fs::create_dir_all(file(dir.path()).join("in the way")).expect("folder");
        assert!(save(dir.path(), &[PathBuf::from("/a")]).is_err());
        let left = std::fs::read_dir(dir.path().join("gf")).expect("dir");
        assert_eq!(left.count(), 1);
    }
}
