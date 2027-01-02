//! A mark that turns while something works, for as long as it is shown:
//! [`spinner`].
//!
//! The widget asks for its own next redraw, so a turn sends no message and
//! rebuilds no view (docs/DEVELOPMENT.md §7), and a mark that is scrolled
//! away or gone costs nothing. The time comes from one clock, so all marks
//! turn together and one redraw serves them all.

use std::sync::LazyLock;

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer};
use iced::time::{Duration, Instant};
use iced::{Color, Element, Event, Length, Rectangle, Size, window};

use super::{SPINNER, colored, icon};
use crate::theme::Tokens;

/// How long a turn takes, whatever it is drawn with. Every step of it
/// redraws the window for as long as an agent works, so the arc takes no
/// more steps ([`icon::ARC_STEPS`]) than it needs to look smooth.
const TURN: Duration = Duration::from_secs(1);

static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Which of `count` drawings shows `elapsed` after the clock started, and
/// how long until the next one does.
fn step(elapsed: Duration, count: usize) -> (usize, Duration) {
    let (turn, count) = (TURN.as_nanos(), count.max(1) as u128);
    let into = elapsed.as_nanos() % turn;
    let shown = into * count / turn;
    // Rounded up: woken a moment early, it would show the same one again.
    let next = ((shown + 1) * turn).div_ceil(count);
    let left = u64::try_from(next - into).unwrap_or(u64::MAX);
    (shown as usize, Duration::from_nanos(left))
}

/// A mark in `color` for work that goes on for minutes: a turning arc where
/// the look draws line icons, else the characters of [`SPINNER`]. It is a
/// mark, not a control: it gets no events (put it inside a button, not
/// around one).
pub fn spinner<'a, M: 'a>(t: &Tokens, color: Color) -> Element<'a, M> {
    let drawings = if t.look.line_icons {
        icon::arcs(t.icon_size(), color)
            .map(|arc| super::named(arc.into(), SPINNER[0], t.icon_size()))
            .collect()
    } else {
        SPINNER
            .iter()
            .map(|frame| colored(t, *frame, color).into())
            .collect()
    };
    Element::new(Spinner { drawings })
}

/// All drawings take the same room; one shows at a time.
struct Spinner<'a, M> {
    drawings: Vec<Element<'a, M>>,
}

#[derive(Default)]
struct State {
    shown: usize,
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Spinner<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.drawings.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.drawings);
    }

    fn size(&self) -> Size<Length> {
        self.drawings[0].as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let nodes: Vec<_> = self
            .drawings
            .iter_mut()
            .zip(&mut tree.children)
            .map(|(drawing, tree)| drawing.as_widget_mut().layout(tree, renderer, limits))
            .collect();
        layout::Node::with_children(nodes[0].size(), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        op: &mut dyn Operation,
    ) {
        // One mark, whichever drawing shows.
        if let Some(layout) = layout.children().next() {
            self.drawings[0]
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, op);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            // Scrolling back redraws, and starts it again.
            && layout.bounds().intersects(viewport)
        {
            let elapsed = now.saturating_duration_since(*CLOCK);
            let (shown, left) = step(elapsed, self.drawings.len());
            tree.state.downcast_mut::<State>().shown = shown;
            shell.request_redraw_at(*now + left);
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let shown = tree.state.downcast_ref::<State>().shown;
        if let Some(layout) = layout.children().nth(shown) {
            self.drawings[shown].as_widget().draw(
                &tree.children[shown],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_turns_and_wakes_only_for_the_next_step() {
        let ms = Duration::from_millis;
        assert_eq!(step(ms(0), 10), (0, ms(100)));
        assert_eq!(step(ms(99), 10), (0, ms(1)));
        assert_eq!(step(ms(100), 10), (1, ms(100)));
        assert_eq!(step(ms(999), 10), (9, ms(1)));
        assert_eq!(step(ms(1000), 10), (0, ms(100)), "and around again");
        // Woken on time, it is at the next step, also where a turn does not
        // divide evenly.
        for count in [10, icon::ARC_STEPS] {
            let mut now = ms(12_345);
            for _ in 0..2 * count {
                let (shown, left) = step(now, count);
                now += left;
                assert_eq!(step(now, count).0, (shown + 1) % count);
            }
        }
    }
}
