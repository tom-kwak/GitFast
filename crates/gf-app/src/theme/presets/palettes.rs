//! The warm default and Dracula color palettes (PLAN.md §4-1).

use super::{DEFAULT_FONT_SIZE, rgb};
use crate::theme::{Ansi, Look, Tokens};

pub(super) fn dracula(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: true,
        bg: rgb(0x282a36),
        surface: rgb(0x21222c),
        fg: rgb(0xf8f8f2),
        accent: rgb(0x8be9fd),
        dim: rgb(0x8492bd),
        border: rgb(0x44475a),
        selection: rgb(0x44475a),
        diff_selection: (rgb(0x6952a3), rgb(0xf8f8f2)),
        ansi: Ansi {
            black: rgb(0x21222c),
            red: rgb(0xff5555),
            green: rgb(0x50fa7b),
            yellow: rgb(0xf1fa8c),
            blue: rgb(0xbd93f9),
            magenta: rgb(0xff79c6),
            cyan: rgb(0x8be9fd),
            white: rgb(0xf8f8f2),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}

pub(super) fn warm_dark(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: true,
        bg: rgb(0x201f1c),
        surface: rgb(0x2a2925),
        fg: rgb(0xfaf9f5),
        accent: rgb(0xd97757),
        dim: rgb(0xb0aea5),
        border: rgb(0x504b42),
        selection: rgb(0x49352c),
        diff_selection: (rgb(0xd97757), rgb(0x141413)),
        ansi: Ansi {
            black: rgb(0x292824),
            red: rgb(0xe48880),
            green: rgb(0xa7b887),
            yellow: rgb(0xdfbc78),
            blue: rgb(0x83abd1),
            magenta: rgb(0xc79cb6),
            cyan: rgb(0x8bb7ac),
            white: rgb(0xe8e6dc),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}

pub(super) fn warm_light(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: false,
        bg: rgb(0xfaf9f5),
        surface: rgb(0xf0eee6),
        fg: rgb(0x292722),
        accent: rgb(0x98472e),
        dim: rgb(0x6d6a5f),
        border: rgb(0xd5cec0),
        selection: rgb(0xeedccd),
        diff_selection: (rgb(0x9c5037), rgb(0xfaf9f5)),
        ansi: Ansi {
            black: rgb(0x292722),
            red: rgb(0xa14043),
            green: rgb(0x536b3e),
            yellow: rgb(0x805c21),
            blue: rgb(0x476c91),
            magenta: rgb(0x85576e),
            cyan: rgb(0x446d64),
            white: rgb(0xfaf9f5),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}
