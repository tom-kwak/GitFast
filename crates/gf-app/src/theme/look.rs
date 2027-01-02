//! How widgets are shaped, apart from their colors.
//!
//! A theme is a color scheme plus a [`Look`]. The colors say what things
//! mean (green for added, cyan for branches); the look says how boxes,
//! buttons and badges are drawn. Style functions and widgets read the look
//! from [`super::Tokens::look`], so a new look is a new constant here, and a
//! new theme picks one in [`super::presets`].

use iced::Padding;

/// `title` as the look writes section titles: as given, or in sentence
/// case (`WORKING TREE` → `Working tree`).
pub fn title_case(look: &Look, title: &str) -> String {
    if !look.sentence_case {
        return title.to_owned();
    }
    let mut out = String::with_capacity(title.len());
    let mut first = true;
    for c in title.chars() {
        if first && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            first = false;
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// `label` as the look writes what a control does: as given, or with its
/// first letter in upper case (`⇣ pull` → `⇣ Pull`). The rest stays, as it
/// may name a branch or a file.
pub fn action_case(look: &Look, label: &str) -> String {
    let first = label.char_indices().find(|(_, c)| c.is_alphanumeric());
    match first {
        Some((at, c)) if look.neutral_controls && c.is_lowercase() => {
            let rest = &label[at + c.len_utf8()..];
            format!("{}{}{rest}", &label[..at], c.to_uppercase())
        }
        _ => label.to_owned(),
    }
}

/// The shape side of a theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Rows and controls are lower and closer together.
    pub compact: bool,
    /// Corner radius of floating boxes: dialogs, popups, tooltips, inputs.
    pub radius: f32,
    /// Corner radius of buttons, tabs, list rows and badges.
    pub control_radius: f32,
    /// Button labels read `[ label ]`.
    pub bracketed_labels: bool,
    /// Ref badges read `(main)`; without parentheses they are filled pills.
    pub paren_badges: bool,
    /// Section and panel titles are written `Working tree` instead of
    /// `WORKING TREE`, without the `─ ` rule before them.
    pub sentence_case: bool,
    /// List rows are this much taller than the terminal look's.
    pub row_scale: f32,
    /// Room inside a panel around its title and content.
    pub panel_padding: Padding,
    /// Radius of a docked card. `None` draws a square, outlined panel.
    pub panel_radius: Option<f32>,
    /// Opacity of the accent ring around the focused panel.
    pub focus_opacity: f32,
    /// Room around a text button's label.
    pub button_padding: Padding,
    /// Resting tint of a filled button. `None` uses the shared hover and
    /// pressed backgrounds without a resting fill.
    pub button_fill: Option<f32>,
    /// Active tabs use a soft tint with normal text instead of an inverted fill.
    pub soft_tabs: bool,
    /// Floating boxes cast a soft shadow.
    pub shadow: bool,
    /// Text outside code (labels, lists, titles, buttons, fields) uses
    /// [`super::font::UI`]; code, diffs, hashes and command output stay
    /// monospace.
    pub ui_font: bool,
    /// Glyphs that stand for icons (`⇣`, `▾`, `×`) are drawn as line icons
    /// ([`crate::widgets::icon`]).
    pub line_icons: bool,
    /// Controls, titles and frames are gray, on one continuous window
    /// surface: the accent marks only the main action and the focus.
    /// Otherwise every control carries the accent.
    pub neutral_controls: bool,
    /// Added above/below and beside the content of rows, fields, tabs, bars
    /// and tooltips, over what the terminal look gives them ([`super::Tokens::pad`]).
    pub extra_padding: [f32; 2],
    /// Added between lines and groups that belong to different things (a
    /// title and its content, two fields of a dialog), over what the
    /// terminal look gives them ([`super::Tokens::gap`]).
    pub extra_gap: f32,
    /// Room between the window's edge and its panels.
    pub window_padding: f32,
}

impl Look {
    /// Square corners, bracketed text buttons, everything monospace
    /// (docs/DEVELOPMENT.md §4-2).
    pub const TERMINAL: Self = Self {
        compact: false,
        radius: 0.0,
        control_radius: 0.0,
        bracketed_labels: true,
        paren_badges: true,
        sentence_case: false,
        row_scale: 1.0,
        panel_padding: Padding {
            top: 4.0,
            right: 6.0,
            bottom: 4.0,
            left: 6.0,
        },
        panel_radius: None,
        focus_opacity: 1.0,
        button_padding: Padding {
            top: 1.0,
            right: 2.0,
            bottom: 1.0,
            left: 2.0,
        },
        button_fill: None,
        soft_tabs: false,
        shadow: false,
        ui_font: false,
        line_icons: false,
        neutral_controls: false,
        extra_padding: [0.0, 0.0],
        extra_gap: 0.0,
        window_padding: 4.0,
    };

    /// Rounded corners, soft filled buttons, pill badges and
    /// line icons, in monospace text.
    pub const MODERN: Self = Self {
        compact: false,
        radius: 8.0,
        control_radius: 5.0,
        bracketed_labels: false,
        paren_badges: false,
        sentence_case: true,
        row_scale: 1.15,
        panel_padding: Padding {
            top: 8.0,
            right: 10.0,
            bottom: 8.0,
            left: 10.0,
        },
        panel_radius: Some(8.0),
        focus_opacity: 0.55,
        button_padding: Padding {
            top: 2.0,
            right: 10.0,
            bottom: 2.0,
            left: 10.0,
        },
        button_fill: Some(0.14),
        soft_tabs: true,
        shadow: true,
        ui_font: false,
        line_icons: true,
        neutral_controls: false,
        extra_padding: [0.0, 0.0],
        extra_gap: 0.0,
        window_padding: 4.0,
    };

    /// A desktop app rather than a terminal: proportional text, line
    /// icons, gray controls and roomy cards on one window surface.
    pub const STUDIO: Self = Self {
        compact: false,
        radius: 12.0,
        control_radius: 7.0,
        bracketed_labels: false,
        paren_badges: false,
        sentence_case: true,
        row_scale: 1.25,
        panel_padding: Padding {
            top: 10.0,
            right: 12.0,
            bottom: 10.0,
            left: 12.0,
        },
        panel_radius: Some(10.0),
        focus_opacity: 0.35,
        button_padding: Padding {
            top: 4.0,
            right: 11.0,
            bottom: 4.0,
            left: 11.0,
        },
        button_fill: Some(0.14),
        soft_tabs: true,
        shadow: true,
        ui_font: true,
        line_icons: true,
        neutral_controls: true,
        extra_padding: [2.0, 3.0],
        extra_gap: 4.0,
        window_padding: 8.0,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_titles_are_in_sentence_case_and_terminal_ones_stay() {
        let modern = Look::MODERN;
        assert_eq!(
            title_case(&modern, "WORKING TREE · 3 changed"),
            "Working tree · 3 changed"
        );
        assert_eq!(title_case(&modern, "● HISTORY (3)"), "● History (3)");
        assert_eq!(title_case(&Look::TERMINAL, "HISTORY (3)"), "HISTORY (3)");
    }

    #[test]
    fn studio_starts_control_labels_with_a_capital_and_keeps_the_rest() {
        let studio = Look::STUDIO;
        assert_eq!(action_case(&studio, "⇣ pull (3)"), "⇣ Pull (3)");
        assert_eq!(action_case(&studio, "merge feat/X"), "Merge feat/X");
        assert_eq!(action_case(&studio, "3 changes"), "3 changes");
        assert_eq!(action_case(&studio, "×"), "×");
        assert_eq!(action_case(&Look::MODERN, "⇣ pull"), "⇣ pull");
    }
}
