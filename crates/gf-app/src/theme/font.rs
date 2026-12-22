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

/// Latin beyond ASCII, from U+00A0.
/// `ï`, `ĩ`, `ī` and `ĭ` (and the Cyrillic `ї`) are as wide as Inter makes
/// them beside tall letters.
#[rustfmt::skip]
const LATIN: [u16; 224] = [
    281, 288, 571, 611, 725, 550, 270, 568, 591, 914, 454, 583, 662, 1000, 666, 478,
    456, 662, 442, 446, 323, 586, 603, 288, 268, 304, 482, 583, 802, 847, 882, 511,
    690, 690, 690, 690, 690, 690, 994, 730, 601, 601, 601, 601, 269, 269, 269, 269,
    735, 753, 765, 765, 765, 765, 765, 662, 765, 744, 744, 744, 744, 679, 636, 616,
    562, 562, 562, 562, 562, 562, 917, 571, 583, 583, 583, 583, 242, 242, 242, 360,
    583, 591, 600, 600, 600, 600, 600, 662, 600, 591, 591, 591, 591, 562, 612, 562,
    690, 562, 690, 562, 690, 562, 730, 571, 730, 571, 730, 571, 730, 571, 722, 710,
    735, 612, 601, 583, 601, 583, 601, 583, 601, 583, 601, 583, 746, 613, 746, 613,
    746, 613, 746, 613, 743, 591, 776, 591, 269, 360, 269, 360, 269, 360, 269, 242,
    269, 242, 839, 484, 571, 242, 672, 549, 525, 565, 242, 565, 242, 565, 340, 562,
    359, 595, 242, 753, 591, 753, 591, 753, 591, 1000, 753, 591, 765, 600, 765, 600,
    765, 600, 1005, 1000, 644, 376, 644, 376, 644, 376, 642, 528, 642, 528, 642, 528,
    642, 528, 646, 327, 646, 376, 646, 327, 744, 591, 744, 591, 744, 591, 744, 591,
    744, 591, 744, 591, 985, 818, 679, 562, 679, 629, 552, 629, 552, 629, 552, 314,
];

/// Greek, from U+0370.
#[rustfmt::skip]
const GREEK: [u16; 144] = [
    1000, 1000, 1000, 1000, 267, 269, 753, 1000, 1000, 1000, 268, 571, 571, 571, 302, 571,
    1000, 1000, 1000, 1000, 270, 673, 690, 288, 738, 880, 406, 1000, 862, 1000, 878, 871,
    275, 690, 654, 579, 681, 601, 629, 743, 765, 269, 672, 690, 903, 753, 656, 765,
    743, 639, 1000, 689, 646, 679, 880, 682, 880, 770, 269, 679, 664, 537, 591, 275,
    591, 664, 596, 562, 584, 537, 509, 591, 621, 275, 525, 642, 586, 587, 559, 600,
    605, 612, 569, 624, 466, 591, 721, 569, 778, 805, 275, 591, 600, 591, 805, 672,
    634, 635, 671, 845, 671, 685, 820, 525, 1000, 1000, 1000, 1000, 593, 534, 1000, 1000,
    1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000, 1000,
    725, 634, 571, 242, 765, 450, 450, 1000, 1000, 730, 903, 1000, 612, 730, 730, 730,
];

/// Cyrillic, from U+0400.
#[rustfmt::skip]
const CYRILLIC: [u16; 256] = [
    601, 601, 841, 579, 730, 642, 269, 269, 571, 1113, 1125, 884, 672, 753, 628, 722,
    690, 646, 654, 579, 819, 601, 960, 618, 753, 753, 672, 748, 903, 743, 765, 743,
    639, 730, 646, 628, 828, 682, 721, 700, 958, 972, 816, 883, 649, 730, 1015, 644,
    562, 594, 565, 436, 613, 583, 810, 494, 591, 591, 542, 575, 770, 588, 600, 588,
    612, 571, 466, 562, 687, 546, 597, 578, 822, 837, 644, 736, 559, 571, 843, 554,
    583, 583, 591, 436, 571, 528, 242, 360, 242, 924, 896, 591, 542, 591, 562, 588,
    896, 807, 688, 615, 956, 782, 690, 571, 937, 776, 853, 694, 1145, 958, 544, 522,
    880, 778, 765, 600, 704, 593, 704, 593, 1327, 1142, 1000, 1000, 1000, 1000, 1000, 1000,
    710, 565, 632, 0, 0, 0, 0, 0, 0, 0, 753, 591, 688, 615, 635, 609,
    579, 436, 579, 436, 652, 542, 979, 830, 618, 494, 706, 562, 667, 585, 1000, 1000,
    839, 627, 758, 603, 985, 677, 1108, 922, 985, 778, 730, 571, 646, 466, 679, 562,
    679, 562, 702, 565, 916, 659, 715, 592, 700, 578, 700, 591, 839, 714, 839, 714,
    269, 960, 810, 683, 587, 748, 575, 743, 588, 743, 588, 715, 592, 903, 770, 242,
    690, 562, 690, 562, 994, 917, 601, 583, 746, 583, 746, 583, 960, 810, 618, 494,
    620, 620, 753, 591, 753, 591, 765, 600, 765, 600, 765, 600, 730, 571, 628, 562,
    628, 562, 628, 562, 700, 578, 579, 436, 883, 736, 592, 436, 702, 521, 682, 546,
];

/// Dashes, quotes and dots, from U+2010.
#[rustfmt::skip]
const DASHES: [u16; 23] = [
    358, 358, 648, 500, 1000, 1000, 479, 453, 261, 261, 241, 261, 440, 440, 421, 440,
    491, 491, 562, 562, 288, 576, 864,
];

/// The letters whose widths are known, by the first one's code. One that
/// Inter lacks stands as 1000.
const WIDTHS: [(u32, &[u16]); 5] = [
    (0x20, &ADVANCES),
    (0xA0, &LATIN),
    (0x370, &GREEK),
    (0x400, &CYRILLIC),
    (0x2010, &DASHES),
];

/// Width of `c` in [`UI`], as a share of the font size. A letter outside
/// [`WIDTHS`] counts as wide as it may be, so text is never thought to fit
/// when it does not.
pub fn advance(c: char) -> f32 {
    let code = u32::from(c);
    let known = WIDTHS
        .iter()
        .find_map(|(first, widths)| widths.get(code.checked_sub(*first)? as usize));
    match known {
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

    /// [`WIDTHS`] against the font as the app's text engine lays it out.
    #[test]
    fn the_widths_match_the_font_file() {
        use iced_test::core::text::{Paragraph as _, Text, Wrapping};
        use iced_test::renderer::graphics::text::{Paragraph, font_system};

        font_system()
            .write()
            .expect("the font system")
            .load_font(FILES[0].into());
        // Not the symbols: Inter swaps some for others beside a letter.
        let known = WIDTHS.iter().flat_map(|(first, widths)| {
            let codes = (*first..).zip(*widths);
            // What Inter lacks comes from a font of the system.
            codes.filter_map(|(code, width)| char::from_u32(code).filter(|_| *width != 1000))
        });
        let mut off = Vec::new();
        for c in known.filter(|c| c.is_alphanumeric() || *c == ' ') {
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
            if (width - advance(c)).abs() >= 0.08 {
                off.push((c, width, advance(c)));
            }
        }
        assert!(off.is_empty(), "letter, laid out, known: {off:?}");
    }
}
