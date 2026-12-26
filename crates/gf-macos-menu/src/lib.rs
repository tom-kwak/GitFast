//! gf's menus in the macOS menu bar.
//!
//! The items show their keys, but a key press never runs an item: it goes
//! on to the window, where gf decides by what has the keyboard (a text
//! field, a shell, a dialog). AppKit would otherwise take the press first,
//! and would swallow it even for a disabled item. See `Target` in
//! `macos.rs`.
//!
//! Empty on other systems.

#[cfg(target_os = "macos")]
mod keys;
#[cfg(target_os = "macos")]
mod layout;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use keys::Keys;
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub use layout::code_on;
#[cfg(target_os = "macos")]
pub use macos::{install, update};

/// One entry of a menu.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Item(Item),
    Separator,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    /// The keys shown at its right.
    pub keys: Option<Keys>,
    pub enabled: bool,
    /// Choosing it presses its keys in the window instead of reporting it:
    /// for what the focused text field does itself (copy, paste).
    pub presses_keys: bool,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub title: String,
    pub rows: Vec<Row>,
}

/// Everything in the menu bar that is gf's own.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    /// In the application menu, between About and Services.
    pub app: Vec<Row>,
    /// Between the application menu and Window; the last one is Help and
    /// goes after Window.
    pub menus: Vec<Menu>,
}

#[cfg(target_os = "macos")]
impl Bar {
    /// Its items in order: an item's place here is its number.
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        let menus = self.menus.iter().flat_map(|menu| &menu.rows);
        self.app.iter().chain(menus).filter_map(|row| match row {
            Row::Item(item) => Some(item),
            Row::Separator => None,
        })
    }
}
