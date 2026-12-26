//! The app's menus in the system's menu bar. Only macOS has one; elsewhere
//! gf draws them in its window ([`IN_WINDOW`]).
//!
//! The menus are put in place once and then changed row by row
//! ([`update`]), so they can follow the app while one is open.

use crate::features::menu_bar::Command;
#[cfg(target_os = "macos")]
use crate::features::menu_bar::{Item, Menu, Row, State, app_rows, menus};

/// Whether the window has the menus itself.
pub const IN_WINDOW: bool = !cfg!(target_os = "macos");

#[cfg(target_os = "macos")]
mod chosen {
    use std::collections::VecDeque;
    use std::sync::{Mutex, PoisonError};

    use tokio::sync::Notify;

    use super::Command;

    /// What each item does, by its number in the menu bar. The rows never
    /// change, so this is written once.
    pub static COMMANDS: Mutex<Vec<Command>> = Mutex::new(Vec::new());
    static QUEUE: Mutex<VecDeque<Command>> = Mutex::new(VecDeque::new());
    static ADDED: Notify = Notify::const_new();

    pub fn report(index: usize) {
        let command = COMMANDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(index)
            .copied();
        if let Some(command) = command {
            QUEUE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(command);
            ADDED.notify_one();
        }
    }

    pub async fn next() -> Command {
        loop {
            let first = QUEUE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            match first {
                Some(command) => return command,
                None => ADDED.notified().await,
            }
        }
    }
}

/// Puts the menus in the system's menu bar. Call on the UI thread once the
/// window is open. Returns whether there is one to keep up to date.
#[cfg(target_os = "macos")]
pub fn install(state: &State) -> bool {
    let rows = app_rows(state);
    let menus = menus(state, true);
    let items = rows.iter().chain(menus.iter().flat_map(|m| &m.rows));
    let commands = items.filter_map(|row| match row {
        Row::Item(item) => Some(item.command),
        Row::Separator => None,
    });
    *chosen::COMMANDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = commands.collect();
    gf_macos_menu::install(&native_bar(&rows, &menus), chosen::report)
}

#[cfg(not(target_os = "macos"))]
pub fn install(_: &crate::features::menu_bar::State) -> bool {
    false
}

/// Makes the installed menus follow `state` and the user's keys.
#[cfg(target_os = "macos")]
pub fn update(state: &State) {
    gf_macos_menu::update(&native_bar(&app_rows(state), &menus(state, true)));
}

#[cfg(not(target_os = "macos"))]
pub fn update(_: &crate::features::menu_bar::State) {}

/// Waits for the next item chosen in the system's menu bar.
pub async fn chosen() -> Command {
    #[cfg(target_os = "macos")]
    return chosen::next().await;
    #[cfg(not(target_os = "macos"))]
    std::future::pending().await
}

#[cfg(target_os = "macos")]
fn native_bar(app: &[Row], menus: &[Menu]) -> gf_macos_menu::Bar {
    let rows = |rows: &[Row]| rows.iter().map(native_row).collect();
    gf_macos_menu::Bar {
        app: rows(app),
        menus: menus
            .iter()
            .map(|menu| gf_macos_menu::Menu {
                title: menu.title.to_owned(),
                rows: rows(&menu.rows),
            })
            .collect(),
    }
}

#[cfg(target_os = "macos")]
fn native_row(row: &Row) -> gf_macos_menu::Row {
    match row {
        Row::Separator => gf_macos_menu::Row::Separator,
        Row::Item(item) => {
            let keys = item
                .keys
                .and_then(|keys| gf_macos_menu::Keys::parse(&super::keys::local(keys.into())));
            gf_macos_menu::Row::Item(gf_macos_menu::Item {
                title: title_case(item.label),
                keys,
                enabled: item.enabled,
                presses_keys: keys.is_some() && for_what_has_the_keyboard(item),
            })
        }
    }
}

/// Whether the item means something else to each thing that can have the
/// keyboard: a text field's copy, the find of a file viewer or a shell.
#[cfg(target_os = "macos")]
fn for_what_has_the_keyboard(item: &Item) -> bool {
    use crate::app::Shortcut;
    matches!(
        item.command,
        Command::Field | Command::Key(Shortcut::FindInFile | Shortcut::FindInFiles)
    )
}

/// `find in files…` as macOS writes menu items: `Find in Files…`.
#[cfg(target_os = "macos")]
fn title_case(label: &str) -> String {
    let words = label.split(' ').enumerate().map(|(i, word)| {
        let small = matches!(word, "a" | "an" | "and" | "for" | "in" | "on" | "or" | "to");
        let mut chars = word.chars();
        match chars.next() {
            Some(first) if word != "gf" && (i == 0 || !small) => {
                first.to_uppercase().chain(chars).collect()
            }
            _ => word.to_owned(),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn labels_are_written_as_macos_does() {
        for (label, title) in [
            ("find in files…", "Find in Files…"),
            ("report an issue", "Report an Issue"),
            ("quit gf", "Quit gf"),
        ] {
            assert_eq!(title_case(label), title);
        }
    }

    #[test]
    fn every_key_has_its_place_in_the_menu() {
        let state = State::default();
        for row in menus(&state, true).iter().flat_map(|m| &m.rows) {
            let (Row::Item(item), gf_macos_menu::Row::Item(native)) = (row, native_row(row)) else {
                continue;
            };
            assert_eq!(item.keys.is_some(), native.keys.is_some(), "{}", item.label);
        }
    }

    #[test]
    fn moved_shortcuts_show_their_key_now() {
        use crate::keymap::{Action, Chord, Keymap};
        let mut map = Keymap::default();
        map.set(Action::OpenInEditor, Chord::parse("⌘Y").expect("chord"))
            .expect("free");
        crate::keymap::install(&map);
        let menus = menus(&State::default(), true);
        let native = menus[0].rows.iter().map(native_row);
        let keys: Vec<_> = native
            .filter_map(|row| match row {
                gf_macos_menu::Row::Item(item) => item.keys,
                gf_macos_menu::Row::Separator => None,
            })
            .collect();
        assert!(keys.contains(&gf_macos_menu::Keys::parse("⌘Y").expect("keys")));
    }
}
