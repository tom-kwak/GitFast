//! The keys of a menu item.

/// Modifiers and one key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Keys {
    pub command: bool,
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    /// Lowercase letter, digit, unshifted punctuation, or [`Keys::F12`].
    pub key: char,
}

/// Virtual key codes by place on an ANSI keyboard (`HIToolbox/Events.h`).
const CODES: &[(char, u16)] = &[
    ('a', 0),
    ('s', 1),
    ('d', 2),
    ('f', 3),
    ('h', 4),
    ('g', 5),
    ('z', 6),
    ('x', 7),
    ('c', 8),
    ('v', 9),
    ('b', 11),
    ('q', 12),
    ('w', 13),
    ('e', 14),
    ('r', 15),
    ('y', 16),
    ('t', 17),
    ('1', 18),
    ('2', 19),
    ('3', 20),
    ('4', 21),
    ('6', 22),
    ('5', 23),
    ('=', 24),
    ('9', 25),
    ('7', 26),
    ('-', 27),
    ('8', 28),
    ('0', 29),
    (']', 30),
    ('o', 31),
    ('u', 32),
    ('[', 33),
    ('i', 34),
    ('p', 35),
    ('l', 37),
    ('j', 38),
    ('\'', 39),
    ('k', 40),
    (';', 41),
    ('\\', 42),
    (',', 43),
    ('/', 44),
    ('n', 45),
    ('m', 46),
    ('.', 47),
    ('`', 50),
    (Keys::F12, 111),
];

impl Keys {
    /// AppKit's character for the F12 key (`NSF12FunctionKey`).
    pub const F12: char = '\u{F70F}';

    /// Reads mac glyphs, modifiers first: `⌘⇧K`, `⇧F12`.
    pub fn parse(label: &str) -> Option<Self> {
        let mut keys = Self::default();
        let mut rest = label;
        loop {
            let c = rest.chars().next()?;
            match c {
                '⌘' => keys.command = true,
                '⌃' => keys.control = true,
                '⌥' => keys.option = true,
                '⇧' => keys.shift = true,
                _ => break,
            }
            rest = &rest[c.len_utf8()..];
        }
        keys.key = if rest == "F12" {
            Self::F12
        } else {
            let mut chars = rest.chars();
            let key = chars.next()?.to_ascii_lowercase();
            if chars.next().is_some() {
                return None;
            }
            key
        };
        keys.code().map(|_| keys)
    }

    pub(crate) fn code(self) -> Option<u16> {
        CODES
            .iter()
            .find(|(key, _)| *key == self.key)
            .map(|(_, code)| *code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_mac_glyphs() {
        let keys = Keys::parse("⌘⇧K").expect("keys");
        assert!(keys.command && keys.shift && !keys.option && !keys.control);
        assert_eq!(keys.key, 'k');
        assert_eq!(keys.code(), Some(40));
        assert_eq!(Keys::parse("⇧F12").map(|k| k.key), Some(Keys::F12));
        assert_eq!(Keys::parse("⌘\\").and_then(Keys::code), Some(42));
        for none in ["—", "", "⌘", "⌘KK", "⌘←/→"] {
            assert_eq!(Keys::parse(none), None, "{none:?}");
        }
    }
}
