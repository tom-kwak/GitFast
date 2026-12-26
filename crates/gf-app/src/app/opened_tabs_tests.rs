//! The order of the main area's opened tabs (`repo_tab/opened.rs`): as
//! opened, dragged like the repository tabs, moved with ⌘⌥[ / ⌘⌥].

use iced::{Point, mouse};
use serde_json::json;

use super::keyboard_tests::chord;
use super::request_tests::Fake;
use super::ui_sweep::Ui;
use super::*;
use crate::repo_tab::OpenedTab::{self, Files, Requests, Terminal};

fn order(ui: &Ui) -> Vec<OpenedTab> {
    ui.app.active_tab().expect("a tab").opened_tabs()
}

/// Where the tab named `label` is on screen.
fn at(ui: &Ui, label: &str) -> Point {
    let targets = ui.targets();
    let tab = targets.iter().find(|t| t.label.contains(label));
    tab.unwrap_or_else(|| panic!("{label} on screen")).at
}

/// The Files tab, then the requests'.
async fn files_then_requests() -> Fake {
    let mut f = Fake::open(json!({})).await;
    let _ = f.ui.send(Message::ShowFiles).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert_eq!(order(&f.ui), [Files, Requests]);
    f
}

#[tokio::test]
async fn opened_tabs_stand_in_the_order_they_were_opened() {
    let mut f = files_then_requests().await;
    let ui = &mut f.ui;
    assert!(at(ui, "WORKING TREE").x < at(ui, "FILES").x);
    assert!(at(ui, "FILES").x < at(ui, "MERGE REQUESTS").x);

    // Going to one that is open leaves it where it is.
    let _ = ui.send(Message::ShowFiles).await;
    assert_eq!(order(ui), [Files, Requests]);
    // Closed and opened again, it is the last one opened.
    let _ = ui.send(Message::CloseFiles).await;
    assert_eq!(order(ui), [Requests]);
    let _ = ui.send(Message::ShowFiles).await;
    assert_eq!(order(ui), [Requests, Files]);
}

#[tokio::test]
async fn a_dragged_opened_tab_comes_to_the_front_and_moves() {
    let mut f = files_then_requests().await;
    let ui = &mut f.ui;
    let _ = ui.send(Message::CodeView(diff_view::Role::Commit)).await;
    let (files, requests) = (at(ui, "FILES"), at(ui, "MERGE REQUESTS"));

    // Far past the right end, and drawn again on the way.
    let to = Point::new(requests.x + 300.0, requests.y);
    for (at, event) in [
        (files, mouse::Event::ButtonPressed(mouse::Button::Left)),
        (
            Point::new(files.x + 10.0, files.y),
            mouse::Event::CursorMoved { position: files },
        ),
        (to, mouse::Event::CursorMoved { position: to }),
        (to, mouse::Event::ButtonReleased(mouse::Button::Left)),
    ] {
        let _ = ui.mouse(at, event).await;
    }
    assert_eq!(order(ui), [Requests, Files]);
    assert!(at(ui, "MERGE REQUESTS").x < at(ui, "FILES").x);
    let tab = ui.app.active_tab().expect("a tab");
    assert!(tab.files_in_front(), "the dragged tab is shown");

    // A click is still a click.
    let _ = ui.click("⎇ MERGE REQUESTS").await;
    assert_eq!(order(ui), [Requests, Files]);
    let tab = ui.app.active_tab().expect("a tab");
    assert_eq!(tab.git_view(), Some(diff_view::Role::Request));
}

#[tokio::test]
async fn a_tab_closed_while_dragged_moves_nothing() {
    let mut f = files_then_requests().await;
    let ui = &mut f.ui;
    let _ = ui.send(Message::CloseFiles).await;
    let _ = ui.send(Message::MoveOpenedTab(Files, Requests)).await;
    assert_eq!(order(ui), [Requests]);
}

#[tokio::test]
async fn the_shortcut_moves_the_opened_tab_in_front_and_stops_at_the_ends() {
    let mut f = files_then_requests().await;
    let ui = &mut f.ui;
    let terminal = &mut ui.app.active_tab_mut().expect("a tab").terminal;
    // Its place only: no shell is started.
    terminal.show(true);
    terminal.leave_tab();
    let _ = ui.send(Message::ShowFiles).await;
    assert_eq!(order(ui), [Files, Requests, Terminal]);

    let right = Shortcut::MoveOpenedTab { right: true };
    chord(ui, right).await;
    assert_eq!(order(ui), [Requests, Files, Terminal]);
    chord(ui, right).await;
    chord(ui, right).await;
    assert_eq!(order(ui), [Requests, Terminal, Files], "already last");
    chord(ui, Shortcut::MoveOpenedTab { right: false }).await;
    assert_eq!(order(ui), [Requests, Files, Terminal]);

    // History and Working Tree stay where they are.
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    chord(ui, right).await;
    assert_eq!(order(ui), [Requests, Files, Terminal]);
}

/// The strip with every tab open, at rest and while one is dragged.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_opened_tabs`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_opened_tabs() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let mut f = files_then_requests().await;
    let ui = &mut f.ui;
    let terminal = &mut ui.app.active_tab_mut().expect("a tab").terminal;
    terminal.show(true);
    terminal.leave_tab();
    let _ = ui.send(Message::ShowFiles).await;
    for theme in ["dark", "studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("opened-tabs-{theme}"));
    }
    let files = ui.targets();
    let files = files.iter().find(|t| t.label.contains("Files"));
    let files = files.expect("the tab").at;
    let to = Point::new(files.x + 90.0, files.y);
    for (at, event) in [
        (files, mouse::Event::ButtonPressed(mouse::Button::Left)),
        (to, mouse::Event::CursorMoved { position: to }),
        (to, mouse::Event::CursorMoved { position: to }),
    ] {
        let _ = ui.mouse(at, event).await;
    }
    ui.shoot(&dir, "opened-tabs-dragged");
}
