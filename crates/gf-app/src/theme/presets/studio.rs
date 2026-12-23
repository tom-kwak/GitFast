//! Warm graphite and paper palettes for the studio look: nearly gray, with
//! one clay accent and softened status colors.

use super::{DEFAULT_FONT_SIZE, rgb};
use crate::theme::{Ansi, Look, Tokens};

pub(super) fn studio_dark(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: true,
        bg: rgb(0x262625),
        surface: rgb(0x1c1c1b),
        fg: rgb(0xedece8),
        accent: rgb(0xe08562),
        dim: rgb(0xa3a19a),
        border: rgb(0x383836),
        selection: rgb(0x363634),
        diff_selection: (rgb(0x7a4630), rgb(0xffffff)),
        change_count: rgb(0xdcb667),
        ansi: Ansi {
            black: rgb(0x1c1c1b),
            red: rgb(0xe9837a),
            green: rgb(0x86c08f),
            yellow: rgb(0xdcb667),
            blue: rgb(0x8ab0e0),
            magenta: rgb(0xbfa3dc),
            cyan: rgb(0x84bfba),
            white: rgb(0xedece8),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}

pub(super) fn studio_light(name: &'static str, look: Look) -> Tokens {
    Tokens {
        name,
        dark: false,
        bg: rgb(0xffffff),
        surface: rgb(0xf6f5f1),
        fg: rgb(0x262521),
        accent: rgb(0xb4512d),
        dim: rgb(0x6b6962),
        border: rgb(0xe5e3dc),
        selection: rgb(0xeceae3),
        diff_selection: (rgb(0xb4512d), rgb(0xffffff)),
        change_count: rgb(0xe9b949),
        ansi: Ansi {
            black: rgb(0x262521),
            red: rgb(0xb93a32),
            green: rgb(0x2f7a43),
            yellow: rgb(0x86600f),
            blue: rgb(0x2f68ab),
            magenta: rgb(0x7a54a8),
            cyan: rgb(0x24716f),
            white: rgb(0xffffff),
        },
        font_size: DEFAULT_FONT_SIZE,
        look,
    }
}
