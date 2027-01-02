//! What an agent used: a small bar that fills up, or a number.

use crate::theme::space as scale;
use iced::widget::{container, row, space};
use iced::{Alignment, Color, Element};

use crate::theme::Tokens;

const HEIGHT: f32 = 6.0;

/// From this share on the gauge is a warning.
const TIGHT: f32 = 0.8;
/// From this share on it is red, and the number is written out.
const NEARLY_ALL: f32 = 0.9;
/// The bar fills in this many equal steps, of 5% each.
const STEPS: f32 = 20.0;

/// What an agent used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Used {
    /// Of a limit, from 0 to 1.
    Share(f32),
    /// Tokens, where there is no limit to them.
    Tokens(u64),
}

/// A share is a bar of `cols` columns, and before it the number once nearly
/// all is used, so that bars below each other line up. Tokens are a number.
pub fn used_view<'a, M: 'a>(t: &Tokens, cols: usize, used: Used) -> Element<'a, M> {
    let share = match used {
        Used::Share(share) => share,
        Used::Tokens(n) => return super::dim(t, tokens_text(n)).into(),
    };
    let color = if share >= NEARLY_ALL {
        t.error()
    } else if share >= TIGHT {
        t.warning()
    } else {
        t.dim
    };
    let number = usage_number(share).map(|number| super::colored(t, number, color));
    row![number, gauge(t, cols, share, color)]
        .spacing(scale::S)
        .align_y(Alignment::Center)
        .into()
}

/// How many columns [`used_view`] takes.
pub fn used_cols(cols: usize, used: Used) -> usize {
    match used {
        Used::Share(share) => cols + usage_number(share).map_or(0, |number| number.len() + 1),
        Used::Tokens(n) => tokens_text(n).len(),
    }
}

fn tokens_text(n: u64) -> String {
    format!("{} tokens", super::format::amount(n))
}

/// Not all of it before it is.
fn usage_number(used: f32) -> Option<String> {
    let percent = if used < 1.0 {
        (used * 100.0).round().min(99.0)
    } else {
        100.0
    };
    (used >= NEARLY_ALL).then(|| format!("{percent}%"))
}

/// A bar of `cols` columns filled by `share` (0 to 1) in `color`.
fn gauge<'a, M: 'a>(t: &Tokens, cols: usize, share: f32, color: Color) -> Element<'a, M> {
    let width = (t.char_width() * cols as f32).round();
    let radius = t.look.control_radius.min(HEIGHT / 2.0);
    let bar = move |color: Color| {
        move |_: &iced::Theme| container::Style {
            background: Some(color.into()),
            border: iced::border::rounded(radius),
            ..container::Style::default()
        }
    };
    container(
        container(space())
            .width(filled(share, width))
            .height(HEIGHT)
            .style(bar(color)),
    )
    .width(width)
    .height(HEIGHT)
    .style(bar(t.border))
    .into()
}

/// How much of `width` is filled: `share` to the nearest step. Any at all
/// can be seen, and it is full only at 1.
fn filled(share: f32, width: f32) -> f32 {
    let steps = if share <= 0.0 {
        0.0
    } else if share >= 1.0 {
        STEPS
    } else {
        (share * STEPS).round().clamp(1.0, STEPS - 1.0)
    };
    (width * steps / STEPS).round()
}

#[cfg(test)]
mod tests {
    use super::{filled, usage_number};

    #[test]
    fn the_number_is_written_once_nearly_all_is_used() {
        let numbers = [0.5, 0.85, 0.9, 0.996, 1.0, 1.3].map(usage_number);
        let numbers = numbers.each_ref().map(Option::as_deref);
        assert_eq!(
            numbers,
            [
                None,
                None,
                Some("90%"),
                Some("99%"),
                Some("100%"),
                Some("100%")
            ]
        );
    }

    #[test]
    fn a_gauge_is_empty_or_full_only_when_it_is() {
        let widths = [-0.1, 0.0, 0.001, 0.5, 0.999, 1.0, 1.2].map(|share| filled(share, 100.0));
        assert_eq!(widths, [0.0, 0.0, 5.0, 50.0, 95.0, 100.0, 100.0]);
    }

    #[test]
    fn a_gauge_fills_in_steps_of_five_percent() {
        let widths = [0.12, 0.13, 0.17, 0.18, 0.62].map(|share| filled(share, 100.0));
        assert_eq!(widths, [10.0, 15.0, 15.0, 20.0, 60.0]);
    }
}
