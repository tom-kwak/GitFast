//! The app's icon, with its crab walking from side to side.
//!
//! `tools/icon/make-icons.swift` writes both drawings with the icon files,
//! so this logo follows the icon. Like the agents' marks, it keeps its own
//! colors instead of taking them from `Tokens`.

use std::f32::consts::TAU;
use std::sync::LazyLock;

use iced::time::{Duration, Instant};
use iced::widget::canvas::{self, Frame, Geometry};
use iced::widget::svg;
use iced::{Element, Point, Rectangle, Renderer, Theme, mouse, window};

const SIZE: f32 = 128.0;
const REDRAW_INTERVAL: Duration = Duration::from_millis(40);
const CYCLE: Duration = Duration::from_millis(2400);
/// How far the crab walks to each side, in whole pixels to stay sharp.
const TRAVEL: f32 = 5.0;

// Made once: a handle's id is a hash of its bytes.
static PLATE: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(include_bytes!("../../../assets/logo/gf.svg").as_slice())
});
/// Drawn in the same frame as the plate, so it only needs moving sideways.
static CRAB: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(include_bytes!("../../../assets/logo/crab.svg").as_slice())
});

pub(super) fn view<Message: 'static>() -> Element<'static, Message> {
    canvas::Canvas::new(Logo).width(SIZE).height(SIZE).into()
}

struct Logo;

#[derive(Default)]
struct State {
    start: Option<Instant>,
    elapsed: Duration,
}

impl<Message> canvas::Program<Message> for Logo {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let start = *state.start.get_or_insert(*now);
        state.elapsed = now.saturating_duration_since(start);
        // Redraw the widget without rebuilding the welcome view or sending an App message.
        Some(canvas::Action::request_redraw_at(*now + REDRAW_INTERVAL))
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let plate = Rectangle::with_size(bounds.size());
        frame.draw_svg(plate, &*PLATE);
        let crab = Rectangle::new(Point::new(crab_offset(state.elapsed), 0.0), plate.size());
        frame.draw_svg(crab, &*CRAB);
        vec![frame.into_geometry()]
    }
}

fn crab_offset(elapsed: Duration) -> f32 {
    let phase = (elapsed.as_secs_f32() % CYCLE.as_secs_f32()) / CYCLE.as_secs_f32();
    ((phase * TAU).sin() * TRAVEL).round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crab_moves_right_then_left_and_returns_to_its_original_position() {
        assert_eq!(crab_offset(Duration::ZERO), 0.0);
        assert_eq!(crab_offset(CYCLE / 4), 5.0);
        assert_eq!(crab_offset(CYCLE / 2), 0.0);
        assert_eq!(crab_offset(CYCLE * 3 / 4), -5.0);
        assert_eq!(crab_offset(CYCLE), 0.0);
    }
}
