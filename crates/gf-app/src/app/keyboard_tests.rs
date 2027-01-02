//! Regression tests for the keyboard: how one key press is routed between
//! the panels, the lists that open over the window (tabs, undo history, the
//! repository picker), menus and dialogs (`focus.rs`).
//!
//! Keys go through `Message::KeyInput`, as the event listener sends them,
//! so what is pinned here is what the user's key presses do.

use std::path::PathBuf;

use iced::keyboard;

use super::ui_sweep::{Fixture, Ui};
use super::*;
use crate::features::undo_list;
use crate::nav::{Key, Nav, Pane};

pub(super) fn input(shortcut: Option<Shortcut>, nav: Option<Nav>) -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut,
        menu: None,
        nav,
        chord: None,
    })
}

/// A navigation key (↑, ⇥, ⏎, `/` ...) without modifiers.
pub(super) async fn press(ui: &mut Ui, key: Key) {
    let _ = ui.send(input(None, Some(Nav::plain(key)))).await;
}

/// ⇧ + a navigation key.
async fn press_shift(ui: &mut Ui, key: Key) {
    let nav = Nav { key, shift: true };
    let _ = ui.send(input(None, Some(nav))).await;
}

/// A shortcut (⌘P, Esc ...).
pub(super) async fn chord(ui: &mut Ui, shortcut: Shortcut) {
    let _ = ui.send(input(Some(shortcut), None)).await;
}

/// The fixture plus a second repository in another tab; the first is shown.
/// The second tab's folder as the app names it (resolved, e.g. `/private`
/// on macOS).
fn second_tab(ui: &Ui) -> PathBuf {
    ui.app.tabs[1].repo.cwd().to_path_buf()
}

async fn two_tabs() -> (Ui, PathBuf) {
    let mut ui = Ui::open().await;
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path.clone())).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert_eq!((ui.app.tabs.len(), ui.app.active), (2, 0));
    (ui, path)
}

pub(super) fn dialog_title(ui: &Ui) -> Option<&str> {
    ui.app.dialog.as_ref().map(|d| d.title.as_str())
}

// ------------------------------------------------------------ panels

#[tokio::test]
async fn tab_moves_through_the_panels_and_shift_tab_goes_back() {
    let mut ui = Ui::open().await;
    let panes = ui.app.panes();
    assert_eq!(panes, [Pane::Sidebar, Pane::History]);
    let start = ui.app.pane();
    let at = panes.iter().position(|p| *p == start).expect("shown pane");

    press(&mut ui, Key::Tab).await;
    assert_eq!(ui.app.pane(), panes[(at + 1) % panes.len()]);
    press_shift(&mut ui, Key::Tab).await;
    assert_eq!(ui.app.pane(), start);
    press_shift(&mut ui, Key::Tab).await;
    assert_eq!(
        ui.app.pane(),
        panes[(at + panes.len() - 1) % panes.len()],
        "⇧⇥ wraps from the first panel to the last"
    );
}

#[tokio::test]
async fn history_details_join_keyboard_navigation_only_while_visible() {
    let mut ui = Ui::open().await;
    assert_eq!(ui.app.panes(), [Pane::Sidebar, Pane::History]);
    let _ = ui.click("second").await;
    let panes = ui.app.panes();
    assert_eq!(
        panes,
        [Pane::Sidebar, Pane::History, Pane::Files, Pane::Diff]
    );
    let _ = ui
        .send(Message::CommitDiff(diff_view::Message::Close))
        .await;
    assert_eq!(ui.app.panes(), [Pane::Sidebar, Pane::History]);
}

#[tokio::test]
async fn tab_wraps_after_the_last_panel() {
    let mut ui = Ui::open().await;
    let n = ui.app.panes().len();
    let start = ui.app.pane();
    for _ in 0..n {
        press(&mut ui, Key::Tab).await;
    }
    assert_eq!(ui.app.pane(), start, "a full turn comes back");
}

#[tokio::test]
async fn clicking_a_panel_makes_it_the_one_the_keys_drive() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::FocusPane(Pane::Sidebar)).await;
    assert_eq!(ui.app.pane(), Pane::Sidebar);
    let _ = ui.click("second").await;
    let _ = ui.send(Message::FocusPane(Pane::Diff)).await;
    assert_eq!(ui.app.pane(), Pane::Diff);
}

#[tokio::test]
async fn a_focus_on_a_hidden_panel_falls_back_to_a_shown_one() {
    let mut ui = Ui::open().await;
    ui.app.focus = Pane::Changes; // the working tree is not shown in history mode
    assert!(!ui.app.panes().contains(&Pane::Changes));
    assert!(ui.app.panes().contains(&ui.app.pane()));
}

#[tokio::test]
async fn slash_goes_to_the_prompt_and_escape_leaves_it() {
    let mut ui = Ui::open().await;
    assert!(!ui.app.typing);

    press(&mut ui, Key::Char('/')).await;
    assert!(ui.app.typing, "keys now type into the prompt");

    ui.app.focus_pane(Pane::History);
    assert!(!ui.app.typing, "choosing a panel leaves the prompt");
}

#[tokio::test]
async fn a_question_mark_shows_the_help() {
    for mut ui in [Ui::open().await, Ui::welcome().await] {
        assert!(!ui.shows("Type any git command"));
        press(&mut ui, Key::Char('?')).await;
        assert!(ui.shows("Type any git command"));
    }
}

#[tokio::test]
async fn the_focus_prompt_shortcut_starts_typing() {
    let mut ui = Ui::open().await;
    chord(&mut ui, Shortcut::FocusPrompt).await;
    assert!(ui.app.typing);
}

#[tokio::test]
async fn the_prompt_is_on_screen_only_while_in_use() {
    let mut ui = Ui::open().await;
    assert!(!ui.app.shows_prompt(), "hidden by default");
    chord(&mut ui, Shortcut::FocusPrompt).await;
    assert!(ui.app.shows_prompt());
    chord(&mut ui, Shortcut::Escape).await;
    assert!(!ui.app.shows_prompt(), "Esc puts it away");
    press(&mut ui, Key::Char('/')).await;
    assert!(ui.app.shows_prompt());
    ui.app.focus_pane(Pane::History);
    assert!(!ui.app.shows_prompt(), "choosing a panel puts it away");
}

// ---------------------------------------------------------- tab list

#[tokio::test]
async fn the_tab_list_opens_with_its_shortcut_and_closes_with_escape() {
    let (mut ui, _) = two_tabs().await;
    assert!(ui.app.tab_list.is_none());

    chord(&mut ui, Shortcut::TabList).await;
    assert!(ui.app.tab_list.is_some());
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.tab_list.is_none());
}

#[tokio::test]
async fn the_tab_list_shortcut_toggles_it() {
    let (mut ui, _) = two_tabs().await;
    chord(&mut ui, Shortcut::TabList).await;
    chord(&mut ui, Shortcut::TabList).await;
    assert!(ui.app.tab_list.is_none());
}

#[tokio::test]
async fn arrows_move_in_the_tab_list_and_enter_shows_that_tab() {
    let (mut ui, _) = two_tabs().await;
    chord(&mut ui, Shortcut::TabList).await;
    let first = ui.app.tab_list.as_ref().and_then(|l| l.selected());

    press(&mut ui, Key::Down).await;
    let second = ui.app.tab_list.as_ref().and_then(|l| l.selected());
    assert_ne!(first, second, "↓ moves the highlight");
    press(&mut ui, Key::Up).await;
    assert_eq!(ui.app.tab_list.as_ref().and_then(|l| l.selected()), first);

    press(&mut ui, Key::Down).await;
    press(&mut ui, Key::Enter).await;
    assert!(ui.app.tab_list.is_none(), "⏎ closes the list");
    assert_eq!(Some(ui.app.active), second, "and shows the tab it was on");
}

#[tokio::test]
async fn a_number_picks_that_tab_from_the_list() {
    let (mut ui, _) = two_tabs().await;
    chord(&mut ui, Shortcut::TabList).await;
    chord(&mut ui, Shortcut::SelectTab(1)).await;
    assert_eq!(ui.app.active, 1);
    assert!(ui.app.tab_list.is_none());
}

#[tokio::test]
async fn close_tab_in_the_list_closes_the_highlighted_tab() {
    let (mut ui, _) = two_tabs().await;
    chord(&mut ui, Shortcut::TabList).await;
    press(&mut ui, Key::Down).await;
    assert_eq!(ui.app.tab_list.as_ref().and_then(|l| l.selected()), Some(1));

    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(ui.app.tabs.len(), 1, "the highlighted tab was closed");
    assert_eq!(ui.app.active, 0, "the other one stays");
    assert!(
        ui.app.tab_list.is_none(),
        "one tab left: nothing to choose from"
    );
}

#[tokio::test]
async fn close_tab_in_the_list_keeps_it_open_while_tabs_remain() {
    let (mut ui, _) = two_tabs().await;
    let third = Fixture::new();
    let path = third.repo.path().to_path_buf();
    ui.others.push(third);
    let _ = ui.send(Message::Open(path)).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert_eq!(ui.app.tabs.len(), 3);

    chord(&mut ui, Shortcut::TabList).await;
    chord(&mut ui, Shortcut::CloseTab).await;
    assert_eq!(ui.app.tabs.len(), 2);
    assert!(ui.app.tab_list.is_some(), "the list stays to close more");
}

#[tokio::test]
async fn escape_in_the_tab_list_first_clears_its_filter() {
    let (mut ui, _) = two_tabs().await;
    chord(&mut ui, Shortcut::TabList).await;
    let _ = ui
        .send(Message::TabList(tab_list::Message::Filter("zzz".into())))
        .await;

    chord(&mut ui, Shortcut::Escape).await;
    assert!(
        ui.app.tab_list.is_some(),
        "the first Esc only clears the filter"
    );
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.tab_list.is_none(), "the second closes the list");
}

// ---------------------------------------------------------- switcher

#[tokio::test]
async fn the_tab_switcher_moves_with_the_key_and_enter_switches() {
    let (mut ui, _) = two_tabs().await;
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;

    chord(&mut ui, Shortcut::CycleTab { back: false }).await;
    assert!(ui.app.switcher.is_some());
    press(&mut ui, Key::Enter).await;

    assert!(ui.app.switcher.is_none());
    assert_eq!(ui.app.active, 1, "the other tab is shown");
}

#[tokio::test]
async fn escape_cancels_the_tab_switcher_without_switching() {
    let (mut ui, _) = two_tabs().await;
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    chord(&mut ui, Shortcut::CycleTab { back: false }).await;

    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.switcher.is_none());
    assert_eq!(ui.app.active, 0);
}

#[tokio::test]
async fn letting_go_of_control_switches_to_the_highlighted_tab() {
    let (mut ui, _) = two_tabs().await;
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    chord(&mut ui, Shortcut::CycleTab { back: false }).await;

    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    assert!(ui.app.switcher.is_none());
    assert_eq!(ui.app.active, 1);
}

#[tokio::test]
async fn the_checkout_confirmation_cancels_the_tab_switcher() {
    let (mut ui, _) = two_tabs().await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/heads/feature".into()),
        )))
        .await;
    let measure = ui.app.update(Message::Sidebar(sidebar::Message::Act(
        sidebar::Action::Checkout,
    )));
    assert!(ui.app.checkout_pending());

    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    chord(&mut ui, Shortcut::CycleTab { back: false }).await;
    assert!(ui.app.switcher.is_some());
    let _ = ui.finish(measure).await;
    assert!(ui.shows("stash & switch"));

    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    assert_eq!(ui.app.active, 0);
    assert!(ui.app.switcher.is_none());
    assert!(ui.shows("stash & switch"));
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.dialog.is_none());
}

#[tokio::test]
async fn the_switcher_with_a_single_tab_only_says_so() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    chord(&mut ui, Shortcut::CycleTab { back: false }).await;
    assert!(ui.app.switcher.is_none());
    assert!(ui.flash().contains("nothing else"), "{}", ui.flash());
}

#[tokio::test]
async fn previous_and_next_tab_shortcuts_wrap_around() {
    let (mut ui, _) = two_tabs().await;
    chord(&mut ui, Shortcut::NextTab).await;
    assert_eq!(ui.app.active, 1);
    chord(&mut ui, Shortcut::NextTab).await;
    assert_eq!(ui.app.active, 0, "wraps to the first");
    chord(&mut ui, Shortcut::PrevTab).await;
    assert_eq!(ui.app.active, 1, "wraps to the last");
}

#[tokio::test]
async fn a_dragged_tab_moves_and_the_shown_tab_stays_shown() {
    let (mut ui, _) = two_tabs().await;
    let other = second_tab(&ui);
    // Picked up: shown at once (the tab bar sends `Select`), then dropped
    // in front of the first tab.
    let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Moved(1, 0))).await;
    assert_eq!(ui.app.tabs[0].repo.cwd(), other);
    assert_eq!(ui.app.active, 0, "the dragged tab stays shown");
    assert_eq!(ui.app.stored.tabs.open[0], other, "order is remembered");
    // A stale drop (tabs closed meanwhile) is ignored.
    let _ = ui.send(Message::Tabs(tabs::Message::Moved(5, 0))).await;
    assert_eq!(ui.app.tabs[0].repo.cwd(), other);
}

#[tokio::test]
async fn move_tab_shortcuts_carry_the_active_tab_and_stop_at_the_ends() {
    let (mut ui, _) = two_tabs().await;
    let other = second_tab(&ui);
    chord(&mut ui, Shortcut::MoveTab { right: false }).await;
    assert_eq!(
        (ui.app.active, ui.app.tabs[1].repo.cwd()),
        (0, other.as_path())
    );
    chord(&mut ui, Shortcut::MoveTab { right: true }).await;
    assert_eq!(ui.app.active, 1);
    assert_eq!(ui.app.tabs[0].repo.cwd(), other);
    chord(&mut ui, Shortcut::MoveTab { right: true }).await;
    assert_eq!(ui.app.active, 1, "already last");
}

// ---------------------------------------------------------- undo list

/// Discards the fixture's untracked `c.txt`: one step in the undo history.
async fn make_an_undo_step(ui: &mut Ui) {
    let _ = ui
        .send(Message::Changes(changes::Message::Discard(
            "c.txt".into(),
            changes::Group::Untracked,
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
}

#[tokio::test]
async fn the_undo_history_does_not_open_when_there_is_nothing_to_undo() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::UndoList(undo_list::Message::Toggle)).await;
    assert!(ui.app.undo_list.is_none());
    assert!(ui.flash().contains("nothing to undo"), "{}", ui.flash());
}

#[tokio::test]
async fn escape_closes_the_undo_history() {
    let mut ui = Ui::open().await;
    make_an_undo_step(&mut ui).await;
    let _ = ui.send(Message::UndoList(undo_list::Message::Toggle)).await;
    assert!(ui.app.undo_list.is_some());

    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.undo_list.is_none());
}

#[tokio::test]
async fn enter_in_the_undo_history_goes_back_to_the_highlighted_step() {
    let mut ui = Ui::open().await;
    make_an_undo_step(&mut ui).await;
    assert!(!ui.fixture.repo.path().join("c.txt").exists());
    let _ = ui.send(Message::UndoList(undo_list::Message::Toggle)).await;

    press(&mut ui, Key::Enter).await;
    assert!(ui.app.undo_list.is_none());
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(
        ui.fixture.repo.path().join("c.txt").exists(),
        "the step was undone"
    );
}

#[tokio::test]
async fn the_undo_history_keys_move_the_highlight_and_stop_at_the_ends() {
    let mut ui = Ui::open().await;
    for i in 0..3 {
        ui.fixture.repo.write(format!("u{i}.txt"), "x\n");
        let name = format!("u{i}.txt");
        let _ = ui
            .send(Message::Changes(changes::Message::Discard(
                name.into(),
                changes::Group::Untracked,
            )))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    let _ = ui.send(Message::UndoList(undo_list::Message::Toggle)).await;
    let rows = undo_list::rows(&ui.app.tabs[0].undo);
    assert!(rows.len() >= 3, "{rows:?}");
    let at = |ui: &Ui| {
        ui.app
            .undo_list
            .as_ref()
            .map(|l| l.current(&undo_list::rows(&ui.app.tabs[0].undo)))
            .expect("open")
    };

    let start = at(&ui);
    press(&mut ui, Key::Down).await;
    let down = at(&ui);
    press(&mut ui, Key::Up).await;
    assert_eq!(at(&ui), start, "↑ undoes ↓ (down was {down})");
    press(&mut ui, Key::PageDown).await;
    assert_eq!(at(&ui), rows.len() - 1, "PgDn goes to the last row");
    press(&mut ui, Key::PageUp).await;
    assert_eq!(at(&ui), 0, "PgUp goes to the first row");
}

#[tokio::test]
async fn the_undo_shortcut_closes_the_history_and_undoes_one_step() {
    let mut ui = Ui::open().await;
    make_an_undo_step(&mut ui).await;
    assert!(!ui.fixture.repo.path().join("c.txt").exists());

    let _ = ui.send(Message::UndoList(undo_list::Message::Toggle)).await;
    chord(&mut ui, Shortcut::Undo).await;
    assert!(ui.app.undo_list.is_none());
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(
        ui.fixture.repo.path().join("c.txt").exists(),
        "the discard was undone"
    );
}

// ----------------------------------------------------- repository picker

#[tokio::test]
async fn the_welcome_prompt_opens_on_demand_and_can_open_a_recent_repository() {
    let mut ui = Ui::welcome().await;
    assert!(!ui.shows("gf ❯"), "hidden on startup");
    assert!(!ui.shows("Log"));

    chord(&mut ui, Shortcut::FocusPrompt).await;
    assert!(ui.shows("gf ❯"));
    chord(&mut ui, Shortcut::Escape).await;
    assert!(!ui.shows("gf ❯"), "Esc puts it away on the welcome screen");

    chord(&mut ui, Shortcut::ToggleLog).await;
    assert!(ui.shows("gf ❯"), "the prompt accompanies the log");
    chord(&mut ui, Shortcut::ToggleLog).await;
    assert!(!ui.shows("gf ❯"));

    press(&mut ui, Key::Char('/')).await;
    assert!(ui.shows("gf ❯"));
    let _ = ui
        .send(Message::Prompt(prompt::Message::Input("1".into())))
        .await;
    let _ = ui.send(Message::Prompt(prompt::Message::Submit)).await;
    assert_eq!(ui.app.tabs.len(), 1, "the first recent repository opened");
    assert!(ui.shows("Log"));

    chord(&mut ui, Shortcut::CloseTab).await;
    assert!(ui.app.tabs.is_empty());
    assert!(!ui.shows("gf ❯"), "hidden after closing the last tab");
    assert!(!ui.shows("Log"));
}

#[tokio::test]
async fn the_open_shortcut_shows_the_picker_and_escape_closes_it() {
    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Open).await;
    assert!(ui.app.picker.is_some());

    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.picker.is_none());
}

#[tokio::test]
async fn enter_in_the_picker_opens_the_highlighted_repository() {
    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Open).await;

    press(&mut ui, Key::Enter).await;
    assert_eq!(
        ui.app.tabs.len(),
        1,
        "the recent repository opened in a tab"
    );
    assert!(ui.app.picker.is_none());
}

#[tokio::test]
async fn a_number_in_the_picker_opens_that_row() {
    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Open).await;

    chord(&mut ui, Shortcut::SelectTab(0)).await;
    assert_eq!(ui.app.tabs.len(), 1);
}

#[tokio::test]
async fn arrows_in_the_picker_do_not_open_anything() {
    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Open).await;
    press(&mut ui, Key::Down).await;
    press(&mut ui, Key::Up).await;
    assert!(ui.app.picker.is_some());
    assert!(ui.app.tabs.is_empty());
}

// ---------------------------------------------------------- settings

#[tokio::test]
async fn arrows_in_the_settings_pick_a_section_and_a_theme_and_escape_closes_them() {
    use crate::features::settings_view::Section;
    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Settings).await;
    assert!(ui.app.settings_open);
    assert_eq!(ui.app.settings_page.section, Section::General);
    let before = ui.app.tokens.name;

    // ←/→ only change the theme on APPEARANCE.
    press(&mut ui, Key::Right).await;
    assert_eq!(ui.app.tokens.name, before);
    press(&mut ui, Key::Down).await;
    assert_eq!(ui.app.settings_page.section, Section::Appearance);
    press(&mut ui, Key::Right).await;
    assert_ne!(ui.app.tokens.name, before, "→ picks the next theme");
    press(&mut ui, Key::Left).await;
    assert_eq!(ui.app.tokens.name, before, "← goes back");
    press(&mut ui, Key::Up).await;
    assert_eq!(ui.app.settings_page.section, Section::General);

    chord(&mut ui, Shortcut::Escape).await;
    assert!(!ui.app.settings_open);
}

// ---------------------------------------------------------- dialogs

#[tokio::test]
async fn a_settings_dialog_takes_keys_until_it_closes() {
    use crate::features::settings_view::Section;
    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Settings).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::AddAccount))
        .await;
    assert!(ui.shows("Log in to a Git server"));

    press(&mut ui, Key::Down).await;
    assert_eq!(ui.app.settings_page.section, Section::General);

    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.settings_open);
    press(&mut ui, Key::Down).await;
    assert_eq!(ui.app.settings_page.section, Section::Appearance);
}

#[tokio::test]
async fn enter_confirms_a_dialog_and_escape_cancels_it() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "-q", "--hard"]);
        repo.git(&["clean", "-fdq"]);
    })
    .await;
    let third = ui.fixture.repo.head();
    let oid: gf_core::model::Oid = third.parse().expect("oid");

    let act = |a| Message::History(history::Message::Act(a));
    let _ = ui
        .send(Message::History(history::Message::Select(oid)))
        .await;
    let _ = ui.send(act(history::CommitAction::Revert)).await;
    assert_eq!(dialog_title(&ui), Some("Revert"));
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.dialog.is_none());
    assert_eq!(
        ui.fixture.repo.head(),
        third,
        "Esc did nothing to the repository"
    );

    let _ = ui.send(act(history::CommitAction::Revert)).await;
    chord(&mut ui, Shortcut::Enter).await;
    assert!(ui.app.dialog.is_none());
    assert_ne!(ui.fixture.repo.head(), third, "⏎ confirmed the revert");
}

#[tokio::test]
async fn panel_keys_do_nothing_behind_an_open_dialog() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::Toolbar(toolbar::Message::Pull)).await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Act(
            sidebar::Action::NewTag,
        )))
        .await;
    assert_eq!(dialog_title(&ui), Some("New tag"));
    let pane = ui.app.pane();

    press(&mut ui, Key::Tab).await;
    assert_eq!(
        ui.app.pane(),
        pane,
        "⇥ does not move the panel under a dialog"
    );
    assert!(ui.app.dialog.is_some());
}

// ------------------------------------------------------------- menus

#[tokio::test]
async fn escape_closes_an_open_menu_and_other_shortcuts_wait() {
    let mut ui = Ui::open().await;
    let _ = ui.right_click("second").await;
    assert!(ui.app.menu.is_some());

    chord(&mut ui, Shortcut::TabList).await;
    assert!(
        ui.app.menu.is_some(),
        "other shortcuts wait until it closes"
    );
    assert!(ui.app.tab_list.is_none());

    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.menu.is_none());
}

#[tokio::test]
async fn arrows_and_enter_pick_an_item_of_an_open_menu() {
    let mut ui = Ui::open().await;
    let _ = ui.right_click("second").await;
    assert!(ui.app.menu.is_some());

    let menu = |key| {
        Message::KeyInput(focus::KeyInput {
            shortcut: None,
            menu: Some(key),
            nav: None,
            chord: None,
        })
    };
    let _ = ui.send(menu(context_menu::Key::Down)).await;
    let _ = ui.send(menu(context_menu::Key::Up)).await;
    assert!(ui.app.menu.is_some(), "moving keeps it open");
    let _ = ui.send(menu(context_menu::Key::Enter)).await;
    assert!(
        ui.app.menu.is_none(),
        "⏎ picks the highlighted item and closes it"
    );
}

#[tokio::test]
async fn quit_works_from_the_welcome_screen_the_picker_and_the_settings() {
    let mut ui = Ui::welcome().await;
    let fx = ui.send(input(Some(Shortcut::Quit), None)).await;
    assert!(fx.window > 0, "quit from the welcome screen");

    chord(&mut ui, Shortcut::Open).await;
    let fx = ui.send(input(Some(Shortcut::Quit), None)).await;
    assert!(fx.window > 0, "quit from the picker");

    let mut ui = Ui::welcome().await;
    chord(&mut ui, Shortcut::Settings).await;
    let fx = ui.send(input(Some(Shortcut::Quit), None)).await;
    assert!(fx.window > 0, "quit from the settings");
}

// ----------------------------------------------------------- find in files

fn find_state(ui: &Ui) -> &crate::features::find_in_files::State {
    &ui.app.tabs[ui.app.active].find_in_files
}

pub(super) async fn find_text(ui: &mut Ui, text: &str) {
    use crate::features::find_in_files::Message as Find;
    let _ = ui
        .send(Message::FindInFiles(Find::Query(text.into())))
        .await;
    assert!(!find_state(ui).is_searching(), "the search ran");
}

/// ⌥⌘ and a letter.
async fn alt_chord(ui: &mut Ui, key: char) {
    let input = Message::KeyInput(focus::KeyInput {
        shortcut: None,
        menu: None,
        nav: None,
        chord: Some(crate::keymap::Chord {
            alt: true,
            shift: false,
            key,
        }),
    });
    let _ = ui.send(input).await;
}

#[tokio::test]
async fn find_in_files_shows_the_picked_line_in_the_files_tab() {
    let mut ui = Ui::open_with(|repo| {
        // Untracked: found too.
        repo.write(
            "docs/notes.md",
            "intro\nthe Needle here\nend\nneedle again\n",
        );
    })
    .await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    assert!(matches!(ui.app.modal(), Some(focus::Modal::FindInFiles(_))));
    find_text(&mut ui, "needle").await;
    assert_eq!(find_state(&ui).results().match_count(), 2);
    assert_eq!(
        find_state(&ui).selected_target().and_then(|t| t.line),
        Some(2)
    );

    press(&mut ui, Key::Down).await;
    press(&mut ui, Key::Enter).await;
    assert!(!ui.app.find_in_files_open);
    let files = &ui.app.tabs[0].files;
    assert!(files.shown && ui.app.code_dialog.is_none());
    assert_eq!(
        files.selected(),
        Some(std::path::Path::new("docs/notes.md"))
    );
    assert!(ui.shows("notes.md"), "its folder is open in the list");
    assert_eq!(ui.app.pane(), crate::nav::Pane::File);
    let viewer = ui.app.tabs[0].files.viewer().expect("the file");
    assert_eq!(
        viewer.shown(),
        (
            std::path::Path::new("docs/notes.md"),
            &gf_git::FileVersion::WorkTree
        )
    );
    // The same text is searched in the file; the picked line's match is
    // the active one (row 3 is line 4).
    assert_eq!(viewer.find_state(), (true, "needle".into(), Some(3)));

    // Again: on the result picked last.
    chord(&mut ui, Shortcut::Escape).await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    assert!(matches!(ui.app.modal(), Some(focus::Modal::FindInFiles(_))));
    assert_eq!(
        find_state(&ui).selected_target().and_then(|t| t.line),
        Some(4)
    );

    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.modal().is_none());
    assert_eq!(find_state(&ui).query(), "needle", "kept for next time");
}

#[tokio::test]
async fn a_file_found_by_name_opens_at_its_top_even_without_the_text_inside() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("src/widget_factory.rs", "fn build() {}\n");
        repo.write("notes.md", "see the widget factory\n");
    })
    .await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "factory").await;
    let results = find_state(&ui).results();
    assert_eq!(results.name_count(), 1);
    assert_eq!(results.match_count(), 1);
    let target = find_state(&ui).selected_target().expect("a file is picked");
    assert_eq!(target.path, std::path::Path::new("src/widget_factory.rs"));
    assert_eq!(target.line, None);

    press(&mut ui, Key::Enter).await;
    let viewer = ui.app.tabs[0].files.viewer().expect("the file");
    assert_eq!(
        viewer.shown().0,
        std::path::Path::new("src/widget_factory.rs")
    );
    assert_eq!(viewer.find_state(), (false, String::new(), None));
}

#[tokio::test]
async fn option_keys_search_again_and_the_input_method_keeps_its_keys() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("notes.md", "Needle\nneedle\nneedles\n");
    })
    .await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "needle").await;
    assert_eq!(find_state(&ui).results().match_count(), 3);
    alt_chord(&mut ui, 'w').await;
    assert!(find_state(&ui).options().whole_word);
    assert_eq!(find_state(&ui).results().match_count(), 2);
    alt_chord(&mut ui, 'c').await;
    assert_eq!(find_state(&ui).results().match_count(), 1);

    // Esc while the input method composes is its own.
    let _ = ui.send(Message::Composing(true)).await;
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.find_in_files_open);
    let _ = ui.send(Message::Composing(false)).await;
    chord(&mut ui, Shortcut::Escape).await;
    assert!(!ui.app.find_in_files_open);
}

#[tokio::test]
async fn composing_that_ends_in_another_tab_leaves_no_field_waiting() {
    let mut ui = Ui::open().await;
    let other = super::ui_sweep::Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let _ = ui.send(Message::Composing(true)).await;
    let composing = |ui: &Ui| {
        let state = |tab: &RepoTab| (tab.find_in_files.composing, tab.terminal.composing);
        ui.app.tabs.iter().map(state).collect::<Vec<_>>()
    };
    assert_eq!(composing(&ui), [(true, true), (false, false)]);

    let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
    let _ = ui.send(Message::Composing(false)).await;
    assert_eq!(composing(&ui), [(false, false); 2]);
}

#[tokio::test]
async fn find_in_files_from_the_file_viewer_searches_the_selected_text() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("solo.txt", "solo needle\n");
    })
    .await;
    let open = ui
        .app
        .open_code_view("solo.txt".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(open).await;
    let _ = ui
        .send(Message::CodeDialog(code_view::Message::SelectAll))
        .await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    assert!(ui.app.code_dialog.is_none());
    assert!(ui.app.find_in_files_open);
    assert_eq!(find_state(&ui).query(), "solo needle");
    assert_eq!(find_state(&ui).results().match_count(), 1);
}

#[tokio::test]
async fn blame_in_the_file_viewer_toggles_and_a_commit_is_found_in_the_history() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("blamed.txt", "first\nsecond\n");
        repo.commit_all("add blamed");
        repo.write("blamed.txt", "first\nsecond\nlocal\n");
    })
    .await;
    let head: gf_core::model::Oid = ui.fixture.repo.head().parse().expect("oid");
    let task = ui
        .app
        .open_code_view("blamed.txt".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(task).await;
    let viewer = ui.app.code_dialog.as_ref().expect("the file viewer opens");
    assert!(viewer.can_blame());
    assert!(!viewer.blame_shown());

    chord(&mut ui, Shortcut::BlameInViewer).await;
    let viewer = ui.app.code_dialog.as_ref().expect("still open");
    let commits = viewer.blamed_commits().expect("blame shown");
    assert_eq!(commits.len(), 3);
    assert_eq!(commits[0], head);
    assert!(commits[2].is_null(), "the local line is not committed yet");

    chord(&mut ui, Shortcut::BlameInViewer).await;
    assert!(!ui.app.code_dialog.as_ref().expect("open").blame_shown());
    chord(&mut ui, Shortcut::BlameInViewer).await;

    let _ = ui
        .send(Message::CodeDialog(code_view::Message::BlameSelect(
            head.clone(),
        )))
        .await;
    assert!(ui.app.code_dialog.is_none(), "the viewer gives way");
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.history.selected(), Some(&head));
}

// ------------------------------------------------------- real key presses

/// A key press as iced delivers it: the widgets get it first, then the
/// listener that makes shortcuts of it. `key` is without its modifiers,
/// `modified` what it types with them.
pub(super) async fn strike(
    ui: &mut Ui,
    key: keyboard::Key,
    modified: keyboard::Key,
    code: keyboard::key::Code,
    modifiers: keyboard::Modifiers,
) {
    // macOS sends the letter with ⌘ held too: a field must not type it.
    let text = match &modified {
        keyboard::Key::Character(c) => Some(c.to_string()),
        _ => None,
    };
    let _ = ui.key(key.clone(), modifiers, text.as_deref()).await;
    let status = match ui.app.pointer.field_at_key() {
        crate::widgets::pointer::Field::None => iced::event::Status::Ignored,
        _ => iced::event::Status::Captured,
    };
    let event = iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modified_key: modified,
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    });
    if let Some(message) = events::global_event(event, status, iced::window::Id::unique()) {
        let _ = ui.send(message).await;
    }
}

pub(super) async fn command_enter(ui: &mut Ui) {
    use keyboard::key::{Code, Named};
    let enter = keyboard::Key::Named(Named::Enter);
    let cmd = keyboard::Modifiers::COMMAND;
    strike(ui, enter.clone(), enter, Code::Enter, cmd).await;
}

/// Clicks `dx`, `dy` away from the text `label`, into the field there.
async fn click_beside(ui: &mut Ui, label: &str, dx: f32, dy: f32) {
    let mut target = (ui.targets().into_iter())
        .find(|t| t.label == label)
        .or_else(|| ui.targets().into_iter().find(|t| t.label.contains(label)))
        .unwrap_or_else(|| panic!("no {label:?} on screen"));
    target.at.x += dx;
    target.at.y += dy;
    ui.click_into(&target).await;
}

/// Everything a commit needs: a staged file and a summary.
pub(super) async fn ready_to_commit(ui: &mut Ui) {
    let repo = &ui.fixture.repo;
    repo.write("staged.txt", "staged\n");
    repo.git(&["add", "staged.txt"]);
    let summary = commit_box::Message::Summary("from the commit box".into());
    let _ = ui.send(Message::Commit(summary)).await;
}

#[tokio::test]
async fn shift_slash_shows_the_help_and_slash_goes_to_the_prompt() {
    use keyboard::{Key, Modifiers, key::Code};
    let slash = || Key::Character("/".into());
    let mut ui = Ui::open().await;
    let question = Key::Character("?".into());
    strike(&mut ui, slash(), question, Code::Slash, Modifiers::SHIFT).await;
    assert!(ui.shows("Type any git command"));
    assert!(!ui.app.typing);

    let mut ui = Ui::open().await;
    strike(&mut ui, slash(), slash(), Code::Slash, Modifiers::empty()).await;
    assert!(!ui.shows("Type any git command"));
    assert!(ui.app.typing);
}

#[tokio::test]
async fn command_enter_in_a_request_box_sends_it_once_and_does_not_commit() {
    use super::request_tests::Fake;
    use super::request_write_tests::SEVEN;
    use crate::features::change_requests::{BOXES, Message as Requests};
    use serde_json::json;
    let [composer, reply, lines] = BOXES;

    for id in [composer, reply] {
        let mut f = Fake::picked(json!({})).await;
        let target = if id == composer {
            f.press(Key::Char('c')).await;
            click_beside(&mut f.ui, "Comment", 0.0, -40.0).await;
            format!("{SEVEN}/notes")
        } else {
            let _ = f.ui.click("Reply…").await;
            click_beside(&mut f.ui, "Reply", 0.0, -40.0).await;
            format!("{SEVEN}/discussions/a/notes")
        };
        f.server.on("POST", &target, 201, "{}");
        f.ui.type_in("Thanks").await;
        assert!(f.ui.app.pointer.field_at_key().is(id), "typed into {id}");
        ready_to_commit(&mut f.ui).await;
        let head = f.ui.fixture.repo.head();

        command_enter(&mut f.ui).await;
        let body = json!({ "body": "Thanks" });
        let path = target.replace(super::request_tests::P, "");
        assert_eq!(f.sent(), [(format!("POST {path}"), body)], "{id}");
        assert_eq!(f.ui.fixture.repo.head(), head, "{id}: no commit");
    }

    // On lines of the diff it is kept for the review.
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('2')).await;
    let anchor = gf_hosting::model::Anchor {
        old_path: "cache.rs".into(),
        new_path: "cache.rs".into(),
        start: None,
        line: gf_hosting::model::DiffLine::Added { new: 1 },
    };
    let _ =
        f.ui.send(Message::Requests(Requests::CommentOn(anchor)))
            .await;
    click_beside(&mut f.ui, "Add to review", 0.0, -40.0).await;
    f.ui.type_in("Why").await;
    assert!(f.ui.app.pointer.field_at_key().is(lines));
    ready_to_commit(&mut f.ui).await;
    let head = f.ui.fixture.repo.head();
    command_enter(&mut f.ui).await;
    assert!(!f.ui.shows("Add to review"), "kept, and its box closed");
    assert!(f.sent().is_empty());
    assert_eq!(f.ui.fixture.repo.head(), head, "no commit");
}

#[tokio::test]
async fn command_enter_commits_once_from_the_commit_box_and_from_a_panel() {
    use crate::features::commit_box::SUMMARY_ID;
    const BODY_ID: &str = "gf-commit-body";
    for from in [None, Some(SUMMARY_ID), Some(BODY_ID)] {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
        ready_to_commit(&mut ui).await;
        if from == Some(SUMMARY_ID) {
            click_beside(&mut ui, "/50", -100.0, 0.0).await;
        } else if from == Some(BODY_ID) {
            let _ = ui.click("Details").await;
            click_beside(&mut ui, "/50", -100.0, 40.0).await;
        }
        let head = ui.fixture.repo.head();
        command_enter(&mut ui).await;
        let field = ui.app.pointer.field_at_key();
        assert!(from.is_none_or(|id| field.is(id)), "{from:?}: {field:?}");
        let parent = ui.fixture.repo.git(&["rev-parse", "HEAD^"]);
        assert_eq!(parent.trim(), head, "{from:?}: one commit");
    }
}

#[tokio::test]
async fn command_enter_in_find_in_files_goes_to_the_editor_and_does_not_commit() {
    let mut ui = Ui::open().await;
    ready_to_commit(&mut ui).await;
    // None is found, so gf asks for one instead of starting it.
    ui.app.editors = Some(Vec::new());
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "main").await;
    let head = ui.fixture.repo.head();
    command_enter(&mut ui).await;
    assert!(ui.app.settings_open, "asks which editor to open it in");
    assert_eq!(ui.fixture.repo.head(), head);
}

// --------------------------------------------- editing in the file viewer

fn typed(text: &str) -> Message {
    use iced::widget::text_editor::{Action, Edit};
    Message::CodeDialog(code_view::Message::Edit(code_view::EditMessage::Act(
        Action::Edit(Edit::Paste(Arc::new(text.into()))),
    )))
}

fn on_disk(ui: &Ui, path: &str) -> String {
    std::fs::read_to_string(ui.app.tabs[0].repo.cwd().join(path)).expect("file")
}

/// `notes.txt` in the viewer's window, being edited.
async fn editing() -> Ui {
    let mut ui = Ui::open_with(|repo| {
        repo.write("notes.txt", "intro\nthe Needle here\nneedle again\n");
    })
    .await;
    let open = ui
        .app
        .open_code_view("notes.txt".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(open).await;
    press(&mut ui, Key::Char('e')).await;
    assert!(viewer(&ui).editing());
    ui
}

fn viewer(ui: &Ui) -> &code_view::State {
    ui.app.code_dialog.as_ref().expect("the file viewer")
}

#[tokio::test]
async fn a_file_is_edited_saved_and_undone() {
    let mut ui = editing().await;
    let _ = ui.send(typed("needle\n")).await;
    assert!(viewer(&ui).unsaved());
    assert!(!on_disk(&ui, "notes.txt").starts_with("needle"));
    chord(&mut ui, Shortcut::Save).await;
    assert!(!viewer(&ui).unsaved());
    assert!(viewer(&ui).editing(), "saving does not leave the editor");
    let saved = "needle\nintro\nthe Needle here\nneedle again\n";
    assert_eq!(on_disk(&ui, "notes.txt"), saved);

    // ⌘Z in the editor is about the text, not the repository.
    chord(&mut ui, Shortcut::Undo).await;
    assert!(viewer(&ui).unsaved());
    assert_eq!(on_disk(&ui, "notes.txt"), saved);
    chord(&mut ui, Shortcut::Redo).await;
    assert!(!viewer(&ui).unsaved());

    chord(&mut ui, Shortcut::Escape).await;
    assert!(!viewer(&ui).editing());
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.modal().is_none(), "closed");
    let _ = ui.send(Message::Undo).await;
    assert_eq!(
        on_disk(&ui, "notes.txt"),
        "intro\nthe Needle here\nneedle again\n"
    );
}

#[tokio::test]
async fn unsaved_edits_are_only_dropped_when_agreed() {
    let mut ui = editing().await;
    let _ = ui.send(typed("x")).await;
    for leave in [Shortcut::Escape, Shortcut::FindInFiles] {
        chord(&mut ui, leave).await;
        assert_eq!(dialog_title(&ui), Some("Save changes"));
        chord(&mut ui, Shortcut::Escape).await;
        assert!(viewer(&ui).unsaved(), "cancelled");
    }
    let _ = ui
        .send(Message::CodeDialog(code_view::Message::Close))
        .await;
    assert_eq!(dialog_title(&ui), Some("Save changes"));
    let _ = ui.send(Message::Dialog(dialog::Message::Pick(1))).await;
    assert!(ui.app.code_dialog.is_none());
    assert!(!on_disk(&ui, "notes.txt").contains('x'));
    assert!(ui.app.modal().is_none());
}

#[tokio::test]
async fn a_file_changed_outside_is_not_overwritten() {
    let mut ui = editing().await;
    let _ = ui.send(typed("mine ")).await;
    let path = ui.app.tabs[0].repo.cwd().join("notes.txt");
    std::fs::write(&path, "outside\n").expect("write");
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, "notes.txt"), "outside\n");
    assert!(viewer(&ui).unsaved(), "the edits are kept");
    assert!(ui.shows("not saved: the file changed on disk since it was opened"));
    let copied = ui.click("Copy my text").await;
    assert_eq!(copied.clipboard, 1);
    let _ = ui.click("Reload").await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!viewer(&ui).editing());
    let shown = ui.app.code_dialog.as_mut().expect("the file viewer");
    let _ = shown.update(code_view::Message::SelectAll);
    assert!(matches!(
        shown.update(code_view::Message::Copy).output,
        Some(code_view::Output::Copy(text)) if text == "outside\n"
    ));
}

#[tokio::test]
async fn unsaved_edits_wait_in_their_tab_and_hold_quitting() {
    let mut ui = editing().await;
    let _ = ui.send(typed("x")).await;
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert_eq!(ui.app.active, 1);
    assert!(ui.app.code_dialog.is_none());
    assert!(ui.app.quit_at_stake());
    let _ = ui.app.request_quit();
    assert_eq!(dialog_title(&ui), Some("Quit gf"));
    chord(&mut ui, Shortcut::Escape).await;
    let _ = ui.app.close_tab(0);
    assert_eq!(dialog_title(&ui), Some("Close tab"));
    chord(&mut ui, Shortcut::Escape).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert!(viewer(&ui).unsaved(), "back with its edits");
    chord(&mut ui, Shortcut::Save).await;
    assert!(on_disk(&ui, "notes.txt").contains('x'));
}

#[tokio::test]
async fn only_work_tree_files_without_conflicts_are_edited() {
    let mut ui = Ui::open().await;
    for (version, edits) in [
        (gf_git::FileVersion::Revision("HEAD".into()), false),
        (gf_git::FileVersion::Index, false),
        (gf_git::FileVersion::WorkTree, true),
    ] {
        let task = ui.app.open_code_view("a.txt".into(), version, None);
        let _ = ui.finish(task).await;
        press(&mut ui, Key::Char('e')).await;
        assert_eq!(viewer(&ui).editing(), edits);
    }
    ui.app.tabs[0].conflict_files = vec!["a.txt".into()];
    let task = ui
        .app
        .open_code_view("a.txt".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(task).await;
    press(&mut ui, Key::Char('e')).await;
    assert!(!viewer(&ui).editing());
    assert!(ui.flash().contains("conflicts"));
}

#[tokio::test]
async fn searching_while_editing_finds_the_edited_text() {
    let mut ui = editing().await;
    let _ = ui.send(typed("needle ")).await;
    chord(&mut ui, Shortcut::FindInFile).await;
    let _ = ui
        .send(Message::CodeDialog(code_view::Message::FindQuery(
            "needle".into(),
        )))
        .await;
    assert!(ui.shows("2 of 3"), "the match at the cursor");
    // Escape closes the search only, and a composing input method keeps it.
    chord(&mut ui, Shortcut::Escape).await;
    assert!(viewer(&ui).editing());
    let _ = ui.send(Message::Composing(true)).await;
    chord(&mut ui, Shortcut::Escape).await;
    assert!(ui.app.dialog.is_none());
}

#[tokio::test]
async fn every_line_number_shows_while_a_file_is_edited_part_way_down() {
    use crate::widgets::virtual_list::ScrollPos;
    let mut ui = Ui::open_with(|repo| {
        repo.write("long.txt", &"text\n".repeat(400));
    })
    .await;
    let task = ui
        .app
        .open_code_view("long.txt".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(task).await;
    press(&mut ui, Key::Char('e')).await;
    // At the top nothing is moved: the first two numbers are a row apart.
    let at = |ui: &Ui, number: &str| {
        // The last match: section counts come before the editor's numbers.
        let found = ui.targets().into_iter().rfind(|t| t.label.trim() == number);
        found.expect("a line number").at.y
    };
    let row = at(&ui, "2") - at(&ui, "1");
    let scroll = |rows: f32| {
        Message::CodeDialog(code_view::Message::Edit(code_view::EditMessage::Scrolled(
            ScrollPos {
                offset: rows * row,
                height: 20.0 * row,
                ..ScrollPos::default()
            },
        )))
    };
    // Whole rows, half a row, and the end of the file.
    for from in [100.0, 100.5, 381.0] {
        let _ = ui.send(scroll(from)).await;
        let numbers: Vec<(u16, f32)> = ui
            .targets()
            .into_iter()
            .filter_map(|t| Some((t.label.trim().parse().ok()?, t.at.y)))
            .filter(|(number, _)| f32::from(*number) > from + 1.0)
            .collect();
        assert!(numbers.len() >= 19, "from {from}: {numbers:?}");
        for pair in numbers.windows(2) {
            assert_eq!(pair[1].0, pair[0].0 + 1);
            assert!(
                (pair[1].1 - pair[0].1 - row).abs() < 1.0,
                "from {from}: {pair:?}"
            );
        }
    }
}

async fn code(ui: &mut Ui, message: code_view::Message) {
    let _ = ui.send(Message::CodeDialog(message)).await;
}

#[tokio::test]
async fn enter_in_the_text_does_not_move_an_open_search() {
    use keyboard::key::{Code, Named};
    let mut ui = editing().await;
    chord(&mut ui, Shortcut::FindInFile).await;
    code(&mut ui, code_view::Message::FindQuery("needle".into())).await;
    ui.settle();
    let mut line = (ui.targets().into_iter())
        .rfind(|t| t.label.trim() == "1")
        .expect("the first line's number, over what is behind the window");
    line.at.x += 80.0;
    ui.click_into(&line).await;
    let enter = keyboard::Key::Named(Named::Enter);
    let none = keyboard::Modifiers::empty();
    strike(&mut ui, enter.clone(), enter, Code::Enter, none).await;
    let field = ui.app.pointer.field_at_key();
    let editor = code_view::Place::Window.editor();
    assert!(field.is(editor), "in the text: {field:?}");
    ui.type_in("z").await;
    chord(&mut ui, Shortcut::Save).await;
    let mut text = on_disk(&ui, "notes.txt");
    assert_eq!(text.matches('z').count(), 1, "typed: {text:?}");
    text.retain(|c| c != 'z');
    for kept in ["intro", "the Needle here\n", "needle again\n"] {
        assert!(text.contains(kept), "typed over a match: {text:?}");
    }
}

#[tokio::test]
async fn a_save_that_ends_after_the_editor_was_left_blocks_nothing() {
    use code_view::{EditMessage, Leave, Message as Code};
    for edit_at_once in [false, true] {
        let mut ui = editing().await;
        let _ = ui.send(typed("first ")).await;
        let save = ui
            .app
            .update(Message::CodeDialog(Code::Edit(EditMessage::Save)));
        chord(&mut ui, Shortcut::Undo).await;
        code(&mut ui, Code::Leave(Leave::View)).await;
        assert!(!viewer(&ui).editing());
        if edit_at_once {
            press(&mut ui, Key::Char('e')).await;
            assert!(!viewer(&ui).editing(), "waits for what is saved");
        }
        let _ = ui.finish(save).await;
        if !edit_at_once {
            press(&mut ui, Key::Char('e')).await;
        }
        assert!(viewer(&ui).editing() && !viewer(&ui).unsaved());
        let _ = ui.send(typed("second ")).await;
        chord(&mut ui, Shortcut::Save).await;
        assert!(on_disk(&ui, "notes.txt").starts_with("second first intro"));
    }
}

#[tokio::test]
async fn editing_again_right_after_leaving_starts_from_what_was_saved() {
    use code_view::{Leave, Message as Code};
    let mut ui = editing().await;
    let _ = ui.send(typed("first ")).await;
    chord(&mut ui, Shortcut::Save).await;
    let read = ui.app.update(Message::CodeDialog(Code::Leave(Leave::View)));
    press(&mut ui, Key::Char('e')).await;
    let _ = ui.finish(read).await;
    assert!(viewer(&ui).editing(), "once it is read");
    let _ = ui.send(typed("second ")).await;
    chord(&mut ui, Shortcut::Save).await;
    assert!(on_disk(&ui, "notes.txt").starts_with("second first intro"));
}

#[tokio::test]
async fn the_editor_has_the_keys_again_when_it_is_back_on_screen() {
    use iced::keyboard::{Key as Press, Modifiers};
    async fn types(ui: &mut Ui) -> bool {
        let x = Press::Character("x".into());
        let fx = ui.key(x, Modifiers::empty(), Some("x")).await;
        fx.messages.iter().any(|m| m.contains("Act("))
    }
    let mut ui = editing().await;
    ui.moves_focus = true;
    let _ = ui.send(typed("x")).await;
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(dialog_title(&ui), Some("Save changes"));
    ui.settle();
    let back = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
    assert!(back.widget_ops >= 2, "scrolled back and focused: {back:?}");
    assert!(types(&mut ui).await, "after the question");

    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    ui.settle();
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert!(types(&mut ui).await, "after another tab");
}

#[tokio::test]
async fn edits_saved_behind_another_tab_are_not_called_unsaved() {
    use code_view::{EditMessage, Message as Code};
    let mut ui = editing().await;
    let _ = ui.send(typed("x")).await;
    let save = ui
        .app
        .update(Message::CodeDialog(Code::Edit(EditMessage::Save)));
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert!(!ui.app.tabs[0].unsaved_files().is_empty(), "not yet");
    let _ = ui.finish(save).await;
    assert!(on_disk(&ui, "notes.txt").starts_with('x'));
    assert!(ui.app.tabs[0].unsaved_files().is_empty());
    assert!(ui.app.tabs[0].parked_viewer.is_none());
    assert!(ui.app.unsaved_edits().is_empty());
}

#[tokio::test]
async fn find_in_files_for_other_text_starts_at_its_first_match() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("many.txt", &"foo\n".repeat(30));
        repo.write("other.txt", &"bar\n".repeat(30));
    })
    .await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "foo").await;
    for _ in 0..20 {
        press(&mut ui, Key::Down).await;
    }
    press(&mut ui, Key::Enter).await;
    let line = |ui: &Ui| find_state(ui).selected_target().and_then(|t| t.line);
    assert_eq!(line(&ui), Some(21));
    let same = ui.app.open_find_in_files(Some("foo".into()));
    let _ = ui.finish(same).await;
    assert_eq!(line(&ui), Some(21), "the same search goes on");
    let other = ui.app.open_find_in_files(Some("bar".into()));
    let _ = ui.finish(other).await;
    assert_eq!(line(&ui), Some(1));
}
