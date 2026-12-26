//! How long the main thread was held between two turns of its run loop.
//! Everything the window does (events, layout, drawing, waiting for the
//! GPU) happens there, so a long hold is what the user sees as a freeze.
//!
//! Empty on other systems.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::watch;
