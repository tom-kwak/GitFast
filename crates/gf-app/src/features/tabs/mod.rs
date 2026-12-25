//! Tab bar: one tab per open repository, tmux-style. Tabs are switched by
//! click, ⌘1–9, ⌘⇧[ / ⌘⇧], ⌃⇥ (most recently used, see `tab_switcher`)
//! or the `▾ N tabs` dropdown (⌘P, see `tab_list`), and closed by `×` or
//! ⌘W. Many tabs scroll sideways and draw compact. A tab is moved by
//! dragging it like a browser tab (it follows the cursor, the others make
//! room; see `widgets::reorder`) or with ⌘⌥⇧[ / ⌘⌥⇧]. A right-click opens
//! the tab's menu (close, close others, its folder).

use iced::widget::{button, container, mouse_area, row, scrollable};
use iced::{Element, Length};

use crate::repo_tab::RepoTab;
use crate::theme::{Tokens, style};
use crate::widgets::reorder::Reorder;
use crate::widgets::{self, format};

#[derive(Debug, Clone)]
pub enum Message {
    Select(usize),
    Close(usize),
    /// Right-click on tab `i`: its menu.
    Menu(usize),
    Open,
    Settings,
    /// `▾ N tabs`: open (or close) the tab dropdown.
    List,
    /// Tab `from` was dragged to position `to`.
    Moved(usize, usize),
}

/// Where the tab at `i` is after the tab at `from` moved to `to`.
pub fn index_after_move(i: usize, from: usize, to: usize) -> usize {
    if i == from {
        to
    } else if from < i && i <= to {
        i - 1
    } else if to <= i && i < from {
        i + 1
    } else {
        i
    }
}

/// The tooltip of tab `i`: where it is, its branch and its keys.
fn hint(tab: &RepoTab, i: usize) -> String {
    let mut hint = format::tilde(tab.repo.cwd());
    if tab.terminal.asking() {
        hint = format!("an agent is waiting for approval · {hint}");
    }
    if let Some(b) = tab.head_label() {
        hint = format!("{hint} ⎇ {b}");
    }
    if i < 9 {
        hint = format!("{hint} · ⌘{} to switch · ⌘W to close", i + 1);
    }
    format!("{hint} · drag (or ⌘⌥⇧[ ⌘⌥⇧]) to move")
}

/// Id of the scrollable tab strip (scrolled to keep the active tab in view).
pub const BAR_ID: &str = "gf-tab-bar";

/// Tabs from this many on are drawn compact (inactive names shortened).
const COMPACT_FROM: usize = 5;

fn title(tab: &RepoTab, compact: bool) -> String {
    let shorten = |text: &str| {
        if compact {
            format::truncate(text, 16)
        } else {
            text.to_owned()
        }
    };
    let name = if tab.repo.is_linked_worktree() {
        // A linked worktree is named after its project: both backends put
        // the main worktree (or bare repository) first.
        let common = tab.repo.common_dir();
        let project = tab
            .snapshot
            .as_ref()
            .and_then(|snap| snap.worktrees.first())
            .map(|worktree| worktree.path.as_path())
            .unwrap_or_else(|| {
                if common.ends_with(".git") {
                    common.parent().unwrap_or(common)
                } else {
                    common
                }
            });
        project
            .file_name()
            .map(|name| shorten(&name.to_string_lossy()))
            .unwrap_or_else(|| shorten(&tab.name()))
    } else {
        shorten(&tab.name())
    };
    match tab.head_label() {
        Some(head) => format!("{name} ⎇ {}", shorten(&head)),
        None => name,
    }
}

/// Height of a line of text (iced's default line height).
fn line_height(t: &Tokens) -> f32 {
    t.font_size * 1.3
}

/// A tab's title; its branch mark is an icon where the look draws them.
fn title_label<'a>(t: &Tokens, title: String) -> Element<'a, Message> {
    match title.split_once(" ⎇ ").filter(|_| t.look.line_icons) {
        Some((name, head)) => row![
            widgets::mono(t, name.to_owned()),
            widgets::icon_text(t, &format!("⎇ {head}"), t.font_size, t.dim, None),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center)
        .into(),
        None => widgets::mono(t, title).into(),
    }
}

pub fn view<'a>(
    t: &'a Tokens,
    tabs: &'a [RepoTab],
    active: usize,
    list_open: bool,
) -> Element<'a, Message> {
    let compact = tabs.len() >= COMPACT_FROM;
    let mut items = Vec::with_capacity(tabs.len());
    for (i, tab) in tabs.iter().enumerate() {
        let is_active = i == active;
        // A neutral look leaves the number to the tooltip.
        let shortcut = if i < 9 && !t.look.neutral_controls {
            format!("{}:", i + 1)
        } else {
            String::new()
        };
        let name = title(tab, compact && !is_active);
        let asking = tab
            .terminal
            .asking()
            .then(|| widgets::colored(t, "?", t.warning()));
        // Inside the tab's own button, so the tab lights up as one; it takes
        // the click itself: the tab is not shown first.
        let close = widgets::close_mark(t, if is_active { t.fg } else { t.dim });
        let close = button(container(close).center_y(line_height(t)))
            .padding([0, 4])
            .style(style::tab_close(t, is_active))
            .on_press(Message::Close(i));
        let chip = button(
            row![asking, title_label(t, format!("{shortcut}{name}")), close]
                .spacing(4)
                .height(line_height(t))
                .align_y(iced::Alignment::Center),
        )
        .padding(iced::Padding {
            right: 4.0,
            ..t.pad(2.0, 8.0)
        })
        .style(style::tab(t, is_active))
        .on_press(Message::Select(i));
        let item = mouse_area(chip).on_right_press(Message::Menu(i));
        items.push(widgets::tip(t, item, hint(tab, i)));
    }
    // A picked-up tab is shown at once, like a browser tab.
    let bar = Reorder::new(items)
        .spacing(1.0)
        .on_pick(Message::Select)
        .on_drop(Message::Moved);
    let strip = scrollable(bar)
        .id(BAR_ID)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(2).scroller_width(2),
        ))
        .width(Length::Fill);
    // The strip takes the room left; the tab dropdown and `+ open` (at the
    // far right) stay visible.
    let mut line = row![strip].spacing(4).align_y(iced::Alignment::Center);
    if tabs.len() > 1 {
        line = line.push(widgets::tip(
            t,
            button(if t.look.neutral_controls {
                let count = format!("▾ {} tabs", tabs.len());
                row![widgets::label(t, &count, t.dim), widgets::dim(t, "⌘P")]
                    .spacing(6)
                    .align_y(iced::Alignment::Center)
                    .into()
            } else {
                widgets::label(t, &format!("▾ {} tabs ⌘P", tabs.len()), t.dim)
            })
            .padding(t.pad(2.0, 8.0))
            .style(style::tab(t, list_open))
            .on_press(Message::List),
            "all tabs in a list, type to filter · ⌃⇥ previous tab · ⌘⇧[ ⌘⇧] left / right · ⌘1–9"
                .into(),
        ));
    }
    if !tabs.is_empty() {
        line = line.push(widgets::toolbar_button(
            t,
            "+ open",
            Some("⌘O"),
            Some(Message::Open),
        ));
    }
    line = line.push(widgets::tip(
        t,
        widgets::toolbar_button(t, "Settings", Some("⌘,"), Some(Message::Settings)),
        "Open app settings (⌘,)".into(),
    ));

    container(line)
        .padding(t.pad(2.0, 4.0))
        .width(Length::Fill)
        .style(style::bar(t))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_tabs_shift_to_make_room_for_the_moved_one() {
        // a b c d, b → after d: a c d b
        let after: Vec<_> = (0..4).map(|i| index_after_move(i, 1, 3)).collect();
        assert_eq!(after, [0, 3, 1, 2]);
        // a b c d, d → before a: d a b c
        let after: Vec<_> = (0..4).map(|i| index_after_move(i, 3, 0)).collect();
        assert_eq!(after, [1, 2, 3, 0]);
        assert_eq!(index_after_move(2, 1, 1), 2);
    }
}
