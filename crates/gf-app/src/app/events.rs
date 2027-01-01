//! Translates global iced input and window events into app messages.

use iced::{event, keyboard, mouse, window};

use super::{Message, focus};
use crate::features::{context_menu, diff_view};
use crate::nav::{Key, Nav};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Open,
    /// ⌘,: app-wide preferences.
    Settings,
    /// ⌘⌫: forget the selected repository in the open window.
    Forget,
    /// ⌃⇥ / ⌃⇧⇥: walk the tabs in most-recently-used order.
    CycleTab {
        back: bool,
    },
    /// ⌘P: the dropdown of all tabs (`▾ N tabs`).
    TabList,
    /// ⌘Z / ⌘⇧Z outside text fields.
    Undo,
    Redo,
    /// ⌘⇧[ / ⌘⇧]: the tab to the left / right.
    PrevTab,
    NextTab,
    /// ⌘⌥⇧[ / ⌘⌥⇧]: move the active tab one place left / right.
    MoveTab {
        right: bool,
    },
    /// ⌘⌥[ / ⌘⌥]: move the main area's opened tab one place left / right.
    MoveOpenedTab {
        right: bool,
    },
    CloseTab,
    Refresh,
    /// ⌘⇧A: the repository in the external editor (GitHub Desktop's key).
    OpenInEditor,
    SelectTab(usize),
    FocusPrompt,
    ToggleLog,
    ToggleTerminal,
    MoveTerminal,
    /// ⌘⇧T: another shell in the tab.
    NewTerminal,
    /// ⌘⇧↑ / ⌘⇧↓: the terminal card above / below.
    CycleTerminal {
        back: bool,
    },
    /// ⌘\ (Ctrl+Shift+5 on PCs): another shell beside the shown one.
    SplitTerminal,
    /// ⌘⌥← / ⌘⌥→ (Alt+←/→ on PCs): the shell left / right in the split.
    PaneTerminal {
        back: bool,
    },
    ToggleRefs,
    /// ⌘⇧B: REFS ⇄ WORKTREES in the refs panel.
    RefsMode,
    ToggleHistory,
    ToggleLocal,
    /// ⌘⇧P: pull / merge requests.
    Requests,
    /// ⌘N: what the `+` beside the main area's tabs offers.
    New,
    HistoryPrev,
    HistoryNext,
    Complete,
    Commit,
    Escape,
    Enter,
    /// ⌘[ / ⌘]: HISTORY / WORKING TREE mode of the main area.
    CodeView(diff_view::Role),
    FindInFile,
    /// ⌥⌘F: find and replace in the file viewer.
    ReplaceInFile,
    /// ⌘⇧F: search the text of every file.
    FindInFiles,
    /// ⌥⌘B: blame beside the file in the file viewer.
    BlameInViewer,
    /// ⌘S: write the file being edited in the file viewer.
    Save,
    FindMatch {
        back: bool,
    },
    /// ⌘C outside text fields: the selected diff lines.
    Copy,
    /// ⌘A outside text fields: every line of the diff in focus, or every
    /// working tree file.
    SelectAll,
    /// F10, or Alt and a title's letter: menu `i` of the window's menu bar.
    MenuBar(usize),
    Quit,
}

/// All global input handling. Uses `listen_with` (not `keyboard::listen`)
/// so ⌘ shortcuts work even while a text field has focus and captured the
/// key — the prompt is focused most of the time.
pub(super) fn global_event(
    event: iced::Event,
    status: event::Status,
    _id: window::Id,
) -> Option<Message> {
    match event {
        // Release can arrive in the same event batch that starts the drag,
        // before its motion subscription is installed.
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::DragReleased)
        }
        iced::Event::Mouse(mouse::Event::CursorLeft) => Some(Message::DragCancelled),
        iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Modifiers(m)),
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            physical_key,
            repeat,
            text,
            ..
        }) => {
            // AltGr typing (Ctrl+Alt off macOS) is text for the field.
            let chord = (!crate::platform::keys::types_with_alt_gr(modifiers, text.as_deref()))
                .then(|| crate::keymap::Chord::of_press(&key, modifiers, physical_key))
                .flatten();
            let input = focus::KeyInput {
                shortcut: shortcut(&key, modifiers, physical_key, status)
                    .filter(|s| !repeat || s.repeats()),
                menu: menu_key(&key, modifiers, physical_key),
                nav: nav_key(&key, &modified_key, modifiers, physical_key),
                chord,
            };
            (input.shortcut.is_some()
                || input.menu.is_some()
                || input.nav.is_some()
                || input.chord.is_some())
            .then_some(Message::KeyInput(input))
        }
        iced::Event::InputMethod(iced::advanced::input_method::Event::Preedit(text, _)) => {
            Some(Message::Composing(!text.is_empty()))
        }
        iced::Event::InputMethod(iced::advanced::input_method::Event::Closed) => {
            Some(Message::Composing(false))
        }
        // Native dialogs can swallow the key-up of ⌘; never keep it stuck.
        iced::Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => {
            Some(Message::WindowSize(size))
        }
        iced::Event::Window(window::Event::Focused) => Some(Message::WindowFocus(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(Message::WindowFocus(false)),
        iced::Event::Window(window::Event::FileHovered(_)) => Some(Message::FileHovered),
        iced::Event::Window(window::Event::FilesHoveredLeft) => Some(Message::FileHoverLeft),
        iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
        _ => None,
    }
}

/// Keys an open menu understands: letters and digits (by physical
/// key, so the Korean input method works too), ↑/↓ and Enter, without
/// modifiers.
fn menu_key(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    physical: keyboard::key::Physical,
) -> Option<context_menu::Key> {
    use keyboard::key::{Key, Named};
    if !modifiers.is_empty() {
        return None;
    }
    match key.as_ref() {
        Key::Named(Named::ArrowUp) => Some(context_menu::Key::Up),
        Key::Named(Named::ArrowDown) => Some(context_menu::Key::Down),
        Key::Named(Named::Enter) => Some(context_menu::Key::Enter),
        _ => key
            .to_latin(physical)
            .filter(char::is_ascii_alphanumeric)
            .map(context_menu::Key::Char),
    }
}

/// Keys that move around panels: arrows, paging, Enter, Space, ⇥ (with
/// or without Shift) and plain symbols/letters (by physical key). `key` is
/// the key without its modifiers, `modified` what it types with them.
fn nav_key(
    key: &keyboard::Key,
    modified: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    physical: keyboard::key::Physical,
) -> Option<Nav> {
    use keyboard::key::{Key as K, Named};
    let shift = modifiers.shift();
    if modifiers.command() || modifiers.alt() || modifiers.control() {
        return None;
    }
    let key = match key.as_ref() {
        K::Named(Named::ArrowUp) => Key::Up,
        K::Named(Named::ArrowDown) => Key::Down,
        K::Named(Named::ArrowLeft) => Key::Left,
        K::Named(Named::ArrowRight) => Key::Right,
        K::Named(Named::PageUp) => Key::PageUp,
        K::Named(Named::PageDown) => Key::PageDown,
        K::Named(Named::Home) => Key::Home,
        K::Named(Named::End) => Key::End,
        K::Named(Named::Enter) => Key::Enter,
        K::Named(Named::Space) => Key::Space,
        K::Named(Named::Tab) => Key::Tab,
        // `?` is ⇧/ on most keyboards (`key` is `/` then), a key of its own
        // on some.
        _ if modified.as_ref() == K::Character("?") => Key::Char('?'),
        _ if shift => return None,
        _ => match key.to_latin(physical)? {
            ' ' => Key::Space,
            c if c.is_ascii_graphic() => Key::Char(c.to_ascii_lowercase()),
            _ => return None,
        },
    };
    Some(Nav { key, shift })
}

impl Shortcut {
    /// Whether holding the keys down runs the shortcut again. Opening a
    /// shell is not: a held ⌘⇧T would start one shell per key repeat.
    fn repeats(&self) -> bool {
        !matches!(self, Shortcut::NewTerminal | Shortcut::SplitTerminal)
    }
}

fn shortcut(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    physical: keyboard::key::Physical,
    status: event::Status,
) -> Option<Shortcut> {
    use crate::platform::keys::TerminalKey;
    use keyboard::key::{Code, Key, Named, Physical};
    match crate::platform::keys::terminal_key(key, modifiers, physical) {
        Some(TerminalKey::Toggle) => return Some(Shortcut::ToggleTerminal),
        Some(TerminalKey::Move) => return Some(Shortcut::MoveTerminal),
        Some(TerminalKey::New) => return Some(Shortcut::NewTerminal),
        Some(TerminalKey::Cycle { back }) => return Some(Shortcut::CycleTerminal { back }),
        Some(TerminalKey::Split) => return Some(Shortcut::SplitTerminal),
        Some(TerminalKey::Pane { back }) => return Some(Shortcut::PaneTerminal { back }),
        None => {}
    }
    if status != event::Status::Captured
        && let Some(letter) = crate::platform::keys::menu_bar_key(key, modifiers, physical)
    {
        let titles = &crate::features::menu_bar::TITLES;
        return match letter {
            None => Some(Shortcut::MenuBar(0)),
            Some(letter) => titles
                .iter()
                .position(|(_, l)| *l == letter)
                .map(Shortcut::MenuBar),
        };
    }
    // ⌃⇥ (Ctrl+Tab everywhere; on macOS ⌘ is a different key).
    if modifiers.control()
        && !modifiers.logo()
        && let Key::Named(Named::Tab) = key.as_ref()
    {
        return Some(Shortcut::CycleTab {
            back: modifiers.shift(),
        });
    }
    if modifiers.command() {
        // ⌘⌥⇧[ / ⌘⌥⇧]: move the repository tab, without ⇧ the main area's
        // (⌥ makes macOS type “ / ’, so by key).
        if modifiers.alt()
            && let Physical::Code(code @ (Code::BracketLeft | Code::BracketRight)) = physical
        {
            let right = code == Code::BracketRight;
            return Some(if modifiers.shift() {
                Shortcut::MoveTab { right }
            } else {
                Shortcut::MoveOpenedTab { right }
            });
        }
        match key.as_ref() {
            Key::Named(Named::Enter) => return Some(Shortcut::Commit),
            Key::Named(Named::Backspace) => return Some(Shortcut::Forget),
            _ => {}
        }
        // Layout-independent: ⌘O works with the Korean input method too.
        // ⌘V/X are left to text fields; ⌘C/A/Z too while one has focus
        // (see `focus`).
        let edit = status == event::Status::Captured;
        return Some(match key.to_latin(physical)? {
            // Only when no text widget used them for its own text.
            'c' if !edit => Shortcut::Copy,
            'a' if !edit && !modifiers.shift() => Shortcut::SelectAll,
            'g' | 'G' if !modifiers.alt() => Shortcut::FindMatch {
                back: modifiers.shift(),
            },
            'z' | 'Z' if modifiers.shift() => Shortcut::Redo,
            'z' => Shortcut::Undo,
            's' if !modifiers.shift() && !modifiers.alt() => Shortcut::Save,
            // ⌘⇧[ / ⌘⇧]: previous / next repository tab (Safari, Terminal).
            '[' | '{' if modifiers.shift() => Shortcut::PrevTab,
            ']' | '}' if modifiers.shift() => Shortcut::NextTab,
            // Left tab / right tab of the main area.
            '[' => Shortcut::CodeView(diff_view::Role::Commit),
            ']' => Shortcut::CodeView(diff_view::Role::Local),
            'q' => Shortcut::Quit,
            d @ '1'..='9' => Shortcut::SelectTab(d as usize - '1' as usize),
            _ => return None,
        });
    }
    if let Key::Named(Named::Escape) = key.as_ref() {
        return Some(Shortcut::Escape);
    }
    // As ⌘G / ⌘⇧G; a shell keeps Ctrl+G off macOS.
    if let Key::Named(Named::F3) = key.as_ref()
        && (modifiers.is_empty() || modifiers == keyboard::Modifiers::SHIFT)
    {
        return Some(Shortcut::FindMatch {
            back: modifiers.shift(),
        });
    }
    // Plain keys only when no widget used them (e.g. Enter in a text field
    // is that field's submit).
    if status == event::Status::Captured || !modifiers.is_empty() {
        return None;
    }
    match key.as_ref() {
        Key::Named(Named::Enter) => Some(Shortcut::Enter),
        Key::Named(Named::ArrowUp) => Some(Shortcut::HistoryPrev),
        Key::Named(Named::ArrowDown) => Some(Shortcut::HistoryNext),
        Key::Named(Named::Tab) => Some(Shortcut::Complete),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyboard::key::{Code, Key, Named, Physical};

    fn press(
        key: Key,
        code: Code,
        modifiers: keyboard::Modifiers,
        status: event::Status,
    ) -> Option<Shortcut> {
        // As `on_key_press` does with the default keys.
        let physical = Physical::Code(code);
        shortcut(&key, modifiers, physical, status).or_else(|| {
            let chord = crate::keymap::Chord::of_press(&key, modifiers, physical)?;
            crate::keymap::Keymap::default()
                .action(chord)
                .map(crate::keymap::Action::shortcut)
        })
    }

    #[test]
    fn holding_the_new_shell_keys_opens_one_shell() {
        let held = |key: &str, code, repeat| {
            global_event(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Character(key.into()),
                    modified_key: Key::Character(key.into()),
                    physical_key: Physical::Code(code),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
                    text: None,
                    repeat,
                }),
                event::Status::Ignored,
                window::Id::unique(),
            )
        };
        let new = |m: Option<Message>| {
            matches!(
                m,
                Some(Message::KeyInput(focus::KeyInput {
                    shortcut: Some(Shortcut::NewTerminal),
                    ..
                }))
            )
        };
        assert!(new(held("t", Code::KeyT, false)));
        assert!(new(held("ㅅ", Code::KeyT, false)), "Korean input method");
        assert!(!new(held("t", Code::KeyT, true)), "key repeat");
        // Walking the cards keeps repeating while the arrow is held.
        assert!(matches!(
            global_event(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: Key::Named(Named::ArrowDown),
                    modified_key: Key::Named(Named::ArrowDown),
                    physical_key: Physical::Code(Code::ArrowDown),
                    location: keyboard::Location::Standard,
                    modifiers: keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT,
                    text: None,
                    repeat: true,
                }),
                event::Status::Ignored,
                window::Id::unique(),
            ),
            Some(Message::KeyInput(focus::KeyInput {
                shortcut: Some(Shortcut::CycleTerminal { back: false }),
                ..
            }))
        ));
    }

    #[test]
    fn command_shift_b_switches_the_refs_mode_and_command_b_hides_refs() {
        let cmd = keyboard::Modifiers::COMMAND;
        for (key, code) in [("B", Code::KeyB), ("ㅠ", Code::KeyB)] {
            assert_eq!(
                press(
                    Key::Character(key.into()),
                    code,
                    cmd | keyboard::Modifiers::SHIFT,
                    event::Status::Ignored
                ),
                Some(Shortcut::RefsMode)
            );
        }
        assert_eq!(
            press(
                Key::Character("b".into()),
                Code::KeyB,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::ToggleRefs)
        );
    }

    #[test]
    fn command_shift_a_opens_the_editor_and_command_a_still_selects_all() {
        let cmd = keyboard::Modifiers::COMMAND;
        for (key, code) in [("A", Code::KeyA), ("a", Code::KeyA), ("ㅁ", Code::KeyA)] {
            assert_eq!(
                press(
                    Key::Character(key.into()),
                    code,
                    cmd | keyboard::Modifiers::SHIFT,
                    event::Status::Ignored
                ),
                Some(Shortcut::OpenInEditor),
                "{key}"
            );
        }
        assert_eq!(
            press(
                Key::Character("a".into()),
                Code::KeyA,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::SelectAll)
        );
    }

    #[test]
    fn undo_keys_work_with_any_input_method() {
        let cmd = keyboard::Modifiers::COMMAND;
        // Korean input: the key reports 'ㅋ', the physical key is Z.
        assert_eq!(
            press(
                Key::Character("ㅋ".into()),
                Code::KeyZ,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::Undo)
        );
        assert_eq!(
            press(
                Key::Character("Z".into()),
                Code::KeyZ,
                cmd | keyboard::Modifiers::SHIFT,
                event::Status::Ignored
            ),
            Some(Shortcut::Redo)
        );
    }

    #[test]
    fn history_toggle_uses_shift_command_and_the_physical_key() {
        let cmd = keyboard::Modifiers::COMMAND;
        assert_eq!(
            press(
                Key::Character("ㅗ".into()),
                Code::KeyH,
                cmd,
                event::Status::Captured
            ),
            None
        );
        assert_eq!(
            press(
                Key::Character("ㅗ".into()),
                Code::KeyH,
                cmd | keyboard::Modifiers::SHIFT,
                event::Status::Captured
            ),
            Some(Shortcut::ToggleHistory)
        );
    }

    #[test]
    fn command_f_is_find_with_any_input_method() {
        let cmd = keyboard::Modifiers::COMMAND;
        // Korean input: the key reports 'ㄹ', the physical key is F.
        assert_eq!(
            press(
                Key::Character("ㄹ".into()),
                Code::KeyF,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::FindInFile)
        );
    }

    #[test]
    fn tab_switching_keys() {
        let ctrl = keyboard::Modifiers::CTRL;
        let tab = Key::Named(Named::Tab);
        assert_eq!(
            press(tab.clone(), Code::Tab, ctrl, event::Status::Captured),
            Some(Shortcut::CycleTab { back: false })
        );
        assert_eq!(
            press(
                tab,
                Code::Tab,
                ctrl | keyboard::Modifiers::SHIFT,
                event::Status::Ignored
            ),
            Some(Shortcut::CycleTab { back: true })
        );
        let cmd_shift = keyboard::Modifiers::COMMAND | keyboard::Modifiers::SHIFT;
        assert_eq!(
            press(
                Key::Character("{".into()),
                Code::BracketLeft,
                cmd_shift,
                event::Status::Ignored
            ),
            Some(Shortcut::PrevTab)
        );
        assert_eq!(
            press(
                Key::Character("}".into()),
                Code::BracketRight,
                cmd_shift,
                event::Status::Ignored
            ),
            Some(Shortcut::NextTab)
        );
        // With ⌥ too they move the tab (macOS types “ / ‘ with ⌥⇧[ / ⌥⇧]).
        let cmd_alt_shift = cmd_shift | keyboard::Modifiers::ALT;
        for (key, code, right) in [
            ("{", Code::BracketLeft, false),
            ("”", Code::BracketLeft, false),
            ("}", Code::BracketRight, true),
            ("’", Code::BracketRight, true),
        ] {
            assert_eq!(
                press(
                    Key::Character(key.into()),
                    code,
                    cmd_alt_shift,
                    event::Status::Ignored
                ),
                Some(Shortcut::MoveTab { right })
            );
        }
        // Without ⇧, the main area's.
        for (key, code, right) in [
            ("“", Code::BracketLeft, false),
            ("]", Code::BracketRight, true),
        ] {
            assert_eq!(
                press(
                    Key::Character(key.into()),
                    code,
                    keyboard::Modifiers::COMMAND | keyboard::Modifiers::ALT,
                    event::Status::Ignored
                ),
                Some(Shortcut::MoveOpenedTab { right })
            );
        }
        // Without either the brackets still switch the main area's mode.
        assert_eq!(
            press(
                Key::Character("[".into()),
                Code::BracketLeft,
                keyboard::Modifiers::COMMAND,
                event::Status::Ignored
            ),
            Some(Shortcut::CodeView(diff_view::Role::Commit))
        );
    }

    #[test]
    fn settings_shortcut_uses_the_physical_comma_key() {
        assert_eq!(
            press(
                Key::Character(",".into()),
                Code::Comma,
                keyboard::Modifiers::COMMAND,
                event::Status::Captured,
            ),
            Some(Shortcut::Settings)
        );
    }

    #[test]
    fn command_shortcuts_work_even_when_a_field_captured_the_key() {
        let cmd = keyboard::Modifiers::COMMAND;
        let o = Key::Character("o".into());
        assert_eq!(
            press(o.clone(), Code::KeyO, cmd, event::Status::Captured),
            Some(Shortcut::Open)
        );
        assert_eq!(
            press(
                Key::Character("2".into()),
                Code::Digit2,
                cmd,
                event::Status::Captured
            ),
            Some(Shortcut::SelectTab(1))
        );
        // Korean input method: the character is ㅐ but the physical key is O.
        assert_eq!(
            press(
                Key::Character("ㅐ".into()),
                Code::KeyO,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::Open)
        );
        // Clipboard keys stay with the text field.
        assert_eq!(
            press(
                Key::Character("c".into()),
                Code::KeyC,
                cmd,
                event::Status::Captured
            ),
            None
        );
        // Nobody used ⌘C / ⌘A: they copy / select the diff lines.
        assert_eq!(
            press(
                Key::Character("c".into()),
                Code::KeyC,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::Copy)
        );
        assert_eq!(
            press(
                Key::Character("ㅁ".into()),
                Code::KeyA,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::SelectAll)
        );
    }

    #[test]
    fn plain_keys_only_when_not_captured() {
        let none = keyboard::Modifiers::empty();
        let enter = Key::Named(Named::Enter);
        assert_eq!(
            press(enter.clone(), Code::Enter, none, event::Status::Captured),
            None
        );
        assert_eq!(
            press(enter, Code::Enter, none, event::Status::Ignored),
            Some(Shortcut::Enter)
        );
        assert_eq!(
            press(
                Key::Named(Named::Escape),
                Code::Escape,
                none,
                event::Status::Captured
            ),
            Some(Shortcut::Escape)
        );
        assert_eq!(
            press(
                Key::Character("o".into()),
                Code::KeyO,
                none,
                event::Status::Ignored
            ),
            None
        );
    }

    #[test]
    fn menu_keys_are_plain_letters_digits_arrows_and_enter() {
        let none = keyboard::Modifiers::empty();
        let k = |key: Key, code: Code, m| menu_key(&key, m, keyboard::key::Physical::Code(code));
        assert_eq!(
            k(Key::Character("p".into()), Code::KeyP, none),
            Some(context_menu::Key::Char('p'))
        );
        // Entries can be numbered.
        assert_eq!(
            k(Key::Character("2".into()), Code::Digit2, none),
            Some(context_menu::Key::Char('2'))
        );
        // Korean input method: physical key decides.
        assert_eq!(
            k(Key::Character("ㅔ".into()), Code::KeyP, none),
            Some(context_menu::Key::Char('p'))
        );
        assert_eq!(
            k(Key::Named(Named::ArrowDown), Code::ArrowDown, none),
            Some(context_menu::Key::Down)
        );
        assert_eq!(
            k(
                Key::Character("p".into()),
                Code::KeyP,
                keyboard::Modifiers::COMMAND
            ),
            None
        );
        // ⌘1 goes to a tab.
        assert_eq!(
            k(
                Key::Character("1".into()),
                Code::Digit1,
                keyboard::Modifiers::COMMAND
            ),
            None
        );
    }

    #[test]
    fn nav_keys_are_arrows_paging_and_plain_symbols() {
        let none = keyboard::Modifiers::empty();
        let typed = |key: &str, modified: &str, code, m| {
            let (key, modified) = (Key::Character(key.into()), Key::Character(modified.into()));
            nav_key(&key, &modified, m, Physical::Code(code)).map(|n| n.key)
        };
        let k = |key: Key, code: Code, m| nav_key(&key, &key, m, Physical::Code(code));
        assert_eq!(
            k(
                Key::Named(Named::ArrowDown),
                Code::ArrowDown,
                keyboard::Modifiers::SHIFT
            ),
            Some(Nav {
                key: crate::nav::Key::Down,
                shift: true
            })
        );
        // Korean input method: `ㅇ` is the D key.
        assert_eq!(
            k(Key::Character("ㅇ".into()), Code::KeyD, none),
            Some(Nav {
                key: crate::nav::Key::Char('d'),
                shift: false
            })
        );
        let shift = keyboard::Modifiers::SHIFT;
        assert_eq!(
            typed("/", "/", Code::Slash, none),
            Some(crate::nav::Key::Char('/'))
        );
        // iced takes the modifiers off `key`: ⇧/ is `/` that types `?`.
        assert_eq!(
            typed("/", "?", Code::Slash, shift),
            Some(crate::nav::Key::Char('?'))
        );
        // French: ⇧ and the comma key, where M is on a US keyboard.
        assert_eq!(
            typed(",", "?", Code::KeyM, shift),
            Some(crate::nav::Key::Char('?'))
        );
        // A key of its own.
        assert_eq!(
            typed("?", "?", Code::Slash, none),
            Some(crate::nav::Key::Char('?'))
        );
        // ⌘ keys are shortcuts, never navigation.
        assert_eq!(
            k(
                Key::Named(Named::ArrowDown),
                Code::ArrowDown,
                keyboard::Modifiers::COMMAND
            ),
            None
        );
        assert_eq!(typed("d", "D", Code::KeyD, shift), None);
    }

    #[test]
    fn bracket_shortcuts_switch_the_code_view() {
        let cmd = keyboard::Modifiers::COMMAND;
        assert_eq!(
            press(
                Key::Character("[".into()),
                Code::BracketLeft,
                cmd,
                event::Status::Captured
            ),
            Some(Shortcut::CodeView(diff_view::Role::Commit))
        );
        assert_eq!(
            press(
                Key::Character("]".into()),
                Code::BracketRight,
                cmd,
                event::Status::Ignored
            ),
            Some(Shortcut::CodeView(diff_view::Role::Local))
        );
    }
}
