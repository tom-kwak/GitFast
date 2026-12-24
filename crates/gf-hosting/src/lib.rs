//! Shared account models and interfaces for Git hosting providers.
//!
//! The app talks to a service only through [`Hosting`] and
//! [`HostingAccount`]; which service it is stays in the provider crates.

mod account;
pub mod api;
mod error;
mod host;
pub mod http;
pub mod model;
mod provider;
pub mod remote;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod time;

pub use account::Account;
pub use api::{ApiError, TokenOwner, UserApi};
pub use error::HostingError;
pub use host::{Hosting, HostingAccount, Reply};
pub use provider::{HostingProvider, ProviderKind, Providers, TokenSetup};
