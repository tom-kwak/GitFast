//! The warm Classic color palettes (docs/DEVELOPMENT.md §4-2).

use super::{DEFAULT_FONT_SIZE, rgb};
use crate::theme::{Ansi, Look, Tokens};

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
        change_count: rgb(0xdfbc78),
        ansi: Ansi {
            black: rgb(0x292824),
            red: rgb(0xe58a83),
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
        dim: rgb(0x656358),
        border: rgb(0xd5cec0),
        selection: rgb(0xeedccd),
        diff_selection: (rgb(0x9c5037), rgb(0xfaf9f5)),
        change_count: rgb(0xd9a441),
        ansi: Ansi {
            black: rgb(0x292722),
            red: rgb(0xa14043),
            green: rgb(0x51693d),
            yellow: rgb(0x805c21),
            blue: rgb(0x45698d),
            magenta: rgb(0x85576e),
            cyan: rgb(0x446d64),
            white: rgb(0xfaf9f5),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}
