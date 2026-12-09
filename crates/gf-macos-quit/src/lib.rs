//! AppKit quits an app through `terminate:` (the menu's Quit and its ⌘Q,
//! the Dock, logging out) without going through the window or its keys, and
//! winit's application delegate has no say in it. [`install`] adds
//! `applicationShouldTerminate:` to that delegate so the app can hold the
//! quit back and ask first.
//!
//! Empty on other systems.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::install;
