//! The Files tab: opened from `+`, its list, the file beside it, and what
//! happens to edits that are not saved (`files.rs`, `edit_file.rs`).

use std::sync::Arc;

use super::keyboard_tests::{chord, command_enter, dialog_title, find_text, input, press};
use super::ui_sweep::{Fixture, Ui};
use super::*;
use crate::features::changes::Group;
use crate::features::code_view::{self, EditMessage, Message as Code};
use crate::features::diff_view::Role;
use crate::features::files::Message as Files;
use crate::nav::{Key, Pane};
use crate::repo_tab::{Parts, Touched};

fn shots() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("GF_SHOT_DIR").map(std::path::PathBuf::from)?;
    std::fs::create_dir_all(&dir).expect("shot directory");
    Some(dir)
}

/// `src/deep/er/one.rs`, `src/two.rs` and `top.md`, beside the fixture's own.
async fn files() -> Ui {
    let mut ui = Ui::open_with(|repo| {
        std::fs::create_dir_all(repo.path().join("src/deep/er")).expect("folders");
        repo.write("src/deep/er/one.rs", "fn one() {\n    needle();\n}\n");
        repo.write("src/two.rs", "fn two() {}\n");
        repo.write("top.md", "# top\n");
    })
    .await;
    let _ = ui.send(Message::Key(Shortcut::New)).await;
    let _ = ui.click("Files").await;
    ui
}

fn state(ui: &Ui) -> &crate::features::files::State {
    &ui.app.active_tab().expect("a tab").files
}

fn viewer(ui: &Ui) -> &code_view::State {
    state(ui).viewer().expect("a file on the right")
}

async fn send(ui: &mut Ui, message: Files) {
    let id = ui.app.active_tab().expect("a tab").repo.id();
    let _ = ui.send(Message::Files(id, message)).await;
}

async fn select(ui: &mut Ui, path: &str) {
    send(ui, Files::Select(path.into())).await;
    assert_eq!(viewer(ui).path(), std::path::Path::new(path));
}

async fn typed(ui: &mut Ui, text: &str) {
    use iced::widget::text_editor::{Action, Edit};
    let edit = Action::Edit(Edit::Paste(Arc::new(text.into())));
    send(ui, Files::Viewer(Code::Edit(EditMessage::Act(edit)))).await;
}

/// The text of the shown file as it was read.
fn text(ui: &mut Ui) -> String {
    let tab = ui.app.active_tab_mut().expect("a tab");
    text_in(tab.files.viewer_mut().expect("a file"))
}

fn text_in(viewer: &mut code_view::State) -> String {
    use crate::feature::Feature;
    let _ = viewer.update(Code::SelectAll);
    match viewer.update(Code::Copy).output {
        Some(code_view::Output::Copy(text)) => text,
        other => panic!("nothing copied: {other:?}"),
    }
}

fn on_disk(ui: &Ui, path: &str) -> String {
    std::fs::read_to_string(ui.app.tabs[0].repo.cwd().join(path)).expect("file")
}

#[tokio::test]
async fn files_opens_a_tab_with_the_folders_and_shows_the_picked_file() {
    let mut ui = files().await;
    assert!(!ui.app.find_in_files_open, "a tab, not the window");
    assert!(ui.shows("Files"));
    assert!(ui.shows("src/") && ui.shows("top.md"));
    assert!(!ui.shows("two.rs"), "folders start folded");
    assert!(ui.shows("pick a file on the left"));

    let _ = ui.click("src/").await;
    assert!(ui.shows("two.rs"));
    let _ = ui.click("two.rs").await;
    assert_eq!(text(&mut ui), "fn two() {}\n");
    assert!(ui.app.code_dialog.is_none(), "beside the list");

    // Behind another tab it stays; its × closes it without showing it.
    let _ = ui.click("History").await;
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Commit));
    assert!(ui.shows("Files"));
    let _ = ui.click("Files").await;
    assert!(ui.shows("two.rs"), "as it was left");
    let _ = ui.send(Message::CloseFiles).await;
    assert!(!ui.shows("Files"));
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Commit));
}

/// `FILES` is the tab with every file, so what changed goes by another name.
#[tokio::test]
async fn lists_of_changed_files_are_titled_changes() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::CodeView(Role::Local)).await;
    assert!(ui.shows("Changes") && !ui.shows("Files"));

    let _ = ui.send(Message::CodeView(Role::Commit)).await;
    let head = ui.fixture.repo.git(&["log", "-1", "--format=%s"]);
    let _ = ui.click(&head).await;
    assert!(ui.shows("Changes") && !ui.shows("Files"));
}

#[tokio::test]
async fn a_clean_working_tree_keeps_the_title_of_its_list() {
    let mut ui = Ui::open().await;
    ui.fixture.repo.git(&["reset", "-q", "--hard"]);
    ui.fixture.repo.git(&["clean", "-fdq"]);
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    let _ = ui.send(Message::CodeView(Role::Local)).await;
    assert!(ui.shows("✓ clean"));
    assert!(ui.shows("Changes"));
}

#[tokio::test]
async fn the_find_button_opens_the_window_and_its_pick_shows_in_the_tab() {
    let mut ui = files().await;
    let _ = ui.click("⌕").await;
    assert!(ui.app.find_in_files_open);
    find_text(&mut ui, "needle()").await;
    press(&mut ui, Key::Enter).await;
    assert!(!ui.app.find_in_files_open);
    assert!(ui.app.code_dialog.is_none(), "not in a window of its own");
    assert_eq!(
        viewer(&ui).path(),
        std::path::Path::new("src/deep/er/one.rs")
    );
    assert_eq!(viewer(&ui).find_state(), (true, "needle()".into(), Some(1)));
    assert!(ui.shows("one.rs"), "its folders are open in the list");

    // From a Git view the tab comes to the front, and opens if it was closed.
    let _ = ui.click("History").await;
    for closed in [false, true] {
        if closed {
            let _ = ui.send(Message::CloseFiles).await;
            assert!(!state(&ui).open);
        }
        chord(&mut ui, Shortcut::FindInFiles).await;
        find_text(&mut ui, "fn two").await;
        press(&mut ui, Key::Enter).await;
        assert!(state(&ui).shown && ui.app.code_dialog.is_none());
        assert_eq!(viewer(&ui).path(), std::path::Path::new("src/two.rs"));
        assert_eq!(state(&ui).selected(), Some(viewer(&ui).path()));
        assert!(ui.shows("two.rs"), "and the list shows it");
        assert_eq!(ui.app.pane(), Pane::File);
    }
}

#[tokio::test]
async fn a_found_line_is_edited_in_place_and_the_results_follow() {
    let mut ui = files().await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "needle()").await;
    press(&mut ui, Key::Enter).await;
    press(&mut ui, Key::Char('e')).await;
    typed(&mut ui, "needle();\n").await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(
        on_disk(&ui, "src/deep/er/one.rs"),
        "fn one() {\n    needle();\nneedle();\n}\n",
        "typed at the match"
    );
    chord(&mut ui, Shortcut::FindInFiles).await;
    let results = ui.app.tabs[0].find_in_files.results();
    assert_eq!(results.match_count(), 2, "searched again");
}

#[tokio::test]
async fn the_keys_walk_the_folders_and_go_on_to_the_file() {
    let mut ui = files().await;
    assert_eq!(ui.app.pane(), Pane::Tree);
    assert_eq!(ui.app.panes(), [Pane::Sidebar, Pane::Tree, Pane::File]);
    // Folders come first: down to `src/`, whatever the fixture has above.
    for _ in 0..20 {
        press(&mut ui, Key::Down).await;
    }
    press(&mut ui, Key::Home).await;
    while !ui.shows("two.rs") {
        press(&mut ui, Key::Right).await;
        if !ui.shows("two.rs") {
            press(&mut ui, Key::Left).await;
            press(&mut ui, Key::Down).await;
        }
    }
    // Into `src/`: its folder, then the files after it.
    press(&mut ui, Key::Right).await;
    press(&mut ui, Key::Down).await;
    assert_eq!(viewer(&ui).path(), std::path::Path::new("src/lib.rs"));
    press(&mut ui, Key::Down).await;
    assert_eq!(viewer(&ui).path(), std::path::Path::new("src/two.rs"));
    // ← goes up to the folder, then folds it.
    press(&mut ui, Key::Left).await;
    assert!(ui.shows("two.rs"));
    press(&mut ui, Key::Left).await;
    assert_eq!(
        state(&ui).selected(),
        Some(std::path::Path::new("src/two.rs"))
    );
    press(&mut ui, Key::Enter).await;
    for _ in 0..3 {
        press(&mut ui, Key::Down).await;
    }

    // ⏎ on a file types in it, Esc goes back to the list.
    assert!(viewer(&ui).editing(), "without being asked");
    assert_eq!(ui.app.pane(), Pane::Tree, "the list keeps the keys");
    press(&mut ui, Key::Enter).await;
    assert_eq!(ui.app.pane(), Pane::File);
    chord(&mut ui, Shortcut::Escape).await;
    assert!(viewer(&ui).editing());
    assert_eq!(ui.app.pane(), Pane::Tree);
    chord(&mut ui, Shortcut::FindInFile).await;
    assert!(viewer(&ui).find_is_open(), "⌘F searches the shown file");
    send(&mut ui, Files::Viewer(Code::FindClose)).await;
    assert!(!viewer(&ui).find_is_open());
    assert!(state(&ui).shown);
    chord(&mut ui, Shortcut::ToggleLocal).await;
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Local));
}

#[tokio::test]
async fn the_keys_replace_in_the_shown_file_and_undo_takes_it_back() {
    // Which field has the keys is noted as a key passes through the widgets.
    async fn note_field(ui: &mut Ui) {
        let f1 = iced::keyboard::Key::Named(iced::keyboard::key::Named::F1);
        ui.key(f1, iced::keyboard::Modifiers::empty(), None).await;
    }

    let mut ui = files().await;
    ui.moves_focus = true;
    select(&mut ui, "src/deep/er/one.rs").await;
    chord(&mut ui, Shortcut::ReplaceInFile).await;
    send(&mut ui, Files::Viewer(Code::FindQuery("needle".into()))).await;
    send(&mut ui, Files::Viewer(Code::ReplaceQuery("pin".into()))).await;
    note_field(&mut ui).await;
    press(&mut ui, Key::Tab).await;
    note_field(&mut ui).await;
    press(&mut ui, Key::Enter).await;
    chord(&mut ui, Shortcut::Save).await;
    let path = "src/deep/er/one.rs";
    assert_eq!(on_disk(&ui, path), "fn one() {\n    pin();\n}\n");
    chord(&mut ui, Shortcut::Undo).await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, path), "fn one() {\n    needle();\n}\n");
    note_field(&mut ui).await;
    chord(&mut ui, Shortcut::Commit).await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, path), "fn one() {\n    pin();\n}\n", "all");
}

/// `discard` in the question about unsaved edits.
async fn discard(ui: &mut Ui) {
    let _ = ui.send(Message::Dialog(dialog::Message::Pick(1))).await;
}

/// `src/two.rs` with `// mine` typed at its top.
async fn edited() -> Ui {
    let mut ui = files().await;
    select(&mut ui, "src/two.rs").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "// mine\n").await;
    ui
}

fn open_tabs(ui: &Ui) -> Vec<String> {
    let files = state(ui);
    let mut paths = files.paths();
    paths
        .drain(..)
        .map(crate::widgets::format::repo_path)
        .collect()
}

#[tokio::test]
async fn every_picked_file_keeps_a_tab_with_its_edits_and_undo() {
    let mut ui = edited().await;
    assert!(ui.app.quit_at_stake());
    select(&mut ui, "top.md").await;
    assert_eq!(dialog_title(&ui), None, "nothing to ask");
    assert_eq!(open_tabs(&ui), ["src/two.rs", "top.md"]);
    assert_eq!(text(&mut ui), "# top\n");

    // A file already open goes back to its tab, edits and undo there.
    select(&mut ui, "src/two.rs").await;
    assert_eq!(open_tabs(&ui), ["src/two.rs", "top.md"]);
    assert!(viewer(&ui).unsaved());
    send(&mut ui, Files::Viewer(Code::Edit(EditMessage::Undo))).await;
    assert!(!viewer(&ui).unsaved());
    send(&mut ui, Files::Viewer(Code::Edit(EditMessage::Redo))).await;

    // ⌘⌥→ goes round the tabs.
    chord(&mut ui, Shortcut::PaneTerminal { back: false }).await;
    assert_eq!(viewer(&ui).path(), std::path::Path::new("top.md"));
    chord(&mut ui, Shortcut::PaneTerminal { back: true }).await;
    assert_eq!(viewer(&ui).path(), std::path::Path::new("src/two.rs"));
    assert!(viewer(&ui).unsaved());
}

#[tokio::test]
async fn dragging_a_file_tab_moves_it_and_keeps_the_shown_file() {
    let mut ui = files().await;
    select(&mut ui, "README.md").await;
    select(&mut ui, "src/main.rs").await;
    send(&mut ui, Files::Preview("src/lib.rs".into())).await;
    let [first, second, preview] = ["README.md", "src/main.rs", "src/lib.rs"].map(|path| {
        let path = std::path::Path::new(path);
        state(&ui).find_tab(path, None).expect("a tab")
    });
    send(&mut ui, Files::Show(second)).await;

    send(&mut ui, Files::Move(preview, first)).await;
    assert_eq!(open_tabs(&ui), ["src/lib.rs", "README.md", "src/main.rs"]);
    assert_eq!(viewer(&ui).request(), second);

    // The moved preview is kept: the next look opens beside it.
    send(&mut ui, Files::Preview("docs/guide.md".into())).await;
    assert_eq!(open_tabs(&ui).len(), 4);
}

#[tokio::test]
async fn arrows_only_preview_until_the_file_is_acted_on() {
    let mut ui = files().await;
    let _ = ui.click("src/").await;
    send(&mut ui, Files::Preview("top.md".into())).await;
    send(&mut ui, Files::Preview("src/two.rs".into())).await;
    assert_eq!(open_tabs(&ui), ["src/two.rs"], "one preview");

    // A click keeps it; the next preview goes beside it.
    send(&mut ui, Files::Select("src/two.rs".into())).await;
    send(&mut ui, Files::Preview("top.md".into())).await;
    assert_eq!(open_tabs(&ui), ["src/two.rs", "top.md"]);

    // Typing keeps it too.
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "x").await;
    send(&mut ui, Files::Preview("a.txt".into())).await;
    assert_eq!(open_tabs(&ui), ["src/two.rs", "top.md", "a.txt"]);
}

#[tokio::test]
async fn a_click_in_the_text_keeps_a_preview_and_takes_the_keys() {
    use crate::widgets::code_editor::{Input, Unit};
    use iced::widget::text_editor::Position;
    let mut ui = files().await;
    let _ = ui.click("src/").await;
    send(&mut ui, Files::Preview("src/two.rs".into())).await;
    assert!(viewer(&ui).editing(), "its editor opened by itself");
    ui.app.terminal_focused = true;

    let press = Input::Press {
        at: Position { line: 0, column: 3 },
        unit: Unit::Letter,
        extend: false,
    };
    let press = Code::Edit(EditMessage::Mouse(press));
    send(&mut ui, Files::Viewer(press)).await;
    assert_eq!(ui.app.pane(), Pane::File);
    assert!(!ui.app.terminal_focused, "⌘S and Esc are the file's");

    send(&mut ui, Files::Preview("top.md".into())).await;
    assert_eq!(open_tabs(&ui), ["src/two.rs", "top.md"]);
}

#[tokio::test]
async fn closing_a_file_asks_only_when_its_edits_would_be_lost() {
    let mut ui = edited().await;
    select(&mut ui, "top.md").await;
    let two = state(&ui).paths();
    assert_eq!(two.len(), 2);
    let request = state(&ui)
        .find_tab(std::path::Path::new("src/two.rs"), None)
        .expect("open");
    send(&mut ui, Files::Close(request)).await;
    assert_eq!(dialog_title(&ui), Some("Save changes"));
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(open_tabs(&ui), ["src/two.rs", "top.md"]);
    assert_eq!(viewer(&ui).path(), std::path::Path::new("src/two.rs"));

    send(&mut ui, Files::Close(request)).await;
    discard(&mut ui).await;
    assert_eq!(open_tabs(&ui), ["top.md"]);
    assert_eq!(on_disk(&ui, "src/two.rs"), "fn two() {}\n");

    let request = viewer(&ui).request();
    send(&mut ui, Files::Close(request)).await;
    assert_eq!(dialog_title(&ui), None);
    assert!(open_tabs(&ui).is_empty() && state(&ui).open);
}

#[tokio::test]
async fn closing_the_files_tab_saves_every_edited_file() {
    let mut ui = edited().await;
    select(&mut ui, "top.md").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "new ").await;
    let _ = ui.send(Message::CloseFiles).await;
    assert_eq!(dialog_title(&ui), Some("Save changes"));
    assert!(ui.shows("src/two.rs") && ui.shows("top.md"));
    chord(&mut ui, Shortcut::Enter).await;
    assert_eq!(on_disk(&ui, "src/two.rs"), "// mine\nfn two() {}\n");
    assert_eq!(on_disk(&ui, "top.md"), "new # top\n");
    assert!(!state(&ui).open);
}

#[tokio::test]
async fn a_save_that_fails_stays_with_the_edits() {
    let mut ui = edited().await;
    ui.fixture.repo.write("src/two.rs", "outside\n");
    let _ = ui.send(Message::CloseFiles).await;
    chord(&mut ui, Shortcut::Enter).await;
    assert!(viewer(&ui).unsaved(), "not lost, not left");
    assert!(ui.shows("not saved: the file changed on disk"));
    assert_eq!(on_disk(&ui, "src/two.rs"), "outside\n");
    assert!(state(&ui).open);
}

/// A tab behind others is checked against the disk when it is shown again.
#[tokio::test]
async fn a_file_changed_behind_its_tab_is_read_again() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    select(&mut ui, "a.txt").await;
    ui.fixture.repo.write("top.md", "changed\n");
    select(&mut ui, "top.md").await;
    assert_eq!(text(&mut ui), "changed\n");
}

/// The tab next to a closed one comes to the front as one that was picked.
#[tokio::test]
async fn closing_a_tab_reads_the_changed_file_behind_it_again() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    select(&mut ui, "a.txt").await;
    ui.fixture.repo.write("top.md", "changed\n");
    let shown = state(&ui)
        .find_tab(std::path::Path::new("a.txt"), None)
        .expect("open");
    send(&mut ui, Files::Close(shown)).await;
    assert_eq!(viewer(&ui).path(), std::path::Path::new("top.md"));
    assert_eq!(text(&mut ui), "changed\n");
}

#[tokio::test]
async fn only_the_last_files_keep_their_text() {
    let mut ui = files().await;
    for i in 0..12 {
        ui.fixture
            .repo
            .write(format!("f{i}.txt"), &format!("{i}\n"));
        select(&mut ui, &format!("f{i}.txt")).await;
    }
    assert_eq!(open_tabs(&ui).len(), 12);
    let first = state(&ui)
        .find_tab(std::path::Path::new("f0.txt"), None)
        .expect("open");
    assert!(!state(&ui).viewer_of(first).expect("tab").has_text());
    select(&mut ui, "f0.txt").await;
    assert_eq!(text(&mut ui), "0\n");
}

#[tokio::test]
async fn unsaved_edits_are_only_dropped_when_agreed() {
    let mut ui = edited().await;
    let _ = ui.app.close_tab(0);
    assert_eq!(dialog_title(&ui), Some("Close tab"));
    chord(&mut ui, Shortcut::Escape).await;

    // Esc only leaves the text; `discard` asks.
    press(&mut ui, Key::Enter).await;
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(dialog_title(&ui), None, "nothing is lost");
    assert!(viewer(&ui).unsaved());
    let _ = ui.click("↺").await;
    assert_eq!(dialog_title(&ui), Some("Discard edits"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!viewer(&ui).unsaved());

    // Closing the tab offers to save as well.
    typed(&mut ui, "x").await;
    let _ = ui.send(Message::CloseFiles).await;
    assert_eq!(dialog_title(&ui), Some("Save changes"));
    assert!(ui.shows("src/two.rs"));
    chord(&mut ui, Shortcut::Escape).await;
    assert!(state(&ui).open, "cancelled");
    let _ = ui.send(Message::CloseFiles).await;
    discard(&mut ui).await;
    assert!(!state(&ui).open);
    assert_eq!(on_disk(&ui, "src/two.rs"), "fn two() {}\n");
}

#[tokio::test]
async fn the_editor_marks_what_differs_from_head() {
    use crate::features::code_view::ChangeKind;
    let mut ui = files().await;
    let root = ui.app.tabs[0].repo.cwd().to_path_buf();
    // Not committed, not in the index: nothing to compare with.
    select(&mut ui, "src/two.rs").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "// mine\n").await;
    assert_eq!(viewer(&ui).changes(), []);
    chord(&mut ui, Shortcut::Save).await;

    for args in [&["add", "src/two.rs"][..], &["commit", "-qm", "two"]] {
        let git = std::process::Command::new("git")
            .current_dir(&root)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .expect("git");
        assert!(git.success());
    }
    chord(&mut ui, Shortcut::Refresh).await;
    assert_eq!(viewer(&ui).changes(), [], "committed");
    typed(&mut ui, "// new\n").await;
    let changes = viewer(&ui).changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, ChangeKind::Added);
}

#[tokio::test]
async fn what_changes_on_disk_shows_up() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    let root = ui.app.tabs[0].repo.cwd().to_path_buf();
    std::fs::write(root.join("top.md"), "# new\n").expect("write");
    std::fs::write(root.join("another.md"), "").expect("write");
    std::fs::remove_file(root.join("a.txt")).expect("a tracked file");
    assert!(ui.shows("a.txt"));
    let paths = ["top.md", "another.md", "a.txt"].map(Into::into);
    let id = ui.app.tabs[0].repo.id();
    let task = (ui.app).request_touched(id, Parts::STATUS, Touched::paths(&paths));
    let _ = ui.finish(task).await;
    assert_eq!(text(&mut ui), "# new\n");
    assert!(ui.shows("another.md"));
    assert!(!ui.shows("a.txt"), "deleted from the disk");

    // While it is behind another tab nothing is read; it catches up.
    let _ = ui.click("History").await;
    std::fs::write(root.join("top.md"), "# later\n").expect("write");
    chord(&mut ui, Shortcut::Refresh).await;
    let _ = ui.click("Files").await;
    assert_eq!(text(&mut ui), "# later\n");
}

#[tokio::test]
async fn an_edited_file_keeps_its_edits_when_it_changes_on_disk() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "mine ").await;
    let path = ui.app.tabs[0].repo.cwd().join("top.md");
    std::fs::write(&path, "outside\n").expect("write");
    chord(&mut ui, Shortcut::Refresh).await;
    assert!(viewer(&ui).unsaved());
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, "top.md"), "outside\n", "not overwritten");
    let _ = ui.click("Reload").await;
    assert_eq!(dialog_title(&ui), Some("Discard edits"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(viewer(&ui).editing() && !viewer(&ui).unsaved());
    assert_eq!(text(&mut ui), "outside\n");
}

#[tokio::test]
async fn an_editor_without_edits_follows_the_disk() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    assert!(viewer(&ui).editing());
    ui.fixture.repo.write("top.md", "# outside\n");
    chord(&mut ui, Shortcut::Refresh).await;
    // What is typed is added to the new text, and saving is not refused.
    typed(&mut ui, "mine ").await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, "top.md"), "mine # outside\n");
    // The read after the save leaves the steps to undo alone.
    send(&mut ui, Files::Viewer(Code::Edit(EditMessage::Undo))).await;
    assert!(viewer(&ui).unsaved());
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, "top.md"), "# outside\n");
}

#[tokio::test]
async fn long_files_are_edited_once_clicked() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("long.txt", &"a line\n".repeat(2_001));
    })
    .await;
    let _ = ui.send(Message::ShowFiles).await;
    select(&mut ui, "long.txt").await;
    assert!(!viewer(&ui).editing(), "its editor takes a while to open");
    assert!(ui.shows("↧") && !ui.shows("[ edit"), "nothing to turn on");
    ui.settle();
    let mut line = (ui.targets().into_iter())
        .find(|t| t.label.trim() == "3")
        .expect("the third line's number");
    line.at.x += 200.0;
    ui.click_into(&line).await;
    assert!(viewer(&ui).editing());
    typed(&mut ui, "!").await;
    chord(&mut ui, Shortcut::Save).await;
    let text = on_disk(&ui, "long.txt");
    assert_eq!(text.lines().nth(2), Some("a line!"), "where it was clicked");
}

#[tokio::test]
async fn a_click_in_the_viewers_window_types_there_but_not_beside_blame() {
    let mut ui = Ui::open().await;
    let version = gf_git::FileVersion::WorkTree;
    let open = ui.app.open_code_view("a.txt".into(), version, None);
    let _ = ui.finish(open).await;
    let editing = |ui: &Ui| ui.app.code_dialog.as_ref().is_some_and(|v| v.editing());
    let click = async |ui: &mut Ui| {
        ui.settle();
        let mut line = (ui.targets().into_iter())
            .rfind(|t| t.label.trim() == "3")
            .expect("the third line's number");
        line.at.x += 200.0;
        ui.click_into(&line).await;
    };
    let _ = ui.send(Message::CodeDialog(Code::ToggleBlame)).await;
    click(&mut ui).await;
    assert!(!editing(&ui), "blame stays");
    let _ = ui.send(Message::CodeDialog(Code::ToggleBlame)).await;
    click(&mut ui).await;
    assert!(editing(&ui));
}

#[tokio::test]
async fn files_too_large_to_edit_say_so() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("huge.txt", &"a line\n".repeat(5_001));
    })
    .await;
    let _ = ui.send(Message::ShowFiles).await;
    select(&mut ui, "huge.txt").await;
    assert!(ui.shows("read only") && !ui.shows("↧"));
}

/// `icon.svg`, `photo.png` and a broken `cut.png`.
async fn pictures() -> Ui {
    let mut ui = Ui::open_with(|repo| {
        let mut pixels = image::RgbaImage::new(320, 200);
        for (x, y, pixel) in pixels.enumerate_pixels_mut() {
            let inside = (x.abs_diff(160)).pow(2) + (y.abs_diff(100)).pow(2) < 90 * 90;
            let red = u8::try_from(x * 255 / 320).expect("a byte");
            *pixel = image::Rgba([red, 120, 200, if inside { 255 } else { 0 }]);
        }
        pixels.save(repo.path().join("photo.png")).expect("png");
        let whole = std::fs::read(repo.path().join("photo.png")).expect("png");
        std::fs::write(repo.path().join("cut.png"), &whole[..60]).expect("cut");
        repo.write(
            "icon.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\">\n\
             <circle cx=\"8\" cy=\"8\" r=\"7\" fill=\"#e5484d\"/>\n</svg>\n",
        );
    })
    .await;
    let _ = ui.send(Message::ShowFiles).await;
    ui
}

#[tokio::test]
async fn drawings_whose_text_is_not_edited_are_drawn_and_read() {
    let svg = |filler: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\">\
             <rect width=\"8\" height=\"8\"/>{filler}</svg>"
        )
    };
    let mut ui = Ui::open_with(|repo| {
        repo.write("minified.svg", &svg(&"<g></g>".repeat(4_000)));
        repo.write("large.svg", &svg(&"<!-- x -->\n".repeat(5_001)));
    })
    .await;
    let _ = ui.send(Message::ShowFiles).await;
    select(&mut ui, "minified.svg").await;
    assert!(ui.shows("16 × 16 · SVG"), "one line of 28 KB");

    select(&mut ui, "large.svg").await;
    assert!(ui.shows("16 × 16 · SVG"));
    let _ = ui.click("Source").await;
    assert!(!viewer(&ui).editing() && viewer(&ui).has_text());
    assert!(ui.shows("read only"));
    let _ = ui.click("Preview").await;
    assert!(ui.shows("16 × 16 · SVG"));
}

#[tokio::test]
async fn blame_is_beside_the_text_of_a_drawing_in_the_viewers_window() {
    let mut ui = pictures().await;
    let version = gf_git::FileVersion::WorkTree;
    let open = ui.app.open_code_view("icon.svg".into(), version, None);
    let _ = ui.finish(open).await;
    let shown = |ui: &Ui| {
        let viewer = ui.app.code_dialog.as_ref().expect("the window");
        (viewer.can_blame(), viewer.editing())
    };
    assert_eq!(shown(&ui), (false, false), "a picture");
    let _ = ui.send(Message::CodeDialog(Code::ShowSource)).await;
    assert_eq!(shown(&ui), (true, false));
    let _ = ui.click("Preview").await;
    assert_eq!(shown(&ui), (false, false));
}

/// `가격` and `café`, as editors wrote them before UTF-8, and no text.
const LEGACY: [(&str, &[u8]); 3] = [
    ("ko.txt", b"\xb0\xa1\xb0\xdd\n\xc7\xd2\xc0\xce\xb0\xa1\n"),
    ("fr.txt", b"caf\xe9\n"),
    ("data.bin", b"\x00\x01caf\xe9\n"),
];

async fn legacy() -> Ui {
    let ui = Ui::open_with(|repo| {
        for (name, bytes) in LEGACY {
            std::fs::write(repo.path().join(name), bytes).expect("write");
            repo.git(&["add", name]);
        }
        repo.git(&["commit", "-q", "-m", "Legacy files"]);
    });
    ui.await
}

#[tokio::test]
async fn blame_shows_files_that_are_not_utf8() {
    let mut ui = legacy().await;
    let read = [
        ("ko.txt", "가격\n할인가\n", "read only: EUC-KR"),
        ("fr.txt", "café\n", "read only: windows-1252"),
        ("data.bin", "", ""),
    ];
    for (name, text, note) in read {
        let open = ui
            .app
            .open_blame(name.into(), gf_git::FileVersion::WorkTree);
        let _ = ui.finish(open).await;
        let viewer = ui.app.code_dialog.as_ref().expect("the window");
        let binary = text.is_empty();
        assert_eq!((viewer.can_blame(), viewer.can_edit()), (!binary, false));
        assert_eq!(viewer.shown_blame().is_some(), !binary, "{name}");
        if !binary {
            assert!(ui.shows(note), "{name}");
            let viewer = ui.app.code_dialog.as_mut().expect("the window");
            assert_eq!(text_in(viewer), text);
        }
    }
}

#[tokio::test]
async fn a_file_that_is_not_utf8_is_never_written() {
    let mut ui = legacy().await;
    let _ = ui.send(Message::ShowFiles).await;
    for (name, bytes) in LEGACY {
        select(&mut ui, name).await;
        ui.settle();
        send(&mut ui, Files::Viewer(Code::StartEdit)).await;
        assert!(!viewer(&ui).editing(), "{name}");
        typed(&mut ui, "é").await;
        chord(&mut ui, Shortcut::Save).await;
        let path = ui.app.tabs[0].repo.cwd().join(name);
        assert_eq!(std::fs::read(path).expect("file"), bytes, "{name}");
    }
    select(&mut ui, "ko.txt").await;
    assert_eq!(text(&mut ui), "가격\n할인가\n");
}

/// The line `pattern` finds in `path`, picked in Find in Files as a regex.
async fn found_by_regex(ui: &mut Ui, pattern: &str) {
    use crate::features::find_in_files::{Message as Find, Toggle};
    chord(ui, Shortcut::FindInFiles).await;
    let _ = ui
        .send(Message::FindInFiles(Find::Toggle(Toggle::Regex)))
        .await;
    find_text(ui, pattern).await;
    press(ui, Key::Enter).await;
}

#[tokio::test]
async fn a_line_found_by_a_regex_is_marked_once_and_not_gone_back_to() {
    let mut ui = pictures().await;
    found_by_regex(&mut ui, "<cir.le").await;
    assert_eq!(viewer(&ui).marked_line(), Some(1));
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, " ").await;
    assert_eq!(viewer(&ui).marked_line(), None, "until something is typed");
    chord(&mut ui, Shortcut::Save).await;
    let _ = ui.click("Preview").await;
    assert!(ui.shows("16 × 16 · SVG"), "not its text again");
}

#[tokio::test]
async fn the_keys_beside_an_editor_that_opened_by_itself_still_work() {
    let mut ui = files().await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "fn two").await;
    press(&mut ui, Key::Enter).await;
    assert!(viewer(&ui).editing());
    assert_eq!(ui.app.pane(), Pane::File);
    chord(&mut ui, Shortcut::SelectAll).await;
    let copied = ui.send(input(Some(Shortcut::Copy), None)).await;
    assert_eq!(copied.clipboard, 1);

    // ⌘Z is gf's own while the editor has nothing to undo.
    typed(&mut ui, "fn mine() {}\n").await;
    chord(&mut ui, Shortcut::Save).await;
    select(&mut ui, "top.md").await;
    ui.app.focus_pane(Pane::File);
    chord(&mut ui, Shortcut::Undo).await;
    assert_eq!(on_disk(&ui, "src/two.rs"), "fn two() {}\n");
}

/// `both.txt` in the Files tab, edited on both sides of a merge to come.
async fn before_a_conflict() -> Ui {
    let mut ui = Ui::open_with(|repo| {
        repo.write("both.txt", "base\n");
        repo.commit_all("base");
        repo.git(&["switch", "-qc", "side"]);
        repo.write("both.txt", "side\n");
        repo.commit_all("side");
        repo.git(&["switch", "-q", "-"]);
        repo.write("both.txt", "here\n");
        repo.commit_all("here");
    })
    .await;
    let _ = ui.send(Message::ShowFiles).await;
    select(&mut ui, "both.txt").await;
    ui
}

async fn merge_side(ui: &mut Ui) {
    let _ = ui.fixture.repo.git_output(&["merge", "side"]);
    chord(ui, Shortcut::Refresh).await;
}

/// The working tree with this file's changes shown.
async fn changed(ui: &mut Ui, path: &str, group: Group) {
    let _ = ui.send(Message::CodeView(Role::Local)).await;
    let pick = crate::features::changes::Message::Select(path.into(), group);
    let _ = ui.send(Message::Changes(pick)).await;
}

#[tokio::test]
async fn a_diff_says_when_whitespace_changes_are_left_out() {
    let mut ui = files().await;
    changed(&mut ui, "a.txt", Group::Unstaged).await;
    let _ = ui.click("␣").await;
    let _ = ui.click("Whitespace ignored").await;
    assert!(ui.shows("␣"));
}

#[tokio::test]
async fn a_changed_file_is_opened_in_the_files_tab_at_its_change() {
    let lines = |changed: &str| {
        let line = |i| {
            if i == 60 {
                format!("{changed}\n")
            } else {
                format!("{i}\n")
            }
        };
        (1..=80).map(line).collect::<String>()
    };
    let mut ui = Ui::open_with(|repo| {
        repo.write("long.txt", &lines("old"));
        repo.write("gone.txt", "gone\n");
        repo.commit_all("long");
        repo.write("long.txt", &lines("new"));
        repo.write("fresh.txt", "one\ntwo\n");
        std::fs::remove_file(repo.path().join("gone.txt")).expect("removed");
    })
    .await;
    let front = |ui: &Ui| ui.app.tabs[0].files_in_front();

    changed(&mut ui, "long.txt", Group::Unstaged).await;
    assert!(!ui.shows("✕"), "nothing to close");
    let _ = ui.click("✎").await;
    assert!(front(&ui));
    assert_eq!(viewer(&ui).path(), std::path::Path::new("long.txt"));
    assert_eq!(viewer(&ui).marked_line(), Some(59));

    // The key, from the list and from the diff; a new file from its top.
    for pane in [Pane::Changes, Pane::Diff] {
        changed(&mut ui, "fresh.txt", Group::Untracked).await;
        ui.app.focus_pane(pane);
        press(&mut ui, Key::Char('e')).await;
        assert!(front(&ui), "{pane:?}");
        assert_eq!(viewer(&ui).path(), std::path::Path::new("fresh.txt"));
        assert_eq!(viewer(&ui).marked_line(), None);
    }

    changed(&mut ui, "gone.txt", Group::Unstaged).await;
    press(&mut ui, Key::Char('e')).await;
    assert!(!front(&ui), "there is no file to open");
}

#[tokio::test]
async fn the_diff_header_has_keys_from_the_list_and_the_diff() {
    let mut ui = pictures().await;
    for pane in [Pane::Changes, Pane::Diff] {
        changed(&mut ui, "a.txt", Group::Unstaged).await;
        ui.app.focus_pane(pane);
        assert!(!ui.shows("whitespace ignored"));
        press(&mut ui, Key::Char('w')).await;
        assert!(ui.shows("whitespace ignored"), "{pane:?}");
        press(&mut ui, Key::Char('w')).await;
        assert!(!ui.shows("whitespace ignored"), "{pane:?}");

        press(&mut ui, Key::Char('f')).await;
        assert!(ui.app.code_dialog.is_some(), "{pane:?}");
        assert!(ui.shows("Diff view"));
        chord(&mut ui, Shortcut::Escape).await;
        assert!(ui.app.code_dialog.is_none());
    }
}

/// The file the resolver is open on.
fn resolving(ui: &Ui) -> Option<&std::path::Path> {
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Local));
    ui.app.tabs[0].conflict.as_ref().map(|open| &*open.path)
}

#[tokio::test]
async fn a_file_with_conflicts_leads_to_the_resolver() {
    let both = std::path::Path::new("both.txt");
    let mut ui = before_a_conflict().await;
    assert!(!ui.shows("Resolve"));
    merge_side(&mut ui).await;
    assert!(ui.shows("1 conflict") && !ui.shows("✓ clean"));
    let _ = ui.click("Resolve").await;
    assert_eq!(resolving(&ui), Some(both));

    // The key does the same, from the file only.
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(resolving(&ui), None);
    let _ = ui.click("Files").await;
    ui.app.focus_pane(Pane::File);
    press(&mut ui, Key::Char('r')).await;
    assert_eq!(resolving(&ui), Some(both));

    // The window closes, or it would cover the resolver.
    chord(&mut ui, Shortcut::Escape).await;
    let version = gf_git::FileVersion::WorkTree;
    let open = ui.app.open_code_view(both.into(), version, None);
    let _ = ui.finish(open).await;
    press(&mut ui, Key::Char('r')).await;
    assert!(ui.app.code_dialog.is_none());
    assert_eq!(resolving(&ui), Some(both));
}

#[tokio::test]
async fn edits_from_before_a_conflict_wait_behind_the_resolver() {
    let mut ui = before_a_conflict().await;
    let _ = ui.fixture.repo.git_output(&["merge", "side"]);
    typed(&mut ui, "mine ").await;
    chord(&mut ui, Shortcut::Refresh).await;
    let _ = ui.click("Resolve").await;
    assert_eq!(dialog_title(&ui), None);
    assert!(resolving(&ui).is_some());
    chord(&mut ui, Shortcut::Escape).await;
    let _ = ui.click("Files").await;
    assert!(ui.app.tabs[0].files_in_front());
    assert!(viewer(&ui).unsaved());
}

#[tokio::test]
async fn a_conflict_closes_the_editor_until_it_is_resolved() {
    let mut ui = before_a_conflict().await;
    assert!(viewer(&ui).editing());
    merge_side(&mut ui).await;
    assert!(!viewer(&ui).editing(), "its marks are for the resolver");
    assert!(text(&mut ui).contains("<<<<<<<"));

    ui.fixture.repo.write("both.txt", "both\n");
    ui.fixture.repo.git(&["add", "both.txt"]);
    chord(&mut ui, Shortcut::Refresh).await;
    assert!(viewer(&ui).editing());
}

/// ⌥⌘F cannot open the editor of a file with conflicts: the bar only finds,
/// and nothing is left over for the editor that opens later.
#[tokio::test]
async fn replace_in_a_file_with_conflicts_only_finds() {
    let mut ui = before_a_conflict().await;
    merge_side(&mut ui).await;
    send(&mut ui, Files::Viewer(Code::ReplaceToggle)).await;
    assert!(viewer(&ui).find_state().0);
    assert!(!viewer(&ui).replacing());
}

#[tokio::test]
async fn tab_goes_past_an_editor_that_opened_by_itself() {
    let mut ui = files().await;
    ui.moves_focus = true;
    select(&mut ui, "top.md").await;
    assert!(viewer(&ui).editing());
    ui.app.focus_pane(Pane::Tree);
    let tab = || iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab);
    for _ in 0..2 {
        let _ = ui
            .key(tab(), iced::keyboard::Modifiers::empty(), None)
            .await;
        // The widgets got it first; now gf.
        press(&mut ui, Key::Tab).await;
    }
    assert!(!viewer(&ui).unsaved(), "no indent");
    assert_eq!(ui.app.pane(), Pane::Sidebar);
}

#[tokio::test]
async fn a_file_that_comes_back_is_edited_again() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    let path = ui.app.tabs[0].repo.cwd().join("top.md");
    std::fs::remove_file(&path).expect("removed");
    chord(&mut ui, Shortcut::Refresh).await;
    assert!(!viewer(&ui).editing());
    std::fs::write(&path, "# back\n").expect("written");
    chord(&mut ui, Shortcut::Refresh).await;
    assert!(viewer(&ui).editing());
    assert_eq!(text(&mut ui), "# back\n");
}

#[tokio::test]
async fn images_are_shown_and_not_edited() {
    let mut ui = pictures().await;
    select(&mut ui, "photo.png").await;
    assert!(ui.shows("320 × 200 · PNG"));
    assert!(!viewer(&ui).editing() && !ui.shows("↧"));
    press(&mut ui, Key::Enter).await;
    assert_eq!(ui.app.pane(), Pane::File);
    press(&mut ui, Key::Char('e')).await;
    assert!(!viewer(&ui).editing());
    chord(&mut ui, Shortcut::FindInFile).await;
    assert!(ui.app.find_in_files_open, "no text to search in this one");
    chord(&mut ui, Shortcut::Escape).await;

    select(&mut ui, "cut.png").await;
    assert!(ui.shows("This image cannot be shown"));
}

#[tokio::test]
async fn a_drawing_is_shown_until_its_text_is_asked_for() {
    let mut ui = pictures().await;
    select(&mut ui, "icon.svg").await;
    assert!(ui.shows("16 × 16 · SVG"));
    assert!(!viewer(&ui).editing());
    press(&mut ui, Key::Char('e')).await;
    assert!(viewer(&ui).editing());
    typed(&mut ui, "<!-- mine -->").await;
    chord(&mut ui, Shortcut::Save).await;
    assert!(on_disk(&ui, "icon.svg").starts_with("<!-- mine --><svg"));
    let _ = ui.click("Preview").await;
    assert!(ui.shows("16 × 16 · SVG"));

    // A line found in it is one of its text.
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "circle").await;
    press(&mut ui, Key::Enter).await;
    assert!(viewer(&ui).editing() && !ui.shows("16 × 16"));
    assert_eq!(viewer(&ui).find_state().2, Some(1));
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_pictures`.
#[tokio::test]
async fn shots_of_pictures() {
    let Some(dir) = shots() else { return };
    let mut ui = pictures().await;
    for theme in ["dark", "studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        for file in ["photo.png", "icon.svg", "a.txt"] {
            select(&mut ui, file).await;
            ui.shoot(&dir, &format!("picture-{theme}-{file}"));
        }
        typed(&mut ui, "mine ").await;
        let shown = viewer(&ui).request();
        send(&mut ui, Files::Close(shown)).await;
        ui.shoot(&dir, &format!("save-question-{theme}"));
        discard(&mut ui).await;
    }
    found_by_regex(&mut ui, "<cir.le").await;
    for theme in ["dark", "studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("marked-line-{theme}"));
    }
    let mut ui = before_a_conflict().await;
    merge_side(&mut ui).await;
    for theme in ["dark", "studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("conflicted-file-{theme}"));
    }
    let mut ui = pictures().await;
    changed(&mut ui, "a.txt", Group::Unstaged).await;
    for theme in ["dark", "studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("changed-file-{theme}"));
    }
    let toggle = crate::features::diff_view::Message::ToggleWhitespace;
    let _ = ui.send(Message::LocalDiff(toggle)).await;
    for theme in ["dark", "studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("ignored-whitespace-{theme}"));
    }
    ui.app.set_theme("dark");
    let _ = ui.click("⛶").await;
    for (theme, split) in [
        ("studio-dark", false),
        ("studio-light", true),
        ("dark", true),
    ] {
        ui.app.set_theme(theme);
        let _ = ui.send(Message::CodeDialog(Code::SetSplit(split))).await;
        ui.shoot(&dir, &format!("diff-view-{theme}"));
    }
}

#[tokio::test]
async fn shortcuts_type_nothing_in_the_editor() {
    use iced::keyboard::{Key as Press, Modifiers};
    let mut ui = long_list().await;
    ui.moves_focus = true;
    find_needle(&mut ui).await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    let typed = |messages: &[String]| messages.iter().any(|m| m.contains("Act("));
    let letter = |c: &str| Press::Character(c.into());
    let plain = ui.key(letter("x"), Modifiers::empty(), Some("x")).await;
    assert!(typed(&plain.messages), "the editor has the keys: {plain:?}");
    for (modifiers, text) in [
        (Modifiers::COMMAND, "s"),
        (Modifiers::COMMAND | Modifiers::ALT, "∫"),
    ] {
        // Off macOS, Ctrl+Alt with a character to type is AltGr.
        if modifiers.alt() && !cfg!(target_os = "macos") {
            continue;
        }
        let fx = ui.key(letter("b"), modifiers, Some(text)).await;
        assert!(!typed(&fx.messages), "{fx:?}");
    }
}

#[tokio::test]
async fn command_enter_in_the_editor_does_not_commit() {
    let mut ui = files().await;
    let repo = &ui.fixture.repo;
    repo.git(&["add", "top.md"]);
    let head = repo.head();
    let summary = commit_box::Message::Summary("from the commit box".into());
    let _ = ui.send(Message::Commit(summary)).await;
    select(&mut ui, "top.md").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    ui.settle();
    // The last "1": section counts come before the editor's numbers.
    let mut line = (ui.targets().into_iter())
        .rfind(|t| t.label.trim() == "1")
        .expect("the first line's number");
    line.at.x += 80.0;
    ui.click_into(&line).await;
    command_enter(&mut ui).await;
    let field = ui.app.pointer.field_at_key();
    assert!(field.is(code_view::Place::Tab.editor()), "{field:?}");
    assert_eq!(ui.fixture.repo.head(), head);
}

#[tokio::test]
async fn each_repository_keeps_its_own_files_tab() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "x").await;
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert!(!ui.shows("Files"));
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert!(viewer(&ui).unsaved());
    assert!(ui.shows("Files"));
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_the_files_tab`.
#[tokio::test]
async fn shots_of_the_files_tab() {
    let Some(dir) = shots() else { return };
    let mut ui = files().await;
    ui.shoot(&dir, "files-empty");
    let _ = ui.click("src/").await;
    select(&mut ui, "a.txt").await;
    let _ = ui.send(Message::Key(Shortcut::New)).await;
    ui.shoot(&dir, "files-menu");
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    ui.app.menu = None;
    for theme in ["dark", "modern-light", "studio-dark"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("files-{theme}"));
    }
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "// mine\n").await;
    ui.shoot(&dir, "files-unsaved-studio-dark");
    send(&mut ui, Files::Select("src/two.rs".into())).await;
    ui.shoot(&dir, "files-tabs-studio-dark");
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    ui.shoot(&dir, "files-editing-studio-dark");
    ui.app.set_theme("dark");
    ui.shoot(&dir, "files-editing-dark");
}

/// 120 files in three folders, and `needle` in the last one.
async fn long_list() -> Ui {
    let mut ui = Ui::open_with(|repo| {
        for folder in ["app", "features/deep", "widgets"] {
            std::fs::create_dir_all(repo.path().join("src").join(folder)).expect("folders");
            for i in 0..40 {
                repo.write(format!("src/{folder}/file_{i}.rs"), "fn some() {}\n");
            }
        }
        repo.write("src/widgets/target.rs", "fn needle() {}\n");
    })
    .await;
    ui.scrolls = true;
    ui
}

async fn find_needle(ui: &mut Ui) {
    chord(ui, Shortcut::FindInFiles).await;
    find_text(ui, "needle").await;
    press(ui, Key::Enter).await;
    ui.settle();
}

#[tokio::test]
async fn a_found_file_is_scrolled_to_and_lit_in_the_list() {
    let mut ui = long_list().await;
    // The tab opens for it: its list was never drawn.
    find_needle(&mut ui).await;
    assert!(ui.shows("target.rs"));
    assert!(ui.shows("file_9.rs"), "in the list, not only in the header");
    // Scrolled away and behind another tab, then found again.
    for _ in 0..2 {
        chord(&mut ui, Shortcut::Escape).await;
    }
    assert_eq!(ui.app.pane(), Pane::Tree);
    press(&mut ui, Key::Home).await;
    assert!(!ui.shows("file_9.rs"));
    let _ = ui.click("History").await;
    find_needle(&mut ui).await;
    assert!(ui.shows("file_9.rs"));
}

#[tokio::test]
async fn changed_and_new_files_have_a_code_that_follows_the_repository() {
    fn code(ui: &Ui, path: &str) -> Option<char> {
        let snap = ui.app.tabs[0].snapshot.as_ref().expect("loaded");
        snap.change_files
            .code_at(&snap.status.entries, std::path::Path::new(path))
    }
    let mut ui = files().await;
    assert_eq!(code(&ui, "a.txt"), Some('M'));
    assert_eq!(code(&ui, "b.txt"), Some('A'), "staged");
    assert_eq!(code(&ui, "c.txt"), Some('?'));
    assert_eq!(code(&ui, "src/lib.rs"), None);

    let folder = |ui: &Ui, path: &str| {
        let snap = ui.app.tabs[0].snapshot.as_ref().expect("loaded");
        snap.change_files.folder_code(std::path::Path::new(path))
    };
    assert_eq!(folder(&ui, "src"), Some('?'), "only new files under it");
    assert_eq!(folder(&ui, "src/deep/er"), Some('?'));
    ui.fixture.repo.write("src/lib.rs", "fn changed() {}\n");
    chord(&mut ui, Shortcut::Refresh).await;
    assert_eq!(folder(&ui, "src"), Some('M'), "one of them was there");
    assert_eq!(folder(&ui, "src/deep/er"), Some('?'));

    ui.fixture
        .repo
        .write("b.txt", "edited after it was staged\n");
    ui.fixture.repo.git(&["add", "a.txt"]);
    chord(&mut ui, Shortcut::Refresh).await;
    assert_eq!(code(&ui, "a.txt"), Some('M'), "staged or not");
    assert_eq!(code(&ui, "b.txt"), Some('A'), "still new");
    ui.fixture.repo.commit_all("all");
    chord(&mut ui, Shortcut::Refresh).await;
    assert_eq!(code(&ui, "a.txt"), None);
    assert_eq!(folder(&ui, "src"), None);

    let lib = ui.app.tabs[0].repo.cwd().join("src/lib.rs");
    std::fs::remove_file(lib).expect("a tracked file");
    chord(&mut ui, Shortcut::Refresh).await;
    assert_eq!(code(&ui, "src/lib.rs"), Some('D'));
    assert_eq!(folder(&ui, "src"), None, "nothing in it to show for it");
}

/// `view file` on `path`, as `group` of the working tree lists it.
async fn view_change(ui: &mut Ui, path: &str, group: Group) {
    use crate::features::changes::{Message as Changes, Output};
    let act = Changes::Act(Output::ViewFile(path.into(), group));
    let _ = ui.send(Message::Changes(act)).await;
    assert!(ui.app.code_dialog.is_none() && state(ui).shown);
}

#[tokio::test]
async fn view_file_shows_the_version_that_was_listed() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("a.txt", "staged version\n");
        repo.write("b.txt", "only staged\n");
        repo.git(&["add", "--", "a.txt", "b.txt"]);
        repo.write("a.txt", "worktree version\n");
        repo.git(&["rm", "--", "src/lib.rs"]);
    })
    .await;
    let _ = ui.send(Message::CodeView(Role::Local)).await;

    view_change(&mut ui, "a.txt", Group::Unstaged).await;
    assert!(viewer(&ui).can_edit() && !viewer(&ui).other_version);
    view_change(&mut ui, "b.txt", Group::Staged).await;
    assert!(viewer(&ui).can_edit(), "not changed since: the file itself");

    view_change(&mut ui, "a.txt", Group::Staged).await;
    assert_eq!(text(&mut ui), "staged version\n");
    assert!(viewer(&ui).other_version && !viewer(&ui).can_edit());
    let _ = ui.click("Current").await;
    assert!(viewer(&ui).can_edit() && !viewer(&ui).other_version);

    // Its row in the list and `e` go to the current one too.
    view_change(&mut ui, "a.txt", Group::Staged).await;
    select(&mut ui, "a.txt").await;
    assert!(!viewer(&ui).other_version);
    view_change(&mut ui, "a.txt", Group::Staged).await;
    press(&mut ui, Key::Char('e')).await;
    assert!(!viewer(&ui).other_version);

    view_change(&mut ui, "src/lib.rs", Group::Staged).await;
    assert!(text(&mut ui).contains("println!"), "as in HEAD");
}

#[tokio::test]
async fn another_version_of_a_file_with_unsaved_edits_opens_beside_them() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("a.txt", "staged version\n");
        repo.git(&["add", "--", "a.txt"]);
        repo.write("a.txt", "worktree version\n");
    })
    .await;
    view_change(&mut ui, "a.txt", Group::Unstaged).await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "typed ").await;
    view_change(&mut ui, "a.txt", Group::Staged).await;
    assert_eq!(dialog_title(&ui), None);
    assert_eq!(text(&mut ui), "staged version\n");
    assert_eq!(open_tabs(&ui), ["a.txt", "a.txt"]);
    assert_eq!(state(&ui).unsaved_files(), ["a.txt"]);
}

#[tokio::test]
async fn a_file_viewed_from_a_commit_opens_at_the_change() {
    let mut ui = Ui::open_with(|repo| {
        let lines: Vec<String> = (1..=300).map(|i| format!("line {i}")).collect();
        repo.write("far.txt", &(lines.join("\n") + "\n"));
        repo.commit_all("add far");
        repo.write(
            "far.txt",
            &(lines.join("\n").replace("line 250", "new 250") + "\n"),
        );
        repo.commit_all("change far");
    })
    .await;
    ui.scrolls = true;
    let _ = ui.click("change far").await;
    let _ = ui.right_click("far.txt").await;
    let _ = ui.click("View file").await;
    ui.settle();
    assert!(viewer(&ui).other_version);
    let labels: Vec<String> = ui.targets().into_iter().map(|t| t.label).collect();
    let numbered = |n: &str| labels.iter().any(|label| label.trim() == n);
    // A bare "1" may be a section's count, so the first line is told by its text.
    let first = labels.iter().any(|label| label.trim() == "line 1");
    assert!(numbered("250") && !first, "scrolled there");
    assert_eq!(viewer(&ui).selected_line().as_deref(), Some("new 250"));
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_view_file_and_blame`.
#[tokio::test]
async fn shots_of_view_file_and_blame() {
    let Some(dir) = shots() else { return };
    let mut ui = Ui::open().await;
    let _ = ui.click("second").await;
    for (item, name) in [("view file", "view-file"), ("blame", "blame-window")] {
        let _ = ui.right_click("a.txt").await;
        let _ = ui.click(item).await;
        for theme in ["dark", "studio-light", "studio-dark"] {
            ui.app.set_theme(theme);
            ui.settle();
            ui.shoot(&dir, &format!("{name}-{theme}"));
        }
        ui.app.set_theme("dark");
        let _ = ui.send(Message::CodeView(Role::Commit)).await;
    }
}

#[tokio::test]
async fn the_files_tab_has_no_blame() {
    let mut ui = long_list().await;
    find_needle(&mut ui).await;
    assert!(viewer(&ui).has_text(), "the file is read");
    assert!(!ui.shows("Blame"));
    chord(&mut ui, Shortcut::BlameInViewer).await;
    assert!(!viewer(&ui).can_blame());
    assert!(!viewer(&ui).blame_shown());
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_a_found_file`.
#[tokio::test]
async fn shots_of_a_found_file() {
    let Some(dir) = shots() else { return };
    let mut ui = long_list().await;
    find_needle(&mut ui).await;
    for theme in ["dark", "studio-dark", "modern-light"] {
        ui.app.set_theme(theme);
        ui.shoot(&dir, &format!("found-{theme}"));
    }
}

#[tokio::test]
async fn a_list_that_cannot_be_read_is_not_read_over_and_over() {
    let mut ui = files().await;
    let index = ui.fixture.repo.path().join(".git/index");
    let good = std::fs::read(&index).expect("index");
    std::fs::write(&index, "broken").expect("write");
    let id = ui.app.tabs[0].repo.id();
    ui.app.tabs[0].files.touch(&Touched::all());
    let read = ui.app.files_due(id);
    // Without an end this would never come back.
    let _ = ui.finish(read).await;
    assert!(!ui.shows("top.md"), "the error is shown instead");
    std::fs::write(&index, good).expect("write");
    ui.app.tabs[0].files.touch(&Touched::all());
    let read = ui.app.files_due(id);
    let _ = ui.finish(read).await;
    assert!(ui.shows("top.md"), "read again once something changed");
}

#[tokio::test]
async fn a_match_in_a_file_with_unsaved_edits_is_gone_to() {
    let mut ui = files().await;
    select(&mut ui, "src/deep/er/one.rs").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "// mine\n").await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "needle()").await;
    press(&mut ui, Key::Enter).await;
    assert!(ui.app.dialog.is_none() && viewer(&ui).unsaved());
    let found = viewer(&ui).find_state();
    assert_eq!(found, (true, "needle()".into(), Some(2)));
    typed(&mut ui, "other()").await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(
        on_disk(&ui, "src/deep/er/one.rs"),
        "// mine\nfn one() {\n    other();\n}\n",
        "the match was selected"
    );
}

#[tokio::test]
async fn a_match_in_another_file_opens_beside_the_edits() {
    let mut ui = edited().await;
    chord(&mut ui, Shortcut::FindInFiles).await;
    find_text(&mut ui, "needle()").await;
    press(&mut ui, Key::Enter).await;
    assert_eq!(dialog_title(&ui), None);
    assert_eq!(open_tabs(&ui), ["src/two.rs", "src/deep/er/one.rs"]);
    assert_eq!(on_disk(&ui, "src/two.rs"), "fn two() {}\n");
    let one = std::path::Path::new("src/deep/er/one.rs");
    assert_eq!(viewer(&ui).path(), one);
    assert_eq!(viewer(&ui).find_state(), (true, "needle()".into(), Some(1)));
    assert!(ui.shows("one.rs"));
}

/// A linked worktree on the merged branch `done`, its tab holding unsaved
/// edits to `a.txt`; the main tree's tab is shown.
async fn edits_in_a_worktree(folder: &tempfile::TempDir) -> (Ui, std::path::PathBuf) {
    let root = folder.path().canonicalize().expect("worktree parent");
    let path = gf_test_support::without_verbatim_prefix(root).join("wt");
    let mut ui = Ui::open().await;
    let at = path.to_str().expect("path");
    let repo = &ui.fixture.repo;
    repo.git(&["worktree", "add", "-q", "-b", "done", at]);
    let _ = ui.send(Message::Open(path.clone())).await;
    let _ = ui.send(Message::ShowFiles).await;
    select(&mut ui, "a.txt").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "mine ").await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    assert_eq!(ui.app.tabs[1].unsaved_files(), ["a.txt"]);
    (ui, path)
}

#[tokio::test]
async fn a_worktree_removed_outside_gf_keeps_its_tab_while_edits_are_unsaved() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let (mut ui, path) = edits_in_a_worktree(&folder).await;
    let at = path.to_str().expect("path");
    let repo = &ui.fixture.repo;
    repo.git(&["worktree", "remove", "--force", at]);
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    assert_eq!(ui.app.tabs.len(), 2);
    assert_eq!(ui.app.tabs[1].unsaved_files(), ["a.txt"]);
    assert!(ui.app.tabs[1].folder_gone_noted);
}

#[tokio::test]
async fn cleaning_up_leaves_a_worktree_with_unsaved_edits() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let (mut ui, path) = edits_in_a_worktree(&folder).await;
    let id = ui.app.tabs[0].repo.id();
    let base = ui.fixture.repo.git(&["branch", "--show-current"]);
    for edited in [true, false] {
        if !edited {
            ui.app.tabs[1].files.close();
        }
        let trees = vec![(path.clone(), Some("done".to_owned()))];
        let clean = (ui.app).cleanup_trees(id, "clean up".into(), base.trim().into(), trees, true);
        let _ = ui.finish(clean).await;
        assert_eq!(path.exists(), edited);
        assert_eq!(ui.app.tabs.len(), 1 + usize::from(edited));
    }
}

#[tokio::test]
async fn removing_a_worktree_names_the_unsaved_edits_it_loses() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let (mut ui, path) = edits_in_a_worktree(&folder).await;
    let mode = worktrees::RefsMode::Worktrees;
    let _ = ui.send(Message::RefsMode(mode)).await;
    for m in [
        worktrees::Message::Select(path.clone()),
        worktrees::Message::Act(worktrees::Action::Remove),
    ] {
        let _ = ui.send(Message::Worktrees(m)).await;
    }
    assert!(ui.shows("Edits to a.txt are not saved and will be lost."));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!path.exists());
    assert_eq!(ui.app.tabs.len(), 1, "agreed: its tab closes");
}

#[tokio::test]
async fn a_folder_that_is_moved_away_takes_its_files_off_the_list() {
    let mut ui = files().await;
    ui.fixture.repo.commit_all("tracked");
    let root = ui.app.tabs[0].repo.cwd().to_path_buf();
    let out = tempfile::tempdir().expect("a place outside");
    let listed = |ui: &Ui, path: &str| {
        let list = state(ui).current_list().expect("a list");
        list.files
            .iter()
            .any(|file| file.as_path() == Path::new(path))
    };
    assert!(listed(&ui, "src/deep/er/one.rs"));

    // The watcher names the folder alone, not what was in it.
    let refresh = async |ui: &mut Ui, path: &str| {
        let id = ui.app.tabs[0].repo.id();
        let touched = Touched::paths(&[path.into()]);
        let task = ui.app.request_touched(id, Parts::STATUS, touched);
        let _ = ui.finish(task).await;
    };
    std::fs::rename(root.join("src/deep"), out.path().join("deep")).expect("moved");
    refresh(&mut ui, "src/deep").await;
    assert!(!listed(&ui, "src/deep/er/one.rs"));
    assert!(listed(&ui, "src/two.rs"), "the others stay");

    // A file in the place of a folder.
    std::fs::rename(root.join("src"), out.path().join("src")).expect("moved");
    std::fs::write(root.join("src"), "a file now\n").expect("written");
    refresh(&mut ui, "src").await;
    assert!(!listed(&ui, "src/two.rs"));
    assert!(listed(&ui, "src"));
}

#[tokio::test]
async fn a_conflicted_file_that_is_gone_is_not_listed() {
    let mut ui = Ui::open_with(|repo| {
        std::fs::create_dir_all(repo.path().join("src")).expect("folder");
        for name in ["src/gone.rs", "src/kept.rs"] {
            repo.write(name, "base\n");
        }
        repo.commit_all("base");
        repo.git(&["switch", "-qc", "side"]);
        for name in ["src/gone.rs", "src/kept.rs"] {
            repo.write(name, "side\n");
        }
        repo.commit_all("side");
        repo.git(&["switch", "-q", "-"]);
        for name in ["src/gone.rs", "src/kept.rs"] {
            repo.write(name, "here\n");
        }
        repo.commit_all("here");
        let _ = repo.git_output(&["merge", "side"]);
        std::fs::remove_file(repo.path().join("src/gone.rs")).expect("removed");
    })
    .await;
    let _ = ui.send(Message::Key(Shortcut::New)).await;
    let _ = ui.click("Files").await;
    let _ = ui.click("src/").await;
    assert!(ui.shows("kept.rs"));
    assert!(!ui.shows("gone.rs"));
}

#[tokio::test]
async fn ignored_files_are_listed_and_saved_without_a_copy() {
    let mut ui = Ui::open_with(|repo| {
        std::fs::create_dir_all(repo.path().join("out/sub")).expect("folders");
        repo.write(".gitignore", "*.env\nout/\n");
        repo.write("local.env", "KEY=1\n");
        repo.write("out/sub/built.txt", "built\n");
    })
    .await;
    let _ = ui.send(Message::Key(Shortcut::New)).await;
    let _ = ui.click("Files").await;
    assert!(ui.shows("local.env") && ui.shows("out/"));
    let list = state(&ui).current_list().expect("read");
    let searched = |name: &str| list.files.iter().any(|f| f.ends_with(name));
    assert!(!searched("local.env") && !searched("built.txt"));

    // An ignored folder is read only once it is unfolded.
    assert_eq!(state(&ui).lists("out/sub".as_ref()), Some(false));
    let _ = ui.click("out/").await;
    assert!(ui.shows("sub/"));
    let _ = ui.click("sub/").await;
    let _ = ui.click("built.txt").await;
    assert_eq!(text(&mut ui), "built\n");

    select(&mut ui, "local.env").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "NEW=2\n").await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(on_disk(&ui, "local.env"), "NEW=2\nKEY=1\n");
    assert!(ui.app.tabs[0].undo.undo.is_empty(), "no copy of it is kept");
}

/// Types a name into the box in the tree, and ⏎.
async fn name(ui: &mut Ui, name: &str) {
    send(ui, Files::Name(name.into())).await;
    send(ui, Files::NameSubmit).await;
}

fn naming_error(ui: &mut Ui) -> Option<String> {
    let tab = ui.app.active_tab_mut().expect("a tab");
    tab.files.naming_mut().and_then(|n| n.error.clone())
}

#[tokio::test]
async fn a_new_file_is_made_in_the_selected_folder_and_edited() {
    let mut ui = files().await;
    let _ = ui.click("src/").await;
    let _ = ui.click("two.rs").await;
    press(&mut ui, Key::Left).await;
    press(&mut ui, Key::Char('n')).await;
    assert!(ui.app.dialog.is_none(), "named in the tree");
    name(&mut ui, "new/three.rs").await;

    assert_eq!(on_disk(&ui, "src/new/three.rs"), "");
    assert_eq!(viewer(&ui).path(), std::path::Path::new("src/new/three.rs"));
    assert!(viewer(&ui).editing(), "ready to write in");
    assert!(ui.shows("three.rs") && ui.shows("new/"), "listed, unfolded");
}

#[tokio::test]
async fn a_new_file_never_takes_the_place_of_one() {
    let mut ui = files().await;
    send(&mut ui, Files::NewFile("".into())).await;
    name(&mut ui, "top.md").await;
    assert_eq!(
        naming_error(&mut ui).as_deref(),
        Some("top.md already exists")
    );
    assert!(ui.shows("top.md already exists"));
    assert_eq!(on_disk(&ui, "top.md"), "# top\n");
    assert!(state(&ui).viewer().is_none());

    chord(&mut ui, Shortcut::Escape).await;
    send(&mut ui, Files::NameCancel).await;
    assert!(!ui.shows("top.md already exists"));
}

#[tokio::test]
async fn a_new_folder_is_listed_while_it_is_empty() {
    let mut ui = files().await;
    let _ = ui.click("src/").await;
    send(&mut ui, Files::NewFolder("src".into())).await;
    name(&mut ui, "fresh/inner").await;
    assert!(ui.app.tabs[0].repo.cwd().join("src/fresh/inner").is_dir());
    assert!(ui.shows("fresh/inner/"), "shown, though git lists no file");

    send(&mut ui, Files::NewFile("src/fresh/inner".into())).await;
    name(&mut ui, "in.txt").await;
    assert!(ui.shows("in.txt"));
}

#[tokio::test]
async fn a_new_file_in_an_ignored_folder_is_listed() {
    let mut ui = Ui::open_with(|repo| {
        std::fs::create_dir_all(repo.path().join("out")).expect("folder");
        repo.write(".gitignore", "out/\n");
        repo.write("out/built.txt", "built\n");
    })
    .await;
    let _ = ui.send(Message::Key(Shortcut::New)).await;
    let _ = ui.click("Files").await;
    send(&mut ui, Files::NewFile("out".into())).await;
    name(&mut ui, "mine.txt").await;
    assert_eq!(on_disk(&ui, "out/mine.txt"), "");
    assert_eq!(state(&ui).lists("out/mine.txt".as_ref()), Some(true));
    assert!(ui.shows("mine.txt"));
}

#[tokio::test]
async fn undoing_a_new_file_closes_its_tab_unless_edited() {
    let mut ui = files().await;
    for (file, edit) in [("plain.txt", false), ("edited.txt", true)] {
        send(&mut ui, Files::NewFile("".into())).await;
        name(&mut ui, file).await;
        if edit {
            typed(&mut ui, "not saved").await;
        }
        chord(&mut ui, Shortcut::Escape).await;
        chord(&mut ui, Shortcut::Undo).await;
        assert!(!ui.app.tabs[0].repo.cwd().join(file).exists());
        let open = state(&ui).paths();
        assert_eq!(open.contains(&std::path::Path::new(file)), edit, "{open:?}");
    }
}
