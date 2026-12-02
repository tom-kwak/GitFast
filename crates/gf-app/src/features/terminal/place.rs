//! Where a shell is against its tab's repository: inside it, in another
//! repository, or in no repository at all. The panel title says so, and
//! warns when a `git` typed there would not act on the tab's repository.

use std::path::{Path, PathBuf};

use crate::widgets::format;

/// A shell's folder, as the tab's repository sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// In the tab's worktree: the folder from its top (empty at the top).
    Inside(PathBuf),
    /// In another repository: a submodule, another worktree, another clone.
    Other(PathBuf),
    /// In no repository.
    NoRepo(PathBuf),
}

/// What the title says of a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub text: String,
    /// Away from the tab's repository: drawn as a warning.
    pub away: bool,
}

/// Longest path the title shows; longer ones lose their leading folders.
const PATH_COLUMNS: usize = 48;

/// Where `cwd` is against the worktree at `root`. Reads the disk (`.git`
/// entries, symlinks): call it off the UI thread.
pub fn locate(root: &Path, cwd: &Path) -> Place {
    let top = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let here = cwd.canonicalize().unwrap_or_else(|_| cwd.to_owned());
    let has_git = |dir: &Path| dir.join(".git").symlink_metadata().is_ok();
    if let Ok(rel) = here.strip_prefix(&top) {
        // A `.git` below the top starts another repository (a submodule,
        // a worktree or a clone kept inside this one).
        let nested = here.ancestors().take_while(|dir| *dir != top).any(has_git);
        if !nested {
            return Place::Inside(rel.to_owned());
        }
        return Place::Other(cwd.to_owned());
    }
    if here.ancestors().any(has_git) {
        Place::Other(cwd.to_owned())
    } else {
        Place::NoRepo(cwd.to_owned())
    }
}

impl Place {
    /// The title's words for it; `root` names the repository at its top.
    pub fn label(&self, root: &Path) -> Label {
        let short = |path: &Path| format::truncate_front(&format::tilde(path), PATH_COLUMNS);
        match self {
            Place::Inside(rel) if rel.as_os_str().is_empty() => Label {
                text: root
                    .file_name()
                    .map_or_else(|| short(root), |n| n.to_string_lossy().into_owned()),
                away: false,
            },
            Place::Inside(rel) => Label {
                text: format::truncate_front(&rel.display().to_string(), PATH_COLUMNS),
                away: false,
            },
            Place::Other(cwd) => Label {
                text: format!("≠ {} (other repo)", short(cwd)),
                away: true,
            },
            Place::NoRepo(cwd) => Label {
                text: format!("≠ {} (no repo)", short(cwd)),
                away: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(path: &Path) -> PathBuf {
        std::fs::create_dir_all(path).expect("dir");
        path.to_owned()
    }

    #[test]
    fn a_shell_is_inside_its_repo_until_it_crosses_into_another_or_none() {
        let tmp = tempfile::tempdir().expect("tmp");
        let repo = dir(&tmp.path().join("gf"));
        dir(&repo.join(".git"));
        let deep = dir(&repo.join("crates/gf-app"));
        // A submodule's `.git` is a file.
        let sub = dir(&repo.join("vendor/lib"));
        std::fs::write(sub.join(".git"), "gitdir: ../../.git/modules/lib").expect("write");
        let sub_deep = dir(&sub.join("src"));
        let other = dir(&tmp.path().join("other"));
        dir(&other.join(".git"));
        let nowhere = dir(&tmp.path().join("plain"));

        assert_eq!(locate(&repo, &repo), Place::Inside(PathBuf::new()));
        assert_eq!(
            locate(&repo, &deep),
            Place::Inside(PathBuf::from("crates/gf-app"))
        );
        assert_eq!(locate(&repo, &sub), Place::Other(sub.clone()));
        assert_eq!(locate(&repo, &sub_deep), Place::Other(sub_deep.clone()));
        assert_eq!(locate(&repo, &other), Place::Other(other.clone()));
        // The temp folder may itself sit in a repository; a fresh one does not.
        if !tmp.path().ancestors().any(|d| d.join(".git").exists()) {
            assert_eq!(locate(&repo, &nowhere), Place::NoRepo(nowhere.clone()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_way_into_the_repo_is_still_inside() {
        let tmp = tempfile::tempdir().expect("tmp");
        let repo = dir(&tmp.path().join("gf"));
        dir(&repo.join(".git"));
        dir(&repo.join("src"));
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&repo, &link).expect("symlink");
        // The tab opened the link; the shell reports the real folder.
        let real = repo.canonicalize().expect("real").join("src");
        assert_eq!(locate(&link, &real), Place::Inside(PathBuf::from("src")));
    }

    #[test]
    fn the_title_names_the_folder_and_warns_away_from_the_repo() {
        let root = Path::new("/w/gf");
        assert_eq!(
            Place::Inside(PathBuf::new()).label(root),
            Label {
                text: "gf".into(),
                away: false
            }
        );
        assert_eq!(
            Place::Inside(PathBuf::from("crates")).label(root),
            Label {
                text: "crates".into(),
                away: false
            }
        );
        let other = Place::Other(PathBuf::from("/w/other")).label(root);
        assert!(other.away);
        assert!(other.text.starts_with("≠ ") && other.text.ends_with("(other repo)"));
        let none = Place::NoRepo(PathBuf::from("/tmp/x")).label(root);
        assert!(none.away);
        assert!(none.text.ends_with("(no repo)"));
        let long = "/a".repeat(60);
        let long = Place::NoRepo(PathBuf::from(long)).label(root);
        assert!(long.text.contains('…'), "{}", long.text);
    }
}
