//! Design tokens (docs/DEVELOPMENT.md §4-2).
//!
//! Every color and size used by the UI comes from [`Tokens`]; widgets never
//! hard-code colors. A theme is a color scheme (background, foreground and
//! the 8 ANSI colors, plus a few derived surface colors) and a [`Look`]
//! that shapes the widgets (terminal, modern or studio).

pub mod font;
mod look;
mod presets;
pub mod space;
pub mod style;

use gf_config::{Corners, Density};
use iced::Color;
use iced::theme::Palette;

pub use look::{Look, action_case, title_case};
pub use presets::{CHOICES, ThemeChoice, choice, follows_system, label, themed};
#[cfg(test)]
pub use presets::{preset, resolve};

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

/// A line of text is this much taller than its size (iced's default).
const LINE_HEIGHT: f32 = 1.3;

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
    /// Fill behind the number of local changes. Not `warning()`: in a light
    /// theme that is dark enough to read as text, and a fill of it is brown.
    change_count: Color,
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

    /// The same colors with these corners.
    pub fn with_corners(mut self, corners: Corners) -> Self {
        let studio = Look::STUDIO;
        let square = corners == Corners::Square;
        let keep = |radius: f32| if square { 0.0 } else { radius };
        self.look.radius = keep(studio.radius);
        self.look.control_radius = keep(studio.control_radius);
        self.look.panel_radius = studio.panel_radius.map(keep);
        self
    }

    /// The corners drawn with.
    pub fn corners(&self) -> Corners {
        if self.look.control_radius > 0.0 {
            Corners::Rounded
        } else {
            Corners::Square
        }
    }

    /// The same theme with this much room. Call it after
    /// [`Self::with_font_size`]: a button's padding follows the size.
    pub fn with_density(mut self, density: Density) -> Self {
        let studio = Look::STUDIO;
        let compact = density == Density::Compact;
        self.look.compact = compact;
        (self.look.row_scale, self.look.extra_padding) = if compact {
            (1.1, [1.0, 1.0])
        } else {
            (studio.row_scale, studio.extra_padding)
        };
        (self.look.extra_gap, self.look.window_padding) = if compact {
            (1.0, 4.0)
        } else {
            (studio.extra_gap, studio.window_padding)
        };
        self.look.panel_padding = if compact {
            [space::S, space::M].into()
        } else {
            studio.panel_padding
        };
        // Room above and below one line of text, up to the control's height.
        let y = ((self.control_height() - self.font_size * LINE_HEIGHT) / 2.0).max(0.0);
        let x = if compact {
            space::M
        } else {
            studio.button_padding.left
        };
        self.look.button_padding = [y, x].into();
        self
    }

    /// Height of a button, a field or a tab: 28 at the base size, 26 compact.
    pub fn control_height(&self) -> f32 {
        self.font_size + if self.look.compact { 13.0 } else { 15.0 }
    }

    /// Height of a one-line list row: 26 at the base size, 24 compact.
    pub fn row_height(&self) -> f32 {
        self.font_size + if self.look.compact { 11.0 } else { 13.0 }
    }

    // Semantic roles, so the meaning of a color is decided here only.
    pub fn added(&self) -> Color {
        self.ansi.green
    }
    pub fn removed(&self) -> Color {
        self.ansi.red
    }
    /// Changed, neither only added nor removed.
    pub fn modified(&self) -> Color {
        self.ansi.blue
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
    /// Finished work that has yet to go somewhere: worth noticing, but not a
    /// warning.
    pub fn pending(&self) -> Color {
        self.ansi.blue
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
        self.font_size * COLUMN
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

    /// [`Self::pad`] beside the content only, for rows of a fixed height.
    pub fn pad_x(&self, x: f32) -> iced::Padding {
        iced::Padding::from([0.0, x + self.look.extra_padding[1]])
    }

    /// Padding of a one-line input field.
    pub fn field_pad(&self) -> iced::Padding {
        self.pad(space::XS, space::S)
    }

    /// Padding of a field typed into where a row or a bar already is.
    pub fn inline_field_pad(&self) -> iced::Padding {
        self.pad(1.0, space::XS)
    }

    /// The outline of a field or a box that can be filled in: `border`
    /// toward `dim` until it is told apart from the background (3:1).
    pub fn control_outline(&self) -> Color {
        (0..=20u8)
            .map(|step| style::tint(self.border, self.dim, f32::from(step) * 0.05))
            .find(|&color| contrast_ratio(color, self.bg) >= 3.0)
            .unwrap_or(self.dim)
    }

    /// Size of a title that stands above others of the base size.
    pub fn title_size(&self) -> f32 {
        (self.font_size * 1.15).round()
    }

    /// Size of a page's heading.
    pub fn heading_size(&self) -> f32 {
        (self.font_size * 1.3).round()
    }

    /// Size of the app's name on the welcome page.
    pub fn display_size(&self) -> f32 {
        (self.font_size * 1.8).round()
    }

    /// Room around the content of a dialog-like window.
    pub fn window_pad(&self) -> iced::Padding {
        iced::Padding::from([self.gap(space::M), self.gap(space::L)])
    }

    /// Room between two things: what the terminal look gives it and what
    /// this look adds.
    pub fn gap(&self, room: f32) -> f32 {
        room + self.look.extra_gap
    }

    /// Room content without a padding of its own (a shell's cells) keeps
    /// from the ring drawn around it, so its square corners stay inside the
    /// ring's round ones.
    pub fn ring_room(&self) -> f32 {
        // A square's corner clears an arc of radius r at r × (1 − 1/√2).
        1.0 + (self.look.panel_radius.unwrap_or_default() * 0.3).ceil()
    }

    /// Room a panel leaves for the focus ring around it: a card wears the
    /// ring on its own edge, a square panel just outside its outline.
    pub fn focus_room(&self) -> f32 {
        if self.look.panel_radius.is_some() {
            0.0
        } else {
            1.0
        }
    }

    /// Width of text outside code, from its [`TextWidth`].
    pub fn text_width(&self, width: TextWidth) -> f32 {
        if self.look.ui_font {
            width.em * self.font_size
        } else {
            self.cols(width.columns)
        }
    }

    /// The same in monospace columns, whole ones that surely hold it.
    pub fn text_cols(&self, width: TextWidth) -> usize {
        if self.look.ui_font {
            // One more than the whole part: a sum of letters may come out
            // a hair wider than the sum it is compared with.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let whole = (self.text_width(width) / self.char_width()) as usize;
            whole + 1
        } else {
            width.columns
        }
    }

    /// Height of a list row that is `factor` × the font size in the
    /// terminal look; the look's `row_scale` makes it roomier.
    pub fn row(&self, factor: f32) -> f32 {
        (self.font_size * factor * self.look.row_scale).round()
    }

    /// Width and height of a button that is one icon: 24 at the base size.
    pub fn icon_button_side(&self) -> f32 {
        self.font_size + 11.0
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

/// Width of a monospace column, as a share of the font size.
const COLUMN: f32 = 0.61;

/// How wide a text is in either font: measured once per change of the data
/// and read by [`Tokens::text_width`] for the theme in use.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextWidth {
    /// Monospace columns.
    pub columns: usize,
    /// In [`font::UI`], as a share of the font size.
    pub em: f32,
}

impl TextWidth {
    /// `n` monospace columns in every look: an indent, a mark, a gap.
    pub fn cols(n: usize) -> Self {
        #[allow(clippy::cast_precision_loss)]
        let em = n as f32 * COLUMN;
        Self { columns: n, em }
    }

    pub fn of(text: &str) -> Self {
        text.chars().fold(Self::default(), |width, c| Self {
            columns: width.columns + crate::widgets::virtual_list::char_columns(c),
            em: width.em + font::advance(c),
        })
    }

    /// The wider of the two, in each font.
    #[must_use]
    pub fn max(self, other: Self) -> Self {
        Self {
            columns: self.columns.max(other.columns),
            em: self.em.max(other.em),
        }
    }
}

impl std::ops::Add for TextWidth {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            columns: self.columns + other.columns,
            em: self.em + other.em,
        }
    }
}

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

#[cfg(test)]
mod contrast_tests {
    use iced::{Background, Color};

    use super::{CHOICES, Tokens, contrast_ratio, preset, resolve, style};
    use gf_core::model::LineKind;

    fn themes() -> impl Iterator<Item = Tokens> {
        CHOICES
            .iter()
            .flat_map(|choice| [true, false].map(|dark| preset(resolve(choice.key, dark))))
    }

    fn fill(style: &iced::widget::container::Style) -> Color {
        match style.background {
            Some(Background::Color(color)) => color,
            _ => panic!("no fill"),
        }
    }

    #[test]
    fn text_reads_on_every_background_it_is_drawn_on() {
        for t in themes() {
            let theme = t.iced_theme();
            let added = style::diff_line_color(&t, LineKind::Added).expect("tint");
            let removed = style::diff_line_color(&t, LineKind::Removed).expect("tint");
            let mut pairs = vec![
                ("dim", t.dim, t.bg),
                ("dim on a bar", t.dim, t.surface),
                ("dim on a selected row", t.dim, t.selection),
                ("dim on an added line", t.dim, added),
                ("dim on a removed line", t.dim, removed),
                ("added", t.added(), t.bg),
                ("added on a selected row", t.added(), t.selection),
                ("removed", t.removed(), t.bg),
                ("removed on a selected row", t.removed(), t.selection),
            ];
            for (name, color) in [
                ("head badge", t.head()),
                ("branch badge", t.branch()),
                ("remote badge", t.remote()),
                ("tag badge", t.tag()),
            ] {
                pairs.push((name, color, fill(&style::badge(&t, color)(&theme))));
            }
            for (what, text, under) in pairs {
                let ratio = contrast_ratio(text, under);
                assert!(ratio >= 4.5, "{} {what}: {ratio:.2}", t.name);
            }
        }
    }

    #[test]
    fn controls_and_focus_rings_are_told_apart_from_the_background() {
        for t in themes() {
            let ratio = contrast_ratio(t.control_outline(), t.bg);
            assert!(ratio >= 3.0, "{} field outline: {ratio:.2}", t.name);
            let ring = style::focus_ring(&t, t.accent())(&t.iced_theme())
                .border
                .color;
            let seen = style::tint(t.window(), Color { a: 1.0, ..ring }, ring.a);
            let ratio = contrast_ratio(seen, t.window());
            assert!(ratio >= 3.0, "{} focus ring: {ratio:.2}", t.name);
        }
    }
}
