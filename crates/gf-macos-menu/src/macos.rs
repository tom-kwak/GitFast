use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{ClassType, DeclaredClass, declare_class, msg_send, msg_send_id, mutability, sel};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSWindow,
};
use objc2_foundation::{
    MainThreadMarker, NSInteger, NSObject, NSPoint, NSProcessInfo, NSString, ns_string,
};

use crate::{Bar, Item, Keys, Row};

struct Installed {
    /// In [`Bar::items`] order; an item's tag is its place here.
    items: Vec<(Retained<NSMenuItem>, Item)>,
    /// The items and menus point at it without keeping it alive.
    _target: Retained<Target>,
}

std::thread_local! {
    /// Only ever set on the main thread.
    static INSTALLED: RefCell<Option<Installed>> = const { RefCell::new(None) };
    static CHOSEN: Cell<Option<fn(usize)>> = const { Cell::new(None) };
}

declare_class!(
    /// The target of gf's items and the delegate of the menus they are in.
    ///
    /// As the delegate it answers for the keys of gf's items, enabled or
    /// not, with [`Target::pass_on`]: returning `NO` is not enough, AppKit
    /// then looks through the items itself.
    struct Target;

    // SAFETY: NSObject has no subclassing requirements, the class is used
    // on the main thread only (its mutability says so), and it has no
    // `Drop`.
    unsafe impl ClassType for Target {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "GfMenuTarget";
    }

    impl DeclaredClass for Target {}

    // SAFETY: the signatures are those of a menu action and of
    // NSMenuDelegate's method.
    unsafe impl Target {
        #[method(gfChoose:)]
        fn choose(&self, sender: &NSMenuItem) {
            // A key AppKit matched by its own rules (another keyboard
            // layout): not a choice from the open menu.
            if key_event().is_some_and(|event| !picks(&event)) {
                pass_key_on();
                return;
            }
            // SAFETY: a plain getter.
            let tag = unsafe { sender.tag() };
            if let Ok(index) = usize::try_from(tag) {
                chosen(index);
            }
        }

        #[method(gfPassOn:)]
        fn pass_on(&self, _sender: Option<&AnyObject>) {
            pass_key_on();
        }

        #[method(menuHasKeyEquivalent:forEvent:target:action:)]
        fn has_key_equivalent(
            &self,
            menu: &NSMenu,
            event: &NSEvent,
            target: *mut *const AnyObject,
            // A `SEL *`: objc2 has no encoding for a pointer to one.
            action: *mut c_void,
        ) -> Bool {
            if target.is_null() || action.is_null() || !names_one_of_ours(menu, event) {
                return Bool::NO;
            }
            let this: *const Self = self;
            // SAFETY: AppKit passes places to write both to, checked above.
            // It does not take ownership; `INSTALLED` keeps `self` alive.
            unsafe {
                target.write(this.cast());
                action.cast::<Sel>().write(sel!(gfPassOn:));
            }
            Bool::YES
        }
    }
);

/// The key press being handled, if that is what is being handled.
fn key_event() -> Option<Retained<NSEvent>> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    app.currentEvent()
        // SAFETY: a plain getter.
        .filter(|event| unsafe { event.r#type() } == NSEventType::KeyDown)
}

/// Whether this press chooses the highlighted item of an open menu.
fn picks(event: &NSEvent) -> bool {
    // SAFETY: a plain getter, valid for key events.
    let code = unsafe { event.keyCode() };
    // Return, Space, Enter.
    matches!(code, 36 | 49 | 76)
}

/// Gives the key press to the window, as if there were no menu.
fn pass_key_on() {
    if let Some(event) = key_event()
        && let Some(window) = key_window()
    {
        window.sendEvent(&event);
    }
}

fn key_window() -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(MainThreadMarker::new()?).keyWindow()
}

/// Whether `event` is the keys of one of gf's items in `menu`.
fn names_one_of_ours(menu: &NSMenu, event: &NSEvent) -> bool {
    // SAFETY: plain getters, valid for key events.
    let (code, flags) = unsafe { (event.keyCode(), event.modifierFlags()) };
    let typed = typed_key(event);
    let flags = modifiers_of(flags);
    INSTALLED.with_borrow(|installed| {
        installed.as_ref().is_some_and(|installed| {
            installed.items.iter().any(|(native, item)| {
                item.keys.is_some_and(|keys| {
                    flags == mask(keys) && (keys.code() == Some(code) || typed == Some(keys.key))
                }) && {
                    // SAFETY: a plain getter.
                    let of = unsafe { native.menu() };
                    of.is_some_and(|of| std::ptr::eq(&raw const *of, menu))
                }
            })
        })
    })
}

fn typed_key(event: &NSEvent) -> Option<char> {
    // SAFETY: a plain getter, valid for key events.
    let typed = unsafe { event.charactersIgnoringModifiers() }?.to_string();
    typed.chars().next().map(|c| c.to_ascii_lowercase())
}

const COMMAND: NSEventModifierFlags = NSEventModifierFlags::NSEventModifierFlagCommand;
const CONTROL: NSEventModifierFlags = NSEventModifierFlags::NSEventModifierFlagControl;
const OPTION: NSEventModifierFlags = NSEventModifierFlags::NSEventModifierFlagOption;
const SHIFT: NSEventModifierFlags = NSEventModifierFlags::NSEventModifierFlagShift;

/// The four modifiers a shortcut names: not caps lock, not fn.
fn modifiers_of(flags: NSEventModifierFlags) -> NSEventModifierFlags {
    NSEventModifierFlags(flags.0 & (COMMAND.0 | CONTROL.0 | OPTION.0 | SHIFT.0))
}

fn mask(keys: Keys) -> NSEventModifierFlags {
    let held = [
        (keys.command, COMMAND),
        (keys.control, CONTROL),
        (keys.option, OPTION),
        (keys.shift, SHIFT),
    ];
    NSEventModifierFlags(
        held.into_iter()
            .filter(|(held, _)| *held)
            .fold(0, |all, (_, flag)| all | flag.0),
    )
}

fn chosen(index: usize) {
    let press = INSTALLED.with_borrow(|installed| {
        let (_, item) = installed.as_ref()?.items.get(index)?;
        item.presses_keys.then_some(item.keys).flatten()
    });
    // The borrow has ended: the window may answer by updating the menu.
    match press {
        Some(keys) => press_keys(keys),
        None => {
            if let Some(report) = CHOSEN.get() {
                report(index);
            }
        }
    }
}

/// Presses and lets go of `keys` in the key window.
fn press_keys(keys: Keys) {
    // The ANSI place where the layout has no such letter: gf reads those
    // layouts by place.
    let code = crate::layout::code_now(keys.key).or_else(|| keys.code());
    let (Some(window), Some(code)) = (key_window(), code) else {
        return;
    };
    let typed = NSString::from_str(&keys.key.to_string());
    // The release has no modifiers, so the window does not take them for
    // held from here on.
    for (kind, flags) in [
        (NSEventType::KeyDown, mask(keys)),
        (NSEventType::KeyUp, NSEventModifierFlags(0)),
    ] {
        // SAFETY: a key event type with the values a key event has.
        let event = unsafe {
            NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::ZERO,
                flags,
                NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(),
                None,
                &typed,
                &typed,
                false,
                code,
            )
        };
        if let Some(event) = event {
            window.sendEvent(&event);
        }
    }
}

/// Puts `bar` in the menu bar in place of what is there. `report` is
/// called on the main thread with the number of each item chosen
/// ([`Bar::items`]).
///
/// Returns whether it did: not off the main thread.
pub fn install(bar: &Bar, report: fn(usize)) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `init` of NSObject, which the class inherits.
    let target: Retained<Target> = unsafe { msg_send_id![mtm.alloc::<Target>(), init] };
    let mut builder = Builder {
        mtm,
        target: &target,
        items: Vec::new(),
    };

    let name = NSProcessInfo::processInfo().processName().to_string();
    let main = NSMenu::new(mtm);
    let app_menu = builder.menu(&name);
    let about = format!("About {name}");
    app_menu.addItem(&builder.system(&about, sel!(orderFrontStandardAboutPanel:), "", COMMAND));
    builder.rows(&app_menu, &bar.app);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let services = NSMenu::new(mtm);
    let services_item = NSMenuItem::new(mtm);
    // SAFETY: a plain setter.
    unsafe { services_item.setTitle(ns_string!("Services")) };
    services_item.setSubmenu(Some(&services));
    app_menu.addItem(&services_item);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let both = NSEventModifierFlags(COMMAND.0 | OPTION.0);
    app_menu.addItem(&builder.system(&format!("Hide {name}"), sel!(hide:), "h", COMMAND));
    app_menu.addItem(&builder.system("Hide Others", sel!(hideOtherApplications:), "h", both));
    app_menu.addItem(&builder.system("Show All", sel!(unhideAllApplications:), "", COMMAND));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&builder.system(&format!("Quit {name}"), sel!(terminate:), "q", COMMAND));
    add_submenu(mtm, &main, &app_menu);

    let window = builder.menu("Window");
    window.addItem(&builder.system("Minimize", sel!(performMiniaturize:), "m", COMMAND));
    window.addItem(&builder.system("Zoom", sel!(performZoom:), "", COMMAND));
    window.addItem(&NSMenuItem::separatorItem(mtm));
    window.addItem(&builder.system("Bring All to Front", sel!(arrangeInFront:), "", COMMAND));

    let last = bar.menus.len().saturating_sub(1);
    let mut help = None;
    for (i, menu) in bar.menus.iter().enumerate() {
        if i == last {
            add_submenu(mtm, &main, &window);
        }
        let native = builder.menu(&menu.title);
        builder.rows(&native, &menu.rows);
        add_submenu(mtm, &main, &native);
        if i == last {
            help = Some(native);
        }
    }

    let items = builder.items;
    CHOSEN.set(Some(report));
    INSTALLED.set(Some(Installed {
        items,
        _target: target,
    }));
    app.setMainMenu(Some(&main));
    // SAFETY: menus that are in the main menu, which keeps them alive.
    unsafe {
        app.setServicesMenu(Some(&services));
        app.setWindowsMenu(Some(&window));
        app.setHelpMenu(help.as_deref());
    }
    true
}

/// Shows the items of `bar`, which has the rows of the installed one, as
/// they are now. Works while a menu is open.
pub fn update(bar: &Bar) {
    INSTALLED.with_borrow_mut(|installed| {
        let Some(installed) = installed else { return };
        for ((native, shown), item) in installed.items.iter_mut().zip(bar.items()) {
            if shown != item {
                show(native, item);
                *shown = item.clone();
            }
        }
    });
}

fn show(native: &NSMenuItem, item: &Item) {
    let key = item.keys.map_or_else(String::new, |k| k.key.to_string());
    // SAFETY: plain setters.
    unsafe {
        native.setTitle(&NSString::from_str(&item.title));
        native.setEnabled(item.enabled);
        native.setKeyEquivalent(&NSString::from_str(&key));
    }
    native.setKeyEquivalentModifierMask(item.keys.map_or(COMMAND, mask));
}

fn add_submenu(mtm: MainThreadMarker, main: &NSMenu, menu: &NSMenu) {
    let holder = NSMenuItem::new(mtm);
    holder.setSubmenu(Some(menu));
    main.addItem(&holder);
}

struct Builder<'a> {
    mtm: MainThreadMarker,
    target: &'a Target,
    items: Vec<(Retained<NSMenuItem>, Item)>,
}

impl Builder<'_> {
    fn menu(&self, title: &str) -> Retained<NSMenu> {
        // SAFETY: a title is all it takes.
        let menu = unsafe { NSMenu::initWithTitle(self.mtm.alloc(), &NSString::from_str(title)) };
        // SAFETY: the target answers the one delegate method it has with
        // that method's signature, and lives as long as the menus.
        unsafe {
            menu.setAutoenablesItems(false);
            let _: () = msg_send![&menu, setDelegate: self.target];
        }
        menu
    }

    fn rows(&mut self, menu: &NSMenu, rows: &[Row]) {
        for row in rows {
            let Row::Item(item) = row else {
                menu.addItem(&NSMenuItem::separatorItem(self.mtm));
                continue;
            };
            let native = NSMenuItem::new(self.mtm);
            show(&native, item);
            // SAFETY: the target has the action with a sender, and lives as
            // long as the item.
            unsafe {
                native.setAction(Some(sel!(gfChoose:)));
                native.setTarget(Some(self.target));
                native.setTag(NSInteger::try_from(self.items.len()).unwrap_or(-1));
            }
            menu.addItem(&native);
            self.items.push((native, item.clone()));
        }
    }

    /// An item AppKit handles itself, its keys too.
    fn system(
        &self,
        title: &str,
        action: Sel,
        key: &str,
        modifiers: NSEventModifierFlags,
    ) -> Retained<NSMenuItem> {
        // SAFETY: the actions are NSApplication's and NSWindow's own, found
        // through the responder chain.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                self.mtm.alloc(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        item.setKeyEquivalentModifierMask(modifiers);
        item
    }
}
