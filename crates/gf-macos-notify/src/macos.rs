use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock, PoisonError};

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{ClassType, DeclaredClass, declare_class, msg_send_id, mutability};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSString,
};
use objc2_user_notifications::{
    UNAlertStyle, UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationDefaultActionIdentifier, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

/// Told the id of the banner that was clicked. Set once there is a center.
static CLICKED: OnceLock<fn(&str)> = OnceLock::new();

/// What a banner says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    /// Must be new for each banner: macOS takes one with the id of a banner
    /// still in the center as a quiet edit of it, without showing anything.
    pub id: String,
    pub title: String,
    pub body: String,
    pub sound: bool,
}

declare_class!(
    /// Hears of clicks on the banners.
    struct Delegate;

    // SAFETY: NSObject has no subclassing requirements, the class has no
    // state (so any thread may call it), and it has no `Drop`.
    unsafe impl ClassType for Delegate {
        type Super = NSObject;
        type Mutability = mutability::InteriorMutable;
        const NAME: &'static str = "GfNotificationDelegate";
    }

    impl DeclaredClass for Delegate {}

    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the signature is that of the protocol's method.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:)]
        fn clicked(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &Block<dyn Fn()>,
        ) {
            // SAFETY: plain getters, and a constant of the framework.
            let id = unsafe {
                (*response.actionIdentifier() == *UNNotificationDefaultActionIdentifier)
                    .then(|| response.notification().request().identifier())
            };
            if let (Some(id), Some(clicked)) = (id, CLICKED.get()) {
                clicked(&id.to_string());
            }
            done.call(());
        }
    }
);

fn center() -> Retained<UNUserNotificationCenter> {
    // SAFETY: only called once `install` found the app's bundle, without
    // which this raises. The center may be used from any thread.
    unsafe { UNUserNotificationCenter::currentNotificationCenter() }
}

/// Reports clicks on banners to `clicked` from now on, and clears those an
/// earlier run left. Returns whether banners can be shown at all: not off
/// the main thread, nor for a binary outside an app bundle.
pub fn install(clicked: fn(&str)) -> bool {
    if MainThreadMarker::new().is_none() {
        return false;
    }
    // SAFETY: plain getters.
    let bundled = unsafe { NSBundle::mainBundle().bundleIdentifier() }.is_some();
    if !bundled {
        return false;
    }
    if CLICKED.set(clicked).is_err() {
        return true;
    }
    // SAFETY: `new` of a class without state or requirements.
    let delegate: Retained<Delegate> = unsafe { msg_send_id![Delegate::class(), new] };
    let center = center();
    // SAFETY: the delegate implements the protocol, and is never freed: the
    // center does not keep it alive.
    unsafe {
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        center.removeAllDeliveredNotifications();
    }
    std::mem::forget(delegate);
    true
}

/// Shows `banner`, then says through `done` (on another thread) whether it
/// did. It does not while the user has not allowed it: the first time, this
/// asks them, and the banners after that show.
pub fn show(banner: Banner, done: impl FnOnce(bool) + Send + 'static) {
    if CLICKED.get().is_none() {
        done(false);
        return;
    }
    // A block may be called more than once as far as its type says.
    let once = Mutex::new(Some((banner, done)));
    let settings = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        let taken = once.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some((banner, done)) = taken else {
            return;
        };
        // SAFETY: the center hands over settings valid during the call, and
        // these are plain getters.
        let (status, style) = unsafe {
            let settings = settings.as_ref();
            (settings.authorizationStatus(), settings.alertStyle())
        };
        // Read each time: the user changes it in System Settings, and the
        // request may fail though they allow it a moment later.
        if status == UNAuthorizationStatus::NotDetermined {
            done(false);
            ask();
        } else if status == UNAuthorizationStatus::Denied || style == UNAlertStyle::None {
            done(false);
        } else {
            add(&banner, done);
        }
    });
    // SAFETY: the block owns what it uses, all of it `Send`.
    unsafe { center().getNotificationSettingsWithCompletionHandler(&settings) };
}

/// Has macOS ask the user whether gf may show banners.
fn ask() {
    let options = UNAuthorizationOptions::UNAuthorizationOptionAlert
        | UNAuthorizationOptions::UNAuthorizationOptionSound;
    let answered = RcBlock::new(|_: Bool, _: *mut NSError| {});
    // SAFETY: the block uses nothing.
    unsafe {
        center().requestAuthorizationWithOptions_completionHandler(options, &answered);
    }
}

fn add(banner: &Banner, done: impl FnOnce(bool) + Send + 'static) {
    let once = Mutex::new(Some(done));
    let added = RcBlock::new(move |error: *mut NSError| {
        if let Some(done) = once.lock().unwrap_or_else(PoisonError::into_inner).take() {
            done(error.is_null());
        }
    });
    // SAFETY: plain setters on an object only this function has; the block
    // owns what it uses, all of it `Send`.
    unsafe {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&banner.title));
        content.setBody(&NSString::from_str(&banner.body));
        if banner.sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&banner.id),
            &content,
            None,
        );
        center().addNotificationRequest_withCompletionHandler(&request, Some(&added));
    }
}

/// Takes the banner `id` off the screen and out of the center.
pub fn withdraw(id: &str) {
    if CLICKED.get().is_none() {
        return;
    }
    let ids = NSArray::from_vec(vec![NSString::from_str(id)]);
    // SAFETY: takes an array of strings.
    unsafe { center().removeDeliveredNotificationsWithIdentifiers(&ids) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binary_outside_an_app_shows_nothing_and_does_not_crash() {
        assert!(!install(|_| {}));
        let (told, shown) = std::sync::mpsc::channel();
        let banner = Banner {
            id: "1".into(),
            title: "t".into(),
            body: "b".into(),
            sound: false,
        };
        show(banner, move |ok| told.send(ok).expect("waiting"));
        assert_eq!(shown.recv(), Ok(false));
        withdraw("1");
    }
}
