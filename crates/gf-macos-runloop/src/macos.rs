use std::cell::Cell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use objc2_core_foundation::{
    CFIndex, CFRunLoop, CFRunLoopActivity, CFRunLoopObserver, kCFRunLoopCommonModes,
};

static REPORT: OnceLock<fn(Duration)> = OnceLock::new();

std::thread_local! {
    /// When the loop was last seen at one of its steps.
    static SEEN: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Calls `report` on the main thread after each step of its run loop with
/// how long the step took; time asleep is left out. Call it once the
/// window is open: observers of one order run in the order they were
/// added, and winit's, which does the app's work, has to come first.
/// Returns whether it now watches (`false` also when it already did).
pub fn watch(report: fn(Duration)) -> bool {
    if REPORT.set(report).is_err() {
        return false;
    }
    let Some(main) = CFRunLoop::main() else {
        return false;
    };
    // SAFETY: the callback has the signature asked for and uses neither the
    // observer nor the context, which is null as the API allows.
    let observer = unsafe {
        CFRunLoopObserver::new(
            None,
            CFRunLoopActivity::AllActivities.bits(),
            true,
            CFIndex::MAX,
            Some(step),
            std::ptr::null_mut(),
        )
    };
    // SAFETY: a constant of the system, never written.
    let modes = unsafe { kCFRunLoopCommonModes };
    main.add_observer(observer.as_deref(), modes);
    observer.is_some()
}

unsafe extern "C-unwind" fn step(
    _: *mut CFRunLoopObserver,
    activity: CFRunLoopActivity,
    _: *mut c_void,
) {
    let now = Instant::now();
    let before = SEEN.replace(Some(now));
    // What ends with waking up was sleep.
    if activity != CFRunLoopActivity::AfterWaiting
        && let (Some(before), Some(report)) = (before, REPORT.get())
    {
        report(now - before);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use objc2_core_foundation::{CFRunLoopRunResult, kCFRunLoopDefaultMode};

    use super::*;

    static STEPS: Mutex<Vec<Duration>> = Mutex::new(Vec::new());

    /// The loop of this thread, since a test does not run on the main one.
    #[test]
    fn sleep_is_not_reported() {
        assert!(
            REPORT
                .set(|took| STEPS.lock().expect("steps").push(took))
                .is_ok()
        );
        // SAFETY: as in `watch`.
        let observer = unsafe {
            CFRunLoopObserver::new(
                None,
                CFRunLoopActivity::AllActivities.bits(),
                true,
                CFIndex::MAX,
                Some(step),
                std::ptr::null_mut(),
            )
        };
        let here = CFRunLoop::current().expect("a run loop");
        // SAFETY: constants of the system, never written.
        let mode = unsafe { kCFRunLoopDefaultMode };
        here.add_observer(observer.as_deref(), mode);
        // A timer far off gives the loop something to wait for.
        // SAFETY: the callback does nothing with its arguments.
        let timer = unsafe {
            objc2_core_foundation::CFRunLoopTimer::new(
                None,
                f64::MAX,
                0.0,
                0,
                0,
                Some(nothing),
                std::ptr::null_mut(),
            )
        };
        here.add_timer(timer.as_deref(), mode);
        let slept = Instant::now();
        let end = CFRunLoop::run_in_mode(mode, 0.3, false);
        assert_eq!(end, CFRunLoopRunResult::TimedOut);
        assert!(slept.elapsed() >= Duration::from_millis(250));

        let steps = STEPS.lock().expect("steps");
        assert!(!steps.is_empty(), "the loop was not followed");
        assert!(
            steps.iter().all(|took| *took < Duration::from_millis(150)),
            "sleep was taken for work: {steps:?}"
        );
    }

    unsafe extern "C-unwind" fn nothing(
        _: *mut objc2_core_foundation::CFRunLoopTimer,
        _: *mut c_void,
    ) {
    }
}
