//! Ties the conflict resolver to the merge, rebase or pick it works on:
//! what closes it, and what of it must not reach the next stop.
//!
//! Snapshots tell what happened. gf's own operations say beforehand what
//! they are about to do ([`ConflictSession`]), since a snapshot can arrive
//! before their result.

use std::collections::HashMap;
use std::path::PathBuf;

use gf_core::model::Oid;
use gf_git::RepoState;
use iced::Task;

use super::{App, Message, NoteKind, RepoId};
use crate::features::conflict_view::State;
use crate::nav::Pane;
use crate::repo_tab::{RepoTab, Snapshot};
use crate::widgets::format;

/// One stop of an operation on conflicts. A rebase that goes on to its next
/// commit is at another stop, where the same path is another conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    operation: &'static str,
    step: Option<(u32, u32)>,
    /// The commit being applied.
    incoming: Option<String>,
    /// HEAD when the stop was first seen. A commit in a terminal moves it
    /// without leaving the stop, so [`Self::is`] leaves it out.
    head: Option<Oid>,
}

impl Stop {
    fn of(snap: &Snapshot) -> Option<Self> {
        let step = match snap.state {
            RepoState::Rebasing { progress, .. } => progress,
            _ => None,
        };
        Some(Self {
            operation: snap.state.operation()?,
            step,
            incoming: snap.incoming.clone(),
            head: snap.status.head.oid.clone(),
        })
    }

    fn is(&self, other: &Self) -> bool {
        (self.operation, self.step, &self.incoming)
            == (other.operation, other.step, &other.incoming)
    }
}

/// A `continue` pressed in the resolver, from this stop.
#[derive(Debug)]
pub enum Continuing {
    Running(Option<Stop>),
    /// It stopped on conflicts: the next snapshot says which.
    Stopped(Option<Stop>),
}

#[derive(Debug, Default)]
pub struct ConflictSession {
    /// What the open file, the drafts and the completed files belong to.
    stop: Option<Stop>,
    /// The file gf is staging now.
    pub staging: Option<PathBuf>,
    /// gf itself is ending (or skipping) this stop.
    leaving: Option<Stop>,
    pub continuing: Option<Continuing>,
    /// Unsaved work of an operation that ended elsewhere, given back when
    /// the same one starts again.
    pub set_aside: Option<(Stop, HashMap<PathBuf, State>)>,
}

impl ConflictSession {
    /// gf is about to end or skip the current stop.
    pub fn leave(&mut self) {
        self.leaving = self.stop.clone();
    }

    /// ... and could not.
    pub fn stay(&mut self) {
        self.leaving = None;
    }

    pub fn continue_from_resolver(&mut self) {
        self.continuing = Some(Continuing::Running(self.stop.clone()));
    }
}

/// What a snapshot means for the resolver, for the app to act on.
#[derive(Default)]
pub(super) struct Followed {
    pub task: Option<Task<Message>>,
    /// What to say, and whether it is about lost work.
    notice: Option<(String, bool)>,
    /// What was written by hand and is saved nowhere: kept in the log.
    typed: Vec<(PathBuf, String)>,
    /// The resolver closed.
    closed: bool,
    /// The conflict to open after a `continue` from the resolver.
    next: Option<PathBuf>,
}

/// `a.txt`, or `a.txt and 2 more`.
fn named(files: &HashMap<PathBuf, State>) -> String {
    let first = files.keys().min().map(|p| format::repo_path(p));
    let first = first.unwrap_or_default();
    match files.len() {
        0 | 1 => first,
        n => format!("{first} and {} more", n - 1),
    }
}

/// The text written by hand in `lost`, by file.
fn typed(lost: &HashMap<PathBuf, State>) -> Vec<(PathBuf, String)> {
    let mut typed: Vec<_> = lost
        .iter()
        .filter_map(|(path, state)| Some((path.clone(), state.typed()?)))
        .collect();
    typed.sort();
    typed
}

/// Takes the drafts (the open file's too when `open`), without those that
/// lose nothing: choices already staged.
fn unsaved(tab: &mut RepoTab, open: bool) -> HashMap<PathBuf, State> {
    let mut files = std::mem::take(&mut tab.conflict_drafts);
    if open && let Some(state) = tab.conflict.take() {
        files.insert(state.path.clone(), state);
    }
    files.retain(|_, state| state.has_draft());
    files
}

impl App {
    /// Brings the resolver of `tab` in line with `snap`, whose conflicts
    /// are already in `tab.conflict_files`. `reload`: the open file may
    /// have changed.
    pub(super) fn follow_operation(tab: &mut RepoTab, snap: &Snapshot, reload: bool) -> Followed {
        let mut out = Followed::default();
        let stop = Stop::of(snap);
        let same = match (&tab.conflict_session.stop, &stop) {
            (Some(a), Some(b)) => a.is(b),
            (None, None) => true,
            _ => false,
        };
        let left = if same {
            None
        } else {
            std::mem::replace(&mut tab.conflict_session.stop, stop.clone())
        };
        let read = snap.loaded.status;
        if let Some(left) = left {
            Self::leave_stop(tab, left, stop.as_ref(), &mut out);
        } else if read && stop.is_none() && tab.conflict_files.is_empty() {
            Self::settle_without_operation(tab, &mut out);
        } else if read
            && tab.conflict_session.continuing.is_none()
            && let Some(conflict) = &mut tab.conflict
        {
            if tab.conflict_files.contains(&conflict.path) {
                if reload {
                    out.task = Some(Self::load_conflict(tab, false));
                }
            } else if tab.conflict_session.staging.as_ref() != Some(&conflict.path) {
                conflict.resolved_outside_app();
            }
        }
        if let Some(stop) = &tab.conflict_session.stop
            && let Some((_, drafts)) = tab.conflict_session.set_aside.take_if(|(s, _)| s == stop)
        {
            tab.conflict_drafts.extend(drafts);
        }
        if let Some(Continuing::Stopped(from)) = &tab.conflict_session.continuing {
            let conflicts = tab.conflict_files.len() as u64;
            if let Some(stop) = &stop {
                if read && snap.loaded.refs && conflicts > 0 {
                    let on = from.as_ref().is_none_or(|from| !from.is(stop));
                    out.notice = Some((went_on(stop, on, conflicts), false));
                    out.next = tab.conflict_files.first().cloned();
                    tab.conflict_session.continuing = None;
                    // Staged and done with: not a draft to keep.
                    if tab.conflict.take().is_none() {
                        // Closed by the user in the meantime.
                        out.next = None;
                    }
                }
            } else {
                tab.conflict_session.continuing = None;
                out.closed = tab.conflict.take().is_some();
            }
        }
        out
    }

    /// The operation ended or went on to another commit: nothing of the
    /// stop `left` may show up in what comes next.
    fn leave_stop(tab: &mut RepoTab, left: Stop, now: Option<&Stop>, out: &mut Followed) {
        tab.conflict_completed.clear();
        // Its result decides what happens to the open file.
        let continuing = tab.conflict_session.continuing.is_some();
        let leaving = tab.conflict_session.leaving.take();
        let by_gf = continuing || leaving.is_some_and(|stop| stop.is(&left));
        let open = tab
            .conflict
            .as_ref()
            .filter(|_| !continuing)
            .map(|conflict| conflict.path.clone());
        let lost = unsaved(tab, !continuing);
        out.typed = typed(&lost);
        if !by_gf && (open.is_some() || !lost.is_empty()) {
            let operation = left.operation;
            let mut text = if now.is_some() {
                format!("the {operation} moved on outside the resolver")
            } else {
                format!("the {operation} is over: finished or aborted outside the resolver")
            };
            if !lost.is_empty() {
                text = if now.is_some() {
                    format!("{text}; unsaved work in {} was left out", named(&lost))
                } else if operation == "merge" {
                    format!(
                        "the merge is over; unsaved work in {} comes back if you start the same merge again",
                        named(&lost)
                    )
                } else {
                    format!(
                        "the {operation} is over; unsaved work in {} was left out",
                        named(&lost)
                    )
                };
            }
            out.notice = Some((text, !lost.is_empty()));
        }
        if !by_gf && !lost.is_empty() {
            tab.conflict_session.set_aside = Some((left, lost));
        }
        let Some(path) = open else { return };
        if now.is_some() && tab.conflict_files.contains(&path) {
            // The same path is a new conflict at this stop.
            tab.conflict = Some(State::loading(path));
            out.task = Some(Self::load_conflict(tab, false));
        } else {
            out.closed = true;
        }
    }

    /// No conflict is left and none belongs to an operation (a stash that
    /// was popped). A file staged here stays open: it says so, and ⌘Z
    /// takes it back.
    fn settle_without_operation(tab: &mut RepoTab, out: &mut Followed) {
        if tab.conflict_session.staging.is_some() || tab.undo_busy {
            return;
        }
        tab.conflict_completed.clear();
        let open = tab
            .conflict
            .as_ref()
            .filter(|conflict| !conflict.is_resolved())
            .map(|conflict| conflict.path.clone());
        let lost = unsaved(tab, open.is_some());
        out.typed = typed(&lost);
        let text = match &open {
            Some(path) => format!(
                "{} is no longer in conflict: settled outside the resolver",
                format::repo_path(path)
            ),
            None => "no conflicts are left".to_owned(),
        };
        out.closed = open.is_some();
        if !lost.is_empty() {
            let text = format!("{text}; unsaved work in {} was left out", named(&lost));
            out.notice = Some((text, true));
        } else if open.is_some() {
            out.notice = Some((text, false));
        }
    }

    /// Says what [`Self::follow_operation`] found, and opens the next file.
    pub(super) fn after_following(&mut self, id: &RepoId, followed: Followed) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == *id);
        let kept = !followed.typed.is_empty();
        for (path, text) in followed.typed {
            let path = format::repo_path(&path);
            self.log.keep_text(
                format!("what you wrote in {path} before its conflict was gone"),
                text,
            );
        }
        if let Some((mut text, lost)) = followed.notice {
            if kept {
                text.push_str(" · what you wrote is in the command log");
            }
            // Lost work is not said in passing: it stays until dismissed,
            // and in the log.
            let kind = if lost {
                self.log.note(NoteKind::Info, text.clone(), Vec::new());
                NoteKind::Error
            } else {
                NoteKind::Info
            };
            if active {
                self.flash(kind, text);
            }
        }
        if !active {
            return Task::none();
        }
        if followed.closed && self.focus == Pane::Diff && !self.terminal_focused {
            self.focus_pane(Pane::Changes);
        }
        match followed.next {
            Some(path) => self.update(Message::Changes(crate::features::changes::Message::Select(
                path,
                crate::features::changes::Group::Conflicts,
            ))),
            None => Task::none(),
        }
    }
}

/// What a `continue` that met conflicts says: `on`, those of another commit.
fn went_on(stop: &Stop, on: bool, conflicts: u64) -> String {
    let files = format::count(conflicts, "file");
    let operation = stop.operation;
    match (on, stop.step) {
        (true, Some((n, total))) => {
            format!("the {operation} went on to commit {n} of {total}: {files} in conflict")
        }
        (true, None) => {
            format!("the {operation} went on to the next commit: {files} in conflict")
        }
        (false, _) => format!("the {operation} cannot go on yet: {files} still in conflict"),
    }
}
