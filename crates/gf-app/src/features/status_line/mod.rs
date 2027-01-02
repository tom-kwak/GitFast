//! Bottom status line (tmux/powerline style), kept short on purpose:
//!
//! - left: the branch and what changed, the state you glance at;
//! - right: one activity slot (a clone, a switch, or the latest result,
//!   with its undo button), then the agents, the command log's
//!   toggle and refresh.
//!
//! Everything else lives where it is used: upstream and ahead/behind on the
//! toolbar's pull/push buttons (and in the branch tooltip), the file lists
//! in the changes panel, the key hints in `?` help. A result goes away by
//! itself after [`FLASH_SHOWN`]; an error stays until Esc or a click.

use crate::theme::space as scale;
use std::time::{Duration, Instant};

use gf_core::model::{HeadInfo, StatusEntry};
use iced::widget::text::Wrapping;
use iced::widget::{Row, button, container, row, space};
use iced::{Alignment, Element, Length, Padding};

use crate::features::command_log::NoteKind;
use crate::features::worktrees::{AgentState, agent_color, agent_glyph};
use crate::repo_tab::RepoTab;
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, mono};

/// How long a result stays in the status line. Errors stay until
/// dismissed.
pub const FLASH_SHOWN: Duration = Duration::from_secs(5);

/// Fewest characters a cut flash keeps; below that it is not worth showing.
const FLASH_MIN_CHARS: usize = 12;

/// Columns of a running activity's `[ cancel Esc ]` and the gap before it.
const CANCEL_COLS: usize = 16;

/// Longest branch name shown before it is cut (whole on hover).
const BRANCH_CHARS: usize = 32;

/// Short-lived result shown in the status line after an action.
#[derive(Debug, Clone)]
pub struct Flash {
    pub kind: NoteKind,
    pub text: String,
    /// The button beside the text: undo what just ran, or redo what was
    /// just undone.
    pub offer: Option<Offer>,
    /// When it goes away by itself; `None` stays until Esc, a click, or
    /// the next result.
    pub until: Option<Instant>,
}

impl Flash {
    /// A result: information goes away after [`FLASH_SHOWN`], an error
    /// stays until dismissed.
    pub fn new(kind: NoteKind, text: String, offer: Option<Offer>, now: Instant) -> Self {
        Self {
            kind,
            text,
            offer,
            until: (kind == NoteKind::Info).then(|| now + FLASH_SHOWN),
        }
    }

    /// A hint that stays while it applies (a drag in progress).
    pub fn sticky(text: String) -> Self {
        Self {
            kind: NoteKind::Info,
            text,
            offer: None,
            until: None,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now >= until)
    }
}

/// What the button beside a result does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    Undo,
    Redo,
}

/// Work running in the background that is not tied to a tab (a clone):
/// what it is doing, with a cancel button.
#[derive(Debug, Clone)]
pub struct Running<M> {
    pub text: String,
    pub on_cancel: M,
}

/// The undo / redo buttons a result can offer: what the next undo and redo
/// would do (`None` when there is nothing left to offer).
#[derive(Debug, Clone)]
pub struct UndoBar<M> {
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub on_undo: M,
    pub on_redo: M,
    /// Opens the undo history.
    pub on_list: M,
}

/// The buttons at the right end: the agents, the command log (out of sight
/// until asked for), and refresh at the very end. The shells have none:
/// they have their own tab, `+` and a key.
#[derive(Debug, Clone)]
pub struct Panels<M> {
    /// Shows or hides the command log (and the prompt with it).
    pub on_log: M,
    pub log_open: bool,
    /// The agents in gf's shells, or an offer to connect one; `None` when
    /// there is nothing to say.
    pub agent: Option<AgentButton<M>>,
    /// Reloads the repository: for when the file watcher missed a change
    /// or could not start.
    pub on_refresh: M,
}

/// The button that tells how the agents in gf's shells are doing: it shows
/// the shell of the only one, or the list of several.
#[derive(Debug, Clone)]
pub struct AgentButton<M> {
    /// How the agent it names does; `None` (`✦`) when it names none.
    pub state: Option<AgentState>,
    /// The key of the agent it names, whose mark goes before the label;
    /// `None` when it names none (the offer to connect).
    pub logo: Option<&'static str>,
    pub label: String,
    /// What that agent used. All the numbers are in `hint`.
    pub used: Option<widgets::Used>,
    /// Pressing it opens a list: a `▾` says so.
    pub list: bool,
    pub hint: String,
    pub on: M,
}

/// How wide the gauge in the agent button is.
const GAUGE_COLS: usize = 6;

/// A newer gf: out, downloading, or installed and waiting for a restart.
#[derive(Debug, Clone)]
pub struct UpdateButton<M> {
    pub label: String,
    pub hint: String,
    pub tone: UpdateTone,
    /// `None` while it downloads (nothing to press).
    pub on: Option<M>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateTone {
    Available,
    Working,
    Ready,
}

/// What pressing parts of the line does.
#[derive(Debug, Clone)]
pub struct Actions<M> {
    /// The change count: opens the working tree; `None` while it is open.
    pub on_changes: Option<M>,
    /// An error result: dismissed, and the log shown for the details.
    pub on_flash: M,
}

/// The working tree in numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changes {
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicts: usize,
}

impl Changes {
    pub fn count(entries: &[StatusEntry]) -> Self {
        let mut c = Self::default();
        for e in entries {
            match e {
                StatusEntry::Conflicted { .. } => c.conflicts += 1,
                StatusEntry::Untracked { .. } => c.untracked += 1,
                StatusEntry::Ignored { .. } => {}
                StatusEntry::Changed { .. } => {
                    // Staged and modified both is one changed file.
                    if e.is_staged() {
                        c.staged += 1;
                    }
                    if e.has_unstaged_changes() {
                        c.modified += 1;
                    }
                }
            }
        }
        c
    }

    /// `3 changes` (or `✓ clean`): the files in the list, each counted once
    /// even when it is both staged and modified.
    fn label(&self, files: usize) -> String {
        match files {
            0 => "✓ clean".into(),
            1 => "1 change".into(),
            n => format!("{n} changes"),
        }
    }

    /// The breakdown, for the tooltip, and what a press does.
    fn breakdown(&self) -> String {
        format!("{} — open the working tree", self.breakdown_only())
    }

    /// `1 staged · 2 modified · 1 untracked`.
    fn breakdown_only(&self) -> String {
        let parts: Vec<String> = [
            (self.staged, "staged"),
            (self.modified, "modified"),
            (self.untracked, "untracked"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        parts.join(" · ")
    }
}

/// Files listed as changed (conflicts are counted on their own).
fn changed_files(entries: &[StatusEntry]) -> usize {
    entries
        .iter()
        .filter(|e| {
            matches!(
                e,
                StatusEntry::Changed { .. } | StatusEntry::Untracked { .. }
            )
        })
        .count()
}

/// `tracks origin/main · ↑1 ahead · ↓2 behind`, for the branch tooltip.
fn upstream_hint(head: &HeadInfo) -> String {
    let Some(up) = &head.upstream else {
        return "no upstream: push to publish it".into();
    };
    if head.upstream_gone {
        return format!("{up} not found: push to publish it");
    }
    let mut hint = format!("tracks {up}");
    match (head.ahead, head.behind) {
        (0, 0) => hint.push_str(" · up to date"),
        (ahead, behind) => {
            if ahead > 0 {
                hint.push_str(&format!(" · ↑{ahead} to push"));
            }
            if behind > 0 {
                hint.push_str(&format!(" · ↓{behind} to pull"));
            }
        }
    }
    hint
}

/// Characters left for the flash once everything else on the line has its
/// place; `None` when even [`FLASH_MIN_CHARS`] do not fit.
fn flash_room(line_cols: usize, used_cols: usize) -> Option<usize> {
    line_cols
        .checked_sub(used_cols)
        .filter(|&n| n >= FLASH_MIN_CHARS)
}

/// Room around a toggle's label at the right end of the line.
fn control_padding(t: &Tokens) -> Padding {
    t.pad(1.0, 4.0)
}

/// Columns a piece of text takes.
fn cols(s: &str) -> usize {
    s.chars().count()
}

#[allow(clippy::too_many_arguments)]
pub fn view<'a, M: Clone + 'a>(
    t: &'a Tokens,
    width: f32,
    tab: Option<&'a RepoTab>,
    busy: Option<(&'static str, Option<&str>)>,
    running: Option<Running<M>>,
    flash: Option<&'a Flash>,
    undo: Option<UndoBar<M>>,
    panels: Option<Panels<M>>,
    update: Option<UpdateButton<M>>,
    actions: Actions<M>,
) -> Element<'a, M> {
    let mut left = Row::new()
        .spacing(scale::M)
        .align_y(iced::Alignment::Center);
    // Columns taken, to know how much of the flash fits.
    let mut used = 0;

    match tab {
        None => {
            left = left.push(dim(t, "no repository"));
            used += 13;
        }
        Some(tab) => {
            if let Some(err) = &tab.error {
                let short = widgets::format::truncate(err, 48);
                used += cols(&short) + 2;
                left = left.push(widgets::tip_top(
                    t,
                    colored(t, format!("⚠ {short}"), t.error()).wrapping(Wrapping::None),
                    err.clone(),
                ));
            }
            if let Some(snap) = &tab.snapshot {
                let head = &snap.status.head;
                let branch = tab.head_label().unwrap_or_default();
                let short = widgets::format::truncate(&branch, BRANCH_CHARS);
                used += cols(&short) + 2;
                let hint = if short == branch {
                    upstream_hint(head)
                } else {
                    format!("{branch}\n{}", upstream_hint(head))
                };
                left = left.push(widgets::tip_top(
                    t,
                    widgets::status_item(t, "⎇", short, t.branch()),
                    hint,
                ));

                let changes = Changes::count(&snap.status.entries);
                if changes.conflicts > 0 {
                    let label = match changes.conflicts {
                        1 => "✗ 1 conflict".to_owned(),
                        n => format!("✗ {n} conflicts"),
                    };
                    used += cols(&label) + 3;
                    left = left
                        .push(widgets::separator(t))
                        .push(colored(t, label, t.error()).wrapping(Wrapping::None));
                }
                let files = changed_files(&snap.status.entries);
                // With conflicts and nothing else changed it is not clean.
                if files > 0 || changes.conflicts == 0 {
                    let label = changes.label(files);
                    used += cols(&label) + 3;
                    left = left.push(widgets::separator(t));
                    left = left.push(match (files, actions.on_changes) {
                        (0, _) => colored(t, label, t.success())
                            .wrapping(Wrapping::None)
                            .into(),
                        (_, Some(on)) => widgets::tip_top(
                            t,
                            button(mono(t, label).color(t.fg).wrapping(Wrapping::None))
                                .padding(0)
                                .style(style::glyph_button(t, t.fg))
                                .on_press(on),
                            changes.breakdown(),
                        ),
                        // The working tree is open already: just the numbers.
                        (_, None) => {
                            let label = mono(t, label).color(t.fg).wrapping(Wrapping::None);
                            widgets::tip_top(t, label, changes.breakdown_only())
                        }
                    });
                }
            }
        }
    }

    // The activity: its text takes what is left of the line and is cut
    // there; its buttons and the controls at the end keep their room.
    let mut slot: Element<'a, M> = space().into();
    let mut buttons = Row::new()
        .spacing(scale::M)
        .align_y(iced::Alignment::Center);
    let mut controls = Row::new()
        .spacing(scale::M)
        .align_y(iced::Alignment::Center);

    let toggle = |label: &'static str, lit: bool, key: &str, on: M, what: &str| {
        widgets::tip_top(
            t,
            button(widgets::label(t, label, if lit { t.fg } else { t.dim }))
                .padding(control_padding(t))
                .style(style::mode_toggle(t, lit))
                .on_press(on),
            format!("{} {what}  {key}", if lit { "hide" } else { "show" }),
        )
    };
    if let Some(update) = &update {
        used += cols(&update.label) + 4;
    }
    if let Some(panels) = &panels {
        used += 12;
        if let Some(agent) = &panels.agent {
            used += cols(&agent.label) + 4 + if agent.logo.is_some() { 2 } else { 0 };
            used += if agent.list { 2 } else { 0 };
            used += agent
                .used
                .map_or(0, |used| widgets::used_cols(GAUGE_COLS, used) + 1);
        }
    }

    let line_cols = (width / t.char_width()).max(0.0) as usize;
    // One activity at a time, the most pressing first.
    if let Some(r) = running {
        used += CANCEL_COLS;
        if let Some(room) = flash_room(line_cols, used) {
            let text = widgets::format::truncate(&r.text, room.min(70));
            slot = colored(t, text, t.warning())
                .wrapping(Wrapping::None)
                .into();
        }
        buttons = buttons.push(widgets::inline_button_maybe(
            t,
            "cancel",
            Some("Esc"),
            t.accent(),
            Some(r.on_cancel),
        ));
    } else if let Some((frame, target)) = busy {
        let text = target.map_or_else(
            || format!("{frame} working"),
            |target| {
                format!(
                    "{frame} Switching to {}…",
                    widgets::format::truncate(target, 32)
                )
            },
        );
        slot = colored(t, text, t.warning())
            .wrapping(Wrapping::None)
            .into();
    } else if let Some(f) = flash {
        let offer = f.offer.zip(undo).and_then(|(offer, bar)| {
            let (label, glyph, key, on) = match offer {
                Offer::Undo => (bar.undo?, "↶ undo", "⌘Z", bar.on_undo),
                Offer::Redo => (bar.redo?, "↷ redo", "⌘⇧Z", bar.on_redo),
            };
            Some((offer, label, glyph, key, on, bar.on_list))
        });
        if let Some((_, _, glyph, key, ..)) = &offer {
            // `[ ↶ undo ⌘Z ]` and `[ ▾ ]`, the keys as this platform
            // writes them.
            used += cols(glyph) + cols(&crate::platform::keys::local((*key).into())) + 12;
        }
        if let Some(room) = flash_room(line_cols, used) {
            let color = match f.kind {
                NoteKind::Info => t.success(),
                NoteKind::Error => t.error(),
            };
            // One line, always: a wrapped flash would make the bar taller
            // and move every button above it while the user aims at one.
            let line = colored(t, widgets::format::truncate(&f.text, room), color)
                .wrapping(Wrapping::None);
            let cut = cols(&f.text) > room;
            slot = match f.kind {
                // An error says the rest in the log: a click shows it.
                NoteKind::Error => widgets::tip_top(
                    t,
                    button(line)
                        .padding(0)
                        .style(style::glyph_button(t, color))
                        .on_press(actions.on_flash),
                    if cut {
                        format!("{}\nclick for the log · Esc dismisses", f.text)
                    } else {
                        "click for the log · Esc dismisses".into()
                    },
                ),
                NoteKind::Info if cut => widgets::tip_top(t, line, f.text.clone()),
                NoteKind::Info => line.into(),
            };
        }
        if let Some((offer, label, glyph, key, on, on_list)) = offer {
            let verb = match offer {
                Offer::Undo => "undo",
                Offer::Redo => "redo",
            };
            buttons = buttons.push(
                row![
                    widgets::tip_top(
                        t,
                        widgets::inline_button_maybe(t, glyph, Some(key), t.accent(), Some(on)),
                        format!("{verb} \"{label}\" (also `:{verb}`)"),
                    ),
                    widgets::tip_top(
                        t,
                        widgets::inline_button(t, "▾", t.accent(), on_list),
                        "undo history — go back several steps (also `:undo list`)".into(),
                    ),
                ]
                .spacing(scale::XXS)
                .align_y(iced::Alignment::Center),
            );
        }
    } else if tab.is_none() {
        slot = dim(t, "⌘O open · ? help").wrapping(Wrapping::None).into();
    }
    if let Some(update) = update {
        let color = match update.tone {
            UpdateTone::Available => t.accent(),
            UpdateTone::Working => t.warning(),
            UpdateTone::Ready => t.success(),
        };
        controls = controls.push(widgets::tip_top(
            t,
            button(widgets::colored(t, t.action(&update.label), color))
                .padding(control_padding(t))
                .style(style::mode_toggle(t, false))
                .on_press_maybe(update.on),
            update.hint,
        ));
    }
    if let Some(panels) = panels {
        let agent = panels.agent.map(|agent| {
            let mark = agent.state.map_or_else(
                || widgets::glyph(t, "✦", t.fg),
                |state| agent_glyph(t, state, agent_color(t, state)),
            );
            widgets::tip_top(
                t,
                button(
                    row![
                        mark,
                        agent.logo.and_then(|key| widgets::agent_logo(t, key)),
                        mono(t, t.action(&agent.label)),
                        agent
                            .used
                            .map(|used| widgets::used_view(t, GAUGE_COLS, used)),
                        agent.list.then(|| widgets::glyph(t, "▾", t.dim)),
                    ]
                    .spacing(scale::S)
                    .align_y(Alignment::Center),
                )
                .padding(control_padding(t))
                .style(style::mode_toggle(t, false))
                .on_press(agent.on),
                agent.hint,
            )
        });
        controls = controls.push(
            row![
                agent,
                toggle(
                    "≡ log",
                    panels.log_open,
                    "⌘J",
                    panels.on_log,
                    "the command log and prompt",
                ),
                widgets::tip_top(
                    t,
                    button(widgets::glyph(t, "↻", t.dim))
                        .padding(control_padding(t))
                        .style(style::mode_toggle(t, false))
                        .on_press(panels.on_refresh),
                    "refresh: reload status, branches and history  ⌘R".into(),
                ),
            ]
            .spacing(scale::XXS)
            .align_y(iced::Alignment::Center),
        );
    }

    let activity = container(slot).align_right(Length::Fill).clip(true);
    let status = row![left, activity]
        .spacing(scale::M)
        .align_y(iced::Alignment::Center);
    container(
        row![
            container(status).width(Length::Fill).clip(true),
            buttons,
            controls
        ]
        .spacing(scale::M)
        .align_y(iced::Alignment::Center),
    )
    .padding(Padding::from([
        scale::XS,
        scale::XS + t.look.window_padding,
    ]))
    .width(Length::Fill)
    .clip(true)
    .style(style::bar(t))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_core::model::{ChangeKind, StatusEntry};
    use std::path::PathBuf;

    fn changed(index: ChangeKind, worktree: ChangeKind) -> StatusEntry {
        StatusEntry::Changed {
            path: PathBuf::from("a"),
            orig_path: None,
            index,
            worktree,
        }
    }

    #[test]
    fn a_result_goes_away_and_an_error_stays() {
        let now = Instant::now();
        let info = Flash::new(NoteKind::Info, "✓ commit".into(), None, now);
        assert!(!info.expired(now));
        assert!(info.expired(now + FLASH_SHOWN));
        let error = Flash::new(NoteKind::Error, "✗ push".into(), None, now);
        assert!(!error.expired(now + FLASH_SHOWN * 100), "until dismissed");
        assert!(!Flash::sticky("drop on".into()).expired(now + FLASH_SHOWN * 100));
    }

    #[test]
    fn a_file_both_staged_and_modified_is_one_change() {
        let entries = vec![
            changed(ChangeKind::Modified, ChangeKind::Modified),
            changed(ChangeKind::Unmodified, ChangeKind::Modified),
            StatusEntry::Untracked {
                path: PathBuf::from("b"),
            },
        ];
        let c = Changes::count(&entries);
        assert_eq!((c.staged, c.modified, c.untracked), (1, 2, 1));
        assert_eq!(changed_files(&entries), 3);
        assert_eq!(c.label(3), "3 changes");
        assert_eq!(
            c.breakdown(),
            "1 staged · 2 modified · 1 untracked — open the working tree"
        );
        assert_eq!(Changes::default().label(0), "✓ clean");
        assert_eq!(c.label(1), "1 change");
    }

    #[test]
    fn the_branch_tooltip_says_what_to_push_and_pull() {
        let mut head = HeadInfo {
            upstream: Some("origin/main".into()),
            ahead: 1,
            behind: 2,
            ..HeadInfo::default()
        };
        assert_eq!(
            upstream_hint(&head),
            "tracks origin/main · ↑1 to push · ↓2 to pull"
        );
        head.ahead = 0;
        head.behind = 0;
        assert_eq!(upstream_hint(&head), "tracks origin/main · up to date");
        head.upstream_gone = true;
        assert_eq!(
            upstream_hint(&head),
            "origin/main not found: push to publish it"
        );
        head.upstream = None;
        assert_eq!(upstream_hint(&head), "no upstream: push to publish it");
    }

    #[test]
    fn a_narrow_line_drops_the_flash_before_anything_else() {
        assert_eq!(flash_room(120, 40), Some(80));
        assert_eq!(flash_room(50, 40), None, "10 columns are not worth it");
        assert_eq!(flash_room(30, 40), None);
    }
}
