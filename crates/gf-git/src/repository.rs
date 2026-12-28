use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use gf_core::model::{RepoHandle, RepoId};
use gf_core::tool_path::without_verbatim;
use gf_core::{GfError, Result};

use crate::backend::CliBackend;
use crate::cli::{GitCommand, GitOutput, GitRunner, RunOptions};

/// Where a repository's main working tree is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainTree {
    /// Its folder.
    Folder(PathBuf),
    /// There is none: the repository is bare, in this folder.
    Bare(PathBuf),
    /// Git does not record it: this is a linked tree of a repository made
    /// with `--separate-git-dir`.
    Unknown,
}

/// [`Repository::common_dir`] of the repository `folder` is in, without
/// opening it; `None` when no folder above it has a `.git`.
pub async fn common_dir_of(folder: &Path) -> Option<PathBuf> {
    let folder = tokio::fs::canonicalize(folder).await.ok()?;
    for dir in folder.ancestors() {
        let entry = dir.join(".git");
        // A linked tree and a submodule have a file that names the git dir.
        let git_dir = match tokio::fs::read_to_string(&entry).await {
            Ok(text) => match text.strip_prefix("gitdir:") {
                Some(path) => dir.join(path.trim()),
                None => continue,
            },
            Err(_) => entry,
        };
        // As git does, pass over a `.git` that is no repository.
        if tokio::fs::symlink_metadata(git_dir.join("HEAD"))
            .await
            .is_err()
        {
            continue;
        }
        let common = crate::remote_tags::common_dir(&git_dir).await;
        return Some(tokio::fs::canonicalize(&common).await.unwrap_or(common));
    }
    None
}

/// An opened repository: the UI's entry point. Each git command is a method
/// (see `routes.rs`) served by the backend chosen for it — the git CLI or
/// gix; anything without a dedicated method can be executed with
/// [`Repository::run`].
#[derive(Debug, Clone)]
pub struct Repository {
    pub(crate) cli: CliBackend,
    #[cfg(feature = "gix")]
    pub(crate) gix: Option<crate::backend::GixBackend>,
    /// Fetch through gix (setting `git.gix_fetch`; needs feature
    /// `gix-fetch`). Off by default.
    pub(crate) gix_fetch: bool,
    /// A linked working tree (`git worktree add`), not the main one.
    pub(crate) linked: bool,
    /// The git dir every tree of the repository shares (refs, the list of
    /// worktrees), with symlinks resolved so trees can be matched.
    pub(crate) common_dir: PathBuf,
    pub(crate) main_tree: MainTree,
    /// The tree of the outermost repository this one is a submodule in.
    pub(crate) superproject: Option<PathBuf>,
}

impl Repository {
    /// Opens the repository containing `path` (any directory inside the
    /// working tree, the working tree root, or a bare repository).
    pub async fn open(path: impl AsRef<Path>, runner: GitRunner) -> Result<Self> {
        let path = path.as_ref();
        // One process for all four: in a bare repository (or inside
        // `.git`) git prints the first two answers, then fails on
        // `--show-toplevel`. The last prints nothing outside a submodule.
        let probe = GitCommand::new([
            "rev-parse",
            "--is-bare-repository",
            "--absolute-git-dir",
            "--show-toplevel",
            "--show-superproject-working-tree",
        ])
        .current_dir(path)
        .read_only()
        .allow_failure();
        let out = runner.run(&probe).await?;
        let stdout = out.stdout_str();
        let mut lines = stdout.lines();
        let is_bare = match lines.next() {
            Some("true") => true,
            Some("false") => false,
            _ => return Err(GfError::NotARepository(path.to_path_buf())),
        };
        let git_dir = PathBuf::from(
            lines
                .next()
                .ok_or_else(|| GfError::parse("rev-parse", stdout.clone()))?,
        );

        let workdir = if is_bare {
            None
        } else if out.success() {
            let top = lines
                .next()
                .ok_or_else(|| GfError::parse("rev-parse", stdout.clone()))?;
            Some(PathBuf::from(top))
        } else {
            // Not bare and no work tree (run inside `.git`): ask again on
            // its own, so the error is git's own.
            let top = runner
                .run(
                    &GitCommand::new(["rev-parse", "--show-toplevel"])
                        .current_dir(path)
                        .read_only(),
                )
                .await?;
            Some(PathBuf::from(top.stdout_str().trim_end()))
        };

        // A linked tree's git dir (`.git/worktrees/<name>`) points at the
        // shared one through `commondir`; the main tree's has none.
        let common = tokio::fs::read_to_string(git_dir.join("commondir"))
            .await
            .ok()
            .map(|c| git_dir.join(c.trim_end()));
        let linked = common.is_some();
        let common_dir = common.unwrap_or_else(|| git_dir.clone());
        let common_dir = tokio::fs::canonicalize(&common_dir)
            .await
            .unwrap_or(common_dir);
        let main_tree = match &workdir {
            Some(_) if linked => main_tree_of(&common_dir, &runner).await,
            Some(top) => MainTree::Folder(top.clone()),
            None => MainTree::Bare(without_verbatim(common_dir.clone())),
        };
        let superproject = match &main_tree {
            MainTree::Folder(_) if !linked && out.success() => lines.next().map(PathBuf::from),
            // The probe ran in another folder than the main tree.
            MainTree::Folder(top) => superproject_of(top, &runner).await,
            MainTree::Bare(_) | MainTree::Unknown => None,
        };
        let superproject = match superproject {
            Some(parent) => Some(outermost(parent, &runner).await),
            None => None,
        };
        let handle = RepoHandle {
            id: RepoId::new(),
            workdir,
            git_dir,
        };
        Ok(Self {
            #[cfg(feature = "gix")]
            gix: if cli_only() {
                None
            } else {
                crate::backend::GixBackend::open(&handle.git_dir, runner.clone(), handle.id)
            },
            cli: CliBackend::new(handle, runner),
            gix_fetch: false,
            linked,
            common_dir,
            main_tree,
            superproject,
        })
    }

    /// Lets `fetch` use gix (with the CLI as fallback). Without the
    /// `gix-fetch` feature this changes nothing.
    #[must_use]
    pub fn with_gix_fetch(mut self, on: bool) -> Self {
        self.gix_fetch = on;
        self
    }

    /// Whether this is a linked working tree rather than the main one.
    pub fn is_linked_worktree(&self) -> bool {
        self.linked
    }

    /// The git dir all trees of this repository share: equal for the tabs
    /// of its main tree and of its linked trees.
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// The repository's main working tree, whichever tree this is. Paths
    /// are in the form git takes (unlike [`Self::common_dir`] on Windows).
    pub fn main_tree(&self) -> &MainTree {
        &self.main_tree
    }

    /// The working tree this repository's main tree is inside of as a
    /// submodule: the outermost one, when submodules are nested.
    pub fn superproject(&self) -> Option<&Path> {
        self.superproject.as_deref()
    }

    pub fn handle(&self) -> &RepoHandle {
        self.cli.handle()
    }

    /// The backends behind this repository, to compare their answers
    /// (contract tests). The gix one is `None` when `GF_GIT_BACKEND=cli`
    /// is set or gix could not open the repository.
    #[cfg(feature = "gix")]
    pub fn backends(&self) -> (&CliBackend, Option<&crate::backend::GixBackend>) {
        (&self.cli, self.gix.as_ref())
    }

    pub fn id(&self) -> RepoId {
        self.cli.handle().id
    }

    pub fn runner(&self) -> &GitRunner {
        self.cli.runner()
    }

    /// Directory git commands run in: the working tree, or the git dir for
    /// bare repositories.
    pub fn cwd(&self) -> &Path {
        self.cli.cwd()
    }

    /// A command bound to this repository (cwd + repo id for event tagging).
    pub fn command<I, S>(&self, args: I) -> GitCommand
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.cli.command(args)
    }

    /// Runs any git subcommand in this repository. This is the generic path
    /// behind the command palette and the "all git commands" support.
    pub async fn run<I, S>(&self, args: I) -> Result<GitOutput>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.runner().run(&self.command(args).echo_stdout()).await
    }

    pub async fn run_command(&self, cmd: &GitCommand, opts: RunOptions) -> Result<GitOutput> {
        self.runner().run_with(cmd, opts).await
    }
}

/// `GF_GIT_BACKEND=cli` turns gix off: every command uses the git CLI.
#[cfg(feature = "gix")]
fn cli_only() -> bool {
    std::env::var("GF_GIT_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("cli"))
}

/// The working tree that has the one at `tree` as a submodule.
async fn superproject_of(tree: &Path, runner: &GitRunner) -> Option<PathBuf> {
    let probe = GitCommand::new(["rev-parse", "--show-superproject-working-tree"])
        .current_dir(tree)
        .read_only()
        .allow_failure();
    let out = runner.run(&probe).await.ok()?;
    out.stdout_str().lines().next().map(PathBuf::from)
}

/// Follows submodules up from `tree` to the repository that is not one.
async fn outermost(mut tree: PathBuf, runner: &GitRunner) -> PathBuf {
    while let Some(parent) = superproject_of(&tree, runner).await {
        tree = parent;
    }
    tree
}

/// The main tree of the repository whose git dir is `common`, asked from a
/// linked tree. Git is asked, as `core.worktree` may name any folder (a
/// submodule's git dir is in `.git/modules`; a `.git` can have one too).
async fn main_tree_of(common: &Path, runner: &GitRunner) -> MainTree {
    let common = without_verbatim(common.to_path_buf());
    // Without `core.worktree`, git answers the folder it runs in: the git
    // dir itself.
    let probe = GitCommand::new(["rev-parse", "--is-bare-repository", "--show-toplevel"])
        .current_dir(&common)
        .env("GIT_DIR", &common)
        .read_only()
        .allow_failure();
    let out = runner.run(&probe).await;
    let stdout = out.map(|o| o.stdout_str()).unwrap_or_default();
    let mut lines = stdout.lines();
    match (lines.next(), lines.next()) {
        (Some("true"), _) => return MainTree::Bare(common),
        (Some("false"), Some(top)) if Path::new(top) != common => {
            return MainTree::Folder(PathBuf::from(top));
        }
        _ => {}
    }
    // `<repo>/.git` is in its tree. (A `--separate-git-dir` that is itself
    // named `.git` looks the same: git does not record the difference.)
    match common.parent() {
        Some(parent) if common.file_name().is_some_and(|n| n == ".git") => {
            MainTree::Folder(parent.to_path_buf())
        }
        _ => MainTree::Unknown,
    }
}
