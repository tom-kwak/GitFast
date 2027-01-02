//! Shortcuts the user can move to other keys (Settings → Keyboard).
//!
//! The app-wide ⌘ shortcuts that open, show or hide something can be
//! moved. Those that follow platform conventions (⌘C, ⌘A, ⌘Z, ⌘Q, ⌘1–9)
//! or that other keys pair with (⌘G / ⌘⇧G, ⌘[ / ⌘]) stay where they are,
//! and cannot be taken.
//!
//! A moved shortcut is moved everywhere it is written too: gf's strings
//! name shortcuts in mac glyphs, and [`relabel`] (through
//! `platform::keys::local`, which every text helper calls) swaps the
//! default key for the chosen one as they are drawn.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;

use iced::keyboard::{self, Key, key};

use crate::app::Shortcut;

/// ⌘ (Ctrl elsewhere) with optional ⌥ and ⇧, and one key: what a movable
/// shortcut can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub alt: bool,
    pub shift: bool,
    /// Lowercase letter, digit or unshifted punctuation (`,` not `<`).
    pub key: char,
}

impl Chord {
    const fn cmd(key: char) -> Self {
        Self {
            alt: false,
            shift: false,
            key,
        }
    }

    const fn cmd_alt(key: char) -> Self {
        Self {
            alt: true,
            shift: false,
            key,
        }
    }

    const fn cmd_shift(key: char) -> Self {
        Self {
            alt: false,
            shift: true,
            key,
        }
    }

    /// The chord of a key press, if it is one: ⌘ held, and a key with a
    /// latin character (by physical key, so the Korean input method gives
    /// the same chord).
    pub fn of_press(
        k: &Key,
        modifiers: keyboard::Modifiers,
        physical: key::Physical,
    ) -> Option<Self> {
        // ⌃ and ⌘ are different keys on macOS: ⌘⌃K is no ⌘ chord.
        if !modifiers.command() || (modifiers.logo() && modifiers.control()) {
            return None;
        }
        let key = punctuation(physical).or_else(|| k.to_latin(physical))?;
        let key = unshifted(key.to_ascii_lowercase());
        (key.is_ascii_graphic()).then_some(Self {
            alt: modifiers.alt(),
            shift: modifiers.shift(),
            key,
        })
    }

    /// In mac glyphs, the way gf's strings write shortcuts: `⌘⌥⇧K`.
    pub fn label(self) -> String {
        let mut s = String::from("⌘");
        if self.alt {
            s.push('⌥');
        }
        if self.shift {
            s.push('⇧');
        }
        s.extend(self.key.to_uppercase());
        s
    }

    /// Reads [`Self::label`]'s form, modifiers in any order (`⇧⌘K`).
    pub fn parse(s: &str) -> Option<Self> {
        let mut chars = s.trim().chars().peekable();
        let (mut cmd, mut alt, mut shift) = (false, false, false);
        while let Some(&c) = chars.peek() {
            match c {
                '⌘' => cmd = true,
                '⌥' => alt = true,
                '⇧' => shift = true,
                _ => break,
            }
            chars.next();
        }
        let key = chars.next()?;
        if !cmd || chars.next().is_some() {
            return None;
        }
        let key = unshifted(key.to_ascii_lowercase());
        key.is_ascii_graphic().then_some(Self { alt, shift, key })
    }
}

/// The key of punctuation by its place on the keyboard: some layouts type
/// another character there, and `to_latin` gives letters and digits only.
fn punctuation(physical: key::Physical) -> Option<char> {
    use key::{Code, Physical};
    let Physical::Code(code) = physical else {
        return None;
    };
    Some(match code {
        Code::Comma => ',',
        Code::Period => '.',
        Code::Slash => '/',
        Code::Semicolon => ';',
        Code::Quote => '\'',
        Code::Minus => '-',
        Code::Equal => '=',
        Code::BracketLeft => '[',
        Code::BracketRight => ']',
        Code::Backquote => '`',
        Code::Backslash => '\\',
        _ => return None,
    })
}

/// The unshifted key of a shifted character on a US keyboard (`<` → `,`).
fn unshifted(c: char) -> char {
    match c {
        '<' => ',',
        '>' => '.',
        '?' => '/',
        ':' => ';',
        '"' => '\'',
        '_' => '-',
        '+' => '=',
        '{' => '[',
        '}' => ']',
        '~' => '`',
        '|' => '\\',
        c => c,
    }
}

/// A shortcut that can be moved to another key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    TabList,
    CloseTab,
    Refresh,
    OpenInEditor,
    FocusPrompt,
    ToggleLog,
    ToggleHistory,
    ToggleRefs,
    RefsMode,
    ToggleLocal,
    Requests,
    New,
    FindInFile,
    ReplaceInFile,
    FindInFiles,
    BlameInViewer,
    Settings,
}

/// Every movable shortcut, in the order Settings → Keyboard lists them.
pub const ACTIONS: &[Action] = &[
    Action::Open,
    Action::TabList,
    Action::CloseTab,
    Action::Refresh,
    Action::OpenInEditor,
    Action::FocusPrompt,
    Action::ToggleLog,
    Action::ToggleHistory,
    Action::ToggleRefs,
    Action::RefsMode,
    Action::ToggleLocal,
    Action::Requests,
    Action::New,
    Action::FindInFile,
    Action::ReplaceInFile,
    Action::FindInFiles,
    Action::BlameInViewer,
    Action::Settings,
];

impl Action {
    /// Its name in the settings file (`[keys]`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::TabList => "tab-list",
            Self::CloseTab => "close-tab",
            Self::Refresh => "refresh",
            Self::OpenInEditor => "open-in-editor",
            Self::FocusPrompt => "prompt",
            Self::ToggleLog => "command-log",
            Self::ToggleHistory => "history",
            Self::ToggleRefs => "refs",
            Self::RefsMode => "worktrees",
            Self::ToggleLocal => "working-tree",
            Self::Requests => "requests",
            Self::New => "new",
            Self::FindInFile => "find",
            Self::ReplaceInFile => "replace",
            Self::FindInFiles => "find-in-files",
            Self::BlameInViewer => "blame-in-viewer",
            Self::Settings => "settings",
        }
    }

    /// What it does, as Settings → Keyboard says.
    pub fn title(self) -> &'static str {
        match self {
            Self::Open => "open or clone a repository",
            Self::TabList => "show all open tabs",
            Self::CloseTab => "close this worktree (or the tab, if it is the last one)",
            Self::Refresh => "refresh the repository",
            Self::OpenInEditor => "open the repository in your editor",
            Self::FocusPrompt => "type a command at the gf ❯ prompt",
            Self::ToggleLog => "show or hide the command log",
            Self::ToggleHistory => "show or hide the commit list",
            Self::ToggleRefs => "show or hide the branches panel",
            Self::RefsMode => "switch the panel: branches or worktrees",
            Self::ToggleLocal => "switch between history and your changes",
            Self::Requests => "open pull / merge requests",
            Self::New => "open a new agent, requests or terminal",
            Self::FindInFile => "find",
            Self::ReplaceInFile => "find and replace in the file viewer",
            Self::FindInFiles => "find in files",
            Self::BlameInViewer => "blame in the file viewer",
            Self::Settings => "open settings",
        }
    }

    pub fn default_chord(self) -> Chord {
        match self {
            Self::Open => Chord::cmd('o'),
            Self::TabList => Chord::cmd('p'),
            Self::CloseTab => Chord::cmd('w'),
            Self::Refresh => Chord::cmd('r'),
            Self::OpenInEditor => Chord::cmd_shift('a'),
            Self::FocusPrompt => Chord::cmd('l'),
            Self::ToggleLog => Chord::cmd('j'),
            Self::ToggleHistory => Chord::cmd_shift('h'),
            Self::ToggleRefs => Chord::cmd('b'),
            Self::RefsMode => Chord::cmd_shift('b'),
            Self::ToggleLocal => Chord::cmd('e'),
            Self::Requests => Chord::cmd_shift('p'),
            Self::New => Chord::cmd('n'),
            Self::FindInFile => Chord::cmd('f'),
            Self::ReplaceInFile => Chord::cmd_alt('f'),
            Self::FindInFiles => Chord::cmd_shift('f'),
            Self::BlameInViewer => Chord::cmd_alt('b'),
            Self::Settings => Chord::cmd(','),
        }
    }

    pub fn shortcut(self) -> Shortcut {
        match self {
            Self::Open => Shortcut::Open,
            Self::TabList => Shortcut::TabList,
            Self::CloseTab => Shortcut::CloseTab,
            Self::Refresh => Shortcut::Refresh,
            Self::OpenInEditor => Shortcut::OpenInEditor,
            Self::FocusPrompt => Shortcut::FocusPrompt,
            Self::ToggleLog => Shortcut::ToggleLog,
            Self::ToggleHistory => Shortcut::ToggleHistory,
            Self::ToggleRefs => Shortcut::ToggleRefs,
            Self::RefsMode => Shortcut::RefsMode,
            Self::ToggleLocal => Shortcut::ToggleLocal,
            Self::Requests => Shortcut::Requests,
            Self::New => Shortcut::New,
            Self::FindInFile => Shortcut::FindInFile,
            Self::ReplaceInFile => Shortcut::ReplaceInFile,
            Self::FindInFiles => Shortcut::FindInFiles,
            Self::BlameInViewer => Shortcut::BlameInViewer,
            Self::Settings => Shortcut::Settings,
        }
    }

    fn by_id(id: &str) -> Option<Self> {
        ACTIONS.iter().copied().find(|a| a.id() == id)
    }
}

/// What takes `chord` and cannot give it up: a shortcut that stays where
/// it is, or the system's.
pub fn reserved(chord: Chord) -> Option<&'static str> {
    let Chord { alt, shift, key } = chord;
    Some(match (alt, shift, key) {
        (false, false, 'c') => "copy",
        (false, false, 'a') => "select all",
        (false, false, 'v') => "paste",
        (false, false, 'x') => "cut",
        (false, false, 'z') => "undo",
        (false, true, 'z') => "redo",
        (false, false, 'q') => "quit",
        (false, false, 's') => "saving the file being edited",
        (false, _, 'g') => "next / previous match",
        (false, false, 't') => "the terminal (macOS)",
        (false, true, 't') => "a new terminal",
        (false, false, 'h') => "hide gf (macOS)",
        (false, false, 'm') => "minimize (macOS)",
        (false, _, '[' | ']') => "tab and view switching",
        (true, true, '[' | ']') => "moving the tab",
        (true, false, '[' | ']') => "moving the main area's tab",
        (false, false, '1'..='9') => "going to a tab",
        _ => return None,
    })
}

/// Where each movable shortcut is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    /// One per [`ACTIONS`], in order; `None`: left without a key (its
    /// key was taken in the settings file).
    keys: Vec<(Action, Option<Chord>)>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            keys: ACTIONS
                .iter()
                .map(|&a| (a, Some(a.default_chord())))
                .collect(),
        }
    }
}

impl Keymap {
    /// The keys `[keys]` in the settings file sets. An entry that is not a
    /// chord, is reserved, or takes another shortcut's key is left out
    /// (each said in the returned notes); a shortcut whose key another one
    /// took is left without one.
    pub fn from_settings(keys: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        let mut notes = Vec::new();
        let mut chosen: Vec<(Action, Chord)> = Vec::new();
        for (id, label) in keys {
            let Some(action) = Action::by_id(id) else {
                notes.push(format!("keys: no shortcut is called `{id}`"));
                continue;
            };
            let Some(chord) = Chord::parse(label) else {
                notes.push(format!("keys.{id}: `{label}` is not a ⌘ shortcut"));
                continue;
            };
            if let Some(what) = reserved(chord) {
                notes.push(format!("keys.{id}: {label} is kept for {what}"));
                continue;
            }
            chosen.push((action, chord));
        }
        let mut map = Self::default();
        for &(action, chord) in &chosen {
            map.put(action, Some(chord));
        }
        // Defaults another shortcut's chosen key took are left free.
        for i in 0..map.keys.len() {
            let (action, chord) = map.keys[i];
            let taken =
                chord.is_some_and(|c| chosen.iter().any(|&(other, oc)| other != action && oc == c));
            if taken && !chosen.iter().any(|&(a, _)| a == action) {
                notes.push(format!(
                    "{} has no key: {} went to another shortcut",
                    action.id(),
                    action.default_chord().label()
                ));
                map.keys[i].1 = None;
            }
        }
        (map, notes)
    }

    /// Only what differs from the defaults, for the settings file.
    pub fn to_settings(&self) -> BTreeMap<String, String> {
        self.keys
            .iter()
            .filter(|(a, c)| *c != Some(a.default_chord()))
            .map(|(a, c)| (a.id().to_owned(), c.map_or_else(String::new, Chord::label)))
            .collect()
    }

    pub fn chord(&self, action: Action) -> Option<Chord> {
        self.keys
            .iter()
            .find(|(a, _)| *a == action)
            .and_then(|(_, c)| *c)
    }

    /// The shortcut on `chord`, if a movable one is.
    pub fn action(&self, chord: Chord) -> Option<Action> {
        self.keys
            .iter()
            .find(|(_, c)| *c == Some(chord))
            .map(|(a, _)| *a)
    }

    /// Moves `action` to `chord`; refused (with why) when the chord is
    /// reserved or another shortcut has it.
    pub fn set(&mut self, action: Action, chord: Chord) -> Result<(), String> {
        if let Some(what) = reserved(chord) {
            return Err(format!("{} is kept for {what}", chord.label()));
        }
        if let Some(other) = self.action(chord).filter(|other| *other != action) {
            return Err(format!("{} is already “{}”", chord.label(), other.title()));
        }
        self.put(action, Some(chord));
        Ok(())
    }

    /// Back to its default key, unless another shortcut has that now.
    pub fn reset(&mut self, action: Action) -> Result<(), String> {
        self.set(action, action.default_chord())
    }

    fn put(&mut self, action: Action, chord: Option<Chord>) {
        if let Some(entry) = self.keys.iter_mut().find(|(a, _)| *a == action) {
            entry.1 = chord;
        }
    }

    /// (default label, label now) of each moved shortcut; `—` for one
    /// without a key.
    fn moved(&self) -> Vec<(Chord, String)> {
        self.keys
            .iter()
            .filter(|(a, c)| *c != Some(a.default_chord()))
            .map(|(a, c)| {
                (
                    a.default_chord(),
                    c.map_or_else(|| "—".to_owned(), Chord::label),
                )
            })
            .collect()
    }
}

std::thread_local! {
    /// The moved shortcuts [`relabel`] rewrites. The UI thread draws and
    /// updates; each test runs on its own thread.
    static MOVED: RefCell<Vec<(Chord, String)>> = const { RefCell::new(Vec::new()) };
}

/// Makes [`relabel`] write `map`'s keys (on this thread).
pub fn install(map: &Keymap) {
    MOVED.with(|m| *m.borrow_mut() = map.moved());
}

/// `s` with each moved shortcut's default key written as its key now.
pub fn relabel(s: Cow<'_, str>) -> Cow<'_, str> {
    if !s.contains('⌘') {
        return s;
    }
    MOVED.with(|moved| {
        let moved = moved.borrow();
        if moved.is_empty() {
            return s;
        }
        rewrite(s, &moved)
    })
}

fn rewrite<'a>(s: Cow<'a, str>, moved: &[(Chord, String)]) -> Cow<'a, str> {
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut rest = s.as_ref();
    while let Some(start) = rest.find(['⌘', '⌥', '⇧']) {
        out.push_str(&rest[..start]);
        let token = &rest[start..];
        // A run of modifiers and the key after it.
        let mods = token
            .char_indices()
            .find(|(_, c)| !matches!(c, '⌘' | '⌥' | '⇧'))
            .map_or(token.len(), |(i, _)| i);
        let len = token[mods..]
            .chars()
            .next()
            .map_or(mods, |k| mods + k.len_utf8());
        let found =
            Chord::parse(&token[..len]).and_then(|c| moved.iter().find(|(from, _)| *from == c));
        match found {
            Some((_, to)) => {
                out.push_str(to);
                changed = true;
            }
            None => out.push_str(&token[..len]),
        }
        rest = &token[len..];
    }
    if !changed {
        return s;
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(s: &str) -> Chord {
        Chord::parse(s).unwrap_or_else(|| panic!("{s} is a chord"))
    }

    #[test]
    fn chords_read_and_write_mac_glyphs() {
        assert_eq!(chord("⌘O"), Chord::cmd('o'));
        assert_eq!(chord("⇧⌘H"), Chord::cmd_shift('h'));
        assert_eq!(chord("⌘⇧H").label(), "⌘⇧H");
        assert_eq!(chord("⌘<"), Chord::cmd(','));
        assert_eq!(chord("⌘⌥⇧K").label(), "⌘⌥⇧K");
        assert_eq!(Chord::parse("O"), None);
        assert_eq!(Chord::parse("⇧O"), None);
        assert_eq!(Chord::parse("⌘OK"), None);
    }

    #[test]
    fn a_press_is_a_chord_by_its_physical_key() {
        use key::{Code, Physical};
        use keyboard::Modifiers as M;
        let korean = Key::Character("ㅐ".into());
        assert_eq!(
            Chord::of_press(&korean, M::COMMAND, Physical::Code(Code::KeyO)),
            Some(Chord::cmd('o'))
        );
        let comma = Key::Character("<".into());
        assert_eq!(
            Chord::of_press(&comma, M::COMMAND | M::SHIFT, Physical::Code(Code::Comma)),
            Some(Chord::cmd_shift(','))
        );
        let o = Key::Character("o".into());
        assert_eq!(
            Chord::of_press(&o, M::empty(), Physical::Code(Code::KeyO)),
            None
        );
    }

    #[test]
    fn the_defaults_are_neither_reserved_nor_shared() {
        let map = Keymap::default();
        for &a in ACTIONS {
            let c = a.default_chord();
            assert_eq!(reserved(c), None, "{}", a.id());
            assert_eq!(map.action(c), Some(a));
        }
        assert!(map.to_settings().is_empty());
    }

    #[test]
    fn a_shortcut_moves_only_to_a_free_key() {
        let mut map = Keymap::default();
        assert!(map.set(Action::Refresh, chord("⌘C")).is_err());
        let taken = map.set(Action::Refresh, chord("⌘O"));
        assert!(taken.is_err_and(|e| e.contains("open or clone")));
        map.set(Action::Refresh, chord("⌘⇧R")).expect("free");
        assert_eq!(map.action(chord("⌘⇧R")), Some(Action::Refresh));
        assert_eq!(map.action(chord("⌘R")), None);
        assert_eq!(
            map.to_settings(),
            BTreeMap::from([("refresh".into(), "⌘⇧R".into())])
        );
        // Its old key is free for another now.
        map.set(Action::Open, chord("⌘R")).expect("free again");
        // ⌘R is Open's now: Refresh goes back once Open does.
        assert!(map.reset(Action::Refresh).is_err());
        assert!(map.reset(Action::Open).is_ok());
        assert!(map.reset(Action::Refresh).is_ok());
        assert_eq!(map, Keymap::default());
    }

    #[test]
    fn the_settings_file_keeps_what_it_can() {
        let keys = BTreeMap::from([
            ("refresh".to_owned(), "⌘O".to_owned()),
            ("find".to_owned(), "⌘C".to_owned()),
            ("nope".to_owned(), "⌘K".to_owned()),
            ("history".to_owned(), "H".to_owned()),
        ]);
        let (map, notes) = Keymap::from_settings(&keys);
        assert_eq!(map.action(chord("⌘O")), Some(Action::Refresh));
        // Open's key went to refresh: it has none.
        assert_eq!(map.chord(Action::Open), None);
        assert_eq!(map.chord(Action::FindInFile), Some(chord("⌘F")));
        assert_eq!(map.chord(Action::ToggleHistory), Some(chord("⌘⇧H")));
        assert_eq!(notes.len(), 4, "{notes:?}");
    }

    #[test]
    fn labels_follow_moved_shortcuts() {
        let mut map = Keymap::default();
        map.set(Action::Refresh, chord("⌘⇧R")).expect("free");
        map.set(Action::Open, chord("⌘R")).expect("free");
        let moved = map.moved();
        let r = |s: &'static str| rewrite(Cow::Borrowed(s), &moved).into_owned();
        // One pass: ⌘O → ⌘R does not then become ⌘⇧R.
        assert_eq!(r("[ Open ⌘O ] · ⌘R refresh"), "[ Open ⌘R ] · ⌘⇧R refresh");
        assert_eq!(r("⌘⇧R and ⌘L"), "⌘⇧R and ⌘L");
        assert_eq!(r("⇧⌘Z redo"), "⇧⌘Z redo");
        assert!(matches!(
            rewrite(Cow::Borrowed("⌘L prompt"), &moved),
            Cow::Borrowed(_)
        ));
    }
}
