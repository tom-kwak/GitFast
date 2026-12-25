//! The Files tab: opened from `+`, its list, the file beside it, and what
//! happens to edits that are not saved (`files.rs`, `edit_file.rs`).

use std::sync::Arc;

use super::keyboard_tests::{chord, command_enter, dialog_title, find_text, press};
use super::ui_sweep::{Fixture, Ui};
use super::*;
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
    let _ = ui.click("files").await;
    ui
}

fn state(ui: &Ui) -> &crate::features::files::State {
    &ui.app.active_tab().expect("a tab").files
}

fn viewer(ui: &Ui) -> &code_view::State {
    state(ui).viewer.as_ref().expect("a file on the right")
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
    use crate::feature::Feature;
    let tab = ui.app.active_tab_mut().expect("a tab");
    let viewer = tab.files.viewer.as_mut().expect("a file");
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
    assert!(ui.shows("≡ FILES"));
    assert!(ui.shows("src/") && ui.shows("top.md"));
    assert!(!ui.shows("two.rs"), "folders start folded");
    assert!(ui.shows("pick a file on the left"));

    let _ = ui.click("src/").await;
    assert!(ui.shows("two.rs"));
    let _ = ui.click("two.rs").await;
    assert_eq!(text(&mut ui), "fn two() {}\n");
    assert!(ui.app.code_dialog.is_none(), "beside the list");

    // Behind another tab it stays; its × closes it without showing it.
    let _ = ui.click("◆ HISTORY").await;
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Commit));
    assert!(ui.shows("≡ FILES"));
    let _ = ui.click("≡ FILES").await;
    assert!(ui.shows("two.rs"), "as it was left");
    let _ = ui.send(Message::CloseFiles).await;
    assert!(!ui.shows("≡ FILES"));
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Commit));
}

#[tokio::test]
async fn the_find_button_opens_the_window_and_its_pick_shows_in_the_tab() {
    let mut ui = files().await;
    let _ = ui.click("find ⌘⇧F").await;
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
    let _ = ui.click("◆ HISTORY").await;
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

    // ⏎ on a file goes to it, `e` edits it, Esc goes back step by step.
    press(&mut ui, Key::Enter).await;
    assert_eq!(ui.app.pane(), Pane::File);
    press(&mut ui, Key::Char('e')).await;
    assert!(viewer(&ui).editing());
    chord(&mut ui, Shortcut::Escape).await;
    assert!(!viewer(&ui).editing());
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(ui.app.pane(), Pane::Tree);
    chord(&mut ui, Shortcut::FindInFile).await;
    assert!(viewer(&ui).find_is_open(), "⌘F searches the shown file");
    chord(&mut ui, Shortcut::Escape).await;
    assert!(!viewer(&ui).find_is_open());
    assert!(state(&ui).shown);
    chord(&mut ui, Shortcut::ToggleLocal).await;
    assert_eq!(ui.app.tabs[0].git_view(), Some(Role::Local));
}

#[tokio::test]
async fn edits_wait_while_other_files_are_shown() {
    let mut ui = files().await;
    select(&mut ui, "src/two.rs").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "// mine\n").await;
    assert!(viewer(&ui).unsaved());

    select(&mut ui, "top.md").await;
    assert!(ui.app.dialog.is_none(), "nothing is lost, nothing is asked");
    assert!(!viewer(&ui).editing());
    assert!(ui.shows("●"), "marked in the list");
    assert!(ui.app.quit_at_stake());

    select(&mut ui, "src/two.rs").await;
    assert!(viewer(&ui).unsaved(), "back with its edits");
    chord(&mut ui, Shortcut::Save).await;
    assert!(!viewer(&ui).unsaved());
    assert_eq!(on_disk(&ui, "src/two.rs"), "// mine\nfn two() {}\n");
    chord(&mut ui, Shortcut::Escape).await;
    assert!(!viewer(&ui).editing());
    assert_eq!(text(&mut ui), "// mine\nfn two() {}\n");

    // gf's own ⌘Z takes the save back, and the shown file follows.
    let _ = ui.send(Message::Undo).await;
    assert_eq!(on_disk(&ui, "src/two.rs"), "fn two() {}\n");
    assert_eq!(text(&mut ui), "fn two() {}\n");
}

#[tokio::test]
async fn unsaved_edits_are_only_dropped_when_agreed() {
    let mut ui = files().await;
    select(&mut ui, "src/two.rs").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "x").await;
    select(&mut ui, "top.md").await;
    let _ = ui.send(Message::CloseFiles).await;
    assert_eq!(dialog_title(&ui), Some("Close files"));
    assert!(ui.shows("src/two.rs"));
    chord(&mut ui, Shortcut::Escape).await;
    assert!(state(&ui).open, "cancelled");
    let _ = ui.app.close_tab(0);
    assert_eq!(dialog_title(&ui), Some("Close tab"));
    chord(&mut ui, Shortcut::Escape).await;

    // Leaving the editor asks for the shown file only.
    select(&mut ui, "src/two.rs").await;
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(dialog_title(&ui), None, "the list has the keys");
    press(&mut ui, Key::Enter).await;
    chord(&mut ui, Shortcut::Escape).await;
    assert_eq!(dialog_title(&ui), Some("Discard edits"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!viewer(&ui).editing());
    let _ = ui.send(Message::CloseFiles).await;
    assert!(!state(&ui).open);
    assert_eq!(on_disk(&ui, "src/two.rs"), "fn two() {}\n");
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
    let _ = ui.click("◆ HISTORY").await;
    std::fs::write(root.join("top.md"), "# later\n").expect("write");
    chord(&mut ui, Shortcut::Refresh).await;
    let _ = ui.click("≡ FILES").await;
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
    let _ = ui.click("[ reload ]").await;
    assert_eq!(dialog_title(&ui), Some("Discard edits"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!viewer(&ui).editing());
    assert_eq!(text(&mut ui), "outside\n");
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
    let mut line = (ui.targets().into_iter())
        .find(|t| t.label.trim() == "1")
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
    assert!(!ui.shows("≡ FILES"));
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert!(viewer(&ui).unsaved());
    assert!(ui.shows("≡ FILES"));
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
    select(&mut ui, "src/two.rs").await;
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
    let _ = ui.click("◆ HISTORY").await;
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
    // Shown already, then waiting behind another file.
    for elsewhere in [false, true] {
        if elsewhere {
            select(&mut ui, "top.md").await;
        }
        chord(&mut ui, Shortcut::FindInFiles).await;
        find_text(&mut ui, "needle()").await;
        press(&mut ui, Key::Enter).await;
        assert!(viewer(&ui).unsaved());
        let found = viewer(&ui).find_state();
        assert_eq!(found, (true, "needle()".into(), Some(2)));
    }
    typed(&mut ui, "other()").await;
    chord(&mut ui, Shortcut::Save).await;
    assert_eq!(
        on_disk(&ui, "src/deep/er/one.rs"),
        "// mine\nfn one() {\n    other();\n}\n",
        "the match was selected"
    );
}

#[tokio::test]
async fn discarding_edits_shows_what_changed_on_disk_while_they_waited() {
    let mut ui = files().await;
    select(&mut ui, "top.md").await;
    send(&mut ui, Files::Viewer(Code::StartEdit)).await;
    typed(&mut ui, "mine ").await;
    select(&mut ui, "src/two.rs").await;
    let path = ui.app.tabs[0].repo.cwd().join("top.md");
    std::fs::write(&path, "outside\n").expect("write");
    chord(&mut ui, Shortcut::Refresh).await;
    select(&mut ui, "top.md").await;
    let leave = Code::Leave(code_view::Leave::View);
    send(&mut ui, Files::Viewer(leave)).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(text(&mut ui), "outside\n");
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
    let _ = ui.click("files").await;
    let _ = ui.click("src/").await;
    assert!(ui.shows("kept.rs"));
    assert!(!ui.shows("gone.rs"));
}
