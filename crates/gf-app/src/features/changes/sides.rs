//! What the two sides of a conflict are. git calls them ours and theirs,
//! but in a rebase `ours` is the branch rebased onto and `theirs` the
//! user's own commit: the names here say what each one is, in the words the
//! resolver uses.

use gf_core::model::ConflictKind;
use gf_git::{RepoState, Side};

use crate::repo_tab::Snapshot;
use crate::widgets::format::truncate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sides {
    /// Short names, for menus and file rows: `main`, `rebased so far`.
    labels: [String; 2],
    /// `Keep a.txt …`: `from main`, `as rebased so far`.
    keep: [String; 2],
    /// `The changes to it from …`.
    from: [String; 2],
}

const LABEL: usize = 32;

impl Sides {
    fn new(labels: [String; 2]) -> Self {
        Self {
            keep: labels.each_ref().map(|name| format!("from {name}")),
            from: labels.clone(),
            labels,
        }
    }

    pub fn of(snap: &Snapshot) -> Self {
        let head = &snap.status.head;
        let ours = head
            .branch
            .as_deref()
            .or_else(|| head.oid.as_ref().map(|oid| oid.short()))
            .unwrap_or("HEAD")
            .to_owned();
        let commit = snap.incoming.as_deref().and_then(|oid| oid.get(..7));
        let theirs = match &snap.state {
            RepoState::Rebasing { branch, .. } => {
                let (label, replayed) = match branch {
                    Some(b) => (
                        format!("replaying {b}"),
                        format!("the commit of {b} being replayed"),
                    ),
                    None => ("replayed commit".into(), "the commit being replayed".into()),
                };
                return Self {
                    labels: ["rebased so far".into(), label],
                    keep: ["as rebased so far".into(), format!("from {replayed}")],
                    from: ["what is rebased so far".into(), replayed],
                };
            }
            RepoState::Merging { message } => {
                message.as_deref().and_then(merged_name).map(str::to_owned)
            }
            RepoState::CherryPicking => commit.map(|c| format!("picked commit {c}")),
            RepoState::Reverting => commit.map(|c| format!("the revert of {c}")),
            RepoState::Clean | RepoState::Bisecting => None,
        };
        Self::new([ours, theirs.unwrap_or_else(|| "the incoming side".into())])
    }

    fn at(side: Side) -> usize {
        usize::from(side == Side::Theirs)
    }

    pub fn label(&self, side: Side) -> String {
        truncate(&self.labels[Self::at(side)], LABEL)
    }

    pub fn keep(&self, side: Side) -> &str {
        &self.keep[Self::at(side)]
    }

    /// What taking `side` whole gives up.
    pub fn left_out(&self, side: Side) -> String {
        let other = &self.from[1 - Self::at(side)];
        format!("The changes to it from {other} are left out.")
    }

    /// What happened to a conflicted file, for its row.
    pub fn describe(&self, kind: ConflictKind) -> String {
        let (what, side) = match kind {
            ConflictKind::BothModified => return "both modified".into(),
            ConflictKind::BothAdded => return "both added".into(),
            ConflictKind::BothDeleted => return "both deleted".into(),
            ConflictKind::AddedByUs => ("added", Side::Ours),
            ConflictKind::AddedByThem => ("added", Side::Theirs),
            ConflictKind::DeletedByUs => ("deleted", Side::Ours),
            ConflictKind::DeletedByThem => ("deleted", Side::Theirs),
        };
        format!("{what} · {}", self.label(side))
    }
}

/// Outside a repository (a menu opened without a snapshot).
impl Default for Sides {
    fn default() -> Self {
        Self::new(["ours".into(), "theirs".into()])
    }
}

/// `feature` from git's `Merge branch 'feature' into develop`. A branch
/// pulled by URL (`'main' of host:repo`) is no local name: it could read as
/// the branch merged into.
fn merged_name(message: &str) -> Option<&str> {
    let rest = ["branch", "remote-tracking branch", "tag", "commit"]
        .iter()
        .find_map(|kind| {
            message
                .strip_prefix("Merge ")?
                .strip_prefix(kind)?
                .strip_prefix(" '")
        })?;
    let (name, after) = rest.split_once('\'')?;
    (!name.is_empty() && !after.starts_with(" of ")).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_merged_name_comes_from_gits_own_message_only() {
        for (message, name) in [
            ("Merge branch 'feature'", Some("feature")),
            ("Merge branch 'a/b' into develop", Some("a/b")),
            (
                "Merge remote-tracking branch 'origin/main'",
                Some("origin/main"),
            ),
            ("Merge tag 'v1'", Some("v1")),
            ("Merge branch 'main' of github.com:a/b", None),
            ("Merge branches 'a' and 'b'", None),
            ("Bring in the 'new' parser", None),
        ] {
            assert_eq!(merged_name(message), name, "{message}");
        }
    }

    #[test]
    fn picks_and_reverts_name_the_commit() {
        let mut snap = Snapshot {
            state: RepoState::CherryPicking,
            incoming: Some("0123456789".into()),
            ..Snapshot::default()
        };
        snap.status.head.branch = Some("main".into());
        let sides = Sides::of(&snap);
        assert_eq!(sides.label(Side::Ours), "main");
        assert_eq!(sides.label(Side::Theirs), "picked commit 0123456");
        snap.state = RepoState::Reverting;
        assert_eq!(
            Sides::of(&snap).left_out(Side::Ours),
            "The changes to it from the revert of 0123456 are left out."
        );
        snap.state = RepoState::Clean;
        assert_eq!(
            Sides::of(&snap).describe(ConflictKind::DeletedByThem),
            "deleted · the incoming side"
        );
    }
}
