//! The app's menus: File, Edit, Help.
//!
//! They hold what each system's users look for there, and what no button
//! on screen does. The toolbar, the tabs, the panels and the `+` menu are
//! not repeated here.
//!
//! One description ([`menus`]) for every system. macOS shows it in the
//! system's menu bar (`platform::menu`); elsewhere [`view`] draws a row of
//! titles at the top of the window, and each opens a
//! [`context_menu`](super::context_menu).

use iced::widget::{button, container, mouse_area, row};
use iced::{Element, Length, Point};

use crate::app::Shortcut;
use crate::features::context_menu::{Entry, Menu as DropDown};
use crate::theme::{TextWidth, Tokens, style};
use crate::widgets;

/// What a menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// The same as the keys beside it.
    Key(Shortcut),
    /// What the focused text field or shell does with these keys (macOS
    /// presses them for the item).
    Field,
    Clone,
    Reveal,
    ReportIssue,
}

/// What the items depend on. Compared after every message, so it holds
/// only what is cheap to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct State {
    /// No dialog, menu or other window is over the main one.
    pub free: bool,
    pub settings_open: bool,
    /// A repository is open.
    pub repo: bool,
    pub undo: bool,
    pub redo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Lowercase, as every menu's in gf; ends in `…` when it asks for more.
    pub label: &'static str,
    /// The letter that runs it while the menu is open (in the window).
    pub letter: char,
    /// In mac glyphs with the default key, as everywhere.
    pub keys: Option<&'static str>,
    pub enabled: bool,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Item(Item),
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

/// The menus by title, with the letter that opens each with Alt off macOS.
pub const TITLES: [(&str, char); 3] = [("File", 'f'), ("Edit", 'e'), ("Help", 'h')];

fn item(letter: char, label: &'static str, enabled: bool, command: Command) -> Row {
    Row::Item(Item {
        label,
        letter,
        keys: None,
        enabled,
        command,
    })
}

fn key(
    letter: char,
    label: &'static str,
    keys: &'static str,
    enabled: bool,
    shortcut: Shortcut,
) -> Row {
    Row::Item(Item {
        label,
        letter,
        keys: Some(keys),
        enabled,
        command: Command::Key(shortcut),
    })
}

/// A text field's own editing. Always on: gf does not know what the field
/// could do with it.
fn field(letter: char, label: &'static str, keys: &'static str) -> Row {
    Row::Item(Item {
        label,
        letter,
        keys: Some(keys),
        enabled: true,
        command: Command::Field,
    })
}

fn settings(s: &State) -> Row {
    key(
        's',
        "settings…",
        "⌘,",
        s.free || s.settings_open,
        Shortcut::Settings,
    )
}

/// What macOS keeps in the menu named after the app; elsewhere it is in
/// File.
#[cfg(target_os = "macos")]
pub fn app_rows(s: &State) -> Vec<Row> {
    vec![settings(s)]
}

/// The menus in [`TITLES`] order. The rows are always the same ones: only
/// labels and `enabled` follow the state.
///
/// `system`: for the system's menu bar. The window's own leaves out what
/// works on the focused text field, which loses the focus to a click in
/// the window, and has what macOS puts in the app's menu.
pub fn menus(s: &State, system: bool) -> [Menu; 3] {
    let rows = [file(s, system), edit(s, system), help()];
    let mut titles = TITLES.iter();
    rows.map(|rows| Menu {
        title: titles.next().map_or("", |(title, _)| title),
        rows,
    })
}

fn file(s: &State, system: bool) -> Vec<Row> {
    let repo = s.free && s.repo;
    let mut rows = vec![
        key('o', "open repository…", "⌘O", s.free, Shortcut::Open),
        item('c', "clone repository…", s.free, Command::Clone),
        Row::Separator,
        key(
            'x',
            super::context_menu::OPEN_IN_EDITOR,
            "⌘⇧A",
            repo,
            Shortcut::OpenInEditor,
        ),
        item('f', crate::platform::REVEAL_FOLDER, repo, Command::Reveal),
    ];
    if !system {
        rows.extend([
            Row::Separator,
            settings(s),
            key('q', "quit gf", "⌘Q", true, Shortcut::Quit),
        ]);
    }
    rows
}

fn edit(s: &State, system: bool) -> Vec<Row> {
    let repo = s.free && s.repo;
    let mut rows = if system {
        vec![
            field('u', "undo", "⌘Z"),
            field('r', "redo", "⌘⇧Z"),
            Row::Separator,
            field('t', "cut", "⌘X"),
            field('c', "copy", "⌘C"),
            field('p', "paste", "⌘V"),
            field('a', "select all", "⌘A"),
        ]
    } else {
        vec![
            key('u', "undo", "⌘Z", repo && s.undo, Shortcut::Undo),
            key('r', "redo", "⌘⇧Z", repo && s.redo, Shortcut::Redo),
        ]
    };
    // The window on top may have a find of its own (the file viewer): the
    // system's menu works over it, by pressing the keys.
    let find = s.repo && (s.free || system);
    rows.extend([
        Row::Separator,
        key('f', "find…", "⌘F", find, Shortcut::FindInFile),
        key('i', "find in files…", "⌘⇧F", find, Shortcut::FindInFiles),
    ]);
    rows
}

fn help() -> Vec<Row> {
    vec![item('i', "report an issue", true, Command::ReportIssue)]
}

impl Menu {
    /// As the window's drop-down.
    pub fn drop_down<M>(self, on: impl Fn(Command) -> M) -> DropDown<M> {
        let entries = self.rows.into_iter().map(|row| match row {
            Row::Separator => Entry::Separator,
            Row::Item(item) => {
                let entry = Entry::item(item.letter, item.label, "", on(item.command))
                    .enabled(item.enabled);
                match item.keys {
                    Some(keys) => entry.shortcut(keys),
                    None => entry,
                }
            }
        });
        DropDown {
            title: self.title.to_owned(),
            entries: entries.collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Message {
    /// A title was pressed: its menu opens, or closes if it is open.
    Press(usize),
    /// The mouse is over a title, here in it, while a menu is open: that
    /// one opens if the mouse has moved. Also sent once for a mouse that
    /// rests there when the menu opens.
    Over(usize, Point),
}

/// Room on each side of a title.
const TITLE_PAD: f32 = 9.0;

fn title_width(t: &Tokens, title: &str) -> f32 {
    t.text_width(TextWidth::of(title)).ceil() + 2.0 * TITLE_PAD
}

/// Space left of the first title.
fn inset(t: &Tokens) -> f32 {
    t.pad(2.0, 4.0).left
}

pub fn height(t: &Tokens) -> f32 {
    t.row_height()
}

/// Where the menu of title `i` opens: right under it.
pub fn anchor(t: &Tokens, i: usize) -> Point {
    let before: f32 = TITLES
        .iter()
        .take(i)
        .map(|(title, _)| title_width(t, title))
        .sum();
    Point::new(inset(t) + before, height(t))
}

/// The titles, as wide as they are. `open`: the menu shown now; they are
/// then drawn over that menu's layer, and follow the mouse.
pub fn view(t: &Tokens, open: Option<usize>) -> Element<'_, Message> {
    let titles = TITLES.iter().enumerate().map(|(i, (title, _))| {
        let title_button = button(
            container(widgets::mono(t, *title).wrapping(iced::widget::text::Wrapping::None))
                .center(Length::Fill),
        )
        .width(title_width(t, title))
        .height(Length::Fill)
        .padding(0)
        .style(style::row_button(t, open == Some(i)))
        .on_press(Message::Press(i));
        if open.is_some() {
            mouse_area(title_button)
                .on_move(move |at| Message::Over(i, at))
                .into()
        } else {
            title_button.into()
        }
    });
    container(row(titles))
        .padding([0.0, inset(t)])
        .height(height(t))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(menu: &Menu) -> impl Iterator<Item = &Item> {
        menu.rows.iter().filter_map(|row| match row {
            Row::Item(item) => Some(item),
            Row::Separator => None,
        })
    }

    fn everything() -> State {
        State {
            free: true,
            settings_open: false,
            repo: true,
            undo: true,
            redo: true,
        }
    }

    #[test]
    fn each_letter_runs_one_item_of_its_menu() {
        for menu in menus(&everything(), false) {
            let mut seen = std::collections::HashSet::new();
            for item in items(&menu) {
                assert!(
                    seen.insert(item.letter),
                    "{}: {} twice",
                    menu.title,
                    item.letter
                );
            }
        }
    }

    #[test]
    fn the_rows_stay_the_same_whatever_the_state() {
        // The system's menus are changed in place, row by row.
        for system in [false, true] {
            let commands = |s: &State| {
                menus(s, system).map(|m| {
                    m.rows
                        .iter()
                        .map(|row| match row {
                            Row::Item(item) => Some(item.command),
                            Row::Separator => None,
                        })
                        .collect::<Vec<_>>()
                })
            };
            assert_eq!(commands(&State::default()), commands(&everything()));
        }
    }

    #[test]
    fn without_a_repository_only_what_needs_none_is_on() {
        let s = State {
            free: true,
            ..State::default()
        };
        let on: Vec<_> = menus(&s, false)
            .iter()
            .flat_map(|m| items(m).filter(|i| i.enabled).map(|i| i.label))
            .collect();
        assert_eq!(
            on,
            [
                "open repository…",
                "clone repository…",
                "settings…",
                "quit gf",
                "report an issue",
            ]
        );
    }

    #[test]
    fn the_keys_shown_run_the_item() {
        use crate::keymap::{ACTIONS, Action, Chord, reserved};
        for menu in menus(&everything(), true) {
            for item in items(&menu) {
                let (Some(keys), Command::Key(shortcut)) = (item.keys, item.command) else {
                    continue;
                };
                let Some(chord) = Chord::parse(keys).filter(|c| reserved(*c).is_none()) else {
                    continue;
                };
                let action = ACTIONS.iter().find(|a| a.default_chord() == chord);
                assert_eq!(
                    action.copied().map(Action::shortcut),
                    Some(shortcut),
                    "{}",
                    item.label
                );
            }
        }
    }

    #[test]
    fn menus_open_side_by_side_under_the_row() {
        let t = crate::theme::preset("dark");
        let xs: Vec<f32> = (0..TITLES.len()).map(|i| anchor(&t, i).x).collect();
        assert!(xs.windows(2).all(|w| w[0] < w[1]), "{xs:?}");
        assert!((anchor(&t, 0).y - height(&t)).abs() < f32::EPSILON);
    }
}
