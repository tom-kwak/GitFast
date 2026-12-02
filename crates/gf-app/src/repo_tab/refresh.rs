//! Pending reads and the in-flight snapshot load for one repository tab.

use super::{Parts, Touched};

#[derive(Debug)]
pub(crate) struct Refresh {
    queued: Parts,
    touched: Touched,
    in_flight: Option<Touched>,
    manual_requested: bool,
    shared_refs_stale: bool,
}

pub(crate) struct CompletedRefresh {
    pub pending: Parts,
    pub touched: Touched,
    pub manually_refreshed: bool,
}

impl Refresh {
    pub(super) fn new() -> Self {
        Self {
            queued: Parts::RELOAD,
            touched: Touched::all(),
            in_flight: None,
            manual_requested: false,
            shared_refs_stale: false,
        }
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Accumulate work for the next load, including watcher events while a read runs.
    pub(crate) fn queue(&mut self, parts: Parts, touched: Touched) {
        self.queued |= parts;
        self.touched |= touched;
    }

    /// Reload everything and report completion after the queue drains.
    pub(crate) fn queue_manual(&mut self) {
        self.manual_requested = true;
        self.queue(Parts::RELOAD, Touched::all());
    }

    /// A sibling worktree changed the shared refs. Read them when shown.
    pub(crate) fn defer_shared_refs(&mut self) {
        self.shared_refs_stale = true;
    }

    /// Start at most one load per tab. Hidden tabs wait for file changes
    /// and read their own refs and config immediately for their tab label.
    pub(crate) fn begin_load(&mut self, active: bool) -> Option<Parts> {
        if active && std::mem::take(&mut self.shared_refs_stale) {
            self.queued.refs = true;
        }
        if self.is_loading()
            || self.queued.is_empty()
            || !(active || self.queued.refs || self.queued.config)
        {
            return None;
        }
        self.in_flight = Some(std::mem::take(&mut self.touched));
        Some(std::mem::take(&mut self.queued))
    }

    /// Report the paths from this load and leave newly queued work for the next one.
    pub(crate) fn finish_load(&mut self) -> CompletedRefresh {
        CompletedRefresh {
            pending: self.queued,
            touched: self.in_flight.take().unwrap_or_default(),
            manually_refreshed: self.queued.is_empty()
                && std::mem::take(&mut self.manual_requested),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn background_tabs_wait_for_file_changes_but_not_for_refs() {
        let mut refresh = Refresh::new();
        assert_eq!(refresh.begin_load(false), Some(Parts::RELOAD));
        let _ = refresh.finish_load();

        refresh.queue(Parts::STATUS, Touched::default());
        assert_eq!(refresh.begin_load(false), None, "a saved file waits");
        refresh.queue(
            Parts {
                refs: true,
                ..Parts::default()
            },
            Touched::default(),
        );
        assert_eq!(
            refresh.begin_load(false),
            Some(Parts {
                refs: true,
                ..Parts::STATUS
            })
        );
    }

    #[test]
    fn paths_queued_during_a_load_are_kept_for_the_next_load() {
        let mut refresh = Refresh::new();
        assert_eq!(refresh.begin_load(true), Some(Parts::RELOAD));
        let _ = refresh.finish_load();

        refresh.queue(Parts::STATUS, Touched::paths(&["first.txt".into()]));
        assert_eq!(refresh.begin_load(true), Some(Parts::STATUS));
        refresh.queue(Parts::STATUS, Touched::paths(&["second.txt".into()]));
        refresh.queue(Parts::HISTORY, Touched::paths(&["third.txt".into()]));
        assert_eq!(refresh.begin_load(true), None, "one load at a time");

        let first = refresh.finish_load();
        assert_eq!(first.pending, Parts::STATUS | Parts::HISTORY);
        assert!(first.touched.includes(Path::new("first.txt")));
        assert!(!first.touched.includes(Path::new("second.txt")));
        assert!(!first.touched.includes(Path::new("third.txt")));

        assert_eq!(
            refresh.begin_load(true),
            Some(Parts::STATUS | Parts::HISTORY)
        );
        let next = refresh.finish_load();
        assert!(next.pending.is_empty());
        assert!(!next.touched.includes(Path::new("first.txt")));
        assert!(next.touched.includes(Path::new("second.txt")));
        assert!(next.touched.includes(Path::new("third.txt")));
    }
}
