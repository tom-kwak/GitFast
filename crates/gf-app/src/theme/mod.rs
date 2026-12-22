//! Design tokens (PLAN.md §4-1).
//!
//! Every color and size used by the UI comes from [`Tokens`]; widgets never
//! hard-code colors. A theme is a color scheme (background, foreground and
//! the 8 ANSI colors, plus a few derived surface colors) and a [`Look`]
//! that shapes the widgets (terminal, modern or studio).

pub mod font;
mod look;
mod presets;
pub mod style;

use iced::Color;
use iced::theme::Palette;

pub use look::{Look, action_case, title_case};
pub use presets::{CHOICES, ThemeChoice, choice, follows_system, label, preset, resolve};

/// The 8 standard ANSI colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ansi {
    pub black: Color,
    pub red: Color,
    pub green: Color,
    pub yellow: Color,
    pub blue: Color,
    pub magenta: Color,
    pub cyan: Color,
    pub white: Color,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tokens {
    pub name: &'static str,
    pub dark: bool,
    /// Window background.
    pub bg: Color,
    /// Bars (tab bar, status line) — slightly offset from `bg`.
    pub surface: Color,
    pub fg: Color,
    /// Primary controls, focus rings, and the active tab.
    accent: Color,
    /// Secondary text: hints, dates, separators.
    pub dim: Color,
    /// 1px panel separators.
    pub border: Color,
    /// Selected row / hovered button background.
    pub selection: Color,
    /// Background and foreground of selected text in the diff.
    pub diff_selection: (Color, Color),
    pub ansi: Ansi,
    /// Base monospace font size.
    pub font_size: f32,
    /// How widgets are shaped.
    pub look: Look,
}

impl Tokens {
    pub fn with_font_size(mut self, size: u16) -> Self {
        self.font_size = f32::from(size.clamp(9, 32));
        self
    }

    // Semantic roles, so the meaning of a color is decided here only.
    pub fn added(&self) -> Color {
        self.ansi.green
    }
    pub fn removed(&self) -> Color {
        self.ansi.red
    }
    pub fn branch(&self) -> Color {
        self.ansi.cyan
    }
    pub fn remote(&self) -> Color {
        self.ansi.blue
    }
    pub fn tag(&self) -> Color {
        self.ansi.yellow
    }
    pub fn head(&self) -> Color {
        self.ansi.magenta
    }
    pub fn error(&self) -> Color {
        self.ansi.red
    }
    pub fn warning(&self) -> Color {
        self.ansi.yellow
    }
    pub fn success(&self) -> Color {
        self.ansi.green
    }
    pub fn accent(&self) -> Color {
        self.accent
    }
    /// `color` as this look gives it to a control or a title: where controls
    /// are neutral, the accent turns into a quiet gray. Other colors carry a
    /// meaning and stay.
    pub fn control(&self, color: Color) -> Color {
        if self.look.neutral_controls && color == self.accent {
            style::tint(self.dim, self.fg, 0.45)
        } else {
            color
        }
    }
    /// The name of a ref in a list. Its icon and section already say its
    /// kind, so a neutral look writes it as plain text.
    pub fn ref_name(&self, color: Color) -> Color {
        if self.look.neutral_controls {
            self.fg
        } else {
            color
        }
    }
    /// Commit ids in lists.
    pub fn hash(&self) -> Color {
        if self.look.neutral_controls {
            self.dim
        } else {
            self.warning()
        }
    }
    /// Behind the panels: one surface with the bars and the side bar in a
    /// neutral look, else the panels' own background.
    pub fn window(&self) -> Color {
        if self.look.neutral_controls {
            self.surface
        } else {
            self.bg
        }
    }
    /// The resting line of the divider between two panels; cards on a
    /// neutral surface are told apart by the gap alone.
    pub fn divider(&self) -> Color {
        if self.look.neutral_controls {
            Color::TRANSPARENT
        } else {
            self.border
        }
    }
    /// Directory rows in file trees: faded so the files they hold stand out.
    pub fn folder(&self) -> Color {
        self.dim
    }

    /// Dim the window behind a modal so the active dialog stands out.
    pub fn modal_shade(&self) -> Color {
        Color {
            a: 0.55,
            ..Color::BLACK
        }
    }

    /// Background and foreground for regular and current file search matches.
    pub fn find_match(&self, active: bool) -> (Color, Color) {
        if active {
            (self.warning(), self.bg)
        } else {
            let mut background = self.warning();
            background.a = 0.3;
            (background, self.fg)
        }
    }

    /// Color for a syntax highlighting tone.
    pub fn tone(&self, tone: crate::highlight::Tone) -> Color {
        use crate::highlight::Tone;
        let a = &self.ansi;
        match tone {
            Tone::Plain | Tone::Variable => self.fg,
            Tone::Comment => self.dim,
            Tone::String => a.green,
            Tone::Number | Tone::Attribute => a.yellow,
            Tone::Keyword => a.magenta,
            Tone::Function => a.blue,
            Tone::Type => a.cyan,
            Tone::Tag | Tone::Invalid => a.red,
        }
    }

    /// Color of graph lane `i` (cycles through `LANE_COLORS` hues).
    pub fn lane(&self, i: usize) -> Color {
        let a = &self.ansi;
        [a.cyan, a.magenta, a.yellow, a.green, a.blue, a.red][i % 6]
    }

    /// Width of one monospace column at the base font size.
    pub fn char_width(&self) -> f32 {
        self.font_size * 0.61
    }

    /// Width of `n` monospace columns.
    pub fn cols(&self, n: usize) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let n = n as f32;
        n * self.char_width()
    }

    /// Width of a letter outside code, in monospace columns.
    pub fn letter_cols(&self, c: char) -> f32 {
        if self.look.ui_font {
            font::advance(c) * self.font_size / self.char_width()
        } else if crate::widgets::virtual_list::char_columns(c) == 2 {
            2.0
        } else {
            1.0
        }
    }

    /// Room for one glyph drawn by [`crate::widgets::glyph`]: a character,
    /// or the line icon in its place.
    pub fn glyph_width(&self) -> f32 {
        if self.look.line_icons {
            self.icon_size()
        } else {
            self.char_width()
        }
    }

    /// Side of a line icon beside text of the base size.
    pub fn icon_size(&self) -> f32 {
        (self.font_size * 1.1).round()
    }

    /// Padding `[y, x]` of a row, field, tab, bar or tooltip: what the
    /// terminal look gives it and what this look adds.
    pub fn pad(&self, y: f32, x: f32) -> iced::Padding {
        let [more_y, more_x] = self.look.extra_padding;
        iced::Padding::from([y + more_y, x + more_x])
    }

    /// Height of a list row that is `factor` × the font size in the
    /// terminal look; the look's `row_scale` makes it roomier.
    pub fn row(&self, factor: f32) -> f32 {
        (self.font_size * factor * self.look.row_scale).round()
    }

    /// A section title as the look writes it ([`title_case`]).
    pub fn title(&self, title: &str) -> String {
        title_case(&self.look, title)
    }

    /// What a control does, as the look writes it ([`action_case`]).
    pub fn action(&self, label: &str) -> String {
        action_case(&self.look, label)
    }

    /// Font size for secondary text.
    pub fn small(&self) -> f32 {
        (self.font_size - 1.0).max(9.0)
    }

    /// The iced theme matching these tokens (used for widget defaults such as
    /// scrollbars and text selection).
    pub fn iced_theme(&self) -> iced::Theme {
        iced::Theme::custom(
            self.name,
            Palette {
                background: self.bg,
                text: self.fg,
                primary: self.accent(),
                success: self.success(),
                warning: self.warning(),
                danger: self.error(),
            },
        )
    }
}

#[cfg(test)]
fn contrast_ratio(a: Color, b: Color) -> f32 {
    fn luminance(c: Color) -> f32 {
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
