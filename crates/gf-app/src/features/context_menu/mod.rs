//! A pop-up action menu (right-click or an `actions ▾` button), shared by
//! any feature. Features describe the entries with their own messages; the
//! app maps them and shows the menu where the mouse was pressed.
//!
//! Keyboard: the letter shown before an entry runs it, ↑/↓ + Enter choose,
//! Esc or a click outside closes. A right-click outside closes it and
//! goes on to what is under it, which may open that row's menu.

use crate::theme::space;
use iced::widget::text::Wrapping;
use iced::widget::{Column, Space, button, container, mouse_area, responsive, row, stack};
use iced::{Color, Element, Length, Padding, Point, Size};

use crate::features::worktrees::{AgentState, agent_color, agent_glyph};
use crate::theme::{Tokens, style};

mod layer;
use crate::widgets::virtual_list::columns;
use crate::widgets::{Used, close_mark, colored, dim};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    /// Rewrites history or changes many things: drawn in the warning color.
    Caution,
    /// Deletes data: drawn in the error color, as its confirmation is.
    Delete,
}

/// The label of an item that opens something in the external editor; the
/// app puts the editor's name in its place ("open in Zed") as the menu
/// opens.
pub const OPEN_IN_EDITOR: &str = "open in editor";

#[derive(Debug, Clone)]
pub enum Entry<M> {
    Item {
        key: char,
        label: String,
        hint: String,
        tone: Tone,
        /// The key that does the same outside the menu (`⌘C`), shown at
        /// the right of the row.
        shortcut: Option<String>,
        /// The picture before the label.
        mark: Option<Mark>,
        /// What the agent of the entry used, at the right, before the
        /// shortcut.
        used: Option<Used>,
        /// What the `×` at its right end does (⌘⌫ on the chosen entry):
        /// takes what the entry stands for off the list.
        remove: Option<M>,
        /// Off: drawn dim, and neither the mouse nor a key runs it.
        enabled: bool,
        on: M,
    },
    Separator,
    /// Names the group of entries below it, in capitals (`AGENTS`).
    Heading(&'static str),
}

/// The picture before an entry's label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// The logo of the AI agent with this key.
    Agent(&'static str),
    /// A running agent: the mark of its state, then its logo.
    Running(&'static str, AgentState),
    /// An icon glyph (`⎇`).
    Glyph(&'static str),
}

impl<M> Entry<M> {
    pub fn item(key: char, label: impl Into<String>, hint: impl Into<String>, on: M) -> Self {
        Self::Item {
            key,
            label: label.into(),
            hint: hint.into(),
            tone: Tone::Normal,
            shortcut: None,
            mark: None,
            used: None,
            remove: None,
            enabled: true,
            on,
        }
    }

    pub fn caution(key: char, label: impl Into<String>, hint: impl Into<String>, on: M) -> Self {
        Self::item(key, label, hint, on).toned(Tone::Caution)
    }

    /// An item that deletes data (a branch, a file, uncommitted changes).
    /// It goes with the caution items, at the end.
    pub fn delete(key: char, label: impl Into<String>, hint: impl Into<String>, on: M) -> Self {
        Self::item(key, label, hint, on).toned(Tone::Delete)
    }

    fn toned(mut self, with: Tone) -> Self {
        if let Self::Item { tone, .. } = &mut self {
            *tone = with;
        }
        self
    }

    /// Shows `keys` (mac glyphs, as everywhere) at the right of the row.
    #[must_use]
    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        if let Self::Item { shortcut, .. } = &mut self {
            *shortcut = Some(keys.into());
        }
        self
    }

    /// Whether it can be run now. For menus whose entries always stay in
    /// place (the menu bar); others leave out what does not apply.
    #[must_use]
    pub fn enabled(mut self, on: bool) -> Self {
        if let Self::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }

    /// Gives the entry an `×` that sends `on`.
    #[must_use]
    pub fn removable(mut self, on: M) -> Self {
        if let Self::Item { remove, .. } = &mut self {
            *remove = Some(on);
        }
        self
    }

    /// Puts the mark of the AI agent with this key before the label.
    #[must_use]
    pub fn logo(self, key: &'static str) -> Self {
        self.marked(Mark::Agent(key))
    }

    /// Puts the state and the mark of the running agent before the label.
    #[must_use]
    pub fn running(self, key: &'static str, state: AgentState) -> Self {
        self.marked(Mark::Running(key, state))
    }

    /// Shows at the right of the row what was used, when that is known.
    #[must_use]
    pub fn used(mut self, with: Option<Used>) -> Self {
        if let Self::Item { used, .. } = &mut self {
            *used = with;
        }
        self
    }

    /// Puts an icon glyph before the label.
    #[must_use]
    pub fn glyph(self, glyph: &'static str) -> Self {
        self.marked(Mark::Glyph(glyph))
    }

    fn marked(mut self, with: Mark) -> Self {
        if let Self::Item { mark, .. } = &mut self {
            *mark = Some(with);
        }
        self
    }
}

/// What a feature asks to show.
#[derive(Debug, Clone)]
pub struct Menu<M> {
    pub title: String,
    pub entries: Vec<Entry<M>>,
}

impl<M> Entry<M> {
    fn is_caution(&self) -> bool {
        matches!(
            self,
            Self::Item {
                tone: Tone::Caution | Tone::Delete,
                ..
            }
        )
    }
}

impl<M> Menu<M> {
    /// Adds `group` behind a separator, but above the trailing caution
    /// group (delete, discard, reset …): destructive actions stay last.
    pub fn add_group(&mut self, group: impl IntoIterator<Item = Entry<M>>) {
        let mut added: Vec<Entry<M>> = group.into_iter().collect();
        if added.is_empty() {
            return;
        }
        let entries = &mut self.entries;
        // Right after the last item that is not a caution one.
        let at = entries
            .iter()
            .rposition(|e| !e.is_caution() && !matches!(e, Entry::Separator))
            .map_or(0, |i| i + 1);
        if at > 0 {
            added.insert(0, Entry::Separator);
        }
        if entries
            .get(at)
            .is_some_and(|e| !matches!(e, Entry::Separator))
        {
            added.push(Entry::Separator);
        }
        entries.splice(at..at, added);
    }

    /// Whether every caution item comes after all the others.
    #[cfg(test)]
    pub fn caution_last(&self) -> bool {
        let items = self
            .entries
            .iter()
            .filter(|e| !matches!(e, Entry::Separator));
        items.skip_while(|e| !e.is_caution()).all(Entry::is_caution)
    }

    pub fn map<N>(self, f: impl Fn(M) -> N) -> Menu<N> {
        Menu {
            title: self.title,
            entries: self
                .entries
                .into_iter()
                .map(|e| match e {
                    Entry::Item {
                        key,
                        label,
                        hint,
                        tone,
                        shortcut,
                        mark,
                        used,
                        remove,
                        enabled,
                        on,
                    } => Entry::Item {
                        key,
                        label,
                        hint,
                        tone,
                        shortcut,
                        mark,
                        used,
                        remove: remove.map(&f),
                        enabled,
                        on: f(on),
                    },
                    Entry::Separator => Entry::Separator,
                    Entry::Heading(name) => Entry::Heading(name),
                })
                .collect(),
        }
    }
}

/// Keys the open menu reacts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Char(char),
}

/// Events from the menu's own view.
#[derive(Debug, Clone, Copy)]
pub enum Message {
    Pick(usize),
    /// The entry's `×`.
    Remove(usize),
    Hover(usize),
    /// The mouse left the entry.
    Unhover(usize),
    Close,
}

/// An open menu.
#[derive(Debug, Clone)]
pub struct State<M> {
    /// Where the mouse was pressed; `None` = opened from the keyboard,
    /// shown centered.
    at: Option<Point>,
    menu: Menu<M>,
    /// Entry index chosen with the keyboard (or last hovered).
    active: Option<usize>,
    /// Which menu of the window's menu bar it is, if one of those.
    bar: Option<usize>,
}

/// What happened: run a message, close, or nothing yet.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<M> {
    Run(M),
    Close,
    None,
}

impl<M: Clone> State<M> {
    pub fn open(at: Point, menu: Menu<M>) -> Self {
        Self {
            at: Some(at),
            menu,
            active: None,
            bar: None,
        }
    }

    /// Menu `i` of the menu bar, under its title at `at`; `by_key`: the
    /// first item is highlighted, for the arrow keys.
    pub fn of_bar(i: usize, at: Point, menu: Menu<M>, by_key: bool) -> Self {
        let mut s = Self {
            bar: Some(i),
            ..Self::open(at, menu)
        };
        if by_key {
            let first = s.items().next();
            s.active = first;
        }
        s
    }

    /// Which menu of the menu bar it is.
    pub fn bar(&self) -> Option<usize> {
        self.bar
    }

    #[cfg(test)]
    pub fn used(&self) -> Vec<Option<Used>> {
        let entries = self.menu.entries.iter();
        entries
            .filter_map(|entry| match entry {
                Entry::Item { used, .. } => Some(*used),
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub fn labels(&self) -> Vec<String> {
        let entries = self.menu.entries.iter();
        entries
            .filter_map(|entry| match entry {
                Entry::Item { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub fn title(&self) -> &str {
        &self.menu.title
    }

    /// Opened from the keyboard: centered, first item highlighted.
    pub fn centered(menu: Menu<M>) -> Self {
        let mut s = Self {
            at: None,
            menu,
            active: None,
            bar: None,
        };
        let first = s.items().next();
        s.active = first;
        s
    }

    /// Highlights the first item that `wanted` holds for, if there is one.
    pub fn choose(&mut self, wanted: impl Fn(&M) -> bool) {
        let entries = &self.menu.entries;
        let hit = self
            .items()
            .find(|i| matches!(&entries[*i], Entry::Item { on, .. } if wanted(on)));
        self.active = hit.or(self.active);
    }

    /// The label of the highlighted item.
    // The test that uses it runs its agents on a PTY.
    #[cfg(all(test, target_os = "macos"))]
    pub fn chosen(&self) -> Option<&str> {
        match self.menu.entries.get(self.active?) {
            Some(Entry::Item { label, .. }) => Some(label),
            _ => None,
        }
    }

    fn items(&self) -> impl Iterator<Item = usize> + '_ {
        self.menu
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, Entry::Item { enabled: true, .. }))
            .map(|(i, _)| i)
    }

    fn run(&self, i: usize) -> Outcome<M> {
        match self.menu.entries.get(i) {
            Some(Entry::Item {
                on, enabled: true, ..
            }) => Outcome::Run(on.clone()),
            _ => Outcome::None,
        }
    }

    /// ⌘⌫: as the `×` of the chosen entry.
    pub fn remove_active(&self) -> Outcome<M> {
        self.active.map_or(Outcome::None, |i| self.remove(i))
    }

    fn remove(&self, i: usize) -> Outcome<M> {
        match self.menu.entries.get(i) {
            Some(Entry::Item {
                remove: Some(on), ..
            }) => Outcome::Run(on.clone()),
            _ => Outcome::None,
        }
    }

    /// Where it was opened, to open its next version there.
    pub fn at(&self) -> Option<Point> {
        self.at
    }

    pub fn update(&mut self, message: Message) -> Outcome<M> {
        match message {
            Message::Remove(i) => self.remove(i),
            Message::Pick(i) => self.run(i),
            Message::Hover(i) => {
                self.active = Some(i);
                Outcome::None
            }
            Message::Unhover(i) => {
                if self.active == Some(i) {
                    self.active = None;
                }
                Outcome::None
            }
            Message::Close => Outcome::Close,
        }
    }

    pub fn key(&mut self, key: Key) -> Outcome<M> {
        let items: Vec<usize> = self.items().collect();
        let pos = self.active.and_then(|a| items.iter().position(|i| *i == a));
        match key {
            Key::Down | Key::Up if items.is_empty() => Outcome::None,
            Key::Down => {
                let next = pos.map_or(0, |p| (p + 1) % items.len());
                self.active = Some(items[next]);
                Outcome::None
            }
            Key::Up => {
                let prev = pos.map_or(items.len() - 1, |p| (p + items.len() - 1) % items.len());
                self.active = Some(items[prev]);
                Outcome::None
            }
            Key::Enter => self.active.map_or(Outcome::None, |i| self.run(i)),
            Key::Char(' ') => Outcome::None,
            Key::Char(c) => {
                let c = c.to_ascii_lowercase();
                let hit = self.menu.entries.iter().position(
                    |e| matches!(e, Entry::Item { key, .. } if key.to_ascii_lowercase() == c),
                );
                hit.map_or(Outcome::None, |i| self.run(i))
            }
        }
    }

    /// The title in the box. A menu of the menu bar opens under its own.
    fn heading(&self) -> Option<&str> {
        self.bar.is_none().then_some(self.menu.title.as_str())
    }

    /// Width and height the menu takes.
    fn extent(&self, t: &Tokens) -> (f32, f32) {
        let row_h = t.row_height();
        let label_cols = self
            .menu
            .entries
            .iter()
            .map(|e| match e {
                // Wide characters (Hangul, CJK) take two columns.
                Entry::Item { label, mark, .. } => {
                    columns(label)
                        + 3
                        + match mark {
                            None => 0,
                            Some(Mark::Running(..)) => 5,
                            Some(_) => 2,
                        }
                }
                Entry::Separator => 0,
                Entry::Heading(name) => columns(name),
            })
            .chain(self.heading().map(columns))
            .max()
            .unwrap_or(10);
        // Shortcuts get a column of their own, two columns from the labels.
        let shortcut_cols = self.shortcut_cols();
        let used_cols = self.used_cols().max().map_or(0, |cols| cols + 2);
        let remove_cols = if self.removable() { 3 } else { 0 };
        let height = self
            .menu
            .entries
            .iter()
            .map(|e| match e {
                Entry::Item { .. } | Entry::Heading(_) => row_h,
                Entry::Separator => SEPARATOR_H,
            })
            .sum::<f32>()
            + self.heading().map_or(0.0, |_| row_h)
            + 2.0 * t.look.extra_gap
            + 8.0;
        // The look's room beside the rows and inside them.
        let beside = 2.0 * (t.look.extra_gap + t.look.extra_padding[1]);
        (
            t.cols(label_cols + used_cols + shortcut_cols + remove_cols) + 24.0 + beside,
            height,
        )
    }

    /// What the longest shortcut takes, with the two columns before it.
    fn shortcut_cols(&self) -> usize {
        self.menu
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Item {
                    shortcut: Some(s), ..
                } => Some(columns(&shortcut_text(s)) + 2),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    fn used_cols(&self) -> impl Iterator<Item = usize> + '_ {
        self.menu.entries.iter().filter_map(|e| match e {
            Entry::Item { used, .. } => {
                used.map(|used| crate::widgets::used_cols(GAUGE_COLS, used))
            }
            _ => None,
        })
    }

    /// Whether a row has an `×`.
    fn removable(&self) -> bool {
        self.menu.entries.iter().any(|e| {
            matches!(
                e,
                Entry::Item {
                    remove: Some(_),
                    ..
                }
            )
        })
    }

    fn menu_box<'a>(&'a self, t: &'a Tokens, width: f32) -> Element<'a, Message> {
        let row_h = t.row_height();
        let mut list = Column::new()
            .push(self.heading().map(|title| {
                container(dim(t, title.to_owned()).wrapping(Wrapping::None))
                    .center_y(Length::Fixed(row_h))
                    .padding(t.pad(0.0, 8.0))
            }))
            .width(Length::Fixed(width - 2.0 * t.look.extra_gap));
        let line = if t.look.neutral_controls {
            t.border
        } else {
            t.dim
        };
        let tells_used = self.used_cols().next().is_some();
        let shortcut_width = tells_used.then(|| t.cols(self.shortcut_cols().saturating_sub(2)));
        let removable = self.removable();
        let cross = Length::Fixed(t.glyph_width() + 8.0);
        for (i, e) in self.menu.entries.iter().enumerate() {
            list = list.push(match e {
                Entry::Separator => container(
                    container(Space::new().width(Length::Fill).height(1.0)).style(move |_| {
                        container::Style {
                            background: Some(line.into()),
                            ..container::Style::default()
                        }
                    }),
                )
                .height(Length::Fixed(SEPARATOR_H))
                .padding(Padding::from([space::XS, space::S]))
                .into(),
                Entry::Heading(name) => container(dim(t, t.title(name)).wrapping(Wrapping::None))
                    .center_y(Length::Fixed(row_h))
                    .padding(t.pad(0.0, 8.0))
                    .into(),
                Entry::Item {
                    key,
                    label,
                    tone,
                    hint,
                    shortcut,
                    mark,
                    used,
                    remove,
                    enabled,
                    ..
                } => {
                    let color = match tone {
                        _ if !enabled => t.dim,
                        Tone::Normal => t.fg,
                        Tone::Caution => t.warning(),
                        Tone::Delete => t.error(),
                    };
                    // What can be taken off the list is a thing of the
                    // user's: its name stays as written.
                    let label = if remove.is_some() {
                        label.clone()
                    } else {
                        t.action(label)
                    };
                    let key_color = if *enabled {
                        t.control(t.accent())
                    } else {
                        t.dim
                    };
                    let key = colored(t, key.to_string(), key_color);
                    // The key leads as in a TUI, or ends the row as a
                    // desktop menu's shortcut does.
                    let (lead, trail) = if t.look.neutral_controls {
                        (None, Some(key.size(t.small()).color(t.dim)))
                    } else {
                        (Some(key), None)
                    };
                    let line = row![
                        lead,
                        mark.and_then(|mark| mark_view(t, mark, color)),
                        colored(t, label, color)
                            .wrapping(Wrapping::None)
                            .width(Length::Fill),
                    ]
                    .push(used.map(|used| crate::widgets::used_view(t, GAUGE_COLS, used)))
                    .push(shortcut.as_ref().map(|s| {
                        let text = dim(t, shortcut_text(s)).wrapping(Wrapping::None);
                        // All as wide, so that the gauges line up.
                        match shortcut_width {
                            Some(width) => text.width(width),
                            None => text,
                        }
                    }))
                    .push(trail)
                    // Takes the click itself; the row does not run.
                    .push(remove.as_ref().map(|_| {
                        button(close_mark(t, t.dim))
                            .width(cross)
                            .padding(Padding::from([0.0, space::XS]))
                            .style(style::quiet_button(t, t.dim))
                            .on_press(Message::Remove(i))
                    }))
                    // The other rows keep its place, so what is before it
                    // lines up.
                    .push((remove.is_none() && removable).then(|| Space::new().width(cross)))
                    .spacing(space::M)
                    .align_y(iced::alignment::Vertical::Center);
                    let line = button(line)
                        .width(Length::Fill)
                        .height(Length::Fixed(row_h))
                        .padding(t.pad(1.0, 8.0))
                        .style(style::row_button(t, self.active == Some(i)))
                        .on_press_maybe(enabled.then_some(Message::Pick(i)));
                    let item: Element<'a, Message> = if *enabled {
                        mouse_area(line)
                            .on_enter(Message::Hover(i))
                            .on_exit(Message::Unhover(i))
                            .into()
                    } else {
                        line.into()
                    };
                    crate::widgets::tip_right(t, item, hint.clone())
                }
            });
        }
        // Where rows have round corners, a highlighted one keeps off the
        // box's edge.
        container(list)
            .padding(Padding::from([t.gap(2.0), t.gap(0.0)]))
            .style(style::tooltip(t))
            .into()
    }

    /// The menu drawn at the press position (kept inside the window) over
    /// a transparent layer that closes it when clicked.
    pub fn view<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let (width, height) = self.extent(t);
        let at = self.at;
        let placed = responsive(move |size| {
            let Point { x, y } = place(at, width, height, size);
            container(self.menu_box(t, width))
                .padding(Padding {
                    top: y,
                    left: x,
                    right: 0.0,
                    bottom: 0.0,
                })
                .into()
        });
        let backdrop = mouse_area(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Color::TRANSPARENT.into()),
                    ..container::Style::default()
                }),
        )
        .on_press(Message::Close);
        layer::layer(
            stack![backdrop, placed],
            // stack → `placed` (responsive) → its padded container → menu box.
            |layout| {
                let placed = layout.children().nth(1)?;
                let padded = placed.children().next()?;
                padded.children().next().map(|menu| menu.bounds())
            },
            Message::Close,
        )
    }
}

/// Where a `width` × `height` menu goes in a window of `size`: at the
/// press, shifted left or opened upwards to stay on screen; centered
/// (a third down) when opened from the keyboard.
fn place(at: Option<Point>, width: f32, height: f32, size: Size) -> Point {
    match at {
        Some(at) => Point::new(
            at.x.min(size.width - width - 4.0).max(0.0),
            if at.y + height > size.height {
                (at.y - height).max(0.0)
            } else {
                at.y
            },
        ),
        None => Point::new(
            ((size.width - width) / 2.0).max(0.0),
            ((size.height - height) / 3.0).max(0.0),
        ),
    }
}

const SEPARATOR_H: f32 = 9.0;
/// How wide the gauges of entries are.
const GAUGE_COLS: usize = 6;

/// Logos and icons take the same width, so the labels beside them line up.
fn mark_view<'a>(t: &Tokens, mark: Mark, color: Color) -> Option<Element<'a, Message>> {
    let picture = match mark {
        Mark::Agent(key) => crate::widgets::agent_logo(t, key)?.into(),
        Mark::Glyph(glyph) => crate::widgets::glyph(t, glyph, color),
        Mark::Running(key, state) => {
            let state = agent_glyph(t, state, agent_color(t, state));
            return Some(
                row![
                    container(state).center_x(t.icon_size()),
                    mark_view(t, Mark::Agent(key), color),
                ]
                .spacing(space::S)
                .align_y(iced::alignment::Vertical::Center)
                .into(),
            );
        }
    };
    Some(container(picture).center_x(t.icon_size()).into())
}

/// A shortcut as this platform and the user's key settings name it.
fn shortcut_text(keys: &str) -> String {
    crate::platform::keys::local(keys.into()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> State<u8> {
        State::open(
            Point::ORIGIN,
            Menu {
                title: "t".into(),
                entries: vec![
                    Entry::item('b', "branch", "", 1),
                    Entry::Separator,
                    Entry::caution('r', "revert", "", 2),
                    Entry::item('y', "copy", "", 3),
                ],
            },
        )
    }

    #[test]
    fn letters_run_their_entry() {
        let mut m = menu();
        assert_eq!(m.key(Key::Char('R')), Outcome::Run(2));
        assert_eq!(m.key(Key::Char('z')), Outcome::None);
    }

    #[test]
    fn an_entry_with_a_cross_is_removed_or_run() {
        let mut m = State::open(
            Point::ORIGIN,
            Menu {
                title: "t".into(),
                entries: vec![
                    Entry::item('1', "new", "", 1),
                    Entry::item('2', "old", "", 2).removable(20),
                ],
            }
            .map(|n: u8| u32::from(n)),
        );
        assert_eq!(m.update(Message::Pick(1)), Outcome::Run(2));
        assert_eq!(m.update(Message::Remove(1)), Outcome::Run(20));
        assert_eq!(m.remove_active(), Outcome::None, "nothing chosen");
        let _ = m.key(Key::Down);
        assert_eq!(m.remove_active(), Outcome::None, "nothing to remove");
        let _ = m.key(Key::Down);
        assert_eq!(m.remove_active(), Outcome::Run(20));
        assert_eq!(m.key(Key::Char('2')), Outcome::Run(2));
    }

    #[test]
    fn arrows_skip_separators_and_wrap() {
        let mut m = menu();
        assert_eq!(m.key(Key::Enter), Outcome::None, "nothing chosen yet");
        let _ = m.key(Key::Down);
        let _ = m.key(Key::Down);
        assert_eq!(m.key(Key::Enter), Outcome::Run(2));
        let _ = m.key(Key::Down);
        let _ = m.key(Key::Down);
        assert_eq!(m.key(Key::Enter), Outcome::Run(1), "wraps to the top");
        let _ = m.key(Key::Up);
        assert_eq!(m.key(Key::Enter), Outcome::Run(3));
    }

    #[test]
    fn headings_take_a_row_but_are_never_chosen() {
        let t = crate::theme::preset("dark");
        let plain = menu();
        let mut headed = menu();
        headed.menu.entries.insert(0, Entry::Heading("AGENTS"));
        assert!(headed.extent(&t).1 > plain.extent(&t).1);
        let _ = headed.key(Key::Down);
        assert_eq!(headed.key(Key::Enter), Outcome::Run(1));
    }

    #[test]
    fn a_disabled_entry_keeps_its_row_but_never_runs() {
        let t = crate::theme::preset("dark");
        let mut m = menu();
        let height = m.extent(&t).1;
        let first = m.menu.entries.remove(0);
        m.menu.entries.insert(0, first.enabled(false));
        assert!((m.extent(&t).1 - height).abs() < f32::EPSILON);
        assert_eq!(m.key(Key::Char('b')), Outcome::None);
        assert_eq!(m.update(Message::Pick(0)), Outcome::None);
        let _ = m.key(Key::Down);
        assert_eq!(m.key(Key::Enter), Outcome::Run(2), "the arrows skip it");
    }

    #[test]
    fn maps_messages() {
        let m = menu().menu.map(|n| u32::from(n) * 10);
        assert!(matches!(
            m.entries[2],
            Entry::Item {
                on: 20,
                tone: Tone::Caution,
                ..
            }
        ));
    }

    fn keys(m: &Menu<u8>) -> String {
        m.entries
            .iter()
            .map(|e| match e {
                Entry::Item { key, .. } => *key,
                Entry::Separator => '-',
                Entry::Heading(_) => '#',
            })
            .collect()
    }

    #[test]
    fn an_added_group_goes_above_the_caution_group() {
        let mut m = Menu {
            title: "t".into(),
            entries: vec![
                Entry::item('b', "branch", "", 1),
                Entry::Separator,
                Entry::item('y', "copy", "", 3),
                Entry::Separator,
                Entry::caution('d', "delete", "", 4),
            ],
        };
        m.add_group([Entry::item('j', "jira", "", 5)]);
        assert_eq!(keys(&m), "b-y-j-d");
        assert!(m.caution_last());
    }

    #[test]
    fn an_added_group_goes_last_without_a_caution_group() {
        let mut m = Menu {
            title: "t".into(),
            entries: vec![Entry::item('b', "branch", "", 1)],
        };
        m.add_group([Entry::item('j', "jira", "", 5)]);
        assert_eq!(keys(&m), "b-j");
        let mut only_danger = Menu {
            title: "t".into(),
            entries: vec![Entry::delete('d', "delete", "", 4)],
        };
        only_danger.add_group([Entry::item('j', "jira", "", 5)]);
        assert_eq!(keys(&only_danger), "j-d");
    }

    #[test]
    fn caution_last_spots_a_caution_item_in_the_middle() {
        assert!(!menu().menu.caution_last(), "revert sits above copy");
        let ordered = |entries| {
            Menu {
                title: String::new(),
                entries,
            }
            .caution_last()
        };
        let copy = || Entry::item('y', "copy", "", 1);
        let delete = || Entry::delete('d', "delete", "", 2);
        assert!(ordered(vec![copy(), delete()]));
        assert!(!ordered(vec![delete(), copy()]), "a deletion counts too");
    }

    #[test]
    fn leaving_an_entry_clears_its_highlight_only() {
        let mut m = menu();
        let _ = m.update(Message::Hover(0));
        let _ = m.update(Message::Hover(2));
        let _ = m.update(Message::Unhover(0));
        assert_eq!(m.active, Some(2), "a late exit from the last entry");
        let _ = m.update(Message::Unhover(2));
        assert_eq!(m.active, None);
        assert_eq!(m.key(Key::Enter), Outcome::None);
    }

    #[test]
    fn the_menu_stays_inside_the_window() {
        let size = Size::new(800.0, 600.0);
        let at = |x, y| place(Some(Point::new(x, y)), 200.0, 300.0, size);
        assert_eq!(at(10.0, 20.0), Point::new(10.0, 20.0));
        assert_eq!(at(700.0, 20.0), Point::new(596.0, 20.0), "shifted left");
        assert_eq!(at(10.0, 500.0), Point::new(10.0, 200.0), "opens upwards");
        assert_eq!(at(10.0, 200.0), Point::new(10.0, 200.0), "fits exactly");
        assert_eq!(
            place(None, 200.0, 300.0, size),
            Point::new(300.0, 100.0),
            "centered from the keyboard"
        );
    }

    #[test]
    fn shortcuts_get_a_column_of_their_own() {
        let t = crate::theme::preset("dark");
        let plain = menu();
        let mut with_keys = menu();
        let Some(Entry::Item { shortcut, .. }) = with_keys.menu.entries.first_mut() else {
            panic!("an item first");
        };
        *shortcut = Some("⌘B".into());
        let (narrow, height) = plain.extent(&t);
        let (wide, same) = with_keys.extent(&t);
        assert!(wide > narrow, "{wide} > {narrow}");
        assert!((height - same).abs() < f32::EPSILON, "no extra row");
        assert!(matches!(
            Entry::caution('d', "delete", "", 1).shortcut("⌫"),
            Entry::Item {
                tone: Tone::Caution,
                shortcut: Some(_),
                ..
            }
        ));
        assert!(matches!(
            Entry::<u8>::Separator.shortcut("⌫"),
            Entry::Separator
        ));
    }
}
