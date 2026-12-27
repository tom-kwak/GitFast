//! gf's banners in the macOS Notification Center.
//!
//! An ad-hoc signed app may show them, but only as an app: a bare binary
//! (`cargo run`, a test) has no bundle, and asking for the notification
//! center there raises an exception. [`install`] says whether there is one.
//!
//! Empty on other systems.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{Banner, install, show, withdraw};
