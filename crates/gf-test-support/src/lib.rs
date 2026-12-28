//! Throwaway git repositories for tests.
//!
//! Every git invocation ignores the developer's global/system config and uses
//! fixed author/committer identities and dates, so commit ids are reproducible
//! and tests behave the same locally and in CI.
//!
//! ```no_run
//! use gf_test_support::TestRepo;
//!
//! let repo = TestRepo::new();
//! repo.write("README.md", "hello\n");
//! repo.commit_all("initial");
//! repo.git(&["switch", "-c", "feature"]);
//! ```

// Test helpers fail fast: a broken fixture should abort the test immediately.
#![allow(clippy::unwrap_used)]

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use tempfile::TempDir;

/// A git repository in a temporary directory, deleted on drop.
#[derive(Debug)]
pub struct TestRepo {
    dir: TempDir,
    /// Increments per commit so each commit gets a distinct, fixed date.
    clock: AtomicU32,
}

/// Base timestamp for fixture commits: 2024-01-01T00:00:00Z.
const BASE_EPOCH: u32 = 1_704_067_200;

/// Also takes away the worktrees gf made for it: they go beside it.
impl Drop for TestRepo {
    fn drop(&mut self) {
        let mut name = self.path().file_name().unwrap_or_default().to_owned();
        name.push("-worktrees");
        let _ = std::fs::remove_dir_all(self.path().with_file_name(name));
    }
}

impl TestRepo {
    /// `git init` with `main` as the initial branch.
    pub fn new() -> Self {
        let repo = Self::empty_dir();
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    /// `git init --bare`, useful as a fake remote for push/fetch tests.
    pub fn new_bare() -> Self {
        let repo = Self::empty_dir();
        repo.git(&["init", "-q", "--bare", "-b", "main"]);
        repo
    }

    fn empty_dir() -> Self {
        Self {
            dir: tempfile::Builder::new()
                .prefix("gf-test-")
                .tempdir()
                .unwrap(),
            clock: AtomicU32::new(0),
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// A `git` command preconfigured to run in this repository in isolation.
    pub fn command(&self) -> Command {
        isolated_git(self.path(), self.clock.load(Ordering::SeqCst))
    }

    /// The complete environment this repository's git commands run with.
    /// Code under test that spawns git itself should clear its environment
    /// and use exactly these variables to get the same isolation.
    pub fn env(&self) -> Vec<(String, OsString)> {
        isolated_env(self.path(), self.clock.load(Ordering::SeqCst))
    }

    /// Runs git and returns stdout (trimmed). Panics with stderr on failure.
    pub fn git(&self, args: &[&str]) -> String {
        let out = self.command().args(args).output().unwrap();
        assert_success(args, &out);
        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
    }

    /// Runs git and returns the raw output without checking the exit code,
    /// for tests that expect failures (e.g. merge conflicts).
    pub fn git_output(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    /// Writes a file relative to the repository root, creating parent dirs.
    pub fn write(&self, rel: impl AsRef<Path>, contents: &str) -> PathBuf {
        let path = self.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, contents).unwrap();
        path
    }

    /// Stages everything and commits. Returns the new commit id.
    pub fn commit_all(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.clock.fetch_add(1, Ordering::SeqCst);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.head()
    }

    /// Appends `count` commits to the current branch, the i-th setting `file`
    /// to `"{i}\n"`, with one `git fast-import` instead of hundreds of git
    /// processes (slow on Windows). The work tree and index follow the new
    /// tip. Returns the new commit ids, oldest first.
    pub fn commit_many(&self, file: &str, count: usize) -> Vec<String> {
        if count == 0 {
            return Vec::new();
        }
        let branch = self.git(&["symbolic-ref", "HEAD"]);
        let parent = self.git_output(&["rev-parse", "--verify", "-q", "HEAD"]);
        let parent = parent
            .status
            .success()
            .then(|| String::from_utf8_lossy(&parent.stdout).trim().to_owned());

        let mut stream = String::new();
        for i in 0..count {
            let tick = self.clock.fetch_add(1, Ordering::SeqCst) + 1;
            let when = BASE_EPOCH + tick * 60;
            let message = format!("{file} {i}\n");
            let contents = format!("{i}\n");
            stream += &format!("commit {branch}\n");
            stream += &format!("author Test Author <author@example.com> {when} +0000\n");
            stream += &format!("committer Test Committer <committer@example.com> {when} +0000\n");
            stream += &format!("data {}\n{message}", message.len());
            if i == 0
                && let Some(parent) = &parent
            {
                stream += &format!("from {parent}\n");
            }
            stream += &format!(
                "M 100644 inline {file}\ndata {}\n{contents}\n",
                contents.len()
            );
        }

        let mut import = self
            .command()
            .args(["fast-import", "--quiet"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        import
            .stdin
            .take()
            .unwrap()
            .write_all(stream.as_bytes())
            .unwrap();
        assert_success(&["fast-import"], &import.wait_with_output().unwrap());

        self.git(&["reset", "-q", "--hard"]);
        let count = count.to_string();
        let ids = self.git(&["rev-list", "--reverse", "--max-count", &count, "HEAD"]);
        ids.lines().map(str::to_owned).collect()
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    /// An exact copy of this repository (working tree, index, history,
    /// config) in its own temp dir: cheaper than building it again.
    pub fn duplicate(&self) -> TestRepo {
        let copy = Self::empty_dir();
        copy_tree(self.path(), copy.path()).expect("copying the test repository");
        copy.clock
            .store(self.clock.load(Ordering::SeqCst), Ordering::SeqCst);
        copy
    }

    /// Creates a clone of this repository next to it (in its own temp dir).
    pub fn clone_repo(&self) -> TestRepo {
        let clone = Self::empty_dir();
        let out = isolated_git(clone.path(), 0)
            .args(["clone", "-q"])
            .arg(self.path())
            .arg(".")
            .output()
            .unwrap();
        assert_success(&["clone"], &out);
        clone
    }
}

impl Default for TestRepo {
    fn default() -> Self {
        Self::new()
    }
}

fn isolated_git(cwd: &Path, tick: u32) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .env_clear()
        .envs(isolated_env(cwd, tick));
    cmd
}

fn isolated_env(home: &Path, tick: u32) -> Vec<(String, OsString)> {
    let date = OsString::from(format!("@{} +0000", BASE_EPOCH + tick * 60));
    let s = |v: &str| OsString::from(v);
    vec![
        ("PATH".into(), git_path().to_owned()),
        ("HOME".into(), home.as_os_str().to_owned()),
        ("GIT_CONFIG_NOSYSTEM".into(), s("1")),
        ("GIT_CONFIG_GLOBAL".into(), s(null_device())),
        ("GIT_TERMINAL_PROMPT".into(), s("0")),
        ("GIT_AUTHOR_NAME".into(), s("Test Author")),
        ("GIT_AUTHOR_EMAIL".into(), s("author@example.com")),
        ("GIT_AUTHOR_DATE".into(), date.clone()),
        ("GIT_COMMITTER_NAME".into(), s("Test Committer")),
        ("GIT_COMMITTER_EMAIL".into(), s("committer@example.com")),
        ("GIT_COMMITTER_DATE".into(), date),
        ("LC_ALL".into(), s("C")),
    ]
}

/// The `PATH` for a git that runs with a cleared environment: the inherited
/// one, with the real git ahead of macOS' `/usr/bin/git`. That one only
/// starts Xcode's git, and without the caller's environment it looks Xcode up
/// again for every command: about 300 ms where the real git takes 6.
pub fn git_path() -> &'static OsStr {
    static PATH: OnceLock<OsString> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        #[cfg(target_os = "macos")]
        if let Some(path) = past_the_xcode_shim(&path) {
            return path;
        }
        path
    })
}

/// `path` with the folder of Xcode's git in front, or `None` when its first
/// git is another one (Homebrew's, say) or there is no Xcode git to find.
#[cfg(target_os = "macos")]
fn past_the_xcode_shim(path: &OsStr) -> Option<OsString> {
    let first = std::env::split_paths(path).find(|dir| dir.join("git").is_file())?;
    if first != Path::new("/usr/bin") {
        return None;
    }
    let found = Command::new("/usr/bin/xcrun")
        .args(["-f", "git"])
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let git = PathBuf::from(String::from_utf8(found.stdout).ok()?.trim());
    let real = git.is_file().then(|| git.parent())??.to_owned();
    std::env::join_paths(std::iter::once(real).chain(std::env::split_paths(path))).ok()
}

/// Copies `from`'s contents into `to` like `cp -Rp`: files keep their
/// modification time, so the copied index still matches the working tree.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            std::fs::create_dir_all(&dest)?;
            copy_tree(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest)?;
            let meta = entry.metadata()?;
            // Read-only files are git's objects and packs, whose time git
            // never compares; the rest (work tree, index) keep theirs.
            if !meta.permissions().readonly() {
                std::fs::File::options()
                    .write(true)
                    .open(&dest)?
                    .set_modified(meta.modified()?)?;
            }
        } else {
            copy_link(&entry.path(), &dest)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
}

#[cfg(not(unix))]
fn copy_link(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to).map(drop)
}

/// `path` without Windows' `\\?\` prefix, which `canonicalize` adds and
/// git does not understand. Unchanged elsewhere.
pub fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) && !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

fn assert_success(args: &[&str], out: &Output) {
    assert!(
        out.status.success(),
        "git {} failed ({}):\n{}",
        args.join(" "),
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_are_reproducible() {
        let make = || {
            let repo = TestRepo::new();
            repo.write("a.txt", "a\n");
            repo.commit_all("first")
        };
        assert_eq!(make(), make());
    }

    #[test]
    fn branches_and_clones() {
        let repo = TestRepo::new();
        repo.write("src/lib.rs", "// lib\n");
        let first = repo.commit_all("first");
        repo.git(&["switch", "-q", "-c", "feature"]);
        repo.write("src/lib.rs", "// changed\n");
        repo.commit_all("second");

        assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]), "2");
        assert_eq!(repo.git(&["rev-parse", "main"]), first);

        let clone = repo.clone_repo();
        assert_eq!(clone.git(&["rev-parse", "origin/feature"]), repo.head());
    }

    #[test]
    fn many_commits_come_from_one_import() {
        let repo = TestRepo::new();
        repo.write("a.txt", "a\n");
        let first = repo.commit_all("first");
        let ids = repo.commit_many("f.txt", 5);
        assert_eq!(ids.len(), 5);
        assert_eq!(ids.last(), Some(&repo.head()));
        assert_eq!(repo.git(&["rev-parse", &format!("{}^", ids[0])]), first);
        assert_eq!(repo.git(&["status", "--porcelain"]), "");
        assert_eq!(
            std::fs::read_to_string(repo.path().join("f.txt")).unwrap(),
            "4\n"
        );
        // The next ordinary commit follows on with a later date.
        let next = repo.commit_all("after");
        assert_eq!(repo.git(&["rev-parse", &format!("{next}^")]), ids[4]);

        let fresh = TestRepo::new();
        assert_eq!(fresh.commit_many("f.txt", 3).len(), 3);
        assert_eq!(fresh.git(&["rev-list", "--count", "HEAD"]), "3");
    }

    #[cfg(target_os = "macos")] // Only macOS has the shim.
    #[test]
    fn git_runs_without_the_xcode_shim_unless_another_git_comes_first() {
        let own = tempfile::tempdir().unwrap();
        std::fs::write(own.path().join("git"), "").unwrap();
        let path = std::env::join_paths([own.path(), Path::new("/usr/bin")]).unwrap();
        assert_eq!(past_the_xcode_shim(&path), None, "the developer's own git");

        // `None` too on a Mac whose git is not Xcode's.
        if let Some(path) = past_the_xcode_shim(OsStr::new("/usr/bin:/bin")) {
            let dirs: Vec<_> = std::env::split_paths(&path).collect();
            assert!(dirs[0].join("git").is_file());
            assert_ne!(dirs[0], Path::new("/usr/bin"));
            assert_eq!(dirs[1..], [Path::new("/usr/bin"), Path::new("/bin")]);
        }
    }

    #[test]
    fn expected_failures_are_observable() {
        let repo = TestRepo::new();
        let out = repo.git_output(&["rev-parse", "does-not-exist"]);
        assert!(!out.status.success());
    }
}
