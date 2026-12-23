//! Why a hosting service did not do what it was asked.

use std::time::Duration;

/// A failed request, told apart by what the caller can do about it.
///
/// `Clone` so it can travel in a UI message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostingError {
    /// The token is missing, expired or revoked (401): log in again.
    #[error("the server refused the token")]
    Refused,
    /// The token or the account may not do this (403).
    #[error("not allowed: {0}")]
    Forbidden(String),
    /// Nothing there, or a private project this token cannot see (404).
    #[error("not found, or this account cannot see it")]
    NotFound,
    /// The change moved on since it was read, usually a new push: reload it.
    #[error("it changed on the server: {0}")]
    Outdated(String),
    /// The server understood and said no (failed validation, a branch rule).
    #[error("{0}")]
    Rejected(String),
    /// Too many requests; the server may say how long to wait.
    #[error("the server's request limit is used up")]
    RateLimited { retry_after: Option<Duration> },
    /// This server, plan or project cannot do it.
    #[error("not supported: {0}")]
    Unsupported(String),
    /// No answer: offline, a proxy, a timeout, or a server error (5xx).
    #[error("could not reach the server: {0}")]
    Unavailable(String),
    /// The answer was not what the API documents.
    #[error("unexpected answer: {0}")]
    Unexpected(String),
}
