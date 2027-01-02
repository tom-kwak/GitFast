//! The tab bar with the worktrees of a repository in one tab.

use std::path::{Path, PathBuf};

use iced::keyboard;

use super::keyboard_tests::{chord, press};
use super::repo_tabs::TabAction;
use super::ui_sweep::{Fixture, Ui};
use super::{Message, OpenView};
use crate::app::events::Shortcut;
use crate::features::tabs::{self, Project};
use crate::features::tree_menu;
use crate::nav::Key;

/// A repository with the linked worktrees `dark-mode` and `pricing`, all
/// three open, then another repository, which is shown.
async fn two_projects(folder: &Path) -> Ui {
    let trees: Vec<PathBuf> = ["dark-mode", "pricing"].map(|n| folder.join(n)).into();
    let mut ui = Ui::open_with(|repo| {
        for tree in &trees {
            let name = tree.file_name().expect("name").to_string_lossy();
            let branch = format!("feat/{name}");
            let path = tree.to_str().expect("path");
            repo.git(&["worktree", "add", "-q", "-b", &branch, path]);
        }
    })
    .await;
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    for path in [trees[0].clone(), path, trees[1].clone()] {
        let _ = ui.send(Message::Open(path)).await;
    }
    let _ = ui.send(select(3)).await;
    ui
}

fn select(i: usize) -> Message {
    Message::Tabs(tabs::Message::Select(i))
}

/// Closes worktree `i` only.
async fn close_tree(ui: &mut Ui, i: usize) {
    let repo = ui.app.tabs[i].repo.id();
    let _ = ui.send(Message::TabAction(repo, TabAction::Close)).await;
}

fn heads(ui: &Ui) -> Vec<String> {
    let heads = ui.app.tabs.iter().map(|t| t.head_label());
    heads.map(Option::unwrap_or_default).collect()
}

fn shown(ui: &Ui) -> Vec<usize> {
    ui.app.projects().iter().map(|p| p.shown).collect()
}

#[tokio::test]
async fn a_worktree_opens_next_to_the_others_of_its_repository() {
    let folder = tempfile::tempdir().expect("folder");
    let ui = two_projects(folder.path()).await;
    assert_eq!(heads(&ui)[..3], ["main", "feat/dark-mode", "feat/pricing"]);
    let trees: Vec<_> = ui.app.projects().into_iter().map(|p| p.trees).collect();
    assert_eq!(trees, [0..3, 3..4]);
}

#[tokio::test]
async fn a_worktree_opened_behind_leaves_the_shown_tab_shown() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let before = ui.app.active_tab().expect("a tab").repo.id();
    let path = folder.path().join("agent");
    let main = ui.fixture.repo.path().to_path_buf();
    let made = std::process::Command::new("git")
        .current_dir(main)
        .args(["worktree", "add", "-q", "-b", "agent"])
        .arg(&path)
        .status();
    assert!(made.expect("git").success());
    let _ = ui.app.update(Message::Key(Shortcut::TabList));
    assert!(ui.app.tab_list.is_some());

    let open = ui.app.open_repository(path, OpenView::Behind);
    let _ = ui.finish(open).await;
    assert_eq!(ui.app.projects()[0].trees, 0..4);
    assert_eq!(ui.app.active, 4, "pushed along");
    assert_eq!(ui.app.active_tab().expect("a tab").repo.id(), before);
    let list = ui.app.tab_list.as_ref().expect("the list stays open");
    assert_eq!(list.selected(), Some(1), "on the same project");
}

#[tokio::test]
async fn a_project_is_gone_to_at_the_worktree_used_last() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.send(select(1)).await;
    let _ = ui.send(Message::Key(Shortcut::SelectTab(1))).await;
    assert_eq!(ui.app.active, 3, "⌘2 is the second project");
    assert_eq!(shown(&ui), [1, 3]);
    let _ = ui.send(Message::Key(Shortcut::NextTab)).await;
    assert_eq!(ui.app.active, 1, "wraps to the first project");
    let _ = ui.send(Message::Key(Shortcut::SelectTab(2))).await;
    assert_eq!(ui.app.active, 1, "there is no third project");

    // ⌃⇥ still goes through the worktrees.
    let _ = ui.send(select(2)).await;
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    let cycle = Shortcut::CycleTab { back: false };
    let _ = ui.send(Message::Key(cycle)).await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    assert_eq!(ui.app.active, 1);
}

#[tokio::test]
async fn a_project_moves_with_all_its_worktrees() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.send(select(1)).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Moved(0, 1))).await;
    assert_eq!(heads(&ui)[1..], ["main", "feat/dark-mode", "feat/pricing"]);
    let first = Project {
        trees: 0..1,
        shown: 0,
    };
    let second = Project {
        trees: 1..4,
        shown: 2,
    };
    assert_eq!(ui.app.projects(), [first, second]);
    assert_eq!(ui.app.active, 2, "the same worktree stays shown");
    let _ = ui
        .send(Message::Key(Shortcut::MoveTab { right: false }))
        .await;
    assert_eq!(ui.app.projects()[0].trees, 0..3);
    assert_eq!(ui.app.active, 1);
}

/// The branches the open list shows, the highlighted one marked.
fn listed(ui: &Ui) -> Vec<String> {
    let Some(menu) = &ui.app.tree_menu else {
        return Vec::new();
    };
    let rows = ui.app.tree_rows(&menu.repo);
    let on = menu.selected(&rows).cloned();
    let text = |row: &tree_menu::Row| {
        let mark = if Some(row) == on.as_ref() { ">" } else { "" };
        let closed = if row.tab.is_none() { " (closed)" } else { "" };
        format!("{mark}{}{closed}", row.label)
    };
    rows.iter().map(text).collect()
}

#[tokio::test]
async fn the_mark_on_a_tab_lists_its_worktrees_and_a_click_goes_to_one() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    // On a tab behind, its branch still goes to it.
    let _ = ui.click("feat/pricing").await;
    assert_eq!(ui.app.active, 2);
    assert!(ui.app.tree_menu.is_none());
    let _ = ui.send(select(3)).await;
    let _ = ui.click("▾").await;
    assert_eq!(ui.app.active, 3, "looking is not going there");
    assert_eq!(listed(&ui), ["main", "feat/dark-mode", ">feat/pricing"]);

    let _ = ui.click("feat/dark-mode").await;
    assert_eq!(ui.app.active, 1);
    assert!(ui.app.tree_menu.is_none());

    // The mark closes the list again, and so does a press elsewhere.
    let _ = ui.click("▾").await;
    assert!(ui.app.tree_menu.is_some());
    let _ = ui.click("▾").await;
    assert!(ui.app.tree_menu.is_none());
    let _ = ui.click("▾").await;
    let at = iced::Point::new(900.0, 600.0);
    let pressed = iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left);
    let _ = ui.mouse(at, pressed).await;
    assert!(ui.app.tree_menu.is_none());
}

#[tokio::test]
async fn the_list_is_driven_by_keys() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.click("▾").await;
    press(&mut ui, Key::Up).await;
    press(&mut ui, Key::Up).await;
    press(&mut ui, Key::Up).await;
    assert_eq!(listed(&ui)[0], ">main");
    press(&mut ui, Key::Enter).await;
    assert_eq!(ui.app.active, 0);
    assert!(ui.app.tree_menu.is_none());

    let _ = ui.click("▾").await;
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.tree_menu.is_none());

    // The branch on the active tab is part of the button.
    let tab = (ui.targets().into_iter())
        .find(|t| t.label == "main" && t.at.y < 40.0)
        .expect("the branch on its tab");
    let _ = ui.click_at(&tab, iced::mouse::Button::Left).await;
    assert!(ui.app.tree_menu.is_some());
    chord(&mut ui, Shortcut::Escape).await;

    // Any other shortcut does what it does.
    let _ = ui.click("▾").await;
    chord(&mut ui, Shortcut::SelectTab(1)).await;
    assert!(ui.app.tree_menu.is_none());
    assert_eq!(ui.app.active, 3);
}

#[tokio::test]
async fn a_worktree_closed_in_the_list_keeps_its_place_and_opens_again() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.click("▾").await;
    press(&mut ui, Key::Up).await;
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(
        listed(&ui),
        ["main", ">feat/dark-mode (closed)", "feat/pricing"]
    );
    assert!(
        folder.path().join("dark-mode").exists(),
        "only its tab went"
    );

    // Nothing is left to close there.
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(ui.app.tabs.len(), 3);

    press(&mut ui, Key::Enter).await;
    assert!(ui.app.tree_menu.is_none());
    assert_eq!(heads(&ui)[ui.app.active], "feat/dark-mode");
    let _ = ui.click("▾").await;
    assert_eq!(
        listed(&ui),
        ["main", ">feat/dark-mode", "feat/pricing"],
        "where it was, though its tab is the last"
    );
    chord(&mut ui, Shortcut::Escape).await;

    // The main tree comes back first.
    close_tree(&mut ui, 0).await;
    let main = ui.fixture.repo.path().to_path_buf();
    let _ = ui.send(Message::Open(main)).await;
    assert_eq!(heads(&ui)[0], "main");
    assert_eq!(ui.app.active, 0);
}

#[tokio::test]
async fn the_cross_in_a_row_closes_that_worktree_and_does_not_go_to_it() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.click("▾").await;
    let targets = ui.targets();
    let row = targets.iter().find(|t| t.label == "feat/dark-mode");
    let y = row.expect("its row").at.y;
    let cross = targets
        .iter()
        .find(|t| t.label == "×" && (t.at.y - y).abs() < 4.0)
        .expect("its cross");
    let _ = ui.click_at(cross, iced::mouse::Button::Left).await;
    assert_eq!(
        listed(&ui),
        ["main", "feat/dark-mode (closed)", ">feat/pricing"]
    );
    assert_eq!(heads(&ui)[ui.app.active], "main", "of the other project");
    assert_eq!(ui.app.active, 2);
}

#[tokio::test]
async fn one_open_worktree_still_offers_the_others() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    for _ in 0..2 {
        close_tree(&mut ui, 0).await;
    }
    assert!(ui.shows("▾"));
    let _ = ui.send(Message::Tabs(tabs::Message::Trees(0))).await;
    assert_eq!(listed(&ui).len(), 3);
    // Its last one closed: no tab is left to hang from.
    chord(&mut ui, Shortcut::CloseTab).await;
    assert!(ui.app.tree_menu.is_none());
    assert_eq!(ui.app.projects().len(), 1);
}

#[tokio::test]
async fn a_window_over_the_tabs_closes_the_list() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.click("▾").await;
    let _ = ui.send(Message::OpenPicker).await;
    assert!(ui.app.tree_menu.is_none());
}

#[tokio::test]
async fn closing_the_shown_worktree_goes_to_the_one_used_before_in_its_project() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    // The other project was used more recently than `main`.
    for i in [2, 3, 0] {
        let _ = ui.send(select(i)).await;
    }
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(heads(&ui)[ui.app.active], "feat/pricing");
    assert!(ui.flash().contains("main"), "{}", ui.flash());
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(heads(&ui)[ui.app.active], "feat/dark-mode");
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(ui.app.tabs.len(), 1, "then to the other project");
    assert_eq!(ui.app.active, 0);
    chord(&mut ui, Shortcut::CloseTab).await;
    assert!(ui.app.tabs.is_empty());
}

#[tokio::test]
async fn the_cross_on_a_tab_closes_its_project() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let other = ui.app.tabs[3].repo.id();
    let _ = ui.click("×").await;
    assert_eq!(ui.app.tabs.len(), 1);
    assert_eq!(ui.app.tabs[0].repo.id(), other);
    assert_eq!(ui.app.active, 0, "still shown");
    assert!(ui.flash().contains("(3 worktrees)"), "{}", ui.flash());
    assert!(folder.path().join("pricing").exists());
}

#[tokio::test]
async fn closing_the_last_worktree_shown_goes_to_the_project_on_its_left() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let third = Fixture::new();
    let path = third.repo.path().to_path_buf();
    ui.others.push(third);
    let _ = ui.send(Message::Open(path)).await;
    // `feat/dark-mode` is what the project on the left shows.
    for i in [1, 4, 3] {
        let _ = ui.send(select(i)).await;
    }
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(heads(&ui)[ui.app.active], "feat/dark-mode");
    assert_eq!(ui.app.active, 1);
}

#[tokio::test]
async fn the_menu_of_a_tab_tells_its_worktree_from_its_project() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.send(select(1)).await;
    let tab = (ui.targets().into_iter())
        .find(|t| t.label == "feat/dark-mode" && t.at.y < 40.0)
        .expect("the branch on its tab");
    let _ = ui.click_at(&tab, iced::mouse::Button::Right).await;
    let title = ui.app.menu.as_ref().expect("a menu").title().to_owned();
    assert!(title.ends_with("⎇ feat/dark-mode"), "{title}");
    assert!(ui.shows("close project (3 worktrees)"));
    assert!(ui.shows("close projects to the right"));
    let _ = ui.click("close feat/dark-mode").await;
    assert_eq!(heads(&ui)[..2], ["main", "feat/pricing"]);

    // The others are projects, not the worktrees of this one.
    let _ = ui.right_click(&ui.app.tabs[0].name()).await;
    let _ = ui.click("close projects to the right").await;
    assert_eq!(heads(&ui), ["main", "feat/pricing"]);
    let _ = ui.right_click(&ui.app.tabs[0].name()).await;
    assert!(!ui.shows("close other projects"));
    let _ = ui.click("close project (2 worktrees)").await;
    assert!(ui.app.tabs.is_empty());
}

/// `sleep` runs in a shell of tab `i`.
#[cfg(unix)]
async fn run_in(ui: &mut Ui, i: usize) {
    let _ = ui.send(select(i)).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    let shell = ui.app.tabs[i].terminal.id().expect("a shell");
    super::ui_sweep::start_sleep(ui, shell).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
}

#[cfg(unix)]
#[test]
fn closing_a_project_asks_once_for_all_its_worktrees() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let folder = tempfile::tempdir().expect("folder");
        let mut ui = two_projects(folder.path()).await;
        run_in(&mut ui, 1).await;
        let _ = ui.send(Message::Tabs(tabs::Message::Close(1))).await;
        assert!(ui.shows("Close project"));
        assert!(ui.shows("⎇ feat/dark-mode: `sleep`"));
        assert!(ui.shows("Also closes"));
        let cancel = crate::features::dialog::Message::Cancel;
        let _ = ui.send(Message::Dialog(cancel)).await;
        assert_eq!(ui.app.tabs.len(), 4, "cancel closes none");

        // One worktree of several.
        chord(&mut ui, Shortcut::CloseTab).await;
        assert!(ui.shows("Close worktree"));
        let cancel = crate::features::dialog::Message::Cancel;
        let _ = ui.send(Message::Dialog(cancel)).await;

        let _ = ui.send(Message::Tabs(tabs::Message::Close(1))).await;
        let _ = ui.click("Close").await;
        assert_eq!(ui.app.tabs.len(), 1);
    });
}

#[tokio::test]
async fn the_list_follows_the_order_of_the_worktrees_panel() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    close_tree(&mut ui, 1).await;
    let tab = &mut ui.app.tabs[0];
    let linked = tab.worktrees.cards()[1..].iter().rev();
    let order: Vec<_> = linked.map(|card| card.tree.path.clone()).collect();
    tab.worktrees.set_order(order.clone());
    let repo = tab.repo.common_dir().to_path_buf();
    ui.app.worktree_orders.insert(repo, order);
    let _ = ui.send(select(0)).await;
    let _ = ui.click("▾").await;
    assert_eq!(
        listed(&ui),
        [">main", "feat/pricing", "feat/dark-mode (closed)"]
    );
}

#[tokio::test]
async fn the_open_window_numbers_tabs_as_the_bar_does() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.send(Message::OpenPicker).await;
    // Four worktrees are open, in two tabs.
    assert!(ui.shows("● tab 1") && ui.shows("● tab 2"));
    assert!(!ui.shows("● tab 3") && !ui.shows("● tab 4"));

    // A tab closed behind the window is no longer marked, and the others
    // move up.
    for _ in 0..3 {
        close_tree(&mut ui, 0).await;
    }
    assert!(ui.app.picker.is_some());
    assert!(ui.shows("● tab 1") && !ui.shows("● tab 2"));

    // A row goes to its own worktree, not to the one its tab shows.
    let mut ui = two_projects(folder.path().join("again").as_path()).await;
    let _ = ui.send(select(0)).await;
    let _ = ui.send(Message::OpenPicker).await;
    let pricing = ui.app.tabs[2].repo.cwd().to_path_buf();
    let recent = &ui.app.state.recent;
    let row = recent.iter().position(|p| *p == pricing).expect("listed");
    let pick = crate::features::repo_picker::Message::Pick(row);
    let _ = ui.send(Message::Picker(pick)).await;
    assert_eq!(ui.app.active, 2);
}

#[tokio::test]
async fn the_list_of_tabs_offers_projects_only() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    let _ = ui.send(select(1)).await;
    let _ = ui.send(select(3)).await;
    chord(&mut ui, Shortcut::TabList).await;
    assert!(ui.shows("⌘1") && ui.shows("⌘2") && !ui.shows("⌘3"));
    let list = ui.app.tab_list.as_ref().expect("the list");
    assert_eq!(list.selected(), Some(1));
    press(&mut ui, Key::Up).await;
    press(&mut ui, Key::Enter).await;
    assert_eq!(heads(&ui)[ui.app.active], "feat/dark-mode", "used last");

    // ⌘W closes what the row stands for: the project.
    chord(&mut ui, Shortcut::TabList).await;
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(ui.app.tabs.len(), 1);
    assert!(ui.app.tab_list.is_none(), "nothing left to choose from");

    // The worktrees of one project are not tabs to choose from.
    let main = ui.fixture.repo.path().to_path_buf();
    for path in [main, folder.path().join("pricing")] {
        let _ = ui.send(Message::Open(path)).await;
    }
    let _ = ui.send(Message::Tabs(tabs::Message::Close(0))).await;
    assert_eq!(ui.app.tabs.len(), 2);
    chord(&mut ui, Shortcut::TabList).await;
    assert!(ui.app.tab_list.is_none());
}

/// Opens other repositories until the tab bar has `n` tabs.
async fn fill_bar(ui: &mut Ui, n: usize) {
    while ui.app.projects().len() < n {
        let other = Fixture::new();
        let path = other.repo.path().to_path_buf();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
    }
}

#[tokio::test]
async fn the_tab_bar_offers_the_list_only_once_tabs_are_cut_off() {
    let folder = tempfile::tempdir().expect("folder");
    let mut ui = two_projects(folder.path()).await;
    assert!(!ui.shows("▾ 2 tabs"), "both fit");
    fill_bar(&mut ui, 14).await;
    assert!(ui.shows("▾ 14 tabs"));
    let _ = ui.click("▾ 14 tabs").await;
    assert!(ui.app.tab_list.is_some());
}

/// An agent in the shell of tab `i` that waits for an approval.
#[cfg(unix)]
async fn ask_in(ui: &mut Ui, i: usize) {
    let _ = ui.send(select(i)).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    let tab = &ui.app.tabs[i];
    let shell = tab.terminal.id().expect("a shell");
    let cwd = tab.repo.cwd().to_owned();
    for (event, extra) in [
        ("UserPromptSubmit", "prompt"),
        ("PermissionRequest", "tool_name"),
    ] {
        let payload = serde_json::json!({
            "hook_event_name": event, "session_id": "s", "cwd": cwd, extra: "Bash",
        });
        let _ = ui
            .send(Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: payload.to_string().into_bytes(),
            }))
            .await;
    }
    assert!(ui.app.tabs[i].terminal.asking());
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
}

#[cfg(unix)]
#[test]
fn an_agent_that_waits_marks_its_projects_tab_and_its_row() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let folder = tempfile::tempdir().expect("folder");
        let mut ui = two_projects(folder.path()).await;
        ask_in(&mut ui, 1).await;
        let _ = ui.send(select(0)).await;
        let _ = ui.send(select(3)).await;
        assert_eq!(shown(&ui), [0, 3], "the tab does not go to the agent");
        let _ = ui.click("▾").await;
        assert!(ui.shows("? needs approval"));
    });
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_project_tabs`
#[cfg(unix)]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_project_tabs() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let folder = tempfile::tempdir().expect("folder");
        let mut ui = two_projects(folder.path()).await;
        ask_in(&mut ui, 1).await;
        close_tree(&mut ui, 2).await;
        let _ = ui.send(select(0)).await;
        let _ = ui.send(Message::Tabs(tabs::Message::Trees(0))).await;
        for theme in [
            "studio-dark",
            "studio-light",
            "modern-dark",
            "modern-light",
            "dark",
            "light",
        ] {
            ui.app.set_theme(theme);
            ui.settle();
            ui.shoot(&dir, &format!("project-tabs-{theme}"));
            let tree_menu = ui.app.tree_menu.take();
            ui.shoot(&dir, &format!("closed-{theme}"));
            let _ = ui.send(select(2)).await;
            ui.shoot(&dir, &format!("behind-{theme}"));
            let _ = ui.send(select(0)).await;
            ui.app.tree_menu = tree_menu;
        }

        // The open window: three worktrees in two tabs, and one closed.
        ui.app.tree_menu = None;
        for theme in ["studio-dark", "modern-light"] {
            ui.app.set_theme(theme);
            let _ = ui.send(Message::OpenPicker).await;
            ui.settle();
            ui.shoot(&dir, &format!("open-window-{theme}"));
            ui.app.picker = None;
        }

        // The menu of the tab, and the question before its project closes.
        ui.app.tree_menu = None;
        run_in(&mut ui, 1).await;
        let _ = ui.send(select(0)).await;
        for theme in [
            "studio-dark",
            "studio-light",
            "modern-dark",
            "modern-light",
            "dark",
            "light",
        ] {
            ui.app.set_theme(theme);
            // The mark before the branch is an icon in the other looks.
            let classic = matches!(theme, "dark" | "light");
            let branch = if classic { "⎇ main" } else { "main" };
            let _ = ui.right_click(branch).await;
            ui.shoot(&dir, &format!("menu-{theme}"));
            ui.app.menu = None;
            let _ = ui.send(Message::Tabs(tabs::Message::Close(0))).await;
            ui.settle();
            ui.shoot(&dir, &format!("ask-{theme}"));
            let cancel = crate::features::dialog::Message::Cancel;
            let _ = ui.send(Message::Dialog(cancel)).await;
        }
        let _ = ui.send(Message::Tabs(tabs::Message::Trees(0))).await;

        // ⌘P with more tabs than fit, filtered too, and ⌃⇥.
        ui.app.tree_menu = None;
        let pricing = folder.path().join("pricing");
        let _ = ui.send(Message::Open(pricing)).await;
        fill_bar(&mut ui, 14).await;
        let _ = ui.send(select(1)).await;
        for theme in [
            "studio-dark",
            "studio-light",
            "modern-dark",
            "modern-light",
            "dark",
            "light",
        ] {
            ui.app.set_theme(theme);
            chord(&mut ui, Shortcut::TabList).await;
            ui.settle();
            ui.shoot(&dir, &format!("all-{theme}"));
            let filter = crate::features::tab_list::Message::Filter("tmp".into());
            let _ = ui.send(Message::TabList(filter)).await;
            ui.shoot(&dir, &format!("filter-{theme}"));
            ui.app.tab_list = None;
            let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
            let cycle = Shortcut::CycleTab { back: false };
            let _ = ui.send(Message::Key(cycle)).await;
            ui.settle();
            ui.shoot(&dir, &format!("switch-{theme}"));
            chord(&mut ui, Shortcut::Escape).await;
            let none = keyboard::Modifiers::empty();
            let _ = ui.send(Message::Modifiers(none)).await;
        }
        let _ = ui.send(Message::Tabs(tabs::Message::Trees(0))).await;

        // More than fit: the list scrolls to the highlighted one.
        for i in 0..20 {
            let tree = folder.path().join(format!("t{i}"));
            let (name, path) = (format!("task/{i}"), tree.to_str().expect("path"));
            let add = ["worktree", "add", "-q", "-b", &name, path];
            ui.fixture.repo.git(&add);
        }
        let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
        assert!(ui.app.tree_menu.is_some());
        ui.app.set_theme("studio-dark");
        ui.scrolls = true;
        for _ in 0..25 {
            press(&mut ui, Key::Down).await;
        }
        ui.settle();
        ui.shoot(&dir, "project-tabs-many");
    });
}
