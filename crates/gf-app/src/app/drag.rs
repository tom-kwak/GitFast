//! Dragging a branch (refs panel) or a commit (history) onto the
//! checked-out branch: let go there and a menu offers what can be done
//! with it — merge or rebase for a branch, cherry-pick for a commit. Each
//! entry runs the same action as the branch's or commit's own menu, with
//! its confirmation.
//!
//! The row picked up reports the start (`widgets::drag`); from then on
//! the app follows the mouse with its own subscription (see
//! [`drag_event`]) until the button is let go, Esc is pressed or the
//! window loses focus.

use gf_core::model::Oid;
use iced::{Point, Task, event, keyboard, mouse, window};

use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{Entry, Menu};
use crate::features::history::CommitAction;
use crate::features::status_line::Flash;

/// What is being dragged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dragged {
    /// A branch, by its short name (`feature/x`, `origin/main`).
    Branch(String),
    Commit(Oid),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drag {
    pub what: Dragged,
    /// Over the checked-out branch.
    pub over: bool,
    /// Where the mouse is (window coordinates): the menu opens there.
    pub at: Point,
}

/// What the drag moved onto the checked-out branch, as the menu offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropped {
    Merge(String),
    Rebase(String),
    CherryPick(Oid),
}

/// While dragging: where the mouse goes, where it is let go, and what
/// ends the drag without a drop.
pub(super) fn drag_event(
    event: iced::Event,
    _status: event::Status,
    _id: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::DragMoved(position))
        }
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::DragReleased)
        }
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        })
        | iced::Event::Window(window::Event::Unfocused) => Some(Message::DragCancelled),
        _ => None,
    }
}

impl App {
    pub(super) fn start_drag(&mut self, what: Dragged) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        tab.sidebar.drop = Some(false);
        let current = self.current_branch();
        let name = match &what {
            Dragged::Branch(b) => format!("`{b}`"),
            Dragged::Commit(oid) => oid.short().to_owned(),
        };
        let doing = match &what {
            Dragged::Branch(_) => "merge or rebase",
            Dragged::Commit(_) => "cherry-pick",
        };
        self.flash = Some(Flash::sticky(format!(
            "drop {name} on ● {current} in the refs panel to {doing} · ⎋ cancels"
        )));
        self.drag = Some(Drag {
            what,
            over: false,
            at: self.pointer.last_press(),
        });
    }

    pub(super) fn drop_hover(&mut self, over: bool) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        drag.over = over;
        if let Some(tab) = self.active_tab_mut() {
            tab.sidebar.drop = Some(over);
        }
    }

    pub(super) fn drag_moved(&mut self, at: Point) {
        if let Some(drag) = self.drag.as_mut() {
            drag.at = at;
        }
    }

    /// Let go: over the checked-out branch, the menu of what to do there.
    pub(super) fn drag_released(&mut self) -> Task<Message> {
        let Some(drag) = self.end_drag() else {
            return Task::none();
        };
        if !drag.over {
            self.flash(NoteKind::Info, "not dropped on the checked-out branch");
            return Task::none();
        }
        // The "drop … on" hint has done its job.
        self.flash = None;
        let menu = drop_menu(&drag.what, &self.current_branch());
        self.menu_by_key = false;
        self.menu = Some(crate::features::context_menu::State::open(drag.at, menu));
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    pub(super) fn cancel_drag(&mut self) {
        if self.end_drag().is_some() {
            self.flash(NoteKind::Info, "drag cancelled");
        }
    }

    fn end_drag(&mut self) -> Option<Drag> {
        let drag = self.drag.take()?;
        for tab in &mut self.tabs {
            tab.sidebar.drop = None;
        }
        Some(drag)
    }

    pub(super) fn on_dropped(&mut self, dropped: Dropped) -> Task<Message> {
        match dropped {
            Dropped::Merge(branch) => self.ask_merge(branch),
            Dropped::Rebase(onto) => self.ask_rebase_onto(onto),
            Dropped::CherryPick(oid) => self.on_commit_action(CommitAction::CherryPick, oid),
        }
    }
}

/// The menu a drop on `current` opens.
fn drop_menu(what: &Dragged, current: &str) -> Menu<Message> {
    match what {
        Dragged::Branch(branch) => Menu {
            title: format!("{branch} → {current}"),
            entries: vec![
                Entry::item(
                    'm',
                    format!("merge {branch} into {current}"),
                    "bring its commits into the checked-out branch",
                    Message::Dropped(Dropped::Merge(branch.clone())),
                ),
                Entry::caution(
                    'e',
                    format!("rebase {current} onto {branch}"),
                    "replay the checked-out branch on top of it",
                    Message::Dropped(Dropped::Rebase(branch.clone())),
                ),
            ],
        },
        Dragged::Commit(oid) => Menu {
            title: format!("{} → {current}", oid.short()),
            entries: vec![Entry::item(
                'p',
                format!("cherry-pick {} onto {current}", oid.short()),
                "apply this commit on top as a new commit",
                Message::Dropped(Dropped::CherryPick(oid.clone())),
            )],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_offers_merge_and_rebase_and_a_commit_cherry_pick() {
        let branch = drop_menu(&Dragged::Branch("feature".into()), "main");
        assert_eq!(branch.title, "feature → main");
        assert_eq!(branch.entries.len(), 2);
        let oid: Oid = "a".repeat(40).parse().expect("oid");
        let commit = drop_menu(&Dragged::Commit(oid), "main");
        assert!(matches!(
            &commit.entries[..],
            [Entry::Item {
                on: Message::Dropped(Dropped::CherryPick(_)),
                ..
            }]
        ));
    }
}
