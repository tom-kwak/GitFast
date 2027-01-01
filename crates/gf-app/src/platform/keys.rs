//! Shortcut labels for the current platform.
//!
//! gf's strings write shortcuts with macOS glyphs (`⌘⇧K`, `⌃⇥`, `⏎`).
//! [`local`] turns them into the platform's own notation where they are
//! drawn: on macOS it returns its input unchanged; elsewhere `⌘⇧K` becomes
//! `Ctrl+Shift+K`. Only the label changes: key handling already maps ⌘ to
//! Ctrl through `Modifiers::command()`.
//!
//! The text helpers in `widgets` (`mono`, `dim`) call it, so feature code
//! keeps writing mac glyphs and never calls this itself.

use std::borrow::Cow;

use iced::keyboard::{Key, Modifiers, key};

use crate::keymap::Chord;

/// The label of the key that switches between gf's prompt and the tab's
/// shell. F12 works everywhere; macOS also has ⌘T.
pub const TERMINAL: &str = if cfg!(target_os = "macos") {
    "⌘T"
} else {
    "F12"
};

/// The shell's own clipboard and screen shortcuts.
pub const TERMINAL_COPY: &str = if cfg!(target_os = "macos") {
    "⌘C"
} else {
    "⌃⇧C"
};
pub const TERMINAL_PASTE: &str = if cfg!(target_os = "macos") {
    "⌘V"
} else {
    "⌃⇧V"
};
pub const TERMINAL_CLEAR: &str = if cfg!(target_os = "macos") {
    "⌘K"
} else {
    "⌃⇧K"
};

/// Finds text in the shell: Windows Terminal's key off macOS, where Ctrl+F
/// is the shell's (readline forward-char, vim page down).
pub const TERMINAL_FIND: &str = if cfg!(target_os = "macos") {
    "⌘F"
} else {
    "⌃⇧F"
};
/// The matches above and below, also while the shell has the keys. Ctrl+G
/// stays with the shell off macOS (readline abort).
pub const TERMINAL_FIND_OLDER: &str = if cfg!(target_os = "macos") {
    "⌘⇧G"
} else {
    "⇧F3"
};
pub const TERMINAL_FIND_NEWER: &str = if cfg!(target_os = "macos") {
    "⌘G"
} else {
    "F3"
};

/// Splits the shown shell: ⌘\ on macOS, VS Code's Ctrl+Shift+5
/// elsewhere (Ctrl+\ is SIGQUIT in a POSIX shell, as in Git Bash).
pub const TERMINAL_SPLIT: &str = if cfg!(target_os = "macos") {
    "⌘\\"
} else {
    "⌃⇧5"
};

/// Moves between the shells of a split: VS Code's keys (and iTerm2's,
/// Windows Terminal's).
pub const TERMINAL_PANE: &str = if cfg!(target_os = "macos") {
    "⌘⌥←/→"
} else {
    "⌥←/→"
};

/// Line-editing shortcuts depend on which keys the terminal sends.
pub const TERMINAL_MOVEMENT: &str = if cfg!(target_os = "macos") {
    "⌘←/→ line start/end · ⌥←/→ word"
} else {
    "Home/End line start/end · ⌃←/→ word"
};

/// Whether this key press switches between gf's prompt and the tab's
/// shell: F12, or ⌘T on macOS. Ctrl+T stays with the shell elsewhere
/// (readline transpose, fzf).
fn toggles_terminal_on(mac: bool, k: &Key, modifiers: Modifiers, physical: key::Physical) -> bool {
    if modifiers.is_empty() && k.as_ref() == Key::Named(key::Named::F12) {
        return true;
    }
    // By layout-independent key: ⌘T works with the Korean input method too.
    mac && modifiers == Modifiers::LOGO && k.to_latin(physical) == Some('t')
}

/// Keys of the terminal panel that gf keeps even while a shell has focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalKey {
    /// F12 (⌘T on macOS): between gf's prompt and the shell.
    Toggle,
    /// ⇧F12: move the terminal between the panel and the main area.
    Move,
    /// ⌘⇧T: another shell in the tab.
    New,
    /// ⌘⇧↑ / ⌘⇧↓: the card above / below.
    Cycle { back: bool },
    /// [`TERMINAL_SPLIT`]: another shell beside the shown one.
    Split,
    /// [`TERMINAL_PANE`]: the shell left / right in the split.
    Pane { back: bool },
}

/// Whether this press is AltGr typing a character. Off macOS, AltGr comes
/// as Ctrl+Alt: with a character to type (`|`, `ć`, `@` on many layouts)
/// it is text, not a ⌘⌥ chord such as ⌥⌘W.
pub fn types_with_alt_gr(modifiers: Modifiers, text: Option<&str>) -> bool {
    alt_gr_on(!cfg!(target_os = "macos"), modifiers, text)
}

fn alt_gr_on(pc: bool, modifiers: Modifiers, text: Option<&str>) -> bool {
    pc && modifiers.control()
        && modifiers.alt()
        && text.is_some_and(|t| t.chars().any(|c| !c.is_control()))
}

pub fn terminal_key(k: &Key, modifiers: Modifiers, physical: key::Physical) -> Option<TerminalKey> {
    terminal_key_on(cfg!(target_os = "macos"), k, modifiers, physical)
}

fn terminal_key_on(
    mac: bool,
    k: &Key,
    modifiers: Modifiers,
    physical: key::Physical,
) -> Option<TerminalKey> {
    if toggles_terminal_on(mac, k, modifiers, physical) {
        return Some(TerminalKey::Toggle);
    }
    if modifiers == Modifiers::SHIFT && k.as_ref() == Key::Named(key::Named::F12) {
        return Some(TerminalKey::Move);
    }
    let command = if mac {
        Modifiers::LOGO
    } else {
        Modifiers::CTRL
    };
    if let Some(split) = split_key_on(mac, k, modifiers, physical) {
        return Some(split);
    }
    if modifiers != command | Modifiers::SHIFT {
        return None;
    }
    match k.as_ref() {
        Key::Named(key::Named::ArrowUp) => Some(TerminalKey::Cycle { back: true }),
        Key::Named(key::Named::ArrowDown) => Some(TerminalKey::Cycle { back: false }),
        // By layout-independent key, like ⌘T.
        _ => matches!(k.to_latin(physical), Some('t' | 'T')).then_some(TerminalKey::New),
    }
}

/// The split keys ([`TERMINAL_SPLIT`], [`TERMINAL_PANE`]), by key
/// position: the Korean layout types `₩` on the backslash key.
fn split_key_on(
    mac: bool,
    k: &Key,
    modifiers: Modifiers,
    physical: key::Physical,
) -> Option<TerminalKey> {
    use key::{Code, Named, Physical};
    let (split, pane) = if mac {
        (
            (Modifiers::LOGO, Code::Backslash),
            Modifiers::LOGO | Modifiers::ALT,
        )
    } else {
        (
            (Modifiers::CTRL | Modifiers::SHIFT, Code::Digit5),
            Modifiers::ALT,
        )
    };
    if modifiers == split.0 && physical == Physical::Code(split.1) {
        return Some(TerminalKey::Split);
    }
    if modifiers != pane {
        return None;
    }
    match k.as_ref() {
        Key::Named(Named::ArrowLeft) => Some(TerminalKey::Pane { back: true }),
        Key::Named(Named::ArrowRight) => Some(TerminalKey::Pane { back: false }),
        _ => None,
    }
}

/// The keys that open the menu bar in the window: F10 (`Some(None)`) or
/// Alt and a letter. Never on macOS, whose menus are the system's.
pub fn menu_bar_key(
    k: &Key,
    modifiers: Modifiers,
    physical: key::Physical,
) -> Option<Option<char>> {
    menu_bar_key_on(cfg!(target_os = "macos"), k, modifiers, physical)
}

fn menu_bar_key_on(
    mac: bool,
    k: &Key,
    modifiers: Modifiers,
    physical: key::Physical,
) -> Option<Option<char>> {
    if mac {
        return None;
    }
    if modifiers.is_empty() && k.as_ref() == Key::Named(key::Named::F10) {
        return Some(None);
    }
    if modifiers != Modifiers::ALT {
        return None;
    }
    let letter = k.to_latin(physical)?.to_ascii_lowercase();
    letter.is_ascii_alphabetic().then_some(Some(letter))
}

/// Whether a press in a shell opens its find bar ([`TERMINAL_FIND`]).
/// `find`: it is gf's Find shortcut, which may be moved; off macOS the
/// shell keeps that one.
pub fn opens_terminal_find(chord: Option<Chord>, find: bool) -> bool {
    opens_find_on(cfg!(target_os = "macos"), chord, find)
}

fn opens_find_on(mac: bool, chord: Option<Chord>, find: bool) -> bool {
    if mac { find } else { chord == Some(PC_FIND) }
}

const PC_FIND: Chord = Chord {
    alt: false,
    shift: true,
    key: 'f',
};

/// Whether a next / previous match shortcut pressed in a shell is gf's:
/// F3 (no chord) everywhere, ⌘G only on macOS.
pub fn moves_terminal_match(chord: Option<Chord>) -> bool {
    cfg!(target_os = "macos") || chord.is_none()
}

/// Whether gf keeps this press in a shell from it for the find bar
/// (`finding`: which is open). ⌘ chords never reach a shell on macOS.
pub fn find_keeps(k: &Key, modifiers: Modifiers, physical: key::Physical, finding: bool) -> bool {
    find_keeps_on(cfg!(target_os = "macos"), k, modifiers, physical, finding)
}

fn find_keeps_on(
    mac: bool,
    k: &Key,
    modifiers: Modifiers,
    physical: key::Physical,
    finding: bool,
) -> bool {
    match k.as_ref() {
        Key::Named(key::Named::Escape) => finding && modifiers.is_empty(),
        Key::Named(key::Named::F3) => {
            finding && (modifiers.is_empty() || modifiers == Modifiers::SHIFT)
        }
        _ => {
            !mac && modifiers == Modifiers::CTRL | Modifiers::SHIFT
                && matches!(k.to_latin(physical), Some('f' | 'F'))
        }
    }
}

/// `s` with shortcut glyphs in the platform's notation, and the keys of
/// shortcuts the user moved (see [`crate::keymap::relabel`]).
pub fn local(s: Cow<'_, str>) -> Cow<'_, str> {
    as_is(crate::keymap::relabel(s))
}

/// [`local`] without following moved shortcuts: for the one place that
/// names a key as it is (Settings → Keyboard' defaults).
pub fn as_is(s: Cow<'_, str>) -> Cow<'_, str> {
    if cfg!(target_os = "macos") {
        s
    } else {
        to_pc(s)
    }
}

/// Modifier glyphs, in the order PCs write them (Ctrl+Alt+Shift).
fn modifier(c: char) -> Option<(u8, &'static str)> {
    match c {
        '⌘' | '⌃' => Some((0, "Ctrl")),
        '⌥' => Some((1, "Alt")),
        '⇧' => Some((2, "Shift")),
        _ => None,
    }
}

/// Key glyphs spelled out on PCs.
fn key_name(c: char) -> Option<&'static str> {
    match c {
        '⇥' => Some("Tab"),
        '⏎' => Some("Enter"),
        '⌫' => Some("Backspace"),
        '⌦' => Some("Delete"),
        '⎋' => Some("Esc"),
        _ => None,
    }
}

fn is_glyph(c: char) -> bool {
    modifier(c).is_some() || key_name(c).is_some()
}

/// The PC notation of `s`, whatever platform runs it (tested everywhere).
fn to_pc(s: Cow<'_, str>) -> Cow<'_, str> {
    if !s.chars().any(is_glyph) {
        return s;
    }
    let mut out = String::with_capacity(s.len() + 16);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if modifier(c).is_none() {
            match key_name(c) {
                Some(name) => out.push_str(name),
                None => out.push(c),
            }
            continue;
        }
        // A run of modifiers, then the key they go with (if any).
        let mut mods: [Option<&str>; 3] = [None; 3];
        let mut next = Some(c);
        while let Some((i, name)) = next.and_then(modifier) {
            mods[usize::from(i)] = Some(name);
            next = chars.next_if(|n| modifier(*n).is_some());
        }
        let joined: Vec<&str> = mods.into_iter().flatten().collect();
        out.push_str(&joined.join("+"));
        match chars.peek().copied() {
            // `(⌘)` names the key alone; `⌘,` is a shortcut.
            Some(k) if !k.is_whitespace() && k != ')' => {
                chars.next();
                out.push('+');
                match key_name(k) {
                    Some(name) => out.push_str(name),
                    None => out.extend(k.to_uppercase()),
                }
            }
            _ => {}
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(s: &str) -> String {
        to_pc(Cow::Borrowed(s)).into_owned()
    }

    #[test]
    fn modifiers_join_with_plus_in_pc_order() {
        assert_eq!(pc("⌘O"), "Ctrl+O");
        assert_eq!(pc("⌘⇧Z"), "Ctrl+Shift+Z");
        assert_eq!(pc("⇧⌘Z"), "Ctrl+Shift+Z");
        assert_eq!(pc("⌥⌘K"), "Ctrl+Alt+K");
        assert_eq!(pc("⌃⇥"), "Ctrl+Tab");
        assert_eq!(pc("⌃⇧⇥"), "Ctrl+Shift+Tab");
        assert_eq!(pc("⌘⏎"), "Ctrl+Enter");
        assert_eq!(pc("⌘⌫"), "Ctrl+Backspace");
        assert_eq!(pc("settings (⌘,)"), "settings (Ctrl+,)");
        assert_eq!(pc("⌘⇧[ / ⌘⇧]"), "Ctrl+Shift+[ / Ctrl+Shift+]");
        assert_eq!(pc("⌘⌥⇧[ ⌘⌥⇧]"), "Ctrl+Alt+Shift+[ Ctrl+Alt+Shift+]");
    }

    #[test]
    fn keys_are_spelled_out_and_text_is_kept() {
        assert_eq!(pc("⌘1-9"), "Ctrl+1-9");
        assert_eq!(pc("⌘k"), "Ctrl+K");
        assert_eq!(pc("⏎ confirm  ⎋ cancel"), "Enter confirm  Esc cancel");
        assert_eq!(
            pc("(↑/↓ history, ⇥ complete)"),
            "(↑/↓ history, Tab complete)"
        );
        assert_eq!(
            pc("⌘O open · ⌘R refresh · ? help"),
            "Ctrl+O open · Ctrl+R refresh · ? help"
        );
        assert_eq!(pc("[ Open ⌘O ]"), "[ Open Ctrl+O ]");
        assert_eq!(pc("hold ⌘ to"), "hold Ctrl to");
        assert_eq!(pc("(⌘)"), "(Ctrl)");
    }

    #[test]
    fn text_without_glyphs_is_not_copied() {
        assert!(matches!(
            to_pc(Cow::Borrowed("plain ↑↓ ●")),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn f12_toggles_the_terminal_everywhere_and_cmd_t_only_on_macos() {
        use key::{Code, Named, Physical};
        let f12 = Key::Named(Named::F12);
        let t = Key::Character("t".into());
        let korean_t = Key::Character("ㅅ".into());
        let any = Physical::Code(Code::F12);
        let key_t = Physical::Code(Code::KeyT);
        for mac in [true, false] {
            assert!(toggles_terminal_on(mac, &f12, Modifiers::empty(), any));
            assert_eq!(
                terminal_key_on(mac, &f12, Modifiers::SHIFT, any),
                Some(TerminalKey::Move)
            );
            assert!(!toggles_terminal_on(mac, &f12, Modifiers::SHIFT, any));
            assert!(!toggles_terminal_on(mac, &t, Modifiers::CTRL, key_t));
            assert!(!toggles_terminal_on(mac, &t, Modifiers::empty(), key_t));
        }
        assert!(toggles_terminal_on(true, &t, Modifiers::LOGO, key_t));
        assert!(toggles_terminal_on(true, &korean_t, Modifiers::LOGO, key_t));
        assert!(!toggles_terminal_on(
            true,
            &t,
            Modifiers::LOGO | Modifiers::SHIFT,
            key_t
        ));
        assert!(!toggles_terminal_on(false, &t, Modifiers::LOGO, key_t));
    }

    #[test]
    fn the_split_keys_follow_vs_code_on_each_platform() {
        use key::{Code, Named, Physical};
        let backslash = Physical::Code(Code::Backslash);
        let five = Physical::Code(Code::Digit5);
        let won = Key::Character("₩".into());
        let percent = Key::Character("%".into());
        // ⌘\ on macOS, by position (Korean layouts type ₩ there).
        assert_eq!(
            terminal_key_on(true, &won, Modifiers::LOGO, backslash),
            Some(TerminalKey::Split)
        );
        // Ctrl+\ is the shell's (SIGQUIT) on PCs; Ctrl+Shift+5 splits.
        assert_eq!(
            terminal_key_on(false, &won, Modifiers::CTRL, backslash),
            None
        );
        assert_eq!(
            terminal_key_on(false, &percent, Modifiers::CTRL | Modifiers::SHIFT, five),
            Some(TerminalKey::Split)
        );
        let left = Key::Named(Named::ArrowLeft);
        let right = Key::Named(Named::ArrowRight);
        let arrow = Physical::Code(Code::ArrowLeft);
        let mac_pane = Modifiers::LOGO | Modifiers::ALT;
        assert_eq!(
            terminal_key_on(true, &left, mac_pane, arrow),
            Some(TerminalKey::Pane { back: true })
        );
        assert_eq!(
            terminal_key_on(false, &right, Modifiers::ALT, arrow),
            Some(TerminalKey::Pane { back: false })
        );
        // ⌥←/→ moves by word in a macOS shell.
        assert_eq!(terminal_key_on(true, &left, Modifiers::ALT, arrow), None);
    }

    #[test]
    fn cmd_shift_t_opens_another_shell_and_arrows_move_between_cards() {
        use key::{Code, Named, Physical};
        let t = Key::Character("T".into());
        let korean_t = Key::Character("ㅆ".into());
        let key_t = Physical::Code(Code::KeyT);
        let up = Key::Named(Named::ArrowUp);
        let down = Key::Named(Named::ArrowDown);
        let arrow = Physical::Code(Code::ArrowUp);
        for (mac, command) in [(true, Modifiers::LOGO), (false, Modifiers::CTRL)] {
            let both = command | Modifiers::SHIFT;
            assert_eq!(
                terminal_key_on(mac, &t, both, key_t),
                Some(TerminalKey::New)
            );
            assert_eq!(
                terminal_key_on(mac, &korean_t, both, key_t),
                Some(TerminalKey::New)
            );
            assert_eq!(
                terminal_key_on(mac, &up, both, arrow),
                Some(TerminalKey::Cycle { back: true })
            );
            assert_eq!(
                terminal_key_on(mac, &down, both, arrow),
                Some(TerminalKey::Cycle { back: false })
            );
            // Without Shift the arrows and T stay with the shell (Ctrl+T on PCs).
            assert_eq!(terminal_key_on(mac, &up, command, arrow), None);
            assert_eq!(terminal_key_on(mac, &t, Modifiers::SHIFT, key_t), None);
        }
        assert_eq!(
            terminal_key_on(false, &Key::Named(Named::F12), Modifiers::empty(), arrow),
            Some(TerminalKey::Toggle)
        );
    }

    #[test]
    fn a_shell_keeps_ctrl_f_and_gives_escape_only_to_an_open_find_bar() {
        use key::{Code, Named, Physical};
        let f = Key::Character("f".into());
        let korean_f = Key::Character("ㄹ".into());
        let key_f = Physical::Code(Code::KeyF);
        let pc = Modifiers::CTRL | Modifiers::SHIFT;
        assert!(find_keeps_on(false, &korean_f, pc, key_f, false));
        assert!(!find_keeps_on(false, &f, Modifiers::CTRL, key_f, true));
        assert!(!find_keeps_on(true, &f, pc, key_f, true));
        let escape = Key::Named(Named::Escape);
        let f3 = Key::Named(Named::F3);
        let any = Physical::Code(Code::Escape);
        for mac in [true, false] {
            for key in [&escape, &f3] {
                assert!(find_keeps_on(mac, key, Modifiers::empty(), any, true));
                assert!(!find_keeps_on(mac, key, Modifiers::empty(), any, false));
            }
            assert!(find_keeps_on(mac, &f3, Modifiers::SHIFT, any, true));
        }
        // ⌘F, moved or not, on macOS; Ctrl+Shift+F elsewhere.
        assert!(opens_find_on(true, None, true));
        assert!(!opens_find_on(true, Some(PC_FIND), false));
        assert!(opens_find_on(false, Some(PC_FIND), false));
        assert!(!opens_find_on(false, None, true));
    }

    #[test]
    fn f10_and_alt_letters_open_the_menus_off_macos() {
        let press = |mac, k: Key, modifiers, code| {
            menu_bar_key_on(mac, &k, modifiers, key::Physical::Code(code))
        };
        let f = |s: &str| Key::Character(s.into());
        let f10 = Key::Named(key::Named::F10);
        assert_eq!(
            press(false, f10.clone(), Modifiers::empty(), key::Code::F10),
            Some(None)
        );
        assert_eq!(press(true, f10, Modifiers::empty(), key::Code::F10), None);
        for typed in ["f", "ㄹ"] {
            assert_eq!(
                press(false, f(typed), Modifiers::ALT, key::Code::KeyF),
                Some(Some('f'))
            );
        }
        let alt_gr = Modifiers::ALT | Modifiers::CTRL;
        assert_eq!(press(false, f("f"), alt_gr, key::Code::KeyF), None);
        assert_eq!(
            press(false, f("f"), Modifiers::empty(), key::Code::KeyF),
            None
        );
    }

    #[test]
    fn alt_gr_typing_is_no_chord_off_macos() {
        let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
        assert!(alt_gr_on(true, ctrl_alt, Some("|")), "AltGr+W, Hungarian");
        assert!(alt_gr_on(true, ctrl_alt, Some("ć")), "AltGr+C, Polish");
        assert!(
            !alt_gr_on(true, ctrl_alt, None),
            "Ctrl+Alt+W typing nothing"
        );
        assert!(!alt_gr_on(true, ctrl_alt, Some("\u{17}")), "a control code");
        assert!(!alt_gr_on(true, Modifiers::CTRL, Some("w")));
        assert!(!alt_gr_on(false, ctrl_alt, Some("|")), "macOS has no AltGr");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_keeps_the_glyphs() {
        assert_eq!(local(Cow::Borrowed("⌘⇧K")), "⌘⇧K");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn other_platforms_spell_shortcuts_out() {
        assert_eq!(local(Cow::Borrowed("⌘⇧K")), "Ctrl+Shift+K");
    }
}
