//! The UI thread's run loop, for noticing freezes (`app/stall.rs`). Only
//! macOS lets gf follow it: winit runs its own loop on Windows and has no
//! hook there.

use std::time::Duration;

/// Calls `report` on the UI thread with how long each turn of its loop
/// took. Call it once the window is open; later calls do nothing.
pub fn watch(report: fn(Duration)) {
    #[cfg(target_os = "macos")]
    gf_macos_runloop::watch(report);
    #[cfg(not(target_os = "macos"))]
    let _ = report;
}
