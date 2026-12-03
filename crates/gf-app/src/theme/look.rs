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
}

impl Look {
    /// Square corners, bracketed text buttons, everything monospace
    /// (PLAN.md §4-1).
    pub const TERMINAL: Self = Self {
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
    };

    /// Rounded corners, soft filled buttons and pill badges.
    pub const MODERN: Self = Self {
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
