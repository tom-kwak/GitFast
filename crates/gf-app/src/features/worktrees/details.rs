//! What hovering a card explains, in the same order for every card: what
//! the tree is up to in a sentence, one labeled row per subject, then what
//! can be done from here.
//!
//! ```text
//! feature/payment
//! Uncommitted: it has changes that are not committed yet
//!
//! Changes      2 staged · 1 untracked
//! Merges into  main
//!              4 commits not merged into it yet
//!              it has 2 commits this branch lacks
//! Remote       origin/feature/payment
//!              1 commit to push
//! Last commit  Fix rounding in totals
//!              a1b2c3d · 3h ago
//! Folder       ~/work/shop-worktrees/payment
//!
//! c compare · u update from main
//! click to open in a new tab · right-click for all actions
//! ```

use std::time::SystemTime;

use iced::widget::text::Wrapping;
use iced::widget::{Column, column, container, row};
use iced::{Element, Length};

use super::{Action, Card, Message, Part, Phase, State, commit_age, part_color, phase, recap};
use crate::theme::Tokens;
use crate::widgets::{colored, format};

/// Width of the labels, in characters of the text's size.
const LABEL_COLS: f32 = 16.0;
/// The widest it gets, in the same characters; longer lines wrap.
const MAX_COLS: f32 = 70.0;

/// One subject: its label and what there is to say, the main thing first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) label: &'static str,
    pub(super) lines: Vec<(String, Part)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Details {
    pub(super) name: (String, Part),
    /// What the tree is up to, in sentences.
    pub(super) summary: Vec<(String, Part)>,
    pub(super) rows: Vec<Row>,
    /// What can be done: keys (only on the selected card, the one they act
    /// on), then the mouse.
    pub(super) actions: Vec<String>,
}

impl State {
    pub(super) fn details(&self, c: &Card, now: SystemTime) -> Details {
        let base = c.status.as_ref().and_then(|s| s.base.as_deref());
        let mut summary = Vec::new();
        match phase(c, now) {
            Some(p) => summary.push((
                p.sentence(base.or(self.base.as_deref()).unwrap_or("the base")),
                match p {
                    Phase::Missing | Phase::Error | Phase::Conflict => Part::Bad,
                    _ => Part::Strong,
                },
            )),
            None => summary.push(("Reading its status…".into(), Part::Dim)),
        }
        if c.is_base {
            summary.push((
                "Other worktrees here merge into this branch".into(),
                Part::Dim,
            ));
        }
        if c.tree.locked {
            summary.push((
                "Locked: it can't be removed until unlocked".into(),
                Part::Warn,
            ));
        }
        Details {
            name: (c.name(), Part::Base),
            summary,
            rows: self.rows(c, now),
            actions: self.actions(c),
        }
    }

    fn rows(&self, c: &Card, now: SystemTime) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut add = |label, lines: Vec<(String, Part)>| rows.push(Row { label, lines });
        if let Some(e) = &c.error {
            add("Error", vec![(format::truncate(e, 200), Part::Bad)]);
        }
        // Of a tree whose folder is gone, what was last read is no longer so.
        if let Some(s) = c.status.as_ref().filter(|_| c.readable()) {
            let counts: Vec<String> = [
                (s.conflicts, "in conflict"),
                (s.staged, "staged"),
                (s.unstaged, "unstaged"),
                (s.untracked, "untracked"),
            ]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| format!("{n} {what}"))
            .collect();
            add(
                "Changes",
                vec![if counts.is_empty() {
                    ("none".into(), Part::Dim)
                } else {
                    (counts.join(" · "), Part::Strong)
                }],
            );
            if let Some(o) = &c.overlap {
                // Its first line says what the label does.
                let lines: Vec<&str> = o.tip.lines().skip(1).collect();
                let last = lines.len().saturating_sub(1);
                add(
                    "Also changed in",
                    lines
                        .into_iter()
                        .enumerate()
                        .map(|(i, l)| {
                            let part = if i == last { Part::Warn } else { Part::Strong };
                            (l.to_owned(), part)
                        })
                        .collect(),
                );
            }
            // The default base itself goes nowhere.
            if c.tree.branch.is_none() || c.tree.branch != self.base {
                add("Merges into", base_lines(s));
            }
            // A detached tree has no branch to push.
            if c.tree.branch.is_some() {
                add("Remote", remote_lines(s));
            }
            if let Some(lc) = &s.last_commit {
                let id = lc.id.short();
                add(
                    "Last commit",
                    vec![
                        (format::truncate(&lc.subject, 120), Part::Strong),
                        (
                            match commit_age(lc.time, now).as_deref() {
                                None => id.to_string(),
                                Some("now") => format!("{id} · just now"),
                                Some(age) => format!("{id} · {age} ago"),
                            },
                            Part::Dim,
                        ),
                    ],
                );
            }
        }
        if let Some(row) = self.last_session(c).and_then(recap::last_session) {
            rows.push(row);
        }
        rows.push(Row {
            label: "Folder",
            lines: vec![(format::tilde(&c.tree.path), Part::Strong)],
        });
        rows
    }

    fn actions(&self, c: &Card) -> Vec<String> {
        if c.removing {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if self.selected.as_ref() == Some(&c.tree.path) {
            let base = c.status.as_ref().and_then(|s| s.base.as_deref());
            let unsure = c
                .status
                .as_ref()
                .is_some_and(|s| s.base.is_none() || s.base_guessed);
            let base = base.unwrap_or("the base");
            let keys: Vec<String> = [
                (true, Action::Compare, "c compare".to_owned()),
                (true, Action::Update, format!("u update from {base}")),
                (true, Action::Merge, format!("m merge into {base}")),
                (unsure, Action::SetBase, "b set the base".to_owned()),
                (
                    self.last_session(c).is_some(),
                    Action::Sessions,
                    "r continue a session".to_owned(),
                ),
                (true, Action::Unlock, "l unlock".to_owned()),
                (c.finished(), Action::Remove, "d remove".to_owned()),
                (c.tree.prunable, Action::Remove, "d prune".to_owned()),
            ]
            .into_iter()
            .filter(|(wanted, action, _)| *wanted && self.output_for(*action).is_some())
            .map(|(.., label)| label)
            .collect();
            if !keys.is_empty() {
                lines.push(keys.join(" · "));
            }
        }
        let click = if c.current {
            "open in this tab"
        } else if c.in_tab {
            "click to switch to its tab"
        } else if c.readable() {
            "click to open in a new tab"
        } else {
            "click to select"
        };
        lines.push(format!("{click} · right-click for all actions"));
        lines
    }
}

/// The branch the work goes into and what is left between the two.
fn base_lines(s: &gf_git::WorktreeStatus) -> Vec<(String, Part)> {
    let Some(base) = &s.base else {
        return vec![("no base set".into(), Part::Dim)];
    };
    let mut lines = vec![if s.base_guessed {
        (format!("{base} (a guess)"), Part::Strong)
    } else {
        (base.clone(), Part::Strong)
    }];
    let mut say = |line: String| lines.push((line, Part::Dim));
    if s.squashed {
        say("its changes are already in it (squash or rebase merge)".into());
    } else if s.merged() {
        say("all merged".into());
    } else {
        if s.ahead_of_base > 0 {
            say(format!(
                "{} not merged into it yet",
                format::count(s.ahead_of_base, "commit")
            ));
        }
        if s.behind_base > 0 {
            say(format!(
                "it has {} this branch lacks",
                format::count(s.behind_base, "commit")
            ));
        }
        if s.ahead_of_base == 0 && s.behind_base == 0 {
            say("up to date".into());
        }
    }
    lines
}

/// The upstream and what is left to push and pull.
fn remote_lines(s: &gf_git::WorktreeStatus) -> Vec<(String, Part)> {
    let Some(up) = &s.upstream else {
        return vec![("no upstream branch".into(), Part::Dim)];
    };
    let mut lines = vec![(up.clone(), Part::Strong)];
    if s.upstream_gone {
        let why = "not found: never pushed, or deleted there";
        lines.push((why.into(), Part::Dim));
        return lines;
    }
    if s.ahead > 0 {
        lines.push((
            format!("{} to push", format::count(s.ahead, "commit")),
            Part::Dim,
        ));
    }
    if s.behind > 0 {
        lines.push((
            format!("{} to pull", format::count(s.behind, "commit")),
            Part::Dim,
        ));
    }
    if lines.len() == 1 {
        lines.push(("in sync".into(), Part::Dim));
    }
    lines
}

impl Details {
    pub(super) fn view<'a>(self, t: &'a Tokens) -> Element<'a, Message> {
        let col = t.char_width() * t.small() / t.font_size;
        // Agents write some of it: a raw separator can panic the renderer.
        let say = |s: String, part| {
            let lines: Vec<_> = s.lines().map(format::code_text).collect();
            let s = lines.join("\n");
            colored(t, s, part_color(t, part))
                .size(t.small())
                .wrapping(Wrapping::WordOrGlyph)
        };
        let lines = |lines: Vec<(String, Part)>| {
            Column::with_children(lines.into_iter().map(|(s, part)| say(s, part).into()))
                .spacing(t.gap(1.0))
        };
        let rows = self.rows.into_iter().map(|r| {
            row![
                say(r.label.into(), Part::Dim).width(Length::Fixed(LABEL_COLS * col)),
                lines(r.lines),
            ]
            .into()
        });
        let actions = self.actions.into_iter().map(|s| (s, Part::Dim)).collect();
        container(
            column![
                column![
                    colored(t, self.name.0, part_color(t, self.name.1))
                        .wrapping(Wrapping::WordOrGlyph),
                    lines(self.summary),
                ]
                .spacing(t.gap(2.0)),
                Column::with_children(rows).spacing(t.gap(3.0)),
                lines(actions),
            ]
            .spacing(t.gap(8.0)),
        )
        .max_width(MAX_COLS * col)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{loaded, state, status};
    use super::*;

    /// The renderer panics on a line whose paragraphs differ in direction.
    #[test]
    fn text_an_agent_wrote_draws_whatever_is_in_it() {
        let t = crate::theme::preset("dark");
        for sep in ['\u{1c}', '\u{1e}', '\u{85}', '\u{2029}'] {
            let text = format!("שלום{sep}hello");
            let line = |part| vec![(text.clone(), part)];
            let details = Details {
                name: ("Claude Code".into(), Part::Strong),
                summary: line(Part::Dim),
                rows: vec![Row {
                    label: "Answer",
                    lines: line(Part::Strong),
                }],
                actions: Vec::new(),
            };
            let _ = iced_test::simulator(details.view(&t));
            for part in [Part::Strong, Part::Base, Part::Warn] {
                let _ = iced_test::simulator(super::super::part_text(&t, text.clone(), part));
            }
        }
    }

    #[test]
    fn a_message_of_several_lines_keeps_them() {
        let t = crate::theme::preset("dark");
        let details = Details {
            name: ("a".into(), Part::Base),
            summary: vec![("fatal: x\nhint: y".into(), Part::Bad)],
            rows: Vec::new(),
            actions: Vec::new(),
        };
        let mut ui = iced_test::simulator(details.view(&t));
        assert!(ui.find("fatal: x\nhint: y").is_ok());
    }

    /// The rows as `label: line | line`.
    fn rows(s: &State, i: usize) -> Vec<String> {
        s.details(&s.cards()[i], SystemTime::now())
            .rows
            .into_iter()
            .map(|r| {
                let lines: Vec<_> = r.lines.into_iter().map(|(l, _)| l).collect();
                format!("{}: {}", r.label, lines.join(" | "))
            })
            .collect()
    }

    fn has(rows: &[String], row: &str) -> bool {
        rows.iter().any(|r| r == row)
    }

    #[test]
    fn each_subject_has_a_row_that_leaves_zeros_out() {
        let mut s = state();
        assert_eq!(rows(&s, 1).len(), 1, "only the folder while loading");
        let mut st = status(1);
        loaded(&mut s, vec![("/a", st.clone())]);
        let clean = rows(&s, 1);
        assert!(has(&clean, "Changes: none"), "{clean:?}");
        assert!(has(&clean, "Merges into: no base set"), "{clean:?}");
        assert!(has(&clean, "Remote: no upstream branch"), "{clean:?}");

        st.staged = 2;
        st.untracked = 1;
        st.base = Some("main".into());
        st.base_guessed = true;
        st.ahead_of_base = 4;
        st.behind_base = 1;
        st.upstream = Some("origin/a".into());
        st.ahead = 1;
        loaded(&mut s, vec![("/a", st.clone())]);
        let busy = rows(&s, 1);
        assert!(has(&busy, "Changes: 2 staged · 1 untracked"), "{busy:?}");
        assert!(
            has(
                &busy,
                "Merges into: main (a guess) | 4 commits not merged into it yet \
                 | it has 1 commit this branch lacks"
            ),
            "{busy:?}"
        );
        assert!(
            has(&busy, "Remote: origin/a | 1 commit to push"),
            "{busy:?}"
        );

        st.ahead_of_base = 0;
        st.work_in_base = true;
        st.base_guessed = false;
        st.ahead = 0;
        loaded(&mut s, vec![("/a", st.clone())]);
        let merged = rows(&s, 1);
        assert!(has(&merged, "Merges into: main | all merged"), "{merged:?}");
        assert!(has(&merged, "Remote: origin/a | in sync"), "{merged:?}");

        st.upstream_gone = true;
        loaded(&mut s, vec![("/a", st)]);
        let gone = rows(&s, 1);
        let says = "Remote: origin/a | not found: never pushed, or deleted there";
        assert!(has(&gone, says), "{gone:?}");
    }

    #[test]
    fn keys_show_only_on_the_card_they_act_on() {
        let mut s = state();
        let mut st = status(1);
        st.base = Some("main".into());
        st.behind_base = 2;
        loaded(&mut s, vec![("/a", st)]);
        let actions = |s: &State| s.details(&s.cards()[1], SystemTime::now()).actions;
        s.selected = None;
        assert_eq!(
            actions(&s),
            ["click to open in a new tab · right-click for all actions"]
        );
        s.selected = Some("/a".into());
        assert_eq!(actions(&s)[0], "u update from main");
    }
}
