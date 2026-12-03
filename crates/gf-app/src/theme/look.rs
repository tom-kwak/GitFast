//! How widgets are shaped, apart from their colors.
//!
//! A theme is a color scheme plus a [`Look`]. The colors say what things
//! mean (green for added, cyan for branches); the look says how boxes,
//! buttons and badges are drawn. Style functions and widgets read the look
//! from [`super::Tokens::look`], so a new look is a new constant here, and a
//! new theme picks one in [`super::presets`].

use iced::Padding;

/// `title` as the look writes section titles: as given, or in sentence
/// case (`WORKING TREE · 3 changed` → `Working tree · 3 changed`).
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

/// The shape side of a theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Corner radius of floating boxes: dialogs, popups, tooltips, inputs.
    pub radius: f32,
    /// Corner radius of buttons, tabs, list rows and badges.
    pub control_radius: f32,
    /// Buttons read `[ label ]`; without brackets they are filled instead.
    pub brackets: bool,
    /// Ref badges read `(main)`; without parentheses they are filled pills.
    pub paren_badges: bool,
    /// Text outside code (labels, lists, headers, buttons) uses the system's
    /// UI font instead of the monospace one; code, diffs and hashes stay
    /// monospace.
    pub ui_font: bool,
    /// Section and panel titles are written `Working tree` instead of
    /// `WORKING TREE`, without the `─ ` rule before them.
    pub sentence_case: bool,
    /// How wide the text font runs against monospace columns, on average
    /// (1 for monospace): a column budget for text holds `1 / text_width`
    /// times as many letters.
    pub text_width: f32,
    /// List rows are this much taller than the terminal look's.
    pub row_scale: f32,
    /// Room inside a panel around its title and content.
    pub panel_padding: Padding,
    /// Panels are rounded cards with a quiet border, instead of boxes
    /// outlined in their accent color.
    pub cards: bool,
    /// Room around a text button's label.
    pub button_padding: Padding,
    /// How strongly a resting filled button is tinted with its color (0–1);
    /// hover and press go further. Unused while `brackets` is on.
    pub button_fill: f32,
    /// Floating boxes cast a soft shadow.
    pub shadow: bool,
}

impl Look {
    /// Square corners, bracketed text buttons, everything monospace
    /// (PLAN.md §4-1).
    pub const TERMINAL: Self = Self {
        radius: 0.0,
        control_radius: 0.0,
        brackets: true,
        paren_badges: true,
        ui_font: false,
        sentence_case: false,
        text_width: 1.0,
        row_scale: 1.0,
        panel_padding: Padding {
            top: 4.0,
            right: 6.0,
            bottom: 4.0,
            left: 6.0,
        },
        cards: false,
        button_padding: Padding {
            top: 1.0,
            right: 2.0,
            bottom: 1.0,
            left: 2.0,
        },
        button_fill: 0.0,
        shadow: false,
    };

    /// Rounded corners, soft filled buttons, pill badges and the system UI
    /// font for controls; code, hashes and diffs stay monospace.
    pub const MODERN: Self = Self {
        radius: 8.0,
        control_radius: 5.0,
        brackets: false,
        paren_badges: false,
        ui_font: true,
        sentence_case: true,
        // San Francisco and Segoe UI run about 0.83 of a monospace column;
        // a little less room is kept so text rarely meets the clip.
        text_width: 0.87,
        row_scale: 1.15,
        panel_padding: Padding {
            top: 8.0,
            right: 10.0,
            bottom: 8.0,
            left: 10.0,
        },
        cards: true,
        button_padding: Padding {
            top: 2.0,
            right: 10.0,
            bottom: 2.0,
            left: 10.0,
        },
        button_fill: 0.14,
        shadow: true,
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
}
