//! The main area's tabs that are opened (`+`) and closed, after History and
//! Working Tree: in the order they were opened, until the user drags them
//! into another. Whether one is open is each feature's own state; only the
//! order is kept here.

use super::RepoTab;
use crate::features::diff_view::Role;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenedTab {
    Requests,
    Files,
    Terminal,
}

impl OpenedTab {
    const ALL: [Self; 3] = [Self::Requests, Self::Files, Self::Terminal];
}

impl RepoTab {
    fn is_open(&self, tab: OpenedTab) -> bool {
        match tab {
            OpenedTab::Requests => self.requests_tab().is_some(),
            OpenedTab::Files => self.files.open,
            OpenedTab::Terminal => self.terminal.has_tab(),
        }
    }

    /// The opened tabs on screen, left to right.
    pub fn opened_tabs(&self) -> Vec<OpenedTab> {
        let known = self.opened_order.iter().copied();
        let new = OpenedTab::ALL
            .into_iter()
            .filter(|tab| !self.opened_order.contains(tab));
        known.chain(new).filter(|&tab| self.is_open(tab)).collect()
    }

    /// Notes which tabs were opened and closed. A tab is opened in many
    /// ways (a menu, a key, a link, an agent), so this follows the state
    /// after every message instead of each way telling it.
    pub fn settle_opened_tabs(&mut self) {
        self.opened_order = self.opened_tabs();
    }

    /// The opened tab in front, if it is not History or Working Tree.
    pub fn opened_in_front(&self) -> Option<OpenedTab> {
        if self.terminal.tab_selected() {
            Some(OpenedTab::Terminal)
        } else if self.files.shown {
            Some(OpenedTab::Files)
        } else {
            (self.code_view == Role::Request).then_some(OpenedTab::Requests)
        }
    }

    /// Moves `tab` to where `to` is; the ones between make room.
    pub fn move_opened_tab(&mut self, tab: OpenedTab, to: OpenedTab) {
        let mut order = self.opened_tabs();
        let at = |wanted| order.iter().position(|&t| t == wanted);
        // One may have been closed while it was dragged.
        if let (Some(from), Some(to)) = (at(tab), at(to)) {
            let tab = order.remove(from);
            order.insert(to, tab);
            self.opened_order = order;
        }
    }

    /// Moves the opened tab in front one place left or right.
    pub fn shift_opened_tab(&mut self, right: bool) {
        let order = self.opened_tabs();
        let Some(tab) = self.opened_in_front() else {
            return;
        };
        let Some(at) = order.iter().position(|&t| t == tab) else {
            return;
        };
        let to = if right {
            at.checked_add(1)
        } else {
            at.checked_sub(1)
        };
        if let Some(&to) = to.and_then(|to| order.get(to)) {
            self.move_opened_tab(tab, to);
        }
    }
}
