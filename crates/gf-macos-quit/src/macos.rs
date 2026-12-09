use std::sync::OnceLock;

use objc2::ffi;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{msg_send_id, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use objc2_foundation::MainThreadMarker;

/// Asked on the main thread each time AppKit wants to quit.
static HOLD: OnceLock<fn() -> bool> = OnceLock::new();

/// From now on `terminate:` asks `hold` first: `true` cancels the quit (the
/// app then quits by itself once the user agrees), `false` lets it through.
///
/// Returns whether the delegate asks. It does not off the main thread,
/// before the event loop set a delegate, or when that delegate already
/// answers `applicationShouldTerminate:`.
pub fn install(hold: fn() -> bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `delegate` takes nothing and returns an object or nil.
    let delegate: Option<objc2::rc::Retained<AnyObject>> = unsafe { msg_send_id![&app, delegate] };
    let Some(delegate) = delegate else {
        return false;
    };
    if HOLD.set(hold).is_err() {
        return true;
    }
    let class = std::ptr::from_ref(delegate.class()).cast_mut();
    let method: extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
    // SAFETY: the class is alive for the whole process, and `method` has the
    // signature the type string says: it returns an NSUInteger
    // (NSApplicationTerminateReply) and takes self, _cmd and the sender.
    let added = unsafe {
        let imp: Imp = std::mem::transmute::<
            extern "C" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(method);
        ffi::class_addMethod(
            class.cast(),
            sel!(applicationShouldTerminate:).as_ptr(),
            Some(imp),
            c"Q@:@".as_ptr(),
        )
    };
    added != ffi::NO
}

extern "C" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    let reply = if HOLD.get().is_some_and(|hold| hold()) {
        NSApplicationTerminateReply::NSTerminateCancel
    } else {
        NSApplicationTerminateReply::NSTerminateNow
    };
    reply.0
}
