//! Shared account models and interfaces for Git hosting providers.

mod account;
pub mod api;
mod provider;

pub use account::Account;
pub use api::{ApiError, TokenOwner, UserApi};
pub use provider::{HostingProvider, ProviderKind, Providers, TokenSetup};
