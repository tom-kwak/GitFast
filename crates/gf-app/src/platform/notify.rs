//! Banners in the system's notification center. Only macOS has them so
//! far; elsewhere, and where the user does not allow them, [`show`] says
//! that nothing was shown and the caller finds another way.

/// What a banner about a shell says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    /// The shell a click on it shows.
    pub shell: u64,
    /// New for each banner of this run.
    pub number: u64,
    pub title: String,
    pub body: String,
    pub sound: bool,
}

/// Whether this system can show banners, so there is something to set.
pub const AVAILABLE: bool = cfg!(target_os = "macos");

/// The name of a banner in the system's center. The process is in it: a
/// click on a banner of an earlier run must not show a shell of this one.
#[cfg(any(target_os = "macos", test))]
fn id(shell: u64, number: u64) -> String {
    format!("gf-{}-{shell}-{number}", std::process::id())
}

/// The shell of the banner `id`, if this run showed it.
#[cfg(any(target_os = "macos", test))]
fn shell_of(id: &str) -> Option<u64> {
    let rest = id.strip_prefix(&format!("gf-{}-", std::process::id()))?;
    rest.split_once('-')?.0.parse().ok()
}

#[cfg(target_os = "macos")]
mod clicks {
    use std::collections::VecDeque;
    use std::sync::{Mutex, PoisonError};

    use tokio::sync::Notify;

    static QUEUE: Mutex<VecDeque<u64>> = Mutex::new(VecDeque::new());
    static ADDED: Notify = Notify::const_new();

    pub fn report(id: &str) {
        if let Some(shell) = super::shell_of(id) {
            QUEUE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(shell);
            ADDED.notify_one();
        }
    }

    pub async fn next() -> u64 {
        loop {
            let first = QUEUE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            match first {
                Some(shell) => return shell,
                None => ADDED.notified().await,
            }
        }
    }
}

/// Gets banners ready. Call on the UI thread once the window is open.
pub fn install() {
    #[cfg(target_os = "macos")]
    if !gf_macos_notify::install(clicks::report) && !cfg!(test) {
        tracing::info!("not run from an app bundle: no notifications");
    }
}

/// Shows `banner`. Returns whether the system took it.
#[cfg(target_os = "macos")]
pub async fn show(banner: Banner) -> bool {
    let (done, shown) = tokio::sync::oneshot::channel();
    let native = gf_macos_notify::Banner {
        id: id(banner.shell, banner.number),
        title: banner.title,
        body: banner.body,
        sound: banner.sound,
    };
    gf_macos_notify::show(native, move |ok| {
        let _ = done.send(ok);
    });
    shown.await.unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub async fn show(_: Banner) -> bool {
    false
}

/// Takes a banner back: what it said is no longer so.
#[cfg(target_os = "macos")]
pub fn withdraw(shell: u64, number: u64) {
    gf_macos_notify::withdraw(&id(shell, number));
}

#[cfg(not(target_os = "macos"))]
pub fn withdraw(_: u64, _: u64) {}

/// Waits for the next banner clicked: the shell it was about.
pub async fn clicked() -> u64 {
    #[cfg(target_os = "macos")]
    return clicks::next().await;
    #[cfg(not(target_os = "macos"))]
    std::future::pending().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_banner_names_its_shell_to_the_run_that_showed_it() {
        assert_eq!(shell_of(&id(42, 7)), Some(42));
        assert_eq!(shell_of("gf-0-42-7"), None);
        assert_eq!(shell_of("something else"), None);
    }
}
