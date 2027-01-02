//! How widgets are shaped, apart from their colors.
//!
//! Style functions and widgets take their measures from [`super::Tokens::look`].
//! Corners and density change them ([`super::Tokens::with_corners`],
//! [`super::Tokens::with_density`]).

use iced::Padding;

/// `title` in sentence case (`WORKING TREE` → `Working tree`).
pub fn title_case(title: &str) -> String {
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

/// What a control does, with its first letter in upper case (`⇣ pull` →
/// `⇣ Pull`). The rest stays, as it may name a branch or a file.
pub fn action_case(label: &str) -> String {
    let first = label.char_indices().find(|(_, c)| c.is_alphanumeric());
    match first {
        Some((at, c)) if c.is_lowercase() => {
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
    /// List rows are this much taller than their text.
    pub row_scale: f32,
    /// Room inside a panel around its title and content.
    pub panel_padding: Padding,
    /// Radius of a docked card.
    pub panel_radius: f32,
    /// Opacity of the accent ring around the focused panel.
    pub focus_opacity: f32,
    /// Room around a text button's label.
    pub button_padding: Padding,
    /// Added above/below and beside the content of rows, fields, tabs, bars
    /// and tooltips, over their bare size ([`super::Tokens::pad`]).
    pub extra_padding: [f32; 2],
    /// Added between lines and groups that belong to different things (a
    /// title and its content, two fields of a dialog), over their bare
    /// spacing ([`super::Tokens::gap`]).
    pub extra_gap: f32,
    /// Room between the window's edge and its panels.
    pub window_padding: f32,
}

impl Look {
    /// A desktop app rather than a terminal: proportional text, line
    /// icons, gray controls and roomy cards on one window surface.
    pub const STUDIO: Self = Self {
        compact: false,
        radius: 12.0,
        control_radius: 7.0,
        row_scale: 1.25,
        panel_padding: Padding {
            top: 10.0,
            right: 12.0,
            bottom: 10.0,
            left: 12.0,
        },
        panel_radius: 10.0,
        focus_opacity: 0.35,
        button_padding: Padding {
            top: 4.0,
            right: 11.0,
            bottom: 4.0,
            left: 11.0,
        },
        extra_padding: [2.0, 3.0],
        extra_gap: 4.0,
        window_padding: 8.0,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_in_sentence_case() {
        assert_eq!(
            title_case("WORKING TREE · 3 changed"),
            "Working tree · 3 changed"
        );
        assert_eq!(title_case("● HISTORY (3)"), "● History (3)");
    }

    #[test]
    fn control_labels_start_with_a_capital_and_keep_the_rest() {
        assert_eq!(action_case("⇣ pull (3)"), "⇣ Pull (3)");
        assert_eq!(action_case("merge feat/X"), "Merge feat/X");
        assert_eq!(action_case("3 changes"), "3 changes");
        assert_eq!(action_case("×"), "×");
    }
}
