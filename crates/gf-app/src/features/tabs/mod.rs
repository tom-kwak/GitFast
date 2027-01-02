//! Tab bar: one tab per project, tmux-style: the open worktrees of a
//! repository share it (see [`Project`]). Tabs are switched by click, ⌘1–9
//! or ⌘⇧[ / ⌘⇧]; ⌃⇥ (most recently used, see `tab_switcher`) goes through
//! every worktree. `×` closes every worktree of a tab, ⌘W the one shown. Many
//! tabs draw compact and scroll sideways; once they do not fit, `▾ N tabs`
//! lists them (⌘P at any time, see `tab_list`). A tab is moved by
//! dragging it like a browser tab (it follows the cursor, the others make
//! room; see `widgets::reorder`) or with ⌘⌥⇧[ / ⌘⌥⇧]. A right-click opens
//! the tab's menu (its folder, close).

use crate::theme::space;
use std::ops::Range;
use std::path::Path;

use iced::widget::{button, container, mouse_area, row, scrollable};
use iced::{Element, Length};

use crate::features::tree_menu;
use crate::repo_tab::RepoTab;
use crate::theme::{Tokens, style};
use crate::widgets::dropdown::dropdown_wide;
use crate::widgets::overflow::overflow;
use crate::widgets::reorder::Reorder;
use crate::widgets::{self, format};

#[derive(Debug, Clone)]
pub enum Message {
    /// Shows the worktree at this index of the open ones.
    Select(usize),
    /// `×` on the tab that shows this worktree: closes its whole project.
    Close(usize),
    /// Right-click on a tab: the menu of the worktree it shows.
    Menu(usize),
    /// `▾` on the tab that shows this worktree: open (or close) the list of
    /// its project's worktrees.
    Trees(usize),
    Tree(tree_menu::Message),
    Open,
    Settings,
    /// `▾ N tabs`: open (or close) the list of them.
    List,
    /// The project at `from` was dragged to position `to` (positions in the
    /// tab bar, not worktree indices).
    Moved(usize, usize),
}

/// A tab of the bar: the open worktrees of one repository, which are next to
/// each other in the app's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Its worktrees, as indices into the open ones.
    pub trees: Range<usize>,
    /// The worktree the tab names and a click goes to: the active one, or
    /// the one used last.
    pub shown: usize,
}

/// The tab bar's projects. `keys` tells the repository of each open worktree,
/// `recent` lists their indices, most recently used first.
pub fn projects<K: PartialEq>(keys: &[K], active: usize, recent: &[usize]) -> Vec<Project> {
    let mut projects = Vec::new();
    let mut start = 0;
    for trees in keys.chunk_by(PartialEq::eq) {
        let trees = start..start + trees.len();
        start = trees.end;
        let shown = if trees.contains(&active) {
            active
        } else {
            let last = recent.iter().copied().find(|i| trees.contains(i));
            last.unwrap_or(trees.start)
        };
        projects.push(Project { trees, shown });
    }
    projects
}

/// Whether the tab of `project` has a list of worktrees to offer: more than
/// one is open, or could be.
fn has_trees(tabs: &[RepoTab], project: &Project) -> bool {
    let snapshot = tabs[project.shown].snapshot.as_ref();
    project.trees.len() > 1
        || snapshot.is_some_and(|snap| {
            let mut trees = snap.worktrees.iter().filter(|w| !w.bare && !w.prunable);
            trees.nth(1).is_some()
        })
}

/// The tooltip of the tab at position `i`: where its worktree is, its branch
/// and its keys; first, which of its worktrees has an agent waiting.
fn hint(tabs: &[RepoTab], project: &Project, i: usize) -> String {
    let tab = &tabs[project.shown];
    let mut hint = format::tilde(tab.repo.cwd());
    let asking: Vec<String> = tabs[project.trees.clone()]
        .iter()
        .filter(|tab| tab.terminal.asking())
        .map(|tab| tab.head_label().unwrap_or_else(|| tab.name()))
        .collect();
    if !asking.is_empty() {
        let asking = asking.join(", ");
        hint = format!("an agent is waiting for approval in {asking} · {hint}");
    }
    if let Some(b) = tab.head_label() {
        hint = format!("{hint} ⎇ {b}");
    }
    if i < 9 {
        hint = format!("{hint} · ⌘{} to switch", i + 1);
    }
    hint = match project.trees.len() {
        1 => format!("{hint} · ⌘W to close"),
        open => format!("{hint} · ⌘W closes this worktree, × all {open}"),
    };
    format!("{hint} · drag (or ⌘⌥⇧[ ⌘⌥⇧]) to move")
}

/// Id of the scrollable tab strip (scrolled to keep the active tab in view).
pub const BAR_ID: &str = "gf-tab-bar";

/// Tabs from this many on are drawn compact (inactive names shortened).
const COMPACT_FROM: usize = 5;

/// The folder of the repository a worktree belongs to.
pub fn project_folder(tab: &RepoTab) -> &Path {
    if !tab.repo.is_linked_worktree() {
        return tab.repo.cwd();
    }
    // A linked worktree is named after its project: both backends put the
    // main worktree (or bare repository) first.
    let common = tab.repo.common_dir();
    tab.snapshot
        .as_ref()
        .and_then(|snap| snap.worktrees.first())
        .map(|worktree| worktree.path.as_path())
        .unwrap_or_else(|| {
            if common.ends_with(".git") {
                common.parent().unwrap_or(common)
            } else {
                common
            }
        })
}

/// The name of the repository a worktree belongs to.
pub fn project_name(tab: &RepoTab) -> String {
    if !tab.repo.is_linked_worktree() {
        return tab.name();
    }
    project_folder(tab)
        .file_name()
        .map_or_else(|| tab.name(), |name| name.to_string_lossy().into_owned())
}

/// `project ⎇ branch`; `compact`: both shortened.
pub fn title(tab: &RepoTab, compact: bool) -> String {
    let shorten = |text: String| {
        if compact {
            format::truncate(&text, 16)
        } else {
            text
        }
    };
    let name = shorten(project_name(tab));
    match tab.head_label() {
        Some(head) => format!("{name} ⎇ {}", shorten(head)),
        None => name,
    }
}

/// Height of a line of text (iced's default line height).
fn line_height(t: &Tokens) -> f32 {
    t.font_size * 1.3
}

/// The branch in a tab; its mark is an icon where the look draws them.
fn head_label<'a>(t: &Tokens, head: &str) -> Element<'a, Message> {
    let label = format!("⎇ {head}");
    if t.look.line_icons {
        widgets::icon_text(t, &label, t.font_size, t.dim, None)
    } else {
        widgets::mono(t, label).into()
    }
}

/// `⎇ main ▾`, which opens the list of the project's worktrees. On the
/// active tab the branch is part of the button. On one behind, only the `▾`
/// is: a click on its branch still goes to the tab. Both are as wide, so
/// that no tab moves when another is shown.
fn trees_button<'a>(
    t: &'a Tokens,
    head: Option<Element<'a, Message>>,
    shown: usize,
    is_active: bool,
    open: bool,
) -> Element<'a, Message> {
    let mark: Element<'_, Message> = if t.look.line_icons {
        widgets::glyph(t, "▾", if is_active { t.fg } else { t.dim })
    } else {
        widgets::mono(t, "▾").into()
    };
    let part = |content: Element<'a, Message>| {
        button(container(content).center_y(line_height(t)))
            .padding([0.0, space::XS])
            .style(style::tab_part(t, is_active, open))
            .on_press(Message::Trees(shown))
    };
    let middle = iced::Alignment::Center;
    if is_active {
        part(row![head, mark].spacing(space::XS).align_y(middle).into()).into()
    } else {
        row![head, part(mark)]
            .padding(iced::Padding::ZERO.left(4))
            .align_y(middle)
            .into()
    }
}

/// `▾ N tabs`, which opens the list of them.
fn list_button<'a>(t: &'a Tokens, n: usize, open: bool) -> Element<'a, Message> {
    let count = format!("▾ {n} tabs");
    let label: Element<'_, Message> = if t.look.neutral_controls {
        row![widgets::label(t, &count, t.dim), widgets::dim(t, "⌘P")]
            .spacing(space::S)
            .align_y(iced::Alignment::Center)
            .into()
    } else {
        widgets::label(t, &format!("{count} ⌘P"), t.dim)
    };
    let button = button(label)
        .padding(t.pad(2.0, 8.0))
        .style(style::tab(t, open))
        .on_press(Message::List);
    let hint = "all tabs in a list, type to filter · ⌘⇧[ ⌘⇧] left / right tab · ⌘1–9";
    widgets::tip(t, button, hint.into())
}

/// `trees`: the open list of worktrees and the position of its tab.
pub fn view<'a>(
    t: &'a Tokens,
    tabs: &'a [RepoTab],
    projects: &[Project],
    active: usize,
    list_open: bool,
    trees_open: Option<(usize, Element<'a, Message>)>,
) -> Element<'a, Message> {
    let (open_at, mut trees_list) = trees_open.unzip();
    let compact = projects.len() >= COMPACT_FROM;
    let mut items = Vec::with_capacity(projects.len());
    for (i, project) in projects.iter().enumerate() {
        let (shown, trees) = (project.shown, &tabs[project.trees.clone()]);
        let is_active = project.trees.contains(&active);
        // A neutral look leaves the number to the tooltip.
        let shortcut = if i < 9 && !t.look.neutral_controls {
            format!("{}:", i + 1)
        } else {
            String::new()
        };
        let name = title(&tabs[shown], compact && !is_active);
        let asking = trees.iter().any(|tab| tab.terminal.asking()).then(|| {
            // On a tab filled with the accent a yellow mark is lost.
            if is_active && !t.look.soft_tabs {
                widgets::mono(t, "?")
            } else {
                widgets::colored(t, "?", t.warning())
            }
        });
        let open = open_at == Some(i);
        let (name, head) = match name.split_once(" ⎇ ") {
            Some((name, head)) => (name, Some(head)),
            None => (&*name, None),
        };
        let name = widgets::mono(t, format!("{shortcut}{name}"));
        let head = head.map(|head| head_label(t, head));
        let head: Option<Element<'_, Message>> = if has_trees(tabs, project) {
            Some(trees_button(t, head, shown, is_active, open))
        } else {
            head.map(|head| container(head).padding([0.0, space::XS]).into())
        };
        // Inside the tab's own button, so the tab lights up as one; it takes
        // the click itself: the tab is not shown first.
        let close = widgets::close_mark(t, if is_active { t.fg } else { t.dim });
        let close = button(container(close).center_y(line_height(t)))
            .padding([0.0, space::XS])
            .style(style::tab_part(t, is_active, false))
            .on_press(Message::Close(shown));
        let chip = button(
            row![asking, name, head, close]
                .spacing(space::XS)
                .height(line_height(t))
                .align_y(iced::Alignment::Center),
        )
        .padding(iced::Padding {
            right: 4.0,
            ..t.pad(2.0, 8.0)
        })
        .style(style::tab(t, is_active))
        .on_press(Message::Select(shown));
        let item = mouse_area(chip).on_right_press(Message::Menu(shown));
        // The hint would lie over the open list.
        let item = if open {
            item.into()
        } else {
            widgets::tip(t, item, hint(tabs, project, i))
        };
        let list = if open { trees_list.take() } else { None };
        items.push(dropdown_wide(
            item,
            list,
            tree_menu::width(t),
            Message::Tree(tree_menu::Message::Dismiss),
        ));
    }
    // A picked-up tab is shown at once, like a browser tab.
    let shown: Vec<usize> = projects.iter().map(|project| project.shown).collect();
    let bar = Reorder::new(items)
        .spacing(1.0)
        .on_pick(move |i| Message::Select(shown[i]))
        .on_drop(Message::Moved);
    let strip = scrollable(bar)
        .id(BAR_ID)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(2).scroller_width(2),
        ));
    // The strip takes the room left; `+ open` (at the far right) stays visible.
    let strip = overflow(strip, list_button(t, projects.len(), list_open), 4.0);
    let mut line = row![strip]
        .spacing(space::XS)
        .align_y(iced::Alignment::Center);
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

    fn project(trees: Range<usize>, shown: usize) -> Project {
        Project { trees, shown }
    }

    #[test]
    fn worktrees_of_a_repository_share_a_tab() {
        let shown = projects(&["gf", "gf", "gf", "api"], 1, &[1, 3, 0, 2]);
        assert_eq!(shown, [project(0..3, 1), project(3..4, 3)]);
        assert!(projects::<&str>(&[], 0, &[]).is_empty());
    }

    #[test]
    fn a_tab_behind_shows_the_worktree_used_last() {
        let keys = ["gf", "gf", "gf", "api"];
        assert_eq!(projects(&keys, 3, &[3, 2, 0, 1])[0].shown, 2);
        assert_eq!(projects(&keys, 3, &[3])[0].shown, 0, "none used yet");
    }
}
