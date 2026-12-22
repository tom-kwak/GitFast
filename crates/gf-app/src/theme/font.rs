//! The font of text outside code, shipped with the app.
//!
//! Inter, not the system's font: San Francisco is a variable font whose
//! letters and spacing depend on an optical size, which iced's text engine
//! leaves at the default for titles (28 pt), so 13 px text came out cramped.
//! Inter's static files are drawn for small text, and look the same on
//! every system.

use iced::Font;

/// Inter; a character it lacks comes from the system's fonts.
pub const UI: Font = Font::with_name("Inter");

/// The files behind [`UI`], loaded at start: regular and semibold.
pub const FILES: [&[u8]; 2] = [
    include_bytes!("../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"),
];

/// How far each printable ASCII letter of Inter Regular advances, in
/// thousandths of the font size.
const ADVANCES: [u16; 95] = [
    281, 288, 466, 633, 642, 982, 644, 300, 365, 365, 501, 662, 288, 460, 288, 360, 631, 407, 610,
    618, 646, 593, 620, 566, 619, 620, 288, 302, 662, 662, 662, 511, 966, 690, 654, 730, 722, 601,
    590, 746, 743, 269, 571, 672, 565, 903, 753, 765, 639, 765, 644, 642, 646, 744, 690, 985, 682,
    679, 629, 365, 360, 365, 471, 456, 323, 562, 612, 571, 612, 583, 370, 613, 591, 242, 242, 549,
    242, 876, 591, 600, 612, 612, 376, 528, 327, 591, 562, 818, 546, 562, 552, 426, 333, 426, 662,
];

/// Width of `c` in [`UI`], as a share of the font size. A letter outside
/// ASCII counts as wide as it may be, so text is never thought to fit when
/// it does not.
pub fn advance(c: char) -> f32 {
    let i = u32::from(c).wrapping_sub(u32::from(' ')) as usize;
    match ADVANCES.get(i) {
        Some(&thousandths) => f32::from(thousandths) / 1000.0,
        None if crate::widgets::virtual_list::char_columns(c) == 2 => 1.2,
        None => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_test::renderer::graphics::text::cosmic_text::fontdb::{Database, Family};

    /// A renamed family or a missing weight would quietly fall back to a
    /// font of the system.
    #[test]
    fn the_files_hold_the_family_in_both_weights() {
        let mut fonts = Database::new();
        for file in FILES {
            fonts.load_font_data(file.to_vec());
        }
        let iced::font::Family::Name(family) = UI.family else {
            panic!("a named family");
        };
        let mut weights: Vec<u16> = fonts
            .faces()
            .filter(|face| fonts.family_name(&Family::Name(family)) == face.families[0].0)
            .map(|face| face.weight.0)
            .collect();
        weights.sort_unstable();
        assert_eq!(weights, [400, 600]);
    }

    /// [`ADVANCES`] against the font as the app's text engine lays it out.
    #[test]
    fn the_widths_match_the_font_file() {
        use iced_test::core::text::{Paragraph as _, Text, Wrapping};
        use iced_test::renderer::graphics::text::{Paragraph, font_system};

        font_system()
            .write()
            .expect("the font system")
            .load_font(FILES[0].into());
        // Not the symbols: Inter swaps some for others beside a letter.
        for c in (' '..='~').filter(|c| c.is_ascii_alphanumeric() || *c == ' ') {
            // Between letters, as a space alone may be trimmed.
            let content = format!("H{c}H");
            let laid = Paragraph::with_text(Text {
                content: &content,
                bounds: iced::Size::INFINITE,
                size: 1000.0.into(),
                line_height: iced_test::core::text::LineHeight::default(),
                font: UI,
                align_x: iced_test::core::text::Alignment::Default,
                align_y: iced::alignment::Vertical::Top,
                shaping: iced_test::core::text::Shaping::Advanced,
                wrapping: Wrapping::None,
            });
            let width = laid.min_bounds().width / 1000.0 - 2.0 * advance('H');
            // Kerning moves some letters a little.
            assert!((width - advance(c)).abs() < 0.08, "{c:?}: {width}");
        }
    }
}
