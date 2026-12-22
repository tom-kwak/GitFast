//! Makes a mark blink while something works, for as long as it is shown:
//! [`blink`] for anything drawn in a color, [`super::blinking_glyph`] for a
//! glyph.
//!
//! It takes turns between two drawings of itself, bright and faint, and
//! never disappears: a glance at any moment still reads the state. The
//! widget asks for its own next redraw, so a blink sends no message and
//! rebuilds no view (docs/DEVELOPMENT.md §7), and a mark that is scrolled
//! away or gone costs nothing. The time comes from one clock, so all marks
//! blink together and one redraw serves them all.

use std::sync::LazyLock;

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer};
use iced::time::{Duration, Instant};
use iced::{Color, Element, Event, Length, Rectangle, Size, window};

/// How long the mark stays bright, then faint.
const PHASE: Duration = Duration::from_millis(600);

/// How much of its color the faint drawing keeps.
const FAINT: f32 = 0.25;

static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Whether the mark is faint `elapsed` after the clock started, and how
/// long until that changes.
fn phase(elapsed: Duration) -> (bool, Duration) {
    let into = elapsed.as_millis() % (2 * PHASE.as_millis());
    let into = Duration::from_millis(u64::try_from(into).unwrap_or_default());
    if into < PHASE {
        (false, PHASE - into)
    } else {
        (true, 2 * PHASE - into)
    }
}

/// What `draw` makes of `color`, blinking: an icon, a word, a whole row.
/// `draw` is called twice, with `color` and with a faint shade of it, and
/// may use the color only to paint: both drawings take the same room. It is
/// for marks, not controls: what is inside gets no events (put the blink
/// inside a button, not around it).
///
/// ```ignore
/// widgets::blink(t.accent(), |color| widgets::colored(t, "live", color))
/// ```
pub fn blink<'a, M: 'a, E: Into<Element<'a, M>>>(
    color: Color,
    draw: impl Fn(Color) -> E,
) -> Element<'a, M> {
    Element::new(Blink {
        drawings: [color, color.scale_alpha(FAINT)].map(|color| draw(color).into()),
    })
}

struct Blink<'a, M> {
    drawings: [Element<'a, M>; 2],
}

#[derive(Default)]
struct State {
    faint: bool,
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Blink<'_, M> {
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
            let (faint, left) = phase(now.saturating_duration_since(*CLOCK));
            tree.state.downcast_mut::<State>().faint = faint;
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
        let shown = usize::from(tree.state.downcast_ref::<State>().faint);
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
    fn it_takes_turns_and_wakes_only_when_they_change() {
        let ms = Duration::from_millis;
        assert_eq!(phase(ms(0)), (false, ms(600)));
        assert_eq!(phase(ms(599)), (false, ms(1)));
        assert_eq!(phase(ms(600)), (true, ms(600)));
        assert_eq!(phase(ms(1199)), (true, ms(1)));
        assert_eq!(phase(ms(1200)), (false, ms(600)));
        // Woken on time, it is in the next turn.
        let (faint, left) = phase(ms(12_345));
        assert_ne!(phase(ms(12_345) + left).0, faint);
    }
}
