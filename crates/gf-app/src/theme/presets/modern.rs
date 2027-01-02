//! Neutral gray and indigo palettes for the modern look.

use super::{DEFAULT_FONT_SIZE, rgb};
use crate::theme::{Ansi, Look, Tokens};

pub(super) fn modern_dark(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: true,
        bg: rgb(0x16171b),
        surface: rgb(0x1e2025),
        fg: rgb(0xe6e7ea),
        accent: rgb(0x8b95ff),
        dim: rgb(0x91969e),
        border: rgb(0x2b2e35),
        selection: rgb(0x272b38),
        diff_selection: (rgb(0x3d4a8f), rgb(0xffffff)),
        change_count: rgb(0xf2c94c),
        ansi: Ansi {
            black: rgb(0x1e2025),
            red: rgb(0xf2777a),
            green: rgb(0x6fcf97),
            yellow: rgb(0xf2c94c),
            blue: rgb(0x6ea8fe),
            magenta: rgb(0xc49bff),
            cyan: rgb(0x5ccfe0),
            white: rgb(0xe6e7ea),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}

pub(super) fn modern_light(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: false,
        bg: rgb(0xffffff),
        surface: rgb(0xf5f6f8),
        fg: rgb(0x1f2328),
        accent: rgb(0x5b5bd6),
        dim: rgb(0x606673),
        border: rgb(0xe2e4e8),
        selection: rgb(0xe1e4fb),
        diff_selection: (rgb(0x5b5bd6), rgb(0xffffff)),
        change_count: rgb(0xeab308),
        ansi: Ansi {
            black: rgb(0x1f2328),
            red: rgb(0xc7212c),
            green: rgb(0x187633),
            yellow: rgb(0x8f6000),
            blue: rgb(0x0965d1),
            magenta: rgb(0x7c4cd4),
            cyan: rgb(0x0d757e),
            white: rgb(0xffffff),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}
