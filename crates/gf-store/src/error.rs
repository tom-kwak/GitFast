use std::io;
use std::sync::Arc;

/// Why the store could not do what was asked. The backend's own errors do not
/// show through.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// Another write, of this gf or another, did not finish in time.
    #[error("the store is busy")]
    Busy,
    /// The file cannot be opened as it is, though it may be fine: another
    /// version of gf has it, or it is already open.
    #[error("the store cannot be opened: {0}")]
    Unavailable(String),
    /// The file is not a database that can be read.
    #[error("the store is damaged: {0}")]
    Damaged(String),
    #[error("the store: {0}")]
    Io(Arc<io::Error>),
    /// A row that does not read as what its collection holds.
    #[error("a row of {collection} cannot be read: {message}")]
    Decode {
        collection: &'static str,
        message: String,
    },
    #[error("the store: {0}")]
    Other(String),
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(Arc::new(error))
    }
}
