//! gf patch: text that stays readable whatever colors a program picks.
//!
//! Programs print colors chosen for a dark screen (pale grays, bright
//! yellow, white). Like xterm.js (VS Code), iTerm2 and Ghostty, the text
//! color of a cell moves toward black or white until it stands out from the
//! cell's background. Backgrounds are never changed.

use iced::Color;

/// WCAG AA for text, the default of VS Code's terminal.
const TEXT: f32 = 4.5;
/// Faint text (SGR 2) asks for less, or it would look like the rest.
const FAINT: f32 = 3.0;
/// How much of its own color faint text keeps over its background.
const FAINT_OPACITY: f32 = 0.7;

/// Gives cells their text color. Cells of one run share their colors, so
/// the last answer is kept.
#[derive(Default)]
pub(crate) struct Legible {
    last: Option<((Color, Color, bool), Color)>,
}

impl Legible {
    /// The color to draw `c` in, which the program asked to be `fg` on `bg`.
    pub(crate) fn text(&mut self, c: char, fg: Color, bg: Color, faint: bool) -> Color {
        if is_drawing(c) {
            return fg;
        }
        let asked = (fg, bg, faint);
        if let Some((_, color)) = self.last.filter(|(key, _)| *key == asked) {
            return color;
        }
        let color = ensure(fg, bg, if faint { FAINT } else { TEXT });
        self.last = Some((asked, color));
        color
    }
}

/// Faint text as an opaque color, so that its contrast can be measured.
pub(crate) fn faint(fg: Color, bg: Color) -> Color {
    mix(bg, fg, FAINT_OPACITY)
}

/// Lines, blocks and powerline separators: they are shapes that have to
/// match the backgrounds next to them, not text.
fn is_drawing(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0a4}'..='\u{e0d6}')
}

/// `fg` moved no further than needed to reach `ratio` on `bg`: away from
/// the background if that is enough, else to the side with more contrast.
fn ensure(fg: Color, bg: Color, ratio: f32) -> Color {
    /// Halvings of the way to black or white: finer than 8 bits a channel.
    const STEPS: usize = 9;

    let under = luminance(bg);
    let reaches = |color| contrast(luminance(color), under) >= ratio;
    if reaches(fg) {
        return fg;
    }
    let (away, other) = if luminance(fg) < under {
        (Color::BLACK, Color::WHITE)
    } else {
        (Color::WHITE, Color::BLACK)
    };
    let end = if reaches(away)
        || contrast(luminance(away), under) >= contrast(luminance(other), under)
    {
        away
    } else {
        other
    };
    let (mut short, mut enough) = (0.0, 1.0);
    for _ in 0..STEPS {
        let middle = (short + enough) / 2.0;
        if reaches(mix(fg, end, middle)) {
            enough = middle;
        } else {
            short = middle;
        }
    }
    mix(fg, end, enough)
}

fn mix(from: Color, to: Color, share: f32) -> Color {
    let part = |from: f32, to: f32| from + (to - from) * share;
    Color::from_rgb(part(from.r, to.r), part(from.g, to.g), part(from.b, to.b))
}

/// The WCAG contrast ratio of two luminances.
fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn luminance(color: Color) -> f32 {
    let [r, g, b, _] = color.into_linear();
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ratio(a: Color, b: Color) -> f32 {
        contrast(luminance(a), luminance(b))
    }

    #[test]
    fn every_color_is_readable_on_every_background() {
        let levels = [0, 64, 128, 192, 255];
        let mut colors = Vec::new();
        for r in levels {
            for g in levels {
                for b in levels {
                    colors.push(Color::from_rgb8(r, g, b));
                }
            }
        }
        let mut legible = Legible::default();
        for &bg in &colors {
            for &fg in &colors {
                let text = legible.text('a', fg, bg, false);
                assert!(ratio(text, bg) >= TEXT - 0.01, "{fg:?} on {bg:?}");
                let text = legible.text('a', faint(fg, bg), bg, true);
                assert!(ratio(text, bg) >= FAINT - 0.01, "faint {fg:?} on {bg:?}");
            }
        }
    }

    #[test]
    fn a_readable_color_is_left_alone_and_a_pale_one_keeps_its_hue() {
        let mut legible = Legible::default();
        let red = Color::from_rgb8(0xb9, 0x3a, 0x32);
        assert_eq!(legible.text('a', red, Color::WHITE, false), red);
        let yellow = legible.text('a', Color::from_rgb8(255, 255, 0), Color::WHITE, false);
        assert!(yellow.r == yellow.g && yellow.r > 0.3 && yellow.b == 0.0);
    }

    #[test]
    fn shapes_keep_their_color() {
        let mut legible = Legible::default();
        for c in ['─', '█', '▀', '\u{e0b0}'] {
            assert_eq!(legible.text(c, Color::WHITE, Color::WHITE, false), Color::WHITE);
        }
    }
}
