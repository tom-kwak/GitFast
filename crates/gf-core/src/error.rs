use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Result alias used across gf crates.
pub type Result<T, E = GfError> = std::result::Result<T, E>;

/// Errors shared by every layer. Crates with richer failure modes (hosting,
/// auth) define their own error and convert into this one at their boundary.
///
/// `Clone` so a result can travel in a UI message and still be told apart by
/// kind (`Cancelled`, `DiffTooLarge`, …) instead of by its wording.
#[derive(Debug, Clone, thiserror::Error)]
pub enum GfError {
    #[error("I/O error: {0}")]
    Io(#[source] Arc<std::io::Error>),

    /// A file operation failed on `path` (see [`IoResultExt::at`]). The
    /// message carries the OS error; it rarely has a cause of its own.
    #[error("{}: {error}", path.display())]
    IoAt {
        path: PathBuf,
        error: Arc<std::io::Error>,
    },

    #[error("`{}` failed with exit code {exit_code:?}: {stderr}", argv.join(" "))]
    GitCommand {
        argv: Vec<String>,
        exit_code: Option<i32>,
        stderr: String,
    },

    #[error("failed to parse {what}: {detail}")]
    Parse { what: &'static str, detail: String },

    #[error("invalid object id: {0}")]
    InvalidOid(String),

    #[error("not a git repository: {}", .0.display())]
    NotARepository(PathBuf),

    #[error("file exceeds the preview size limit")]
    FilePreviewTooLarge,

    /// A file to overwrite is not what it was when it was read.
    #[error("the file changed on disk since it was opened")]
    ChangedOnDisk,

    /// A command printed more than the caller allowed (`limit` bytes).
    #[error("git output exceeds the {} MiB limit", limit / (1024 * 1024))]
    OutputTooLarge { limit: usize },

    /// A diff larger than the diff limit (`limit` bytes): too large to show.
    #[error("diff is over {} MiB, too large to show", limit / (1024 * 1024))]
    DiffTooLarge { limit: usize },

    /// A working tree was made, and only the record of the branch it goes back
    /// into was not (`why`): what was asked for is there.
    #[error("the worktree was made, but its base `{base}` was not recorded: {why}")]
    BaseNotKept { base: String, why: String },

    #[error("operation cancelled")]
    Cancelled,

    #[error("not supported: {0}")]
    Unsupported(&'static str),

    /// gix failed. Keeps gix's error, so its causes stay readable
    /// ([`std::error::Error::source`]) in logs and tests.
    #[error(transparent)]
    Gix(GixError),

    #[error("{0}")]
    Other(String),
}

/// An error from gix, shown as `gix: <what failed>`. Its
/// [`source`](std::error::Error::source) is gix's own cause, so a log line
/// carries the whole chain without repeating the top message.
#[derive(Debug, Clone)]
pub struct GixError(Arc<dyn std::error::Error + Send + Sync>);

impl GixError {
    pub fn new(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Arc::new(error))
    }

    /// gix's own error, to tell its kinds apart with `downcast_ref`.
    pub fn inner(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        &*self.0
    }
}

impl std::fmt::Display for GixError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "gix: {}", self.0)
    }
}

impl std::error::Error for GixError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

impl From<std::io::Error> for GfError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(Arc::new(e))
    }
}

/// Names the file an I/O error is about: `fs::write(&p, b).at(&p)?` fails
/// with `<path>: <why>` instead of a bare `Permission denied`.
pub trait IoResultExt<T> {
    fn at(self, path: impl AsRef<Path>) -> Result<T>;
}

impl<T> IoResultExt<T> for std::io::Result<T> {
    fn at(self, path: impl AsRef<Path>) -> Result<T> {
        self.map_err(|error| GfError::IoAt {
            path: path.as_ref().to_path_buf(),
            error: Arc::new(error),
        })
    }
}

impl GfError {
    pub fn parse(what: &'static str, detail: impl Into<String>) -> Self {
        Self::Parse {
            what,
            detail: detail.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_error_names_the_file() {
        let path = std::env::temp_dir().join("gf-no-such-dir/settings.toml");
        let e = std::fs::read(&path).at(&path).expect_err("missing file");
        let text = e.to_string();
        assert!(text.starts_with(&format!("{}: ", path.display())), "{text}");
        assert!(
            matches!(&e, GfError::IoAt { error, .. } if error.kind() == std::io::ErrorKind::NotFound)
        );
    }

    use std::error::Error;

    use super::*;

    /// gix's error, as gix reports it: what failed, caused by why.
    #[derive(Debug, thiserror::Error)]
    #[error("could not open the index")]
    struct Outer(#[source] std::io::Error);

    #[test]
    fn a_gix_error_keeps_its_causes_without_repeating_itself() {
        let e = GfError::Gix(GixError::new(Outer(std::io::Error::other("disk gone"))));
        assert_eq!(e.to_string(), "gix: could not open the index");
        let mut chain = Vec::new();
        let mut cause = e.source();
        while let Some(c) = cause {
            chain.push(c.to_string());
            cause = c.source();
        }
        assert_eq!(chain, ["disk gone"]);
        let GfError::Gix(gix) = &e else {
            panic!("not a gix error: {e:?}")
        };
        assert!(gix.inner().downcast_ref::<Outer>().is_some());
    }
}
