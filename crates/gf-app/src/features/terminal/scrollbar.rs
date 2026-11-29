//! Where the terminal view is in its output history, beside the shell.
//!
//! Empty while there is no history (a fresh shell, full-screen programs).
//! Clicking the track or dragging the thumb scrolls the history.

use iced::widget::canvas::{self, Action, Event, Geometry};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};
use iced_term::{BackendCommand, Event as TermEvent, ScrollPosition};

const WIDTH: f32 = 6.0;
const MIN_THUMB: f32 = 12.0;

/// Always takes its column, so the shell keeps its width (and the PTY its
/// size) and its widget state when history first appears.
pub(super) fn view<'a>(id: u64, position: ScrollPosition, color: Color) -> Element<'a, TermEvent> {
    if position.history == 0 {
        return iced::widget::space()
            .width(Length::Fixed(WIDTH))
            .height(Length::Fill)
            .into();
    }
    canvas::Canvas::new(Bar {
        id,
        position,
        color,
    })
    .width(Length::Fixed(WIDTH))
    .height(Length::Fill)
    .into()
}

struct Bar {
    id: u64,
    position: ScrollPosition,
    color: Color,
}

/// While dragging: the pointer's distance from the thumb's top.
#[derive(Default)]
struct Drag(Option<f32>);

/// The thumb's top and height in a track `height` tall.
fn thumb(p: ScrollPosition, height: f32) -> (f32, f32) {
    #[allow(clippy::cast_precision_loss)] // Line counts stay far below 2^24.
    let (offset, history, screen) = (p.offset as f32, p.history as f32, p.screen as f32);
    let size = (height * screen / (history + screen))
        .max(MIN_THUMB)
        .min(height);
    let top = (history - offset.min(history)) / history.max(1.0) * (height - size);
    (top, size)
}

/// The scroll offset that puts the thumb's top at `top`.
fn offset_at(p: ScrollPosition, height: f32, top: f32) -> usize {
    let (_, size) = thumb(p, height);
    let room = (height - size).max(1.0);
    #[allow(clippy::cast_precision_loss)]
    let history = p.history as f32;
    let back = history - (top / room).clamp(0.0, 1.0) * history;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let lines = back.round() as usize;
    lines
}

impl Bar {
    fn scroll_to(&self, bounds: Rectangle, top: f32) -> Option<Action<TermEvent>> {
        let target = offset_at(self.position, bounds.height, top);
        let delta = i32::try_from(target).ok()? - i32::try_from(self.position.offset).ok()?;
        (delta != 0).then(|| {
            Action::publish(TermEvent::BackendCall(
                self.id,
                BackendCommand::Scroll(delta),
            ))
            .and_capture()
        })
    }
}

impl canvas::Program<TermEvent> for Bar {
    type State = Drag;

    fn update(
        &self,
        drag: &mut Drag,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<TermEvent>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let y = cursor.position_in(bounds)?.y;
                let (top, size) = thumb(self.position, bounds.height);
                // On the thumb: keep its grab point; on the track: center it there.
                let grab = if (top..top + size).contains(&y) {
                    y - top
                } else {
                    size / 2.0
                };
                drag.0 = Some(grab);
                self.scroll_to(bounds, y - grab)
                    .or_else(|| Some(Action::capture()))
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let grab = drag.0?;
                self.scroll_to(bounds, position.y - bounds.y - grab)
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                drag.0.take().map(|_| Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &Drag,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let (top, size) = thumb(self.position, bounds.height);
        frame.fill_rectangle(
            Point::new(1.0, top),
            Size::new(WIDTH - 2.0, size),
            self.color,
        );
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        drag: &Drag,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if drag.0.is_some() || cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(offset: usize) -> ScrollPosition {
        ScrollPosition {
            offset,
            history: 300,
            screen: 100,
        }
    }

    #[test]
    fn the_thumb_follows_the_view_from_the_oldest_line_to_the_newest() {
        // 100 of 400 lines on screen: a quarter of the 200px track.
        assert_eq!(thumb(at(0), 200.0), (150.0, 50.0));
        assert_eq!(thumb(at(300), 200.0), (0.0, 50.0));
        assert_eq!(thumb(at(150), 200.0), (75.0, 50.0));
        // Long history keeps the thumb big enough to grab.
        let long = ScrollPosition {
            offset: 0,
            history: 100_000,
            screen: 40,
        };
        assert_eq!(thumb(long, 200.0).1, MIN_THUMB);
    }

    #[test]
    fn dragging_the_thumb_scrolls_to_where_it_is_dropped() {
        assert_eq!(offset_at(at(0), 200.0, 0.0), 300);
        assert_eq!(offset_at(at(0), 200.0, 150.0), 0);
        assert_eq!(offset_at(at(0), 200.0, 75.0), 150);
        // Past either end of the track stops at that end.
        assert_eq!(offset_at(at(0), 200.0, -40.0), 300);
        assert_eq!(offset_at(at(0), 200.0, 999.0), 0);
        // Dropping where it already is changes nothing.
        let p = at(120);
        assert_eq!(offset_at(p, 200.0, thumb(p, 200.0).0), 120);
    }
}
