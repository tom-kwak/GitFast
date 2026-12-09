//! Quits that do not come through the window or gf's keys. On macOS the
//! menu's Quit (and so ⌘Q), the Dock and logging out go to AppKit's
//! `terminate:`; elsewhere every way out closes the window.

use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;

/// Quitting now would stop something (kept current by the app).
static AT_STAKE: AtomicBool = AtomicBool::new(false);
static REQUESTED: Notify = Notify::const_new();

/// Starts holding back the system's quit while something is at stake. Call
/// on the UI thread once the window is open.
pub fn guard() {
    #[cfg(target_os = "macos")]
    if !gf_macos_quit::install(hold) && !cfg!(test) {
        tracing::warn!("the menu's Quit will not ask before quitting");
    }
}

/// Says whether quitting would stop something. With nothing to lose the
/// system quits right away, so an idle gf never holds up a logout.
pub fn set_at_stake(at_stake: bool) {
    AT_STAKE.store(at_stake, Ordering::Relaxed);
}

/// Waits for the next quit that was held back.
pub async fn requested() {
    REQUESTED.notified().await;
}

#[cfg(target_os = "macos")]
fn hold() -> bool {
    let hold = AT_STAKE.load(Ordering::Relaxed);
    if hold {
        REQUESTED.notify_one();
    }
    hold
}
