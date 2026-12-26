//! The menus as AppKit has them: what choosing an item and pressing its
//! keys do. Runs without the test harness, on the main thread.

fn main() {
    // cargo-nextest asks what there is to run.
    if std::env::args().any(|arg| arg == "--list") {
        if !std::env::args().any(|arg| arg == "--ignored") {
            println!("menu_bar: test");
        }
    } else {
        #[cfg(target_os = "macos")]
        macos::run();
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::Mutex;

    use gf_macos_menu::{Bar, Item, Keys, Menu, Row, code_on, install, update};
    use objc2::rc::Retained;
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenu};
    use objc2_foundation::{MainThreadMarker, NSPoint, NSString};

    static CHOSEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    fn chosen() -> Vec<usize> {
        std::mem::take(&mut *CHOSEN.lock().expect("lock"))
    }

    fn item(title: &str, keys: &str, enabled: bool) -> Row {
        Row::Item(Item {
            title: title.to_owned(),
            keys: Keys::parse(keys),
            enabled,
            presses_keys: false,
        })
    }

    fn bar(find: bool) -> Bar {
        let menu = |title: &str, rows| Menu {
            title: title.to_owned(),
            rows,
        };
        Bar {
            app: vec![item("Settings…", "⌘,", true)],
            menus: vec![
                menu(
                    "File",
                    vec![
                        item("Open…", "⌘O", true),
                        Row::Separator,
                        item(if find { "Find" } else { "No Find" }, "⌘F", find),
                    ],
                ),
                menu("Help", vec![item("Keys", "", true)]),
            ],
        }
    }

    fn titles(menu: &NSMenu) -> Vec<String> {
        // SAFETY: plain getters, and numbers of items that are there.
        unsafe {
            (0..menu.numberOfItems())
                .filter_map(|i| menu.itemAtIndex(i))
                .map(|item| match item.submenu() {
                    Some(sub) => sub.title().to_string(),
                    None => item.title().to_string(),
                })
                .collect()
        }
    }

    fn submenu(main: &NSMenu, i: isize) -> Retained<NSMenu> {
        // SAFETY: plain getters.
        unsafe { main.itemAtIndex(i).expect("item").submenu() }.expect("submenu")
    }

    /// Whether the menu bar takes ⌘ and this key.
    fn press(main: &NSMenu, typed: &str, code: u16) -> bool {
        let typed = NSString::from_str(typed);
        // SAFETY: a key event with a key event's values.
        let event = unsafe {
            NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown,
                NSPoint::ZERO,
                NSEventModifierFlags::NSEventModifierFlagCommand,
                0.0,
                0,
                None,
                &typed,
                &typed,
                false,
                code,
            )
        }
        .expect("event");
        // SAFETY: a key event, on the main thread.
        unsafe { main.performKeyEquivalent(&event) }
    }

    /// What Edit presses has to be the key that types the letter: at the
    /// ANSI place of A a French keyboard has Q, which quits.
    fn keys_are_found_on_the_layout() {
        for (layout, codes) in [
            ("US", [6, 7, 8, 9, 0, 3]),
            ("French", [13, 7, 8, 9, 12, 3]),
            ("Dvorak", [44, 11, 34, 47, 0, 16]),
        ] {
            let id = format!("com.apple.keylayout.{layout}");
            let found = ['z', 'x', 'c', 'v', 'a', 'f'].map(|key| code_on(&id, key));
            assert_eq!(found, codes.map(Some), "{layout}");
        }
        assert_eq!(code_on("com.apple.keylayout.Russian", 'a'), None);
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let app = NSApplication::sharedApplication(mtm);
        assert!(install(&bar(true), |i| CHOSEN
            .lock()
            .expect("lock")
            .push(i)));
        // SAFETY: a plain getter.
        let main = unsafe { app.mainMenu() }.expect("a main menu");
        let names = titles(&main);
        assert_eq!(names[1..], ["File", "Window", "Help"]);
        let own = titles(&submenu(&main, 0));
        assert!(
            own[0].starts_with("About ") && own[1] == "Settings…",
            "{own:?}"
        );
        assert!(own.last().is_some_and(|quit| quit.starts_with("Quit ")));

        // Choosing an item reports its number, separators not counted.
        let file = submenu(&main, 1);
        for i in [0, 2] {
            // SAFETY: an item that is there.
            unsafe { file.performActionForItemAtIndex(i) };
        }
        assert_eq!(chosen(), [1, 2]);

        // Its keys do not, on or off, in any input method: the press is
        // the window's.
        for find in [true, false] {
            update(&bar(find));
            for (typed, code) in [("f", 3), ("ㄹ", 3), ("o", 31), (",", 43)] {
                assert!(press(&main, typed, code), "⌘{typed} goes to the delegate");
                assert_eq!(chosen(), [0_usize; 0], "⌘{typed}, find {find}");
            }
        }
        // SAFETY: plain getters.
        let (title, enabled) = unsafe {
            let find = file.itemAtIndex(2).expect("find");
            (find.title().to_string(), find.isEnabled())
        };
        assert_eq!((title.as_str(), enabled), ("No Find", false));
        assert!(!press(&main, "y", 16), "nobody's keys");

        keys_are_found_on_the_layout();
        println!("test menu_bar ... ok");
    }
}
