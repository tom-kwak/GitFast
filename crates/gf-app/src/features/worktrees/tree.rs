//! The agents of a card, as a tree under its lines: a line runs down from
//! the tree's own mark, and each agent beside it has two lines that belong
//! together, what it works on and what it does now. While it works, its
//! subagents follow, a small line each ([`subagent_lines`]); on the main
//! tree's card one line counts them, as that card does not scroll.
//!
//! ```text
//!  ● feature/checkout             UNMERGED
//!     clean
//!     ⎇ main ← 3 unmerged · 4 new        +
//!  │  ?  Checkout and pricing review   now
//!  │     ✳ asks to run npm test
//!  │  ◐  Write regression tests         2m
//!  │     ✳ #2 Edit checkout.test.ts
//!  │       ✓ Explore
//!  │       ◐ general-purpose · Edit cart.ts
//!  │       ◐ Explore · Read tax.ts
//!  │         +2 subagents · 1 running
//! ```
//!
//! An agent is a row of its own, its subagent lines included: a click goes to
//! its shell, the button under the pointer copies its name (what another agent
//! writes to), and ↑ / ↓ stop at it, never at a subagent, which has no shell.
//! Rows differ in height, so positions are sums ([`agent_height`]).

use std::path::Path;
use std::time::Instant;

use iced::widget::{button, column, container, mouse_area, row, space};
use iced::{Alignment, Color, Element, Length, Padding, Task};

use super::agents::{AgentCard, AgentState, CardSubagent, subagent_lines, subagents_label};
use super::{
    Action, Card, GAP, LIST_ID, Message, Part, SPACING, State, agent_color, agent_glyph,
    column_ratio, gutter, line, line_heights, padding, part_color, part_text, row_height,
};
use crate::features::context_menu::{Entry, Menu};
use crate::nav::{self, Key};
use crate::theme::{Tokens, style};
use crate::widgets::trailing::{self, trailing};
use crate::widgets::virtual_list::{Heights, columns};
use crate::widgets::{self, colored, format};

/// Agents a card shows; the rest fold into a line that says how many.
const SHOWN: usize = 3;
/// Between the card's lines and its agents.
const TREE_GAP: f32 = 4.0;
/// Room above and below an agent's two lines.
const ROW_PAD: f32 = 2.0;
/// Room beside them.
const ROW_SIDE: f32 = 4.0;
/// Width of the button that copies an agent's name.
const COPY_WIDTH: f32 = 28.0;
/// Between a mark or logo and the text after it.
const MARK_GAP: f32 = 5.0;

/// What of the selected card the keys act on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Spot {
    #[default]
    Card,
    /// The agent in this shell.
    Agent(u64),
    /// The line that unfolds the rest of its agents, or folds them again.
    More,
}

/// The agents of one card as it shows them.
struct Shown<'a> {
    agents: &'a [AgentCard],
    /// Those left out; empty when all are shown.
    folded: &'a [AgentCard],
    /// Whether there are more than fit, folded or not.
    many: bool,
    /// Whether one line stands for each agent's subagents: on the main tree's
    /// card, which does not scroll.
    compact: bool,
}

/// Height of the two lines every agent has, their padding included.
fn head_height(t: &Tokens) -> f32 {
    2.0 * line_heights(t).1 + 2.0 * ROW_PAD
}

/// Height of an agent's row: its two lines and its subagents'.
fn agent_height(t: &Tokens, a: &AgentCard, compact: bool) -> f32 {
    let lines = if compact {
        usize::from(!a.subagents.is_empty())
    } else {
        let (shown, left) = subagent_lines(&a.subagents);
        shown.len() + usize::from(left > 0)
    };
    #[allow(clippy::cast_precision_loss)]
    let lines = lines as f32;
    head_height(t) + lines * line_heights(t).1
}

/// Height of these agents' rows together.
fn rows_height(t: &Tokens, agents: &[AgentCard], compact: bool) -> f32 {
    agents.iter().map(|a| agent_height(t, a, compact)).sum()
}

/// Height of the line under the agents that unfolds the rest.
fn more_height(t: &Tokens) -> f32 {
    line_heights(t).1 + ROW_PAD
}

/// Text columns the logo's column and the gap after it take.
fn mark_columns(t: &Tokens) -> usize {
    let taken = t.small() + MARK_GAP;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let taken = (taken / (t.small() * column_ratio(t))).ceil() as usize;
    taken
}

/// Columns an agent's texts have on a card whose lines have `cols`.
fn agent_columns(t: &Tokens, cols: usize) -> usize {
    let taken = 2.0 * ROW_SIDE + gutter(t) + SPACING;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let taken = (taken / (t.small() * column_ratio(t))).ceil() as usize;
    cols.saturating_sub(taken)
}

impl State {
    /// The agents working in the tree at `path`, as they were started.
    pub(super) fn agents_on(&self, path: &Path) -> &[AgentCard] {
        self.on_cards.get(path).map_or(&[], |on| &on.agents)
    }

    fn shown(&self, path: &Path) -> Shown<'_> {
        let all = self.agents_on(path);
        let many = all.len() > SHOWN;
        let shown = if many && !self.unfolded.contains(path) {
            SHOWN
        } else {
            all.len()
        };
        let (agents, folded) = all.split_at(shown);
        let main = self.cards.first().filter(|c| c.main);
        Shown {
            agents,
            folded,
            many,
            compact: main.is_some_and(|c| c.tree.path == path),
        }
    }

    /// Height of a card, the gap to the next one included.
    pub(super) fn card_height(&self, t: &Tokens, c: &Card) -> f32 {
        let mut height = row_height(t);
        if self.last_session(c).is_some() {
            height += line_heights(t).1;
        }
        height + self.tree_height(t, &c.tree.path)
    }

    fn tree_height(&self, t: &Tokens, path: &Path) -> f32 {
        let shown = self.shown(path);
        if shown.agents.is_empty() {
            return 0.0;
        }
        let more = if shown.many { more_height(t) } else { 0.0 };
        TREE_GAP + rows_height(t, shown.agents, shown.compact) + more
    }

    /// Heights of the cards that scroll.
    pub(super) fn heights(&self, t: &Tokens) -> Heights {
        let linked = &self.cards[self.pinned()..];
        Heights::new(linked.iter().map(|c| self.card_height(t, c)))
    }

    /// The agent the keys act on, on the selected card.
    pub(super) fn picked(&self) -> Option<&AgentCard> {
        let Spot::Agent(shell) = self.spot else {
            return None;
        };
        let agents = self.agents_on(self.selected.as_deref()?);
        agents.iter().find(|a| a.shell == shell)
    }

    /// The agent of the selected tree an action is about: the picked one,
    /// else the most pressing.
    pub(super) fn agent_here(&self) -> Option<&AgentCard> {
        self.picked()
            .or_else(|| Some(self.on_cards.get(self.selected.as_deref()?)?.main()))
    }

    /// What is gone cannot stay picked: an agent that was folded away hands
    /// the keys to the line it went into, one that ended to its card.
    pub(super) fn settle_spot(&mut self) {
        let Some(shown) = self.selected.as_deref().map(|path| self.shown(path)) else {
            self.spot = Spot::Card;
            return;
        };
        let is = |agents: &[AgentCard], shell| agents.iter().any(|a| a.shell == shell);
        self.spot = match self.spot {
            Spot::Agent(shell) if is(shown.agents, shell) => self.spot,
            Spot::Agent(shell) if is(shown.folded, shell) => Spot::More,
            Spot::More if shown.many => Spot::More,
            _ => Spot::Card,
        };
    }

    /// Marks the agent in `shell`, whose shell comes on screen, on the card
    /// of this tab's tree. One in another tree is left: marking it would
    /// select that tree without showing its history.
    pub fn pick_agent(&mut self, shell: u64) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let Some(at) = self.agents_on(&path).iter().position(|a| a.shell == shell) else {
            return;
        };
        if at >= self.shown(&path).agents.len() {
            self.unfolded.insert(path);
        }
        self.spot = Spot::Agent(shell);
    }

    /// Selects the card with the agent in `shell`, and it there; the history
    /// to show when that is another card.
    pub fn select_agent(&mut self, shell: u64) -> Option<String> {
        let holds = |c: &&Card| {
            let agents = self.agents_on(&c.tree.path);
            agents.iter().any(|a| a.shell == shell)
        };
        let path = self.cards.iter().find(holds)?.tree.path.clone();
        let show = self.select(path);
        self.pick_agent(shell);
        show
    }

    pub(super) fn toggle_fold(&mut self, path: &Path) {
        if !self.unfolded.remove(path) {
            self.unfolded.insert(path.to_owned());
        }
        self.settle_spot();
    }

    /// Where ↑ / ↓ stop: every card, and what is under it.
    fn stops(&self) -> Vec<(usize, Spot)> {
        let mut stops = Vec::new();
        for (i, c) in self.cards.iter().enumerate() {
            let shown = self.shown(&c.tree.path);
            stops.push((i, Spot::Card));
            stops.extend(shown.agents.iter().map(|a| (i, Spot::Agent(a.shell))));
            stops.extend(shown.many.then_some((i, Spot::More)));
        }
        stops
    }

    /// The card and what of it a movement key goes to: where it is now, when
    /// it goes nowhere.
    pub(super) fn step(&self, key: Key, t: &Tokens) -> Option<(usize, Spot)> {
        let stops = self.stops();
        let at = self.stop().and_then(|c| stops.iter().position(|s| *s == c));
        let heights = self.heights(t);
        #[allow(clippy::cast_precision_loss)]
        let each = heights.top(heights.len()) / stops.len().max(1) as f32;
        nav::step(at, stops.len(), key, nav::page(self.scroll, each)).map(|to| stops[to])
    }

    /// The card the keys are on, and what of it.
    pub(super) fn stop(&self) -> Option<(usize, Spot)> {
        let card = self.index_of(self.selected.as_deref()?)?;
        Some((card, self.spot))
    }

    /// Scrolls `spot` of the card at `i` into view; the main tree's card
    /// always is.
    pub(super) fn reveal(&self, i: usize, spot: Spot, t: &Tokens) -> Task<Message> {
        self.span(i, spot, t)
            .and_then(|(top, height)| nav::reveal_span(self.scroll, top, height))
            .map_or_else(Task::none, |y| nav::scroll_y(LIST_ID, y))
    }

    /// Where `spot` of the card at `i` is in the list that scrolls, and how
    /// tall; `None` for the card above it.
    pub(super) fn span(&self, i: usize, spot: Spot, t: &Tokens) -> Option<(f32, f32)> {
        let row = i.checked_sub(self.pinned())?;
        let card = &self.cards[i];
        let top = self.heights(t).top(row);
        let height = self.card_height(t, card);
        let shown = self.shown(&card.tree.path);
        // Below the card's own lines, less the gap to the next card.
        let tree = top + height - GAP - padding(t).top - self.tree_height(t, &card.tree.path);
        let above = |n: usize| rows_height(t, &shown.agents[..n], shown.compact);
        let agent = |n: usize| tree + TREE_GAP + above(n);
        Some(match spot {
            Spot::Card => (top, height),
            Spot::Agent(shell) => {
                let n = shown.agents.iter().position(|a| a.shell == shell);
                let n = n.unwrap_or_default();
                (agent(n), agent_height(t, &shown.agents[n], shown.compact))
            }
            Spot::More => (agent(shown.agents.len()), more_height(t)),
        })
    }

    /// Where the card at `from` is once it stands at `to`: scrolls there.
    pub(super) fn reveal_moved(&self, from: usize, to: usize, t: &Tokens) -> Task<Message> {
        let before: f32 = self
            .cards
            .iter()
            .enumerate()
            .skip(self.pinned())
            .filter(|(i, _)| *i != from)
            .take(to.saturating_sub(self.pinned()))
            .map(|(_, c)| self.card_height(t, c))
            .sum();
        let height = self.card_height(t, &self.cards[from]);
        nav::reveal_span(self.scroll, before, height)
            .map_or_else(Task::none, |y| nav::scroll_y(LIST_ID, y))
    }

    /// The menu of the picked agent.
    pub(super) fn agent_menu(&self) -> Option<Menu<Message>> {
        let agent = self.picked()?;
        let card = self.selected()?;
        let act = |a| Message::Act(a);
        let mut entries = vec![Entry::item(
            'a',
            "show agent",
            "the shell it runs in",
            act(Action::Agent),
        )];
        let copy = |hint: &str| Entry::item('y', "copy name", hint, act(Action::CopyName));
        entries.push(match &agent.address {
            Some(address) => copy(&format!("{address} — what another agent writes to")),
            None => copy(agent.unnamed())
                .shortcut(agent.unnamed())
                .enabled(false),
        });
        if agent.turn.is_some() {
            entries.push(Entry::item(
                'v',
                "view its last turn",
                "the files its last answer changed",
                act(Action::AgentTurn),
            ));
        }
        Some(Menu {
            title: format!("{} · {}", agent.name(), card.name()),
            entries,
        })
    }

    /// The agents of `c`, as tall as [`Self::tree_height`]; `None` without
    /// any. Its lines have `cols` columns.
    pub(super) fn agent_tree<'a>(
        &'a self,
        t: &'a Tokens,
        c: &'a Card,
        cols: usize,
    ) -> Option<Element<'a, Message>> {
        let path = &c.tree.path;
        let shown = self.shown(path);
        if shown.agents.is_empty() {
            return None;
        }
        let selected = self.selected.as_ref() == Some(path);
        let spot = if selected { self.spot } else { Spot::Card };
        let look = RowLook {
            cols: agent_columns(t, cols),
            on_selected: selected,
            compact: shown.compact,
            now: Instant::now(),
        };
        let rows = shown
            .agents
            .iter()
            .map(|a| agent_row(t, path, a, spot == Spot::Agent(a.shell), look));
        let more = shown.many.then(|| {
            let picked = spot == Spot::More;
            more_row(t, path, shown.folded, picked, selected)
        });
        // Under the middle of the card's own mark.
        let line = container(widgets::guide::guide())
            .width(Length::Fixed(gutter(t) + SPACING))
            .padding(Padding {
                left: (widgets::mark_width(t) / 2.0).floor(),
                bottom: ROW_PAD,
                ..Padding::ZERO
            });
        let tree = row![line, column(rows).push(more).width(Length::Fill)];
        Some(
            container(tree)
                .padding(Padding {
                    top: TREE_GAP,
                    ..Padding::ZERO
                })
                .height(Length::Fixed(self.tree_height(t, path)))
                .into(),
        )
    }
}

/// Longest part of a role's name on an agent's line.
const ROLE_COLS: usize = 18;

/// How the rows of one card are drawn.
#[derive(Clone, Copy)]
struct RowLook {
    cols: usize,
    on_selected: bool,
    compact: bool,
    now: Instant,
}

/// The mark of a state, in the middle of its column: a letter is narrower
/// than an icon.
fn state_mark<'a>(t: &Tokens, state: AgentState, color: Color) -> Element<'a, Message> {
    container(agent_glyph(t, state, color))
        .center_x(Length::Fixed(widgets::mark_width(t)))
        .into()
}

/// One agent. `picked`: the keys act on it.
fn agent_row<'a>(
    t: &'a Tokens,
    path: &Path,
    a: &'a AgentCard,
    picked: bool,
    look: RowLook,
) -> Element<'a, Message> {
    let small = line_heights(t).1;
    let small_text = |text: String, color| -> Element<'a, Message> {
        colored(t, text, color)
            .size(t.small())
            .wrapping(iced::widget::text::Wrapping::None)
            .into()
    };
    // Dim words would sink into the fill of the picked row.
    let quiet = |color: Color| {
        if picked && color == t.dim {
            style::tint(t.dim, t.fg, 0.5)
        } else {
            color
        }
    };
    let color = agent_color(t, a.state);

    let age = a.age(look.now);
    let right = columns(&age) + 1;
    let title = format::truncate_columns(&a.title(), look.cols.saturating_sub(right));
    let first = line(
        t,
        small,
        state_mark(t, a.state, quiet(color)),
        part_text(t, title, Part::Strong),
        vec![small_text(age, quiet(t.dim))],
    );

    // Which agent, at a glance; its number only where another of the same
    // kind had the name without one.
    let logo = widgets::agent_logo(t, a.key).map(|logo| logo.width(t.small()).height(t.small()));
    let number = a.number().map(str::to_owned);
    let role = a
        .role
        .as_deref()
        .map(|role| format::truncate_columns(role, ROLE_COLS));
    let used = mark_columns(t)
        + number.as_deref().map_or(0, |n| columns(n) + 1)
        + role.as_deref().map_or(0, |r| columns(r) + 3);
    let status = match a.state {
        // Said, as the command alone reads as if it ran.
        AgentState::Asking if !a.status.is_empty() => format!("asks: {}", a.status),
        _ => a.text().to_owned(),
    };
    let status = format::truncate_columns(&status, look.cols.saturating_sub(used));
    let status_color = quiet(part_color(t, Part::Agent(a.state)));
    let second = line(
        t,
        small,
        space::horizontal().into(),
        row![
            // Kept without a logo too: the subagents' marks go under it.
            in_mark_column(
                t,
                logo.map_or_else(|| space::horizontal().into(), Element::from)
            ),
            number.map(|n| small_text(n, quiet(t.dim))),
            role.map(|role| small_text(format!("{role} ·"), quiet(t.dim))),
            small_text(format::code_text(&status).into_owned(), status_color),
        ]
        .spacing(MARK_GAP)
        .align_y(Alignment::Center)
        .into(),
        Vec::new(),
    );

    let mut lines = column![first, second];
    if look.compact {
        let count = a.subagents.len();
        let running = a.subagents.iter().filter(|s| s.running).count();
        lines =
            lines.push((count > 0).then(|| count_row(t, count, running, look.cols, quiet(t.dim))));
    } else {
        let (shown, left) = subagent_lines(&a.subagents);
        let running = a.subagents.iter().filter(|s| s.running).count();
        let running = running - shown.iter().filter(|s| s.running).count();
        lines = lines.extend(
            shown
                .into_iter()
                .map(|sub| subagent_row(t, sub, look.cols, picked)),
        );
        lines = lines.push((left > 0).then(|| {
            let room = look.cols.saturating_sub(mark_columns(t));
            let text = format!("+{}", subagents_label(left, running));
            let text = small_text(format::truncate_columns(&text, room), quiet(t.dim));
            under_logo(t, space::horizontal().into(), text)
        }));
    }

    let body = button(lines)
        .width(Length::Fill)
        .padding(Padding::from([ROW_PAD, ROW_SIDE]))
        .style(style::nested_row(t, look.on_selected, picked))
        .on_press(Message::Agent(a.shell));
    let body = widgets::details_right(t, body, a.details(picked).view(t));

    // Over the age, in the row's own color: what it covers is less wanted
    // while the pointer is there.
    let (resting, hover) = style::nested_row_colors(t, look.on_selected, picked);
    let copy = |color: Color| {
        let (hint, on) = match &a.address {
            Some(address) => (
                format!(
                    "copy its name, {address}{}",
                    if picked { "  y" } else { "" }
                ),
                Some(Message::CopyName(path.to_owned(), a.shell)),
            ),
            None => (format!("its name: {}", a.unnamed()), None),
        };
        let color = if on.is_some() {
            color
        } else {
            style::tint(hover, t.dim, 0.5)
        };
        widgets::tip(
            t,
            button(container(widgets::glyph(t, "⧉", color)).center(Length::Fill))
                .width(Length::Fixed(COPY_WIDTH))
                // Over the two first lines only, not the subagents.
                .height(Length::Fixed(head_height(t)))
                .padding(0)
                .style(style::filled(t, hover))
                .on_press_maybe(on),
            hint,
        )
    };
    let row = trailing(
        body,
        copy(t.dim),
        copy(t.accent()),
        trailing::Look {
            always: false,
            hover,
            fill: resting,
            selected: false,
            border: style::control_border(t, Color::TRANSPARENT, 0.0),
            middle: Some(head_height(t) / 2.0),
        },
    );
    let menu = Message::AgentMenuAt(path.to_owned(), a.shell);
    mouse_area(row).on_right_press(menu).into()
}

/// `mark` in the middle of the logo's column. A wider one (a line icon) is
/// drawn as narrow as the logo.
fn in_mark_column<'a>(t: &Tokens, mark: Element<'a, Message>) -> Element<'a, Message> {
    container(mark).center_x(Length::Fixed(t.small())).into()
}

/// A small line under an agent's second one: its mark below the logo, its
/// text where the text after the logo starts.
fn under_logo<'a>(
    t: &Tokens,
    mark: Element<'a, Message>,
    text: Element<'a, Message>,
) -> Element<'a, Message> {
    let body = row![in_mark_column(t, mark), text]
        .spacing(MARK_GAP)
        .align_y(Alignment::Center);
    line(
        t,
        line_heights(t).1,
        space::horizontal().into(),
        body.into(),
        Vec::new(),
    )
}

/// One subagent: at work, its kind and tool; finished, its kind alone (the
/// hover has its answer).
fn subagent_row<'a>(
    t: &'a Tokens,
    sub: &CardSubagent,
    cols: usize,
    picked: bool,
) -> Element<'a, Message> {
    let small_text = |text: String, color| {
        colored(t, text, color)
            .size(t.small())
            .wrapping(iced::widget::text::Wrapping::None)
    };
    // As on the agent's lines: dim would sink into the picked row's fill.
    let dim = if picked {
        style::tint(t.dim, t.fg, 0.5)
    } else {
        t.dim
    };
    let room = cols.saturating_sub(mark_columns(t));
    let kind = format::code_text(sub.kind.as_deref().unwrap_or("subagent"));
    let kind = format::truncate_columns(&kind, room);
    let (mark, text): (_, Element<'a, Message>) = if sub.running {
        let left = room.saturating_sub(columns(&kind));
        let tool = sub.tool.as_deref().unwrap_or("working");
        let tool = format!(" · {}", format::code_text(tool));
        // Room for less than a letter of the tool says nothing.
        let tool = (left > 4).then(|| small_text(format::truncate_columns(&tool, left), dim));
        let strong = style::tint(dim, t.fg, 0.5);
        (
            widgets::spinner(t, agent_color(t, AgentState::Working)),
            row![small_text(kind, strong), tool].into(),
        )
    } else {
        (
            widgets::glyph(t, "✓", t.success()),
            small_text(kind, dim).into(),
        )
    };
    under_logo(t, mark, text)
}

/// One line for all of an agent's subagents.
fn count_row<'a>(
    t: &'a Tokens,
    count: usize,
    running: usize,
    cols: usize,
    color: Color,
) -> Element<'a, Message> {
    let mark = if running > 0 {
        widgets::spinner(t, agent_color(t, AgentState::Working))
    } else {
        widgets::glyph(t, "✓", t.success())
    };
    let room = cols.saturating_sub(mark_columns(t));
    let text = format::truncate_columns(&subagents_label(count, running), room);
    let text = colored(t, text, color)
        .size(t.small())
        .wrapping(iced::widget::text::Wrapping::None);
    under_logo(t, mark, text.into())
}

/// The line under the agents: how many are folded, with the most pressing
/// one's mark so that a question among them is not missed.
fn more_row<'a>(
    t: &'a Tokens,
    path: &Path,
    folded: &[AgentCard],
    picked: bool,
    on_selected: bool,
) -> Element<'a, Message> {
    let state = folded.iter().map(|a| a.state).max();
    let (mark, label) = match state {
        Some(state) => (
            state_mark(t, state, agent_color(t, state)),
            format!("+{} more", folded.len()),
        ),
        None => (space::horizontal().into(), "show fewer".to_owned()),
    };
    let color = if picked { t.fg } else { t.dim };
    let label = colored(t, label, color)
        .size(t.small())
        .wrapping(iced::widget::text::Wrapping::None);
    let line = line(t, line_heights(t).1, mark, label.into(), Vec::new());
    button(line)
        .width(Length::Fill)
        .height(Length::Fixed(more_height(t)))
        .padding(Padding::from([0.0, ROW_SIDE]))
        .style(style::nested_row(t, on_selected, picked))
        .on_press(Message::Unfold(path.to_owned()))
        .into()
}
