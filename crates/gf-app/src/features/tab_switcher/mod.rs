//! Switching worktrees when many are open: in most-recently-used order, the
//! way ⌘⇥ / ⌃⇥ switch apps and editor tabs (VS Code, JetBrains, Sublime
//! Merge):
//!
//! ```text
//! ┌─ SWITCH WORKTREE ──────── hold ⌃ · ⇥ next · ⇧⇥ back · esc cancel ┐
//! │   1  gf                  ⎇ main            ~/claudework/gf       │
//! │ ▸ 2  order-svc           ⎇ feature/x       ~/work/order-x        │
//! │   1  gf                  ⎇ feature/y       ~/claudework/gf-y     │
//! └────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! - Not grouped by project, unlike ⌘P: the order is the point. The number
//!   is that of its tab, so worktrees of one project have the same one.
//! - A quick ⌃⇥ goes back to the previous worktree; ⌃⇥⇥ to the one before.
//! - While ⌃ is held each ⇥ moves down the list (⇧⇥ up, ↑/↓ too);
//!   letting go of ⌃ (or ⏎, or a click) switches, Esc cancels.

use crate::theme::space as scale;
use gf_core::model::RepoId;
use iced::widget::{Column, button, column, container, row, space};
use iced::{Element, Length};

use crate::features::tabs::{self, Project};
use crate::repo_tab::RepoTab;
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, format, mono};

/// Tabs by when they were last active, most recent first.
#[derive(Debug, Clone, Default)]
pub struct Mru(Vec<RepoId>);

impl Mru {
    /// `id` became the active tab.
    pub fn touch(&mut self, id: RepoId) {
        self.0.retain(|i| *i != id);
        self.0.insert(0, id);
    }

    /// Indices of `tabs` (by id), most recently used first; tabs never
    /// active yet come last in tab order.
    pub fn order(&self, tabs: &[RepoId]) -> Vec<usize> {
        let mut order: Vec<usize> = self
            .0
            .iter()
            .filter_map(|id| tabs.iter().position(|t| t == id))
            .collect();
        for i in 0..tabs.len() {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        order
    }
}

/// Position in the MRU list after one more ⇥ (`back`: ⇧⇥). The first
/// press lands on the previous tab, one below the current one.
pub fn step(pos: Option<usize>, n: usize, back: bool) -> usize {
    if n == 0 {
        return 0;
    }
    let pos = pos.unwrap_or(0);
    if back {
        (pos + n - 1) % n
    } else {
        (pos + 1) % n
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    /// A row was clicked: switch to that tab (index into the tabs).
    Pick(usize),
}

/// The switcher: `order` holds tab indices (MRU), `pos` the highlighted
/// one.
pub fn view<'a>(
    t: &'a Tokens,
    tabs: &'a [RepoTab],
    projects: &[Project],
    order: &[usize],
    pos: usize,
) -> Element<'a, Message> {
    let accent = t.accent();
    let mut list = Column::new().spacing(1);
    for (k, &i) in order.iter().enumerate() {
        let Some(tab) = tabs.get(i) else { continue };
        let selected = k == pos;
        let number = projects.iter().position(|p| p.trees.contains(&i));
        let number = number.map_or_else(String::new, |n| format!("{:>2}", n + 1));
        let line = row![
            widgets::pointer_mark(t, selected),
            dim(t, number).width(Length::Fixed(t.cols(3))),
            colored(
                t,
                format::truncate(&tabs::project_name(tab), 21),
                t.ref_name(t.branch())
            )
            .width(Length::Fixed(t.cols(22))),
            container(tab.head_label().map(|h| {
                let head = format!("⎇ {}", format::truncate(&h, 30));
                widgets::icon_text(t, &head, t.font_size, t.head(), Some(t.head()))
            }))
            .width(Length::Fixed(t.cols(34))),
            // What is left of the window beside the columns before it.
            dim(
                t,
                format::truncate_front(&format::tilde(tab.repo.cwd()), 38)
            )
            .width(Length::Fill)
            .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(scale::M)
        .align_y(iced::Alignment::Center);
        list = list.push(
            button(line)
                .width(Length::Fill)
                .padding(t.pad(2.0, 6.0))
                .style(style::row_button(t, selected))
                .on_press(Message::Pick(i)),
        );
    }
    let header = row![
        widgets::window_title(t, &t.title("SWITCH WORKTREE"), accent),
        dim(t, format!("{} open", tabs.len())),
        space().width(Length::Fill),
        dim(
            t,
            "hold ⌃ · ⇥ next · ⇧⇥ back · let go to switch · esc cancel"
        ),
    ]
    .spacing(scale::S);
    // The empty last line of a terminal box.
    let foot = (!t.look.neutral_controls).then(|| mono(t, ""));
    container(column![header, list, foot].spacing(scale::S))
        .padding(t.window_pad())
        .width(Length::Fixed(t.cols(110)))
        .style(crate::theme::style::modal(t, accent))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn most_recently_used_comes_first_then_the_rest_in_tab_order() {
        let (a, b, c, d) = (RepoId::new(), RepoId::new(), RepoId::new(), RepoId::new());
        let mut mru = Mru::default();
        mru.touch(a);
        mru.touch(c);
        mru.touch(a);
        assert_eq!(mru.order(&[a, b, c, d]), [0, 2, 1, 3]);
        // A closed tab drops out.
        assert_eq!(mru.order(&[b, c]), [1, 0]);
    }

    #[test]
    fn first_press_goes_to_the_previous_tab_and_wraps() {
        assert_eq!(step(None, 3, false), 1);
        assert_eq!(step(Some(1), 3, false), 2);
        assert_eq!(step(Some(2), 3, false), 0);
        assert_eq!(step(None, 3, true), 2);
        assert_eq!(step(Some(0), 3, true), 2);
        assert_eq!(step(None, 0, false), 0);
    }
}
