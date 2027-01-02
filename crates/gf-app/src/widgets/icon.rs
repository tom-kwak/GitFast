//! Line icons for looks that draw them ([`crate::theme::Look::line_icons`]).
//!
//! Views keep writing an icon as the glyph the terminal look shows
//! (`⇣ pull`, `▾ details`, `×`); [`super::label`] and [`super::glyph`] swap
//! it for the icon here. So a label is written once for every look, and a
//! glyph without an icon is simply drawn as text.
//!
//! The icons are drawn for gf on a 16×16 grid with one stroke width.

use std::sync::LazyLock;

use iced::widget::svg::{self, Svg};
use iced::{Color, Length};

/// An icon: a glyph, the word its label starts with (lower case; empty for
/// any), and the shapes. The first match wins, so a glyph that means
/// several things (`≡`) lists its words first.
type Icon = (char, &'static str, &'static str);

const REFRESH: &str = r#"<path d="M13.2 6.2A5.5 5.5 0 0 0 3.4 5L2.5 6.2M2.5 2.8v3.4h3.4M2.8 9.8A5.5 5.5 0 0 0 12.6 11l.9-1.2M13.5 13.2V9.8h-3.4"/>"#;
const CLOSE: &str = r#"<path d="M4 4l8 8M12 4l-8 8"/>"#;
const BRANCH: &str = r#"<circle cx="4.5" cy="3.6" r="1.7"/><circle cx="4.5" cy="12.4" r="1.7"/><circle cx="11.5" cy="5.2" r="1.7"/><path d="M4.5 5.3v5.4M11.5 6.9c0 2.4-2 2.9-4 3.1-1.6.2-3 .5-3 .7"/>"#;
const ARCHIVE: &str = r#"<rect x="2" y="2.8" width="12" height="3.2" rx="1"/><path d="M3 6v6.2a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V6M6.4 8.8h3.2"/>"#;
const TAG: &str = r#"<path d="M2.5 3.5v4.1a1 1 0 0 0 .3.7l5.2 5.2a1 1 0 0 0 1.4 0l4.1-4.1a1 1 0 0 0 0-1.4L8.3 2.8a1 1 0 0 0-.7-.3H3.5a1 1 0 0 0-1 1z"/><circle cx="5.6" cy="5.6" r=".6"/>"#;
const DOWN: &str = r#"<path d="M4.5 6.3L8 9.8l3.5-3.5"/>"#;
const UP: &str = r#"<path d="M4.5 9.7L8 6.2l3.5 3.5"/>"#;
const RIGHT: &str = r#"<path d="M6.3 4.5L9.8 8l-3.5 3.5"/>"#;
const LEFT: &str = r#"<path d="M9.7 4.5L6.2 8l3.5 3.5"/>"#;

const ICONS: &[Icon] = &[
    ('⟳', "", REFRESH),
    ('↻', "", REFRESH),
    (
        '⌕',
        "",
        r#"<circle cx="7" cy="7" r="4.4"/><path d="M10.3 10.3l3.2 3.2"/>"#,
    ),
    // Replace this match, and replace every match.
    (
        '⇄',
        "",
        r#"<path d="M3 5h9.6M10.2 2.6L12.6 5l-2.4 2.4M13 11H3.4M5.8 8.6L3.4 11l2.4 2.4"/>"#,
    ),
    (
        '⇉',
        "",
        r#"<path d="M2.5 5h10M10 2.5L12.5 5 10 7.5M2.5 11h10M10 8.5l2.5 2.5-2.5 2.5"/>"#,
    ),
    (
        '⇣',
        "",
        r#"<path d="M8 2.5v7.6M4.8 7L8 10.2 11.2 7M3 13.3h10"/>"#,
    ),
    (
        '⇡',
        "",
        r#"<path d="M8 10.2V2.6M4.8 5.8L8 2.6l3.2 3.2M3 13.3h10"/>"#,
    ),
    ('⎇', "", BRANCH),
    ('≡', "refs", BRANCH),
    ('≡', "stash", ARCHIVE),
    ('≡', "log", r#"<path d="M3 4l3 3-3 3M8 12h5"/>"#),
    (
        '≡',
        "",
        r#"<path d="M2.8 4.2h10.4M2.8 8h10.4M2.8 11.8h10.4"/>"#,
    ),
    (
        '⌂',
        "",
        r#"<path d="M8 2.2l6 3-6 3-6-3zM2 8.2l6 3 6-3M2 11l6 3 6-3"/>"#,
    ),
    (
        '◆',
        "history",
        r#"<circle cx="8" cy="8" r="5.6"/><path d="M8 4.8V8l2.2 1.4"/>"#,
    ),
    ('◆', "", TAG),
    (
        '●',
        "working",
        r#"<path d="M10.6 2.9l2.5 2.5-7.4 7.4-3.1.6.6-3.1zM9.2 4.3l2.5 2.5"/>"#,
    ),
    // A pencil over a page: the file is opened to edit it.
    (
        '✎',
        "",
        r#"<path d="M7.4 3.2H4a1.2 1.2 0 0 0-1.2 1.2V12A1.2 1.2 0 0 0 4 13.2h7.6a1.2 1.2 0 0 0 1.2-1.2V8.6M11.9 2.3l1.8 1.8-5.6 5.6-2.4.6.6-2.4z"/>"#,
    ),
    (
        '▣',
        "",
        r#"<rect x="2" y="2.8" width="12" height="10.4" rx="1.8"/><path d="M4.8 6l2 2-2 2M8.6 10h2.6"/>"#,
    ),
    (
        '✦',
        "",
        r#"<path d="M8 2.2l1.4 3.6a1.4 1.4 0 0 0 .8.8L13.8 8l-3.6 1.4a1.4 1.4 0 0 0-.8.8L8 13.8l-1.4-3.6a1.4 1.4 0 0 0-.8-.8L2.2 8l3.6-1.4a1.4 1.4 0 0 0 .8-.8z"/>"#,
    ),
    // A page and a folder with a plus: a new file, a new folder.
    (
        '⊕',
        "",
        r#"<path d="M9 2.5H4a1 1 0 0 0-1 1v9a1 1 0 0 0 1 1h3.2M9 2.5l3.5 3.5M9 2.5V6h3.5V8M11.5 9.5v5M9 12h5"/>"#,
    ),
    (
        '⊞',
        "",
        r#"<path d="M7.2 12.8H3a1 1 0 0 1-1-1V4.2a1 1 0 0 1 1-1h3l1.5 1.6H13a1 1 0 0 1 1 1V8M11.5 9.5v5M9 12h5"/>"#,
    ),
    ('×', "", CLOSE),
    ('✕', "", CLOSE),
    ('+', "", r#"<path d="M8 3.2v9.6M3.2 8h9.6"/>"#),
    ('−', "", r#"<path d="M3.2 8h9.6"/>"#),
    ('▾', "", DOWN),
    ('▴', "", UP),
    ('▸', "", RIGHT),
    ('›', "", RIGHT),
    ('❯', "", RIGHT),
    ('◂', "", LEFT),
    ('‹', "", LEFT),
    (
        '⛶',
        "",
        r#"<path d="M6 2.8H2.8V6M10 2.8h3.2V6M6 13.2H2.8V10M10 13.2h3.2V10"/>"#,
    ),
    (
        '❐',
        "",
        r#"<path d="M2.8 6H6V2.8M13.2 6H10V2.8M2.8 10H6v3.2M13.2 10H10v3.2"/>"#,
    ),
    (
        '⋯',
        "",
        r#"<path d="M3.4 8h.01M8 8h.01M12.6 8h.01" stroke-width="2"/>"#,
    ),
    (
        '↗',
        "",
        r#"<path d="M9.4 2.8h3.8v3.8M13.2 2.8L7.4 8.6M6.8 3.6H4a1.2 1.2 0 0 0-1.2 1.2V12A1.2 1.2 0 0 0 4 13.2h7.2a1.2 1.2 0 0 0 1.2-1.2V9.2"/>"#,
    ),
    // Two sheets, one over the other: copies.
    (
        '⧉',
        "",
        r#"<rect x="5.8" y="5.8" width="7.6" height="7.6" rx="1.4"/><path d="M10.2 5.8V4a1.4 1.4 0 0 0-1.4-1.4H4A1.4 1.4 0 0 0 2.6 4v4.8A1.4 1.4 0 0 0 4 10.2h1.8"/>"#,
    ),
    ('␣', "", r#"<path d="M3 6.8v3.4h10V6.8"/>"#),
    // A floppy disk: save.
    (
        '↧',
        "",
        r#"<path d="M3.8 2.6h7.4l2.2 2.2v7.4a1.2 1.2 0 0 1-1.2 1.2H3.8a1.2 1.2 0 0 1-1.2-1.2V3.8a1.2 1.2 0 0 1 1.2-1.2zM5.2 2.8v3.2h5V2.8M5 13.2V9.2h6v4"/>"#,
    ),
    // Lines taken from a side of a conflict; alone, a panel folds away.
    (
        '«',
        "take",
        r#"<path d="M7.6 4.2L3.8 8l3.8 3.8M12.2 4.2L8.4 8l3.8 3.8"/>"#,
    ),
    (
        '»',
        "take",
        r#"<path d="M3.8 4.2L7.6 8l-3.8 3.8M8.4 4.2L12.2 8l-3.8 3.8"/>"#,
    ),
    (
        '↓',
        "take",
        r#"<path d="M8 3v9.6M4.2 8.8L8 12.6l3.8-3.8"/>"#,
    ),
    (
        '«',
        "",
        r#"<rect x="2" y="2.8" width="12" height="10.4" rx="1.8"/><path d="M6.2 2.8v10.4M11.2 6.2L9.4 8l1.8 1.8"/>"#,
    ),
    (
        '»',
        "",
        r#"<rect x="2" y="2.8" width="12" height="10.4" rx="1.8"/><path d="M6.2 2.8v10.4M9.4 6.2L11.2 8 9.4 9.8"/>"#,
    ),
    (
        '↺',
        "",
        r#"<path d="M2.8 2.8v3.4h3.4M3 6.1A5.5 5.5 0 1 1 2.5 8.6"/>"#,
    ),
    (
        '↶',
        "",
        r#"<path d="M5.6 3L2.6 6l3 3M2.8 6h6.4a3.6 3.6 0 0 1 0 7.2H6.4"/>"#,
    ),
    (
        '↷',
        "",
        r#"<path d="M10.4 3l3 3-3 3M13.2 6H6.8a3.6 3.6 0 0 0 0 7.2h2.8"/>"#,
    ),
    (
        '◉',
        "",
        r#"<circle cx="8" cy="8" r="5.6"/><circle cx="8" cy="8" r="1.6" fill="black"/>"#,
    ),
    ('○', "", r#"<circle cx="8" cy="8" r="5.6"/>"#),
    (
        '⊘',
        "",
        r#"<circle cx="8" cy="8" r="5.6"/><path d="M4.1 11.9l7.8-7.8"/>"#,
    ),
    ('✗', "", CLOSE),
    ('✓', "", r#"<path d="M3.2 8.4l3.2 3.2 6.4-7"/>"#),
    (
        '■',
        "",
        r#"<rect x="2.6" y="2.6" width="10.8" height="10.8" rx="2.4"/><path d="M5.2 8.2l2 2 3.6-4.2"/>"#,
    ),
    (
        '□',
        "",
        r#"<rect x="2.6" y="2.6" width="10.8" height="10.8" rx="2.4"/>"#,
    ),
    (
        '◫',
        "",
        r#"<rect x="2" y="2.8" width="12" height="10.4" rx="1.8"/><path d="M8 2.8v10.4"/>"#,
    ),
    (
        '⚠',
        "",
        r#"<path d="M7.1 3l-5 8.8a1 1 0 0 0 .9 1.5h10a1 1 0 0 0 .9-1.5L8.9 3a1 1 0 0 0-1.8 0zM8 6.4v3M8 11.3v.1"/>"#,
    ),
];

/// Made once: a handle's id is a hash of its bytes.
static HANDLES: LazyLock<Vec<svg::Handle>> = LazyLock::new(|| {
    ICONS
        .iter()
        .map(|(_, _, shapes)| svg::Handle::from_memory(document(shapes).into_bytes()))
        .collect()
});

fn document(shapes: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round">{shapes}</svg>"#
    )
}

/// Steps in a turn of the arc of [`super::spinner`].
pub const ARC_STEPS: usize = 30;

/// That arc, turned a step further in each. Turned in
/// the document, not with `Svg::rotation`: iced's software renderer (what
/// draws without a GPU) shrinks or loses an icon that rotates.
static ARCS: LazyLock<Vec<svg::Handle>> = LazyLock::new(|| {
    (0..ARC_STEPS)
        .map(|step| svg::Handle::from_memory(document(&arc(step * 360 / ARC_STEPS)).into_bytes()))
        .collect()
});

fn arc(degrees: usize) -> String {
    format!(
        r#"<circle cx="8" cy="8" r="5.6" stroke-opacity=".22"/><path d="M8 2.4A5.6 5.6 0 0 1 12.85 10.8" stroke-width="1.7" transform="rotate({degrees} 8 8)"/>"#
    )
}

/// Every step of the turning arc, in order.
pub(super) fn arcs<'a>(size: f32, color: Color) -> impl Iterator<Item = Svg<'a>> {
    ARCS.iter()
        .map(move |handle| draw(handle.clone(), size, color))
}

/// Which icon stands for `glyph` before `label`.
fn find(glyph: char, label: &str) -> Option<usize> {
    ICONS.iter().position(|(g, word, _)| {
        *g == glyph
            && label
                .get(..word.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(word))
    })
}

/// The icon for `glyph` written before `label`, `size` pixels square.
pub(super) fn icon<'a>(glyph: char, label: &str, size: f32, color: Color) -> Option<Svg<'a>> {
    let handle = HANDLES[find(glyph, label)?].clone();
    Some(draw(handle, size, color))
}

/// The renderers ignore the alpha of an SVG's color, so it is passed as the
/// icon's opacity: a faint color draws a faint icon, as it does text.
fn draw<'a>(handle: svg::Handle, size: f32, color: Color) -> Svg<'a> {
    Svg::new(handle)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .opacity(color.a)
        .style(move |_, _| svg::Style {
            color: Some(Color { a: 1.0, ..color }),
        })
}

/// `text` without the icon glyphs around it: the one before it (`⇣ pull`)
/// and the arrow after it (`actions ▾`). A glyph on its own is the leading
/// one, over an empty label.
pub(super) fn split(text: &str) -> (Option<char>, &str, Option<char>) {
    let mut rest = text;
    let mut lead = None;
    let mut chars = text.chars();
    if let Some(first) = chars.next() {
        let after = chars.as_str();
        if after.is_empty() || after.starts_with(' ') {
            let label = after.trim_start();
            if find(first, label).is_some() {
                lead = Some(first);
                rest = label;
            }
        }
    }
    let trail = ['▾', '▸', '▴']
        .into_iter()
        .find(|&arrow| rest.strip_suffix(arrow).is_some_and(|r| r.ends_with(' ')));
    if let Some(arrow) = trail {
        rest = rest.trim_end_matches(arrow).trim_end();
    }
    (lead, rest, trail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_split_from_its_icons() {
        assert_eq!(split("⇣ pull (3)"), (Some('⇣'), "pull (3)", None));
        assert_eq!(split("actions ▾"), (None, "actions", Some('▾')));
        assert_eq!(split("✦ agent ▾"), (Some('✦'), "agent", Some('▾')));
        assert_eq!(split("×"), (Some('×'), "", None));
        assert_eq!(split("Commit 1 file"), (None, "Commit 1 file", None));
        assert_eq!(split("+3"), (None, "+3", None), "a count, not an icon");
        assert_eq!(split(""), (None, "", None));
    }

    #[test]
    fn one_glyph_takes_its_icon_from_the_word_after_it() {
        assert_ne!(find('≡', "REFS"), find('≡', "stash"));
        assert_ne!(find('≡', "log"), find('≡', ""));
        assert_ne!(find('◆', "History"), find('◆', "v1.0"));
        assert_ne!(find('»', "take"), find('»', ""));
        assert_eq!(find('●', "main"), None, "a dot stays a dot");
        assert_eq!(find('≡', "저장"), find('≡', ""), "cut inside a letter");
    }

    #[test]
    fn every_icon_is_a_drawable_document() {
        use iced::advanced::svg::Handle;
        for (glyph, _, shapes) in ICONS {
            let document = document(shapes);
            assert_eq!(
                document.matches('<').count(),
                document.matches('>').count(),
                "{glyph}"
            );
            let _ = Handle::from_memory(document.into_bytes());
        }
    }
}
