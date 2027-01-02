//! UI tests: the whole app without a window, driven by clicks and messages
//! ([`harness::Ui`]).
//!
//! The sweeps, which click every button and take minutes, are apart in
//! `ui_sweep/sweeps.rs`: `tools/sweep/run.sh` runs all of them when that
//! file or the harness changes, and none for a test added here.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use gf_test_support::TestRepo;
use iced::futures::StreamExt;
use iced_test::core::{Point, mouse};
use iced_test::runtime::{self, Action};
use iced_test::selector::Candidate;

use super::events::global_event;
use super::layout::{Divider, Resize};
use super::prompt_commands::GitInvocation;
use super::*;
use crate::features::conflict_view::Action as Typed;
use crate::nav::{Key, Nav};
use crate::repo_tab::{Parts, Touched};
use crate::widgets::file_tree;
use gf_git::Side;

mod conflict_files;
mod conflict_session;
mod gitlab_e2e;
mod harness;
mod profile;
mod sim;
mod sweeps;
mod worktree_overlap;

use harness::*;
pub(super) use harness::{Fixture, Target, Ui};

fn advance_fixture_remote(repo: &TestRepo) -> String {
    let tip = repo.git(&["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "incoming"]);
    // A push by URL leaves the configured remote-tracking ref untouched.
    repo.git(&["push", ".git/remote.git", &format!("{tip}:refs/heads/main")]);
    tip
}

#[tokio::test]
async fn a_remotes_folder_fetches_just_that_remote_and_headers_have_menus() {
    let mut tip = String::new();
    let mut ui = Ui::open_with(|repo| tip = advance_fixture_remote(repo)).await;
    ui.watch_repo();
    let tracked = |ui: &Ui| ui.fixture.repo.git(&["rev-parse", "origin/main"]);
    assert_ne!(tracked(&ui).trim(), tip.trim(), "not fetched yet");

    // REMOTES starts folded.
    let _ = ui.click("REMOTES").await;
    let _ = ui.right_click("origin/").await;
    let title = |ui: &Ui| ui.app.menu.as_ref().map(|m| m.title().to_owned());
    assert_eq!(title(&ui).as_deref(), Some("origin"));
    let fx = ui.click("fetch origin").await;
    assert!(fx.repo_changed());
    assert_eq!(tracked(&ui).trim(), tip.trim());

    // A header's menu is about its section, not the selected branch.
    let _ = ui.right_click("BRANCHES").await;
    assert_eq!(title(&ui).as_deref(), Some("BRANCHES"));
    assert!(ui.shows("new branch"));
    let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;
    let _ = ui.right_click("STASHES").await;
    assert_eq!(title(&ui).as_deref(), Some("STASHES"));
    let _ = ui.click("stash changes").await;
    assert!(ui.app.dialog.is_some(), "the stash dialog, as `+` opens");
}

#[tokio::test]
async fn sync_pull_runs_quietly_when_the_remote_can_fast_forward() {
    let mut incoming = String::new();
    let mut ui = Ui::open_with(|repo| incoming = advance_fixture_remote(repo)).await;
    assert_eq!(
        ui.app
            .active_tab()
            .and_then(|tab| tab.snapshot.as_ref())
            .expect("fixture snapshot")
            .status
            .head
            .behind,
        0,
        "the incoming commit has not been fetched",
    );
    let _ = ui.send(Message::Toolbar(toolbar::Message::Pull)).await;
    assert!(ui.app.dialog.is_none(), "{:?}", ui.app.dialog);
    assert_eq!(ui.fixture.repo.git(&["rev-parse", "HEAD"]), incoming);
}

#[tokio::test]
async fn sync_pull_asks_when_the_remote_diverged_since_fetch() {
    let mut ui = Ui::open_with(|repo| {
        advance_fixture_remote(repo);
        repo.git(&["commit", "--allow-empty", "-m", "outgoing"]);
        repo.git(&["config", "pull.rebase", "true"]);
    })
    .await;
    let before = ui.fixture.repo.git(&["rev-parse", "HEAD"]);
    let _ = ui.send(Message::Toolbar(toolbar::Message::Pull)).await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Branches have diverged")
    );
    assert_eq!(ui.fixture.repo.git(&["rev-parse", "HEAD"]), before);
}

#[tokio::test]
async fn sync_pull_offers_autostash_only_when_local_files_overlap() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["switch", "-c", "incoming"]);
        repo.write("a.txt", "remote edit\n");
        repo.git(&["commit", "-m", "incoming", "--", "a.txt"]);
        repo.git(&["push", ".git/remote.git", "incoming:main"]);
        repo.git(&["switch", "main"]);
        repo.write("a.txt", "local edit\n");
    })
    .await;
    let before = ui.fixture.repo.git(&["rev-parse", "HEAD"]);
    let _ = ui.send(Message::Toolbar(toolbar::Message::Pull)).await;
    let dialog = ui
        .app
        .dialog
        .as_ref()
        .expect("overlapping changes are reviewed");
    assert_eq!(dialog.title, "Local changes overlap the pull");
    assert_eq!(ui.fixture.repo.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(
        std::fs::read_to_string(ui.fixture.repo.path().join("a.txt")).expect("local file"),
        "local edit\n"
    );
}

#[tokio::test]
async fn sync_push_runs_quietly_for_a_fast_forward() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["commit", "--allow-empty", "-m", "outgoing"]);
    })
    .await;
    let _ = ui.send(Message::Toolbar(toolbar::Message::Push)).await;
    assert!(ui.app.dialog.is_none(), "{:?}", ui.app.dialog);
    let repo = &ui.fixture.repo;
    assert_eq!(
        repo.git(&["--git-dir=.git/remote.git", "rev-parse", "main"]),
        repo.git(&["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn history_marks_unpushed_commits_until_push() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["commit", "--allow-empty", "-m", "outgoing"]);
    })
    .await;
    let outgoing: gf_core::model::Oid = ui.fixture.repo.head().parse().expect("oid");
    let arrows: Vec<_> = ui
        .targets()
        .into_iter()
        .filter(|target| target.label == "⇡")
        .collect();
    assert_eq!(arrows.len(), 1, "only the unpublished commit is marked");

    let _ = ui.click_at(&arrows[0], mouse::Button::Left).await;
    assert_eq!(
        ui.app.active_tab().expect("tab").history.selected(),
        Some(&outgoing),
        "the row remains selectable through the marker"
    );

    let _ = ui.send(Message::Toolbar(toolbar::Message::Push)).await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(
        tab.snapshot
            .as_ref()
            .expect("snapshot")
            .unpushed_commits
            .is_empty()
    );
    assert_eq!(
        tab.history.selected(),
        Some(&outgoing),
        "push keeps selection"
    );
    assert!(
        !ui.targets().iter().any(|target| target.label == "⇡"),
        "the marker disappears after push"
    );
}

#[tokio::test]
async fn history_file_search_uses_the_head_or_selected_branch_tree() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("branch-only.txt", "branch version\n");
        repo.commit_all("branch file");
        repo.git(&["branch", "search-branch"]);
        repo.write("head-only.txt", "head version\n");
        repo.commit_all("head file");
    })
    .await;

    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::QueryChanged("head-only".into()),
        )))
        .await;
    let history = &ui.app.active_tab().expect("tab").history;
    assert_eq!(
        history.file_search_state().label_for_hit(0),
        Some("head-only.txt")
    );
    assert_eq!(history.file_search_state().label_for_hit(1), None);
    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::Dismiss,
        )))
        .await;

    let _ = ui
        .send(Message::Sidebar(crate::features::sidebar::Message::Select(
            crate::features::sidebar::Selection::Ref("refs/heads/search-branch".into()),
        )))
        .await;
    assert_eq!(
        ui.app.active_tab().expect("tab").history.revision(),
        Some("refs/heads/search-branch")
    );
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::QueryChanged("head-only".into()),
        )))
        .await;
    let history = &ui.app.active_tab().expect("tab").history;
    assert_eq!(history.file_search_state().label_for_hit(0), None);
    assert_eq!(
        history.file_search_state().status_text(),
        None,
        "an empty filtered result is ready, not a loading state"
    );
    assert_eq!(history.search_state().expect("search").selected(), None);

    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::QueryChanged("branch-only".into()),
        )))
        .await;
    assert_eq!(
        ui.app
            .active_tab()
            .expect("tab")
            .history
            .file_search_state()
            .label_for_hit(0),
        Some("branch-only.txt")
    );
    let _ = ui.send(esc()).await;
    assert!(!ui.app.active_tab().expect("tab").history.search_is_open());
    assert_eq!(
        ui.app.active_tab().expect("tab").history.revision(),
        Some("refs/heads/search-branch"),
        "esc only closes the search"
    );
}

fn esc() -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: Some(Shortcut::Escape),
        menu: None,
        nav: None,
        chord: None,
    })
}

fn enter() -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: Some(Shortcut::Enter),
        menu: None,
        nav: Some(crate::nav::Nav::plain(crate::nav::Key::Enter)),
        chord: None,
    })
}

fn search_query(query: &str) -> Message {
    Message::History(history::Message::Search(
        history::search::Message::QueryChanged(query.into()),
    ))
}

fn loaded_summaries(ui: &Ui) -> Vec<String> {
    ui.app
        .active_tab()
        .expect("tab")
        .history
        .loaded_commits()
        .expect("file history loaded")
        .iter()
        .map(|c| c.summary.clone())
        .collect()
}

fn renamed_file_repo(repo: &TestRepo) {
    repo.write("src/old.rs", "fn old() {}\n");
    repo.commit_all("add old");
    repo.git(&["mv", "src/old.rs", "src/core.rs"]);
    repo.commit_all("rename core");
    repo.write("src/core.rs", "fn core() {}\n");
    repo.write("docs/notes.md", "notes\n");
    repo.commit_all("edit core and docs");
    repo.write("tests/core.rs", "#[test] fn t() {}\n");
    repo.commit_all("tests core");
    repo.write("unrelated.txt", "x\n");
    repo.commit_all("unrelated");
}

#[tokio::test]
async fn history_file_search_opens_the_picked_files_history_and_restores_the_scope() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    let head = ui.fixture.repo.head();

    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("src/core")).await;
    let state = ui
        .app
        .active_tab()
        .expect("tab")
        .history
        .file_search_state();
    assert_eq!(state.label_for_hit(0), Some("src/core.rs"));
    let _ = ui.send(enter()).await;

    let tab = ui.app.active_tab().expect("tab");
    assert!(!tab.history.search_is_open());
    assert_eq!(
        tab.history.searched_file(),
        Some(std::path::Path::new("src/core.rs"))
    );
    let (_, start) = tab.history.file_revision.clone().expect("file history");
    assert_eq!(start.map(|o| o.to_string()), Some(head));
    assert!(ui.shows("showing: HEAD · src/core.rs"));
    assert_eq!(
        loaded_summaries(&ui),
        ["edit core and docs", "rename core", "add old"],
        "only commits that changed the file, following its rename"
    );

    // docs/notes.md sorts first in the diff; the searched file opens.
    let edit = ui
        .app
        .active_tab()
        .expect("tab")
        .history
        .loaded_commits()
        .expect("loaded")[0]
        .id
        .clone();
    let _ = ui
        .send(Message::History(history::Message::Select(edit.clone())))
        .await;
    let diff = ui
        .app
        .active_tab()
        .expect("tab")
        .diff(diff_view::Role::Commit);
    assert_eq!(diff.current_path(), Some(PathBuf::from("src/core.rs")));

    // Already open: picks the file again without reloading.
    let _ = ui
        .send(Message::CommitDiff(diff_view::Message::SelectFile(0)))
        .await;
    let _ = ui
        .send(Message::History(history::Message::Select(edit)))
        .await;
    let diff = ui
        .app
        .active_tab()
        .expect("tab")
        .diff(diff_view::Role::Commit);
    assert_eq!(diff.current_path(), Some(PathBuf::from("src/core.rs")));

    let stale = ui.app.active_tab().expect("tab").history_request;
    let label = ui
        .app
        .active_tab()
        .expect("tab")
        .history
        .revision()
        .expect("file label")
        .to_owned();
    // Esc goes back, like `×`.
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.history.revision(), None);
    assert_eq!(tab.history.searched_file(), None);
    let id = tab.repo.id();
    let _ = ui
        .send(Message::HistoryLoaded(id, stale, label, Err("late".into())))
        .await;
    assert_eq!(ui.app.active_tab().expect("tab").history.revision(), None);
    assert!(ui.shows("Find in history ⌘F"));
}

#[tokio::test]
async fn history_file_search_scrolls_the_files_list_to_the_picked_file_once() {
    let mut ui = Ui::open_with(|repo| {
        for i in 0..40 {
            repo.write(format!("dir{}/file{i:02}.txt", i % 4), "x\n");
        }
        repo.commit_all("many files");
        repo.write("dir3/file39.txt", "y\n");
        repo.commit_all("touch the last file");
    })
    .await;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("dir3/file39")).await;
    let _ = ui.send(enter()).await;
    let first = ui.app.active_tab().expect("tab").history.loaded_commits();
    assert_eq!(first.expect("loaded").len(), 2);
    let commit = first.expect("loaded")[1].id.clone();

    // Opening the older commit loads its diff: the picked file is chosen
    // and the list is scrolled to it exactly once.
    let _ = ui
        .send(Message::History(history::Message::Select(commit.clone())))
        .await;
    let diff = ui
        .app
        .active_tab()
        .expect("tab")
        .diff(diff_view::Role::Commit);
    assert_eq!(diff.current_path(), Some(PathBuf::from("dir3/file39.txt")));
    let diff = ui
        .app
        .active_tab_mut()
        .expect("tab")
        .diff_mut(diff_view::Role::Commit);
    assert!(!diff.take_reveal(), "the scroll request was consumed");

    // Already open: picking it again scrolls again, without a reload.
    let _ = ui
        .send(Message::History(history::Message::Select(commit)))
        .await;
    let diff = ui
        .app
        .active_tab_mut()
        .expect("tab")
        .diff_mut(diff_view::Role::Commit);
    assert!(!diff.take_reveal(), "nothing is left pending");
}

#[tokio::test]
async fn history_file_search_on_a_branch_keeps_its_tip_and_returns_to_it() {
    let mut ui = Ui::open_with(|repo| {
        renamed_file_repo(repo);
        repo.git(&["branch", "pinned"]);
    })
    .await;
    let branch_tip = ui.fixture.repo.head();
    let _ = ui
        .send(Message::Sidebar(crate::features::sidebar::Message::Select(
            crate::features::sidebar::Selection::Ref("refs/heads/pinned".into()),
        )))
        .await;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("src/core")).await;
    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::Activate(history::search::Row::File(0)),
        )))
        .await;
    assert!(ui.shows("showing: pinned · src/core.rs"));
    let (_, start) = ui
        .app
        .active_tab()
        .expect("tab")
        .history
        .file_revision
        .clone()
        .expect("file history");
    assert_eq!(start.map(|o| o.to_string()), Some(branch_tip));

    let _ = ui
        .send(Message::History(history::Message::RestoreFileHistory))
        .await;
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.history.revision(), Some("refs/heads/pinned"));
    assert!(
        tab.history.loaded_commits().is_some(),
        "branch history reloaded"
    );
}

#[tokio::test]
async fn history_file_search_dismiss_and_stale_rows_do_not_open_a_file() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("zzz-no-such-file")).await;
    assert!(ui.shows("No matching files"));
    assert!(ui.shows("No matching commits on all branches"));
    let _ = ui.send(enter()).await;
    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::Activate(history::search::Row::File(0)),
        )))
        .await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.history.search_is_open());
    assert_eq!(tab.history.revision(), None);
    let _ = ui.send(esc()).await;
    assert!(!ui.app.active_tab().expect("tab").history.search_is_open());
    assert_eq!(ui.app.active_tab().expect("tab").history.revision(), None);
}

fn command_f() -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: Some(Shortcut::FindInFile),
        menu: None,
        nav: None,
        chord: None,
    })
}

#[tokio::test]
async fn command_f_opens_the_history_find_from_anywhere_in_the_main_window() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    assert!(ui.shows("Find in history ⌘F"));

    // From the working tree: History comes to the front, hidden or not.
    ui.app.state.layout.show_history = false;
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    let _ = ui.send(command_f()).await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.history.search_is_open());
    assert_eq!(tab.code_view, diff_view::Role::Commit);
    assert!(ui.app.state.layout.show_history);

    // Already open: ⌘F keeps what was typed.
    let _ = ui.send(search_query("src/core")).await;
    let _ = ui.send(command_f()).await;
    let history = &ui.app.active_tab().expect("tab").history;
    assert!(history.search_is_open());
    assert_eq!(
        history.file_search_state().label_for_hit(0),
        Some("src/core.rs")
    );

    // Esc closes it, ⌘F opens it again.
    let _ = ui.send(esc()).await;
    assert!(!ui.app.active_tab().expect("tab").history.search_is_open());
    let _ = ui.send(command_f()).await;
    assert!(ui.app.active_tab().expect("tab").history.search_is_open());
}

#[tokio::test]
async fn command_f_in_a_file_history_explains_how_to_search_again() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    let _ = ui.send(command_f()).await;
    let _ = ui.send(search_query("src/core")).await;
    let _ = ui.send(enter()).await;
    assert!(ui.shows("showing: HEAD · src/core.rs"));

    let _ = ui.send(command_f()).await;
    assert!(!ui.app.active_tab().expect("tab").history.search_is_open());
    assert!(ui.flash().contains("close this file history"));
}

fn nav_key(key: crate::nav::Key) -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: None,
        menu: None,
        nav: Some(crate::nav::Nav::plain(key)),
        chord: None,
    })
}

#[tokio::test]
async fn history_search_finds_commits_and_files_with_one_query() {
    use crate::nav::Key;
    use history::search::Row;

    let mut ui = Ui::open_with(renamed_file_repo).await;
    let _ = ui.click("Find in history ⌘F").await;
    let selected = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        history.search_state().expect("search is open").selected()
    };
    assert!(!ui.shows("unrelated.txt"), "the tree is not listed");

    // `core` is in three messages and two paths: the commits come first.
    let _ = ui.send(search_query("core")).await;
    assert!(ui.shows("on all branches"));
    assert!(ui.shows("files at HEAD"));
    assert_eq!(selected(&ui), Some(Row::Commit(0)));
    assert!(ui.shows(
        "3 commits · 2 file histories · ⇥ next section · ↑↓ move · ⏎ show commit · esc close"
    ));
    let _ = ui.send(nav_key(Key::Tab)).await;
    assert_eq!(selected(&ui), Some(Row::File(0)));
    assert!(ui.shows(
        "3 commits · 2 file histories · ⇥ next section · ↑↓ move · ⏎ show file history · esc close"
    ));
    let _ = ui.send(nav_key(Key::Tab)).await;
    assert_eq!(selected(&ui), Some(Row::Commit(0)));

    // Another range searches both again and keeps the query.
    let _ = ui
        .send(Message::History(history::Message::ToggleAllBranches))
        .await;
    assert!(ui.shows("on HEAD"));
    assert_eq!(selected(&ui), Some(Row::Commit(0)));

    let _ = ui.send(enter()).await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(!tab.history.search_is_open());
    assert!(tab.history.searched_file().is_none());
    assert!(tab.history.selected().is_some());
}

#[tokio::test]
async fn find_in_files_opens_over_the_history_search_and_esc_returns_to_it() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("core")).await;
    let key = |shortcut| {
        Message::KeyInput(focus::KeyInput {
            shortcut: Some(shortcut),
            menu: None,
            nav: None,
            chord: None,
        })
    };
    let _ = ui.send(key(Shortcut::FindInFiles)).await;
    assert_eq!(modal(&ui.app), Some("find in files"));

    // Refs that change behind the window search again, without a focus task
    // on top. (The first restart takes the one filter job there is.)
    let _ = ui.app.restart_history_search();
    let search_only = ui.app.restart_history_search().units();
    let history = &mut ui.app.active_tab_mut().expect("tab").history;
    history.search_scope = None;
    assert_eq!(
        ui.app.sync_history_search().units(),
        search_only,
        "the window keeps the keyboard"
    );

    let _ = ui.send(esc()).await;
    assert_eq!(modal(&ui.app), None);
    let search = ui.app.active_tab().expect("tab").history.search_state();
    assert_eq!(search.expect("still open").query(), "core");
}

async fn command(ui: &mut Ui, shortcut: Shortcut) {
    let _ = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(shortcut),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
}

#[tokio::test]
async fn gf_shortcuts_work_while_the_history_search_is_open() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    ui.moves_focus = true;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("core")).await;
    let query = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        history.search_state().map(|s| s.query().to_owned())
    };

    let refs = ui.app.state.layout.show_refs;
    command(&mut ui, Shortcut::ToggleRefs).await;
    assert_ne!(ui.app.state.layout.show_refs, refs);
    ui.type_in("x").await;
    assert_eq!(
        query(&ui).as_deref(),
        Some("corex"),
        "the field keeps the keyboard when a panel beside it goes"
    );

    command(&mut ui, Shortcut::New).await;
    assert_eq!(modal(&ui.app), Some("menu"));
    let _ = ui.send(esc()).await;
    assert_eq!(modal(&ui.app), None);

    command(&mut ui, Shortcut::Settings).await;
    assert_eq!(modal(&ui.app), Some("settings"));
    let _ = ui.send(esc()).await;

    command(&mut ui, Shortcut::Open).await;
    assert_eq!(modal(&ui.app), Some("picker"));
    let _ = ui.send(esc()).await;
    assert_eq!(modal(&ui.app), None);

    command(&mut ui, Shortcut::FocusPrompt).await;
    assert!(ui.app.typing);
    assert!(!ui.app.history_search_can_type(), "the prompt has the keys");
    assert_eq!(query(&ui).as_deref(), Some("corex"), "still there");
}

#[tokio::test]
async fn undo_in_the_history_search_is_about_its_text() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    ui.moves_focus = true;
    let _ = ui.click("Find in history ⌘F").await;
    let fx = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Undo),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    assert!(ui.app.dialog.is_none());
    assert!(ui.app.flash.is_none(), "gf's own undo did not run: {fx:?}");
}

#[tokio::test]
async fn the_history_search_takes_no_keys_while_another_view_is_shown() {
    let mut ui = Ui::open_with(|repo| {
        renamed_file_repo(repo);
        repo.write("a-new.txt", "x\n");
        repo.write("b-new.txt", "x\n");
    })
    .await;
    ui.moves_focus = true;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("core")).await;
    let selected = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        history.search_state().expect("still open").selected()
    };
    let before = selected(&ui);

    command(&mut ui, Shortcut::CodeView(diff_view::Role::Local)).await;
    assert_eq!(
        ui.app.active_tab().expect("tab").code_view,
        diff_view::Role::Local
    );
    let _ = ui.send(nav_key(crate::nav::Key::Down)).await;
    assert_eq!(selected(&ui), before, "the arrows went to the files");
    let _ = ui.send(esc()).await;
    assert_eq!(selected(&ui), before, "Esc did not close what is behind");

    // Back in History it has the keyboard again, as it was.
    command(&mut ui, Shortcut::CodeView(diff_view::Role::Commit)).await;
    ui.type_in("x").await;
    let query = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        history.search_state().expect("open").query().to_owned()
    };
    assert_eq!(query(&ui), "corex");

    // ⌘F from another view brings it to the front too.
    command(&mut ui, Shortcut::ToggleLocal).await;
    command(&mut ui, Shortcut::FindInFile).await;
    assert!(ui.app.history_search_can_type());
    assert_eq!(query(&ui), "corex");
}

#[tokio::test]
async fn a_narrower_history_search_is_drawn_after_the_long_list_was_scrolled() {
    use crate::widgets::virtual_list::ScrollPos;

    let mut ui = Ui::open_with(|repo| {
        for i in 0..60 {
            repo.git(&["commit", "--allow-empty", "-m", &format!("Fix thing {i}")]);
        }
    })
    .await;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("fix thing")).await;
    let height = history::search::row_height(&ui.app.tokens);
    let scrolled = ScrollPos {
        offset: height * 40.0,
        height: height * 10.0,
        content: height * 64.0,
        ..ScrollPos::default()
    };
    let _ = ui
        .send(Message::History(history::Message::Search(
            history::search::Message::Scrolled(scrolled),
        )))
        .await;
    // Few enough rows that the list does not scroll, so it reports nothing.
    let _ = ui.send(search_query("fix thing 42")).await;
    assert!(ui.shows("No matching files"), "the rows are drawn");
}

#[tokio::test]
async fn the_history_search_leaves_the_refs_panel_its_keys() {
    use crate::features::sidebar;
    use crate::nav::Key;

    let mut ui = Ui::open_with(|repo| {
        renamed_file_repo(repo);
        for name in ["one", "three", "two"] {
            repo.git(&["branch", name]);
        }
    })
    .await;
    ui.moves_focus = true;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("core")).await;
    // Pressed in the window the keys go to: a click takes the focus.
    let shown = |ui: &mut Ui, label: &str| {
        ui.settle();
        let found = ui.targets().into_iter().find(|t| t.label.contains(label));
        found.expect("on screen")
    };
    let revision = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        assert!(history.search_is_open());
        history.revision().map(str::to_owned)
    };

    // Each step searches another range; the arrows stay with the branches.
    let target = shown(&mut ui, "one");
    ui.click_into(&target).await;
    assert_eq!(revision(&ui).as_deref(), Some("refs/heads/one"));
    ui.type_in("x").await;
    let query = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        history.search_state().expect("open").query().to_owned()
    };
    assert_eq!(query(&ui), "core", "the search did not take the keyboard");
    let _ = ui.send(nav_key(Key::Down)).await;
    assert_eq!(revision(&ui).as_deref(), Some("refs/heads/three"));

    // From the search straight into the filter, and typing there while refs
    // change in the background.
    let task = ui.app.focus_shown_history_search();
    let _ = ui.finish(task).await;
    let id = iced::widget::Id::new(sidebar::REFS_FILTER_ID);
    let filter = ui.simulator().find(iced_test::selector::id(id));
    let target = Target {
        at: filter.expect("on screen").bounds().center(),
        label: String::new(),
    };
    ui.click_into(&target).await;
    ui.app
        .active_tab_mut()
        .expect("tab")
        .history
        .search_scope
        .take();
    let task = ui.app.sync_history_search();
    let _ = ui.finish(task).await;
    ui.type_in("tw").await;
    assert_eq!(query(&ui), "core", "the letters went to the filter");
    assert!(ui.app.pointer.field_at_key().is(sidebar::REFS_FILTER_ID));

    // The search takes the keyboard back when it is used.
    let target = shown(&mut ui, "back to all");
    ui.click_into(&target).await;
    ui.type_in("x").await;
    assert_eq!(query(&ui), "corex");
}

#[tokio::test]
async fn enter_waits_for_the_commits_and_a_failure_leaves_the_files() {
    use crate::nav::Key;
    use history::search::Row;

    let mut ui = Ui::open_with(renamed_file_repo).await;
    let _ = ui.click("Find in history ⌘F").await;
    let _ = ui.send(search_query("core")).await;
    let selected = |ui: &Ui| {
        let history = &ui.app.active_tab().expect("tab").history;
        history.search_state().expect("search is open").selected()
    };
    // The moment the files are in and the commits are not.
    let history = &mut ui.app.active_tab_mut().expect("tab").history;
    history
        .search_state_mut()
        .expect("search")
        .pending(history::search::Section::Commits);
    let _ = ui.send(enter()).await;
    assert!(
        ui.app.active_tab().expect("tab").history.search_is_open(),
        "⏎ did not open the file that was there first"
    );

    let tab = ui.app.active_tab().expect("tab");
    let (id, generation) = (tab.repo.id(), tab.history.commit_search.generation);
    let _ = ui
        .send(Message::CommitSearchFinished(
            id,
            generation,
            Err("fatal: bad object".into()),
        ))
        .await;
    assert!(ui.shows("fatal: bad object"));
    assert_eq!(selected(&ui), Some(Row::File(0)));

    let _ = ui.send(nav_key(Key::Up)).await;
    let _ = ui.send(enter()).await;
    assert!(!ui.shows("fatal: bad object"), "⏎ on the failure retries");
    assert_eq!(selected(&ui), Some(Row::Commit(0)));
}

#[tokio::test]
async fn history_file_search_closes_when_switching_tabs() {
    let mut ui = Ui::open().await;
    let _ = ui.click("Find in history ⌘F").await;
    assert!(
        ui.app
            .active_tab()
            .expect("first tab")
            .history
            .search_is_open()
    );

    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert_eq!(ui.app.active, 1);
    assert!(!ui.app.tabs[0].history.search_is_open());

    let _ = ui.click("Find in history ⌘F").await;
    assert!(ui.app.tabs[1].history.search_is_open());
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert_eq!(ui.app.active, 0);
    assert!(!ui.app.tabs[1].history.search_is_open());
}

#[tokio::test]
async fn sync_push_confirms_a_force_rule_before_contacting_the_remote() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["commit", "--allow-empty", "-m", "outgoing"]);
        repo.git(&[
            "config",
            "remote.origin.push",
            "+refs/heads/main:refs/heads/main",
        ]);
    })
    .await;
    let before = ui
        .fixture
        .repo
        .git(&["--git-dir=.git/remote.git", "rev-parse", "main"]);
    let _ = ui.send(Message::Toolbar(toolbar::Message::Push)).await;
    let dialog = ui
        .app
        .dialog
        .as_ref()
        .expect("configured force push is reviewed");
    assert_eq!(dialog.title, "Push may overwrite remote refs");
    assert_eq!(dialog.severity, crate::features::dialog::Severity::Delete);
    assert_eq!(
        ui.fixture
            .repo
            .git(&["--git-dir=.git/remote.git", "rev-parse", "main"]),
        before
    );
}

#[tokio::test]
async fn sync_toolbar_disables_pull_and_push_when_up_to_date() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["push", "origin", "--tags"]);
        repo.git(&["fetch", "origin"]);
    })
    .await;
    let effects = ui.click("[ ⇣ pull ]").await;
    assert!(effects.messages.is_empty(), "{:?}", effects.messages);
    let effects = ui.click("[ ⇡ push ]").await;
    assert!(effects.messages.is_empty(), "{:?}", effects.messages);
}

#[tokio::test]
async fn squash_into_previous_explains_why_the_root_commit_cannot_be_used() {
    let mut ui = Ui::open().await;
    ui.watch_repo();
    let _ = ui.right_click("first").await;
    let fx = ui.click("squash into previous").await;
    assert!(!fx.repo_changed());
    assert!(ui.shows("Cannot squash"));
    assert!(ui.shows("first commit has no previous commit"));
    assert!(ui.shows("select it together with the commits after it"));
}

#[tokio::test]
async fn right_clicking_another_row_while_a_menu_is_open_opens_its_menu() {
    let mut ui = Ui::open().await;
    ui.watch_repo();
    let title = |ui: &Ui| ui.app.menu.as_ref().map(|m| m.title().to_owned());
    let _ = ui.right_click("first").await;
    assert!(title(&ui).is_some_and(|t| t.ends_with("first")));
    // At once, without a click to close the first menu.
    let _ = ui.right_click("second").await;
    assert!(title(&ui).is_some_and(|t| t.ends_with("second")));
    // A right-click on the menu itself keeps it.
    let _ = ui.right_click("revert").await;
    assert!(title(&ui).is_some_and(|t| t.ends_with("second")));
    // A left click outside only closes it: "third" is not selected.
    let second = ui.fixture.repo.git(&["rev-parse", "HEAD~1"]);
    let fx = ui.click("third").await;
    assert!(ui.app.menu.is_none());
    assert!(!fx.repo_changed());
    let selected = ui
        .app
        .active_tab()
        .and_then(|tab| tab.history.selected())
        .map(ToString::to_string);
    assert_eq!(selected.as_deref(), Some(second.trim()));
}

#[tokio::test]
async fn squash_on_another_branch_explains_which_branch_to_use() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
        repo.git(&["switch", "feature"]);
        repo.write("feature-only.txt", "branch-only content");
        repo.commit_all("feature only commit");
        repo.git(&["switch", "main"]);
    })
    .await;
    ui.watch_repo();
    let _ = ui.right_click("feature only commit").await;
    let fx = ui.click("squash into previous").await;
    assert!(!fx.repo_changed());
    assert!(ui.shows("Cannot squash"));
    assert!(ui.shows("not on the current branch"));
    assert!(ui.shows("check out the branch"));
}

#[tokio::test]
async fn squash_in_editor_explains_how_to_include_the_root_commit() {
    let mut ui = Ui::open().await;
    ui.watch_repo();
    let root = ui
        .fixture
        .repo
        .git(&["rev-parse", "HEAD~2"])
        .trim()
        .parse()
        .expect("root id");
    let _ = ui.click("second").await;
    let _ = ui
        .send(Message::History(history::Message::SelectRange(root)))
        .await;
    let _ = ui.right_click("second").await;
    let fx = ui.click("squash in rebase editor").await;
    assert!(!fx.repo_changed());
    assert!(ui.shows("Cannot squash"));
    assert!(ui.shows("needs a commit before the selected range"));
    assert!(ui.shows("use “squash into one” in the selection menu"));
}

fn file_status_x(ui: &Ui, filename: &str, code: &str) -> f32 {
    let targets = ui.targets();
    let file = targets
        .iter()
        .find(|t| t.label == filename)
        .expect("file row");
    let status = targets
        .iter()
        .find(|t| t.label == code && (t.at.y - file.at.y).abs() < 2.0)
        .expect("status column");
    assert!(status.at.x < file.at.x);
    status.at.x
}

#[tokio::test]
async fn working_tree_defaults_to_list_and_tree_folds_all_files_in_a_folder() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            r.write("src/staged/deep/staged.txt", "staged\n");
            r.git(&["add", "src/staged/deep/staged.txt"]);
            r.write("src/lib.rs", "unstaged\n");
        })
        .await,
    )
    .await;
    assert!(!ui.app.state.layout.working_tree_dirs);
    assert!(!ui.shows("STAGED ("));
    let _ = ui.click(file_tree::MODE_GLYPH).await;
    assert!(ui.shows("staged.txt"));
    assert!(ui.shows("lib.rs"));
    assert!((file_status_x(&ui, "b.txt", "A") - file_status_x(&ui, "staged.txt", "A")).abs() < 1.0);
    let _ = ui.click("src").await;
    assert!(!ui.shows("staged.txt"));
    assert!(!ui.shows("lib.rs"));
    assert!(ui.shows("b.txt"));
    let moved = ui
        .app
        .active_tab()
        .expect("repository")
        .changes
        .nav(
            crate::nav::Nav::plain(crate::nav::Key::Enter),
            ui.app
                .active_tab()
                .expect("repository")
                .snapshot
                .as_deref()
                .expect("status"),
            &ui.app.tokens,
            true,
        )
        .and_then(|m| m.message)
        .expect("Enter expands the focused folder");
    let _ = ui.send(Message::Changes(moved)).await;
    assert!(ui.shows("staged.txt"));
    let _ = ui.click(file_tree::MODE_GLYPH).await;
    let saved = remembered(&ui);
    assert!(!saved.layout.working_tree_dirs);
    assert!(saved.layout.history_file_dirs);
}

/// One working tree key press in tree mode, applied to the app.
async fn tree_key(ui: &mut Ui, key: crate::nav::Key) -> Option<changes::Message> {
    let tab = ui.app.active_tab().expect("repository");
    let snap = tab.snapshot.as_deref().expect("status");
    let message = tab
        .changes
        .nav(crate::nav::Nav::plain(key), snap, &ui.app.tokens, true)
        .and_then(|m| m.message);
    if let Some(message) = message.clone() {
        let _ = ui.send(Message::Changes(message)).await;
    }
    message
}

#[tokio::test]
async fn working_tree_arrows_skip_open_folders_and_minus_folds_the_current_one() {
    use crate::nav::Key;
    use changes::Message as M;
    let mut ui = working_tree(
        Ui::open_with(|r| {
            r.write("src/staged/deep/staged.txt", "staged\n");
            r.write("src/lib.rs", "unstaged\n");
        })
        .await,
    )
    .await;
    let _ = ui.click(file_tree::MODE_GLYPH).await;
    let selected =
        |m: &Option<M>, name: &str| matches!(m, Some(M::Select(path, _)) if path.ends_with(name));
    // Rows: src/ · staged/deep/ · staged.txt · lib.rs · then the root files.
    let m = tree_key(&mut ui, Key::Home).await;
    assert!(selected(&m, "staged.txt"), "Home skips open folders: {m:?}");
    let m = tree_key(&mut ui, Key::Down).await;
    assert!(selected(&m, "lib.rs"), "{m:?}");
    let m = tree_key(&mut ui, Key::Up).await;
    assert!(selected(&m, "staged.txt"), "{m:?}");
    assert!(
        tree_key(&mut ui, Key::Up).await.is_none(),
        "nothing above but folders"
    );

    let m = tree_key(&mut ui, Key::Char('-')).await;
    assert!(
        matches!(&m, Some(M::ToggleFolder(p)) if p == std::path::Path::new("src/staged")),
        "{m:?}"
    );
    // The selected file's name stays in the diff title, so check the rows by moving.
    let m = tree_key(&mut ui, Key::Down).await;
    assert!(selected(&m, "lib.rs"), "staged.txt is folded away: {m:?}");
    let m = tree_key(&mut ui, Key::Up).await;
    assert!(
        matches!(&m, Some(M::FocusFolder(p)) if p == std::path::Path::new("src/staged")),
        "a folded folder is a stop: {m:?}"
    );
    let _ = tree_key(&mut ui, Key::Enter).await;
    let m = tree_key(&mut ui, Key::Down).await;
    assert!(selected(&m, "staged.txt"), "Enter unfolded it: {m:?}");

    let _ = tree_key(&mut ui, Key::Down).await;
    let m = tree_key(&mut ui, Key::Char('-')).await;
    assert!(
        matches!(&m, Some(M::ToggleFolder(p)) if p == std::path::Path::new("src")),
        "lib.rs folds src: {m:?}"
    );
    assert!(
        tree_key(&mut ui, Key::Home).await.is_none(),
        "already on src/"
    );
    let m = tree_key(&mut ui, Key::Down).await;
    assert!(
        matches!(&m, Some(M::Select(p, _)) if !p.starts_with("src")),
        "src/ is folded: {m:?}"
    );
}

#[tokio::test]
async fn working_tree_shift_click_marks_files_for_one_menu_and_esc_clears_them() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            for name in ["x1.txt", "x2.txt", "x3.txt"] {
                r.write(name, "new\n");
            }
        })
        .await,
    )
    .await;
    let _ = ui.click("x1.txt").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::SHIFT))
        .await;
    let _ = ui.click("x3.txt").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    let _ = ui.right_click("x2.txt").await;
    assert!(ui.shows("3 files selected"));
    assert!(ui.shows("discard changes… (3)"));
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.shows("3 files selected"), "Esc closes the menu first");

    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    let _ = ui.right_click("x2.txt").await;
    assert!(!ui.shows("files selected"), "Esc cleared the marks");
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;

    // ⌘-click adds to the current file.
    let _ = ui.click("x1.txt").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::COMMAND))
        .await;
    let _ = ui.click("x3.txt").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    let _ = ui.right_click("x1.txt").await;
    assert!(ui.shows("2 files selected"));
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;

    // ⌘A in the file list marks every changed file.
    let _ = ui.send(Message::Key(Shortcut::SelectAll)).await;
    let snap = ui
        .app
        .active_tab()
        .and_then(|tab| tab.snapshot.clone())
        .expect("status");
    let all = snap.change_files.paths(&snap.status.entries).len();
    assert!(all > 3, "the fixture's own changes too");
    let _ = ui.right_click("x2.txt").await;
    assert!(ui.shows(&format!("{all} files selected")));
}

#[tokio::test]
async fn history_tree_places_renames_under_the_destination_and_opens_the_diff() {
    let mut ui = Ui::open_with(|r| {
        r.write("moved/deep/target/keep.txt", "directory\n");
        r.git(&["mv", "src/lib.rs", "moved/deep/target/lib_new.rs"]);
        r.git(&["add", "moved/deep/target/keep.txt"]);
        r.git(&["commit", "-qm", "move source file"]);
    })
    .await;
    let _ = ui.click("move source file").await;
    assert!(ui.app.state.layout.history_file_dirs);
    let labels: Vec<_> = ui
        .targets()
        .into_iter()
        .map(|target| target.label)
        .collect();
    assert!(labels.iter().any(|label| label == "moved/deep/target/"));
    assert!(
        !labels
            .iter()
            .any(|label| label == "moved/" || label == "src/")
    );
    assert!(ui.shows("lib.rs → lib_new.rs"));
    assert!(
        (file_status_x(&ui, "b.txt", "A") - file_status_x(&ui, "lib.rs → lib_new.rs", "R")).abs()
            < 1.0
    );
    let _ = ui.click("lib.rs → lib_new.rs").await;
    assert_eq!(
        ui.app
            .active_tab()
            .expect("repository")
            .commit_diff
            .current_path()
            .as_deref(),
        Some(std::path::Path::new("moved/deep/target/lib_new.rs"))
    );
    let _ = ui.click("moved/deep/target/").await;
    assert!(!ui.shows("lib.rs → lib_new.rs"));
    let _ = ui.click(file_tree::MODE_GLYPH).await;
    assert!(ui.shows("lib_new.rs"));
}

fn stage_checkbox(ui: &Ui, name: &str, checked: bool) -> Target {
    let file = ui
        .targets()
        .into_iter()
        .find(|target| target.label == name)
        .expect("file row");
    let target = (0..140_u16).step_by(3).find_map(|x| {
        let at = Point::new(file.at.x - f32::from(x), file.at.y);
        match ui.press(at, mouse::Button::Left).as_slice() {
            [Message::Changes(changes::Message::Stage(path))]
                if !checked && path.ends_with(name) =>
            {
                Some(Target {
                    label: name.into(),
                    at,
                })
            }
            [Message::Changes(changes::Message::Unstage(path))]
                if checked && path.ends_with(name) =>
            {
                Some(Target {
                    label: name.into(),
                    at,
                })
            }
            _ => None,
        }
    });
    target.expect("staging checkbox")
}

#[tokio::test]
async fn working_tree_leaves_space_between_a_file_status_and_its_checkbox() {
    let mut ui = working_tree(Ui::open().await).await;
    for theme in ["dark", "modern-dark"] {
        ui.app.set_theme(theme);
        for tree in [false, true] {
            let _ = ui
                .send(Message::Changes(changes::Message::SetTree(tree)))
                .await;
            let file = ui
                .targets()
                .into_iter()
                .find(|t| t.label == "a.txt")
                .expect("file row");
            let status = ui
                .simulator()
                .find(|candidate: Candidate<'_>| match candidate {
                    Candidate::Text {
                        visible_bounds: Some(bounds),
                        content: "M",
                        ..
                    } if (bounds.center().y - file.at.y).abs() < 2.0 => Some(bounds),
                    _ => None,
                })
                .expect("modified status");
            let checkbox = stage_checkbox(&ui, "a.txt", false);
            let gap_probe = if tree {
                let x = status.x + status.width + 5.0;
                assert!(x < checkbox.at.x);
                x
            } else {
                let x = status.x - 5.0;
                assert!(x > checkbox.at.x);
                x
            };
            let messages = ui.press(Point::new(gap_probe, file.at.y), mouse::Button::Left);
            assert!(
                !messages
                    .iter()
                    .any(|m| matches!(m, Message::Changes(changes::Message::Stage(_)))),
                "{theme}, tree={tree}: the gap is inside the checkbox: {messages:?}",
            );
            if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir).expect("shot dir");
                let view = if tree { "tree" } else { "list" };
                ui.shoot(&dir, &format!("{theme}-working-{view}-spacing"));
            }
        }
    }
}

#[tokio::test]
async fn staging_checkboxes_commit_only_the_checked_changes() {
    let mut ui = working_tree(Ui::open().await).await;
    ui.watch_repo();
    for (name, checked) in [("b.txt", true), ("a.txt", false)] {
        ui.settle();
        let effects = ui
            .click_at(&stage_checkbox(&ui, name, checked), mouse::Button::Left)
            .await;
        assert!(effects.repo_changed(), "{name}");
    }
    let staged = ui.fixture.repo.git(&["show", ":a.txt"]);
    ui.fixture.repo.write("a.txt", "a new unstaged edit\n");
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    assert_eq!(
        ui.targets().iter().filter(|t| t.label == "a.txt").count(),
        2,
        "one row, and the title of its diff"
    );
    let _ = stage_checkbox(&ui, "a.txt", false);
    let _ = ui.right_click("a.txt").await;
    assert!(ui.shows("staged diff"));
    let _ = ui.click("staged diff").await;
    assert_eq!(
        ui.app.active_tab().expect("tab").local_diff.source(),
        Some(&diff_view::DiffSource::Staged("a.txt".into()))
    );
    let _ = ui
        .send(Message::Commit(commit_box::Message::Summary(
            "commit the checked file".into(),
        )))
        .await;
    let _ = ui.click("[ Commit 1 file ]").await;
    assert_eq!(
        ui.fixture
            .repo
            .git(&["show", "--format=", "--name-only", "HEAD"])
            .trim(),
        "a.txt"
    );
    assert!(
        ui.fixture
            .repo
            .git(&["status", "--short"])
            .contains("?? b.txt")
    );
    assert_eq!(ui.fixture.repo.git(&["show", "HEAD:a.txt"]), staged);
    assert!(
        ui.fixture
            .repo
            .git(&["diff", "--", "a.txt"])
            .contains("a new unstaged edit")
    );
}

#[tokio::test]
async fn staging_checkboxes_update_immediately_and_serialize_rapid_clicks() {
    let mut ui = working_tree(Ui::open().await).await;
    let a = stage_checkbox(&ui, "a.txt", false);
    let first = ui.app.update(ui.press(a.at, mouse::Button::Left).remove(0));
    // Neither the Git task nor a status refresh has run yet.
    assert_eq!(
        ui.fixture
            .repo
            .git(&["diff", "--cached", "--name-only"])
            .trim(),
        "b.txt"
    );
    let a = stage_checkbox(&ui, "a.txt", true);
    let b = stage_checkbox(&ui, "b.txt", true);
    let c = stage_checkbox(&ui, "c.txt", false);
    let mut tasks = VecDeque::from([first]);
    for target in [b, c, a] {
        tasks.push_back(
            ui.app
                .update(ui.press(target.at, mouse::Button::Left).remove(0)),
        );
    }
    let _ = stage_checkbox(&ui, "a.txt", false);
    let _ = stage_checkbox(&ui, "c.txt", true);
    ui.run_tasks(tasks, &mut Effects::default()).await;
    assert_eq!(
        ui.fixture
            .repo
            .git(&["diff", "--cached", "--name-only"])
            .trim(),
        "c.txt"
    );
    assert!(ui.app.stage_files.is_empty());
    assert!(ui.app.active_tab().expect("tab").stage_update.is_none());
}

#[tokio::test]
async fn commit_shortcut_waits_until_staging_finishes() {
    let mut ui = working_tree(Ui::open().await).await;
    let before = ui.fixture.repo.git(&["rev-parse", "HEAD"]);
    let _ = ui
        .send(Message::Commit(commit_box::Message::Summary(
            "commit after unstaging".into(),
        )))
        .await;
    let _pending = ui
        .app
        .update(Message::Changes(changes::Message::Unstage("b.txt".into())));
    let _ = ui
        .send(Message::Commit(commit_box::Message::Submit {
            amend: false,
        }))
        .await;
    assert!(ui.flash().contains("wait for staged changes"));
    assert_eq!(ui.fixture.repo.git(&["rev-parse", "HEAD"]), before);
}

#[tokio::test]
async fn sweep_recognizes_reselecting_a_file_after_copying_its_path() {
    let mut ui = working_tree(Ui::open().await).await;
    let _ = ui.right_click("b.txt").await;
    assert_eq!(ui.click("copy path").await.clipboard, 1);

    let selected = ui.click("b.txt").await;
    assert!(selected.change_reselected);
    assert!(
        selected
            .messages
            .iter()
            .any(|m| m.starts_with("DiffFinished("))
    );

    let other = ui.click("a.txt").await;
    assert!(!other.change_reselected);
    assert!(other.screen_changed);
}

#[tokio::test]
async fn reselecting_an_open_conflict_keeps_its_choices() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            diverged(r);
            let _ = r.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let _ = ui.right_click("a.txt").await;
    let opened = ui.click("open resolver").await;
    assert!(!opened.change_reselected);
    assert!(ui.shows("files · 0 of"));

    let _ = ui
        .send(Message::Conflict(
            crate::features::conflict_view::Message::AcceptOnly(0, gf_git::Side::Ours),
        ))
        .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "a.txt".into(),
            changes::Group::Conflicts,
        )))
        .await;
    assert!(ui.shows("all conflicts resolved"));
    let _ = ui.send(command_f()).await;
    assert_eq!(modal(&ui.app), Some("conflict resolver"));
    assert!(!ui.app.active_tab().expect("tab").history.search_is_open());
    assert!(resolver(&ui).find_is_open(), "in the result instead");
    let _ = ui.send(esc()).await;
    assert_eq!(modal(&ui.app), Some("conflict resolver"));
    let _ = ui.send(esc()).await;
    assert_eq!(modal(&ui.app), None);
    let _ = ui.click("a.txt").await;
    assert!(ui.shows("all conflicts resolved"));
}

#[tokio::test]
async fn a_horizontal_wheel_scrolls_only_the_pointed_conflict_pane() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            diverged(r);
            r.write("a.txt", &"main version ".repeat(80));
            r.commit_all("long main line");
            r.git(&["switch", "-q", "feature"]);
            r.write("a.txt", &"feature version ".repeat(80));
            r.commit_all("long feature line");
            r.git(&["switch", "-q", "main"]);
            let _ = r.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let _ = ui.click("a.txt").await;
    // On the code, left of the middle of each side.
    let accept = ["»", "«"].map(|glyph| icons(&ui, glyph)[0].at);
    let points = [
        Point::new(accept[0].x - 200.0, accept[0].y),
        Point::new(accept[1].x + 200.0, accept[1].y),
    ];
    let can_choose = |ui: &Ui, point| {
        let mut sim = ui.simulator();
        sim.point_at(point);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        sim.into_messages().any(|m| {
            matches!(
                m,
                Message::Conflict(crate::features::conflict_view::Message::Accept(..))
            )
        })
    };
    let pan = |ui: &Ui| {
        ui.app
            .active_tab()
            .and_then(|tab| tab.conflict.as_ref())
            .expect("resolver")
            .pan()
    };
    for (side, point) in points.into_iter().enumerate() {
        let messages = {
            let mut sim = ui.simulator();
            sim.point_at(point);
            sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: -320.0, y: 0.0 },
            })]);
            sim.into_messages().collect()
        };
        let _ = ui.run(messages, true).await;
        let moved = pan(&ui);
        assert!(moved[side * 2] > 0.0, "side {side} did not pan: {moved:?}");
        assert_eq!(moved[1], 0.0, "the result stayed in place");
        if side == 0 {
            assert_eq!(moved[2], 0.0, "the right pane stayed in place");
        }
        // The buttons stay put while the code pans.
        assert!(can_choose(&ui, accept[side]), "side {side} lost its button");
    }
}

#[tokio::test]
async fn choosing_different_sides_in_one_file_preserves_the_context_when_staged() {
    let common = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            repo.git(&["reset", "-q", "--hard"]);
            repo.write("retry.txt", &format!("start\n{common}end\n"));
            repo.commit_all("shared context");
            repo.git(&["switch", "-qc", "retry"]);
            repo.write("retry.txt", &format!("retry start\n{common}retry end\n"));
            repo.commit_all("retry policy");
            repo.git(&["switch", "-q", "main"]);
            repo.write("retry.txt", &format!("main start\n{common}main end\n"));
            repo.commit_all("main policy");
            let _ = repo.git_output(&["merge", "retry"]);
        })
        .await,
    )
    .await;
    let _ = ui.click("retry.txt").await;
    assert!(ui.shows("Result"));
    assert_eq!(icons(&ui, "[ use whole file ]").len(), 2, "one per side");
    assert_eq!(icons(&ui, "«").len(), 2, "one per conflict");
    // Take the right side and leave out the left one, then the reverse.
    click_icon(&mut ui, "«", 1).await;
    let _ = ui.send(resolver_key(Key::Char('3'))).await;
    click_icon(&mut ui, "»", 0).await;
    let _ = ui.send(resolver_key(Key::Char('4'))).await;
    assert!(ui.shows("Result"));
    assert!(ui.shows("all conflicts resolved"));
    let _ = ui.click("save & stage").await;
    assert_eq!(
        ui.fixture.repo.git(&["show", ":retry.txt"]),
        format!("main start\n{common}retry end")
    );
}

#[tokio::test]
async fn rebase_conflict_names_the_replayed_branch_and_current_result() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let _ = repo.git_output(&["rebase", "feature"]);
        })
        .await,
    )
    .await;
    let _ = ui.click("a.txt").await;
    assert!(ui.shows("Rebased so far"));
    assert!(ui.shows("Replaying main"));
    assert!(ui.shows("0 of 1 staged"));
    // In a rebase that is the branch rebased onto.
    assert!(!ui.shows("ours") && !ui.shows("theirs"));
}

#[tokio::test]
async fn the_first_side_taken_replaces_the_base_and_the_other_goes_below() {
    // In the order they were pressed.
    for (first, second, staged) in [("»", "↓", "ours\ntheirs"), ("«", "↓", "theirs\nours")] {
        let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
        assert_eq!(resolver(&ui).result(), "base\n");
        click_icon(&mut ui, first, 0).await;
        assert_eq!(resolver(&ui).unresolved(), Some(1), "the other side waits");
        let _ = ui.click(second).await;
        assert!(ui.shows("all conflicts resolved"));
        assert!(icons(&ui, "»").is_empty() && icons(&ui, "↓").is_empty());
        let _ = ui.click("save & stage").await;
        assert_eq!(ui.fixture.repo.git(&["show", ":c.txt"]), staged);
    }
}

#[tokio::test]
async fn every_button_of_a_conflict_has_a_key() {
    for (keys, result) in [
        ("14", "ours\n"),
        ("23", "theirs\n"),
        ("12", "ours\ntheirs\n"),
        ("21", "theirs\nours\n"),
        ("k", "base\n"),
        ("34", "base\n"),
        ("12rk", "base\n"),
    ] {
        let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
        for key in keys.chars() {
            assert_ne!(resolver(&ui).unresolved(), None);
            let _ = ui.send(resolver_key(Key::Char(key))).await;
        }
        assert_eq!(resolver(&ui).unresolved(), Some(0), "{keys}");
        assert_eq!(resolver(&ui).result(), result, "{keys}");
    }
    // Nothing is left to press: the reason is said, and nothing changes.
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    for key in ['1', '4', '2'] {
        let _ = ui.send(resolver_key(Key::Char(key))).await;
    }
    assert!(ui.shows("r opens the conflict again"));
    assert_eq!(resolver(&ui).result(), "ours\n");
}

#[tokio::test]
async fn a_click_with_command_takes_one_side_and_leaves_the_other_out() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    ui.app.modifiers = iced::keyboard::Modifiers::COMMAND;
    click_icon(&mut ui, "«", 0).await;
    assert_eq!(resolver(&ui).unresolved(), Some(0));
    assert_eq!(resolver(&ui).result(), "theirs\n");
}

#[tokio::test]
async fn conflicts_over_different_words_are_put_together_at_once() {
    let gap = "1\n2\n3\n4\n5\n6\n";
    let file = |line: &str, end: &str| format!("{line}\n{gap}{end}\n");
    let mut ui = resolver_on(
        "c.txt",
        [
            &file("let retries = 3, wait = 10;", "base"),
            &file("let retries = 5, wait = 10;", "ours"),
            &file("let retries = 3, wait = 20;", "theirs"),
        ],
    )
    .await;
    assert_eq!(icons(&ui, "✦").len(), 1, "only where it can");
    let _ = ui.click("resolve simple").await;
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    let result = resolver(&ui).result();
    assert!(
        result.starts_with("let retries = 5, wait = 20;\n"),
        "{result}"
    );
    assert!(icons(&ui, "✦").is_empty());
    let _ = ui.send(resolver_key(Key::Char('s'))).await;
    assert!(ui.shows("no conflict here is simple"));
}

#[tokio::test]
async fn starting_over_asks_and_can_be_undone() {
    let mut ui = two_blocks().await;
    let original = resolver(&ui).result();
    for key in ['1', '4'] {
        let _ = ui.send(resolver_key(Key::Char(key))).await;
    }
    let chosen = resolver(&ui).result();
    let _ = ui.click("start over").await;
    assert!(ui.app.dialog.is_some());
    assert_eq!(resolver(&ui).result(), chosen, "nothing yet");
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(resolver(&ui).result(), original);
    assert_eq!(resolver(&ui).unresolved(), Some(2));
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert_eq!(resolver(&ui).result(), chosen);
}

#[tokio::test]
async fn the_base_is_the_result_until_something_is_taken() {
    let file = |side: &str| format!("start\n{side}\nend\n");
    let mut ui = resolver_on("c.txt", [&file("base"), &file("ours"), &file("theirs")]).await;
    assert_eq!(resolver(&ui).result(), "start\nbase\nend\n");
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    click_icon(&mut ui, "✓", 0).await;
    assert_eq!(resolver(&ui).unresolved(), Some(0));
    click_icon(&mut ui, "↺", 0).await;
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    let _ = ui.click("save & stage").await;
    assert_eq!(ui.fixture.repo.git(&["show", ":c.txt"]), "start\nbase\nend");
}

#[tokio::test]
async fn the_conflicted_files_drop_down_from_the_header() {
    let mut ui = two_conflicts().await;
    let _ = ui.click("files · 0 of 2 staged").await;
    assert!(ui.shows("1 left"), "of the open file");
    // The last of that name: the changes behind the resolver list it too.
    let in_list = |ui: &Ui, name: &str| {
        let found = ui.targets().into_iter().rfind(|t| t.label == name);
        found.unwrap_or_else(|| panic!("no {name}"))
    };
    let b = in_list(&ui, "b.txt");
    let _ = ui.click_at(&b, mouse::Button::Left).await;
    assert_eq!(resolver(&ui).path, PathBuf::from("b.txt"));
    assert!(!resolver(&ui).lists_files(), "out of the way again");
    assert!(!ui.shows("1 left"));

    let _ = ui.click("files · 0 of 2 staged").await;
    let a = in_list(&ui, "a.txt");
    let _ = ui.click_at(&a, mouse::Button::Left).await;
    assert_eq!(resolver(&ui).path, PathBuf::from("a.txt"));
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("files · 0 of 2 staged").await;
    assert!(ui.shows("ready"));
    // A click elsewhere closes it.
    let title = in_list(&ui, "feature");
    let _ = ui.click_at(&title, mouse::Button::Left).await;
    assert!(!resolver(&ui).lists_files());
    let _ = ui.click("save & stage").await;
    let _ = ui.click("files · 1 of 2 staged").await;
    assert!(ui.shows("restore"), "of the staged one");
}

#[tokio::test]
async fn the_keys_walk_the_list_of_files() {
    let mut ui = two_conflicts().await;
    let _ = ui.send(resolver_key(Key::Char('f'))).await;
    assert!(resolver(&ui).lists_files());
    let _ = ui.send(resolver_key(Key::Down)).await;
    let _ = ui.send(resolver_key(Key::Down)).await;
    assert_eq!(resolver(&ui).pointed_file(), Some(1), "stops at the last");
    let _ = ui.send(resolver_key(Key::Enter)).await;
    assert_eq!(resolver(&ui).path, PathBuf::from("b.txt"));
    let _ = ui.send(resolver_key(Key::Char('f'))).await;
    let _ = ui.send(resolver_shortcut(Shortcut::Escape)).await;
    assert!(!resolver(&ui).lists_files(), "Esc closes the list only");
}

#[tokio::test]
async fn typing_in_a_conflict_without_lines_stays_in_it() {
    let texts = ["a\nz\n", "a\nours\nz\n", "a\ntheirs\nz\n"];
    let mut ui = resolver_on("c.txt", texts).await;
    assert_eq!(resolver(&ui).result(), "a\nz\n");
    let _ = ui.send(resolver_key(Key::Char('e'))).await;
    let _ = ui.send(act(Typed::Type("both".into()))).await;
    assert_eq!(resolver(&ui).result(), "a\nboth\nz\n");
    // It is the conflict that was edited: opening it again takes that out.
    let _ = ui.send(resolver_key(Key::Char('r'))).await;
    assert_eq!(resolver(&ui).result(), "a\nz\n");
    for _ in 0..3 {
        let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    }
    assert_eq!(resolver(&ui).result(), "a\nz\n");
}

#[tokio::test]
async fn the_last_file_staged_is_taken_back_with_the_button() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("save & stage").await;
    assert!(resolver(&ui).is_resolved());
    click_icon(&mut ui, "[ ↶ ]", 0).await;
    assert!(!resolver(&ui).is_resolved());
}

#[tokio::test]
async fn a_file_being_saved_is_not_left_and_a_failed_save_frees_it() {
    let mut ui = two_conflicts().await;
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let tab = ui.app.active_tab_mut().expect("tab");
    tab.conflict.as_mut().expect("resolver").saving(true);
    for key in [Key::Char('f'), Key::Down, Key::Enter] {
        let _ = ui.send(resolver_key(key)).await;
    }
    assert_eq!(resolver(&ui).path, PathBuf::from("a.txt"));

    // Closed in the meantime, it is just as free once the save failed.
    let _ = ui
        .send(Message::Conflict(
            crate::features::conflict_view::Message::Close,
        ))
        .await;
    let id = ui.app.active_tab().expect("tab").repo.id();
    let _ = ui
        .send(Message::OpDone {
            repo: id,
            label: "resolve a.txt".into(),
            kind: OpKind::ResolveConflict("a.txt".into()),
            result: Err(gf_core::GfError::InvalidOid("x".into())),
            step: None,
        })
        .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "a.txt".into(),
            changes::Group::Conflicts,
        )))
        .await;
    assert_eq!(resolver(&ui).path, PathBuf::from("a.txt"));
    let _ = ui.send(press_result(0)).await;
    let _ = ui.send(act(Typed::Type("x".into()))).await;
    assert!(resolver(&ui).result().starts_with('x'));
}

#[tokio::test]
async fn undo_and_redo_have_buttons_too() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    let _ = ui.send(press_result(0)).await;
    let _ = ui.send(act(Typed::Type("typed ".into()))).await;
    click_icon(&mut ui, "[ ↶ ]", 0).await;
    assert_eq!(resolver(&ui).result(), "base\n");
    click_icon(&mut ui, "[ ↷ ]", 0).await;
    assert_eq!(resolver(&ui).result(), "typed base\n");
}

#[tokio::test]
async fn a_right_click_in_the_result_offers_the_edits() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    let keep = icons(&ui, "✓")[0].at;
    let code = Target {
        label: String::new(),
        at: Point::new(keep.x + 80.0, keep.y),
    };
    let _ = ui.click_at(&code, mouse::Button::Right).await;
    let labels = ui.app.menu.as_ref().expect("a menu").labels();
    for label in ["cut", "copy", "paste", "duplicate", "select all", "find"] {
        assert!(labels.iter().any(|l| l == label), "{label}: {labels:?}");
    }
    assert!(!labels.iter().any(|l| l == "undo"), "nothing to undo yet");
    let _ = ui.click("duplicate").await;
    assert_eq!(resolver(&ui).result(), "base\nbase\n");
    let _ = ui.click_at(&code, mouse::Button::Right).await;
    let _ = ui.click("undo").await;
    assert_eq!(resolver(&ui).result(), "base\n");
    let _ = ui.click_at(&code, mouse::Button::Right).await;
    let _ = ui.click("cut").await;
    assert_eq!(resolver(&ui).result(), "", "the whole line");
}

#[tokio::test]
async fn find_goes_through_the_result_and_follows_its_changes() {
    use crate::features::conflict_view::Message as Conflict;
    let text = |side: &str| format!("one\n{side}\nOne two one\n");
    let mut ui = resolver_on("c.txt", [&text("base"), &text("ours"), &text("theirs")]).await;
    let _ = ui.send(resolver_shortcut(Shortcut::FindInFile)).await;
    let query = |q: &str| Message::Conflict(Conflict::FindQuery(q.into()));
    let _ = ui.send(query("one")).await;
    assert!(ui.shows("1 of 3"));
    let next = resolver_shortcut(Shortcut::FindMatch { back: false });
    let _ = ui.send(next).await;
    assert!(ui.shows("2 of 3"));
    let _ = ui.send(act(Typed::Type("x".into()))).await;
    assert!(resolver(&ui).result().ends_with("x two one\n"), "selected");
    assert!(ui.shows("2 of 2"), "looked for again");
    let _ = ui.send(resolver_shortcut(Shortcut::Escape)).await;
    assert!(!resolver(&ui).find_is_open(), "Esc closes the search first");
}

#[tokio::test]
async fn a_button_acts_on_its_own_conflict_and_makes_it_the_active_one() {
    let mut ui = two_blocks().await;
    click_icon(&mut ui, "«", 1).await;
    assert_eq!(resolver(&ui).active(), 1);
    assert!(resolver(&ui).result().ends_with("6\ntheirs end\n"));
    // The keys go on from there.
    let _ = ui.send(resolver_key(Key::Char('3'))).await;
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    assert_eq!(icons(&ui, "»").len(), 1, "of the other conflict");
}

#[tokio::test]
async fn the_buttons_of_a_conflict_are_on_one_line_and_in_one_column() {
    let ui = two_blocks().await;
    for glyph in ["»", "«", "✓"] {
        let found = icons(&ui, glyph);
        assert_eq!(found.len(), 2, "{glyph}");
        assert!((found[0].at.x - found[1].at.x).abs() < 0.5, "{glyph}");
    }
    let [take, keep] = ["»", "✓"].map(|glyph| icons(&ui, glyph)[0].at.y);
    assert!((take - keep).abs() < 1.0, "{take} {keep}");
}

/// `c.txt` with a conflict at its start and at its end.
async fn two_blocks() -> Ui {
    let gap = "1\n2\n3\n4\n5\n6\n";
    let file = |side: &str| format!("{side} top\n{gap}{side} end\n");
    resolver_on("c.txt", [&file("base"), &file("ours"), &file("theirs")]).await
}

#[tokio::test]
async fn next_unresolved_stays_in_the_file_until_it_has_none_left() {
    let mut ui = two_conflicts().await;
    let _ = ui.send(resolver_key(Key::Char('j'))).await;
    assert_eq!(
        resolver(&ui).path,
        PathBuf::from("a.txt"),
        "still open here"
    );
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("next file").await;
    assert_eq!(resolver(&ui).path, PathBuf::from("b.txt"));

    let mut ui = two_blocks().await;
    let mut seen = Vec::new();
    for _ in 0..3 {
        let _ = ui.click("next unresolved").await;
        seen.push(resolver(&ui).active());
    }
    assert_eq!(seen, [1, 0, 1], "around the file");
    let _ = ui.send(resolver_key(Key::Char('k'))).await;
    for _ in 0..2 {
        let _ = ui.click("next unresolved").await;
        assert_eq!(resolver(&ui).active(), 0, "the only one left");
    }
}

#[tokio::test]
async fn choices_go_on_after_a_whole_side_or_an_edit_of_the_result() {
    let mut ui = two_blocks().await;
    // One line added between the conflicts: both stay open.
    let _ = ui.send(press_result(3)).await;
    let _ = ui.send(act(Typed::Paste("mine\n".into()))).await;
    assert_eq!(resolver(&ui).unresolved(), Some(2));
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.send(take_only(1, Side::Theirs)).await;
    let expected = "ours top\n1\n2\nmine\n3\n4\n5\n6\ntheirs end\n";
    assert_eq!(resolver(&ui).result(), expected);

    // A side's file replaces all of it, and one step brings it back.
    click_icon(&mut ui, "[ use whole file ]", 1).await;
    assert!(ui.shows("Result · topic's file"));
    let _ = ui.send(act(Typed::Type("x".into()))).await;
    assert!(!ui.shows("Result · topic's file"), "no longer that file");
    for _ in 0..2 {
        let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    }
    let _ = ui.click("save & stage").await;
    assert_eq!(
        ui.fixture.repo.git(&["show", ":c.txt"]),
        expected.trim_end()
    );
}

#[tokio::test]
async fn an_edited_conflict_stays_open_and_a_side_replaces_it_until_command_z() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    let _ = ui.send(act(Typed::SelectAll)).await;
    let _ = ui.send(act(Typed::Paste("by hand\n".into()))).await;
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    assert!(ui.shows("✓ beside a conflict you edited resolves it"));
    let _ = ui.send(resolver_key(Key::Char('1'))).await;
    assert_eq!(resolver(&ui).result(), "ours\n");
    assert!(ui.app.dialog.is_none());
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    click_icon(&mut ui, "✓", 0).await;
    let _ = ui.click("save & stage").await;
    assert_eq!(ui.fixture.repo.git(&["show", ":c.txt"]), "by hand");
}

#[tokio::test]
async fn command_z_steps_back_and_forth_through_the_choices() {
    let key = |shortcut| {
        Message::KeyInput(focus::KeyInput {
            shortcut: Some(shortcut),
            menu: None,
            nav: None,
            chord: None,
        })
    };
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let _ = ui.click("a.txt").await;
    let _ = ui.send(take_only(0, Side::Ours)).await;
    assert!(ui.shows("all conflicts resolved"));
    let _ = ui.send(key(Shortcut::Undo)).await;
    assert!(ui.shows("1 conflict left"), "⌘Z took the choice back");
    let _ = ui.send(key(Shortcut::Undo)).await;
    assert!(ui.shows("1 conflict left"), "nothing more to undo");
    let _ = ui.send(key(Shortcut::Redo)).await;
    assert!(ui.shows("all conflicts resolved"), "⌘⇧Z made it again");
    let _ = ui.click("save & stage").await;
    assert_eq!(ui.fixture.repo.git(&["show", ":a.txt"]), "main");
}

#[tokio::test]
async fn the_cursor_stays_in_view_and_the_wheel_moves_all_three_texts() {
    use crate::features::conflict_view::Message as Conflict;
    let tail: String = (0..200).map(|i| format!("shared line {i}\n")).collect();
    let file = |side: &str| format!("{side}\n{tail}");
    let mut ui = resolver_on("c.txt", [&file("base"), &file("ours"), &file("theirs")]).await;
    let size = iced::Size::new(1200.0, 420.0);
    let _ = ui.send(Message::Conflict(Conflict::Resized(size))).await;
    let _ = ui.send(press_result(0)).await;
    let _ = ui.send(act(Typed::Paste("typed\n".repeat(60)))).await;
    let [ours, result, theirs] = resolver(&ui).tops();
    assert!(
        (40.0..61.0).contains(&result),
        "the cursor is in view: {result}"
    );
    assert!(ours < 5.0 && theirs < 5.0, "beside what they belong to");

    // Past the longer stretch the sides go along line by line.
    let at = Point::new(ui.window.width * 0.5, ui.window.height * 0.5);
    for _ in 0..12 {
        let messages: Vec<_> = {
            let mut sim = ui.simulator();
            sim.point_at(at);
            sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -200.0 },
            })]);
            sim.into_messages().collect()
        };
        let wheel = |m: &Message| matches!(m, Message::Conflict(Conflict::Wheel(..)));
        assert!(messages.iter().any(wheel), "{messages:?}");
        let _ = ui.run(messages, true).await;
    }
    let [ours, result, theirs] = resolver(&ui).tops();
    assert!(ours > 10.0 && (ours - theirs).abs() < 0.1);
    assert!((result - ours - 60.0).abs() < 0.1, "{result} {ours}");
}

#[tokio::test]
async fn a_click_in_the_result_puts_the_keyboard_there() {
    use crate::features::conflict_view::EDITOR;
    use iced::keyboard::{Key, Modifiers, key::Named};
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    ui.moves_focus = true;
    let keep = icons(&ui, "✓")[0].at;
    let code = Target {
        label: String::new(),
        at: Point::new(keep.x + 80.0, keep.y),
    };
    ui.click_into(&code).await;
    // Letters are text now, not the resolver's keys.
    ui.type_in("k").await;
    assert!(ui.app.pointer.field_at_key().is(EDITOR));
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    assert!(resolver(&ui).result().contains('k'), "typed");
    // Escape gives the keyboard back first, then closes.
    let escape = Key::Named(Named::Escape);
    let _ = press(&mut ui, escape.clone(), Modifiers::empty()).await;
    assert!(ui.app.active_tab().expect("tab").conflict.is_some());
    let _ = press(&mut ui, escape, Modifiers::empty()).await;
    assert!(ui.app.active_tab().expect("tab").conflict.is_none());
}

#[tokio::test]
async fn saving_moves_to_the_next_conflict_and_the_last_one_offers_to_finish_the_merge() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            repo.git(&["switch", "-q", "feature"]);
            repo.write("b.txt", "feature b\n");
            repo.commit_all("feature b");
            repo.git(&["switch", "-q", "main"]);
            repo.write("b.txt", "main b\n");
            repo.commit_all("main b");
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let open = |ui: &Ui| {
        ui.app
            .active_tab()
            .and_then(|tab| tab.conflict.as_ref())
            .map(|c| c.path.clone())
    };
    let _ = ui.click("a.txt").await;
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("save & stage").await;
    assert_eq!(open(&ui), Some(PathBuf::from("b.txt")), "moved on");
    assert!(!ui.shows("continue merge"), "b.txt is still in conflict");

    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("save & stage").await;
    assert_eq!(
        open(&ui),
        Some(PathBuf::from("b.txt")),
        "nothing left to open"
    );
    assert!(ui.shows("all conflicts resolved"));
    assert!(ui.shows("continue merge"));
    let _ = ui.send(enter()).await;
    if ui.app.dialog.is_some() {
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    assert!(open(&ui).is_none(), "the resolver closed");
    let parents = ui
        .fixture
        .repo
        .git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(
        parents.split_whitespace().count(),
        3,
        "a merge commit: {parents}"
    );
}

#[tokio::test]
async fn accepting_a_side_shows_its_file_as_the_result_before_taking_it() {
    let undo = Message::KeyInput(focus::KeyInput {
        shortcut: Some(Shortcut::Undo),
        menu: None,
        nav: None,
        chord: None,
    });
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let _ = ui.click("a.txt").await;
    click_icon(&mut ui, "[ use whole file ]", 0).await;
    // Shown, not staged yet.
    assert!(ui.shows("the result is main's file"));
    assert!(ui.shows("Result · main's file"));
    assert!(ui.shows("✓ using whole file"));
    assert!(
        !ui.fixture
            .repo
            .git(&["ls-files", "--unmerged", "--", "a.txt"])
            .is_empty()
    );
    let _ = ui.send(undo).await;
    assert!(ui.shows("1 conflict left"), "⌘Z put the choices back");
    let _ = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Redo),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    assert!(ui.shows("Result · main's file"), "⌘⇧Z showed it again");
    // The left one says that it is in use.
    click_icon(&mut ui, "[ use whole file ]", 0).await;
    let _ = ui.click("save & stage").await;
    assert!(ui.app.dialog.is_none(), "seen and pressed: no confirmation");
    assert_eq!(ui.fixture.repo.git(&["show", ":a.txt"]), "feature");
}

#[tokio::test]
async fn undo_after_saving_a_resolution_takes_the_staging_back() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let unmerged = |ui: &Ui| {
        !ui.fixture
            .repo
            .git(&["ls-files", "--unmerged", "--", "a.txt"])
            .is_empty()
    };
    let _ = ui.click("a.txt").await;
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("save & stage").await;
    assert!(!unmerged(&ui), "staged");
    assert!(
        ui.app
            .active_tab()
            .and_then(|tab| tab.conflict.as_ref())
            .is_some_and(|c| c.is_resolved()),
        "the resolver still shows the staged file"
    );
    let _ = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Undo),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    if ui.app.dialog.is_some() {
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    assert!(unmerged(&ui), "⌘Z took the staging back");
}

#[tokio::test]
async fn the_shell_takes_the_keyboard_like_a_panel_while_find_is_open() {
    let mut ui = Ui::open_with(renamed_file_repo).await;
    let _ = ui.click("Find in history ⌘F").await;
    assert!(ui.app.active_tab().expect("tab").history.search_is_open());
    assert!(
        ui.app.terminal_accepts_input(),
        "Find sits in the History panel; it does not cover the shell"
    );
    ui.app.tabs[0].terminal.show(false);
    let _ = ui.send(Message::TerminalFocus(true)).await;
    assert!(ui.app.terminal_has_focus());
    assert_eq!(ui.app.framed_pane(), None, "only the shell is framed");
    let _ = ui.send(Message::FocusPane(crate::nav::Pane::History)).await;
    assert!(!ui.app.terminal_has_focus());
    assert_eq!(ui.app.framed_pane(), Some(crate::nav::Pane::History));
    let _ = ui.send(Message::TerminalFocus(true)).await;
    let _ = ui.send(Message::TerminalFocus(false)).await;
    assert!(
        !ui.app.terminal_has_focus(),
        "a press elsewhere takes it back"
    );
    let _ = ui.send(Message::TerminalFocus(true)).await;
    ui.app.tabs[0].terminal.hide();
    assert!(!ui.app.terminal_has_focus(), "a hidden shell has no keys");
}

#[tokio::test]
async fn the_resolver_keeps_its_keys_from_the_terminal_behind_it() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    assert!(ui.app.terminal_accepts_input());
    let _ = ui.click("a.txt").await;
    assert!(
        !ui.app.terminal_accepts_input(),
        "the resolver covers the terminal"
    );
    let _ = ui.send(esc()).await;
    assert!(ui.app.terminal_accepts_input());
}

#[tokio::test]
async fn a_failed_continue_leaves_the_resolver_to_try_again() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let open = |ui: &Ui| {
        ui.app
            .active_tab()
            .and_then(|tab| tab.conflict.as_ref())
            .map(|c| c.path.clone())
    };
    let _ = ui.click("a.txt").await;
    let _ = ui.send(take_only(0, Side::Ours)).await;
    let _ = ui.click("save & stage").await;
    assert!(ui.shows("continue merge"));
    let hook = ui
        .fixture
        .repo
        .write(".git/hooks/pre-commit", "#!/bin/sh\nexit 1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let _ = ui.send(enter()).await;
    if ui.app.dialog.is_some() {
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    assert_eq!(open(&ui), Some(PathBuf::from("a.txt")), "still open");
    assert!(ui.shows("continue merge"), "⏎ can try again");

    std::fs::remove_file(&hook).expect("remove hook");
    while ui.app.dialog.is_some() {
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
    }
    let _ = ui.send(enter()).await;
    if ui.app.dialog.is_some() {
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    assert!(open(&ui).is_none(), "the resolver closed once it went on");
}

#[tokio::test]
async fn editing_the_entire_result_rejects_markers_and_stages_the_final_text() {
    let mut ui = two_conflicts().await;
    let mut write = async |text: &str| {
        let _ = ui.send(act(Typed::SelectAll)).await;
        let _ = ui.send(act(Typed::Paste(text.into()))).await;
        let _ = ui.send(resolver_key(Key::Char('k'))).await;
        let _ = ui.click("save & stage").await;
        ui.shows("remove the conflict markers")
    };
    assert!(write("<<<<<<< HEAD\nmain\n").await);
    // The outer markers are gone, the one between the sides is not.
    assert!(write("ours\n=======\ntheirs\n").await);
    assert!(!write("rewritten context\nfinal result\n").await);
    assert_eq!(
        ui.fixture.repo.git(&["show", ":a.txt"]),
        "rewritten context\nfinal result"
    );
}

#[tokio::test]
async fn editing_a_conflict_survives_file_switching_and_stages_only_that_file() {
    use crate::features::conflict_view::Message as Conflict;
    let mut ui = two_conflicts().await;
    let _ = ui.send(act(Typed::SelectAll)).await;
    let typed = "a manually combined result\n";
    let _ = ui.send(act(Typed::Paste(typed.into()))).await;
    for path in ["b.txt", "a.txt"] {
        let open = Conflict::OpenFile(path.into());
        let _ = ui.send(Message::Conflict(open)).await;
        assert_eq!(resolver(&ui).path, PathBuf::from(path));
    }
    assert_eq!(resolver(&ui).result(), typed);
    let _ = ui.send(resolver_key(Key::Char('k'))).await;
    let _ = ui.send(Message::Conflict(Conflict::Apply)).await;
    assert_eq!(ui.fixture.repo.git(&["show", ":a.txt"]), typed.trim_end());
    let unmerged = ["ls-files", "--unmerged", "--", "b.txt"];
    assert!(!ui.fixture.repo.git(&unmerged).is_empty());
    // Staged: the resolver goes on to the conflict that is left.
    assert_eq!(resolver(&ui).path, PathBuf::from("b.txt"));
}

/// A resolver key: a letter, or ⌘Z / ⌘⇧Z.
fn resolver_key(key: Key) -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: None,
        menu: None,
        nav: Some(Nav::plain(key)),
        chord: None,
    })
}

fn resolver_shortcut(shortcut: Shortcut) -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: Some(shortcut),
        menu: None,
        nav: None,
        chord: None,
    })
}

/// Something done in the result.
fn act(action: Typed) -> Message {
    Message::Conflict(crate::features::conflict_view::Message::Act(action))
}

/// The cursor put at the start of a line of the result.
fn press_result(line: usize) -> Message {
    act(Typed::Press {
        at: crate::features::conflict_view::Place::new(line, 0),
        extend: false,
    })
}

/// Clicks the `n`th button that reads `glyph`.
async fn click_icon(ui: &mut Ui, glyph: &str, n: usize) {
    let target = icons(ui, glyph).swap_remove(n);
    let _ = ui.click_at(&target, mouse::Button::Left).await;
}

/// One side taken for a conflict, and the other left out.
fn take_only(block: usize, side: Side) -> Message {
    Message::Conflict(crate::features::conflict_view::Message::AcceptOnly(
        block, side,
    ))
}

/// The buttons of the resolver that read `glyph`, from the top.
fn icons(ui: &Ui, glyph: &str) -> Vec<Target> {
    let mut found = ui.targets();
    found.retain(|t| {
        t.label.trim() == glyph
            && ui
                .press(t.at, mouse::Button::Left)
                .iter()
                .any(|m| matches!(m, Message::Conflict(_)))
    });
    found.sort_by(|a, b| a.at.y.total_cmp(&b.at.y));
    found
}

fn resolver(ui: &Ui) -> &crate::features::conflict_view::State {
    ui.app
        .active_tab()
        .and_then(|tab| tab.conflict.as_ref())
        .expect("resolver")
}

/// The resolver open on `path`, which `base`, `ours` (main) and `theirs`
/// (topic) give a conflict in.
async fn resolver_on(path: &str, [base, ours, theirs]: [&str; 3]) -> Ui {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            repo.write(path, base);
            repo.commit_all("base");
            repo.git(&["switch", "-qc", "topic"]);
            repo.write(path, theirs);
            repo.commit_all("theirs");
            repo.git(&["switch", "-q", "main"]);
            repo.write(path, ours);
            repo.commit_all("ours");
            let _ = repo.git_output(&["merge", "topic"]);
        })
        .await,
    )
    .await;
    let _ = ui.click(path).await;
    ui
}

/// The resolver open on `a.txt`, with `b.txt` in conflict too.
async fn two_conflicts() -> Ui {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            repo.git(&["switch", "-q", "feature"]);
            repo.write("b.txt", "feature b\n");
            repo.commit_all("feature b");
            repo.git(&["switch", "-q", "main"]);
            repo.write("b.txt", "main b\n");
            repo.commit_all("main b");
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    let _ = ui.click("a.txt").await;
    ui
}

#[tokio::test]
async fn find_in_files_opens_from_the_conflict_resolver() {
    let mut ui = two_conflicts().await;
    let _ = ui.send(Message::Key(Shortcut::FindInFiles)).await;
    assert!(ui.app.find_in_files_open, "the shortcut");
    // Through the resolver's own key routing, not only `on_shortcut`.
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    let _ = ui
        .send(super::keyboard_tests::input(
            Some(Shortcut::FindInFiles),
            None,
        ))
        .await;
    assert_eq!(modal(&ui.app), Some("find in files"));
}

#[tokio::test]
async fn find_in_files_does_not_open_out_of_sight() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(super::keyboard_tests::input(
            Some(Shortcut::FindInFiles),
            None,
        ))
        .await;
    assert!(ui.app.settings_open);
    assert!(!ui.app.find_in_files_open, "under Settings");

    let _ = ui
        .send(super::keyboard_tests::input(Some(Shortcut::Escape), None))
        .await;
    let _ = ui.app.confirm(super::dialogs::Confirm::delete(
        "Remove",
        Vec::new(),
        "Remove",
        super::dialogs::Purpose::Quit,
    ));
    assert!(ui.app.dialog.is_some());
    let _ = ui
        .send(super::keyboard_tests::input(
            Some(Shortcut::FindInFiles),
            None,
        ))
        .await;
    let _ = ui
        .send(super::keyboard_tests::input(Some(Shortcut::Escape), None))
        .await;
    assert!(!ui.app.find_in_files_open, "under a dialog");
    assert!(ui.app.modal().is_none());
}

#[tokio::test]
async fn a_heading_like_a_conflict_marker_stays_whole_in_the_side_taken() {
    let ours = "Install\n=======\nours text\n";
    for (side, staged) in [(Side::Ours, ours), (Side::Theirs, "Theirs!\n")] {
        let mut ui = resolver_on("h.md", ["base\n", ours, "Theirs!\n"]).await;
        let _ = ui.send(take_only(0, side)).await;
        let _ = ui.click("save & stage").await;
        let out = ui.fixture.repo.git_output(&["show", ":h.md"]);
        assert_eq!(String::from_utf8_lossy(&out.stdout), staged);
    }
}

#[tokio::test]
async fn what_was_typed_is_there_after_closing_the_resolver() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    let _ = ui.send(act(Typed::Type("by hand ".into()))).await;
    let _ = ui.send(esc()).await;
    assert!(ui.app.dialog.is_none(), "nothing is lost, nothing to ask");
    assert!(
        ui.app
            .active_tab()
            .is_some_and(|tab| tab.conflict.is_none())
    );
    let _ = ui.click("c.txt").await;
    assert_eq!(resolver(&ui).result(), "by hand base\n");
}

#[tokio::test]
async fn command_z_in_the_next_file_takes_the_last_staging_back_with_its_choices() {
    let unmerged = |ui: &Ui| {
        ui.fixture
            .repo
            .git(&["diff", "--name-only", "--diff-filter=U"])
    };
    let mut ui = two_conflicts().await;
    let _ = ui.send(take_only(0, Side::Theirs)).await;
    let _ = ui.click("save & stage").await;
    assert_eq!(resolver(&ui).path, PathBuf::from("b.txt"));
    assert_eq!(unmerged(&ui), "b.txt");
    assert!(ui.shows("a.txt is staged ( ⌘Z takes it back )"));

    // A choice in this file goes first.
    let _ = ui.send(resolver_key(Key::Char('1'))).await;
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert_eq!(unmerged(&ui), "b.txt");
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert!(ui.app.dialog.is_none());
    assert_eq!(unmerged(&ui), "a.txt\nb.txt");
    assert_eq!(resolver(&ui).path, PathBuf::from("a.txt"), "shown again");
    assert!(ui.shows("all conflicts resolved"), "with its choice");
    // Nothing before that is a conflict's staging: it stays as it is.
    let head = ui.fixture.repo.git(&["rev-parse", "HEAD"]);
    for _ in 0..3 {
        let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    }
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.fixture.repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(resolver(&ui).unresolved(), Some(1));

    let _ = ui.send(resolver_shortcut(Shortcut::Redo)).await;
    let _ = ui.click("save & stage").await;
    assert_eq!(ui.fixture.repo.git(&["show", ":a.txt"]), "feature");
}

#[tokio::test]
async fn command_z_and_shift_z_move_a_staged_resolution_both_ways() {
    let mut ui = resolver_on("c.txt", ["base\n", "ours\n", "theirs\n"]).await;
    let _ = ui.send(take_only(0, Side::Theirs)).await;
    let _ = ui.click("save & stage").await;
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert!(!resolver(&ui).is_resolved());
    assert!(ui.shows("ready to save and stage"));
    let _ = ui.send(resolver_shortcut(Shortcut::Redo)).await;
    assert!(resolver(&ui).is_resolved());
    assert_eq!(ui.fixture.repo.git(&["show", ":c.txt"]), "theirs");
    assert!(ui.shows("all conflicts resolved"));
}

#[tokio::test]
async fn the_block_on_screen_is_the_one_the_keys_act_on() {
    use crate::features::conflict_view::Message as Conflict;
    use crate::widgets::virtual_list::ScrollPos;
    let gap: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let file = |side: &str| format!("{side} top\n{gap}{side} end\n");
    let mut ui = resolver_on("c.txt", [&file("base"), &file("ours"), &file("theirs")]).await;
    let scrolled = |offset| {
        let pos = ScrollPos {
            offset,
            across: 0.0,
            height: 400.0,
            content: 202.0 * 21.0,
        };
        Message::Conflict(Conflict::Scrolled(pos))
    };
    // No conflict on screen: the key shows the active one, and no more.
    let _ = ui.send(scrolled(1500.0)).await;
    assert_eq!(resolver(&ui).active(), 0);
    let _ = ui.send(resolver_key(Key::Char('1'))).await;
    assert_eq!(resolver(&ui).unresolved(), Some(2), "nothing chosen unseen");
    assert!(resolver(&ui).scroll_offset() < 1.0);
    // The second one on screen: it is the one chosen.
    let _ = ui.send(scrolled(1.0e6)).await;
    assert_eq!(resolver(&ui).active(), 1);
    let _ = ui.send(resolver_key(Key::Char('1'))).await;
    let _ = ui.send(resolver_key(Key::Char('4'))).await;
    assert_eq!(resolver(&ui).unresolved(), Some(1));
    let _ = ui.send(scrolled(0.0)).await;
    let _ = ui.send(resolver_key(Key::Char('2'))).await;
    let _ = ui.send(resolver_key(Key::Char('3'))).await;
    let _ = ui.click("save & stage").await;
    let staged = ui.fixture.repo.git(&["show", ":c.txt"]);
    assert!(staged.starts_with("theirs top\n") && staged.ends_with("ours end"));
}

#[tokio::test]
async fn a_finished_merge_leaves_nothing_for_the_next_one() {
    let mut ui = two_conflicts().await;
    let _ = ui.send(resolver_key(Key::Char('1'))).await;
    ui.fixture.repo.git(&["merge", "--abort"]);
    let id = ui.app.active_tab().expect("tab").repo.id();
    let _ = ui.send(esc()).await;
    let refresh = ui.app.request_refresh(id);
    let _ = ui.finish(refresh).await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.conflict_drafts.is_empty() && tab.conflict_completed.is_empty());
}

fn code_close_target(ui: &Ui) -> Target {
    ui.targets()
        .into_iter()
        .find(|target| {
            target.label == "✕"
                && ui
                    .press(target.at, mouse::Button::Left)
                    .iter()
                    .any(|message| {
                        matches!(message, Message::CodeDialog(code_view::Message::Close))
                    })
        })
        .expect("code dialog close icon")
}

#[tokio::test]
async fn local_view_keeps_keyboard_copy_and_working_tree_menu_opens_plain_file() {
    let mut ui = a_txt_shown().await;
    ui.watch_repo();
    assert!(!ui.shows("[ View ]"));
    let opened = ui.click("⛶").await;
    assert!(!opened.repo_changed());
    assert!(ui.app.code_dialog.is_some());
    assert!(ui.shows("DIFF VIEW"));
    let mut first_line = ui
        .targets()
        .into_iter()
        .find(|t| t.label == "  1")
        .expect("first line");
    first_line.at.x += ui.app.tokens.cols(5);
    let _ = ui.click_at(&first_line, mouse::Button::Left).await;
    assert!(
        ui.app.code_dialog.is_some(),
        "clicks stay inside the dialog"
    );
    let selected = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::SelectAll),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    assert!(selected.state_changed);
    assert!(!ui.shows("[ Copy ⌘C ]"));
    let copied = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Copy),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    assert_eq!(copied.clipboard, 1);
    assert!(!copied.repo_changed());
    let _ = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Escape),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    assert!(ui.app.code_dialog.is_none());

    let _ = ui.right_click("a.txt").await;
    assert!(ui.app.menu.is_some());
    let opened = ui.click("view file").await;
    assert!(!opened.repo_changed());
    assert!(ui.app.code_dialog.is_none(), "in the Files tab");
    let files = &ui.app.active_tab().expect("tab").files;
    assert!(files.shown);
    let viewer = files.viewer().expect("the file");
    assert_eq!(viewer.path(), std::path::Path::new("a.txt"));
    assert!(viewer.can_edit(), "the file itself");
}

#[tokio::test]
async fn history_files_menu_previews_the_clicked_files_commit_version() {
    let mut ui = Ui::open().await;
    ui.watch_repo();
    let revision = ui.fixture.repo.git(&["rev-parse", "HEAD~2"]);
    let _ = ui.click("first").await;
    let clicked = ui.right_click("lib.rs").await;
    assert!(!clicked.repo_changed());
    assert!(ui.shows("file history"));
    assert!(ui.shows("blame"));
    assert!(ui.shows(&format!("reveal in {}", crate::platform::FILE_MANAGER)));
    let copied = ui.click("copy path").await;
    assert_eq!(copied.clipboard, 1);
    assert_eq!(ui.flash(), "copied src/lib.rs");

    let _ = ui.right_click("lib.rs").await;
    let opened = ui.click("view file").await;
    assert!(!opened.repo_changed());
    assert!(ui.app.code_dialog.is_none(), "in the Files tab");
    assert!(ui.shows("src/lib.rs"));
    assert!(ui.shows(&format!("at {}", &revision.trim()[..7])));
    assert!(ui.targets().iter().any(|t| t.label == "  1"));
    assert!(!ui.shows("println!"));
    assert!(!ui.shows("side by side"));

    let _ = ui.click("◆ HISTORY").await;
    let _ = ui.right_click("lib.rs").await;
    let _ = ui.click("file history").await;
    assert!(ui.shows("first"));
    assert!(!ui.shows("third"));
}

#[tokio::test]
async fn commit_view_compares_the_selected_commit_with_its_parent() {
    let mut ui = Ui::open().await;
    ui.watch_repo();
    let _ = ui.click("second").await;
    let opened = ui.click("⛶").await;
    assert!(!opened.repo_changed());
    assert!(ui.shows("DIFF VIEW"));
    let targets = ui.targets();
    let added = targets
        .iter()
        .find(|t| t.label == "  4")
        .expect("the added line number");
    assert!(
        targets.iter().any(|t| {
            t.label == "+" && t.at.x > added.at.x && (t.at.y - added.at.y).abs() < 1.0
        })
    );
    let split = ui.click("side by side").await;
    assert!(split.screen_changed);
    assert!(ui.shows("Parent"));
    assert!(ui.shows("Commit"));

    let viewer = ui.app.code_dialog.as_mut().expect("file dialog");
    let _ = viewer.update(code_view::Message::SelectAll);
    assert!(matches!(
        viewer.update(code_view::Message::Copy).output,
        Some(code_view::Output::Copy(text)) if text == "one\ntwo\nthree\nfour\n"
    ));
}

#[tokio::test]
async fn history_files_preview_uses_the_parent_for_a_deleted_file() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("gone.txt", "content before deletion\n");
        repo.commit_all("add gone");
        repo.git(&["rm", "gone.txt"]);
        repo.git(&["commit", "-qm", "remove gone"]);
    })
    .await;
    let _ = ui.click("remove gone").await;
    let _ = ui.right_click("gone.txt").await;
    let _ = ui.click("view file").await;
    let line_number = ui.targets().into_iter().find(|t| t.label == "  1");
    assert!(line_number.is_some(), "the parent blob was loaded");
    assert!(!ui.shows("current"), "there is none to go to");
    let id = ui.app.active_tab().expect("tab").repo.id();
    let edit = crate::features::files::Message::Viewer(code_view::Message::StartEdit);
    let _ = ui.send(Message::Files(id, edit)).await;
    assert!(ui.flash().contains("not in the working tree now"));
    let _ = ui.click("◆ HISTORY").await;
    let _ = ui.click("⛶").await;
    assert!(ui.shows("DIFF VIEW"));
    assert!(ui.shows("−"));
    assert!(ui.shows("side by side"));
}

#[tokio::test]
async fn oversized_file_shows_preview_limit_and_cannot_be_copied() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            std::fs::File::create(repo.path().join("large.txt"))
                .expect("create an oversized file")
                .set_len(gf_git::FILE_PREVIEW_LIMIT as u64 + 1)
                .expect("set file size");
        })
        .await,
    )
    .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "large.txt".into(),
            changes::Group::Untracked,
        )))
        .await;
    let _ = ui.click("⛶").await;
    assert!(ui.shows("File exceeds the 2 MiB preview limit"));
    for shortcut in [Shortcut::SelectAll, Shortcut::Copy] {
        let effects = ui
            .send(Message::KeyInput(focus::KeyInput {
                shortcut: Some(shortcut),
                menu: None,
                nav: None,
                chord: None,
            }))
            .await;
        assert_eq!(effects.clipboard, 0);
    }
    let _ = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Escape),
            menu: None,
            nav: None,
            chord: None,
        }))
        .await;
    assert!(ui.app.code_dialog.is_none());
}

#[tokio::test]
async fn a_large_diff_waits_for_enter_and_one_past_the_limit_is_refused() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            let lines: String = (0..25_000).map(|i| format!("row {i}\n")).collect();
            std::fs::write(repo.path().join("large.txt"), lines).expect("write");
            let line = "x".repeat(99) + "\n";
            let huge = line.repeat(gf_git::DIFF_LIMIT / line.len() + 1);
            std::fs::write(repo.path().join("huge.txt"), huge).expect("write");
        })
        .await,
    )
    .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "large.txt".into(),
            changes::Group::Untracked,
        )))
        .await;
    assert!(ui.shows("large diff — 25,000 lines"));
    assert!(ui.shows("show diff"));
    assert!(!ui.shows("row 0"));
    ui.app.focus_pane(Pane::Diff);
    let _ = ui.send(enter()).await;
    assert!(ui.shows("row 0"));
    assert!(!ui.shows("large diff"));

    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "huge.txt".into(),
            changes::Group::Untracked,
        )))
        .await;
    assert!(ui.shows("diff is over 32 MiB, too large to show"));
}

#[tokio::test]
async fn comparison_checks_the_size_of_the_previous_version() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            let path = repo.path().join("large.txt");
            std::fs::File::create(&path)
                .expect("create an oversized file")
                .set_len(gf_git::FILE_PREVIEW_LIMIT as u64 + 1)
                .expect("set file size");
            repo.git(&["add", "--", "large.txt"]);
            std::fs::write(path, "small working tree file").expect("replace file");
        })
        .await,
    )
    .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "large.txt".into(),
            changes::Group::Unstaged,
        )))
        .await;
    let _ = ui.click("⛶").await;
    assert!(ui.shows("File exceeds the 2 MiB preview limit"));
}

#[tokio::test]
async fn view_file_loads_the_version_for_each_changes_group() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            r.write("a.txt", "staged version\n");
            r.git(&["add", "--", "a.txt"]);
            if cfg!(unix) {
                r.write("1:staged.txt", "literal index path\n");
                r.git(&["add", "--", "1:staged.txt"]);
            }
            r.write("a.txt", "worktree version\n");
            r.write("worktree-deleted.txt", "indexed before deletion\n");
            r.git(&["add", "--", "worktree-deleted.txt"]);
            std::fs::remove_file(r.path().join("worktree-deleted.txt")).expect("remove file");
            r.git(&["rm", "--", "src/lib.rs"]);
        })
        .await,
    )
    .await;
    ui.watch_repo();
    for (path, group, line) in [
        ("a.txt", changes::Group::Staged, "staged version"),
        ("1:staged.txt", changes::Group::Staged, "literal index path"),
        ("a.txt", changes::Group::Unstaged, "worktree version"),
        ("c.txt", changes::Group::Untracked, "untracked"),
        (
            "worktree-deleted.txt",
            changes::Group::Unstaged,
            "indexed before deletion",
        ),
        ("src/lib.rs", changes::Group::Staged, "println!"),
    ] {
        if !cfg!(unix) && path == "1:staged.txt" {
            continue;
        }
        let _ = ui
            .send(Message::Changes(changes::Message::Select(
                path.into(),
                group,
            )))
            .await;
        assert!(!ui.shows("[ blame ]"));
        assert!(!ui.shows("[ file history ]"));
        let opened = ui.click("⛶").await;
        assert!(
            opened
                .messages
                .iter()
                .any(|m| m == "LocalDiff(ViewChanges)")
        );
        assert!(!opened.repo_changed());
        assert!(ui.shows("  1"), "{path} should have a code gutter");
        let viewer = ui.app.code_dialog.as_mut().expect("file dialog");
        let _ = viewer.update(code_view::Message::SelectAll);
        assert!(
            matches!(viewer.update(code_view::Message::Copy).output,
                Some(code_view::Output::Copy(text)) if text.contains(line)),
            "{path} in {group:?} should contain {line:?}"
        );
        let split = ui.click("side by side").await;
        assert!(
            split.screen_changed,
            "comparison should open for {path} in {group:?}"
        );
        assert!(!split.repo_changed());
        let _ = ui
            .send(Message::CodeDialog(code_view::Message::Close))
            .await;
    }
}

#[tokio::test]
async fn inline_file_changes_copy_both_versions_and_their_markers() {
    let mut ui = a_txt_shown().await;
    ui.watch_repo();
    let opened = ui.click("⛶").await;
    assert!(!opened.repo_changed());
    let labels = ui.targets();
    let marker = labels
        .iter()
        .find(|t| {
            t.label == "−"
                && labels.iter().any(|number| {
                    number.label == "  3"
                        && number.at.x < t.at.x
                        && (number.at.y - t.at.y).abs() < 2.0
                })
        })
        .expect("removed line 3 has a marker in its gutter");
    let added = labels
        .iter()
        .find(|t| t.label == "+" && (t.at.x - marker.at.x).abs() < 1.0 && t.at.y > marker.at.y)
        .expect("added line marker");
    assert!(ui.shows("  4"), "unchanged lines are included");
    let start = Point::new(marker.at.x - ui.app.tokens.char_width() / 3.0, marker.at.y);
    let end = Point::new(added.at.x + ui.app.tokens.cols(20), added.at.y);
    let _ = ui.drag(start, end).await;
    let viewer = ui.app.code_dialog.as_mut().expect("file dialog");
    assert!(matches!(
        viewer.update(code_view::Message::Copy).output,
        Some(code_view::Output::Copy(text)) if text == "-three\n+changed"
    ));
    let _ = viewer.update(code_view::Message::SelectAll);
    assert!(matches!(
        viewer.update(code_view::Message::Copy).output,
        Some(code_view::Output::Copy(text)) if text == "one\ntwo\n-three\n+changed\nfour\n"
    ));
}

#[tokio::test]
async fn file_find_searches_removed_text_and_both_comparison_panes() {
    let mut ui = a_txt_shown().await;
    ui.watch_repo();
    let _ = ui.click("⛶").await;
    let clicked = ui.click("⌕").await;
    assert!(!clicked.messages.is_empty(), "the icon opens the find bar");
    let press = |key: keyboard::Key, code, modifiers| {
        global_event(
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Code(code),
                modifiers,
                text: None,
                location: keyboard::Location::Standard,
                repeat: false,
            }),
            event::Status::Ignored,
            window::Id::unique(),
        )
        .expect("file search key")
    };
    use keyboard::Modifiers as Mods;
    use keyboard::key::{Code, Key, Named};
    let open = || press(Key::Character("ㄹ".into()), Code::KeyF, Mods::COMMAND);
    let escape = || press(Key::Named(Named::Escape), Code::Escape, Mods::empty());
    let next = || press(Key::Named(Named::Enter), Code::Enter, Mods::empty());
    let previous = || press(Key::Named(Named::Enter), Code::Enter, Mods::SHIFT);
    let command_next = || press(Key::Character("ㅎ".into()), Code::KeyG, Mods::COMMAND);
    let opened = ui.send(open()).await;
    assert!(
        ui.app
            .code_dialog
            .as_ref()
            .is_some_and(code_view::State::find_is_open)
    );
    assert_eq!(opened.widget_ops, 2);
    {
        let mut sim = ui.simulator();
        let field_id = iced::advanced::widget::Id::from(code_view::Place::Window.find_field());
        let field = sim
            .find(move |candidate: Candidate<'_>| match candidate {
                Candidate::TextInput { id, bounds, .. } if id == Some(&field_id) => Some(bounds),
                _ => None,
            })
            .expect("search input");
        let filename = sim
            .find(move |candidate: Candidate<'_>| match candidate {
                Candidate::Text {
                    content: "a.txt",
                    bounds,
                    ..
                } if (bounds.x - field.x).abs() < 1.0 => Some(bounds),
                _ => None,
            })
            .expect("filename in the file viewer");
        assert!(field.y >= filename.y + filename.height);
        assert!(
            field.width > WINDOW.width * 0.5,
            "{} of {}",
            field.width,
            WINDOW.width
        );
    }
    let find = |query: &str| Message::CodeDialog(code_view::Message::FindQuery(query.into()));
    let removed = ui.send(find("THREE")).await;
    assert!(ui.shows("1 of 1"));
    assert_eq!(removed.widget_ops, 1);
    let _ = ui.send(find("ONE")).await;
    assert!(ui.shows("1 of 1"));

    let split = ui.click("side by side").await;
    assert!(!split.repo_changed());
    assert!(ui.shows("1 of 2"));
    let _ = ui.send(previous()).await;
    assert!(ui.shows("2 of 2"));
    let _ = ui.send(next()).await;
    assert!(ui.shows("1 of 2"));
    let _ = ui.send(command_next()).await;
    assert!(ui.shows("2 of 2"));
    let _ = ui.send(find("changed")).await;
    assert!(ui.shows("1 of 1"));
    let _ = ui.send(find("THREE")).await;
    assert!(ui.shows("1 of 1"));
    let _ = ui.send(find("absent")).await;
    assert!(ui.shows("0 of 0"));

    let _ = ui.send(escape()).await;
    assert!(ui.app.code_dialog.is_some());
    assert!(!ui.shows("0 of 0"));
    let _ = ui.send(open()).await;
    assert!(ui.shows("0 of 0"), "a reopened search keeps its query");
    let _ = ui.send(escape()).await;
    let _ = ui.send(escape()).await;
    assert!(ui.app.code_dialog.is_none());
}

#[tokio::test]
async fn full_file_comparison_draws_change_blocks_in_both_layouts() {
    use crate::theme::style;
    use gf_core::model::LineKind;

    let mut ui = working_tree(
        Ui::open_with(|repo| {
            repo.write("a.txt", "setting = old value;\n");
            repo.commit_all("record a setting");
            repo.write("a.txt", "setting = new option;\n");
        })
        .await,
    )
    .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "a.txt".into(),
            changes::Group::Unstaged,
        )))
        .await;
    let _ = ui.click("⛶").await;
    assert!(ui.shows("DIFF VIEW"));
    ui.app.set_theme("modern-light");
    ui.settle();

    let check = |ui: &Ui, layout: &str| {
        let (size, pixels) = ui.simulator().pixels(&ui.app.theme());
        if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir).expect("shot dir");
            let name = format!("file-changes-{layout}-{}x{}.rgba", size.width, size.height);
            std::fs::write(dir.join(name), &pixels).expect("save file changes shot");
        }
        let t = &ui.app.tokens;
        for kind in [LineKind::Removed, LineKind::Added] {
            for color in [
                style::diff_line_color(t, kind),
                style::diff_block_color(t, kind),
            ] {
                let color = color.expect("change color").into_rgba8();
                let matching = pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 1))
                    .take(20)
                    .count();
                assert_eq!(matching, 20, "{layout}: missing {kind:?} fill {color:?}");
            }
        }
    };
    check(&ui, "inline");
    let _ = ui
        .send(Message::CodeDialog(code_view::Message::SetSplit(true)))
        .await;
    assert!(ui.shows("Index"));
    check(&ui, "split");
}

#[tokio::test]
async fn side_by_side_aligns_replacements_and_copies_the_selected_side() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            r.write("a.txt", "one\ntwo\nreplacement\ninserted\nfour\n");
        })
        .await,
    )
    .await;
    ui.watch_repo();
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "a.txt".into(),
            changes::Group::Unstaged,
        )))
        .await;
    let _ = ui.click("⛶").await;
    let initial_close = code_close_target(&ui).at.x;
    let _ = ui.click("side by side").await;
    assert!((code_close_target(&ui).at.x - initial_close).abs() < 1.0);
    // The key goes back and forth.
    for split in [false, true] {
        let key = crate::nav::Nav::plain(crate::nav::Key::Char('s'));
        let _ = ui
            .send(Message::KeyInput(super::focus::KeyInput {
                shortcut: None,
                menu: None,
                nav: Some(key),
                chord: None,
            }))
            .await;
        let viewer = ui.app.code_dialog.as_ref().expect("file dialog");
        let other = viewer.other_layout();
        assert!(matches!(other, Some(code_view::Message::SetSplit(to)) if to != split));
    }

    let find_line = |label, pane| {
        // The leftmost: a button behind the dialog can stand over a line.
        ui.targets().into_iter().filter(|t| {
            t.label == label && ui.press(t.at, mouse::Button::Left).iter().any(|m| {
                matches!(m, Message::CodeDialog(code_view::Message::Pressed(side, ..)) if *side == pane)
            })
        }).min_by(|a, b| a.at.x.total_cmp(&b.at.x)).expect("numbered line in comparison pane")
    };
    let before = find_line("  4", code_view::Pane::Before);
    let after = find_line("  5", code_view::Pane::After);
    let removed = find_line("−", code_view::Pane::Before);
    let added = find_line("+", code_view::Pane::After);
    assert!((before.at.y - after.at.y).abs() < 1.0);
    let center = WINDOW.width / 2.0;
    let gutter = ui.app.tokens.cols(6);
    assert!((center - gutter..center).contains(&before.at.x));
    assert!((center..center + gutter).contains(&after.at.x));
    for (target, expected) in [
        (before, "one\ntwo\nthree\nfour\n"),
        (after, "one\ntwo\nreplacement\ninserted\nfour\n"),
    ] {
        let clicked = ui.click_at(&target, mouse::Button::Left).await;
        assert!(!clicked.repo_changed());
        let viewer = ui.app.code_dialog.as_mut().expect("file dialog");
        let _ = viewer.update(code_view::Message::SelectAll);
        assert!(matches!(viewer.update(code_view::Message::Copy).output,
            Some(code_view::Output::Copy(text)) if text == expected));
    }
    for (marker, expected) in [(removed, "three"), (added, "replacement")] {
        let from = Point::new(marker.at.x - ui.app.tokens.char_width() / 3.0, marker.at.y);
        let to = Point::new(marker.at.x + ui.app.tokens.cols(20), marker.at.y);
        let _ = ui.drag(from, to).await;
        let viewer = ui.app.code_dialog.as_mut().expect("file dialog");
        assert!(matches!(viewer.update(code_view::Message::Copy).output,
            Some(code_view::Output::Copy(text)) if text == expected));
    }
    assert!(ui.click("inline").await.screen_changed);
    assert!((code_close_target(&ui).at.x - initial_close).abs() < 1.0);
}

fn syncing() -> crate::features::toolbar::Sync {
    crate::features::toolbar::Sync {
        label: "fetch all remotes".into(),
        progress: Some(gf_git::Progress {
            phase: "Receiving objects".into(),
            remote: false,
            percent: 45,
            current: 123_456,
            total: 274_346,
        }),
    }
}

/// The toolbar keeps its height at any width: a long progress text is cut
/// instead of wrapping or pushing cancel out of the window.
#[tokio::test]
async fn a_narrow_toolbar_stays_one_line_and_keeps_cancel() {
    let mut ui = Ui::open().await;
    let at = |ui: &Ui, label: &str| {
        let shown = ui.targets().into_iter().find(|t| t.label.contains(label));
        shown.unwrap_or_else(|| panic!("no {label}")).at
    };
    let below = at(&ui, "HISTORY").y;
    let dir = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from);
    for width in [1280.0, 860.0, 680.0, 600.0, 480.0] {
        ui.resize(width).await;
        for sync in [None, Some((syncing(), gf_git::CancellationToken::new()))] {
            let busy = sync.is_some();
            ui.app.sync = sync;
            assert!((at(&ui, "HISTORY").y - below).abs() < 0.5, "{width} {busy}");
            assert!(!busy || at(&ui, "cancel").x < width, "{width}");
            if let Some(dir) = &dir {
                std::fs::create_dir_all(dir).expect("shot directory");
                ui.shoot(dir, &format!("narrow-toolbar-{busy}"));
            }
        }
        ui.app.sync = None;
    }
}

/// What History lists shares a line with its title and controls: a long
/// name is cut, and neither the controls nor the commits move.
#[tokio::test]
async fn a_long_history_scope_is_cut_and_moves_nothing() {
    let name = format!("wip/{}", "long-branch-name-".repeat(5));
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["branch", &name]);
    })
    .await;
    let at = |ui: &Ui, label: &str| {
        let mut shown = ui.targets().into_iter().filter(|t| t.label.contains(label));
        shown.next().unwrap_or_else(|| panic!("no {label}")).at
    };
    let dir = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from);
    let commits = at(&ui, "first").y;
    assert!(!ui.shows("showing:"), "the ticked box says all branches");
    let _ = ui.click("long-branch-name").await;
    for width in [1280.0, 900.0, 760.0] {
        ui.resize(width).await;
        let title = at(&ui, "─ HISTORY (");
        for part in ["showing: ", "[ back to all ]", "[ Find"] {
            let part_at = at(&ui, part);
            assert!((part_at.y - title.y).abs() < 6.0, "{width}: {part}");
            assert!(part_at.x < width, "{width}: {part}");
        }
        let scope = ui
            .targets()
            .into_iter()
            .find(|t| t.label.contains("showing: "));
        let cut = scope.expect("the scope").label.ends_with('…');
        assert!(cut || width > 1000.0, "{width}: cut");
        assert!((at(&ui, "first").y - commits).abs() < 2.0, "{width}");
        if let Some(dir) = &dir {
            std::fs::create_dir_all(dir).expect("shot directory");
            for theme in ["studio-dark", "dark"] {
                ui.app.set_theme(theme);
                ui.shoot(dir, &format!("history-scope-{theme}"));
            }
        }
    }
}

/// A long clone text or result is cut: the controls at the end of the
/// status line, refresh above all, never move.
#[tokio::test]
async fn long_activity_never_pushes_refresh_off_the_status_line() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["checkout", "-qb", "topic/a-rather-long-branch-name-here"]);
    })
    .await;
    let refresh = |ui: &Ui| {
        let shown = ui.targets().into_iter().find(|t| t.label == "↻");
        shown.expect("refresh").at
    };
    let dir = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from);
    for width in [1280.0, 900.0, 700.0, 480.0] {
        ui.resize(width).await;
        ui.settle();
        let idle = refresh(&ui);
        assert!(idle.x < width);

        let mut clone = crate::app::clone::Cloning::new(
            "clone a-repository-with-a-very-long-name".into(),
            gf_git::CancellationToken::new(),
        );
        clone.progress = syncing().progress;
        ui.app.cloning = Some(clone);
        let at = refresh(&ui);
        assert!(
            (at.x - idle.x).abs() < 0.5 && (at.y - idle.y).abs() < 2.0,
            "{width}: {idle:?} -> {at:?}"
        );
        assert!(ui.shows("cancel"), "{width}");
        if let Some(dir) = &dir {
            std::fs::create_dir_all(dir).expect("shot directory");
            ui.shoot(dir, "narrow-status-clone");
        }
        ui.app.cloning = None;

        ui.app.flash(NoteKind::Info, "a long result ".repeat(20));
        let at = refresh(&ui);
        assert!((at.x - idle.x).abs() < 0.5, "{width}: {idle:?} -> {at:?}");
    }
    let _ = ui.click("↻").await;
    assert!(ui.flash().contains("refreshed"));
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_find_in_files`: the
/// window in the terminal and the modern look.
#[tokio::test]
async fn shots_of_find_in_files() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot directory");
    let mut ui = Ui::open_with(|repo| {
        repo.write(
            "src/needle.rs",
            "fn main() {\n\tlet needle = find_needle();\n}\n\nfn find_needle() -> u32 { 42 }\n",
        );
        repo.write(
            "web/app.min.js",
            &format!("{}needle{}\n", "var a=1;".repeat(60), ";b=2".repeat(80)),
        );
    })
    .await;
    ui.app.set_theme("dark");
    let _ = ui.send(Message::Key(Shortcut::FindInFiles)).await;
    let _ = ui
        .send(Message::FindInFiles(
            crate::features::find_in_files::Message::Query("needle".into()),
        ))
        .await;
    ui.settle();
    ui.shoot(&dir, "find-in-files-dark");
    ui.app.set_theme("modern-light");
    ui.settle();
    ui.shoot(&dir, "find-in-files-modern-light");
    ui.app.set_theme("studio-light");
    ui.settle();
    ui.shoot(&dir, "find-in-files-studio-light");
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_editing_a_file`
#[tokio::test]
async fn shots_of_editing_a_file() {
    use crate::features::code_view::{EditMessage, Message as Code};
    use iced::widget::text_editor::{Action, Edit};
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot directory");
    let source: String = (0..80)
        .map(|i| format!("/// Number {i}, 숫자.\nfn needle_{i}() -> u32 {{\n\tlet a = {i};\n    a + 1\n}}\n\n"))
        .collect();
    let mut ui = Ui::open_with(|repo| {
        repo.write("src/lib.rs", &source);
    })
    .await;
    let task = ui
        .app
        .open_code_view("src/lib.rs".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(task).await;
    ui.app.set_theme("studio-light");
    ui.settle();
    ui.shoot(&dir, "edit-before");
    let _ = ui.send(Message::CodeDialog(Code::StartEdit)).await;
    let act = |action| Message::CodeDialog(Code::Edit(EditMessage::Act(action)));
    for _ in 0..3 {
        let _ = ui.send(act(Action::Edit(Edit::Enter))).await;
    }
    let _ = ui.send(Message::CodeDialog(Code::FindOpen)).await;
    let _ = ui
        .send(Message::CodeDialog(Code::FindQuery("needle".into())))
        .await;
    for theme in ["studio-light", "studio-dark", "dark", "modern-light"] {
        ui.app.set_theme(theme);
        ui.settle();
        ui.shoot(&dir, &format!("edit-{theme}"));
    }
    std::fs::write(ui.app.tabs[0].repo.cwd().join("src/lib.rs"), "x").expect("write");
    let _ = ui
        .send(Message::CodeDialog(Code::Edit(EditMessage::Save)))
        .await;
    ui.settle();
    ui.shoot(&dir, "edit-refused");
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_history_search`: before
/// typing, both sections cut, and commits only.
#[tokio::test]
async fn shots_of_history_search() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot directory");
    let mut ui = Ui::open_with(|repo| {
        for i in 0..8 {
            repo.write(format!("src/auth/{i}/login_form.rs"), "x\n");
        }
        repo.write(
            format!("{}login.rs", "a_rather_long_folder_name/".repeat(8)),
            "x\n",
        );
        repo.commit_all("Add the login forms");
        for i in 0..14 {
            repo.git(&[
                "commit",
                "--allow-empty",
                "-m",
                &format!("Fix login redirect {i}"),
            ]);
        }
        repo.git(&[
            "commit",
            "--allow-empty",
            "-m",
            "Refactor session",
            "-m",
            "The login token was kept after signing out.",
        ]);
    })
    .await;
    let _ = ui.click("Find in history ⌘F").await;
    for (name, query) in [
        ("empty", ""),
        ("both", "login"),
        ("commits", "redirect 1"),
        ("long-path", "login.rs"),
        ("none", "zzzz"),
    ] {
        let _ = ui.send(search_query(query)).await;
        for theme in ["dark", "studio-light"] {
            ui.app.set_theme(theme);
            ui.settle();
            ui.shoot(&dir, &format!("history-search-{name}-{theme}"));
        }
    }
    ui.resize(640.0).await;
    let _ = ui.send(search_query("login")).await;
    ui.settle();
    ui.shoot(&dir, "history-search-narrow");
}

/// `GF_SHOT_DIR=<dir> cargo test -p gf-app shots_of_blame_in_the_file_viewer`
#[tokio::test]
async fn shots_of_blame_in_the_file_viewer() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot directory");
    let mut ui = Ui::open_with(|repo| {
        repo.write("src/lib.rs", "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n");
        repo.commit_all("Add add");
        repo.write(
            "src/lib.rs",
            "pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n\npub fn twice(a: u32) -> u32 {\n    add(a, a)\n}\n",
        );
        repo.commit_all("Add twice");
        repo.write(
            "src/lib.rs",
            "pub fn add(a: u32, b: u32) -> u32 {\n    a.saturating_add(b)\n}\n\npub fn twice(a: u32) -> u32 {\n    add(a, a)\n}\n",
        );
    })
    .await;
    let task = ui
        .app
        .open_code_view("src/lib.rs".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(task).await;
    let _ = ui
        .send(Message::CodeDialog(
            crate::features::code_view::Message::ToggleBlame,
        ))
        .await;
    ui.settle();
    ui.shoot(&dir, "blame-in-viewer-dark");
    ui.app.set_theme("modern-light");
    ui.settle();
    ui.shoot(&dir, "blame-in-viewer-modern-light");
    ui.app.set_theme("studio-light");
    ui.settle();
    ui.shoot(&dir, "blame-in-viewer-studio-light");
}

#[tokio::test]
async fn a_clean_working_tree_disables_stash() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "-q", "--hard"]);
        r.git(&["clean", "-qfd"]);
    })
    .await;
    let stash = ui
        .targets()
        .into_iter()
        .find(|t| t.label == "[ ≡ stash ]")
        .expect("stash button");
    assert!(ui.press(stash.at, mouse::Button::Left).is_empty());
    let _ = ui.send(Message::Toolbar(toolbar::Message::Stash)).await;
    assert!(ui.app.dialog.is_none());
    assert!(ui.flash().contains("nothing to stash"));
}

/// The text of the open dialog's field `i`.
fn field_text(ui: &Ui, i: usize) -> String {
    let dialog = ui.app.dialog.as_ref().expect("dialog");
    dialog.fields[i].value.clone()
}

/// Clicks into the dialog field labelled `label` (not on its ▾).
async fn click_field(ui: &mut Ui, label: &str) {
    ui.settle();
    let mut at = ui
        .targets()
        .into_iter()
        // The terminal look draws a line around it.
        .find(|t| t.label.contains(label))
        .expect("the field's label");
    at.at.y += ui.app.tokens.font_size * 2.0;
    let _ = ui.click_at(&at, mouse::Button::Left).await;
}

#[tokio::test]
async fn new_branch_defaults_to_head_and_can_use_the_selected_ref() {
    let mut ui = Ui::open().await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/heads/feature".into()),
        )))
        .await;
    for (name, action, pick, start) in [
        ("from-head", sidebar::Action::NewBranch, None, "HEAD"),
        (
            "from-feature",
            sidebar::Action::NewBranch,
            Some("feature"),
            "feature",
        ),
        ("from-menu", sidebar::Action::BranchHere, None, "feature"),
    ] {
        let _ = ui
            .send(Message::Sidebar(sidebar::Message::Act(action)))
            .await;
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, name.into())))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
        if let Some(pick) = pick {
            let pick = dialog::Message::Suggest(1, pick.into());
            let _ = ui.send(Message::Dialog(pick)).await;
        }
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        let repo = &ui.fixture.repo;
        assert_eq!(
            repo.git(&["rev-parse", name]),
            repo.git(&["rev-parse", start])
        );
    }
}

#[tokio::test]
async fn a_new_branch_starts_at_a_branch_picked_from_the_list() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["branch", "other", "HEAD~1"]);
    })
    .await;
    let act = Message::Sidebar(sidebar::Message::Act(sidebar::Action::NewBranch));
    let _ = ui.send(act.clone()).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "next".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
    assert_eq!(field_text(&ui, 1), "main (HEAD)");
    click_field(&mut ui, "start at").await;
    let open = ui.app.dialog.as_ref().expect("dialog").open_field();
    assert_eq!(open, Some(1), "a click drops the list down");
    assert!(ui.shows("origin/feature"), "all of it, not what matches");
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(1, "gone".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.shows("⚠ no branch gone to start at"));
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(1, String::new())))
        .await;
    let pick = dialog::Message::Suggest(1, "other".into());
    let _ = ui.send(Message::Dialog(pick)).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none());
    let git = &ui.fixture.repo;
    let at = |rev: &str| git.git(&["rev-parse", rev]);
    assert_eq!(at("next"), at("other"));
}

#[tokio::test]
async fn a_new_branch_takes_a_remote_ones_name_only_when_it_starts_there() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    })
    .await;
    for (from, action, name, start) in [
        (
            "topic",
            sidebar::Action::BranchHere,
            "topic",
            "origin/topic",
        ),
        ("topic", sidebar::Action::NewBranch, "", "main (HEAD)"),
        // There is a local one already.
        ("feature", sidebar::Action::BranchHere, "", "origin/feature"),
    ] {
        let of = sidebar::Selection::Ref(format!("refs/remotes/origin/{from}"));
        for m in [sidebar::Message::Select(of), sidebar::Message::Act(action)] {
            let _ = ui.send(Message::Sidebar(m)).await;
        }
        assert_eq!(field_text(&ui, 0), name, "{from} {action:?}");
        assert_eq!(field_text(&ui, 1), start, "{from} {action:?}");
        let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    }
    // A name that is taken is refused with the dialog still open.
    let act = sidebar::Message::Act(sidebar::Action::NewBranch);
    let _ = ui.send(Message::Sidebar(act)).await;
    let taken = dialog::Message::Field(0, "feature".into());
    let _ = ui.send(Message::Dialog(taken)).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.shows("⚠ branch feature already exists"));
}

#[tokio::test]
async fn a_long_list_of_starts_scrolls_with_the_wheel_and_the_keys() {
    let mut ui = Ui::open_with(|r| {
        for i in 10..40 {
            r.git(&["branch", &format!("b{i}")]);
        }
    })
    .await;
    ui.scrolls = true;
    let _ = ui.app.new_branch_dialog(None, false);
    click_field(&mut ui, "start at").await;
    ui.settle();
    // (The refs panel behind has the same names, but not at this place.)
    let first = |ui: &Ui| {
        let head = ui.targets().into_iter().find(|t| t.label == "main (HEAD)");
        head.map(|t| t.at)
    };
    let top = first(&ui).expect("the list starts at HEAD");
    let messages: Vec<_> = {
        let mut sim = ui.simulator();
        sim.point_at(Point::new(top.x, top.y + 30.0));
        sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -200.0 },
        })]);
        sim.into_messages().collect()
    };
    let scrolled = |m: &Message| matches!(m, Message::Dialog(dialog::Message::SuggestScrolled(1, p)) if p.offset > 100.0);
    assert!(messages.iter().any(scrolled), "{messages:?}");
    let _ = ui.run(messages, true).await;
    assert!(first(&ui).is_none(), "scrolled past HEAD");
    let open = |ui: &Ui| ui.app.dialog.as_ref().expect("dialog").open_field();
    assert_eq!(open(&ui), Some(1), "scrolling keeps the list open");
    // What the wheel brought into view is picked by a click on it.
    let row = Target {
        label: String::new(),
        at: Point::new(top.x, top.y + 30.0),
    };
    ui.click_into(&row).await;
    let picked = field_text(&ui, 1);
    assert!(picked.starts_with('b'), "{picked}");
    let number: usize = picked[1..].parse().expect("one of the branches");
    assert!(number > 15, "{picked} was out of view before");
    assert_eq!(open(&ui), None);

    // Opened again it is at the branch picked; ↑ goes back up to HEAD.
    let _ = ui.send(Message::Dialog(dialog::Message::DropDown(1))).await;
    ui.settle();
    assert!(first(&ui).is_none(), "at the branch picked");
    // b10 is right under HEAD.
    for _ in 0..number - 9 {
        let up = dialog::Message::SuggestMove(-1);
        let _ = ui.send(Message::Dialog(up)).await;
    }
    ui.settle();
    assert!(first(&ui).is_some(), "the keys scroll it");
}

/// A trackpad sends a gesture as many small steps in pixels, some of them
/// a little sideways, several between two frames.
#[tokio::test]
async fn a_long_list_of_starts_scrolls_with_a_trackpad() {
    let mut ui = Ui::open_with(|r| {
        for i in 10..40 {
            r.git(&["branch", &format!("b{i}")]);
        }
    })
    .await;
    ui.scrolls = true;
    let _ = ui.app.new_branch_dialog(None, false);
    click_field(&mut ui, "start at").await;
    let head = ui.targets().into_iter().find(|t| t.label == "main (HEAD)");
    let at = head.expect("the list starts at HEAD").at;
    let mut offsets = Vec::new();
    for frame in 0..20_u8 {
        let messages: Vec<_> = {
            let mut sim = ui.simulator();
            sim.point_at(Point::new(at.x, at.y + 30.0));
            let step = |x| {
                let delta = mouse::ScrollDelta::Pixels { x, y: -3.0 };
                iced::Event::Mouse(mouse::Event::WheelScrolled { delta })
            };
            sim.simulate([step(0.0), step(f32::from(frame % 3) - 1.0)]);
            sim.redraw();
            sim.into_messages().collect()
        };
        for m in &messages {
            if let Message::Dialog(dialog::Message::SuggestScrolled(1, p)) = m {
                offsets.push(p.offset);
            }
        }
        let _ = ui.run(messages, true).await;
    }
    assert_eq!(offsets.last(), Some(&120.0), "{offsets:?}");
    assert!(offsets.is_sorted(), "never back: {offsets:?}");
}

/// Sends one mouse event at `at`, then draws the window again, as the
/// running app does between a press and what follows it.
async fn mouse_at(ui: &mut Ui, at: Point, event: mouse::Event) {
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([iced::Event::Mouse(event)]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, true).await;
}

#[tokio::test]
async fn a_click_that_slips_a_little_still_selects_the_whole_start() {
    let mut ui = Ui::open().await;
    ui.moves_focus = true;
    let _ = ui.app.new_branch_dialog(None, false);
    ui.settle();
    let mut shown = ui.targets().into_iter();
    let label = shown.find(|t| t.label.contains("start at"));
    let mut from = label.expect("the field's label").at;
    from.y += ui.app.tokens.font_size * 2.0;
    let left = mouse::Button::Left;
    let open = |ui: &Ui| ui.app.dialog.as_ref().expect("dialog").open_field();
    // Dragged on purpose: it selects text, and nothing drops down over it.
    for (by, opens) in [(30.0, None), (2.0, Some(1))] {
        let to = Point::new(from.x + by, from.y);
        let moved = |position| mouse::Event::CursorMoved { position };
        mouse_at(&mut ui, from, moved(from)).await;
        mouse_at(&mut ui, from, mouse::Event::ButtonPressed(left)).await;
        mouse_at(&mut ui, to, moved(to)).await;
        mouse_at(&mut ui, to, mouse::Event::ButtonReleased(left)).await;
        assert_eq!(open(&ui), opens, "moved by {by}");
        // On its way to the list.
        let on = Point::new(to.x, to.y + 3.0);
        mouse_at(&mut ui, on, moved(on)).await;
    }
    ui.type_in("feature").await;
    assert_eq!(field_text(&ui, 1), "feature", "typed over all of it");
}

#[tokio::test]
async fn the_keys_stay_in_view_in_a_list_a_small_window_cuts() {
    let mut ui = Ui::open_with(|r| {
        for i in 10..40 {
            r.git(&["branch", &format!("b{i}")]);
        }
    })
    .await;
    ui.scrolls = true;
    ui.window.height = 320.0;
    let _ = ui.send(Message::WindowSize(ui.window)).await;
    let _ = ui.app.new_branch_dialog(None, false);
    click_field(&mut ui, "start at").await;
    ui.settle();
    let rows = |ui: &Ui| {
        let shown = ui.targets().into_iter();
        // The list is over the dialog, right of the refs panel's names.
        let in_list = shown.filter(|t| t.at.x > 300.0 && t.label.starts_with('b'));
        in_list.map(|t| t.label).collect::<Vec<_>>()
    };
    assert!(rows(&ui).len() < 7, "the window cuts it: {:?}", rows(&ui));
    for i in 10..20 {
        let down = dialog::Message::SuggestMove(1);
        let _ = ui.send(Message::Dialog(down)).await;
        let rows = rows(&ui);
        assert!(rows.contains(&format!("b{i}")), "b{i} in {rows:?}");
    }
}

#[tokio::test]
async fn a_remote_branch_named_like_a_local_one_is_started_at_itself() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["branch", "origin/dup", "HEAD"]);
        r.git(&["update-ref", "refs/remotes/origin/dup", "HEAD~1"]);
    })
    .await;
    let full = "refs/remotes/origin/dup";
    let _ = ui.app.new_branch_dialog(Some(full.into()), true);
    assert_eq!(field_text(&ui, 1), "remotes/origin/dup");
    for m in [
        dialog::Message::Field(0, "from-remote".into()),
        dialog::Message::Check(0),
        dialog::Message::Submit,
    ] {
        let _ = ui.send(Message::Dialog(m)).await;
    }
    let _ = ui.app.new_branch_dialog(None, false);
    for m in [
        dialog::Message::Field(0, "from-local".into()),
        dialog::Message::Suggest(1, "origin/dup".into()),
        dialog::Message::Check(0),
        dialog::Message::Submit,
    ] {
        let _ = ui.send(Message::Dialog(m)).await;
    }
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Worktree(full.into())))
        .await;
    for m in [
        dialog::Message::Field(0, "in-tree".into()),
        dialog::Message::Submit,
    ] {
        let _ = ui.send(Message::Dialog(m)).await;
    }
    let at = |rev: &str| ui.fixture.repo.git(&["rev-parse", rev]);
    assert_eq!(at("from-remote"), at("HEAD~1"));
    assert_eq!(at("from-local"), at("HEAD"));
    assert_eq!(at("in-tree"), at("HEAD~1"));
}

#[tokio::test]
async fn a_new_branch_at_a_commit_can_start_at_a_branch_instead() {
    let mut ui = Ui::open().await;
    let commit = ui.fixture.repo.git(&["rev-parse", "HEAD~1"]);
    let commit = commit.trim().to_owned();
    for (name, pick, start) in [
        ("at-commit", None, "HEAD~1"),
        ("at-head", Some("main (HEAD)"), "HEAD"),
        ("at-branch", Some("feature"), "feature"),
    ] {
        let _ = ui.app.new_branch_dialog(Some(commit.clone()), true);
        ui.settle();
        assert_eq!(field_text(&ui, 1), format!("commit {}", &commit[..7]));
        for m in [
            dialog::Message::Field(0, name.into()),
            dialog::Message::Check(0),
        ] {
            let _ = ui.send(Message::Dialog(m)).await;
        }
        if let Some(pick) = pick {
            let pick = dialog::Message::Suggest(1, pick.into());
            let _ = ui.send(Message::Dialog(pick)).await;
        }
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        let repo = &ui.fixture.repo;
        assert_eq!(
            repo.git(&["rev-parse", name]),
            repo.git(&["rev-parse", start]),
            "{name}"
        );
    }
}

#[tokio::test]
async fn remote_checkout_selects_the_current_tracking_branch_without_switching() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["branch", "-m", "work/main"]);
    })
    .await;
    ui.watch_repo();
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Toggle(
            sidebar::Section::Branches,
        )))
        .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Toggle(
            sidebar::Section::Remotes,
        )))
        .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Filter(
            "origin/main".into(),
        )))
        .await;
    let _ = ui.click("main").await;
    let fx = ui
        .send(Message::Sidebar(sidebar::Message::Act(
            sidebar::Action::Checkout,
        )))
        .await;

    assert!(!fx.repo_changed());
    assert!(ui.app.dialog.is_none());
    assert_eq!(
        ui.app.active_tab().expect("tab").history.revision(),
        Some("refs/heads/work/main")
    );
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "work/main"
    );
    assert!(ui.targets().iter().any(|t| t.label == "main"));
}

#[tokio::test]
async fn remote_checkout_offers_the_tab_of_a_linked_worktree_holding_the_branch() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let path = folder.path().join("linked");
    let mut ui = Ui::open_with(|repo| {
        repo.git(&[
            "worktree",
            "add",
            "-q",
            path.to_str().expect("path"),
            "feature",
        ]);
    })
    .await;
    ui.watch_repo();
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/remotes/origin/feature".into()),
        )))
        .await;
    let fx = ui
        .send(Message::Sidebar(sidebar::Message::Act(
            sidebar::Action::Checkout,
        )))
        .await;

    assert!(!fx.repo_changed());
    let dialog = ui.app.dialog.as_ref().expect("asks about the worktree tab");
    assert_eq!(dialog.title, "Branch in another worktree");
    assert!(
        matches!(&dialog.purpose, Purpose::OpenWorktreeTab(p) if p.ends_with("linked")),
        "{:?}",
        dialog.purpose
    );
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "main"
    );
}

#[tokio::test]
async fn remote_checkout_switches_to_an_existing_tracking_branch() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
    })
    .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/remotes/origin/feature".into()),
        )))
        .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Act(
            sidebar::Action::Checkout,
        )))
        .await;

    assert!(ui.app.dialog.is_none());
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "feature"
    );
}

/// A linked worktree on `work`, made from `feature`, open in the
/// active tab (the fixture's main tree stays on `main`).
async fn linked_from_feature(folder: &std::path::Path) -> Ui {
    let path = folder.join("linked");
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["branch", "other"]);
        repo.git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "work",
            path.to_str().expect("path"),
            "feature",
        ]);
    })
    .await;
    let _ = ui.send(Message::Open(path)).await;
    assert!(ui.app.active_tab().expect("tab").repo.is_linked_worktree());
    ui
}

/// The first tab has this project's name, and right after it a branch that
/// starts with `head`.
fn first_tab_reads(ui: &Ui, project: &str, head: &str) -> bool {
    let name = format!("1:{project}");
    let targets = ui.targets();
    targets
        .windows(2)
        .any(|pair| pair[0].label == name && pair[1].label.starts_with(head))
}

#[tokio::test]
async fn a_linked_worktree_looks_at_its_base_detached_instead_of_taking_it() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let mut ui = linked_from_feature(folder.path()).await;
    let project = ui.app.tabs[0].name();
    assert!(first_tab_reads(&ui, &project, "⎇ work"));
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/heads/feature".into()),
        )))
        .await;
    let _ = ui.send(selected_checkout()).await;
    let dialog = ui.app.dialog.as_ref().expect("asks about the base");
    assert_eq!(dialog.title, "Switch to the base branch");
    assert!(matches!(
        &dialog.purpose,
        Purpose::LinkedBase { main: Some(_), .. }
    ));

    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let linked = folder.path().join("linked");
    let head = |args: &[&str]| {
        let mut all = vec!["-C", linked.to_str().expect("path")];
        all.extend_from_slice(args);
        ui.fixture.repo.git(&all).trim().to_owned()
    };
    assert_eq!(head(&["branch", "--show-current"]), "", "detached");
    assert_eq!(
        head(&["rev-parse", "HEAD"]),
        head(&["rev-parse", "feature"])
    );
    assert!(first_tab_reads(&ui, &project, "⎇ HEAD@"));
    // `feature` stays free for the main tree.
    let _ = ui.fixture.repo.git(&["switch", "-q", "feature"]);
}

#[tokio::test]
async fn a_linked_worktree_can_open_the_main_tree_instead_of_its_base() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let mut ui = linked_from_feature(folder.path()).await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/heads/feature".into()),
        )))
        .await;
    let _ = ui.send(selected_checkout()).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(!tab.repo.is_linked_worktree(), "the main worktree's tab");
    assert_eq!(
        ui.fixture
            .repo
            .git(&[
                "-C",
                folder.path().join("linked").to_str().expect("path"),
                "branch",
                "--show-current"
            ])
            .trim(),
        "work"
    );
}

fn linked_branch(ui: &Ui, folder: &std::path::Path) -> String {
    let linked = folder.join("linked");
    let args = [
        "-C",
        linked.to_str().expect("path"),
        "branch",
        "--show-current",
    ];
    ui.fixture.repo.git(&args).trim().to_owned()
}

async fn select_other(ui: &mut Ui) {
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/heads/other".into()),
        )))
        .await;
}

#[tokio::test]
async fn a_linked_worktree_asks_before_it_leaves_its_branch() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let mut ui = linked_from_feature(folder.path()).await;
    // Skipping the plain switch question does not skip this one.
    ui.app.settings.confirm.skip = vec!["checkout".into()];
    select_other(&mut ui).await;
    let _ = ui.send(selected_checkout()).await;
    let dialog = ui.app.dialog.as_ref().expect("asks with nothing changed");
    assert_eq!(dialog.title, "Switch this worktree's branch");
    assert!(dialog.body[0].starts_with("work is checked out in its own worktree"));
    let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
    assert_eq!(linked_branch(&ui, folder.path()), "work");

    let _ = ui.send(selected_checkout()).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(linked_branch(&ui, folder.path()), "other");
    let project = ui.app.tabs[0].name();
    assert!(first_tab_reads(&ui, &project, "⎇ other"));
}

#[tokio::test]
async fn a_linked_worktree_with_changes_is_asked_once() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let mut ui = linked_from_feature(folder.path()).await;
    std::fs::write(folder.path().join("linked/new.txt"), "new\n").expect("write");
    let id = ui.app.active_tab().expect("tab").repo.id();
    let load = ui.app.request_parts(id, crate::repo_tab::Parts::STATUS);
    ui.finish(load).await;
    select_other(&mut ui).await;
    let _ = ui.send(selected_checkout()).await;
    let dialog = ui.app.dialog.as_ref().expect("asks about the changes");
    assert!(dialog.choice.is_some(), "{}", dialog.title);
    assert!(dialog.body[0].starts_with("work is checked out in its own worktree"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none());
    assert_eq!(linked_branch(&ui, folder.path()), "other");
}

#[tokio::test]
async fn a_new_branch_in_a_linked_worktree_asks_before_switching() {
    // (switch ticked in the first dialog, "without switching" in the second)
    for (switch, only_create) in [(true, false), (true, true), (false, false)] {
        let folder = tempfile::tempdir().expect("worktree parent");
        let mut ui = linked_from_feature(folder.path()).await;
        // Skipping the question for other switches does not skip this one,
        // which has a choice to make.
        ui.app.settings.confirm.skip = vec!["worktree-checkout".into()];
        let _ = ui.app.new_branch_dialog(None, false);
        let name = dialog::Message::Field(0, "fresh".into());
        let _ = ui.send(Message::Dialog(name)).await;
        if !switch {
            let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
        }
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        if switch {
            let dialog = ui.app.dialog.as_ref().expect("asks before switching");
            assert_eq!(dialog.title, "Switch this worktree to a new branch");
            assert_eq!(ui.fixture.repo.git(&["branch", "--list", "fresh"]), "");
            if only_create {
                let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
            }
            let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        }
        assert!(ui.app.dialog.is_none());
        assert_ne!(ui.fixture.repo.git(&["branch", "--list", "fresh"]), "");
        let on = if switch && !only_create {
            "fresh"
        } else {
            "work"
        };
        assert_eq!(linked_branch(&ui, folder.path()), on);
    }
}

async fn checkout_fixture() -> Ui {
    Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
        repo.git(&["branch", "other"]);
    })
    .await
}

fn selected_checkout() -> Message {
    Message::Sidebar(sidebar::Message::Act(sidebar::Action::Checkout))
}

#[tokio::test]
async fn refs_allows_browsing_but_blocks_checkout_until_the_new_snapshot() {
    let mut ui = checkout_fixture().await;
    ui.watch_repo();
    let _ = ui.click("feature").await;
    let switch = ui.app.update(selected_checkout());
    assert!(ui.app.checkout_pending());
    assert!(ui.shows("Switching…"), "target row shows progress");
    assert_eq!(
        ui.app.active_tab().expect("tab").head_label().as_deref(),
        Some("main")
    );

    let _ = ui.click("other").await;
    assert_eq!(
        ui.app.active_tab().expect("tab").history.revision(),
        Some("refs/heads/other")
    );
    let enter = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Enter),
            menu: None,
            nav: Some(Nav::plain(Key::Enter)),
            chord: None,
        }))
        .await;
    assert!(!enter.repo_changed(), "Enter cannot launch a second switch");
    let select = Message::Sidebar(sidebar::Message::Select(sidebar::Selection::Ref(
        "refs/heads/other".into(),
    )));
    let double = ui.run(vec![select.clone(), select], false).await;
    assert!(
        !double.repo_changed(),
        "a double-click cannot launch a second switch"
    );
    let _ = ui.right_click("other").await;
    assert!(ui.app.menu.is_some());
    assert!(
        !ui.shows("switch your files to it"),
        "checkout is unavailable in the menu"
    );
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.send(selected_checkout()).await.repo_changed());

    let mut actions = runtime::task::into_stream(switch).expect("switch task");
    let done = loop {
        match actions.next().await.expect("switch completion") {
            Action::Output(done @ Message::OpDone { .. }) => break done,
            _ => continue,
        }
    };
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "feature"
    );
    let tab = ui.app.active_tab_mut().expect("tab");
    let id = tab.repo.id();
    let previous = tab.snapshot.clone().expect("old snapshot");
    tab.refresh.queue(Parts::STATUS, Touched::default());
    assert_eq!(tab.refresh.begin_load(true), Some(Parts::STATUS));
    let _queued = ui.app.update(done);
    assert!(
        ui.app.checkout_pending(),
        "git finished while the old read was in flight"
    );

    let refresh = ui.app.update(Message::Loaded(id, Ok(previous)));
    assert!(
        ui.app.checkout_pending(),
        "the old read must not release the guard"
    );
    assert!(!ui.send(selected_checkout()).await.repo_changed());
    let mut actions = runtime::task::into_stream(refresh).expect("post-checkout refresh");
    let loaded = loop {
        match actions.next().await.expect("snapshot completion") {
            Action::Output(loaded @ Message::Loaded(..)) => break loaded,
            _ => continue,
        }
    };
    let _ = ui.send(loaded).await;
    assert!(!ui.app.checkout_pending());
    assert!(!ui.shows("Switching…"));
    assert_eq!(
        ui.app.active_tab().expect("tab").head_label().as_deref(),
        Some("feature")
    );
    let _ = ui.send(selected_checkout()).await;
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "other"
    );
}

/// A repository tab is one button with its `×` inside, like the other tabs.
#[tokio::test]
async fn a_repository_tab_lights_up_as_one_and_its_x_closes_without_showing_it() {
    let mut ui = Ui::open().await;
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert_eq!(ui.app.active, 1);

    // The first `×` of the window is the first tab's.
    let marks = |ui: &Ui| {
        let found = ui.targets().into_iter().filter(|t| t.label == "×");
        found.map(|t| t.at).collect::<Vec<_>>()
    };
    let hovered = |ui: &Ui, at: Point| {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([iced::Event::Mouse(mouse::Event::CursorMoved {
            position: at,
        })]);
        sim.pixels(&ui.app.theme())
    };
    let close = marks(&ui)[0];
    let beside = Point::new(close.x - 10.0, close.y);
    let name = Point::new(close.x - 40.0, close.y);
    let fill = |at: Point| {
        let (size, pixels) = hovered(&ui, at);
        let i = ((beside.y * 2.0) as usize * size.width as usize + (beside.x * 2.0) as usize) * 4;
        pixels[i..i + 4].to_vec()
    };
    let resting = fill(Point::new(close.x, 600.0));
    assert_ne!(fill(name), resting, "the tab shows the pointer");
    assert_eq!(fill(close), fill(name), "on the × the whole tab does too");

    let messages = ui.press(close, mouse::Button::Left);
    assert!(
        matches!(messages[..], [Message::Tabs(tabs::Message::Close(0))]),
        "{messages:?}"
    );
    let messages = ui.press(name, mouse::Button::Left);
    assert!(
        matches!(messages[..], [Message::Tabs(tabs::Message::Select(0))]),
        "{messages:?}"
    );
}

#[tokio::test]
async fn closing_and_reopening_the_tab_does_not_drop_a_running_checkout() {
    let mut ui = checkout_fixture().await;
    let _ = ui.click("feature").await;
    let task = ui.app.update(selected_checkout());
    let original = ui.app.active_tab().expect("tab").repo.id();
    let _ = ui.send(Message::Tabs(tabs::Message::Close(0))).await;
    let other = Fixture::new();
    let other_path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(other_path)).await;
    assert!(
        !ui.app.checkout_pending(),
        "other worktrees can still switch"
    );
    let _ = ui.send(Message::Open(ui.fixture.repo.path().into())).await;
    assert_ne!(
        ui.app.active_tab().expect("reopened tab").repo.id(),
        original
    );
    assert!(ui.app.checkout_pending());

    let mut actions = runtime::task::into_stream(task).expect("switch task");
    let done = loop {
        match actions.next().await.expect("switch completion") {
            Action::Output(done @ Message::OpDone { .. }) => break done,
            _ => continue,
        }
    };
    let _ = ui.send(done).await;
    assert!(!ui.app.checkout_pending());
    let tab = ui.app.active_tab().expect("reopened tab");
    assert_eq!(tab.head_label().as_deref(), Some("feature"));
    assert!(
        tab.undo.next(false).is_some(),
        "the switch is still undoable"
    );
}

#[tokio::test]
async fn failed_checkout_clears_progress_and_allows_retry() {
    let mut ui = checkout_fixture().await;
    let _ = ui.click("feature").await;
    let lock = ui.fixture.repo.path().join(".git/index.lock");
    std::fs::File::create(&lock).expect("simulate another git process holding the lock");
    let switch = ui.send(selected_checkout()).await;
    assert!(!switch.timed_out);
    assert!(!ui.app.checkout_pending());
    assert!(!ui.shows("Switching…"));
    assert!(ui.app.dialog.is_some(), "Git's error is shown");
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "main"
    );
    std::fs::remove_file(lock).expect("release the fixture lock");
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    let _ = ui.send(selected_checkout()).await;
    assert_eq!(
        ui.fixture.repo.git(&["branch", "--show-current"]).trim(),
        "feature"
    );
}

#[tokio::test]
async fn refs_can_delete_a_range_after_review_and_keep_checked_out_branches() {
    let linked = tempfile::tempdir().expect("linked worktree parent");
    let worktree = linked.path().join("worktree");
    let mut ui = Ui::open_with(|repo| {
        for name in ["aaa", "bbb", "held"] {
            repo.git(&["branch", name]);
        }
        repo.git(&["worktree", "add", worktree.to_str().expect("path"), "held"]);
    })
    .await;
    ui.watch_repo();
    let _ = ui.click("aaa").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::SHIFT))
        .await;
    let _ = ui.click("main").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    assert!(ui.shows("[ Delete 5… ]"));
    let _ = ui.right_click("bbb").await;
    assert!(ui.shows("5 branches selected"));
    let _ = ui.click("delete selected branches").await;
    for entry in [
        "Local: aaa",
        "Local: bbb",
        "Local: feature",
        "Keep main (checked out)",
        "Keep held (checked out)",
    ] {
        assert!(ui.shows(entry), "review should include {entry}");
    }
    let enter = ui.send(Message::Key(Shortcut::Enter)).await;
    assert!(
        !enter.repo_changed(),
        "destructive confirmation needs a click"
    );
    assert!(ui.shows("[ Delete 3 ]"));

    let _ = ui.click("[ Delete 3 ]").await;
    let remaining = ui
        .fixture
        .repo
        .git(&["branch", "--list", "--format=%(refname:short)"]);
    assert_eq!(remaining.lines().collect::<Vec<_>>(), ["held", "main"]);
    let _ = ui.send(Message::Key(Shortcut::Undo)).await;
    let restored = ui
        .fixture
        .repo
        .git(&["branch", "--list", "--format=%(refname:short)"]);
    assert_eq!(
        restored.lines().collect::<Vec<_>>(),
        ["aaa", "bbb", "feature", "held", "main"]
    );
}

#[tokio::test]
async fn the_working_tree_opens_with_its_first_file_shown() {
    let mut ui = Ui::open().await;
    let source = |ui: &Ui| {
        ui.app
            .active_tab()
            .expect("tab")
            .local_diff
            .source()
            .cloned()
    };
    assert_eq!(
        source(&ui),
        None,
        "nothing is read for a view not on screen"
    );

    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    assert_eq!(
        source(&ui),
        Some(diff_view::DiffSource::WorkTree("a.txt".into()))
    );

    // Coming back keeps what the user picked.
    let _ = ui.click("c.txt").await;
    let _ = ui.send(Message::CodeView(diff_view::Role::Commit)).await;
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    assert_eq!(
        source(&ui),
        Some(diff_view::DiffSource::Untracked("c.txt".into()))
    );

    // Once that file leaves the list, the first one is shown again.
    std::fs::remove_file(ui.fixture.repo.path().join("c.txt")).expect("remove");
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    assert_eq!(
        source(&ui),
        Some(diff_view::DiffSource::WorkTree("a.txt".into()))
    );
}

#[tokio::test]
async fn a_conflict_is_not_opened_by_showing_the_working_tree() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "-q", "--hard"]);
        r.git(&["checkout", "-q", "feature"]);
        r.write("a.txt", "theirs\n");
        r.commit_all("theirs");
        r.git(&["checkout", "-q", "main"]);
        r.write("a.txt", "ours\n");
        r.commit_all("ours");
        let _ = r.git_output(&["merge", "feature"]);
    })
    .await;
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    let tab = ui.app.active_tab().expect("tab");
    assert!(!tab.conflict_files.is_empty(), "the merge stopped");
    assert!(tab.conflict.is_none());
}

#[tokio::test]
async fn deleting_one_branch_names_it_and_says_where_its_commits_are() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["branch", "local-only"]);
        repo.git(&["branch", "--track", "ahead", "origin/feature"]);
        let tree = repo.git(&["rev-parse", "ahead^{tree}"]);
        let commit = repo.git(&["commit-tree", tree.trim(), "-p", "ahead", "-m", "extra"]);
        repo.git(&["update-ref", "refs/heads/ahead", commit.trim()]);
    })
    .await;
    let _ = ui.right_click("ahead").await;
    let _ = ui.click("delete…").await;
    assert!(ui.shows("1 commit not on origin/feature yet."));
    let _ = ui.click("[ Cancel").await;
    for (branch, note) in [
        ("local-only", "It has no upstream branch."),
        ("feature", "Its commits are on origin/feature."),
    ] {
        let _ = ui.right_click(branch).await;
        let _ = ui.click("delete…").await;
        assert!(ui.shows(&format!("Delete branch {branch}")));
        assert!(ui.shows(note), "{note}");
        let _ = ui.click("[ Delete branch ]").await;
        let left = ui.fixture.repo.git(&["branch", "--list", branch]);
        assert!(left.is_empty(), "{left}");
    }
}

#[tokio::test]
async fn branch_batch_deletion_keeps_an_unmerged_branch_and_records_partial_undo() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
        repo.git(&["switch", "-c", "unmerged"]);
        repo.write("only-branch.txt", "unmerged content");
        repo.commit_all("unmerged work");
        repo.git(&["switch", "main"]);
    })
    .await;
    let _ = ui.click("feature").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::COMMAND))
        .await;
    let _ = ui.click("unmerged").await;
    let _ = ui
        .send(Message::Modifiers(keyboard::Modifiers::empty()))
        .await;
    let _ = ui.click("[ Delete 2… ]").await;
    let _ = ui.click("[ Delete 2 ]").await;
    assert!(ui.shows("Some selected branches could not be deleted"));
    let remaining = ui
        .fixture
        .repo
        .git(&["branch", "--list", "--format=%(refname:short)"]);
    assert_eq!(remaining.lines().collect::<Vec<_>>(), ["main", "unmerged"]);
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    let _ = ui.send(Message::Key(Shortcut::Undo)).await;
    let restored = ui
        .fixture
        .repo
        .git(&["branch", "--list", "--format=%(refname:short)"]);
    assert_eq!(
        restored.lines().collect::<Vec<_>>(),
        ["feature", "main", "unmerged"]
    );
}

#[tokio::test]
async fn branch_batch_confirms_local_and_remote_destinations_together() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["branch", "remote-only"]);
        repo.git(&["push", "origin", "remote-only"]);
        repo.git(&["tag", "remote-only"]);
        repo.git(&["push", "origin", "refs/tags/remote-only"]);
        repo.git(&["branch", "-D", "remote-only"]);
    })
    .await;
    let _ = ui.click("feature").await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::ToggleBranch(
            "refs/remotes/origin/feature".into(),
        )))
        .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::ToggleBranch(
            "refs/remotes/origin/remote-only".into(),
        )))
        .await;
    let _ = ui.click("[ Delete 3… ]").await;
    for text in [
        "Local: feature",
        "On remote origin: feature",
        "On remote origin: remote-only",
    ] {
        assert!(ui.shows(text), "review should include {text}");
    }
    let _ = ui.click("[ Delete 3 ]").await;
    assert!(ui.app.dialog.is_none(), "batch succeeded");
    assert!(
        ui.fixture
            .repo
            .git(&["branch", "--list", "feature"])
            .is_empty()
    );
    let refs = ui.fixture.repo.git(&["ls-remote", "origin"]);
    assert!(!refs.contains("refs/heads/feature"));
    assert!(!refs.contains("refs/heads/remote-only"));
    assert!(refs.contains("refs/tags/remote-only"));
}

#[tokio::test]
async fn removing_a_worktree_closes_its_open_tab() {
    let mut ui = Ui::open().await;
    let folder = tempfile::tempdir().expect("worktree parent");
    let path = folder
        .path()
        .canonicalize()
        .map(gf_test_support::without_verbatim_prefix)
        .expect("worktree parent path")
        .join("wt");
    let repo = &ui.fixture.repo;
    repo.git(&[
        "worktree",
        "add",
        "-q",
        path.to_str().expect("path"),
        "feature",
    ]);
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    let _ = ui.send(Message::Open(path.clone())).await;
    assert_eq!(ui.app.tabs.len(), 2);
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let card = ui
        .app
        .active_tab()
        .and_then(|t| t.worktrees.cards().iter().find(|c| !c.main))
        .expect("the linked tree's card");
    assert!(card.in_tab, "its tab is marked");
    assert!(card.status.is_some(), "its status was read");
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Select(path.clone())))
        .await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Remove,
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!path.exists());
    assert_eq!(ui.app.tabs.len(), 1);
}

/// A linked tree removed outside gf (a terminal, an agent) closes its tab
/// at the next refresh, whichever tab reads it: the tree's own, whose
/// folder is gone, or another tree's, which sees the new worktree list.
#[tokio::test]
async fn a_worktree_removed_outside_gf_closes_its_tab() {
    for from_its_own_tab in [false, true] {
        let mut ui = Ui::open().await;
        let folder = tempfile::tempdir().expect("worktree parent");
        let path = folder
            .path()
            .canonicalize()
            .map(gf_test_support::without_verbatim_prefix)
            .expect("worktree parent path")
            .join("wt");
        let repo = &ui.fixture.repo;
        repo.git(&[
            "worktree",
            "add",
            "-q",
            path.to_str().expect("path"),
            "feature",
        ]);
        let _ = ui.send(Message::Open(path.clone())).await;
        assert_eq!(ui.app.tabs.len(), 2);
        let main = if from_its_own_tab { 1 } else { 0 };
        let _ = ui.send(Message::Tabs(tabs::Message::Select(main))).await;
        ui.fixture.repo.git(&[
            "worktree",
            "remove",
            "--force",
            path.to_str().expect("path"),
        ]);
        let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
        assert_eq!(ui.app.tabs.len(), 1, "own tab: {from_its_own_tab}");
        assert!(!ui.app.tabs[0].repo.is_linked_worktree());
        assert!(
            !ui.app.log.has_error(),
            "a gone folder is not a failed refresh"
        );
    }
}

/// A tree removed outside gf while a program runs in its tab's terminal
/// keeps its tab: closing it would stop that program unasked.
#[cfg(unix)]
#[test]
fn a_removed_worktree_keeps_its_tab_while_its_terminal_runs_a_program() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.measure = false;
        let folder = tempfile::tempdir().expect("worktree parent");
        let path = folder
            .path()
            .canonicalize()
            .map(gf_test_support::without_verbatim_prefix)
            .expect("worktree parent path")
            .join("wt");
        ui.fixture.repo.git(&[
            "worktree",
            "add",
            "-q",
            path.to_str().expect("path"),
            "feature",
        ]);
        let _ = ui.send(Message::Open(path.clone())).await;
        assert_eq!(ui.app.tabs.len(), 2);
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[1].terminal.id().expect("shell started");
        start_sleep(&mut ui, shell).await;
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        ui.fixture.repo.git(&[
            "worktree",
            "remove",
            "--force",
            path.to_str().expect("path"),
        ]);
        let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
        assert_eq!(ui.app.tabs.len(), 2, "the busy tab stays open");
        assert!(ui.app.tabs[1].folder_gone_noted);
        assert!(ui.app.dialog.is_none(), "nothing asks meanwhile");
    });
}

/// An agent that removed its own worktree would run on in a shell no view
/// leads to: once it rests, gf closes the shell, and the tree's tab with it.
/// Its shell may be the tree's own, or one of another tree that it left.
#[cfg(unix)]
#[test]
fn an_agent_whose_worktree_is_removed_is_closed_once_it_rests() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for own_tab in [false, true] {
            let mut ui = Ui::open().await;
            ui.measure = false;
            let folder = tempfile::tempdir().expect("worktree parent");
            let path = folder
                .path()
                .canonicalize()
                .map(gf_test_support::without_verbatim_prefix)
                .expect("worktree parent path")
                .join("wt");
            let wt = path.to_str().expect("path").to_owned();
            ui.fixture
                .repo
                .git(&["worktree", "add", "-q", &wt, "feature"]);
            // gf sees the tree while it is there, as its watcher would have it.
            let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
            if own_tab {
                let _ = ui.send(Message::Open(path.clone())).await;
            }
            let tab = usize::from(own_tab);
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let shell = ui.app.tabs[tab].terminal.id().expect("shell started");
            start_sleep(&mut ui, shell).await;
            let hook = |event: &str| {
                Message::Agent(gf_agent::transport::Envelope {
                    provider: "claude".into(),
                    terminal: Some(shell.to_string()),
                    sent: None,
                    payload: format!(
                        r#"{{"session_id":"s","cwd":"{wt}","hook_event_name":"{event}"}}"#
                    )
                    .into_bytes(),
                })
            };
            let _ = ui.send(hook("UserPromptSubmit")).await;
            let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
            ui.fixture.repo.git(&["worktree", "remove", "--force", &wt]);
            let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
            assert!(ui.app.tabs[tab].terminal.owns(shell), "still at work there");
            let _ = ui.send(hook("Stop")).await;
            assert_eq!(ui.app.tabs.len(), 1, "own tab: {own_tab}");
            assert!(!ui.app.tabs[0].terminal.owns(shell), "own tab: {own_tab}");
            assert!(ui.app.agent_cards.is_empty());
        }
    });
}

/// The first target whose press sends exactly `wanted`.
fn target_sending(ui: &Ui, label: &str, wanted: &Message) -> Target {
    let wanted = format!("{wanted:?}");
    ui.targets()
        .into_iter()
        .find(|target| {
            target.label == label
                && ui
                    .press(target.at, mouse::Button::Left)
                    .iter()
                    .any(|m| format!("{m:?}") == wanted)
        })
        .unwrap_or_else(|| panic!("no {label:?} sending {wanted}"))
}

#[tokio::test]
async fn worktrees_panel_closes_like_refs_and_each_closed_tab_reopens_its_own() {
    let mut ui = Ui::open().await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    ui.settle();
    // `+` still adds a tree; `«` where it used to be hides the panel.
    let _ = target_sending(&ui, "+", &Message::Worktrees(worktrees::Message::New));
    let close = target_sending(&ui, "«", &Message::Worktrees(worktrees::Message::Collapse));
    let _ = ui.click_at(&close, mouse::Button::Left).await;
    assert!(!ui.app.state.layout.show_refs);

    // Closed: REFS above, WORKTREES below, each opening its own tab.
    ui.settle();
    let refs = target_sending(&ui, "F", &Message::RefsMode(worktrees::RefsMode::Refs));
    let trees = target_sending(&ui, "W", &Message::RefsMode(worktrees::RefsMode::Worktrees));
    assert!(refs.at.y < trees.at.y, "REFS sits above WORKTREES");
    let _ = ui.click_at(&refs, mouse::Button::Left).await;
    assert!(ui.app.state.layout.show_refs);
    assert_eq!(ui.app.refs_mode(), worktrees::RefsMode::Refs);

    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    ui.settle();
    let trees = target_sending(&ui, "W", &Message::RefsMode(worktrees::RefsMode::Worktrees));
    let _ = ui.click_at(&trees, mouse::Button::Left).await;
    assert!(ui.app.state.layout.show_refs);
    assert_eq!(ui.app.refs_mode(), worktrees::RefsMode::Worktrees);
}

/// Where the text `name` is drawn, the first text equal to it.
fn text_center(ui: &Ui, name: &str) -> Point {
    ui.simulator()
        .find(move |candidate: Candidate<'_>| match candidate {
            Candidate::Text {
                content,
                visible_bounds: Some(bounds),
                ..
            } if content.trim() == name => Some(bounds.center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name:?} is not shown"))
}

/// One pointer step, drawn again afterwards as the window would be.
async fn pointer(ui: &mut Ui, at: Point, event: mouse::Event) {
    let messages: Vec<Message> = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
            iced::Event::Mouse(event),
        ]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, true).await;
}

#[tokio::test]
async fn a_worktree_card_dragged_up_takes_its_place_and_keeps_it() {
    let shots = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from);
    let mut ui = Ui::open().await;
    let root = tempfile::tempdir().expect("trees");
    let base = root
        .path()
        .canonicalize()
        .map(gf_test_support::without_verbatim_prefix)
        .expect("real path");
    for name in ["alpha", "beta", "gamma"] {
        let at = base.join(name);
        ui.fixture.repo.git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            name,
            at.to_str().expect("path"),
            "main",
        ]);
    }
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    ui.settle();
    let names = |ui: &Ui| -> Vec<String> {
        ui.app.tabs[0]
            .worktrees
            .cards()
            .iter()
            .filter_map(|c| c.tree.branch.clone())
            .collect()
    };
    assert_eq!(names(&ui), ["main", "alpha", "beta", "gamma"]);
    let shoot = |ui: &Ui, name: &str| {
        if let Some(dir) = &shots {
            std::fs::create_dir_all(dir).expect("shot dir");
            ui.shoot(dir, name);
        }
    };
    shoot(&ui, "reorder-0-before");

    // Pick gamma up and hold it over alpha: it follows the pointer and
    // alpha and beta make room.
    let gamma = text_center(&ui, "gamma");
    let alpha = text_center(&ui, "alpha");
    pointer(
        &mut ui,
        gamma,
        mouse::Event::ButtonPressed(mouse::Button::Left),
    )
    .await;
    let nudge = Point::new(gamma.x, gamma.y - 10.0);
    pointer(
        &mut ui,
        nudge,
        mouse::Event::CursorMoved { position: nudge },
    )
    .await;
    let over = Point::new(gamma.x, alpha.y - 5.0);
    pointer(&mut ui, over, mouse::Event::CursorMoved { position: over }).await;
    assert_eq!(names(&ui), ["main", "alpha", "beta", "gamma"], "not yet");
    shoot(&ui, "reorder-1-held");

    pointer(
        &mut ui,
        over,
        mouse::Event::ButtonReleased(mouse::Button::Left),
    )
    .await;
    ui.settle();
    assert_eq!(names(&ui), ["main", "gamma", "alpha", "beta"]);
    shoot(&ui, "reorder-2-dropped");
    let common = ui.app.tabs[0].repo.common_dir().to_path_buf();
    let kept = crate::store::worktree_order::load(&common);
    assert_eq!(kept.len(), 4);

    // A refresh keeps the order.
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    assert_eq!(names(&ui), ["main", "gamma", "alpha", "beta"]);
}

#[tokio::test]
async fn new_worktree_goes_beside_the_repository_and_opens_in_a_tab() {
    let mut ui = Ui::open().await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "agent/one".into(),
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let repo = ui.fixture.repo.path().to_path_buf();
    let name = ui.app.tabs[0].name();
    let expected = repo
        .parent()
        .expect("parent")
        .join(format!("{name}-worktrees"))
        .join("agent-one");
    assert!(expected.exists(), "{} was created", expected.display());
    assert_eq!(ui.app.tabs.len(), 2, "and opened in a tab");
    assert!(first_tab_reads(&ui, &name, "⎇ agent/one"), "its project's");
    let _ = std::fs::remove_dir_all(expected.parent().expect("root"));
}

#[tokio::test]
async fn a_new_worktree_gets_worktreeinclude_files_until_that_is_turned_off() {
    let mut ui = Ui::open_with(|r| {
        r.write(".worktreeinclude", ".env\n");
        r.write(".env", "A=1\n");
        let exclude = r.path().join(".git/info/exclude");
        let mut ignored = std::fs::read_to_string(&exclude).unwrap_or_default();
        ignored.push_str(".env\n");
        std::fs::write(exclude, ignored).expect("exclude");
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let name = ui.app.tabs[0].name();
    let root = ui
        .fixture
        .repo
        .path()
        .parent()
        .expect("parent")
        .join(format!("{name}-worktrees"));
    let add = async |ui: &mut Ui, branch: &str| {
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, branch.into())))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    };

    assert!(ui.app.settings.worktrees.copy_included, "on by default");
    add(&mut ui, "with-env").await;
    assert_eq!(
        std::fs::read_to_string(root.join("with-env/.env"))
            .ok()
            .as_deref(),
        Some("A=1\n"),
        "copied once the tree is there"
    );

    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("GIT & WORKTREES").await;
    let _ = ui.click("On").await;
    assert!(!ui.app.settings.worktrees.copy_included);
    assert!(ui.shows("[ ]") && ui.shows("Off"));
    let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
    assert!(!saved.worktrees.copy_included, "and remembered");
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.app.settings_open);
    add(&mut ui, "without-env").await;
    assert!(root.join("without-env").exists());
    assert!(!root.join("without-env/.env").exists(), "turned off");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_new_worktree_checks_an_existing_branch_out_instead_of_failing() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["branch", "side"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "side".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let name = ui.app.tabs[0].name();
    let root = ui
        .fixture
        .repo
        .path()
        .parent()
        .expect("parent")
        .join(format!("{name}-worktrees"));
    let head = ui.fixture.repo.git(&[
        "-C",
        &root.join("side").display().to_string(),
        "branch",
        "--show-current",
    ]);
    assert_eq!(head.trim(), "side", "the existing branch is checked out");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn new_worktrees_go_in_one_folder_whichever_tree_makes_them() {
    let mut ui = Ui::open_with(|r| {
        let linked = r.path().with_extension("linked");
        r.git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            &linked.display().to_string(),
        ]);
    })
    .await;
    let repo = ui.fixture.repo.path().to_path_buf();
    let linked = repo.with_extension("linked");
    let name = repo
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    let _ = ui.send(Message::Open(linked.clone())).await;
    assert_eq!(ui.app.tabs.len(), 2, "the linked tree opened in a tab");
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "next".into())))
        .await;
    let placeholder = ui.app.dialog.as_ref().expect("dialog").fields[2]
        .placeholder
        .clone();
    // The part joined on has the system's separator.
    let folder = PathBuf::from(&placeholder);
    assert!(
        folder.ends_with(PathBuf::from(format!("{name}-worktrees")).join("next")),
        "beside the main tree, not in the linked one's folder: {placeholder}"
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let root = repo.with_file_name(format!("{name}-worktrees"));
    assert!(root.join("next").exists(), "{} was created", root.display());
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(linked);
}

#[tokio::test]
async fn the_new_worktree_dialog_follows_the_branch_typed_in() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["branch", "side"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let name = ui.app.tabs[0].name();
    let placeholder = |ui: &Ui| {
        ui.app.dialog.as_ref().expect("dialog").fields[2]
            .placeholder
            .clone()
    };
    assert!(ui.shows("Check a branch out in its own folder."));
    assert!(placeholder(&ui).ends_with(&format!("{name}-worktrees/<branch>")));

    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "feature/x".into(),
        )))
        .await;
    assert!(ui.shows("Start the new branch feature/x in its own folder."));
    let folder = |branch: &str| PathBuf::from(format!("{name}-worktrees")).join(branch);
    assert!(PathBuf::from(placeholder(&ui)).ends_with(folder("feature-x")));

    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "side".into())))
        .await;
    assert!(ui.shows("Check side out in its own folder."));
    assert!(PathBuf::from(placeholder(&ui)).ends_with(folder("side")));
}

#[tokio::test]
async fn a_new_worktree_starts_at_head_by_default_even_on_a_feature_branch() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["switch", "-qc", "topic"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    assert_eq!(ui.app.tabs[0].worktrees.base(), Some("main"));
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    assert_eq!(field_text(&ui, 1), "topic (HEAD)");
    // The base is next in the list.
    click_field(&mut ui, "a new branch starts at").await;
    for m in [dialog::Message::SuggestMove(1), dialog::Message::Submit] {
        let _ = ui.send(Message::Dialog(m)).await;
    }
    assert_eq!(field_text(&ui, 1), "main");
}

#[tokio::test]
async fn a_new_worktree_starts_at_a_branch_picked_from_the_list() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["branch", "other", "HEAD~1"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "next".into())))
        .await;
    click_field(&mut ui, "a new branch starts at").await;
    assert_eq!(
        ui.app.dialog.as_ref().expect("dialog").open_field(),
        Some(1)
    );
    // Emptied: asks for it instead of starting at HEAD.
    let empty = dialog::Message::Field(1, String::new());
    let _ = ui.send(Message::Dialog(empty)).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.shows("⚠ choose the branch to start at"));
    let pick = dialog::Message::Suggest(1, "other".into());
    let _ = ui.send(Message::Dialog(pick)).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.tabs.len(), 2, "the new worktree opened in a tab");
    let git = &ui.fixture.repo;
    assert_eq!(
        git.git(&["rev-parse", "next"]),
        git.git(&["rev-parse", "other"])
    );
    let base = git.git(&["config", "--get-regexp", "^branch\\.next\\."]);
    assert!(base.contains("other"), "its base is recorded: {base}");
    let tree = ui.app.tabs[1].repo.cwd().to_path_buf();
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn a_worktrees_branch_merges_into_its_base_in_the_tab_of_the_base() {
    let mut ui = Ui::open_with(|_| {}).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "feat".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let name = ui.app.tabs[0].name();
    let root = ui
        .fixture
        .repo
        .path()
        .parent()
        .expect("parent")
        .join(format!("{name}-worktrees"));
    let tree = root.join("feat");
    let dir = tree.display().to_string();
    std::fs::write(tree.join("feat.txt"), "feat\n").expect("write");
    ui.fixture.repo.git(&["-C", &dir, "add", "feat.txt"]);
    ui.fixture
        .repo
        .git(&["-C", &dir, "commit", "-qm", "feat work"]);
    // The new tree opened in its own tab; read the trees again there.
    assert_eq!(ui.app.tabs.len(), 2);
    let _ = ui.send(Message::WorktreePoll).await;
    let card = ui.app.tabs[ui.app.active]
        .worktrees
        .cards()
        .iter()
        .find(|c| c.tree.branch.as_deref() == Some("feat"))
        .expect("feat card")
        .clone();
    let s = card.status.expect("status");
    assert_eq!(
        (s.base.as_deref(), s.ahead_of_base, s.base_guessed),
        (Some("main"), 1, false)
    );
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Select(
            card.tree.path.clone(),
        )))
        .await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Merge,
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.active, 0, "the merge runs in the tab of main");
    let log = ui.fixture.repo.git(&["log", "--format=%s", "-1", "main"]);
    assert_eq!(log.trim(), "feat work");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_branch_from_the_branch_menu_goes_to_a_new_worktree() {
    let mut ui = Ui::open_with(|_| {}).await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Select(
            sidebar::Selection::Ref("refs/heads/feature".into()),
        )))
        .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Act(
            sidebar::Action::NewWorktree,
        )))
        .await;
    assert!(ui.shows("Check feature out in its own folder."));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.tabs.len(), 2, "the new worktree opened in a tab");
    let tree = ui.app.tabs[1].repo.cwd().to_path_buf();
    let head = ui.fixture.repo.git(&[
        "-C",
        &tree.display().to_string(),
        "branch",
        "--show-current",
    ]);
    assert_eq!(head.trim(), "feature");
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn the_button_on_a_branch_row_makes_its_worktree_then_goes_to_it() {
    let mut ui = Ui::open_with(|_| {}).await;
    // The `⌂` on the row of `branch`, past its name.
    let button = |ui: &Ui, branch: &str| {
        let targets = ui.targets();
        // The same name is also a badge in the history and in the status line.
        targets
            .iter()
            .filter(|t| t.label == "⌂")
            .find(|t| {
                targets.iter().any(|row| {
                    row.label == branch && row.at.x < t.at.x && (row.at.y - t.at.y).abs() < 6.0
                })
            })
            .expect("button")
            .clone()
    };
    let at = button(&ui, "feature");
    let selected = format!("{:?}", ui.app.tabs[0].sidebar);
    let _ = ui.click_at(&at, mouse::Button::Left).await;
    assert_eq!(
        format!("{:?}", ui.app.tabs[0].sidebar),
        selected,
        "the row is not picked"
    );
    assert!(ui.shows("Check feature out in its own folder."));
    // A new name typed over it starts at that branch, not at HEAD.
    let dialog = ui.app.dialog.as_ref().expect("dialog");
    assert_eq!(dialog.fields[1].value, "feature");
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.tabs.len(), 2, "made and opened");
    let tree = ui.app.tabs[1].repo.cwd().to_path_buf();

    // Back in the first tab the same button goes to that tree's tab, its
    // card selected; without a tab it opens one. On the checked-out branch
    // it shows this tab's own card.
    let main = ui.app.tabs[0].repo.cwd().to_path_buf();
    for (branch, close, active) in [
        ("feature", false, 1),
        ("feature", true, 1),
        ("main", false, 0),
    ] {
        if close {
            let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
            let _ = ui.send(Message::Key(Shortcut::CloseTab)).await;
            assert_eq!(ui.app.tabs.len(), 1);
        }
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        let _ = ui.send(Message::RefsMode(worktrees::RefsMode::Refs)).await;
        let at = button(&ui, branch);
        let _ = ui.click_at(&at, mouse::Button::Left).await;
        assert!(ui.app.dialog.is_none(), "nothing to ask");
        assert_eq!((ui.app.tabs.len(), ui.app.active), (2, active));
        assert_eq!(ui.app.refs_mode(), worktrees::RefsMode::Worktrees);
        let trees = &ui.app.tabs[active].worktrees;
        let shown = trees.selected().and_then(|c| c.tree.branch.as_deref());
        assert_eq!(shown, Some(branch));
        // The second press of a double click lands on some card.
        ui.app.worktree_shown = Some(std::time::Instant::now());
        let other = if active == 0 { &tree } else { &main };
        let click = worktrees::Message::Click(other.clone());
        let _ = ui.send(Message::Worktrees(click)).await;
        assert_eq!(ui.app.active, active, "a double click goes there once");
    }
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn the_presses_after_a_branch_rows_button_do_nothing_on_the_cards() {
    let trees = tempfile::tempdir().expect("trees");
    let mut ui = Ui::open_with(|r| {
        let tree = trees.path().join("other").display().to_string();
        r.git(&["worktree", "add", "-q", "-b", "other", &tree]);
    })
    .await;
    let press = sidebar::Message::Worktree("refs/heads/main".into());
    let _ = ui.send(Message::Sidebar(press)).await;
    let cards = ui.app.tabs[0].worktrees.cards();
    let other = cards.iter().find(|c| !c.main).expect("card");
    let other = other.tree.path.clone();
    // Still within a double click, however slow the machine is.
    let soon = std::time::Duration::from_secs(60);
    ui.app.worktree_shown = Some(std::time::Instant::now() + soon);
    for m in [
        worktrees::Message::StartAgentAt(other.clone()),
        worktrees::Message::Click(other.clone()),
        worktrees::Message::Click(other),
    ] {
        let what = format!("{m:?}");
        let _ = ui.app.update(Message::Worktrees(m));
        let shown = ui.app.tabs[0].worktrees.selected();
        let shown = shown.and_then(|c| c.tree.branch.as_deref());
        assert_eq!(shown, Some("main"), "{what}");
    }
}

#[tokio::test]
async fn a_branch_rows_button_brings_a_card_far_down_into_view() {
    let trees = tempfile::tempdir().expect("trees");
    let mut ui = Ui::open_with(|r| {
        for i in 10..30 {
            let tree = trees.path().join(format!("t{i}")).display().to_string();
            r.git(&["worktree", "add", "-q", "-b", &format!("t{i}"), &tree]);
        }
    })
    .await;
    // First into a new tab, then to that tab.
    for how in ["opened", "switched to"] {
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        let _ = ui.send(Message::RefsMode(worktrees::RefsMode::Refs)).await;
        let press = sidebar::Message::Worktree("refs/heads/t28".into());
        let _ = ui.send(Message::Sidebar(press)).await;
        assert_eq!((ui.app.tabs.len(), ui.app.active), (2, 1));
        assert!(ui.app.tabs[1].worktrees.scroll().offset > 500.0, "{how}");
        for tab in &mut ui.app.tabs {
            let top = worktrees::Message::Scrolled(Default::default());
            let _ = tab.worktrees.update(top);
        }
    }
}

#[tokio::test]
async fn an_existing_branch_has_no_start_to_choose() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["branch", "other", "HEAD~1"]);
    })
    .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let typed = async |ui: &mut Ui, text: &str| {
        let typed = dialog::Message::Field(0, text.into());
        let _ = ui.send(Message::Dialog(typed)).await;
        let _ = ui
            .send(Message::Dialog(dialog::Message::CloseSuggestions))
            .await;
        ui.settle();
    };
    let folder = |ui: &Ui| {
        let mut shown = ui.targets().into_iter();
        shown.find(|t| t.label.contains("folder")).map(|t| t.at.y)
    };
    let after = |ui: &mut Ui| {
        let dialog = ui.app.dialog.as_mut().expect("dialog");
        dialog.set_focused(Some(0));
        dialog.next_field()
    };
    let pick = dialog::Message::Suggest(1, "other".into());
    let _ = ui.send(Message::Dialog(pick)).await;
    typed(&mut ui, "next").await;
    let below = folder(&ui).expect("the field after it");
    assert_eq!(after(&mut ui), dialog::field_id(1));

    let note = "feature already exists: opens as it is";
    typed(&mut ui, "feature").await;
    assert!(ui.shows(note));
    let moved = (folder(&ui).expect("still there") - below).abs();
    assert!(moved < 0.5, "nothing below moves: {moved}");
    assert_eq!(after(&mut ui), dialog::field_id(2), "⇥ goes past it");
    click_field(&mut ui, "a new branch starts at").await;
    let dialog = ui.app.dialog.as_ref().expect("dialog");
    assert_eq!(dialog.open_field(), None, "nothing to drop down");
    assert_eq!(field_text(&ui, 0), "feature", "and the name stays");
    typed(&mut ui, "main").await;
    assert!(ui.shows("main is checked out in another worktree"));

    // A new name has a start again: the one picked before.
    typed(&mut ui, "next").await;
    assert!(!ui.shows(note));
    assert_eq!(field_text(&ui, 1), "other");
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let at = |rev: &str| ui.fixture.repo.git(&["rev-parse", rev]);
    assert_eq!(at("next"), at("other"));

    // Asked for on a branch, it says so from the start.
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let feature = sidebar::Message::Worktree("refs/heads/feature".into());
    let _ = ui.send(Message::Sidebar(feature)).await;
    assert!(ui.shows(note));
}

/// A tree on `feat` (from main, opened in its own tab) with one commit
/// changing `file` to `text`, selected in the worktrees panel of main's
/// tab; main's own tree is clean. Returns the tree's folder.
async fn feat_tree_with_a_commit(file: &str, text: &str) -> (Ui, PathBuf) {
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "-q", "--hard"]);
        r.git(&["clean", "-qfd"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "feat".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let tree = ui.app.tabs[1].repo.cwd().to_path_buf();
    let dir = tree.display().to_string();
    std::fs::write(tree.join(file), text).expect("write");
    ui.fixture.repo.git(&["-C", &dir, "add", file]);
    ui.fixture
        .repo
        .git(&["-C", &dir, "commit", "-qm", "feat work"]);
    let _ = ui.send(Message::WorktreePoll).await;
    let path = ui.app.tabs[ui.app.active]
        .worktrees
        .cards()
        .iter()
        .find(|c| c.tree.branch.as_deref() == Some("feat"))
        .expect("feat card")
        .tree
        .path
        .clone();
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Select(path)))
        .await;
    (ui, tree)
}

#[tokio::test]
async fn a_worktree_added_in_one_tab_shows_in_the_tabs_of_the_other_trees() {
    let folder = tempfile::tempdir().expect("worktree parent");
    let mut ui = linked_from_feature(folder.path()).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "extra".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let has_extra = |ui: &Ui, i: usize| {
        ui.app.tabs[i]
            .worktrees
            .cards()
            .iter()
            .any(|c| c.tree.branch.as_deref() == Some("extra"))
    };
    assert!(has_extra(&ui, 0), "the tab that added it");
    // The linked tree's tab, in the background meanwhile, is only marked
    // and reads it when it comes to the front: no ⌘R needed.
    assert!(
        !has_extra(&ui, 1),
        "the background tab defers the shared ref load"
    );
    let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
    assert!(ui.app.tabs[1].repo.is_linked_worktree());
    assert!(has_extra(&ui, 1), "the other tree's tab");
}

/// Two trees made from main (not opened in tabs), from main's tab.
async fn two_trees(a: &str, b: &str) -> (Ui, PathBuf, PathBuf) {
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "-q", "--hard"]);
        r.git(&["clean", "-qfd"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    for branch in [a, b] {
        let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, branch.into())))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    let tree = |branch: &str| {
        ui.app.tabs[0]
            .worktrees
            .cards()
            .iter()
            .find(|c| c.tree.branch.as_deref() == Some(branch))
            .expect("card")
            .tree
            .path
            .clone()
    };
    let (ta, tb) = (tree(a), tree(b));
    (ui, ta, tb)
}

/// Resting on a card explains it beside the panel; passing over does not.
/// With `GF_SHOT_DIR=<dir>`, also draws it in each kind of look.
#[tokio::test]
async fn resting_on_a_worktree_card_shows_its_details() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    let dir = a.display().to_string();
    std::fs::write(a.join("shared.txt"), "feat\n").expect("write");
    ui.fixture.repo.git(&["-C", &dir, "add", "shared.txt"]);
    ui.fixture
        .repo
        .git(&["-C", &dir, "commit", "-qm", "Share a file"]);
    std::fs::write(a.join("new.txt"), "x\n").expect("write");
    std::fs::write(b.join("shared.txt"), "fix\n").expect("write");
    let _ = ui.send(Message::WorktreePoll).await;
    let shots = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from);
    // Selected: its details name the keys too.
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::RightClick(a)))
        .await;
    ui.app.menu = None;
    let looks: &[&str] = if shots.is_some() {
        &["studio-dark", "studio-light", "modern-dark", "dark"]
    } else {
        &["studio-dark"]
    };
    for theme in looks {
        ui.app.set_theme(theme);
        ui.settle();
        for name in ["feat", "fix"] {
            let at = text_center(&ui, name);
            let mut sim = ui.simulator();
            sim.point_at(at);
            let moved = || iced::Event::Mouse(mouse::Event::CursorMoved { position: at });
            sim.simulate([moved()]);
            let passing = sim.frame(&ui.app.theme());
            std::thread::sleep(crate::widgets::DETAILS_AFTER * 2);
            sim.simulate([moved()]);
            assert_ne!(sim.frame(&ui.app.theme()), passing, "{theme}: {name}");
            if let Some(dir) = &shots {
                std::fs::create_dir_all(dir).expect("shot dir");
                let (size, rgba) = sim.pixels(&ui.app.theme());
                let file = format!("{theme}-{name}-{}x{}.rgba", size.width, size.height);
                std::fs::write(dir.join(file), rgba).expect("write the shot");
            }
        }
    }
}

#[tokio::test]
async fn worktrees_changing_the_same_file_are_flagged() {
    let (mut ui, a, b) = two_trees("feat", "fix").await;
    // feat commits a change to it; fix has it uncommitted.
    std::fs::write(a.join("shared.txt"), "feat\n").expect("write");
    let dir = a.display().to_string();
    ui.fixture.repo.git(&["-C", &dir, "add", "shared.txt"]);
    ui.fixture.repo.git(&["-C", &dir, "commit", "-qm", "feat"]);
    std::fs::write(b.join("shared.txt"), "fix\n").expect("write");
    std::fs::write(b.join("only-fix.txt"), "x\n").expect("write");
    let _ = ui.send(Message::WorktreePoll).await;
    let overlap = |ui: &Ui, path: &std::path::Path| {
        ui.app.tabs[0]
            .worktrees
            .cards()
            .iter()
            .find(|c| c.tree.path == path)
            .and_then(|c| c.overlap.clone())
    };
    let o = overlap(&ui, &a).expect("feat is flagged");
    assert_eq!(o.files, 1);
    assert!(o.tip.contains("fix: shared.txt"), "{}", o.tip);
    assert!(overlap(&ui, &b).is_some_and(|o| o.tip.contains("feat: shared.txt")));
    assert!(ui.shows("⚠ 1 shared"), "the short badge on a narrow card");
    // Once fix drops its change, nothing is shared.
    std::fs::remove_file(b.join("shared.txt")).expect("rm");
    let _ = ui.send(Message::WorktreePoll).await;
    assert!(overlap(&ui, &a).is_none());
    assert!(!ui.shows("⚠ 1 shared"));
    let _ = std::fs::remove_dir_all(a.parent().expect("root"));
}

/// `topic` is made from `dev`, which already changed `shared.txt` against
/// main. Editing it in `topic` cannot conflict with that: only what `dev`
/// changes after `topic` split off counts, and the warning is `topic`'s.
#[tokio::test]
async fn a_worktree_is_flagged_only_for_what_its_base_changed_after_it_split_off() {
    let root = tempfile::tempdir().expect("worktrees parent");
    let (dev, topic) = (root.path().join("dev"), root.path().join("topic"));
    let (dev_dir, topic_dir) = (dev.display().to_string(), topic.display().to_string());
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "-q", "--hard"]);
        r.git(&["clean", "-qfd"]);
        r.git(&["worktree", "add", "-q", "-b", "dev", &dev_dir]);
        std::fs::write(dev.join("shared.txt"), "dev\n").expect("write");
        r.git(&["-C", &dev_dir, "add", "shared.txt"]);
        r.git(&["-C", &dev_dir, "commit", "-qm", "dev work"]);
        r.git(&["worktree", "add", "-q", "-b", "topic", &topic_dir, "dev"]);
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    std::fs::write(topic.join("shared.txt"), "topic\n").expect("write");
    let _ = ui.send(Message::WorktreePoll).await;
    let overlap = |ui: &Ui, branch: &str| {
        let card = ui.app.tabs[0]
            .worktrees
            .cards()
            .iter()
            .find(|c| c.tree.branch.as_deref() == Some(branch))
            .cloned()
            .expect("card");
        assert!(card.status.is_some(), "{branch} is read");
        card.overlap
    };
    assert_eq!(overlap(&ui, "topic"), None, "dev's change is in topic too");
    assert_eq!(overlap(&ui, "dev"), None);

    // dev changes the file again, after topic split off.
    std::fs::write(dev.join("shared.txt"), "dev again\n").expect("write");
    ui.fixture
        .repo
        .git(&["-C", &dev_dir, "commit", "-qam", "more dev work"]);
    let _ = ui.send(Message::WorktreePoll).await;
    let o = overlap(&ui, "topic").expect("topic is flagged");
    assert_eq!(o.badge(), "⚠ 1 file also changed in dev");
    assert!(
        o.tip
            .contains("dev, since this branch split off: shared.txt")
            && o.tip.ends_with("update from dev first"),
        "{}",
        o.tip
    );
    assert!(ui.shows("⚠ 1 shared"), "the short badge on a narrow card");
    assert_eq!(overlap(&ui, "dev"), None, "the base is not flagged");
}

/// main moves on by a commit; the feat tree (from
/// [`feat_tree_with_a_commit`]) is asked to catch up from main's tab, with
/// `pull.rebase` set to `rebase`.
async fn update_feat_from_main(rebase: bool) -> (Ui, PathBuf) {
    let (mut ui, tree) = feat_tree_with_a_commit("feat.txt", "feat\n").await;
    if rebase {
        ui.fixture.repo.git(&["config", "pull.rebase", "true"]);
    }
    let main = ui.fixture.repo.path().display().to_string();
    std::fs::write(ui.fixture.repo.path().join("main.txt"), "main\n").expect("write");
    ui.fixture.repo.git(&["-C", &main, "add", "main.txt"]);
    ui.fixture
        .repo
        .git(&["-C", &main, "commit", "-qm", "main work"]);
    // Ask from main's tab: the update runs in feat's.
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert_eq!(ui.app.active, 0);
    let _ = ui.send(Message::WorktreePoll).await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Select(tree.clone())))
        .await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Update,
        )))
        .await;
    assert!(ui.shows("Bring 1 commit from main into feat?"));
    let check = if rebase {
        "■ rebase instead of merge"
    } else {
        "□ rebase instead of merge"
    };
    assert!(ui.shows(check), "the default follows pull.rebase");
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.active, 1, "it runs in the tab of feat");
    let dir = tree.display().to_string();
    let behind = ui
        .fixture
        .repo
        .git(&["-C", &dir, "rev-list", "--count", "feat..main"]);
    assert_eq!(behind.trim(), "0", "feat has main's commit");
    (ui, tree)
}

#[tokio::test]
async fn a_worktree_catches_up_with_its_base_by_a_merge() {
    let (ui, tree) = update_feat_from_main(false).await;
    let merges = ui
        .fixture
        .repo
        .git(&["rev-list", "--merges", "--count", "main..feat"]);
    assert_eq!(merges.trim(), "1", "a merge commit");
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn a_worktree_catches_up_with_its_base_by_a_rebase_when_pull_rebases() {
    let (ui, tree) = update_feat_from_main(true).await;
    let merges = ui
        .fixture
        .repo
        .git(&["rev-list", "--merges", "--count", "main..feat"]);
    assert_eq!(merges.trim(), "0", "replayed, no merge commit");
    let ahead = ui.fixture.repo.git(&["rev-list", "--count", "main..feat"]);
    assert_eq!(ahead.trim(), "1", "feat's own commit on top of main");
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn a_merged_worktree_and_its_branch_go_away_when_asked() {
    let (mut ui, tree) = feat_tree_with_a_commit("feat.txt", "feat\n").await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Merge,
        )))
        .await;
    assert!(ui.shows("then remove the worktree and branch feat"));
    let _ = ui.send(Message::Dialog(dialog::Message::Check(1))).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let log = ui.fixture.repo.git(&["log", "--format=%s", "-1", "main"]);
    assert_eq!(log.trim(), "feat work", "merged");
    assert!(!tree.exists(), "the tree is removed");
    let branches = ui.fixture.repo.git(&["branch", "--list", "feat"]);
    assert!(branches.trim().is_empty(), "the branch is deleted");
    assert_eq!(ui.app.tabs.len(), 1, "its tab is closed");
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn a_worktree_stays_when_its_merge_stops_on_conflicts() {
    let (mut ui, tree) = feat_tree_with_a_commit("clash.txt", "feat\n").await;
    // main changes the same file its own way.
    let main = ui.fixture.repo.path().display().to_string();
    std::fs::write(ui.fixture.repo.path().join("clash.txt"), "main\n").expect("write");
    ui.fixture.repo.git(&["-C", &main, "add", "clash.txt"]);
    ui.fixture
        .repo
        .git(&["-C", &main, "commit", "-qm", "main work"]);
    let _ = ui.send(Message::WorktreePoll).await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Merge,
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Check(1))).await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(tree.exists(), "the tree stays");
    let branches = ui.fixture.repo.git(&["branch", "--list", "feat"]);
    assert!(!branches.trim().is_empty(), "the branch stays");
    assert!(
        ui.fixture.repo.path().join(".git/MERGE_HEAD").exists(),
        "the merge stopped on the conflict"
    );
    assert!(
        ui.app.clean_after_merge.is_none(),
        "nothing is left to run later"
    );
    let _ = std::fs::remove_dir_all(tree.parent().expect("root"));
}

#[tokio::test]
async fn a_new_worktree_opens_though_its_base_is_not_recorded() {
    let mut ui = Ui::open_with(|_| {}).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "feat".into())))
        .await;
    // Another writer of the config that died.
    let lock = ui.app.tabs[0].repo.common_dir().join("config.lock");
    std::fs::File::create_new(&lock).expect("lock");
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    std::fs::remove_file(&lock).expect("unlock");
    assert_eq!(ui.app.tabs.len(), 2, "{}", ui.flash());
    let title = "add worktree feat: base not recorded";
    assert_eq!(ui.app.log.notes_titled(title), 1);
}

#[tokio::test]
async fn a_base_set_by_hand_merges_in_a_tree_opened_for_it() {
    let mut ui = Ui::open_with(|_| {}).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    // Two trees, neither opened in a tab.
    for branch in ["develop", "feat"] {
        let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, branch.into())))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Check(0))).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }
    assert_eq!(ui.app.tabs.len(), 1);
    let name = ui.app.tabs[0].name();
    let root = ui
        .fixture
        .repo
        .path()
        .parent()
        .expect("parent")
        .join(format!("{name}-worktrees"));
    let feat = root.join("feat");
    let dir = feat.display().to_string();
    std::fs::write(feat.join("feat.txt"), "feat\n").expect("write");
    ui.fixture.repo.git(&["-C", &dir, "add", "feat.txt"]);
    ui.fixture
        .repo
        .git(&["-C", &dir, "commit", "-qm", "feat work"]);
    let _ = ui.send(Message::WorktreePoll).await;
    let path = ui.app.tabs[0]
        .worktrees
        .cards()
        .iter()
        .find(|c| c.tree.branch.as_deref() == Some("feat"))
        .expect("feat card")
        .tree
        .path
        .clone();
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Select(path)))
        .await;

    // feat came from main (HEAD then); say it goes into develop.
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::SetBase,
        )))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "develop".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(
        ui.fixture
            .repo
            .git(&["config", "--get", "branch.feat.gf-base"])
            .trim(),
        "develop"
    );
    let _ = ui.send(Message::WorktreePoll).await;
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Merge,
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.tabs.len(), 2, "develop's tree opened for the merge");
    let log = ui
        .fixture
        .repo
        .git(&["log", "--format=%s", "-1", "develop"]);
    assert_eq!(log.trim(), "feat work");
    let main = ui.fixture.repo.git(&["log", "--format=%s", "-1", "main"]);
    assert_ne!(main.trim(), "feat work", "main is left alone");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_branch_without_commits_stays_visible_after_renaming_head() {
    let repo = TestRepo::new();
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Open(repo.path().to_path_buf())).await;
    assert!(
        ui.targets()
            .iter()
            .any(|t| t.label.contains("main (no commits yet)"))
    );
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::Act(
            sidebar::Action::NewBranch,
        )))
        .await;
    assert!(
        !ui.targets()
            .iter()
            .any(|t| t.label.contains("switch to the new branch"))
    );
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "dev".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(repo.git(&["symbolic-ref", "--short", "HEAD"]), "dev");
    assert!(
        ui.targets()
            .iter()
            .any(|t| t.label.contains("dev (no commits yet)"))
    );
}

#[tokio::test]
async fn blame_truncates_a_wide_author_to_the_column_width() {
    let mut ui = Ui::open_with(|r| {
        r.git(&[
            "commit",
            "--author=가나다라마바사아 <wide@example.com>",
            "-m",
            "wide author",
        ]);
    })
    .await;
    let _ = ui.click("wide author").await;
    assert!(!ui.shows("[ file history ]"));
    assert!(!ui.shows("[ blame ]"));
    let _ = ui.right_click("b.txt").await;
    let _ = ui.click("blame").await;
    assert!(ui.targets().iter().any(|t| t.label == "가나다라마…"));
}

#[tokio::test]
async fn blame_opens_over_the_view_it_was_asked_from_and_finds_a_commit() {
    use code_view::Message as Code;

    let mut ui = a_txt_shown().await;
    let _ = ui.right_click("a.txt").await;
    let _ = ui.click("blame").await;
    assert!(ui.shows("BLAME") && !ui.shows("FILE CONTENTS"));
    assert!(ui.shows("not committed yet"), "the local change");
    assert!(ui.shows("click a commit to find it in the history"));
    let view = |ui: &Ui| ui.app.active_tab().and_then(RepoTab::git_view);
    assert_eq!(view(&ui), Some(diff_view::Role::Local), "behind it");

    let _ = ui
        .send(Message::CodeDialog(Code::FindQuery("changed".into())))
        .await;
    let escape = || {
        Message::KeyInput(focus::KeyInput {
            shortcut: Some(Shortcut::Escape),
            nav: None,
            menu: None,
            chord: None,
        })
    };
    let _ = ui.send(Message::CodeDialog(Code::FindOpen)).await;
    let _ = ui.send(escape()).await;
    assert!(ui.shows("BLAME"), "Escape closes the search first");
    let _ = ui.send(escape()).await;
    assert!(!ui.shows("BLAME"));
    assert_eq!(view(&ui), Some(diff_view::Role::Local), "back where it was");

    let _ = ui.right_click("a.txt").await;
    let _ = ui.click("blame").await;
    let viewer = ui.app.code_dialog.as_ref().expect("the window");
    let commits = viewer.blamed_commits().expect("blame shown");
    let _ = ui
        .send(Message::CodeDialog(Code::BlameSelect(commits[0].clone())))
        .await;
    assert!(ui.app.code_dialog.is_none());
    assert_eq!(view(&ui), Some(diff_view::Role::Commit));
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.history.selected(), Some(&commits[0]));
}

#[tokio::test]
async fn blame_of_a_deleted_file_is_the_last_commits() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            std::fs::remove_file(repo.path().join("src/lib.rs")).expect("remove");
        })
        .await,
    )
    .await;
    let _ = ui.right_click("lib.rs").await;
    let _ = ui.click("blame").await;
    let viewer = ui.app.code_dialog.as_ref().expect("the window");
    assert!(
        viewer
            .blamed_commits()
            .is_some_and(|lines| !lines.is_empty())
    );
}

#[tokio::test]
async fn diff_exposes_copy_only_for_a_selection() {
    let ui = a_txt_shown().await;
    assert!(!ui.targets().iter().any(|t| t.label == "[ copy ]"));
    let ui = drag_selected().await;
    assert!(
        ui.targets()
            .iter()
            .any(|t| t.label == crate::platform::keys::local("[ copy ⌘C ]".into()))
    );
}

#[tokio::test]
async fn the_rebase_window_is_as_tall_as_its_commits() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
    })
    .await;
    let base = ui.fixture.repo.git(&["rev-parse", "HEAD~2"]);
    let base = base.trim().parse().expect("base oid");
    let task = ui.app.open_rebase_editor(base);
    let _ = ui.finish(task).await;
    for theme in ["dark", "studio-dark"] {
        ui.app.set_theme(theme);
        let y = |part: &str| {
            let found = ui.targets().into_iter().find(|t| t.label.contains(part));
            found.unwrap_or_else(|| panic!("no {part}")).at.y
        };
        let height = y("Start rebase") - y("Interactive rebase");
        assert!(height < WINDOW.height / 2.0, "{theme}: {height}");
    }
}

#[tokio::test]
async fn the_switcher_keeps_a_deep_path_inside_the_window() {
    let mut ui = Ui::open().await;
    let other = Fixture::new();
    // Deep on its own: the temporary folder may be short (`~\AppData…`).
    let deep = "a-folder-with-quite-a-long-name/and-another-one-below-it/repo";
    other.repo.git(&["init", "-q", deep]);
    let path = other.repo.path().join(deep);
    ui.others.push(other);
    let _ = ui.send(Message::Open(path.clone())).await;
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    let cycle = Message::Key(Shortcut::CycleTab { back: false });
    let _ = ui.send(cycle).await;
    assert!(ui.app.switcher.is_some());
    let name = path.file_name().expect("name").to_string_lossy();
    let shown = |label: &str| label.starts_with('…') && label.ends_with(&*name);
    assert!(ui.targets().iter().any(|t| shown(&t.label)));
}

#[tokio::test]
async fn clicking_a_tab_in_the_switcher_shows_it() {
    let mut ui = Ui::open().await;
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    let name = path
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    // ⌃ held, ⌃⇥ pressed: the switcher shows over the window.
    let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
    let _ = ui
        .send(Message::Key(Shortcut::CycleTab { back: false }))
        .await;
    assert!(ui.app.switcher.is_some());
    ui.settle();
    // The switcher's row (the last label with the name is on top).
    let row = ui
        .targets()
        .into_iter()
        .rfind(|t| t.label.contains(&name))
        .expect("the other tab in the switcher");
    let _ = ui.click_at(&row, mouse::Button::Left).await;
    assert_eq!(ui.app.active, 1, "the clicked tab is shown");
    assert!(ui.app.switcher.is_none());
}

#[tokio::test]
async fn clicking_the_repository_picker_backdrop_closes_it_without_focusing_the_panel() {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::OpenPicker).await;
    ui.settle();
    let focus = ui.app.focus;

    let inside = ui.press(
        Point::new(WINDOW.width / 2.0, WINDOW.height / 2.0),
        mouse::Button::Left,
    );
    let _ = ui.run(inside, false).await;
    assert!(ui.app.picker.is_some());

    let backdrop = ui.press(Point::new(10.0, 400.0), mouse::Button::Left);
    let _ = ui.run(backdrop, false).await;
    assert!(ui.app.picker.is_none());
    assert_eq!(ui.app.focus, focus);
}

#[tokio::test]
async fn dragging_the_divider_resizes_the_file_list_and_remembers_it() {
    let mut ui = working_tree(Ui::open().await).await;
    ui.settle();
    let diff = ui
        .targets()
        .into_iter()
        .filter(|t| t.label == "a.txt")
        .max_by(|a, b| a.at.x.total_cmp(&b.at.x))
        .expect("the title of the first file's diff");
    // The divider is just left of the diff panel: find where a press
    // starts a resize.
    let y = diff.at.y + 40.0;
    let x = (0..40)
        .map(|dx| diff.at.x - 60.0 - dx as f32)
        .chain((0..200).map(|dx| diff.at.x - dx as f32))
        .find(|&x| {
            ui.press(Point::new(x, y), mouse::Button::Left)
                .iter()
                .any(|m| matches!(m, Message::Resize(Divider::Files, Resize::Start)))
        })
        .expect("the divider");
    let before = ui.app.state.layout.list_cols;
    let fx = ui
        .drag_through(Point::new(x, y), Point::new(x + 80.0, y))
        .await;
    let after = ui.app.state.layout.list_cols;
    assert!(after > before, "{before} → {after}: {fx:?}");
    let saved = remembered(&ui);
    assert!((saved.layout.list_cols - after).abs() < f32::EPSILON);

    // A double-click puts it back.
    ui.settle();
    let at = Point::new(x + 80.0, y);
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        let click = [
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        sim.simulate(
            std::iter::once(iced::Event::Mouse(mouse::Event::CursorMoved {
                position: at,
            }))
            .chain(click.clone())
            .chain(click),
        );
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    assert!(
        (ui.app.state.layout.list_cols - crate::app_state::DEFAULT_LIST_COLS).abs() < f32::EPSILON
    );
}

#[tokio::test]
async fn dragging_the_refs_divider_resizes_the_refs_panel_and_remembers_it() {
    let mut ui = working_tree(Ui::open().await).await;
    ui.settle();
    // The divider is the right edge of the REFS panel: scan for where a
    // press starts a resize.
    let y = 200.0;
    let x = (100..900)
        .map(|x| x as f32)
        .find(|&x| {
            ui.press(Point::new(x, y), mouse::Button::Left)
                .iter()
                .any(|m| matches!(m, Message::Resize(Divider::Refs, Resize::Start)))
        })
        .expect("the refs divider");
    let before = ui.app.state.layout.refs_cols;
    // Short of the limit this window sets, so the divider stays under the cursor.
    let to = Point::new(x + 24.0, y);
    let fx = ui.drag_through(Point::new(x, y), to).await;
    let after = ui.app.state.layout.refs_cols;
    assert!(after > before, "{before} → {after}: {fx:?}");
    let saved = remembered(&ui);
    assert!((saved.layout.refs_cols - after).abs() < f32::EPSILON);

    // A double-click puts it back.
    ui.settle();
    let at = to;
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        let click = [
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        sim.simulate(
            std::iter::once(iced::Event::Mouse(mouse::Event::CursorMoved {
                position: at,
            }))
            .chain(click.clone())
            .chain(click),
        );
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    assert!(
        (ui.app.state.layout.refs_cols - crate::app_state::DEFAULT_REFS_COLS).abs() < f32::EPSILON
    );
}

#[tokio::test]
async fn dragging_the_history_divider_resizes_history_and_remembers_it() {
    let mut ui = Ui::open().await;
    let _ = ui.click("second").await;
    ui.settle();
    // The divider runs across the main area between HISTORY and the
    // commit's changes: scan down the middle for where a press starts it.
    let x = WINDOW.width * 0.7;
    let y = (60..WINDOW.height as i32)
        .map(|y| y as f32)
        .find(|&y| {
            ui.press(Point::new(x, y), mouse::Button::Left)
                .iter()
                .any(|m| matches!(m, Message::Resize(Divider::History, Resize::Start)))
        })
        .expect("the history divider");
    let before = ui.app.state.layout.history_share;
    let fx = ui
        .drag_through(Point::new(x, y), Point::new(x, y + 80.0))
        .await;
    let after = ui.app.state.layout.history_share;
    assert!(after > before, "{before} → {after}: {fx:?}");
    let saved = remembered(&ui);
    assert!((saved.layout.history_share - after).abs() < f32::EPSILON);

    // A double-click puts it back.
    ui.settle();
    // A press soon after the drag counts as its second click (a reset),
    // which marks the divider just as well.
    let moved = (60..WINDOW.height as i32)
        .map(|y| y as f32)
        .find(|&y| {
            ui.press(Point::new(x, y), mouse::Button::Left)
                .iter()
                .any(|m| {
                    matches!(
                        m,
                        Message::Resize(Divider::History, Resize::Start | Resize::Reset)
                    )
                })
        })
        .expect("the moved divider");
    assert!(moved > y, "the divider moved down: {y} → {moved}");
    let at = Point::new(x, moved);
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        let click = [
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        sim.simulate(
            std::iter::once(iced::Event::Mouse(mouse::Event::CursorMoved {
                position: at,
            }))
            .chain(click.clone())
            .chain(click),
        );
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    assert!(
        (ui.app.state.layout.history_share - crate::app_state::DEFAULT_HISTORY_SHARE).abs()
            < f32::EPSILON
    );
}

// Fast checks for buttons the sweep found doing nothing (these run with
// every `cargo test`; the sweeps above are `--ignored`).

#[tokio::test]
async fn jira_links_are_opt_in_and_shared_by_worktrees() {
    let worktrees = tempfile::tempdir().expect("worktree parent");
    let linked = worktrees.path().join("linked");
    let mut ui = Ui::open_with(|repo| {
        repo.commit_all("PROJ-17 fix login\n\nSee PROJ-17 and OPS-9.");
        repo.git(&[
            "worktree",
            "add",
            "-b",
            "PROJ-17-login",
            linked.to_str().expect("worktree path"),
        ]);
    })
    .await;

    let _ = ui.right_click("PROJ-17-login").await;
    assert!(ui.app.menu.is_some());
    assert!(!ui.shows("open PROJ-17 in Jira"));
    let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;
    let _ = ui.right_click("PROJ-17 fix login").await;
    assert!(ui.app.menu.is_some());
    assert!(!ui.shows("open PROJ-17 in Jira"));
    let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;

    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("JIRA").await;
    assert!(ui.shows("Off: issue keys like PROJ-123"));
    let _ = ui.click("[ Set up Jira links ]").await;
    for (i, text) in ["https://team.atlassian.net", "PROJ, OPS"]
        .into_iter()
        .enumerate()
    {
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(i, text.into())))
            .await;
    }
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none(), "{:?}", ui.app.dialog);
    let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
    assert_eq!(saved.jira, ui.app.settings.jira);
    assert_eq!(saved.jira.len(), 1);
    let _ = ui
        .send(Message::Settings(settings_view::Message::Close))
        .await;
    assert!(!ui.app.settings_open);

    let click = ui.right_click("PROJ-17-login").await;
    assert!(
        ui.shows("open PROJ-17 in Jira"),
        "click: {:?}, menu: {:?}",
        click.messages,
        ui.app.menu
    );
    let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;
    let _ = ui.right_click("PROJ-17 fix login").await;
    assert!(ui.shows("open PROJ-17 in Jira"));
    assert!(ui.shows("open OPS-9 in Jira"));
    let mut menu = ui.app.menu.clone().expect("commit menu");
    assert!(matches!(
        menu.key(context_menu::Key::Char('j')),
        context_menu::Outcome::Run(Message::OpenJiraIssue(_, key)) if key == "PROJ-17"
    ));
    let _ = ui.click("open OPS-9 in Jira").await;
    assert!(ui.app.menu.is_none());

    let _ = ui.send(Message::Open(linked)).await;
    assert_eq!(ui.app.tabs.len(), 2);
    assert_eq!(
        ui.app.active_jira().map(gf_config::JiraSettings::site),
        Some("https://team.atlassian.net")
    );
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("[ Disable Jira links ]").await;
    assert_eq!(
        ui.app.dialog.as_ref().expect("confirmation").severity,
        dialog::Severity::Delete,
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.shows("Off: issue keys like PROJ-123"));
    let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
    assert!(saved.jira.is_empty());
}

#[tokio::test]
async fn jira_menus_page_through_many_issues_and_explain_a_bad_site() {
    let mut ui = Ui::open_with(|repo| {
        let keys: Vec<String> = (1..=20).map(|n| format!("PROJ-{n}")).collect();
        repo.commit_all(&format!("squash the release\n\n{}", keys.join(" ")));
    })
    .await;
    // As if `settings.toml` had been edited by hand.
    let repo = ui.app.active_tab().expect("tab").repo.common_dir();
    let text = format!(
        "[jira.'{}']\nsite = 'http://team.atlassian.net'\nprojects = ['proj']\n",
        repo.display()
    );
    let file = ui.app.paths.settings_file();
    std::fs::write(&file, text).expect("write settings");
    ui.app.settings.jira = Settings::load(&file).expect("hand-written settings").jira;

    let _ = ui.right_click("squash the release").await;
    assert!(ui.shows("open PROJ-5 in Jira"));
    assert!(!ui.shows("open PROJ-6 in Jira"));
    let _ = ui.click("more Jira issues (15)…").await;
    assert!(ui.shows("open PROJ-6 in Jira"));
    assert!(ui.shows("open PROJ-15 in Jira"));
    assert!(!ui.shows("open PROJ-16 in Jira"));
    let _ = ui.click("more Jira issues (5)…").await;
    assert!(ui.shows("open PROJ-20 in Jira"));
    assert!(!ui.shows("more Jira issues"));

    let _ = ui.click("open PROJ-20 in Jira").await;
    assert!(ui.app.menu.is_none());
    assert!(
        ui.flash()
            .contains("could not open PROJ-20: enter an HTTPS Jira site URL"),
        "{}",
        ui.flash()
    );
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("JIRA").await;
    assert!(ui.shows("enter an HTTPS Jira site URL"));
}

#[tokio::test]
async fn settings_from_the_welcome_screen_apply_and_remember_the_theme() {
    let mut ui = Ui::welcome().await;
    let _ = ui.click("[ Settings ⌘, ]").await;
    assert!(ui.app.settings_open);
    let _ = ui.click("GENERAL").await;
    assert!(ui.shows(concat!("gf ", env!("CARGO_PKG_VERSION"))));
    let _ = ui.click("APPEARANCE").await;
    // A style keeps the mode in use, and a mode keeps the style.
    for (label, key) in [
        ("System", "system"),
        ("Dark", "dark"),
        ("Mono", "modern-dark"),
        ("Light", "modern-light"),
    ] {
        let _ = ui.click(label).await;
        assert_eq!(ui.app.settings.appearance.theme, key);
    }
    assert!(ui.app.settings_open);

    let _ = ui
        .send(Message::SystemTheme(iced::theme::Mode::Light))
        .await;
    assert_eq!(
        ui.app.tokens.name, "modern-light",
        "a chosen mode stays whatever the system does"
    );

    let selected = ui
        .targets()
        .into_iter()
        .find(|target| target.label == "Light")
        .expect("selected mode");
    assert!(ui.press(selected.at, mouse::Button::Left).is_empty());

    let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
    let (reopened, _) = App::boot(
        ui.app.paths.clone(),
        saved,
        crate::app::Saved::load(&ui.app.paths),
    );
    assert_eq!(reopened.tokens.name, "modern-light");

    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.app.settings_open);
}

#[tokio::test]
async fn clicking_a_theme_card_selects_and_saves_it() {
    let mut ui = Ui::welcome().await;
    ui.app.set_theme("dark");
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Appearance,
        )))
        .await;
    let _ = ui.click("Mono").await;
    let _ = ui.click("Light").await;
    assert_eq!(ui.app.tokens.name, "modern-light");
    let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
    assert_eq!(saved.appearance.theme, "modern-light");
}

#[tokio::test]
async fn settings_keys_change_the_theme_without_navigating_the_repository() {
    let mut ui = Ui::open().await;
    let active = ui.app.pane();
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    assert!(ui.app.settings_open);
    let key = |key| {
        Message::KeyInput(focus::KeyInput {
            shortcut: None,
            menu: None,
            nav: Some(Nav::plain(key)),
            chord: None,
        })
    };
    // ↑/↓ pick the section, ←/→ the theme on APPEARANCE.
    let _ = ui.send(key(Key::Down)).await;
    assert_eq!(
        ui.app.settings_page.section,
        settings_view::Section::Appearance
    );
    assert!(ui.shows("─ THEME"));
    // From Classic Dark, ← selects Classic, then Mono Light.
    let _ = ui.send(key(Key::Left)).await;
    assert_eq!(ui.app.settings.appearance.theme, "system");
    assert_eq!(ui.app.tokens.name, "dark");
    let _ = ui.send(key(Key::Left)).await;
    assert_eq!(ui.app.settings.appearance.theme, "modern-light");
    assert_eq!(ui.app.tokens.name, "modern-light");
    assert!(ui.shows("Appearance"));
    assert!(ui.targets().iter().any(|target| target.label == "Theme"));
    assert!(!ui.shows("─ THEME"));
    assert_eq!(ui.app.pane(), active);
    let _ = ui.send(Message::Key(Shortcut::SelectTab(3))).await;
    assert_eq!(ui.app.settings_page.section, settings_view::Section::Editor);
    assert_eq!(ui.app.active, 0, "⌘4 did not switch tabs");

    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.app.settings_open);
    assert_eq!(ui.app.tokens.name, "modern-light");
}

#[tokio::test]
async fn history_and_command_log_can_be_collapsed_and_reopened_by_clicking() {
    let mut ui = Ui::open().await;
    let _ = ui.click("second").await;
    ui.app.focus_pane(Pane::History);
    assert!(!ui.app.state.layout.show_command_log);
    for (id, arg, read_only) in [(1, "status", false), (2, "rev-parse", true)] {
        let _ = ui
            .send(Message::Core(CoreEvent::Command(gf_core::CommandEvent {
                id,
                repo: None,
                phase: gf_core::CommandPhase::Started {
                    argv: vec!["git".into(), arg.into()],
                    read_only,
                },
            })))
            .await;
    }
    ui.app
        .log
        .note(NoteKind::Info, "keep this log entry", Vec::new());
    // Out of sight until asked for: no log line, no prompt.
    assert!(!ui.app.shows_prompt());
    assert!(
        !ui.targets()
            .iter()
            .any(|t| t.label.contains("keep this log entry"))
    );
    let _ = ui.click("≡ log").await;
    assert!(ui.app.state.layout.show_command_log);
    assert!(ui.app.shows_prompt(), "the prompt comes with the log");
    assert!(ui.targets().iter().any(|t| t.label == "git status"));
    assert!(!ui.targets().iter().any(|t| t.label.contains("rev-parse")));
    let _ = ui.click("▴").await;
    assert!(!ui.app.panes().contains(&Pane::History));
    assert_eq!(ui.app.pane(), Pane::Files);
    let collapse_log = ui
        .targets()
        .into_iter()
        .filter(|t| t.label == "▾")
        .max_by(|a, b| a.at.x.total_cmp(&b.at.x))
        .expect("collapse log button at the right edge");
    let _ = ui.click_at(&collapse_log, mouse::Button::Left).await;
    assert!(!ui.app.state.layout.show_command_log);
    assert!(!ui.app.shows_prompt());

    let saved = remembered(&ui);
    assert!(!saved.layout.show_history);
    assert!(!saved.layout.show_command_log);

    let _ = ui.click("▾ HISTORY").await;
    assert!(ui.app.panes().contains(&Pane::History));
    assert_eq!(ui.app.pane(), Pane::History);
    let _ = ui.click("≡ log").await;
    assert!(ui.app.state.layout.show_command_log);
    assert!(
        ui.targets()
            .iter()
            .any(|target| target.label.contains("keep this log entry"))
    );
    let _ = ui.click("≡ log").await;
    assert!(!ui.app.state.layout.show_command_log);
}

#[tokio::test]
async fn clear_is_disabled_while_the_log_has_nothing_to_clear() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::ToggleLog)).await;
    ui.settle();
    let clear = ui
        .targets()
        .into_iter()
        .find(|t| t.label == "[ clear ]")
        .expect("clear button");
    assert!(ui.press(clear.at, mouse::Button::Left).is_empty());
    ui.app.log.note(NoteKind::Info, "something", Vec::new());
    assert!(!ui.press(clear.at, mouse::Button::Left).is_empty());
}

#[tokio::test]
async fn refresh_says_it_is_done_even_when_nothing_changed() {
    let mut ui = Ui::open().await;
    let at = |label: &str| {
        let shown = ui.targets().into_iter().find(|t| t.label == label);
        shown.unwrap_or_else(|| panic!("no {label}")).at
    };
    let (log, refresh) = (at("≡ log"), at("↻"));
    assert!(refresh.x > log.x && (refresh.y - log.y).abs() < 2.0);
    let fx = ui.click("↻").await;
    assert!(ui.flash().contains("refreshed"), "{fx:?}");
}

#[tokio::test]
async fn the_conflicts_button_opens_the_next_conflicted_file() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            diverged(r);
            let _ = r.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    assert!(!ui.shows("Check files to commit"));
    // Already in the working tree, where it used to do nothing.
    let _ = ui.click("[ 1 conflict").await;
    let open = ui.app.active_tab().and_then(|t| t.conflict.as_ref());
    assert_eq!(open.map(|c| c.path.clone()), Some(PathBuf::from("a.txt")));
    // The modal now covers the banner and owns pointer input.
    let fx = ui.click("[ 1 conflict").await;
    assert!(!fx.messages.iter().any(|m| m.starts_with("Banner(")));
    assert_eq!(modal(&ui.app), Some("conflict resolver"));
}

#[tokio::test]
async fn rebase_rows_cannot_move_past_the_ends() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "-q", "--hard"]);
        r.git(&["clean", "-qfd"]);
    })
    .await;
    let _ = ui.right_click("first").await;
    let _ = ui.click("rebase -i from here").await;
    ui.settle();
    let targets = ui.targets();
    let ups: Vec<&Target> = targets.iter().filter(|t| t.label == "↑").collect();
    let downs: Vec<&Target> = targets.iter().filter(|t| t.label == "↓").collect();
    assert_eq!((ups.len(), downs.len()), (2, 2), "two commits to rebase");
    let press = |t: &Target| ui.press(t.at, mouse::Button::Left).len();
    assert_eq!(press(ups[0]), 0, "the first row has nothing above it");
    assert_eq!(press(downs[1]), 0, "the last row has nothing below it");
    assert_eq!(press(ups[1]), 1);
    assert_eq!(press(downs[0]), 1);
}

#[tokio::test]
async fn commit_button_counts_the_staged_files() {
    let mut ui = working_tree(
        Ui::open_with(|r| {
            r.write("one.txt", "1\n");
            r.write("two.txt", "2\n");
            r.git(&["add", "one.txt", "two.txt"]);
        })
        .await,
    )
    .await;
    let staged = ui
        .app
        .active_tab()
        .and_then(|t| t.snapshot.as_deref())
        .expect("status")
        .staged_count();
    assert!(staged >= 2);
    assert!(ui.shows(&format!("[ Commit {staged} files ]")));
    assert!(!ui.shows("Check files to commit"));

    let _ = ui
        .send(Message::Changes(changes::Message::UnstageAll))
        .await;
    ui.settle();
    assert!(ui.shows("[ Commit ]"), "nothing staged: no count");
    assert!(ui.shows("Check files to commit"));
    let checkbox = stage_checkbox(&ui, "one.txt", false);
    let _ = ui.click_at(&checkbox, mouse::Button::Left).await;
    assert!(ui.shows("[ Commit 1 file ]"));
    assert!(!ui.shows("Check files to commit"));
}

#[tokio::test]
async fn a_flash_does_not_move_the_window_contents() {
    let mut ui = working_tree(Ui::open().await).await;
    let commit = |ui: &Ui| {
        ui.targets()
            .into_iter()
            .find(|t| t.label.starts_with("[ Commit"))
            .expect("commit button")
            .at
    };
    ui.settle();
    let without = commit(&ui);
    ui.app.flash(
        NoteKind::Error,
        "✗ a long message about what went wrong, long enough to need room in the status line",
    );
    assert_eq!(commit(&ui), without, "buttons stay where they were");
}

#[tokio::test]
async fn delayed_rebase_plan_belongs_to_its_original_tab() {
    use crate::features::{dialog, rebase_editor};
    let mut ui = Ui::open_with(|r| {
        r.git(&["reset", "--hard"]);
        r.git(&["clean", "-fd"]);
    })
    .await;
    let other = ui.fixture.repo.duplicate();
    let _ = ui.send(Message::Open(other.path().to_owned())).await;
    let original_head = other.head();
    ui.app.active = 0;
    let base = ui
        .fixture
        .repo
        .git(&["rev-parse", "HEAD~2"])
        .trim()
        .parse()
        .expect("base oid");
    let task = ui.app.open_rebase_editor(base);
    ui.app.active = 1;
    let mut stream = runtime::task::into_stream(task).expect("plan task");
    let Some(Action::Output(done)) = stream.next().await else {
        panic!("expected plan")
    };
    let _ = ui.send(done.clone()).await;
    assert!(ui.app.rebase_editor().is_none(), "B must not show A's plan");
    ui.app.active = 0;
    let editor = ui.app.tabs[0].rebase_editor.as_mut().expect("plan on A");
    editor.items.last_mut().expect("two commits").action = gf_git::TodoAction::Drop;
    let _ = ui
        .send(Message::RebaseEditor(rebase_editor::Message::Start))
        .await;
    assert!(ui.app.dialog.is_some());
    ui.app.active = 1;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_ne!(ui.fixture.repo.head(), original_head, "A was rewritten");
    assert_eq!(other.head(), original_head);
    assert!(other.git(&["status", "--porcelain"]).is_empty());
    assert_eq!(ui.app.tabs[0].undo.undo.len(), 1);
    assert!(ui.app.tabs[1].undo.undo.is_empty());

    let _ = ui.app.close_tab(0);
    let _ = ui.send(done).await;
    assert!(
        ui.app.rebase_editor().is_none(),
        "closed tab's result is discarded"
    );
}

#[tokio::test]
async fn opening_another_repository_dismisses_the_previous_delete_review() {
    let mut ui = Ui::open().await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::ToggleBranch(
            "refs/heads/feature".into(),
        )))
        .await;
    let _ = ui.click("[ Delete 1… ]").await;
    assert!(ui.app.dialog.is_some());
    let other = Fixture::new();
    let _ = ui.send(Message::Open(other.repo.path().into())).await;
    assert!(
        ui.app.dialog.is_none(),
        "the confirmation targeted the previous repository"
    );
    for repo in [&ui.fixture.repo, &other.repo] {
        assert_eq!(repo.git(&["branch", "--list", "feature"]).trim(), "feature");
    }
}

#[tokio::test]
async fn deleting_a_remapped_remote_branch_preserves_its_local_alias_on_the_remote() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["branch", "alias"]);
        repo.git(&["push", "origin", "alias"]);
        repo.git(&[
            "config",
            "--replace-all",
            "remote.origin.fetch",
            "+refs/heads/feature:refs/remotes/origin/alias",
        ]);
        repo.git(&["fetch", "origin"]);
    })
    .await;
    let _ = ui
        .send(Message::Sidebar(sidebar::Message::RightClick(
            sidebar::Selection::Ref("refs/remotes/origin/alias".into()),
        )))
        .await;
    let _ = ui
        .send(Message::KeyInput(focus::KeyInput {
            shortcut: None,
            menu: Some(context_menu::Key::Char('d')),
            nav: None,
            chord: None,
        }))
        .await;
    assert!(ui.shows("On remote origin: feature"));
    let _ = ui.click("[ Delete 1 ]").await;
    let refs = ui.fixture.repo.git(&["ls-remote", "--heads", "origin"]);
    assert!(!refs.contains("refs/heads/feature"));
    assert!(refs.contains("refs/heads/alias"));
}

#[tokio::test]
async fn late_history_results_do_not_replace_newer_requests() {
    let mut ui = Ui::open().await;
    ui.app.state.layout.show_history = false;
    let _older = ui.app.open_file_history("a.txt".into(), None);
    let tab = ui.app.active_tab().expect("tab");
    let id = tab.repo.id();
    let old = tab.history_request;
    let label = tab.history.revision().expect("review fixture").to_owned();
    let _newer = ui.app.open_file_history("a.txt".into(), None);
    assert!(ui.app.state.layout.show_history);
    let _ = ui.app.update(Message::HistoryLoaded(
        id,
        old,
        label.clone(),
        Err("old".into()),
    ));
    assert_eq!(
        ui.app
            .active_tab()
            .expect("review fixture")
            .history
            .revision(),
        Some(label.as_str())
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_history_preserves_native_names_and_treats_pathspec_magic_literally() {
    use std::os::unix::ffi::OsStrExt;
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(b":(glob)*\xff"));
    let mut ui = Ui::open_with(|repo| {
        // macOS filesystems reject some native byte names that Git trees can contain.
        repo.write("fixture-blob", "unique file history fixture");
        let blob = repo.git(&["hash-object", "-w", "fixture-blob"]);
        let added = repo
            .command()
            .args(["update-index", "--add", "--cacheinfo", "100644", &blob])
            .arg(&path)
            .output()
            .expect("write fixture index");
        assert!(added.status.success(), "{added:?}");
        repo.git(&["commit", "-qm", "literal filename"]);
    })
    .await;
    let task = ui.app.open_file_history(path, None);
    let mut stream = runtime::task::into_stream(task).expect("file history request");
    while let Some(action) = stream.next().await {
        if let Action::Output(Message::HistoryLoaded(_, _, _, result)) = action {
            let history = result.expect("read native path");
            assert_eq!(history.commits.len(), 1);
            assert_eq!(history.commits[0].summary, "literal filename");
            return;
        }
    }
    panic!("missing history result");
}

/// Records `n` commits made outside gf as undo steps, the way a commit
/// in gf records them (HEAD only, undone with `reset --soft`).
async fn record_commits(ui: &mut Ui, n: usize) -> Vec<String> {
    let repo = ui.app.tabs[0].repo.clone();
    let scope = gf_git::Scope::head();
    let mut heads = Vec::new();
    for i in 0..n {
        let before = repo.capture(&scope).await.expect("capture");
        ui.fixture.repo.write(format!("batch{i}.txt"), "x\n");
        heads.push(ui.fixture.repo.commit_all(&format!("batch {i}")));
        let after = repo.capture(&scope).await.expect("capture");
        ui.app.tabs[0].undo.push(crate::undo::Step::new(
            format!("commit: batch {i}"),
            scope.clone(),
            before,
            after,
            gf_git::HeadMode::Soft,
        ));
    }
    heads
}

#[tokio::test]
async fn going_back_several_commits_asks_once_for_all_of_them() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
    })
    .await;
    let start = ui.fixture.repo.head();
    record_commits(&mut ui, 3).await;

    let _ = ui
        .send(Message::UndoList(
            crate::features::undo_list::Message::Toggle,
        ))
        .await;
    // Rows: newest first, so the third row goes back over all three.
    let _ = ui
        .send(Message::UndoList(
            crate::features::undo_list::Message::Pick(2),
        ))
        .await;
    let dialog = ui.app.dialog.as_ref().expect("one confirmation");
    assert_eq!(dialog.title, "Undo 3 steps");
    assert!(dialog.body.iter().any(|l| l.contains("commit: batch 0")));
    assert!(dialog.body.iter().any(|l| l.starts_with("In the end `")));

    let _ = ui.click("[ Undo 3 ⏎ ]").await;
    assert!(ui.app.dialog.is_none(), "no question per step");
    assert_eq!(ui.fixture.repo.head(), start);
    let tab = &ui.app.tabs[0];
    assert_eq!((tab.undo.undo.len(), tab.undo.redo.len()), (0, 3));
    assert!(tab.undo_queue.is_none());
    assert!(ui.flash().contains("undid 3 steps"), "{}", ui.flash());
}

#[tokio::test]
async fn a_batch_stops_at_the_first_step_that_fails() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
    })
    .await;
    // An older step whose tag is gone since: its guard fails.
    let tag_scope = crate::undo::tag("gone");
    let tagged = gf_git::Capture {
        refs: vec![("refs/tags/gone".into(), Some(ui.fixture.repo.head()))],
        ..gf_git::Capture::default()
    };
    ui.app.tabs[0].undo.push(crate::undo::Step::new(
        "create tag gone".into(),
        tag_scope.clone(),
        gf_git::Capture {
            refs: vec![("refs/tags/gone".into(), None)],
            ..gf_git::Capture::default()
        },
        tagged,
        gf_git::HeadMode::Keep,
    ));
    let heads = record_commits(&mut ui, 1).await;
    let before_commit = ui
        .fixture
        .repo
        .git(&["rev-parse", &format!("{}^", heads[0])]);

    let _ = ui
        .send(Message::UndoList(
            crate::features::undo_list::Message::Toggle,
        ))
        .await;
    let _ = ui
        .send(Message::UndoList(
            crate::features::undo_list::Message::Pick(1),
        ))
        .await;
    let _ = ui.click("[ Undo 2 ⏎ ]").await;

    assert_eq!(ui.fixture.repo.head(), before_commit, "the first step ran");
    let tab = &ui.app.tabs[0];
    assert_eq!(tab.undo.undo.len(), 1, "the failed step stays to undo");
    assert_eq!(tab.undo.redo.len(), 1);
    assert!(tab.undo_queue.is_none());
    assert!(
        ui.flash().contains("undo 2/2: create tag gone"),
        "{}",
        ui.flash()
    );
}

#[tokio::test]
async fn forgetting_a_recent_repository_needs_no_confirmation() {
    let mut ui = Ui::open_with(|_| {}).await;
    let old = ui._home.path().join("old-tree");
    std::fs::create_dir(&old).expect("folder");
    ui.app.state.recent = vec![old.clone()];
    let _ = ui.send(Message::OpenPicker).await;

    let _ = ui
        .send(Message::Picker(repo_picker::Message::Forget(old)))
        .await;

    assert!(ui.app.dialog.is_none(), "forgetting asks nothing");
    assert!(ui.app.state.recent.is_empty());
}

#[tokio::test]
async fn the_open_window_forgets_removed_folders_and_hides_unreachable_ones() {
    let mut ui = Ui::welcome().await;
    let removed = ui._home.path().join("removed-tree");
    // The folder around it is missing too, as on a disk not mounted now.
    let unmounted = ui._home.path().join("disk").join("unmounted-tree");
    ui.app.state.remember_repo(&removed);
    ui.app.state.remember_repo(&unmounted);

    let _ = ui.send(Message::OpenPicker).await;

    assert!(ui.shows("recent 1"), "only the fixture is listed");
    assert!(!ui.shows("not found"));
    let kept = [unmounted, ui.fixture.repo.path().to_path_buf()];
    assert_eq!(ui.app.state.recent, kept);
    assert_eq!(remembered(&ui).recent, kept, "forgotten on disk too");
}

/// Points the app's git at a global config whose credential helper is a
/// `store` file in the test's home (never the developer's keychain).
fn with_store_helper(ui: &mut Ui) -> PathBuf {
    with_global_config(ui, "")
}

/// [`with_store_helper`] plus `extra` config lines.
fn with_global_config(ui: &mut Ui, extra: &str) -> PathBuf {
    let home = ui._home.path();
    let store = home.join("credentials");
    let config = home.join("gitconfig");
    let slashed = store.display().to_string().replace('\\', "/");
    std::fs::write(
        &config,
        format!("[credential]\n\thelper = store --file={slashed}\n{extra}"),
    )
    .expect("gitconfig");
    ui.app.runner = ui
        .app
        .runner
        .clone()
        .with_env([("GIT_CONFIG_GLOBAL", config.into_os_string())]);
    store
}

/// Where git has no credential helper, a failed login offers this
/// platform's: decline it (accepting would use the developer's keychain).
async fn decline_helper(ui: &mut Ui) {
    if crate::platform::CREDENTIAL_HELPER.is_none() {
        return;
    }
    let title = ui.app.dialog.as_ref().map(|d| d.title.clone());
    assert_eq!(
        title.as_deref(),
        Some("Let Git save your logins?"),
        "offers a helper"
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
}

async fn fill_login(ui: &mut Ui, server: &str, user: &str, token: &str) {
    for (i, value) in [server, user, token].into_iter().enumerate() {
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(i, value.into())))
            .await;
    }
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
}

#[tokio::test]
async fn logging_in_from_settings_saves_the_token_with_git_and_logging_out_forgets_it() {
    let mut ui = Ui::welcome().await;
    let store = with_store_helper(&mut ui);
    let _ = ui.click("[ Settings ⌘, ]").await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    assert!(ui.shows("─ ACCOUNTS"));
    let _ = ui.click("[ + Add account ]").await;
    assert!(ui.app.dialog.is_some(), "the log-in dialog opens");
    assert!(
        ui.shows("─ ACCOUNTS"),
        "the settings stay in view under the dialog"
    );

    fill_login(
        &mut ui,
        "https://git.example.com/team/app.git",
        "me",
        "tok-1",
    )
    .await;
    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    let saved = std::fs::read_to_string(&store).expect("stored");
    assert_eq!(saved.trim(), "https://me:tok-1@git.example.com");
    assert_eq!(
        ui.app.settings.accounts,
        vec![gf_hosting::Account {
            protocol: "https".into(),
            host: "git.example.com".into(),
            username: "me".into(),
        }]
    );
    let on_disk = gf_config::Settings::load(&ui.app.paths.settings_file()).expect("settings");
    assert_eq!(on_disk.accounts, ui.app.settings.accounts, "remembered");
    assert!(
        !std::fs::read_to_string(ui.app.paths.settings_file())
            .expect("settings file")
            .contains("tok-1"),
        "the token is not in gf's settings"
    );
    assert!(ui.app.settings_open, "back on the settings screen");
    assert!(ui.shows("git.example.com"));

    let _ = ui.click("[ Remove saved login ]").await;
    let dialog = ui.app.dialog.as_ref().expect("asks first");
    assert_eq!(dialog.severity, dialog::Severity::Delete);
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.settings.accounts.is_empty());
    assert!(
        !std::fs::read_to_string(&store)
            .unwrap_or_default()
            .contains("tok-1")
    );
}

#[tokio::test]
async fn a_bare_host_logs_in_over_https() {
    let mut ui = Ui::welcome().await;
    let store = with_store_helper(&mut ui);
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    let _ = ui.click("[ + Add account ]").await;
    fill_login(&mut ui, "github.com", "me", "tok").await;
    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    assert_eq!(ui.app.settings.accounts[0].protocol, "https");
    assert_eq!(ui.app.settings.accounts[0].host, "github.com");
    let saved = std::fs::read_to_string(&store).expect("stored");
    assert_eq!(saved.trim(), "https://me:tok@github.com");
}

/// A hosting API on a local port: the token `good` belongs to `octo` with
/// the `repo` scope, `noscope` to `octo` without it; any other is refused.
fn fake_hosting_api() -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut token = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                if let Some(value) = line
                    .to_ascii_lowercase()
                    .strip_prefix("authorization: bearer ")
                {
                    token = value.trim().to_owned();
                }
                line.clear();
            }
            let response = match token.as_str() {
                "good" | "noscope" => {
                    let scopes = if token == "good" { "repo" } else { "read:user" };
                    let body = "{\"login\":\"octo\"}";
                    format!(
                        "HTTP/1.1 200 OK\r\nx-oauth-scopes: {scopes}\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{body}",
                        body.len()
                    )
                }
                _ => "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned(),
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });
    origin
}

#[tokio::test]
async fn the_service_s_api_checks_the_token_and_names_its_user() {
    let mut ui = Ui::welcome().await;
    let store = with_store_helper(&mut ui);
    ui.app.hosting_api = crate::hosting::HostingApi::at(fake_hosting_api());
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;

    // A refused token is not saved.
    let _ = ui.click("[ + Add account ]").await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "github.com".into(),
        )))
        .await;
    assert_eq!(
        ui.app
            .dialog
            .as_ref()
            .map(|d| d.fields[1].placeholder.as_str()),
        Some("leave empty to fill in from the token")
    );
    fill_login(&mut ui, "github.com", "", "wrong").await;
    let error = ui.app.dialog.as_ref().and_then(|d| d.error.clone());
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("refused this token")),
        "{error:?}"
    );
    assert!(ui.app.settings.accounts.is_empty());

    // A good one names its user: no repository needed to verify it.
    fill_login(&mut ui, "github.com", "", "good").await;
    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    assert_eq!(ui.app.settings.accounts[0].username, "octo");
    assert!(
        std::fs::read_to_string(&store)
            .expect("stored")
            .contains("octo:good@github.com")
    );
    assert!(
        ui.flash().contains("logged in as octo@github.com"),
        "{}",
        ui.flash()
    );
    let _ = ui.click("[ Refresh ]").await;
    assert!(ui.shows("✓ Token accepted"));
    assert!(ui.flash().contains("accounts checked"), "{}", ui.flash());

    // A classic token without `repo` is kept, with a warning.
    let account = ui.app.settings.accounts[0].clone();
    let _ = ui
        .send(Message::Settings(settings_view::Message::UpdateToken(
            account,
        )))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(2, "noscope".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(
        ui.flash().contains("token lacks `repo` scope"),
        "{}",
        ui.flash()
    );

    // Someone else's token under a typed user name is refused.
    let _ = ui.click("[ + Add account ]").await;
    fill_login(&mut ui, "github.com", "work", "good").await;
    let error = ui.app.dialog.as_ref().and_then(|d| d.error.clone());
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("belongs to octo") && e.contains("leave it empty")),
        "{error:?}"
    );
    assert_eq!(ui.app.settings.accounts.len(), 1);
}

/// The text `label` on screen nearest to `near`: a refs panel row, not a
/// history badge or the status line.
fn nearest(ui: &Ui, label: &str, near: Point) -> Point {
    let far = |p: Point| (p.x - near.x).hypot(p.y - near.y);
    ui.targets()
        .into_iter()
        .filter(|t| t.label == label)
        .map(|t| t.at)
        .min_by(|a, b| far(*a).total_cmp(&far(*b)))
        .unwrap_or_else(|| panic!("{label} on screen"))
}

/// The refs panel's `feature` and `main` (checked out) rows.
fn feature_and_main(ui: &Ui) -> (Point, Point) {
    let feature = nearest(ui, "feature", Point::ORIGIN);
    (feature, nearest(ui, "main", feature))
}

/// Presses on `from`, moves a little (the drag starts), then onto `to`,
/// through the widgets as drawn after each step. The release is the app's
/// global event listener's, as it might fall outside the source row.
async fn drag_onto(ui: &mut Ui, from: Point, to: Point) {
    for (at, event) in [
        (from, mouse::Event::ButtonPressed(mouse::Button::Left)),
        (
            Point::new(from.x + 10.0, from.y),
            mouse::Event::CursorMoved {
                position: Point::new(from.x + 10.0, from.y),
            },
        ),
        (to, mouse::Event::CursorMoved { position: to }),
    ] {
        let messages: Vec<Message> = {
            let mut sim = ui.simulator();
            sim.point_at(at);
            sim.simulate([
                iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
                iced::Event::Mouse(event),
            ]);
            sim.into_messages().collect()
        };
        let _ = ui.run(messages, false).await;
    }
    let _ = ui.send(Message::DragMoved(to)).await;
}

/// Lets go at `at`: both the widgets and the global listener see it.
async fn release(ui: &mut Ui, at: Point) {
    let event = iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let mut messages: Vec<Message> = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([event.clone()]);
        sim.into_messages().collect()
    };
    messages.extend(global_event(
        event,
        event::Status::Captured,
        window::Id::unique(),
    ));
    let _ = ui.run(messages, false).await;
}

#[tokio::test]
async fn a_branch_dropped_on_the_current_branch_offers_merge_and_rebase() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "-q", "--hard"]);
        repo.git(&["clean", "-fdq"]);
    })
    .await;
    let (feature, main) = feature_and_main(&ui);
    let before = ui.fixture.repo.git(&["rev-parse", "main"]);

    // Let go elsewhere: nothing happens.
    let elsewhere = Point::new(feature.x, feature.y + 200.0);
    drag_onto(&mut ui, feature, elsewhere).await;
    assert!(ui.app.drag.is_some(), "the drag started");
    assert_eq!(ui.app.active_tab().expect("tab").sidebar.drop, Some(false));
    release(&mut ui, elsewhere).await;
    assert!(ui.app.drag.is_none());
    assert!(ui.app.menu.is_none());
    assert_eq!(ui.app.active_tab().expect("tab").sidebar.drop, None);

    // Onto the checked-out branch: its menu, then the merge's confirmation.
    drag_onto(&mut ui, feature, main).await;
    assert!(ui.app.drag.as_ref().is_some_and(|d| d.over));
    assert_eq!(ui.app.active_tab().expect("tab").sidebar.drop, Some(true));
    release(&mut ui, main).await;
    assert!(ui.app.menu.is_some());
    // The release did not click (select) the branch picked up.
    assert_ne!(
        ui.app.active_tab().expect("tab").history.revision(),
        Some("refs/heads/feature")
    );
    assert!(ui.shows("merge feature into main"));
    assert!(ui.shows("rebase main onto feature"));
    let _ = ui.click("merge feature into main").await;
    assert!(ui.app.menu.is_none());
    let dialog = ui.app.dialog.as_ref().expect("merge confirmation");
    assert!(
        dialog.body.iter().any(|l| l.contains("feature")),
        "{:?}",
        dialog.body
    );
    // Not run until confirmed.
    assert_eq!(ui.fixture.repo.git(&["rev-parse", "main"]), before);
}

#[tokio::test]
async fn a_commit_dropped_on_the_current_branch_offers_cherry_pick() {
    let mut ui = Ui::open().await;
    let (_, main) = feature_and_main(&ui);
    let oid: gf_core::model::Oid = ui
        .fixture
        .repo
        .git(&["rev-parse", "main~1"])
        .parse()
        .expect("oid");
    let commit = nearest(&ui, oid.short(), Point::ORIGIN);
    drag_onto(&mut ui, commit, main).await;
    assert!(ui.app.drag.as_ref().is_some_and(|d| d.over));
    release(&mut ui, main).await;
    let pick = format!("cherry-pick {} onto main", oid.short());
    assert!(ui.shows(&pick));
    let _ = ui.click(&pick).await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Cherry-pick")
    );
}

#[tokio::test]
async fn a_click_with_slight_movement_in_scrolled_history_only_selects_the_commit() {
    let mut ui = Ui::open_with(|repo| {
        for i in 0..40 {
            repo.git(&["commit", "--allow-empty", "-m", &format!("history row {i}")]);
        }
    })
    .await;
    let oid: gf_core::model::Oid = ui
        .fixture
        .repo
        .git(&["rev-parse", "main~6"])
        .parse()
        .expect("oid");
    let before_scroll = nearest(&ui, oid.short(), Point::ORIGIN);
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(before_scroll);
        sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -60.0 },
        })]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    let commit = nearest(&ui, oid.short(), Point::ORIGIN);
    assert!(before_scroll.y - commit.y > 6.0, "history scrolled");

    let moved = Point::new(commit.x + 1.0, commit.y);
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(commit);
        sim.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        sim.point_at(moved);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: moved }),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.history.selected(), Some(&oid));
    assert!(ui.app.drag.is_none());
    assert_eq!(tab.sidebar.drop, None);
}

/// If movement and release are delivered together, the release ends the
/// drag even though the motion subscription did not see that batch.
#[tokio::test]
async fn a_commit_picked_up_and_released_in_one_batch_clears_the_drop_hint() {
    let mut ui = Ui::open().await;
    let oid: gf_core::model::Oid = ui
        .fixture
        .repo
        .git(&["rev-parse", "main~1"])
        .parse()
        .expect("oid");
    let commit = nearest(&ui, oid.short(), Point::ORIGIN);
    let slipped = Point::new(commit.x + 10.0, commit.y);
    let released = iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let mut messages: Vec<_> = {
        let mut sim = ui.simulator();
        sim.point_at(commit);
        sim.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        sim.point_at(slipped);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: slipped }),
            released.clone(),
        ]);
        sim.into_messages().collect()
    };
    assert!(
        messages
            .iter()
            .any(|message| matches!(message, Message::History(history::Message::DragCommit(_)))),
        "the press became a drag"
    );
    messages.extend(global_event(
        released,
        event::Status::Captured,
        window::Id::unique(),
    ));
    let _ = ui.run(messages, false).await;
    assert!(ui.app.drag.is_none());
    assert!(ui.app.menu.is_none());
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.sidebar.drop, None);
    assert!(!ui.shows("in the refs panel to cherry-pick"));
    assert_eq!(tab.history.selected(), Some(&oid));
    assert_eq!(tab.code_view, diff_view::Role::Commit);
    assert_eq!(
        tab.commit_diff.source(),
        Some(&crate::features::diff_view::DiffSource::Commit(oid.clone()))
    );
}

#[tokio::test]
async fn esc_cancels_a_drag() {
    let mut ui = Ui::open().await;
    let (feature, main) = feature_and_main(&ui);
    drag_onto(&mut ui, feature, main).await;
    let _ = ui.send(Message::DragCancelled).await;
    assert!(ui.app.drag.is_none());
    release(&mut ui, main).await;
    assert!(ui.app.menu.is_none());
}

#[tokio::test]
async fn leaving_the_window_clears_a_pending_press_and_an_active_drag() {
    let mut ui = Ui::open().await;
    let (feature, main) = feature_and_main(&ui);
    let left = iced::Event::Mouse(mouse::Event::CursorLeft);
    let moved = Point::new(feature.x + 10.0, feature.y);
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(feature);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            left.clone(),
        ]);
        sim.point_at(moved);
        sim.simulate([iced::Event::Mouse(mouse::Event::CursorMoved {
            position: moved,
        })]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    assert!(ui.app.drag.is_none(), "a new press is required");

    drag_onto(&mut ui, feature, main).await;
    assert!(ui.app.drag.is_some());
    let cancelled = global_event(left, event::Status::Ignored, window::Id::unique())
        .expect("leaving the window ends the drag");
    let _ = ui.send(cancelled).await;
    assert!(ui.app.drag.is_none());
    assert_eq!(ui.app.active_tab().expect("tab").sidebar.drop, None);
}

/// ⌘ and `key` pressed, as the key handler sees it.
fn chord_press(key: char, shift: bool) -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: None,
        menu: None,
        nav: None,
        chord: Some(crate::keymap::Chord {
            alt: false,
            shift,
            key,
        }),
    })
}

#[tokio::test]
async fn a_shortcut_moved_in_settings_runs_and_is_named_by_its_new_key() {
    use crate::keymap::Action;
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("KEYBOARD").await;
    assert_eq!(
        ui.app.settings_page.section,
        settings_view::Section::Keyboard
    );
    assert!(ui.shows("⌘J"));
    assert!(!ui.shows("⌘K"));
    let _ = ui
        .send(Message::Settings(settings_view::Message::ChangeKey(
            Action::ToggleLog,
        )))
        .await;
    assert!(ui.shows("press keys…"));

    // A key another shortcut keeps is refused, and the wait goes on.
    let _ = ui.send(chord_press('c', false)).await;
    assert!(ui.shows("✗ ⌘C is kept for copy"));
    let _ = ui.send(chord_press('o', false)).await;
    assert!(ui.shows("✗ ⌘O is already “open or clone a repository”"));

    let _ = ui.send(chord_press('k', false)).await;
    assert_eq!(ui.app.settings_page.capturing, None);
    assert_eq!(
        ui.app.settings.keys.get("command-log").map(String::as_str),
        Some("⌘K")
    );
    assert!(ui.flash().contains("show or hide the command log"));
    assert!(ui.shows("⌘K"));

    // Closed: ⌘K shows the log and the previous key no longer toggles it.
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.app.settings_open);
    let shown = ui.app.state.layout.show_command_log;
    let _ = ui.send(chord_press('j', false)).await;
    assert_eq!(ui.app.state.layout.show_command_log, shown);
    let _ = ui.send(chord_press('k', false)).await;
    assert_eq!(ui.app.state.layout.show_command_log, !shown);

    // Reset: back on ⌘J, and nothing moved is saved.
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::ResetKey(
            Action::ToggleLog,
        )))
        .await;
    assert!(ui.app.settings.keys.is_empty());
    assert!(ui.shows("⌘J"));
    assert!(!ui.shows("⌘K"));
}

#[tokio::test]
async fn without_a_name_and_email_the_commit_box_asks_for_them() {
    let mut ui = Ui::welcome().await;
    // git as on a new machine: no identity in the environment or config.
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("gitconfig");
    std::fs::write(&config, "").expect("gitconfig");
    let env: Vec<_> = ui
        .fixture
        .repo
        .env()
        .into_iter()
        .filter(|(k, _)| !k.starts_with("GIT_AUTHOR_") && !k.starts_with("GIT_COMMITTER_"))
        .chain([(
            "GIT_CONFIG_GLOBAL".to_owned(),
            config.clone().into_os_string(),
        )])
        .collect();
    ui.app.runner = gf_git::GitRunner::new()
        .with_event_bus(ui.app.bus.clone())
        .with_cleared_env()
        .with_env(env);
    let path = ui.fixture.repo.path().to_path_buf();
    let _ = ui.send(Message::Open(path)).await;
    ui.app.active_tab_mut().expect("tab").code_view = diff_view::Role::Local;

    assert!(ui.app.active_tab().expect("tab").commit.identity_missing());
    assert!(ui.shows("⚠ Commit author required"));
    // ⌘⏎ asks for them too, instead of a commit that would fail.
    let _ = ui
        .send(Message::Commit(commit_box::Message::Summary("msg".into())))
        .await;
    let _ = ui.send(Message::Key(Shortcut::Commit)).await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Set commit author")
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;

    let _ = ui.click("[ Set name & email ]").await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "Ada Lovelace".into(),
        )))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            1,
            "ada@example.com".into(),
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none(), "{:?}", ui.app.dialog);
    assert!(
        ui.flash().contains("Ada Lovelace <ada@example.com>"),
        "{}",
        ui.flash()
    );
    assert!(!ui.app.active_tab().expect("tab").commit.identity_missing());
    assert!(!ui.shows("⚠ Commit author required"));
    let saved = std::fs::read_to_string(&config).expect("gitconfig");
    assert!(saved.contains("ada@example.com"), "{saved}");
}

#[tokio::test]
async fn the_system_theme_follows_the_system_mode() {
    use iced::theme::Mode;
    let mut ui = Ui::welcome_with_settings(Fixture::new(), Settings::default());
    assert_eq!(ui.app.settings.appearance.theme, "studio");
    assert_eq!(ui.app.tokens.name, "studio-dark");
    let _ = ui.send(Message::SystemTheme(Mode::Light)).await;
    assert_eq!(ui.app.tokens.name, "studio-light");
    let _ = ui.send(Message::SystemTheme(Mode::Dark)).await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Appearance,
        )))
        .await;
    assert!(ui.shows("System"));
    let _ = ui.click("Classic").await;
    assert_eq!(ui.app.settings.appearance.theme, "system");
    assert_eq!(ui.app.tokens.name, "dark");

    let _ = ui.send(Message::SystemTheme(Mode::Light)).await;
    assert_eq!(ui.app.tokens.name, "light");
    assert_eq!(ui.app.settings.appearance.theme, "system");

    // A chosen preset stays whatever the system does.
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    at_prompt(&mut ui, ":theme classic-light").await;
    let _ = ui.send(Message::SystemTheme(Mode::Dark)).await;
    assert_eq!(ui.app.tokens.name, "light");
    // … and the system mode is still known when following it again.
    at_prompt(&mut ui, ":theme system").await;
    assert_eq!(ui.app.tokens.name, "dark");

    at_prompt(&mut ui, ":theme mono").await;
    assert_eq!(ui.app.tokens.name, "modern-dark");
    let _ = ui.send(Message::SystemTheme(Mode::Light)).await;
    assert_eq!(ui.app.tokens.name, "modern-light");
    assert_eq!(ui.app.settings.appearance.theme, "modern");
}

#[tokio::test]
async fn the_theme_command_saves_the_theme_and_refuses_an_unknown_one() {
    let mut ui = Ui::welcome().await;
    at_prompt(&mut ui, ":theme dark").await;
    assert_eq!(ui.app.tokens.name, "modern-dark");
    assert_eq!(ui.flash(), "theme: Mono Dark");
    let saved = std::fs::read_to_string(ui.app.paths.settings_file()).expect("saved settings");
    assert!(saved.contains("theme = \"modern-dark\""), "{saved}");
    at_prompt(&mut ui, ":theme missing").await;
    assert!(ui.flash().contains("unknown theme missing"));
    assert_eq!(ui.app.tokens.name, "modern-dark");
}

/// Types `line` at the `gf ❯` prompt and runs it.
async fn at_prompt(ui: &mut Ui, line: &str) {
    let _ = ui
        .send(Message::Prompt(prompt::Message::Input(line.into())))
        .await;
    let _ = ui.send(Message::Prompt(prompt::Message::Submit)).await;
}

#[tokio::test]
async fn a_bare_commit_at_the_prompt_goes_to_the_commit_box() {
    let mut ui = Ui::open().await;
    let commits = ui.fixture.repo.git(&["rev-list", "--count", "HEAD"]);
    ui.app.active_tab_mut().expect("tab").code_view = diff_view::Role::Commit;

    at_prompt(&mut ui, "commit").await;
    let tab = ui.app.active_tab().expect("tab");
    assert_eq!(tab.code_view, diff_view::Role::Local);
    assert!(tab.commit.is_empty());
    assert!(!tab.commit.details_open(), "a plain commit needs no Amend");
    assert!(ui.flash().contains("commit box"), "{}", ui.flash());
    // Nothing ran: git would have failed for want of an editor.
    assert_eq!(
        ui.fixture.repo.git(&["rev-list", "--count", "HEAD"]),
        commits
    );

    // `--amend` brings in the last commit's message to edit.
    at_prompt(&mut ui, "commit --amend").await;
    let subject = ui.fixture.repo.git(&["log", "-1", "--format=%B"]);
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.commit.holds(&subject), "{subject:?}");
    assert!(tab.commit.details_open(), "Amend is with the details");
    assert!(ui.flash().contains("Amend"), "{}", ui.flash());

    // With a message, the command runs as typed.
    at_prompt(&mut ui, "commit -m typed").await;
    assert_eq!(
        ui.fixture.repo.git(&["log", "-1", "--format=%s"]).trim(),
        "typed"
    );
}

/// The full path of the git the tests run, found on gf's `PATH`.
fn installed_git() -> PathBuf {
    std::env::split_paths(gf_core::tool_path::tool_path())
        .flat_map(|dir| [dir.join("git"), dir.join("git.exe")])
        .find(|git| git.is_file())
        .expect("tests need git on PATH")
}

#[tokio::test]
async fn the_search_names_settings_as_their_pages_do() {
    use settings_view::{Message as Page, Section, search};
    let mut ui = Ui::open_with(|_| {}).await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    for section in [
        Section::General,
        Section::Editor,
        Section::Git,
        Section::Jira,
    ] {
        let _ = ui.send(Message::Settings(Page::Section(section))).await;
        for (name, _) in search::entries(section) {
            // Only where the system can notify.
            if *name == "notify me about AI agents" && !crate::platform::notify::AVAILABLE {
                continue;
            }
            assert!(ui.shows(&ui.app.tokens.action(name)), "{name}");
        }
    }
}

#[tokio::test]
async fn settings_are_searched_and_a_found_one_opens_its_page() {
    use settings_view::{Message as Page, Section};
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(Page::Search("scrollback".into())))
        .await;
    assert_eq!(ui.app.settings_page.section, Section::Editor);
    assert!(ui.shows("terminal history") && !ui.shows("GENERAL"));

    // A shortcut narrows KEYBOARD's list to itself.
    let _ = ui
        .send(Message::Settings(Page::Search("command log".into())))
        .await;
    ui.click("show or hide the command log").await;
    assert_eq!(ui.app.settings_page.section, Section::Keyboard);
    assert_eq!(
        ui.app.settings_page.key_filter,
        "show or hide the command log"
    );

    // Esc clears the search first, and only then closes Settings.
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(ui.app.settings_open && ui.app.settings_page.search.is_empty());
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(!ui.app.settings_open);
}

#[tokio::test]
async fn settings_change_the_terminal_scrollback() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Editor,
        )))
        .await;
    assert!(ui.shows("10000 lines"), "the default");
    let _ = ui
        .send(Message::Settings(settings_view::Message::EditScrollback))
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Terminal history")
    );
    // Out of range: refused in the dialog.
    for typed in ["50", "lots"] {
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, typed.into())))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(ui.app.dialog.is_some(), "{typed} refused");
    }
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "5,000".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none(), "{:?}", ui.app.dialog);
    assert_eq!(ui.app.settings.terminal.scrollback, 5000);
    assert!(ui.shows("5000 lines"));
    // ⌥ as Meta (at the bottom of the page): off until turned on, then saved.
    assert!(!ui.app.settings.terminal.option_as_meta);
    let _ = ui
        .send(Message::Settings(
            settings_view::Message::ToggleOptionAsMeta,
        ))
        .await;
    assert!(ui.shows("terminal: ⌥ is now the Meta key"), "the flash");
    assert!(
        gf_config::Settings::load(&ui.app.paths.settings_file())
            .expect("saved")
            .terminal
            .option_as_meta
    );
    assert_eq!(
        gf_config::Settings::load(&ui.app.paths.settings_file())
            .expect("saved")
            .terminal
            .scrollback,
        5000
    );
}

#[tokio::test]
async fn settings_take_a_git_program_only_once_it_runs() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Git,
        )))
        .await;
    assert!(ui.shows("ound on your computer"));

    let _ = ui
        .send(Message::Settings(settings_view::Message::EditGit))
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Git gf uses")
    );
    // Not a path: refused in the dialog before anything runs.
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "git2".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_some());

    // A path that does not run as git: asked again, with the reason.
    let missing = std::env::temp_dir().join("gf-no-such-git");
    let typed = missing.display().to_string();
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, typed.clone())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let dialog = ui.app.dialog.as_ref().expect("asked again");
    assert_eq!(dialog.fields[0].value, typed);
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("is not a working Git program")),
        "{:?}",
        dialog.error
    );
    assert_eq!(ui.app.settings.git.executable, None);

    // A working git is saved, and used from the next start.
    let git = installed_git();
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            git.display().to_string(),
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none(), "{:?}", ui.app.dialog);
    assert_eq!(
        ui.app.settings.git.executable.as_deref(),
        Some(git.as_path())
    );
    assert!(ui.flash().contains("restart gf"), "{}", ui.flash());
    assert!(ui.shows("⟳ restart gf to start using"));

    // Emptied: back to git from PATH, which is what runs now.
    let _ = ui
        .send(Message::Settings(settings_view::Message::EditGit))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, String::new())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.settings.git.executable, None);
    assert!(ui.shows("ound on your computer"));
}

#[tokio::test]
async fn without_a_credential_helper_the_login_dialog_stays_with_the_reason() {
    // The test git has no global config at all: no helper.
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::AddAccount))
        .await;
    fill_login(&mut ui, "https://github.com", "me", "tok").await;
    decline_helper(&mut ui).await;
    let dialog = ui.app.dialog.as_ref().expect("still open");
    assert!(
        dialog
            .error
            .as_deref()
            .is_some_and(|e| e.contains("credential helper")),
        "{:?}",
        dialog.error
    );
    assert_eq!(dialog.fields[0].value, "https://github.com", "refilled");
    assert_eq!(dialog.fields[1].value, "me");
    assert!(ui.app.settings.accounts.is_empty());
}

#[tokio::test]
async fn a_login_waiting_for_a_credential_helper_is_made_once_one_is_set() {
    if crate::platform::CREDENTIAL_HELPER.is_none() {
        return;
    }
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::AddAccount))
        .await;
    fill_login(&mut ui, "https://git.example.com", "me", "tok").await;
    let dialog = ui.app.dialog.as_ref().expect("offers a helper");
    assert_eq!(dialog.title, "Let Git save your logins?");
    assert!(
        dialog.confirm_label.ends_with("and log in"),
        "{}",
        dialog.confirm_label
    );
    let Some(super::dialogs::Purpose::UseCredentialHelper {
        then: Some(login), ..
    }) = ui.app.dialog.as_ref().map(|d| d.purpose.clone())
    else {
        panic!("the login waits for the helper");
    };
    assert!(
        !format!("{login:?}").contains("tok"),
        "the token stays out of logs"
    );
    // Stands in for the helper being set (a `store` file, not the keychain).
    let store = with_store_helper(&mut ui);
    ui.app.dialog = None;
    let _ = ui
        .send(Message::SettingsProbed(super::settings::Probed::HelperSet(
            Ok("store".into()),
            Some(login),
        )))
        .await;
    assert_eq!(ui.app.settings.accounts.len(), 1, "logged in");
    assert!(
        std::fs::read_to_string(&store)
            .expect("stored")
            .contains("me:tok@git.example.com")
    );
}

#[tokio::test]
async fn a_service_picked_for_a_failed_login_is_not_kept_but_stays_picked() {
    // No credential helper: the login cannot be saved.
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::AddAccount))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://git.example.com".into(),
        )))
        .await;
    let _ = ui.click("( ) GitLab").await;
    for (i, value) in [(1, "me"), (2, "tok")] {
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(i, value.into())))
            .await;
    }
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    decline_helper(&mut ui).await;
    assert!(
        ui.app.dialog.as_ref().is_some_and(|d| d.error.is_some()),
        "the login failed"
    );
    assert!(
        ui.app.settings.services.is_empty(),
        "nothing kept for the host"
    );
    assert!(ui.shows("(•) GitLab"), "the pick stays for the next try");
}

#[tokio::test]
async fn the_login_dialog_offers_the_open_tab_s_https_server() {
    let mut ui = Ui::open_with(|r| {
        r.git(&[
            "remote",
            "add",
            "hub",
            "https://me@git.example.com:8443/team/app.git",
        ]);
        r.git(&["remote", "add", "ssh", "git@github.com:team/app.git"]);
    })
    .await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::AddAccount))
        .await;
    let dialog = ui.app.dialog.as_ref().expect("dialog");
    assert_eq!(dialog.fields[0].value, "https://git.example.com:8443");
    let offered: Vec<_> = dialog.fields[0]
        .suggestions
        .iter()
        .map(|s| s.value.as_str())
        .collect();
    assert_eq!(
        offered,
        [
            "https://git.example.com:8443",
            "https://github.com",
            "https://gitlab.com"
        ],
        "the tab's HTTPS server first, then the big services"
    );
    let github = &dialog.fields[0].suggestions[1];
    assert_eq!(github.hint, "GitHub", "not offered as the SSH remote");
    // Emptied, the field offers the tab's server and the big services.
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, String::new())))
        .await;
    assert!(ui.shows("[ this tab · hub ]"));
    assert!(ui.shows("[ GitHub ]"), "not pushed out by the tab's server");
    assert!(ui.shows("[ GitLab ]"));

    // An empty or SSH server is refused in place.
    fill_login(&mut ui, "git@github.com:team/app.git", "me", "tok").await;
    let error = ui.app.dialog.as_ref().and_then(|d| d.error.clone());
    assert!(error.is_some_and(|e| e.contains("SSH")));
}

#[tokio::test]
async fn a_push_the_server_refuses_asks_for_a_login_and_pushes_again_with_it() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["commit", "--allow-empty", "-m", "outgoing"]);
    })
    .await;
    let store = with_store_helper(&mut ui);
    let id = ui.app.tabs[0].repo.id();
    let head = ui.fixture.repo.git(&["rev-parse", "HEAD"]);
    // What git says when an HTTPS remote refuses the push.
    let _ = ui
        .send(Message::OpDone {
            repo: id,
            label: "push main".into(),
            kind: OpKind::Push {
                branch: Some("main".into()),
                to: None,
                offer_force: true,
                tags: None,
            },
            result: Err(gf_core::GfError::GitCommand {
                argv: vec!["git".into(), "push".into()],
                exit_code: Some(128),
                stderr: "fatal: Authentication failed for 'https://git.example.com/team/app.git/'"
                    .into(),
            }),
            step: None,
        })
        .await;
    let dialog = ui.app.dialog.as_ref().expect("asks for a login");
    assert_eq!(dialog.title, "Log in to a Git server");
    assert_eq!(dialog.fields[0].value, "https://git.example.com");
    assert_eq!(dialog.confirm_label, "Log in and push main");
    assert!(
        dialog.body[0].contains("push main failed"),
        "{:?}",
        dialog.body
    );

    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(1, "me".into())))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(2, "tok".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;

    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    assert!(
        std::fs::read_to_string(&store)
            .expect("stored")
            .contains("me:tok@git.example.com")
    );
    assert_eq!(ui.app.settings.accounts.len(), 1);
    assert_eq!(
        ui.fixture
            .repo
            .git(&["--git-dir=.git/remote.git", "rev-parse", "main"]),
        head,
        "the push ran again"
    );
}

#[tokio::test]
async fn a_prompt_push_retries_in_its_original_repository_after_switching_tabs() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["commit", "--allow-empty", "-m", "first outgoing"]);
    })
    .await;
    let original = &ui.app.tabs[0].repo;
    let invocation = GitInvocation::new(
        vec!["push".into(), "origin".into(), "main".into()],
        original.cwd().to_path_buf(),
        Some(original.id()),
    );
    let head = ui.fixture.repo.head();
    let other = Fixture::new();
    let remote_before = other
        .repo
        .git(&["--git-dir=.git/remote.git", "rev-parse", "main"]);
    other
        .repo
        .git(&["commit", "--allow-empty", "-m", "second outgoing"]);
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert_eq!(ui.app.active, 1);
    let _ = with_store_helper(&mut ui);

    // The first tab's push finishes after the user has moved to the other tab.
    let _ = ui
        .send(Message::GitFinished {
            invocation,
            result: Err(
                "fatal: Authentication failed for 'https://git.example.com/team/app.git/'".into(),
            ),
        })
        .await;
    let dialog = ui.app.dialog.as_ref().expect("asks for a login");
    assert_eq!(dialog.confirm_label, "Log in and git push origin main");
    fill_login(&mut ui, "https://git.example.com", "me", "tok").await;

    assert_eq!(ui.app.active, 1);
    assert_eq!(
        ui.fixture
            .repo
            .git(&["--git-dir=.git/remote.git", "rev-parse", "main"]),
        head,
        "the original repository's push ran again",
    );
    assert_eq!(
        ui.others[0]
            .repo
            .git(&["--git-dir=.git/remote.git", "rev-parse", "main"]),
        remote_before,
        "the other repository did not push its outgoing commit",
    );
}

#[tokio::test]
async fn a_refused_login_again_offers_the_saved_user_name() {
    let mut ui = Ui::open().await;
    ui.app.settings.remember_account(gf_hosting::Account {
        protocol: "https".into(),
        host: "github.com".into(),
        username: "me".into(),
    });
    let id = ui.app.tabs[0].repo.id();
    let _ = ui
        .send(Message::OpDone {
            repo: id,
            label: "fetch all remotes".into(),
            kind: OpKind::Fetch,
            result: Err(gf_core::GfError::Other(
                "fatal: Authentication failed for 'https://github.com/a/b.git/'".into(),
            )),
            step: None,
        })
        .await;
    let dialog = ui.app.dialog.as_ref().expect("asks for a login");
    assert_eq!(dialog.fields[0].value, "https://github.com");
    assert_eq!(dialog.fields[1].value, "me", "the token is what is missing");
    assert_eq!(dialog.confirm_label, "Log in and fetch all remotes");
}

#[tokio::test]
async fn an_ssh_key_refusal_still_gets_the_failure_report() {
    let mut ui = Ui::open().await;
    let id = ui.app.tabs[0].repo.id();
    let _ = ui
        .send(Message::OpDone {
            repo: id,
            label: "fetch all remotes".into(),
            kind: OpKind::Fetch,
            result: Err(gf_core::GfError::Other(
                "git@github.com: Permission denied (publickey).".into(),
            )),
            step: None,
        })
        .await;
    let dialog = ui.app.dialog.as_ref().expect("failure report");
    assert_eq!(dialog.title, "Authentication failed");
}

/// `https://git.example.com/team/app.git` clones the fixture's remote.
fn example_server(ui: &mut Ui) -> PathBuf {
    let remote = ui.fixture.repo.path().join(".git/remote.git");
    let remote = remote.display().to_string().replace('\\', "/");
    with_global_config(
        ui,
        &format!("[url \"{remote}\"]\n\tinsteadOf = https://git.example.com/team/app.git\n"),
    )
}

#[tokio::test]
async fn editing_a_clone_url_updates_the_suggested_folder_until_it_is_customized() {
    let mut ui = Ui::welcome().await;
    let root = ui._home.path().join("clones");
    let custom = ui._home.path().join("custom");
    ui.app.settings.repos.clone_root = Some(root.clone());
    let _ = ui
        .app
        .clone_dialog("https://git.example.com/team/first.git".into());
    for url in ["", "git@git.example.com:team/second.git"] {
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, url.into())))
            .await;
    }
    let dialog = ui.app.dialog.as_ref().expect("clone dialog");
    assert_eq!(
        crate::widgets::format::expand_tilde(&dialog.fields[1].value),
        root.join("second"),
    );
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            1,
            custom.display().to_string(),
        )))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://git.example.com/team/third.git".into(),
        )))
        .await;
    let dialog = ui.app.dialog.as_ref().expect("clone dialog");
    assert_eq!(
        crate::widgets::format::expand_tilde(&dialog.fields[1].value),
        custom
    );
}

#[tokio::test]
async fn recent_repositories_scroll_past_the_first_ten_on_the_welcome_screen() {
    let mut ui = Ui::welcome().await;
    let last = ui.fixture.repo.path().to_path_buf();
    let last_name = last.file_name().expect("repository name").to_string_lossy();
    let recent = &mut ui.app.state.recent;
    for i in 0..32 {
        recent.insert(i, ui._home.path().join(format!("project-{i:02}")));
    }
    let first = nearest(&ui, "project-00", Point::ORIGIN);
    assert!(!ui.shows(&last_name));
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(first);
        sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -4000.0 },
        })]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    assert!(ui.app.welcome_recent_scroll.offset > 0.0);
    assert!(
        ui.shows("Open repository…"),
        "only the recent list scrolled"
    );
    assert!(!ui.shows("project-00"));

    let at = nearest(&ui, &last_name, Point::ORIGIN);
    let messages = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, false).await;
    assert_eq!(ui.app.tabs.len(), 1, "the last recent repository opened");
    assert_eq!(ui.app.welcome_recent_scroll.offset, 0.0);
}

#[tokio::test]
async fn a_missing_recent_folder_can_be_removed_from_the_welcome_screen() {
    let mut ui = Ui::welcome().await;
    let missing = ui._home.path().join("moved-repository");
    ui.app.state.remember_repo(&missing);
    let _ = ui.send(Message::WindowFocus(true)).await;
    assert!(ui.shows("Missing"));
    assert!(ui.shows("×"));

    // A folder that returns while gf is unfocused can be opened again.
    std::fs::create_dir(&missing).expect("restore the folder");
    let _ = ui.send(Message::WindowFocus(true)).await;
    assert!(!ui.shows("Missing"));
    assert!(!ui.shows("×"));

    std::fs::rename(&missing, missing.with_extension("old")).expect("move the folder again");
    let _ = ui.send(Message::WindowFocus(true)).await;
    let _ = ui.click("×").await;
    assert!(ui.flash().contains("moved-repository"), "removal feedback");
    assert!(!ui.shows("Missing"));
    assert!(!ui.shows("×"));
    assert!(ui.app.tabs.is_empty());
    assert_eq!(
        remembered(&ui).recent,
        [ui.fixture.repo.path().to_path_buf()]
    );
}

#[tokio::test]
async fn welcome_links_open_the_project_and_the_support_inbox() {
    let mut ui = Ui::welcome().await;
    assert!(!ui.shows("⌘L command prompt"));
    assert!(!ui.shows("⌘J command log"));
    assert_eq!(ui.click("GitHub ↗").await.window, 1);
    assert!(ui.shows("Feedback & help"));
    assert_eq!(ui.click(welcome::SUPPORT_EMAIL).await.window, 1);
}

#[tokio::test]
async fn the_welcome_clone_button_accepts_a_url_and_opens_the_clone() {
    let mut ui = Ui::welcome().await;
    let _ = example_server(&mut ui);
    let root = ui._home.path().join("work");
    ui.app.settings.repos.clone_root = Some(root.clone());

    let _ = ui.click("Clone repository…").await;
    let dialog = ui.app.dialog.as_ref().expect("clone dialog");
    assert_eq!(dialog.title, "Clone repository");
    assert!(dialog.fields[0].value.is_empty());
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://git.example.com/team/app.git".into(),
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;

    let dest = root.join("app");
    assert!(dest.join(".git").is_dir());
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.tabs.len(), 1);
    assert_eq!(
        ui.app.tabs[0].repo.cwd(),
        dest.canonicalize()
            .map(gf_test_support::without_verbatim_prefix)
            .expect("clone destination")
    );
}

#[tokio::test]
async fn a_url_typed_in_the_open_window_is_cloned_and_opened() {
    let mut ui = Ui::welcome().await;
    let _ = example_server(&mut ui);
    let _ = ui.send(Message::OpenPicker).await;
    let _ = ui
        .send(Message::Picker(repo_picker::Message::Filter(
            "https://git.example.com/team/app.git".into(),
        )))
        .await;
    assert!(ui.shows("clone repository"));
    assert!(ui.shows("clone from a server"), "not `recent 1/0`");
    let _ = ui
        .send(Message::Picker(repo_picker::Message::Pick(0)))
        .await;
    assert!(ui.app.picker.is_none());
    let dialog = ui.app.dialog.as_ref().expect("asks where to");
    assert_eq!(dialog.title, "Clone repository");
    assert_eq!(
        crate::widgets::format::expand_tilde(&dialog.fields[1].value),
        crate::widgets::format::expand_tilde(gf_config::DEFAULT_CLONE_ROOT).join("app"),
    );

    let dest = ui._home.path().join("work/app");
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            1,
            dest.display().to_string(),
        )))
        .await;
    let fx = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    assert!(
        fx.messages.iter().any(|m| m.starts_with("CloneDone")),
        "runs in the background: {:?}",
        fx.messages
    );
    assert!(ui.app.cloning.is_none(), "done");
    assert!(dest.join(".git").is_dir(), "cloned");
    assert_eq!(ui.app.tabs.len(), 1, "and opened");
    assert_eq!(
        ui.app.tabs[0].repo.cwd(),
        dest.canonicalize()
            .map(gf_test_support::without_verbatim_prefix)
            .expect("dest")
    );
}

#[tokio::test]
async fn a_clone_the_server_refuses_asks_for_a_login_and_clones_with_it() {
    let mut ui = Ui::welcome().await;
    let store = example_server(&mut ui);
    let dest = ui._home.path().join("app");
    let args: Vec<String> = vec![
        "clone".into(),
        "https://git.example.com/team/app.git".into(),
        dest.display().to_string(),
    ];
    // What git says when the server wants a login it was not given.
    let _ = ui
        .send(Message::GitFinished {
            invocation: GitInvocation::new(args, ui._home.path().to_path_buf(), None),
            result: Err(
                "fatal: could not read Username for 'https://git.example.com': \
                 terminal prompts disabled"
                    .into(),
            ),
        })
        .await;
    let dialog = ui.app.dialog.as_ref().expect("asks for a login");
    assert_eq!(dialog.fields[0].value, "https://git.example.com");
    assert!(
        dialog.confirm_label.starts_with("Log in and git clone"),
        "{}",
        dialog.confirm_label
    );
    fill_login(&mut ui, "https://git.example.com", "me", "tok").await;

    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    assert!(
        std::fs::read_to_string(&store)
            .expect("stored")
            .contains("me:tok@git.example.com")
    );
    assert!(dest.join(".git").is_dir(), "the clone ran again");
    assert_eq!(ui.app.tabs.len(), 1, "and opened");
}

#[tokio::test]
async fn a_refused_tag_push_logs_in_and_pushes_the_tag_again() {
    let mut ui = Ui::open_with(|r| {
        r.git(&["tag", "v9"]);
    })
    .await;
    let _ = with_store_helper(&mut ui);
    let id = ui.app.tabs[0].repo.id();
    let _ = ui
        .send(Message::OpDone {
            repo: id,
            label: "push tag v9".into(),
            kind: OpKind::Remote(RemoteOp::PushTag {
                remote: "origin".into(),
                name: "v9".into(),
            }),
            result: Err(gf_core::GfError::Other(
                "fatal: Authentication failed for 'https://git.example.com/a.git/'".into(),
            )),
            step: None,
        })
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.confirm_label.as_str()),
        Some("Log in and push tag v9")
    );
    fill_login(&mut ui, "https://git.example.com", "me", "tok").await;
    assert!(ui.app.dialog.is_none());
    let remote_tags = ui
        .fixture
        .repo
        .git(&["--git-dir=.git/remote.git", "tag", "--list", "v9"]);
    assert_eq!(remote_tags.trim(), "v9", "the tag was pushed");
}

#[tokio::test]
async fn a_running_clone_shows_in_the_status_line_and_esc_cancels_it() {
    let mut ui = Ui::welcome().await;
    let token = gf_git::CancellationToken::new();
    let mut cloning = clone::Cloning::new("clone app".into(), token.clone());
    cloning.progress = gf_git::Progress::parse("Receiving objects:  45% (450/1000)");
    ui.app.cloning = Some(cloning);
    assert!(ui.shows("[ cancel Esc ]"));
    // Its git process counts as running: still no `working` beside it.
    ui.app.busy_since = Some(Instant::now() - Duration::from_secs(5));
    assert!(!ui.shows("working"), "only the clone's own line");
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(token.is_cancelled());

    // git was stopped: say so, ask nothing.
    let dest = ui._home.path().join("app");
    let _ = ui
        .send(Message::CloneDone(Box::new(clone::CloneDone {
            url: "https://git.example.com/team/app.git".into(),
            folder: dest.display().to_string(),
            dest,
            result: Err(gf_core::GfError::Cancelled),
        })))
        .await;
    assert!(ui.app.cloning.is_none());
    assert!(ui.app.dialog.is_none());
    assert!(ui.flash().contains("clone app cancelled"), "{}", ui.flash());
}

#[tokio::test]
async fn a_clone_from_the_open_window_the_server_refuses_logs_in_and_clones_again() {
    let mut ui = Ui::welcome().await;
    let _ = example_server(&mut ui);
    let dest = ui._home.path().join("work/app");
    ui.app.cloning = Some(clone::Cloning::new(
        "clone app".into(),
        gf_git::CancellationToken::new(),
    ));
    let _ = ui
        .send(Message::CloneDone(Box::new(clone::CloneDone {
            url: "https://git.example.com/team/app.git".into(),
            folder: dest.display().to_string(),
            dest: dest.clone(),
            result: Err(gf_core::GfError::Other(
                "fatal: Authentication failed for 'https://git.example.com/team/app.git/'".into(),
            )),
        })))
        .await;
    let dialog = ui.app.dialog.as_ref().expect("asks for a login");
    assert_eq!(dialog.confirm_label, "Log in and clone app");
    fill_login(&mut ui, "https://git.example.com", "me", "tok").await;
    assert!(
        ui.app.dialog.is_none(),
        "{:?}",
        ui.app.dialog.as_ref().map(|d| &d.error)
    );
    assert!(dest.join(".git").is_dir(), "cloned again");
    assert!(ui.app.cloning.is_none());
    assert_eq!(ui.app.tabs.len(), 1, "and opened");
}

#[tokio::test]
async fn settings_accounts_show_the_saved_token_and_notice_when_it_is_gone() {
    let mut ui = Ui::welcome().await;
    let store = with_store_helper(&mut ui);
    let _ = ui.click("[ Settings ⌘, ]").await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    assert!(ui.shows("No accounts yet."));
    assert!(ui.shows("Git's password manager keeps your tokens"));
    let _ = ui.click("[ + Add account ]").await;
    fill_login(&mut ui, "https://gitlab.example.com", "me", "tok").await;
    assert!(ui.app.dialog.is_none());

    assert!(ui.shows("GitLab"), "the service is told by the host");
    assert!(ui.shows("Token saved"));
    assert!(
        !ui.shows("[ Get token ↗ ]"),
        "a saved login needs no token page; the log-in dialog offers it"
    );
    assert!(
        !ui.shows("⚠ Git cannot save logins"),
        "healthy setup needs no warning"
    );

    // The token disappears outside gf (expired and erased by git, or
    // removed by hand): checking saved logins notices the change.
    std::fs::write(&store, "").expect("clear the store");
    let _ = ui.click("[ Refresh ]").await;
    assert!(ui.shows("⚠ No saved token"));
    let _ = ui.click("[ Save token ]").await;
    let dialog = ui.app.dialog.as_ref().expect("log-in dialog");
    assert_eq!(dialog.title, "Update Git token");
    assert_eq!(dialog.fields[0].value, "https://gitlab.example.com");
    assert_eq!(dialog.fields[1].value, "me");
    let link = dialog.link.as_ref().expect("token line");
    assert!(
        link.open.as_ref().is_some_and(|(_, url)| url
            .starts_with("https://gitlab.example.com/-/user_settings/personal_access_tokens")),
        "{link:?}"
    );
    assert!(ui.shows("[ Get token ↗ ]"), "next to where the token goes");
}

#[tokio::test]
async fn settings_allow_two_accounts_on_the_same_host_and_remove_only_the_selected_one() {
    let mut ui = Ui::welcome().await;
    let store = with_store_helper(&mut ui);
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    let _ = ui.click("[ + Add account ]").await;
    fill_login(&mut ui, "https://github.com", "personal", "personal-token").await;
    let _ = ui.click("[ + Add account ]").await;
    let dialog = ui.app.dialog.as_ref().expect("add account dialog");
    assert!(dialog.fields[1].value.is_empty());
    assert!(
        dialog.fields[0]
            .suggestions
            .iter()
            .any(|server| { server.value == "https://github.com" && !server.disabled })
    );
    fill_login(&mut ui, "https://github.com", "work", "work-token").await;
    assert_eq!(ui.app.settings.accounts.len(), 2);
    assert!(ui.shows("personal"));
    assert!(ui.shows("work"));
    // git hands out one of them where a remote names no user: say which.
    assert!(ui.shows("Used by default on github.com"));
    assert!(ui.shows("⚠ Not used by default on github.com"));

    let account = ui.app.settings.accounts[1].clone();
    let _ = ui
        .send(Message::Settings(settings_view::Message::LogOut(account)))
        .await;
    let dialog = ui.app.dialog.as_ref().expect("removal confirmation");
    assert!(dialog.title.contains("work"));
    assert!(dialog.body.iter().any(|line| line.contains("terminal")));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.settings.accounts.len(), 1);
    let saved = std::fs::read_to_string(&store).expect("stored");
    assert!(saved.contains("personal-token"));
    assert!(!saved.contains("work-token"));
    assert!(
        !ui.shows("Not used by default") && !ui.shows("Used by default"),
        "one account: nothing to choose"
    );
}

#[tokio::test]
async fn a_login_git_already_has_is_offered_as_an_account() {
    let mut ui = Ui::open_with(|r| {
        r.git(&[
            "remote",
            "add",
            "hub",
            "https://git.example.com/team/app.git",
        ]);
    })
    .await;
    let store = with_store_helper(&mut ui);
    // Saved from the terminal, not in gf.
    std::fs::write(&store, "https://me:tok@git.example.com\n").expect("store");
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    assert!(ui.shows("─ SERVERS WITHOUT AN ACCOUNT"));
    assert!(ui.shows("Git is already signed in as me"));
    let _ = ui.click("[ Add to gf ]").await;
    assert_eq!(
        ui.app.settings.accounts,
        vec![gf_hosting::Account {
            protocol: "https".into(),
            host: "git.example.com".into(),
            username: "me".into(),
        }]
    );
    assert!(!ui.shows("─ SERVERS WITHOUT AN ACCOUNT"), "now an account");
    assert!(ui.shows("Token saved"));
}

#[tokio::test]
async fn settings_list_servers_the_open_tabs_use_and_log_in_to_one_in_a_click() {
    let mut ui = Ui::open_with(|r| {
        r.git(&[
            "remote",
            "add",
            "hub",
            "https://git.example.com/team/app.git",
        ]);
        r.git(&["remote", "add", "ssh", "git@github.com:team/app.git"]);
    })
    .await;
    let _ = example_server(&mut ui);
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    assert!(ui.shows("─ SERVERS WITHOUT AN ACCOUNT"));
    assert!(ui.shows("─ SSH"));
    assert!(ui.shows("github.com"));
    assert!(
        ui.shows("other") && !ui.shows("server"),
        "the tag names the service as the picker does"
    );
    let _ = ui.click("[ Add login ]").await;
    let dialog = ui.app.dialog.as_ref().expect("log-in dialog");
    assert_eq!(dialog.fields[0].value, "https://git.example.com");

    // The name tells nothing: no token page until the service is picked.
    assert!(ui.shows("(•) other"));
    assert!(!ui.shows("[ Get token ↗ ]"));
    let _ = ui.click("( ) GitLab").await;
    assert!(ui.shows("(•) GitLab"));
    let link = ui.app.dialog.as_ref().and_then(|d| d.link.clone());
    assert!(
        link.as_ref()
            .and_then(|l| l.open.as_ref())
            .is_some_and(|(_, url)| url.starts_with("https://git.example.com/-/user_settings/")),
        "{link:?}"
    );

    // The login is tried on the tab's remote there before it is kept.
    fill_login(&mut ui, "https://git.example.com", "me", "tok").await;
    assert!(ui.app.dialog.is_none());
    assert!(
        ui.flash().contains("unverified: public repo"),
        "{}",
        ui.flash()
    );
    assert!(!ui.shows("─ SERVERS WITHOUT AN ACCOUNT"), "now an account");
    let repository = ui.app.active_tab().expect("open repository").name();
    assert!(ui.shows(&repository));
    let _ = ui.click("[ Refresh ]").await;
    assert!(ui.shows("Token saved"));
    assert!(
        !ui.shows("✓ Connected"),
        "anonymous access does not verify the token"
    );
    assert_eq!(ui.flash(), "↻ accounts checked");
    assert_eq!(
        ui.app
            .settings
            .services
            .get("git.example.com")
            .map(String::as_str),
        Some("gitlab"),
        "the picked service is kept for the host"
    );
    assert!(ui.shows("GitLab"));

    // The tag asks again.
    let _ = ui.click("GitLab").await;
    let dialog = ui.app.dialog.as_ref().expect("service dialog");
    assert_eq!(dialog.title, "Which service is git.example.com?");
    let _ = ui.click("( ) GitHub").await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none());
    assert!(ui.shows("GitHub"));
    assert_eq!(
        ui.app
            .settings
            .services
            .get("git.example.com")
            .map(String::as_str),
        Some("github")
    );
}

#[tokio::test]
async fn the_log_in_dialog_guesses_the_service_again_as_the_server_is_typed() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    let _ = ui.click("[ + Add account ]").await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://gitlab.example.com".into(),
        )))
        .await;
    // The name tells the service: it is picked, and can be changed.
    assert!(ui.shows("(•) GitLab"));
    assert!(ui.shows("( ) GitHub"));
    assert!(ui.shows("GitLab: use a token"));
    assert!(ui.shows("[ Get token ↗ ]"));

    // A name that tells nothing asks.
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://git.example.com".into(),
        )))
        .await;
    assert!(ui.shows("(•) other"));
    assert!(!ui.shows("[ Get token ↗ ]"));
    // A pick holds while other fields are typed in.
    let _ = ui.click("( ) GitLab").await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(1, "me".into())))
        .await;
    assert!(ui.shows("(•) GitLab"));
    assert!(ui.shows("GitLab: use a token"));
    // Another server guesses again.
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://github.com".into(),
        )))
        .await;
    assert!(ui.shows("(•) GitHub"));
    let link = ui.app.dialog.as_ref().and_then(|d| d.link.clone());
    assert!(
        link.as_ref()
            .and_then(|l| l.open.as_ref())
            .is_some_and(|(_, url)| url.starts_with("https://github.com/settings/tokens/new")),
        "{link:?}"
    );

    // A name that misleads is corrected in place.
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://github.corp.example".into(),
        )))
        .await;
    assert!(ui.shows("(•) GitHub"));
    let _ = ui.click("( ) GitLab").await;
    assert!(ui.shows("GitLab: use a token"));
}

#[tokio::test]
async fn login_presets_offer_full_urls_and_changing_the_server_clears_the_token() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    let _ = ui.click("[ + Add account ]").await;
    let dialog = ui.app.dialog.as_ref().expect("login");
    assert_eq!(dialog.fields[0].label, "Server URL");
    assert_eq!(
        dialog.fields[0].placeholder,
        "github.com or https://git.example.com"
    );
    assert!(dialog.link.is_none());
    let _ = ui.click("[ GitHub ]").await;
    let dialog = ui.app.dialog.as_ref().expect("server selected");
    assert_eq!(dialog.fields[0].value, "https://github.com");
    assert!(dialog.link.as_ref().is_some_and(|link| link.open.is_some()));

    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(2, "token".into())))
        .await;
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://github.com/".into(),
        )))
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().expect("login").fields[2].value,
        "token"
    );
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            "https://gitlab.com".into(),
        )))
        .await;
    assert!(
        ui.app.dialog.as_ref().expect("login").fields[2]
            .value
            .is_empty()
    );
    assert!(ui.shows("GitLab: use a token"));
}

#[tokio::test]
async fn a_press_elsewhere_in_the_dialog_closes_the_dropped_down_suggestions() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    let _ = ui.click("[ + Add account ]").await;
    let open = |ui: &Ui| ui.app.dialog.as_ref().is_some_and(|d| d.suggestions_open());

    let _ = ui.click("▾").await;
    assert!(open(&ui));
    // A press on another part of the card closes the list.
    let _ = ui.click("Log in to a Git server").await;
    assert!(!open(&ui), "closed by a press beside it");
    assert!(ui.shows("▾"));

    // The ▾ is not "elsewhere": it still closes what it opened.
    let _ = ui.click("▾").await;
    assert!(open(&ui));
    let _ = ui.click("▴").await;
    assert!(!open(&ui), "the ▾ closes it rather than reopening it");

    // A press on another button closes it and still does its work.
    let _ = ui.click("▾").await;
    let _ = ui.click("[ Save login ⏎ ]").await;
    assert!(!open(&ui));
    let dialog = ui.app.dialog.as_ref().expect("still open: nothing typed");
    assert!(dialog.error.is_some(), "the press still tried to log in");
}

#[tokio::test]
async fn settings_offer_to_set_a_credential_helper_when_git_has_none() {
    let Some((helper, name)) = crate::platform::CREDENTIAL_HELPER else {
        return;
    };
    let mut ui = Ui::welcome().await;
    let config = ui._home.path().join("gitconfig");
    std::fs::write(&config, "").expect("gitconfig");
    ui.app.runner = ui
        .app
        .runner
        .clone()
        .with_env([("GIT_CONFIG_GLOBAL", config.clone().into_os_string())]);
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    assert!(ui.shows("⚠ Git cannot save logins"));
    let _ = ui.click(&format!("[ Use {name} ]")).await;
    let dialog = ui.app.dialog.as_ref().expect("asks first");
    assert_eq!(dialog.severity, dialog::Severity::Change);
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let written = std::fs::read_to_string(&config).expect("config");
    assert!(written.contains(helper), "{written}");
    assert!(!ui.shows("⚠ Git cannot save logins"));
}

#[tokio::test]
async fn the_credential_helper_is_checked_for_every_server_in_use() {
    let mut ui = Ui::open_with(|r| {
        r.git(&[
            "remote",
            "add",
            "hub",
            "https://git.example.com/team/app.git",
        ]);
    })
    .await;
    // A helper only for github.com: git.example.com has none.
    let config = ui._home.path().join("gitconfig");
    let store = ui._home.path().join("credentials");
    let store = store.display().to_string().replace('\\', "/");
    std::fs::write(
        &config,
        format!("[credential \"https://github.com\"]\n\thelper = store --file={store}\n"),
    )
    .expect("gitconfig");
    ui.app.runner = ui
        .app
        .runner
        .clone()
        .with_env([("GIT_CONFIG_GLOBAL", config.into_os_string())]);
    ui.app.settings.remember_account(gf_hosting::Account {
        protocol: "https".into(),
        host: "github.com".into(),
        username: "me".into(),
    });
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Accounts,
        )))
        .await;
    assert!(
        ui.shows("⚠ Git cannot save logins for git.example.com yet."),
        "the account's server has one; the remote's does not"
    );
}

#[tokio::test]
async fn settings_set_and_reset_the_clone_folder() {
    let mut ui = Ui::open().await;
    let clone_root = ui._home.path().join("My repositories");
    let url = "git@git.example.com:team/app.git";
    let default_root = crate::widgets::format::expand_tilde(gf_config::DEFAULT_CLONE_ROOT);

    for (entered, expected) in [
        (clone_root.display().to_string(), clone_root.as_path()),
        (String::new(), default_root.as_path()),
    ] {
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui.click("GENERAL").await;
        assert!(ui.shows("folder for cloned repositories"));
        let change_clone = ui
            .targets()
            .into_iter()
            .find(|target| target.label == "[ Change ]")
            .expect("the clone card's change button");
        let _ = ui.click_at(&change_clone, mouse::Button::Left).await;
        assert_eq!(
            ui.app.dialog.as_ref().expect("folder dialog").title,
            "Folder for cloned repositories"
        );
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, entered)))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
        assert_eq!(
            saved.repos.clone_root.as_deref(),
            (expected == clone_root).then_some(clone_root.as_path())
        );

        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui.send(Message::OpenPicker).await;
        let _ = ui
            .send(Message::Picker(repo_picker::Message::Filter(url.into())))
            .await;
        let _ = ui
            .send(Message::Picker(repo_picker::Message::Pick(0)))
            .await;
        let dialog = ui.app.dialog.as_ref().expect("clone dialog");
        assert_eq!(
            crate::widgets::format::expand_tilde(&dialog.fields[1].value),
            expected.join("app"),
        );
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
    }
}

#[tokio::test]
async fn settings_change_tools_font_size_and_confirmations_by_clicking() {
    let mut ui = Ui::welcome().await;
    ui.app.settings.confirm.skip = vec!["checkout".into(), "stash-pop".into()];
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;

    let _ = ui.click("EDITOR & TERMINAL").await;
    assert!(ui.shows("gf's built-in terminal"));
    // None found: the dropdown offers automatic and a command.
    let _ = ui.send(Message::EditorsFound(Vec::new())).await;
    let _ = ui.click("[ none found ▾ ]").await;
    assert!(ui.app.settings_page.editor_open);
    // The list is an overlay: its lines are picked by message.
    let _ = ui
        .send(Message::Settings(settings_view::Message::PickEditor(
            settings_view::EditorPick::Custom,
        )))
        .await;
    assert!(!ui.app.settings_page.editor_open);
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Editor command")
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(
        ui.app.dialog.as_ref().is_some_and(|d| d.error.is_some()),
        "a command is required"
    );
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, "cursor".into())))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(ui.app.settings.editor.app, "cursor");
    assert!(
        ui.shows("runs `cursor <path>`"),
        "no editor found: a command"
    );

    let _ = ui.click("APPEARANCE").await;
    let size = ui.app.settings.appearance.font_size;
    let _ = ui.click("[ + ]").await;
    assert_eq!(ui.app.settings.appearance.font_size, size + 1);
    assert!((ui.app.tokens.font_size - f32::from(size + 1)).abs() < f32::EPSILON);

    let _ = ui.click("GENERAL").await;
    assert!(ui.shows("popping a stash"));
    let _ = ui.click("[ Ask again ]").await;
    assert_eq!(ui.app.settings.confirm.skip, ["stash-pop"]);
    let _ = ui.click("[ Ask again for all ]").await;
    assert!(ui.app.settings.confirm.skip.is_empty());
    assert!(ui.shows("gf asks every time"));

    let saved = Settings::load(&ui.app.paths.settings_file()).expect("saved settings");
    assert_eq!(saved.editor.app, "cursor");
}

#[tokio::test]
async fn the_external_editor_is_picked_from_those_found_and_named_in_menus() {
    use crate::platform::editors::Found;
    let mut ui = a_txt_shown().await;
    // Nothing found and nothing chosen: ⌘⇧A shows the setting, and why.
    let _ = ui.send(Message::EditorsFound(Vec::new())).await;
    let _ = ui.send(Message::Key(Shortcut::OpenInEditor)).await;
    assert!(ui.app.settings_open);
    assert!(ui.app.settings_page.editor_open, "the list dropped down");
    assert!(ui.shows("⚠ no editor found installed — choose one or type its command"));
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;

    // Found ones are offered by name; the first is used until one is picked.
    let apps = tempfile::tempdir().expect("apps");
    let found = |name: &str| Found {
        name: name.into(),
        path: apps.path().join(format!("{name}.app")),
    };
    for name in ["Visual Studio Code", "Zed"] {
        std::fs::create_dir(apps.path().join(format!("{name}.app"))).expect("app");
    }
    let both = vec![found("Visual Studio Code"), found("Zed")];
    let _ = ui.send(Message::EditorsFound(both.clone())).await;
    let _ = ui.right_click("a.txt").await;
    assert!(ui.shows("open in Visual Studio Code"));
    let _ = ui.click("open in Visual Studio Code").await;
    assert!(ui.app.menu.is_none());
    assert!(!ui.app.settings_open, "it opened: nothing to ask");

    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("EDITOR & TERMINAL").await;
    assert!(ui.shows("picked automatically · opens with ⌘⇧A"));
    let _ = ui.click("[ Visual Studio Code ▾ ]").await;
    // It looks again as it drops down (tests find none); the list follows.
    let _ = ui.send(Message::EditorsFound(both)).await;
    let options = ui.app.editor_row().options;
    let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "automatic",
            "Visual Studio Code",
            "Zed",
            "change location…",
            "custom command…"
        ]
    );
    assert!(options[0].current, "nothing chosen yet");
    let _ = ui
        .send(Message::Settings(settings_view::Message::PickEditor(
            options[2].pick.clone(),
        )))
        .await;
    assert_eq!(ui.app.settings.editor.app, "Zed");
    assert!(!ui.app.settings_page.editor_open);
    assert!(ui.shows("[ Zed ▾ ]"));
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.right_click("a.txt").await;
    assert!(ui.shows("open in Zed"));

    // Gone since it was found: the setting again, with the reason.
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    std::fs::remove_dir(apps.path().join("Zed.app")).expect("uninstall");
    let _ = ui.send(Message::Key(Shortcut::OpenInEditor)).await;
    let error = ui.app.settings_page.editor_error.clone();
    assert!(error.is_some_and(|e| e.contains("could not open in Zed")));
    assert!(ui.app.settings_page.editor_open);

    // Moved: its path is set by hand, checked, and used from then on.
    let _ = ui
        .send(Message::Settings(settings_view::Message::CloseEditors))
        .await;
    let moved = apps.path().join("Tools").join("Zed.app");
    std::fs::create_dir_all(&moved).expect("moved");
    assert!(ui.shows("not found here — change location… in the list"));
    let _ = ui
        .send(Message::Settings(settings_view::Message::PickEditor(
            settings_view::EditorPick::Location,
        )))
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Zed location")
    );
    let typed = |p: &std::path::Path| p.display().to_string();
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(
            0,
            typed(&apps.path().join("nowhere.app")),
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let error = ui.app.dialog.as_ref().and_then(|d| d.error.clone());
    assert!(
        error.is_some_and(|e| e.starts_with("nothing at")),
        "checked"
    );
    let _ = ui
        .send(Message::Dialog(dialog::Message::Field(0, typed(&moved))))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(ui.app.dialog.is_none());
    assert_eq!(
        ui.app.settings.editor.path.as_deref(),
        Some(moved.as_path())
    );
    let note = format!(
        "at {} · opens with ⌘⇧A",
        crate::widgets::format::tilde(&moved)
    );
    assert!(ui.shows(&note), "the path is said once it is the user's");
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.send(Message::Key(Shortcut::OpenInEditor)).await;
    assert!(!ui.app.settings_open, "opened from where it was put");

    // Another editor picked: the path was Zed's, so it goes.
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::PickEditor(
            settings_view::EditorPick::Named("Visual Studio Code".into()),
        )))
        .await;
    assert_eq!(ui.app.settings.editor.path, None);
}

#[tokio::test]
async fn settings_say_when_git_is_missing() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    assert!(!ui.shows("git was not found"));
    let _ = ui.send(Message::GitChecked(false)).await;
    assert!(ui.shows("⚠ git was not found"));
}

/// Left inside the shell (the list of shells is on its right).
const SHELL_X: f32 = 40.0;

/// The shell panel's redraw button, at the panel's header row.
fn terminal_header(ui: &Ui) -> Target {
    ui.targets()
        .into_iter()
        .find(|t| t.label == "↻")
        .expect("terminal header")
}

/// Moves the pointer over the shown shell and runs what that sends (the
/// shell takes its widget's size on an event).
async fn hover_shell(ui: &mut Ui) {
    let header = terminal_header(ui);
    move_over(ui, Point::new(SHELL_X, header.at.y + 46.0)).await;
}

/// Moves the pointer to `inside` and runs what that sends.
async fn move_over(ui: &mut Ui, inside: Point) {
    let messages: Vec<Message> = {
        let mut sim = ui.simulator();
        sim.point_at(inside);
        sim.simulate([iced::Event::Mouse(mouse::Event::CursorMoved {
            position: inside,
        })]);
        let _ = sim.frame(&ui.app.theme());
        sim.into_messages().collect()
    };
    for m in messages {
        let _ = ui.send(m).await;
    }
}

#[test]
fn a_shell_takes_the_height_set_in_another_tab_when_shown() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        // Frames drawn to compare clicks would take the shell's size and
        // drop what it sends; here only the hovers lay it out.
        ui.measure = false;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        hover_shell(&mut ui).await;
        let first = ui.app.tabs[0]
            .terminal
            .layout_size()
            .expect("first laid out");

        let other = Fixture::new();
        let path = other.repo.path().to_owned();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        hover_shell(&mut ui).await;
        let _ = ui
            .send(Message::Resize(Divider::Terminal, Resize::Start))
            .await;
        let _ = ui
            .send(Message::Resize(Divider::Terminal, Resize::Moved(40.0)))
            .await;
        let _ = ui
            .send(Message::Resize(Divider::Terminal, Resize::Done))
            .await;
        hover_shell(&mut ui).await;
        let second = ui.app.tabs[1]
            .terminal
            .layout_size()
            .expect("second laid out");
        assert!(second.height < first.height, "{second:?} {first:?}");

        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        hover_shell(&mut ui).await;
        let shown = ui.app.tabs[0]
            .terminal
            .layout_size()
            .expect("first laid out");
        assert_eq!(shown, second, "the first tab's shell kept {first:?}");
    });
}

#[test]
fn the_terminal_moves_to_a_repository_tab_and_back_with_the_same_shell() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        ui.measure = false;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        hover_shell(&mut ui).await;
        let shell = &ui.app.tabs[0].terminal;
        let id = shell.id().expect("shell started");
        let panel_size = shell.layout_size().expect("panel laid out");
        assert!(shell.in_panel());
        assert!(!ui.app.tabs[0].terminal.has_tab());

        let _ = ui.click("⛶").await;
        hover_shell(&mut ui).await;
        let shell = &ui.app.tabs[0].terminal;
        let tab_size = shell.layout_size().expect("tab laid out");
        assert!(
            tab_size.height > panel_size.height,
            "{tab_size:?} {panel_size:?}"
        );
        assert!(shell.tab_selected());
        assert_eq!(shell.id(), Some(id));
        assert!(ui.app.terminal_has_focus());

        let _ = ui.click("● WORKING TREE").await;
        let shell = &ui.app.tabs[0].terminal;
        assert!(shell.has_tab());
        assert!(!shell.visible());
        assert_eq!(shell.id(), Some(id));
        assert!(!ui.app.terminal_has_focus());

        let _ = ui.click("▣ TERMINAL").await;
        assert!(ui.app.tabs[0].terminal.tab_selected());
        let other = Fixture::new();
        let path = other.repo.path().to_owned();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        assert!(!ui.app.tabs[1].terminal.has_tab());
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        assert!(ui.app.tabs[0].terminal.tab_selected());
        assert!(ui.app.terminal_has_focus());

        let _ = ui.click("❐").await;
        hover_shell(&mut ui).await;
        let shell = &ui.app.tabs[0].terminal;
        assert!(shell.in_panel());
        assert!(!shell.has_tab());
        assert_eq!(shell.layout_size(), Some(panel_size));
        assert_eq!(shell.id(), Some(id));
        assert!(ui.app.terminal_has_focus());

        let _ = ui.send(Message::Key(Shortcut::MoveTerminal)).await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert!(!ui.app.tabs[0].terminal.visible());
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert!(ui.app.tabs[0].terminal.tab_selected());
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                id,
                iced_term::BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Exit),
            )))
            .await;
        assert!(!ui.app.tabs[0].terminal.has_tab());
        assert!(!ui.app.terminal_has_focus());
    });
}

#[test]
fn the_new_menu_opens_terminals_and_their_tab_closes_them() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.app.state.layout.terminal_in_tab = true;
        ui.measure = false;
        assert!(!ui.shows("▣ TERMINAL"));
        for _ in 0..2 {
            let _ = ui.send(Message::Key(Shortcut::New)).await;
            assert!(ui.app.menu.is_some());
            let _ = ui
                .send(Message::KeyInput(focus::KeyInput {
                    shortcut: None,
                    menu: Some(context_menu::Key::Char('t')),
                    nav: None,
                    chord: None,
                }))
                .await;
            assert!(ui.app.menu.is_none());
        }
        assert!(ui.app.tabs[0].terminal.tab_selected());
        assert!(ui.app.tabs[0].terminal.list_shown(), "two shells");
        if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
            ui.shoot(dir.as_ref(), "terminal-tab");
        }

        // In front or behind, the view behind it stays.
        let _ = ui.click("● WORKING TREE").await;
        let repo = ui.app.tabs[0].repo.id();
        let _ = ui.app.close_shells(repo);
        assert!(!ui.app.tabs[0].terminal.has_shells());
        assert!(!ui.shows("▣ TERMINAL"));
        assert_eq!(ui.app.tabs[0].code_view, diff_view::Role::Local);
    });
}

#[tokio::test]
async fn the_maximized_shell_stays_when_opening_a_worktree_and_coming_back() {
    let mut ui = Ui::open().await;
    ui.terminal_in_panel();
    ui.measure = false;
    let folder = tempfile::tempdir().expect("worktree parent");
    let path = folder
        .path()
        .canonicalize()
        .map(gf_test_support::without_verbatim_prefix)
        .expect("worktree parent path")
        .join("wt");
    ui.fixture.repo.git(&[
        "worktree",
        "add",
        "-q",
        path.to_str().expect("path"),
        "feature",
    ]);
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    let _ = ui.click("⛶").await;
    assert!(ui.app.tabs[0].terminal.tab_selected());

    // Picking the card from the keyboard and opening it.
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Select(path.clone())))
        .await;
    assert!(
        ui.app.tabs[0].terminal.tab_selected(),
        "selecting a worktree card must not pull the maximized shell away"
    );
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Act(
            worktrees::Action::Open,
        )))
        .await;
    assert_eq!(ui.app.active, 1);
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert!(ui.app.tabs[0].terminal.tab_selected());
    assert!(ui.app.terminal_has_focus());
}

#[tokio::test]
async fn one_click_on_a_worktree_open_in_another_tab_switches_to_it() {
    let mut ui = Ui::open().await;
    ui.measure = false;
    let folder = tempfile::tempdir().expect("worktree parent");
    let path = folder
        .path()
        .canonicalize()
        .map(gf_test_support::without_verbatim_prefix)
        .expect("worktree parent path")
        .join("wt");
    ui.fixture.repo.git(&[
        "worktree",
        "add",
        "-q",
        path.to_str().expect("path"),
        "feature",
    ]);
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let home = ui.app.tabs[0].repo.cwd().to_path_buf();

    // No tab shows it yet: one click opens it in a new tab.
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Click(path.clone())))
        .await;
    assert_eq!(ui.app.tabs.len(), 2, "one click opens a new tab");
    assert_eq!(ui.app.active, 1);

    // Both trees have tabs now: one click goes either way.
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Click(home)))
        .await;
    assert_eq!(ui.app.active, 0);
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::Click(path)))
        .await;
    assert_eq!(ui.app.active, 1);
    assert_eq!(ui.app.tabs.len(), 2);
}

#[test]
fn terminals_keep_their_shell_and_worktree_when_switching_panels_and_tabs() {
    // The desktop event thread enters Tokio for tasks but is not an async worker.
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let first = ui.app.tabs[0].terminal.id().expect("first shell");
        let header = terminal_header(&ui);
        // Returning to the shell after releasing in the header must not extend a selection.
        {
            use iced_term::{BackendCommand, Event::BackendCall};
            // Past the terminal cards on the left, inside the shell.
            let inside = Point::new(SHELL_X, header.at.y + 46.0);
            let mut sim = ui.simulator();
            sim.point_at(inside);
            sim.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))]);
            sim.point_at(header.at);
            sim.simulate([iced::Event::Mouse(mouse::Event::ButtonReleased(
                mouse::Button::Left,
            ))]);
            sim.point_at(inside);
            sim.simulate([iced::Event::Mouse(mouse::Event::CursorMoved {
                position: inside,
            })]);
            let mut messages = sim.into_messages();
            assert!(messages.any(|m| matches!(
                m,
                Message::Terminal(BackendCall(_, BackendCommand::SelectStart(_, _)))
            )));
            assert!(!messages.any(|m| matches!(
                m,
                Message::Terminal(BackendCall(_, BackendCommand::SelectUpdate(_)))
            )));
        }
        let divider = (1..40)
            .map(|offset| Point::new(header.at.x, header.at.y - offset as f32))
            .find(|&at| {
                ui.press(at, mouse::Button::Left)
                    .iter()
                    .any(|m| matches!(m, Message::Resize(Divider::Terminal, Resize::Start)))
            })
            .expect("terminal divider");
        let before = ui.app.state.layout.terminal_height;
        let _ = ui
            .drag_through(divider, Point::new(divider.x, divider.y - 65.0))
            .await;
        let grown = ui.app.state.layout.terminal_height;
        assert!(grown > before);
        assert_eq!(remembered(&ui).layout.terminal_height, grown);
        let _ = ui
            .send(Message::Resize(Divider::Terminal, Resize::Start))
            .await;
        let _ = ui
            .send(Message::Resize(Divider::Terminal, Resize::Moved(65.0)))
            .await;
        let _ = ui
            .send(Message::Resize(Divider::Terminal, Resize::Done))
            .await;
        assert!((ui.app.state.layout.terminal_height - before).abs() < f32::EPSILON);
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert!(!ui.app.tabs[0].terminal.visible());
        assert!(
            !ui.app.shows_prompt(),
            "closing the shell leaves the prompt hidden"
        );
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(first));

        let other = Fixture::new();
        let path = other.repo.path().to_owned();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path.clone())).await;
        assert!(!ui.app.tabs[1].terminal.visible());
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let second = ui.app.tabs[1].terminal.id().expect("second shell");
        assert_ne!(first, second);

        let mut changes = ui.app.bus.subscribe();
        for (id, name) in [(first, "first-marker"), (second, "second-marker")] {
            let cmd = format!("echo terminal > {name}\r");
            let _ = ui
                .send(Message::Terminal(iced_term::Event::BackendCall(
                    id,
                    iced_term::BackendCommand::Write(cmd.into_bytes()),
                )))
                .await;
        }
        let first_dir = ui.fixture.repo.path();
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while !first_dir.join("first-marker").exists() || !path.join("second-marker").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("each PTY runs commands in its worktree");
        assert!(!path.join("first-marker").exists());
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let event = changes.recv().await.expect("watcher event");
                if matches!(
                    event,
                    CoreEvent::WorkTreeChanged { .. } | CoreEvent::IndexChanged(_)
                ) {
                    let _ = ui.send(Message::Core(event)).await;
                    if ui.app.tabs[1]
                        .snapshot
                        .as_ref()
                        .expect("loaded")
                        .status
                        .entries
                        .iter()
                        .any(|entry| entry.path() == std::path::Path::new("second-marker"))
                    {
                        break;
                    }
                }
            }
        })
        .await
        .expect("the active tab shows the shell-created file");

        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        assert!(ui.app.tabs[0].terminal.visible());
        let _ = terminal_header(&ui);

        // Consume the actual exit notification, then ensure a late event from
        // the old shell cannot close a newly opened session.
        let subscription = ui.app.tabs[0]
            .terminal
            .subscriptions()
            .next()
            .expect("running");
        let mut events = iced::advanced::subscription::into_recipes(subscription)
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                first,
                iced_term::BackendCommand::Write(b"exit 3\r".to_vec()),
            )))
            .await;
        tokio::time::timeout(Duration::from_secs(15), async {
            while ui.app.tabs[0].terminal.id().is_some() {
                let event = events.next().await.expect("shell event");
                let _ = ui.send(Message::Terminal(event)).await;
            }
        })
        .await
        .expect("shell exit");
        drop(events);
        // An ended shell goes, even with a failing status; it was the last.
        assert!(!ui.app.tabs[0].terminal.visible());
        let _ = ui
            .send(Message::Terminals(crate::features::terminal::Message::New))
            .await;
        let reopened = ui.app.tabs[0].terminal.id().expect("new shell");
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                first,
                iced_term::BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Exit),
            )))
            .await;
        assert_ne!(reopened, first);
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(reopened));
    });
}

// POSIX job control tells which program holds a shell.
#[cfg(unix)]
#[test]
fn terminal_list_starts_shows_and_closes_shells() {
    use crate::features::terminal::{self, Job};
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = crate::platform::shell_name();
        let first = ui.app.tabs[0].terminal.id().expect("first shell");
        // One shell: no list; the title names it (VS Code's single terminal).
        assert!(ui.shows(&format!("─ TERMINAL · {shell} ")));
        assert!(!ui.app.tabs[0].terminal.list_shown());

        // The header's `+`: the lowest one (the refs panel has its own).
        let plus = ui
            .targets()
            .into_iter()
            .filter(|t| t.label.trim() == "+")
            .max_by(|a, b| a.at.y.total_cmp(&b.at.y))
            .expect("the terminal header's +");
        let _ = ui.click_at(&plus, mouse::Button::Left).await;
        let second = ui.app.tabs[0].terminal.id().expect("second shell");
        assert_ne!(first, second);
        assert!(ui.app.tabs[0].terminal.list_shown());
        assert!(ui.shows("─ TERMINAL "));
        assert_eq!(
            ui.targets()
                .iter()
                .filter(|t| t.label.trim() == shell)
                .count(),
            2,
            "a line per shell"
        );

        // A click on the other shell's line shows it and keeps the keys
        // in the shell: no panel gets the accent border.
        assert!(ui.app.terminal_has_focus());
        let line = ui
            .targets()
            .into_iter()
            .filter(|t| t.label.trim() == shell)
            .min_by(|a, b| a.at.y.total_cmp(&b.at.y))
            .expect("the first shell's line");
        let _ = ui.click_at(&line, mouse::Button::Left).await;
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(first));
        assert!(ui.app.terminal_has_focus(), "the shell keeps the keys");
        assert_eq!(ui.app.framed_pane(), None, "no panel is framed");
        let _ = ui
            .send(Message::Key(Shortcut::CycleTerminal { back: false }))
            .await;
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(second));

        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                second,
                iced_term::BackendCommand::Write(b"sleep 30\r".to_vec()),
            )))
            .await;
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let job = ui.app.tabs[0]
                    .terminal
                    .session(second)
                    .map(|s| s.current_job());
                if job == Some(Job::Running(Some("sleep".into()))) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("sleep takes the PTY foreground");
        assert_eq!(
            ui.app.tabs[0].terminal.session(second).map(|s| s.job()),
            Some(Job::Idle),
            "the list's cached status has not seen the program"
        );

        // A running program: the header's × asks before stopping it.
        let _ = ui
            .send(Message::Terminals(terminal::Message::Close(second)))
            .await;
        assert!(ui.shows("`sleep` is still running in this terminal."));
        let _ = ui.send(Message::TerminalJobs).await;
        assert_eq!(
            ui.app.tabs[0].terminal.session(second).map(|s| s.job()),
            Some(Job::Running(Some("sleep".into()))),
            "a refresh updates the list"
        );
        let _ = ui.click("[ Close ]").await;
        assert!(ui.app.dialog.is_none());
        assert!(ui.app.tabs[0].terminal.session(second).is_none());
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(first));

        // `exit` in the last shell takes the panel along, back to gf's prompt.
        let subscription = ui.app.tabs[0]
            .terminal
            .subscriptions()
            .next()
            .expect("running");
        let mut events = iced::advanced::subscription::into_recipes(subscription)
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                first,
                iced_term::BackendCommand::Write(b"exit\r".to_vec()),
            )))
            .await;
        tokio::time::timeout(Duration::from_secs(15), async {
            while ui.app.tabs[0].terminal.visible() {
                let event = events.next().await.expect("shell event");
                let _ = ui.send(Message::Terminal(event)).await;
            }
        })
        .await
        .expect("the shell exits");
        assert!(ui.app.tabs[0].terminal.session(first).is_none());
        assert!(!ui.app.tabs[0].terminal.visible());
    });
}

#[cfg(unix)]
#[test]
fn shells_split_side_by_side_from_the_key_the_header_and_the_menu() {
    use crate::features::terminal;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let first = ui.app.tabs[0].terminal.id().expect("first shell");
        // ⌘\ from inside the shell: another one beside it.
        let _ = ui.send(Message::Key(Shortcut::SplitTerminal)).await;
        let second = ui.app.tabs[0].terminal.id().expect("split");
        assert_ne!(first, second);
        let term = &ui.app.tabs[0].terminal;
        assert!(
            term.in_view(first) && term.in_view(second),
            "both on screen"
        );
        assert!(ui.app.terminal_has_focus(), "the new one has the keys");
        // The list draws the split as a tree.
        assert!(ui.shows("┌"));
        assert!(ui.shows("└"));

        // ⌘⌥←: back to the first, still side by side.
        let _ = ui
            .send(Message::Key(Shortcut::PaneTerminal { back: true }))
            .await;
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(first));
        assert!(ui.app.tabs[0].terminal.in_view(second));

        // The header's split button splits the shell with the keys.
        let split = ui
            .targets()
            .into_iter()
            .filter(|t| t.label.trim() == "◫")
            .min_by(|a, b| a.at.y.total_cmp(&b.at.y))
            .expect("the header's split button");
        let _ = ui.click_at(&split, mouse::Button::Left).await;
        let third = ui.app.tabs[0].terminal.id().expect("split again");
        assert!(
            [first, second, third]
                .iter()
                .all(|&id| ui.app.tabs[0].terminal.in_view(id))
        );
        assert!(ui.shows("├"), "three in the group");

        // A right-click names the shell it lands on; its menu splits that one.
        let _ = ui
            .send(Message::Terminals(terminal::Message::Menu(second)))
            .await;
        assert_eq!(
            ui.app.tabs[0].terminal.id(),
            Some(second),
            "it takes the keys"
        );
        let _ = ui.click("split").await;
        let fourth = ui.app.tabs[0].terminal.id().expect("split from the menu");
        assert!(ui.app.tabs[0].terminal.in_view(fourth));

        // A new shell (⌘⇧T) stands alone: the split leaves the screen.
        let _ = ui.send(Message::Key(Shortcut::NewTerminal)).await;
        let alone = ui.app.tabs[0].terminal.id().expect("new");
        assert!(!ui.app.tabs[0].terminal.in_view(first));
        assert!(ui.app.tabs[0].terminal.in_view(alone));
    });
}

#[cfg(unix)]
#[test]
fn the_list_of_shells_narrows_to_its_marks_and_remembers_it() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = crate::platform::shell_name();
        let names = |ui: &Ui| {
            ui.targets()
                .iter()
                .filter(|t| t.label.trim() == shell)
                .count()
        };
        // One shell: no list, nothing to narrow.
        assert!(!ui.shows("›"));
        let _ = ui.send(Message::Key(Shortcut::SplitTerminal)).await;
        assert_eq!(names(&ui), 2, "a line per shell, by name");

        let _ = ui.click("›").await;
        assert!(ui.app.state.layout.terminal_list_narrow);
        assert_eq!(names(&ui), 0, "the names go");
        assert!(ui.shows("┌"), "the tree and the marks stay");
        assert!(ui.app.terminal_has_focus(), "the shell keeps the keys");
        let saved = remembered(&ui);
        assert!(saved.layout.terminal_list_narrow, "kept for next time");

        let _ = ui.click("‹").await;
        assert!(!ui.app.state.layout.terminal_list_narrow);
        assert_eq!(names(&ui), 2);
    });
}

#[tokio::test]
async fn the_terminal_opens_as_a_tab_by_default() {
    let mut ui = Ui::open().await;
    ui.measure = false;
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    assert!(ui.app.tabs[0].terminal.tab_selected());
    assert!(ui.app.terminal_has_focus(), "the shell takes the keys");

    let _ = ui.click("❐").await;
    assert!(ui.app.tabs[0].terminal.in_panel());
    let saved = remembered(&ui);
    assert!(
        !saved.layout.terminal_in_tab,
        "the panel is kept for next time"
    );
}

#[tokio::test]
async fn moving_the_terminal_in_one_tab_moves_it_in_every_tab_and_is_remembered() {
    let mut ui = Ui::open().await;
    ui.terminal_in_panel();
    ui.measure = false;
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    let _ = ui.click("⛶").await;
    assert!(ui.app.tabs[0].terminal.tab_selected());
    assert!(ui.app.state.layout.terminal_in_tab);
    let saved = remembered(&ui);
    assert!(saved.layout.terminal_in_tab, "kept for next time");

    // A tab that never had a terminal opens it where the last one went.
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    assert_eq!(ui.app.active, 1);
    let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    assert!(ui.app.tabs[1].terminal.tab_selected());

    // Back to the panel: the first tab's terminal follows.
    let _ = ui.click("❐").await;
    assert!(ui.app.tabs[1].terminal.in_panel());
    assert!(ui.app.tabs[0].terminal.in_panel());
    assert!(!ui.app.state.layout.terminal_in_tab);

    // A terminal waiting behind the TERMINAL tab is put away, not laid
    // over the view the user went to.
    let _ = ui.click("⛶").await;
    assert!(ui.app.tabs[0].terminal.tab_selected());
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    assert!(ui.app.tabs[0].terminal.has_tab() && !ui.app.tabs[0].terminal.visible());
    let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
    let _ = ui.click("❐").await;
    assert!(ui.app.tabs[1].terminal.in_panel());
    assert!(!ui.app.tabs[0].terminal.visible());
    assert!(!ui.app.tabs[0].terminal.has_tab());
    assert!(
        ui.app.tabs[0].terminal.has_shells(),
        "its shells keep running"
    );
}

#[cfg(unix)]
#[test]
fn closing_the_terminal_tab_asks_while_a_program_runs() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.app.state.layout.terminal_in_tab = true;
        ui.measure = false;
        let _ = ui.send(Message::Terminals(terminal::Message::New)).await;
        let id = ui.app.tabs[0].terminal.id().expect("a shell");
        start_sleep(&mut ui, id).await;
        let _ = ui.send(Message::CloseTerminalTab).await;
        assert!(ui.shows("Still running: `sleep`"));
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        assert!(ui.app.tabs[0].terminal.owns(id), "kept");
        let _ = ui.send(Message::CloseTerminalTab).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(!ui.app.tabs[0].terminal.has_shells());
        assert!(!ui.shows("▣ TERMINAL"));
    });
}

/// Types `sleep 30` into the shell `id` and waits until it holds the
/// terminal.
#[cfg(unix)]
pub(super) async fn start_sleep(ui: &mut Ui, id: u64) {
    use crate::features::terminal::Job;
    let _ = ui
        .send(Message::Terminal(iced_term::Event::BackendCall(
            id,
            iced_term::BackendCommand::Write(b"sleep 30\r".to_vec()),
        )))
        .await;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let tab = ui.app.tabs.iter().find(|t| t.terminal.owns(id));
            let job = tab
                .and_then(|t| t.terminal.session(id))
                .map(|s| s.current_job());
            if job == Some(Job::Running(Some("sleep".into()))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("sleep takes the PTY foreground");
}

#[cfg(unix)]
#[test]
fn closing_a_tab_asks_while_its_terminal_runs_a_program() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.measure = false;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("shell started");
        start_sleep(&mut ui, shell).await;
        let other = Fixture::new();
        let path = other.repo.path().to_owned();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        assert_eq!(ui.app.tabs.len(), 2);

        // From the tab bar, for a tab that is not shown.
        let _ = ui.send(Message::Tabs(tabs::Message::Close(0))).await;
        assert!(ui.shows("`sleep`"));
        assert_eq!(ui.app.tabs.len(), 2, "nothing closes before the answer");
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        assert!(ui.app.tabs[0].terminal.owns(shell), "cancel keeps it");

        // From the dropdown, which gives way to the question.
        let _ = ui.send(Message::Key(Shortcut::TabList)).await;
        let _ = ui.send(Message::TabList(tab_list::Message::Close(0))).await;
        assert!(ui.app.tab_list.is_none());
        // The tab moved meanwhile: the answer still closes that one.
        let _ = ui.app.move_project(0, 1);
        let _ = ui.click("[ Close ]").await;
        assert_eq!(ui.app.tabs.len(), 1);
        assert!(!ui.app.tabs[0].terminal.owns(shell));

        // A shell at its prompt does not hold a tab open.
        let _ = ui.send(Message::Key(Shortcut::CloseTab)).await;
        assert!(ui.app.dialog.is_none());
        assert!(ui.app.tabs.is_empty());
    });
}

#[cfg(unix)]
#[test]
fn quitting_asks_while_a_terminal_runs_a_program() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.measure = false;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("shell started");
        start_sleep(&mut ui, shell).await;

        // The window's close button and the system's Quit.
        let fx = ui.send(Message::QuitRequested).await;
        assert_eq!(fx.window, 0, "gf stays");
        assert!(ui.shows("`sleep` in a terminal"));
        let fx = ui.send(Message::Key(Shortcut::Quit)).await;
        assert_eq!(fx.window, 0, "asking again is not an answer");
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        assert!(ui.app.dialog.is_none());

        // ⌘Q asks the same, and so over the settings.
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let fx = ui.send(Message::Key(Shortcut::Quit)).await;
        assert_eq!(fx.window, 0);
        let fx = ui.click("[ Quit ]").await;
        assert!(fx.window > 0, "agreed: gf quits");
    });
}

// The title says where the lone shell is, and warns once a `git` typed
// there would not act on the tab's repository.
#[cfg(unix)]
#[test]
fn the_terminal_title_follows_the_shell_out_of_the_repository() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let sub = ui.fixture.repo.path().join("sub");
        std::fs::create_dir_all(&sub).expect("sub");
        let outside = tempfile::tempdir().expect("outside");
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("shell");
        let subscription = ui.app.tabs[0]
            .terminal
            .subscriptions()
            .next()
            .expect("running");
        let mut events = iced::advanced::subscription::into_recipes(subscription)
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());

        let root = ui.fixture.repo.path().to_path_buf();
        let mut cd_and_wait =
            async |ui: &mut Ui, dir: &std::path::Path, done: &dyn Fn(&App) -> bool| {
                let line = format!("cd '{}'\r", dir.display());
                let _ = ui
                    .send(Message::Terminal(iced_term::Event::BackendCall(
                        id,
                        iced_term::BackendCommand::Write(line.into_bytes()),
                    )))
                    .await;
                tokio::time::timeout(Duration::from_secs(15), async {
                    while !done(&ui.app) {
                        let event = events.next().await.expect("shell event");
                        let _ = ui.send(Message::Terminal(event)).await;
                    }
                })
                .await
                .expect("the title follows the shell");
            };
        let location = |app: &App| app.tabs[0].terminal.location();

        cd_and_wait(&mut ui, &sub, &|app| {
            location(app).is_some_and(|l| l.text == "sub" && !l.away)
        })
        .await;
        cd_and_wait(&mut ui, outside.path(), &|app| {
            location(app).is_some_and(|l| l.away)
        })
        .await;
        assert!(ui.shows("≠ "), "a warning in the title");
        cd_and_wait(&mut ui, &root, &|app| {
            location(app).is_some_and(|l| !l.away && !l.text.starts_with('≠'))
        })
        .await;
    });
}

#[tokio::test]
async fn shell_exits_leave_history_find_focused() {
    use crate::features::terminal;
    use iced_term::{AlacrittyEvent, BackendCommand, Event::BackendCall};

    let mut ui = Ui::open_with(renamed_file_repo).await;
    ui.terminal_in_panel();
    let _ = ui.send(Message::Terminals(terminal::Message::New)).await;
    let first = ui.app.tabs[0].terminal.id().expect("first shell");
    let _ = ui.send(Message::Terminals(terminal::Message::New)).await;
    let second = ui.app.tabs[0].terminal.id().expect("second shell");
    let _ = ui.click("Find in history ⌘F").await;
    assert!(ui.app.tabs[0].history.search_is_open());
    assert!(!ui.app.terminal_has_focus());

    for id in [first, second] {
        let fx = ui
            .send(Message::Terminal(BackendCall(
                id,
                BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Exit),
            )))
            .await;
        assert!(!ui.app.tabs[0].terminal.owns(id));
        assert!(ui.app.tabs[0].history.search_is_open());
        assert_eq!(fx.widget_ops, 0, "exit must leave focus alone");
    }
    assert!(!ui.app.typing, "the prompt must stay unfocused");
}

// ConPTY does not report the foreground program.
#[cfg(windows)]
#[tokio::test]
async fn closing_a_shell_with_unknown_foreground_asks_first() {
    use crate::features::terminal::{self, Job};

    let mut ui = Ui::open().await;
    let _ = ui.send(Message::Terminals(terminal::Message::New)).await;
    let id = ui.app.tabs[0].terminal.id().expect("opened shell");
    let session = ui.app.tabs[0].terminal.session(id).expect("present");
    assert_eq!(session.job(), Job::Alive);
    let _ = ui
        .send(Message::Terminals(terminal::Message::Close(id)))
        .await;
    assert!(ui.shows("This terminal may still be running a program."));
    assert!(ui.app.tabs[0].terminal.owns(id));
    let _ = ui.click("[ Close ]").await;
    assert!(!ui.app.tabs[0].terminal.owns(id));
}

// Uses POSIX stty and dd to act as a mouse-aware terminal application.
#[cfg(unix)]
#[test]
fn interactive_terminal_program_receives_wheel_buttons_at_the_pointer() {
    use iced_term::{AlacrittyEvent, BackendCommand, Event::BackendCall};

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = &ui.app.tabs[0].terminal;
        let id = shell.id().expect("shell");
        let mut events = iced::advanced::subscription::into_recipes(
            shell.subscriptions().next().expect("running"),
        )
        .pop()
        .expect("terminal subscription")
        .stream(iced::futures::stream::pending().boxed());
        let header = terminal_header(&ui);
        let wheel = {
            let mut sim = ui.simulator();
            sim.point_at(Point::new(SHELL_X, header.at.y + 46.0));
            sim.simulate([1.0, -1.0].map(|y| {
                iced::Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0.0, y },
                })
            }));
            sim.into_messages().collect::<Vec<_>>()
        };
        let mut expected = String::new();
        for m in &wheel {
            if let Message::Terminal(BackendCall(_, BackendCommand::Wheel(n, cell, _))) = m {
                assert!(cell.column.0 > 0 && cell.line.0 > 0);
                let button = if expected.is_empty() {
                    assert_eq!(*n, 1);
                    64
                } else {
                    assert_eq!(*n, -1);
                    65
                };
                expected.push_str(&format!(
                    "\x1b[<{button};{};{}M",
                    cell.column.0 + 1,
                    cell.line.0 + 1
                ));
            }
        }
        assert_eq!(expected.matches('M').count(), 2);
        let script = format!(
            "stty raw -echo; printf '\\033[?1049h\\033[?1000h\\033[?1006h\\033]2;wheel-ready\\007'; dd bs=1 count={} of=wheel.bytes 2>/dev/null; stty sane\r",
            expected.len()
        );
        let _ = ui
            .send(Message::Terminal(BackendCall(
                id,
                BackendCommand::Write(script.into_bytes()),
            )))
            .await;
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(BackendCall(
                    _,
                    BackendCommand::ProcessAlacrittyEvent(AlacrittyEvent::Title(title)),
                )) = events.next().await
                    && title == "wheel-ready"
                {
                    break;
                }
            }
            let _ = ui.run(wheel, false).await;
            let file = ui.fixture.repo.path().join("wheel.bytes");
            loop {
                if let Ok(bytes) = std::fs::read(&file)
                    && bytes.len() == expected.len()
                {
                    assert_eq!(bytes, expected.as_bytes());
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("mouse reports reached the foreground program");
    });
}

#[test]
fn the_worktree_menu_opens_and_reuses_the_selected_trees_terminal() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let (mut ui, tree, _) = two_trees("term-first", "term-second").await;
        let mut first_session = None;
        for _ in 0..2 {
            let _ = ui
                .send(Message::Worktrees(worktrees::Message::RightClick(
                    tree.clone(),
                )))
                .await;
            let _ = ui.click("open in gf terminal").await;
            assert_eq!(ui.app.tabs.len(), 2);
            let tab = ui.app.active_tab().expect("worktree tab");
            assert_eq!(tab.repo.cwd(), tree);
            assert!(tab.terminal.visible());
            let session = tab.terminal.id().expect("running shell");
            assert_eq!(session, *first_session.get_or_insert(session));
            assert!(ui.app.tabs[0].terminal.id().is_none());
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        }
    });
}

/// A key press as the window delivers it.
fn key_press(
    key: keyboard::Key,
    code: keyboard::key::Code,
    modifiers: keyboard::Modifiers,
) -> iced::Event {
    let text = match &key {
        keyboard::Key::Character(c) => Some(c.clone()),
        _ => None,
    };
    iced::Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers,
        text,
        repeat: false,
    })
}

// macOS keys: ⌘ for the clipboard and line editing, ⌥ for words.
#[cfg(target_os = "macos")]
#[test]
fn shell_keys_paste_and_the_right_click_menu() {
    use crate::features::terminal;
    use iced_term::{BackendCommand, Event::BackendCall};
    use keyboard::key::{Code, Named};
    use keyboard::{Key, Modifiers};
    struct Clip(&'static str);
    impl iced::advanced::Clipboard for Clip {
        fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
            Some(self.0.to_owned())
        }
        fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
    }
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("a shell");
        let header = terminal_header(&ui);
        let inside = Point::new(SHELL_X, header.at.y + 46.0);
        // What each key sends to the shell.
        let sent = |ui: &Ui, events: Vec<iced::Event>, clip: &'static str| {
            let mut sim = ui.simulator();
            sim.point_at(inside);
            sim.simulate([
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ]);
            sim.simulate_with(events, &mut Clip(clip));
            sim.into_messages()
                .filter_map(|m| match m {
                    Message::Terminal(BackendCall(_, BackendCommand::Write(b))) => {
                        Some(String::from_utf8_lossy(&b).into_owned())
                    }
                    Message::Terminal(BackendCall(_, BackendCommand::Paste(t))) => {
                        Some(format!("paste:{t}"))
                    }
                    Message::Terminal(BackendCall(_, BackendCommand::Clear)) => {
                        Some("clear".to_owned())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let ch = |c: &str| Key::Character(c.into());
        let cmd = Modifiers::COMMAND;
        for (event, expected) in [
            (key_press(ch("v"), Code::KeyV, cmd), vec!["paste:copied"]),
            (key_press(ch("ㅍ"), Code::KeyV, cmd), vec!["paste:copied"]),
            // A ⌘ chord the shell has no use for types nothing.
            (key_press(ch("j"), Code::KeyJ, cmd), vec![]),
            (key_press(ch("k"), Code::KeyK, cmd), vec!["clear"]),
            (
                key_press(Key::Named(Named::Enter), Code::Enter, Modifiers::SHIFT),
                vec!["\x1b\r"],
            ),
            (
                key_press(Key::Named(Named::Enter), Code::Enter, Modifiers::empty()),
                vec!["\r"],
            ),
            (
                key_press(Key::Named(Named::ArrowLeft), Code::ArrowLeft, cmd),
                vec!["\x01"],
            ),
            (
                key_press(
                    Key::Named(Named::ArrowRight),
                    Code::ArrowRight,
                    Modifiers::ALT,
                ),
                vec!["\x1bf"],
            ),
            (
                key_press(Key::Named(Named::Backspace), Code::Backspace, cmd),
                vec!["\x15"],
            ),
            // ⌥B types the layout's character until ⌥ is Meta.
            (key_press(ch("∫"), Code::KeyB, Modifiers::ALT), vec!["∫"]),
        ] {
            assert_eq!(
                sent(&ui, vec![event.clone()], "copied"),
                expected,
                "{event:?}"
            );
        }
        // Turned on in Settings, it applies to the open shell at once.
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui
            .send(Message::Settings(
                settings_view::Message::ToggleOptionAsMeta,
            ))
            .await;
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        assert!(!ui.app.settings_open);
        assert_eq!(
            sent(
                &ui,
                vec![key_press(ch("∫"), Code::KeyB, Modifiers::ALT)],
                ""
            ),
            vec!["\x1bb"]
        );

        // Right-click: the shell's menu (no selection, so no copy).
        let mut sim = ui.simulator();
        sim.point_at(inside);
        sim.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Right,
        ))]);
        let menu: Vec<_> = sim
            .into_messages()
            .filter(|m| matches!(m, Message::Terminals(terminal::Message::Menu(_))))
            .collect();
        assert_eq!(menu.len(), 1);
        let _ = ui
            .send(Message::Terminals(terminal::Message::Menu(id)))
            .await;
        // Whole labels: lower case, they are also parts of other words.
        let item = |ui: &Ui, label: &str| ui.targets().iter().any(|t| t.label == label);
        assert!(item(&ui, "paste"));
        assert!(item(&ui, "clear"));
        assert!(!item(&ui, "copy"));
        // Each with the key that does the same in the shell.
        assert!(ui.shows(crate::platform::keys::TERMINAL_PASTE));
        assert!(ui.shows(crate::platform::keys::TERMINAL_CLEAR));

        // Clear drops the scrollback.
        let _ = ui
            .send(Message::Terminal(BackendCall(
                id,
                BackendCommand::Write(b"seq 1 300\r".to_vec()),
            )))
            .await;
        // Take the shell's events as the app does, so its reader never waits.
        let subscription = ui.app.tabs[0]
            .terminal
            .subscriptions()
            .next()
            .expect("running");
        let mut events = iced::advanced::subscription::into_recipes(subscription)
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());
        tokio::time::timeout(Duration::from_secs(15), async {
            // Until `seq` has printed it all: no more events for a while.
            let mut quiet = 0;
            while quiet < 6 || ui.app.tabs[0].terminal.history_lines(id) == 0 {
                match tokio::time::timeout(Duration::from_millis(50), events.next()).await {
                    Ok(Some(event)) => {
                        quiet = 0;
                        let _ = ui.send(Message::Terminal(event)).await;
                    }
                    _ => quiet += 1,
                }
            }
        })
        .await
        .expect("output past the screen");
        let _ = ui.click("clear").await;
        assert!(ui.app.menu.is_none());
        assert_eq!(ui.app.tabs[0].terminal.history_lines(id), 0);
    });
}

/// Types `line` into the shown shell and takes its output as the app does,
/// until its screen shows `text` and it is quiet.
#[cfg(target_os = "macos")]
async fn shell_prints(ui: &mut Ui, line: &str, text: &str) {
    let id = ui.app.tabs[0].terminal.id().expect("a shell");
    let write = iced_term::BackendCommand::Write(format!("{line}\r").into_bytes());
    let _ = ui
        .send(Message::Terminal(iced_term::Event::BackendCall(id, write)))
        .await;
    let subscription = ui.app.tabs[0]
        .terminal
        .subscriptions()
        .next()
        .expect("running");
    let mut events = iced::advanced::subscription::into_recipes(subscription)
        .pop()
        .expect("terminal subscription")
        .stream(iced::futures::stream::pending().boxed());
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut quiet = 0;
        while quiet < 6 || !ui.app.tabs[0].terminal.screen_text(id).contains(text) {
            match tokio::time::timeout(Duration::from_millis(50), events.next()).await {
                Ok(Some(event)) => {
                    quiet = 0;
                    let _ = ui.send(Message::Terminal(event)).await;
                }
                _ => quiet += 1,
            }
        }
    })
    .await
    .expect("the shell's output");
}

/// A key as the widgets get it, then as the app does (`global_event`).
async fn press(ui: &mut Ui, key: keyboard::Key, modifiers: keyboard::Modifiers) -> Effects {
    let effects = ui.key(key.clone(), modifiers, None).await;
    let event = key_press(key, keyboard::key::Code::KeyC, modifiers);
    if let Some(message) =
        events::global_event(event, iced::event::Status::Ignored, window::Id::unique())
    {
        let _ = ui.send(message).await;
    }
    effects
}

// ⌘F, as macOS has it in a shell (Ctrl+Shift+F elsewhere: `platform::keys`).
#[cfg(target_os = "macos")]
#[test]
fn command_f_in_a_shell_finds_text_in_its_scrollback() {
    use crate::features::terminal::{self, find};
    use iced::keyboard::{Key, Modifiers, key::Named};
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        ui.moves_focus = true;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("a shell");
        hover_shell(&mut ui).await;
        shell_prints(&mut ui, "seq -f 'row-%g' 1 300; echo do''ne", "done").await;
        let status = |ui: &Ui| ui.app.tabs[0].terminal.find_status(id);
        let finding = |ui: &Ui| ui.app.tabs[0].terminal.finding(id);
        let named = |name| (Key::Named(name), Modifiers::empty());

        // The shell has the keys: the bar opens there, not History's Find.
        let _ = ui.send(command_f()).await;
        assert!(finding(&ui));
        assert!(!ui.app.active_tab().expect("tab").history.search_is_open());
        // What is typed goes to the bar, and the newest match comes first.
        ui.type_in("ROW-1").await;
        assert_eq!(status(&ui), "111 of 111", "1, 10-19, 100-199");
        // Not the whole screen as it was: a prompt may still be drawing.
        assert!(!ui.app.tabs[0].terminal.screen_text(id).contains("ROW-1"));
        let selected = |ui: &Ui| ui.app.tabs[0].terminal.selection(id);
        assert_eq!(selected(&ui).as_deref(), Some("row-1"));
        assert!(ui.shows("111 of 111"));

        // Enter goes up, ⇧Enter down, around both ends.
        let (enter, none) = named(Named::Enter);
        let _ = press(&mut ui, enter.clone(), none).await;
        assert_eq!(status(&ui), "110 of 111");
        let _ = press(&mut ui, enter.clone(), Modifiers::SHIFT).await;
        let _ = press(&mut ui, enter.clone(), Modifiers::SHIFT).await;
        assert_eq!(status(&ui), "1 of 111");

        // Whole words: only `row-1` itself, 300 lines up.
        let toggle = find::Message::Toggle(crate::features::find_in_files::Toggle::Word);
        let _ = ui
            .send(Message::Terminals(terminal::Message::Find(id, toggle)))
            .await;
        assert_eq!(status(&ui), "1 of 1");

        // Output that comes meanwhile is counted.
        shell_prints(&mut ui, "echo row''-1; echo en''d", "end").await;
        // After a slow count the next one waits longer than usual.
        tokio::time::timeout(Duration::from_secs(15), async {
            while status(&ui) != "1 of 2" {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let _ = ui.send(Message::PaintTerminal).await;
            }
        })
        .await
        .expect("the new match is counted");

        // Esc closes it, leaves the match selected and gives the keys back.
        let (escape, none) = named(Named::Escape);
        let _ = press(&mut ui, escape.clone(), none).await;
        assert!(!finding(&ui));
        assert_eq!(selected(&ui).as_deref(), Some("row-1"));
        let typed = ui.key(Key::Character("x".into()), none, Some("x")).await;
        assert!(
            typed.messages.iter().any(|m| m.contains("Write")),
            "{typed:?}"
        );

        // The shell has the keys with the bar open (a click in it): Esc
        // closes the bar, and is the shell's again after that.
        let _ = ui.send(command_f()).await;
        let point = Point::new(SHELL_X, terminal_header(&ui).at.y + 90.0);
        let shell = Target {
            at: point,
            label: String::new(),
        };
        ui.click_into(&shell).await;
        let first = press(&mut ui, escape.clone(), none).await;
        assert!(!first.messages.iter().any(|m| m.contains("Write")));
        assert!(!finding(&ui));
        let second = press(&mut ui, escape, none).await;
        assert!(second.messages.iter().any(|m| m.contains("Write")));

        // Open again, it still knows what was looked for.
        let _ = ui.send(command_f()).await;
        assert!(status(&ui).ends_with("of 2"), "{}", status(&ui));
    });
}

#[cfg(target_os = "macos")]
#[test]
fn command_shift_f_in_a_shell_opens_find_in_files() {
    use iced::keyboard::{Key, Modifiers, key::Named};
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.moves_focus = true;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        hover_shell(&mut ui).await;
        shell_prints(&mut ui, "echo do''ne", "done").await;
        let chord = Modifiers::LOGO | Modifiers::SHIFT;
        let escape = Key::Named(Named::Escape);

        // From the shell, and from its find bar.
        for from_find_bar in [false, true] {
            if from_find_bar {
                let _ = ui.send(command_f()).await;
            }
            let f = Key::Character("f".into());
            let typed = ui.key(f.clone(), chord, Some("f")).await;
            // gf's own listener, which hears the press after the shell.
            let event = key_press(f, keyboard::key::Code::KeyF, chord);
            let status = iced::event::Status::Ignored;
            let heard = events::global_event(event, status, window::Id::unique());
            let _ = ui.send(heard.expect("a shortcut")).await;
            assert!(ui.app.find_in_files_open, "{from_find_bar} {typed:?}");
            assert!(!typed.messages.iter().any(|m| m.contains("Write")));
            let _ = press(&mut ui, escape.clone(), Modifiers::empty()).await;
            assert!(!ui.app.find_in_files_open);
            assert!(ui.app.terminal_has_focus(), "{from_find_bar}");
            if !from_find_bar {
                let x = Key::Character("x".into());
                let typed = ui.key(x, Modifiers::empty(), Some("x")).await;
                assert!(
                    typed.messages.iter().any(|m| m.contains("Write")),
                    "{typed:?}"
                );
            }
        }
    });
}

/// What C with `modifiers` copies from the text field in focus.
#[cfg(target_os = "macos")]
fn copied_with(ui: &Ui, modifiers: keyboard::Modifiers) -> Option<String> {
    use iced::advanced::clipboard::{Clipboard, Kind};
    use keyboard::Modifiers;
    struct Clip(Option<String>);
    impl Clipboard for Clip {
        fn read(&self, _: Kind) -> Option<String> {
            None
        }
        fn write(&mut self, _: Kind, text: String) {
            self.0 = Some(text);
        }
    }
    let mut clip = Clip(None);
    let c = keyboard::Key::Character("c".into());
    let mut sim = ui.simulator();
    sim.simulate_with(
        [
            iced::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)),
            key_press(c, keyboard::key::Code::KeyC, modifiers),
            iced::Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::empty())),
        ],
        &mut clip,
    );
    clip.0
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn match_case_in_find_in_files_leaves_the_clipboard_alone() {
    use keyboard::Modifiers;
    let mut ui = Ui::open().await;
    ui.moves_focus = true;
    let _ = ui.send(Message::Key(Shortcut::FindInFiles)).await;
    ui.type_in("needle").await;
    let all = iced::widget::operation::select_all(crate::features::find_in_files::INPUT_ID);
    let _ = ui.finish(all).await;
    assert_eq!(copied_with(&ui, Modifiers::LOGO).as_deref(), Some("needle"));
    assert_eq!(copied_with(&ui, Modifiers::LOGO | Modifiers::ALT), None);
    // Nor does a ⌘ key type its letter over the selected query.
    for modifiers in [Modifiers::LOGO, Modifiers::LOGO | Modifiers::SHIFT] {
        let g = keyboard::Key::Character("g".into());
        let typed = ui.key(g, modifiers, Some("g")).await;
        assert!(typed.messages.is_empty(), "{typed:?}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_terminals_find_bar_keeps_the_keyboard_and_looks_for_the_selection() {
    use crate::features::find_in_files::Toggle;
    use crate::features::terminal::{self, find};
    use iced::keyboard::{Key, Modifiers, key::Named};
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.terminal_in_panel();
        ui.moves_focus = true;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("a shell");
        hover_shell(&mut ui).await;
        shell_prints(&mut ui, "clear; echo 'fo''o(bar)'; echo do''ne", "done").await;
        let status = |ui: &Ui| ui.app.tabs[0].terminal.find_status(id);
        let writes = |fx: &Effects| fx.messages.iter().any(|m| m.contains("Write"));
        let x = || Key::Character("x".into());
        let none = Modifiers::empty();

        // A git command that ends while the query is typed: the rest of it
        // does not go to the shell.
        let _ = ui.send(command_f()).await;
        ui.type_in("fo").await;
        let found = status(&ui);
        let task = ui.app.restore_focus();
        let _ = ui.finish(task).await;
        assert!(!writes(&ui.key(x(), none, Some("x")).await));
        let _ = press(&mut ui, Key::Named(Named::Backspace), none).await;
        assert_eq!(status(&ui), found, "the bar had both keys");

        // Nor after the list is folded, or another repository was in front.
        let fold = Message::Terminals(terminal::Message::ToggleList);
        let _ = ui.send(fold).await;
        assert!(!writes(&ui.key(x(), none, Some("x")).await), "folded");
        let _ = press(&mut ui, Key::Named(Named::Backspace), none).await;
        let other = Fixture::new();
        let path = other.repo.path().to_path_buf();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        assert_eq!(ui.app.active, 1);
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        assert!(!writes(&ui.key(x(), none, Some("x")).await), "back again");
        let _ = press(&mut ui, Key::Named(Named::Backspace), none).await;
        assert_eq!(status(&ui), found);

        // ⌥⌘C is the bar's: the query, selected by ⌘F, is not copied.
        let _ = ui.send(command_f()).await;
        assert_eq!(copied_with(&ui, Modifiers::LOGO).as_deref(), Some("fo"));
        assert_eq!(copied_with(&ui, Modifiers::LOGO | Modifiers::ALT), None);

        // Nor does ⌘G type its letter over it.
        let g = Key::Character("g".into());
        let typed = ui.key(g, Modifiers::LOGO, Some("g")).await;
        assert!(typed.messages.is_empty(), "{typed:?}");

        // The scrollbar shows older output; the bar keeps the keyboard.
        shell_prints(&mut ui, "seq 1 300; echo en''d", "end").await;
        let _ = ui.send(command_f()).await;
        let scrolled = |ui: &Ui| ui.app.tabs[0].terminal.scroll_offset(id);
        let before = scrolled(&ui);
        let at = terminal_header(&ui).at.y + 90.0;
        // The first thing from the right edge that scrolls.
        for inset in 1..30 {
            let bar = Target {
                at: Point::new(harness::WINDOW.width - inset as f32, at),
                label: String::new(),
            };
            ui.click_into(&bar).await;
            if scrolled(&ui) != before {
                break;
            }
        }
        assert_ne!(scrolled(&ui), before, "the scrollbar was pressed");
        let task = ui.app.restore_focus();
        let _ = ui.finish(task).await;
        let typed = ui.key(x(), none, Some("x")).await;
        assert!(!writes(&typed), "{typed:?}");
        assert!(!typed.messages.is_empty(), "it went to the query");

        // The input method's own Enter and Esc.
        let _ = ui.send(Message::Composing(true)).await;
        let _ = press(&mut ui, Key::Named(Named::Escape), none).await;
        assert!(ui.app.tabs[0].terminal.finding(id));
        let _ = ui.send(Message::Composing(false)).await;

        // Pressed, the shell gets the keyboard back, then and later.
        let shell = Target {
            at: Point::new(SHELL_X, terminal_header(&ui).at.y + 90.0),
            label: String::new(),
        };
        ui.click_into(&shell).await;
        let task = ui.app.restore_focus();
        let _ = ui.finish(task).await;
        assert!(writes(&ui.key(x(), none, Some("x")).await));

        // Another query, as a regular expression.
        let _ = ui.send(command_f()).await;
        for _ in 0..2 {
            let _ = press(&mut ui, Key::Named(Named::Backspace), none).await;
        }
        let toggle = find::Message::Toggle(Toggle::Regex);
        let _ = ui
            .send(Message::Terminals(terminal::Message::Find(id, toggle)))
            .await;
        ui.type_in("^d.ne").await;
        assert_eq!(status(&ui), "1 of 1");
        let _ = press(&mut ui, Key::Named(Named::Escape), none).await;

        // A line picked with a triple click is looked for as it is, not as
        // a pattern.
        let selected = |ui: &Ui| ui.app.tabs[0].terminal.selection(id);
        let header = terminal_header(&ui).at.y;
        // What the shell says as it starts (macOS' bash: that zsh is the
        // default now) moves the line down.
        for down in (10..200).step_by(10) {
            let row = Target {
                at: Point::new(SHELL_X, header + down as f32),
                label: String::new(),
            };
            tokio::time::sleep(Duration::from_millis(400)).await;
            for _ in 0..3 {
                ui.click_into(&row).await;
            }
            if selected(&ui).as_deref() == Some("foo(bar)\n") {
                break;
            }
        }
        assert_eq!(selected(&ui).as_deref(), Some("foo(bar)\n"));
        // The press tells the app which field has the keyboard.
        let f = Key::Character("f".into());
        let _ = ui.key(f, Modifiers::LOGO, None).await;
        let _ = ui.send(command_f()).await;
        assert_eq!(status(&ui), "1 of 1");
        assert_eq!(selected(&ui).as_deref(), Some("foo(bar)"));
    });
}

// Query the PTY dimensions directly through the POSIX shell.
#[cfg(unix)]
#[test]
fn a_new_shell_starts_at_the_panel_size_before_it_is_drawn() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let first = ui.app.tabs[0].terminal.id().expect("a shell");
        let size = |ui: &Ui, id| {
            let text = ui.app.tabs[0].terminal.screen_text(id);
            text.lines().next().unwrap_or_default().to_owned()
        };
        // The first shell is laid out (the widget reports its size).
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                first,
                iced_term::BackendCommand::Resize(Some(iced::Size::new(1000.0, 200.0)), None),
            )))
            .await;
        let first_size = size(&ui, first);
        assert_ne!(first_size, "[80x50 drawn]");

        // The second starts beside it, the list taking its width: a
        // program run before the panel is drawn again gets the real grid.
        let _ = ui.send(Message::Key(Shortcut::NewTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("second shell");
        let second_size = size(&ui, id);
        assert_ne!(second_size, "[80x50 drawn]");
        assert_ne!(second_size, first_size, "narrower by the list");
        let (cols, rows) = second_size
            .strip_prefix('[')
            .and_then(|size| size.strip_suffix(" drawn]"))
            .and_then(|size| size.split_once('x'))
            .expect("drawn grid dimensions");
        let expected = format!("{rows} {cols}");
        let subscription = ui.app.tabs[0]
            .terminal
            .subscriptions()
            .last()
            .expect("running");
        let mut events = iced::advanced::subscription::into_recipes(subscription)
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                id,
                iced_term::BackendCommand::Write(b"stty size\r".to_vec()),
            )))
            .await;
        tokio::time::timeout(Duration::from_secs(15), async {
            while !ui.app.tabs[0]
                .terminal
                .screen_text(id)
                .lines()
                .any(|line| line.trim() == expected)
            {
                if let Ok(Some(event)) =
                    tokio::time::timeout(Duration::from_millis(50), events.next()).await
                {
                    let _ = ui.send(Message::Terminal(event)).await;
                }
            }
        })
        .await
        .expect("the PTY reports the dimensions of the new grid");
    });
}

#[tokio::test]
async fn a_result_offers_its_undo_for_a_while_then_goes_away() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
    })
    .await;
    record_commits(&mut ui, 1).await;
    ui.app.flash_offer(
        NoteKind::Info,
        "✓ commit: batch 0",
        Some(crate::features::status_line::Offer::Undo),
    );
    assert!(ui.shows("✓ commit: batch 0"));
    assert!(ui.shows("[ ↶ undo ⌘Z ]"), "the undo sits beside the result");

    // Time is up: the result and its undo leave, ⌘Z still works.
    if let Some(f) = ui.app.flash.as_mut() {
        f.until = Some(Instant::now() - Duration::from_millis(1));
    }
    let _ = ui.send(Message::Tick).await;
    assert!(ui.app.flash.is_none());
    assert!(!ui.shows("↶ undo"));
    assert!(ui.app.tabs[0].undo.next(false).is_some());
}

#[tokio::test]
async fn the_undo_beside_a_result_undoes_it() {
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["reset", "--hard"]);
        repo.git(&["clean", "-fd"]);
    })
    .await;
    record_commits(&mut ui, 1).await;
    ui.app.flash_offer(
        NoteKind::Info,
        "✓ commit: batch 0",
        Some(crate::features::status_line::Offer::Undo),
    );
    let undo = target(&ui, "[ ↶ undo ⌘Z ]");
    let _ = ui.click_at(&undo, mouse::Button::Left).await;
    assert!(
        ui.app.dialog.is_some() || ui.flash().contains("undid"),
        "asked or undone: {}",
        ui.flash()
    );
}

#[tokio::test]
async fn an_error_stays_until_esc_and_a_click_shows_the_log() {
    let mut ui = Ui::open().await;
    ui.app.flash(NoteKind::Error, "✗ push — see log");
    assert!(ui.app.flash.as_ref().is_some_and(|f| f.until.is_none()));
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;
    assert!(ui.app.flash.is_none(), "Esc dismisses it");

    ui.app.flash(NoteKind::Error, "✗ push — see log");
    assert!(!ui.app.state.layout.show_command_log);
    let error = target(&ui, "✗ push — see log");
    let _ = ui.click_at(&error, mouse::Button::Left).await;
    assert!(ui.app.flash.is_none());
    assert!(ui.app.state.layout.show_command_log, "the log has the rest");
}

#[tokio::test]
async fn the_change_count_goes_to_the_changes_panel() {
    let mut ui = Ui::open().await;
    assert!(ui.shows("3 changes"));
    let _ = ui.click("3 changes").await;
    assert_eq!(ui.app.tabs[0].code_view, diff_view::Role::Local);
    assert_eq!(ui.app.pane(), Pane::Changes);
}

#[tokio::test]
async fn the_working_tree_tab_counts_changes_only_when_there_are_some() {
    // The text drawn right after the tab's name.
    let after_name = |ui: &Ui| {
        ui.targets()
            .into_iter()
            .map(|t| t.label)
            .skip_while(|label| !label.contains("WORKING TREE"))
            .nth(1)
    };
    let mut ui = Ui::open().await;
    assert_eq!(after_name(&ui).as_deref(), Some("3"));

    let snapshot = ui.app.tabs[0].snapshot.as_mut().expect("loaded");
    std::sync::Arc::make_mut(snapshot).change_files = Default::default();
    assert_ne!(after_name(&ui).as_deref(), Some("0"));
    assert_ne!(after_name(&ui).as_deref(), Some("3"));
}

/// The button labelled `label`, found without clearing the flash (as
/// [`Ui::click`] does): for what the flash itself shows.
fn target(ui: &Ui, label: &str) -> Target {
    let label = crate::platform::keys::local(label.into());
    ui.targets()
        .into_iter()
        .find(|t| t.label == *label)
        .unwrap_or_else(|| panic!("no {label:?} beside the flash"))
}

#[tokio::test]
async fn modern_working_tree_names_use_fixed_width_letters() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("WIDE.txt", "first\n");
        repo.write("iiii.txt", "second\n");
    })
    .await;
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    for theme in ["modern-dark", "modern-light"] {
        ui.app.set_theme(theme);
        let mut sim = ui.simulator();
        let width_of = |sim: &mut sim::Sim<'_>, name| {
            sim.find(move |candidate: Candidate<'_>| match candidate {
                Candidate::Text {
                    content,
                    visible_bounds: Some(bounds),
                    ..
                } if content == name => Some(bounds.width),
                _ => None,
            })
            .expect("the file name is visible")
        };
        let uppercase = width_of(&mut sim, "WIDE.txt");
        let lowercase = width_of(&mut sim, "iiii.txt");
        assert!(
            (uppercase - lowercase).abs() < 1.0,
            "{theme}: {uppercase} vs {lowercase}"
        );
    }
}

/// Captures empty, short, and scrolling recent lists on the welcome screen.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_welcome() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot directory");
    let mut ui = Ui::welcome().await;
    ui.app.set_theme("modern-light");
    ui.settle();
    let recent = std::mem::take(&mut ui.app.state.recent);
    ui.shoot(&dir, "welcome-centered-empty");

    let missing = ui._home.path().join("archived-dashboard");
    ui.app.state.recent = recent;
    ui.app.state.recent.push(missing);
    let _ = ui.send(Message::WindowFocus(true)).await;
    assert!(ui.shows("MISSING"));
    ui.shoot(&dir, "welcome-centered-recent");

    let samples = tempfile::tempdir_in(&dir).expect("example workspace");
    for name in [
        "dashboard",
        "design-system",
        "website",
        "api",
        "docs",
        "tools",
    ] {
        let path = samples.path().join(name);
        std::fs::create_dir(&path).expect("example folder");
        ui.app.state.recent.push(path);
    }
    ui.shoot(&dir, "welcome-scrolling-recent");
    ui.app.set_theme("studio-dark");
    ui.settle();
    ui.shoot(&dir, "welcome-studio-dark");
}

/// Draws the README's and the website's screens from the demo repository
/// (`website/demo/make-demo.sh`), in Studio Dark and Light
/// (docs/WEBSITE.md §4): `GF_SHOT_DIR=<dir> GF_SHOT_REPO=<demo>/shopfront
/// cargo test -p gf-app -- --ignored shots_for_the_website`.
// The agents' shells run on a PTY.
#[cfg(unix)]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_for_the_website() {
    let (Some(dir), Some(repo)) = (
        std::env::var_os("GF_SHOT_DIR").map(PathBuf::from),
        std::env::var_os("GF_SHOT_REPO").map(PathBuf::from),
    ) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for (theme, suffix) in [("studio-dark", ""), ("studio-light", "-light")] {
            website_screens(&dir, &repo, theme, suffix).await;
            website_agents(&dir, &repo, theme, suffix).await;
        }
    });
}

#[cfg(unix)]
async fn website_screens(dir: &std::path::Path, repo: &std::path::Path, theme: &str, suffix: &str) {
    use crate::features::diff_view::Role;
    use crate::features::{code_view, files};
    let trees = repo.with_file_name("shopfront-worktrees");
    let mut ui = Ui::welcome().await;
    ui.app.set_theme(theme);
    for path in [repo, &trees.join("pricing"), &trees.join("dark-mode")] {
        let _ = ui.send(Message::Open(path.to_path_buf())).await;
    }
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;

    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let _ = ui.click("Show the cart amount in the header").await;
    ui.settle();
    ui.shoot(dir, &format!("worktrees{suffix}"));

    let _ = ui.send(Message::RefsMode(worktrees::RefsMode::Refs)).await;
    let _ = ui.click("Show sold-out products in the catalog").await;
    let _ = ui.click("Actions").await;
    ui.settle();
    ui.shoot(dir, &format!("history{suffix}"));
    let _ = ui.send(Message::Key(Shortcut::Escape)).await;

    let _ = ui.send(Message::CodeView(Role::Local)).await;
    let _ = ui.click("cart.ts").await;
    let _ = ui
        .send(Message::Commit(commit_box::Message::Summary(
            "Count items in the cart".into(),
        )))
        .await;
    ui.settle();
    ui.shoot(dir, &format!("working-tree{suffix}"));

    let _ = ui.send(Message::Key(Shortcut::New)).await;
    let _ = ui.click("Files").await;
    let id = ui.app.active_tab().expect("a tab").repo.id();
    for message in [
        files::Message::ToggleFolder("src".into()),
        files::Message::Select("src/pricing.ts".into()),
        files::Message::Viewer(code_view::Message::StartEdit),
    ] {
        let _ = ui.send(Message::Files(id, message)).await;
    }
    ui.settle();
    ui.shoot(dir, &format!("files{suffix}"));

    let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
    let _ = ui.send(Message::CodeView(Role::Local)).await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "src/pricing.ts".into(),
            changes::Group::Conflicts,
        )))
        .await;
    ui.settle();
    ui.shoot(dir, &format!("conflict{suffix}"));
}

/// Three worktrees with an agent each. `GF_SHOT_AGENT` is typed into the
/// shell of the first: a real session that ends up asking to run `npm test`
/// (docs/WEBSITE.md §4). The states on the cards come from hook events.
#[cfg(unix)]
async fn website_agents(dir: &std::path::Path, repo: &std::path::Path, theme: &str, suffix: &str) {
    use crate::features::settings_view::Probe;
    let Some(agent) = std::env::var_os("GF_SHOT_AGENT") else {
        return;
    };
    let trees = repo.with_file_name("shopfront-worktrees");
    let mut ui = Ui::welcome().await;
    ui.app.set_theme(theme);
    // Connected, messages included: the summary tells the agent's name.
    ui.app.settings_page.agents = vec![crate::features::settings_view::AgentRow {
        provider: &gf_agent::provider::CLAUDE,
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(gf_agent::install::HookState::Installed(
            "gf-agent-hook".into(),
        )),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    }];
    let tool = |event: &str, name: &str, input: serde_json::Value| {
        serde_json::json!({
            "hook_event_name": event,
            "tool_name": name,
            "tool_input": input,
        })
    };
    let edit = |file: &str| tool("PreToolUse", "Edit", serde_json::json!({"file_path": file}));
    // What the dark-mode turn changes: put back while it works, so gf counts
    // its files itself.
    let dark = trees.join("dark-mode");
    let changed = ["src/theme.css", "src/header.ts", "src/catalog-view.ts"];
    // Each tree, what its agent was asked and what it did since.
    let agents = [
        (
            "search",
            "Search products as you type",
            vec![edit("src/search.ts")],
        ),
        (
            "dark-mode",
            "Add a dark theme",
            changed
                .iter()
                .map(|file| edit(file))
                .chain([serde_json::json!({
                    "hook_event_name": "Stop",
                    "last_assistant_message": "Added dark colors to the theme. They follow the \
                        system's appearance, and the header and the product cards use them too.",
                })])
                .collect(),
        ),
        (
            "checkout",
            "Review checkout and pricing",
            vec![tool(
                "PermissionRequest",
                "Bash",
                serde_json::json!({"command": "npm test"}),
            )],
        ),
    ];
    for (name, ..) in &agents {
        let _ = ui.send(Message::Open(trees.join(name))).await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
    }
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    ui.settle();
    let line = agent.to_string_lossy().replace("{theme}", {
        if suffix.is_empty() { "dark" } else { "light" }
    });
    shell_runs(&mut ui, 2, &line, "Do you want to proceed?").await;
    let edits = changed.map(|file| std::fs::read(dark.join(file)).expect("an edited file"));
    for (i, (name, prompt, events)) in agents.into_iter().enumerate() {
        let shell = ui.app.tabs[i].terminal.id().expect("a shell");
        let send = |mut raw: serde_json::Value| {
            raw["session_id"] = name.into();
            raw["cwd"] = trees.join(name).to_string_lossy().into();
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: raw.to_string().into_bytes(),
            })
        };
        if name == "dark-mode" {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&dark)
                .args(["checkout", "-q", "--"])
                .args(changed)
                .status();
            assert!(status.expect("git").success());
        }
        let _ = ui
            .send(send(serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "prompt": prompt,
            })))
            .await;
        if name == "dark-mode" {
            for (file, text) in changed.iter().zip(&edits) {
                std::fs::write(dark.join(file), text).expect("the edit");
            }
        }
        for event in events {
            let _ = ui.send(send(event)).await;
        }
    }
    let _ = ui.send(Message::WorktreePoll).await;
    let _ = ui.click("Claude ·3").await;
    // The mouse on another agent, about to go to it.
    let _ = ui
        .send(Message::Menu(context_menu::Message::Hover(2)))
        .await;
    ui.settle();
    ui.shoot(dir, &format!("agents{suffix}"));

    // What hovering an agent tells.
    ui.app.menu = None;
    let at = text_center(&ui, "Add a dark theme");
    shoot_hover(&ui, at, dir, &format!("agent-recap{suffix}"));
}

/// Types `line` into the shell of tab `tab` and takes its output until the
/// screen shows `text` and is quiet.
#[cfg(unix)]
async fn shell_runs(ui: &mut Ui, tab: usize, line: &str, text: &str) {
    use iced::futures::StreamExt;
    // The first redraw fits the shell to its room.
    let fits: Vec<_> = {
        let mut sim = ui.simulator();
        let _ = sim.next_redraw(Instant::now());
        sim.into_messages().collect()
    };
    for message in fits {
        let _ = ui.send(message).await;
    }
    let id = ui.app.tabs[tab].terminal.id().expect("a shell");
    let write = iced_term::BackendCommand::Write(format!("{line}\r").into_bytes());
    let _ = ui
        .send(Message::Terminal(iced_term::Event::BackendCall(id, write)))
        .await;
    let subscription = ui.app.tabs[tab].terminal.subscriptions().next();
    let mut events =
        iced::advanced::subscription::into_recipes(subscription.expect("a running shell"))
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());
    let end = Instant::now() + Duration::from_secs(60);
    let mut quiet = 0;
    while quiet < 20 || !ui.app.tabs[tab].terminal.screen_text(id).contains(text) {
        assert!(
            Instant::now() < end,
            "no {text:?} in:\n{}",
            ui.app.tabs[tab].terminal.screen_text(id)
        );
        match tokio::time::timeout(Duration::from_millis(50), events.next()).await {
            Ok(Some(event)) => {
                quiet = 0;
                let _ = ui.send(Message::Terminal(event)).await;
            }
            _ => quiet += 1,
        }
    }
}

#[tokio::test]
async fn file_names_start_level_whatever_the_status_letter() {
    let mut ui = Ui::open_with(|repo| {
        repo.write("src/modified.rs", "a\n");
        repo.write("src/deleted.rs", "b\n");
        repo.commit_all("before");
        repo.write("src/modified.rs", "changed\n");
        repo.write("src/added.rs", "new\n");
        std::fs::remove_file(repo.path().join("src/deleted.rs")).expect("remove");
        repo.commit_all("every status");
    })
    .await;
    ui.app.set_theme("studio-dark");
    let _ = ui.click("every status").await;
    let left = |name: &'static str| {
        ui.simulator()
            .find(move |c: Candidate<'_>| match c {
                Candidate::Text {
                    bounds, content, ..
                } if content == name => Some(bounds.x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} in the commit's files"))
    };
    let names = ["added.rs", "deleted.rs", "modified.rs"].map(left);
    assert!(
        names.iter().all(|x| (x - names[0]).abs() < 0.01),
        "names start at {names:?}"
    );
}

/// How long a frame takes in each look on the repository `GF_SHOT_REPO`:
/// building the view, laying it out and drawing it (the renderer's own work
/// on the GPU is not in it), as after every message.
/// `GF_SHOT_REPO=<repo> cargo test --release -p gf-app -- --ignored --nocapture times_of_a_frame`.
#[tokio::test]
#[ignore = "prints timings; run by hand"]
async fn times_of_a_frame() {
    const FRAMES: usize = 100;
    let Some(repo) = std::env::var_os("GF_SHOT_REPO") else {
        return;
    };
    let median = |mut times: Vec<Duration>| {
        times.sort_unstable();
        times[times.len() / 2].as_secs_f64() * 1e3
    };
    for theme in ["dark", "modern-dark", "studio-dark"] {
        let mut ui = Ui::welcome().await;
        ui.app.set_theme(theme);
        let _ = ui.send(Message::Open(repo.clone().into())).await;
        ui.settle();
        let snap = ui.app.active_tab().and_then(|tab| tab.snapshot.as_ref());
        let head = snap.expect("a snapshot").history.commits[0].id.clone();
        times_of_a_scroll(&mut ui, theme, median).await;
        for (scene, message) in [
            ("history", None),
            (
                "commit",
                Some(Message::History(crate::features::history::Message::Select(
                    head,
                ))),
            ),
            (
                "worktrees",
                Some(Message::RefsMode(
                    crate::features::worktrees::RefsMode::Worktrees,
                )),
            ),
            (
                "working tree",
                Some(Message::CodeView(crate::features::diff_view::Role::Local)),
            ),
            ("picker", Some(Message::OpenPicker)),
        ] {
            if let Some(message) = message {
                let _ = ui.send(message).await;
                ui.settle();
            }
            if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
                ui.shoot(
                    std::path::Path::new(&dir),
                    &format!("{theme}-frame-{scene}"),
                );
            }
            let mut times = [const { Vec::new() }; 4];
            let look = ui.app.theme();
            for _ in 0..FRAMES {
                let start = std::time::Instant::now();
                let view = ui.app.view();
                times[0].push(start.elapsed());
                let start = std::time::Instant::now();
                let mut sim = sim::Sim::new(view, WINDOW, &ui.widgets);
                times[1].push(start.elapsed());
                let start = std::time::Instant::now();
                sim.draw(&look);
                times[2].push(start.elapsed());
                let start = std::time::Instant::now();
                let _ = sim.pixels(&look);
                times[3].push(start.elapsed());
            }
            let [view, layout, draw, pixels] = times.map(median);
            println!(
                "{theme:<12} {scene:<13} view {view:5.2}  layout {layout:5.2}  draw {draw:5.2}  \
                 pixels {pixels:5.2} ms"
            );
        }
    }
}

/// The same for frames that bring new rows in: the history scrolled by a
/// wheel step per frame.
async fn times_of_a_scroll(ui: &mut Ui, theme: &str, median: impl Fn(Vec<Duration>) -> f64) {
    let look = ui.app.theme();
    let at = Point::new(WINDOW.width * 0.6, WINDOW.height * 0.4);
    let mut frames = Vec::new();
    for _ in 0..60 {
        let messages = {
            let mut sim = ui.simulator();
            sim.point_at(at);
            sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -90.0 },
            })]);
            sim.into_messages().collect::<Vec<_>>()
        };
        assert!(!messages.is_empty(), "the history did not scroll");
        let _ = ui.run(messages, false).await;
        let start = std::time::Instant::now();
        ui.simulator().draw(&look);
        frames.push(start.elapsed());
    }
    let frame = median(frames);
    println!("{theme:<12} scrolling     view+layout+draw {frame:5.2} ms");
}

/// Draws the main screens in every fixed theme preset, without a
/// display: `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_`.
/// With `GF_SHOT_REPO=<repository>` it also draws that repository's history
/// (a busy graph).
/// Each screen lands as raw RGBA (see [`Ui::shoot`]).
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_each_look() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in theme::CHOICES
        .iter()
        .map(|choice| choice.key)
        .filter(|name| !theme::follows_system(name))
    {
        let mut ui = Ui::open().await;
        ui.app.set_theme(theme);
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-history"));

        let _ = ui.click("third").await;
        ui.shoot(&dir, &format!("{theme}-commit"));

        let _ = ui
            .send(Message::CodeView(crate::features::diff_view::Role::Local))
            .await;
        ui.shoot(&dir, &format!("{theme}-working-tree"));
        let _ = ui
            .send(Message::Commit(commit_box::Message::ToggleDetails))
            .await;
        ui.shoot(&dir, &format!("{theme}-working-tree-details"));

        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(
                settings_view::Section::Appearance,
            )))
            .await;
        ui.shoot(&dir, &format!("{theme}-settings"));

        // A real repository with many commits and merges, to see a busy graph.
        if let Some(repo) = std::env::var_os("GF_SHOT_REPO") {
            let mut ui = Ui::welcome().await;
            ui.app.set_theme(theme);
            let _ = ui.send(Message::Open(repo.into())).await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-busy"));
            // The commit list given most of the height, as when reading it.
            ui.app.state.layout.history_share = 0.85;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-busy-tall"));
        }
    }
}

/// The studio look writes what a control does with a capital, but never
/// touches a name, and its controls still work.
#[tokio::test]
async fn studio_capitalizes_actions_and_keeps_names_as_they_are() {
    let mut ui = Ui::open().await;
    for theme in ["studio-dark", "studio-light"] {
        ui.app.set_theme(theme);
        ui.settle();
        assert!(ui.shows("Stash") && !ui.shows("≡ stash"), "{theme}");
        assert!(ui.shows("feature") && !ui.shows("Feature"), "{theme}");

        let act = sidebar::Message::Act(sidebar::Action::NewBranch);
        let _ = ui.send(Message::Sidebar(act)).await;
        click_field(&mut ui, "Start at").await;
        assert!(ui.shows("main (HEAD)"), "{theme}: a branch as it is named");
        assert!(!ui.shows("Main (HEAD)"), "{theme}");
        let _ = ui.click("Cancel").await;
        assert!(!ui.shows("main (HEAD)"), "{theme}: closed by its button");
    }
    ui.app.set_theme("modern-dark");
    ui.settle();
    assert!(ui.shows("stash") && !ui.shows("≡ stash"), "icons");
    ui.app.set_theme("dark");
    ui.settle();
    assert!(ui.shows("≡ stash"), "the terminal look keeps the glyphs");
}

/// A branch name wider than the dialog stays inside its list, and the
/// field's `▾` has room for its icon.
#[tokio::test]
async fn long_branch_options_stay_inside_the_dialog() {
    let long = format!("fix/{}end", "long-branch-name-".repeat(6));
    let mut ui = Ui::open_with(|repo| {
        repo.git(&["checkout", "-b", &long]);
    })
    .await;
    for theme in ["dark", "modern-dark", "studio-dark"] {
        ui.app.set_theme(theme);
        ui.settle();
        let t = &ui.app.tokens;
        assert!(!t.look.line_icons || t.glyph_width() >= t.icon_size());
        let act = sidebar::Message::Act(sidebar::Action::NewBranch);
        let _ = ui.send(Message::Sidebar(act)).await;
        let _ = ui.send(Message::Dialog(dialog::Message::DropDown(1))).await;
        let mut sim = ui.simulator();
        let option = sim
            .find(|candidate: Candidate<'_>| match candidate {
                Candidate::Text {
                    content, bounds, ..
                } if content.contains(&long) && content.contains("(HEAD)") => Some(bounds),
                _ => None,
            })
            .expect("the option");
        assert!(option.width < 640.0, "{theme}: {option:?}");
        drop(sim);
        // The list, then the dialog.
        let _ = ui.send(Message::Key(Shortcut::Escape)).await;
        let _ = ui.send(Message::Key(Shortcut::Escape)).await;
        assert!(ui.app.dialog.is_none());
    }
}

/// The lists and editors over the main screen in the studio look, like
/// `shots_of_studio_windows`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_studio_lists_and_editors() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in ["studio-dark", "studio-light"] {
        let mut ui = Ui::open_with(|repo| {
            repo.git(&["reset", "--hard"]);
            repo.git(&["clean", "-fd"]);
        })
        .await;
        ui.app.set_theme(theme);
        record_commits(&mut ui, 3).await;
        let toggle = || Message::UndoList(crate::features::undo_list::Message::Toggle);
        let _ = ui.send(toggle()).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-undo-list"));
        let _ = ui.send(toggle()).await;

        let other = Fixture::new();
        let path = other.repo.path().to_path_buf();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        let _ = ui.send(Message::Key(Shortcut::TabList)).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-tab-list"));
        let _ = ui.send(Message::Key(Shortcut::TabList)).await;
        let _ = ui.send(Message::Modifiers(keyboard::Modifiers::CTRL)).await;
        let cycle = Message::Key(Shortcut::CycleTab { back: false });
        let _ = ui.send(cycle).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-tab-switcher"));

        let mut ui = Ui::open_with(|repo| {
            repo.git(&["reset", "--hard"]);
            repo.git(&["clean", "-fd"]);
        })
        .await;
        ui.app.set_theme(theme);
        let base = ui.fixture.repo.git(&["rev-parse", "HEAD~2"]);
        let base = base.trim().parse().expect("base oid");
        let task = ui.app.open_rebase_editor(base);
        let _ = ui.finish(task).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-rebase-editor"));

        let mut ui = working_tree(
            Ui::open_with(|repo| {
                diverged(repo);
                let _ = repo.git_output(&["merge", "feature"]);
            })
            .await,
        )
        .await;
        ui.app.set_theme(theme);
        let _ = ui.click("a.txt").await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-conflict"));
    }
}

/// Draws the menus, dialogs and windows over the main screen in the studio
/// look: `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_studio`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_studio_windows() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let feature = || sidebar::Selection::Ref("refs/heads/feature".into());
    for theme in ["studio-dark", "studio-light"] {
        let mut ui = Ui::open().await;
        ui.app.set_theme(theme);
        ui.settle();
        let menu = Message::Sidebar(sidebar::Message::RightClick(feature()));
        let _ = ui.send(menu).await;
        ui.shoot(&dir, &format!("{theme}-window-menu"));
        let _ = ui.send(Message::Key(Shortcut::Escape)).await;
        for (name, action) in [
            ("new-branch", sidebar::Action::NewBranch),
            ("delete", sidebar::Action::Delete),
            ("merge", sidebar::Action::Merge),
        ] {
            let _ = ui
                .send(Message::Sidebar(sidebar::Message::Act(action)))
                .await;
            ui.shoot(&dir, &format!("{theme}-window-{name}"));
            if name == "new-branch" {
                let drop = Message::Dialog(dialog::Message::DropDown(1));
                let _ = ui.send(drop).await;
                ui.settle();
                ui.shoot(&dir, &format!("{theme}-window-{name}-start"));
                let _ = ui.send(Message::Key(Shortcut::Escape)).await;
            }
            let _ = ui.send(Message::Key(Shortcut::Escape)).await;
        }
        let _ = ui.send(Message::Key(Shortcut::Open)).await;
        ui.shoot(&dir, &format!("{theme}-window-open"));
        let _ = ui
            .send(Message::Picker(
                crate::features::repo_picker::Message::Close,
            ))
            .await;
        let _ = ui.send(Message::Key(Shortcut::ToggleLog)).await;
        let _ = ui
            .send(Message::CodeView(crate::features::diff_view::Role::Local))
            .await;
        let _ = ui
            .send(Message::Commit(commit_box::Message::Summary(
                "Add a studio theme".into(),
            )))
            .await;
        ui.shoot(&dir, &format!("{theme}-window-log"));
    }
}

/// Draws the refs panel with a branch another worktree has, a selected
/// branch and a long name running under the buttons:
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_branch_worktree`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_branch_worktree_buttons() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in ["dark", "modern-dark", "studio-dark", "studio-light"] {
        for long in [false, true] {
            let trees = tempfile::tempdir().expect("trees");
            let mut ui = Ui::open_with(|r| {
                let tree = trees.path().join("login");
                r.git(&["branch", "develop"]);
                let mut login = "fix/login".to_owned();
                if long {
                    login += "-with-a-name-far-too-long-for-the-width-of-this-panel";
                }
                let tree = tree.display().to_string();
                r.git(&["worktree", "add", "-q", "-b", &login, &tree]);
            })
            .await;
            ui.app.set_theme(theme);
            let pick = sidebar::Selection::Ref("refs/heads/develop".into());
            let _ = ui
                .send(Message::Sidebar(sidebar::Message::Select(pick)))
                .await;
            ui.settle();
            let kind = if long { "long" } else { "short" };
            ui.shoot(&dir, &format!("{theme}-branch-worktree-{kind}"));
        }
    }
}

/// Draws the New worktree dialog with its start list dropped down:
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_new_worktree`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_new_worktree() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in ["dark", "modern-dark", "studio-dark", "studio-light"] {
        let mut ui = Ui::open_with(|r| {
            for branch in ["develop", "release/0.8", "fix/login"] {
                r.git(&["branch", branch]);
            }
        })
        .await;
        ui.app.set_theme(theme);
        let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-new-worktree-head"));
        for (name, message) in [
            ("list", dialog::Message::Choose(1)),
            ("picked", dialog::Message::Suggest(1, "develop".into())),
            ("existing", dialog::Message::Field(0, "fix/login".into())),
        ] {
            let _ = ui.send(Message::Dialog(message)).await;
            if name == "existing" {
                let close = dialog::Message::CloseSuggestions;
                let _ = ui.send(Message::Dialog(close)).await;
            }
            ui.shoot(&dir, &format!("{theme}-new-worktree-{name}"));
        }
    }
}

/// Draws a terminal split three ways, with the list's tree, wide and
/// narrowed, and with the keys elsewhere, in each look.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_split_terminal`.
#[cfg(unix)]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_split_terminal() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for theme in [
            "dark",
            "modern-dark",
            "modern-light",
            "studio-dark",
            "studio-light",
        ] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let _ = ui.send(Message::Key(Shortcut::SplitTerminal)).await;
            let _ = ui.send(Message::Key(Shortcut::SplitTerminal)).await;
            let _ = ui.send(Message::Key(Shortcut::NewTerminal)).await;
            let _ = ui
                .send(Message::Key(Shortcut::CycleTerminal { back: true }))
                .await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-split-terminal"));
            // Another panel has the keys: the split's shell keeps a dim ring.
            let _ = ui.send(Message::TerminalFocus(false)).await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-split-terminal-unfocused"));
            let _ = ui.send(Message::TerminalFocus(true)).await;
            // `›` is an icon in some looks, so not a text to click.
            let narrow = crate::features::terminal::Message::ToggleList;
            let _ = ui.send(Message::Terminals(narrow)).await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-split-terminal-narrow"));
        }
    });
}

/// Draws a shell's find bar over its matches, in each look, and in a
/// narrow shell of a split.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_terminal_find`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_terminal_find() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for theme in ["dark", "modern-light", "studio-dark", "studio-light"] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            ui.moves_focus = true;
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            move_over(&mut ui, Point::new(800.0, 400.0)).await;
            let line = "clear; for i in $(seq 40); do printf \"\\e[32mok\\e[0m test $i 한글 \\e[7mtest\\e[0m\\n\"; done; echo fin''ished";
            shell_prints(&mut ui, line, "finished").await;
            let _ = ui.send(command_f()).await;
            ui.type_in("test").await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-terminal-find"));
            ui.type_in("zz").await;
            ui.shoot(&dir, &format!("{theme}-terminal-find-none"));
            for _ in 0..3 {
                let _ = ui.send(Message::Key(Shortcut::SplitTerminal)).await;
            }
            move_over(&mut ui, Point::new(800.0, 400.0)).await;
            ui.type_in(" ").await;
            let _ = ui.send(command_f()).await;
            ui.type_in("test").await;
            ui.shoot(&dir, &format!("{theme}-terminal-find-narrow"));
        }
    });
}

/// A program that asks for the background to pick its colors is told the
/// theme's.
#[cfg(target_os = "macos")]
#[test]
fn a_program_learns_the_background_of_the_theme() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.app.set_theme("light");
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let line = "printf '\\e]11;?\\a'; IFS= read -rs -t 5 -d $'\\a' bg; echo \"got ${bg#*;}\"";
        shell_prints(&mut ui, line, "got rgb:fafa/f9f9/f5f5").await;
    });
}

/// Draws the colors programs print: the 16 of the palette as text and as
/// backgrounds, faint, 256-color and true-color text.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_terminal_colors`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_terminal_colors() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for theme in ["light", "modern-light", "studio-light", "studio-dark"] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let line = "clear; for i in {0..15}; do printf \"\\e[38;5;${i}mtext $i\\e[0m \\e[2;38;5;${i}mfaint\\e[0m \\e[48;5;${i}m on it \\e[0m \\e[7;38;5;${i}m inverse \\e[0m \\e[1;38;5;${i}mbold\\e[0m\\n\"; done; for i in {16..255}; do printf \"\\e[38;5;${i}m%4d\\e[0m\" $i; (( (i - 15) % 24 )) || echo; done; printf '\\e[38;2;255;255;150mtrue color\\e[0m ── ██ \\e[30;47m black on white \\e[0m\\n'; echo fin''ished";
            shell_prints(&mut ui, line, "finished").await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-terminal-colors"));
        }
    });
}

/// Draws an image a program sent to its shell, whole and with its top
/// scrolled out, and the cells of one that never came.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_terminal_images`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_terminal_images() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    // As Claude Code places its thumbnails: cells in the image's colour,
    // marked with the row they show.
    let rows: String = [
        "\u{305}", "\u{30D}", "\u{30E}", "\u{310}", "\u{312}", "\u{33D}",
    ]
    .iter()
    .map(|row| {
        let rest = "\u{10EEEE}".repeat(23);
        format!("| \x1b[38;5;129m\u{10EEEE}{row}{rest}\x1b[0m | text\n")
    })
    .collect();
    // The same cells for an image that never came.
    let missing = rows.replace("38;5;129", "38;5;130");
    let image = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/assets/agents.png");
    let script = dir.join("image.sh");
    let text = format!(
        "clear\nprintf '\\033_Ga=T,U=1,q=2,f=100,i=129,c=24,r=6;'\n\
         base64 < '{image}' | tr -d '\\n'\nprintf '\\033\\\\'\n\
         cat <<'END'\n{rows}\n{missing}END\n"
    );
    std::fs::write(&script, text).expect("script");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for theme in ["studio-dark", "studio-light"] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            move_over(&mut ui, Point::new(800.0, 400.0)).await;
            let line = format!("sh '{}'; echo fin''ished", script.display());
            shell_prints(&mut ui, &line, "finished").await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-terminal-image"));
            let line = "for i in $(seq $(($(tput lines) - 14))); do echo; done; echo scro''lled";
            shell_prints(&mut ui, line, "scrolled").await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-terminal-image-scrolled"));
        }
    });
}

/// Draws each agent's mark where gf names an agent: the terminal list, the
/// worktree cards, the status line, the agent menu and Settings → Connections.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_agent_logos`.
#[cfg(unix)]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_agent_logos() {
    use crate::features::settings_view::{self, AgentRow, Probe};
    use gf_agent::install::HookState;
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let keys = ["claude", "codex", "copilot", "antigravity"];
    let row = |key: &str| AgentRow {
        provider: gf_agent::provider::find(key).expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    };
    pollster::block_on(async {
        for theme in [
            "dark",
            "modern-dark",
            "modern-light",
            "studio-dark",
            "studio-light",
        ] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            ui.app.state.agents_seen = true;
            ui.app.settings_page.agents = keys.iter().map(|k| row(k)).collect();

            // A tree per agent: the main one and three linked trees.
            let root = tempfile::tempdir().expect("trees");
            let base = root.path().canonicalize().expect("real path");
            let main = ui.fixture.repo.path().canonicalize().expect("real path");
            let mut trees = vec![main];
            for name in ["login", "search", "totals"] {
                let tree = base.join(name);
                let at = tree.to_str().expect("path").to_owned();
                ui.fixture
                    .repo
                    .git(&["worktree", "add", "-q", "-b", name, &at, "main"]);
                trees.push(tree);
            }
            let _ = ui.send(Message::Key(Shortcut::Refresh)).await;

            // A shell per agent, each told it runs one.
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    let _ = ui.send(Message::Key(Shortcut::NewTerminal)).await;
                }
                let id = ui.app.tabs[0].terminal.id().expect("a shell");
                ui.app.tabs[0]
                    .terminal
                    .show_session(id, key, &format!("s{i}"));
                let _ = ui
                    .send(Message::Agent(gf_agent::transport::Envelope {
                        provider: (*key).into(),
                        terminal: Some(id.to_string()),
                        sent: None,
                        payload: if *key == "antigravity" {
                            serde_json::json!({
                                "conversationId": format!("s{i}"),
                                "cwd": trees[i],
                                "hookEventName": "PreToolUse",
                                "toolCall": {"name": "run_command", "args": {"CommandLine": "cargo test"}},
                            })
                        } else {
                            serde_json::json!({
                                "session_id": format!("s{i}"),
                                "cwd": trees[i],
                                "hook_event_name": "PreToolUse",
                                "tool_name": "Bash",
                                "tool_input": {"command": "cargo test"},
                            })
                        }
                        .to_string()
                        .into_bytes(),
                    }))
                    .await;
            }
            let _ = ui
                .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
                .await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-agent-logos"));

            // The menu a worktree card opens to start one.
            let main = ui.app.tabs[0].repo.cwd().to_path_buf();
            let _ = ui
                .send(Message::Worktrees(worktrees::Message::StartAgentAt(main)))
                .await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-agent-logos-menu"));
            ui.app.menu = None;

            let _ = ui.send(Message::Key(Shortcut::Settings)).await;
            let _ = ui
                .send(Message::Settings(settings_view::Message::Section(
                    settings_view::Section::Connections,
                )))
                .await;
            ui.app.settings_page.agents = keys.iter().map(|k| row(k)).collect();
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-agent-logos-settings"));
        }
    });
}

/// A worktree card's agent button starts the connected agent in a new
/// shell of that tree: in its tab, or in a tab opened for it.
#[cfg(unix)]
#[test]
fn a_worktree_card_starts_an_agent_in_its_tree() {
    // Shells block on their own runtime: not inside a tokio test.
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(card_starts_an_agent());
}

#[cfg(unix)]
async fn card_starts_an_agent() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::install::HookState;
    let mut ui = Ui::open().await;
    ui.app.settings_page.agents = vec![AgentRow {
        provider: gf_agent::provider::find("claude").expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    }];
    let root = tempfile::tempdir().expect("trees");
    let login = root.path().canonicalize().expect("real path").join("login");
    let at = login.to_str().expect("path").to_owned();
    ui.fixture
        .repo
        .git(&["worktree", "add", "-q", "-b", "login", &at, "main"]);
    let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    ui.settle();
    assert_eq!(start_buttons(&ui), 2, "each card offers to start one");

    // This tab's own tree: a shell in this tab.
    let main = ui.app.tabs[0].repo.cwd().to_path_buf();
    assert!(ui.app.tabs[0].terminal.id().is_none());
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::StartAgentAt(main)))
        .await;
    assert!(ui.app.tabs[0].terminal.id().is_none(), "a menu first");
    let _ = ui.click("Claude Code").await;
    assert!(ui.app.tabs[0].terminal.id().is_some(), "a shell started");

    // A tree with no tab: opened, then started there.
    let _ = ui
        .send(Message::Worktrees(worktrees::Message::StartAgentAt(
            login.clone(),
        )))
        .await;
    let _ = ui.click("Claude Code").await;
    ui.settle();
    assert_eq!(ui.app.tabs.len(), 2, "a tab for the tree");
    assert_eq!(ui.app.tabs[1].repo.cwd(), login.as_path());
    assert!(
        ui.app.tabs[1].terminal.id().is_some(),
        "a shell started there"
    );
}

/// Clicks the first of the cards' `+`.
#[cfg(unix)]
async fn click_start_button(ui: &mut Ui) {
    let button = start_targets(ui).into_iter().next().expect("a `+`");
    let _ = ui.click_at(&button, mouse::Button::Left).await;
}

/// How many places a click on a `+` starts an agent on a card.
#[cfg(unix)]
fn start_buttons(ui: &Ui) -> usize {
    start_targets(ui).len()
}

#[cfg(unix)]
fn start_targets(ui: &Ui) -> Vec<Target> {
    let starts = |m: &Message| matches!(m, Message::Worktrees(worktrees::Message::StartAgentAt(_)));
    let mut found = ui.targets();
    found.retain(|t| {
        t.label.trim() == "+" && ui.press(t.at, mouse::Button::Left).iter().any(starts)
    });
    found
}

/// Draws worktree cards with the agent button: none at work (the button on
/// each card), then an agent at work in one (its line and `+`).
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_card_agent_button`.
#[cfg(unix)]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_card_agent_button() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::install::HookState;
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let row = |key: &str| AgentRow {
        provider: gf_agent::provider::find(key).expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    };
    pollster::block_on(async {
        for (theme, keys) in [
            ("dark", vec!["claude"]),
            ("modern-dark", vec!["claude", "codex"]),
            ("modern-light", vec!["claude", "codex"]),
            ("studio-dark", vec!["claude", "codex"]),
        ] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            ui.app.state.agents_seen = true;
            ui.app.settings_page.agents = keys.iter().map(|k| row(k)).collect();
            let root = tempfile::tempdir().expect("trees");
            let base = root.path().canonicalize().expect("real path");
            for name in ["login", "search"] {
                let at = base.join(name).to_str().expect("path").to_owned();
                ui.fixture
                    .repo
                    .git(&["worktree", "add", "-q", "-b", name, &at, "main"]);
            }
            let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
            let _ = ui
                .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
                .await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-card-agent-button"));

            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let id = ui.app.tabs[0].terminal.id().expect("a shell");
            let _ = ui
                .send(Message::Agent(gf_agent::transport::Envelope {
                    provider: "claude".into(),
                    terminal: Some(id.to_string()),
                    sent: None,
                    payload: format!(
                        r#"{{"session_id":"s","cwd":"{}","hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{{"file_path":"src/app.rs"}}}}"#,
                        base.join("login").display()
                    )
                    .into_bytes(),
                }))
                .await;
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-card-agent-button-busy"));
            if keys.len() > 1 {
                let main = ui.app.tabs[0].repo.cwd().to_path_buf();
                let _ = ui
                    .send(Message::Worktrees(worktrees::Message::StartAgentAt(main)))
                    .await;
                ui.settle();
                ui.shoot(&dir, &format!("{theme}-card-agent-button-menu"));
                ui.app.menu = None;
            }
        }
    });
}

/// Shoots the window with the pointer resting `at`, so what hovering there
/// tells is shown.
#[cfg(unix)]
pub(super) fn shoot_hover(ui: &Ui, at: Point, dir: &std::path::Path, name: &str) {
    let mut sim = ui.simulator();
    sim.point_at(at);
    let moved = || iced::Event::Mouse(mouse::Event::CursorMoved { position: at });
    sim.simulate([moved()]);
    let _ = sim.frame(&ui.app.theme());
    std::thread::sleep(crate::widgets::DETAILS_AFTER * 2);
    sim.simulate([moved()]);
    let (size, rgba) = sim.pixels(&ui.app.theme());
    let file = format!("{name}-{}x{}.rgba", size.width, size.height);
    std::fs::write(dir.join(file), rgba).expect("write the shot");
}

/// Draws the task line of the worktree cards (an agent's, and the last
/// session of a tree without one) and what hovering an agent tells: at work,
/// asking and done.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_agent_recaps`.
#[cfg(unix)]
#[test]
#[ignore = "writes screenshots; run by hand"]
fn shots_of_agent_recaps() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::history::{History, Record};
    use gf_agent::install::HookState;
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        for theme in ["studio-dark", "studio-light", "modern-dark", "dark"] {
            let mut ui = Ui::open().await;
            ui.app.set_theme(theme);
            ui.app.state.agents_seen = true;
            ui.app.settings_page.agents = vec![AgentRow {
                provider: gf_agent::provider::find("claude").expect("provider"),
                file: PathBuf::from("settings.json"),
                found: true,
                hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
                after_install: None,
                line: gf_agent::status_line::LineState::Unavailable,
                additional_hook_file: None,
                messages: Probe::Known(gf_agent::register::ServerState::Registered(
                    "gf-agent-mcp".into(),
                )),
            }];
            let root = tempfile::tempdir().expect("trees");
            let base = root.path().canonicalize().expect("real path");
            for name in ["login", "search"] {
                let at = base.join(name).to_str().expect("path").to_owned();
                ui.fixture
                    .repo
                    .git(&["worktree", "add", "-q", "-b", name, &at, "main"]);
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_secs()
                + 1;
            let mut history = History::default();
            history.prompted(Record {
                agent: "claude".into(),
                session: "old".into(),
                title: "검색 결과 정렬 기준 바꾸기".into(),
                titled: true,
                cwd: base.join("search"),
                transcript: None,
                used: now,
                seen: now,
                role: None,
                usage: None,
            });
            let _ = ui.send(Message::AgentSessions(history)).await;
            let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
            let _ = ui
                .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
                .await;
            let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
            let shell = ui.app.tabs[0].terminal.id().expect("a shell");
            let login = base.join("login");
            let hook = |mut raw: serde_json::Value| {
                raw["session_id"] = "s".into();
                raw["cwd"] = login.to_str().expect("path").into();
                Message::Agent(gf_agent::transport::Envelope {
                    provider: "claude".into(),
                    terminal: Some(shell.to_string()),
                    sent: None,
                    payload: raw.to_string().into_bytes(),
                })
            };
            let bash = |event: &str, command: &str| {
                serde_json::json!({
                    "hook_event_name": event,
                    "tool_name": "Bash",
                    "tool_input": {"command": command},
                })
            };
            // `down`: how far below the task line, to point at the state.
            let hover = |ui: &mut Ui, name: &str, down: f32| {
                ui.settle();
                let mut at = text_center(ui, "Fix login redirect");
                at.y += down;
                shoot_hover(ui, at, &dir, &format!("{theme}-recap-{name}"));
            };
            let _ = ui
                .send(hook(serde_json::json!({
                    "hook_event_name": "UserPromptSubmit",
                    "prompt": "Fix login redirect",
                })))
                .await;
            for command in ["rg timeout src", "cargo check", "cargo test login"] {
                let _ = ui.send(hook(bash("PreToolUse", command))).await;
            }
            // Its subagents, on the card and in the hover: one at work and
            // one finished.
            for (id, event) in [
                ("a", "SubagentStart"),
                ("b", "SubagentStart"),
                ("a", "SubagentStop"),
            ] {
                let _ = ui
                    .send(hook(serde_json::json!({
                        "hook_event_name": event,
                        "agent_id": id,
                        "agent_type": "Explore",
                    })))
                    .await;
            }
            hover(&mut ui, "working", 0.0);
            let _ = ui
                .send(hook(bash("PermissionRequest", "cargo test login")))
                .await;
            hover(&mut ui, "asking", 0.0);
            let _ = ui
                .send(hook(serde_json::json!({
                    "hook_event_name": "UserPromptSubmit",
                    "prompt": "테스트도 추가해줘",
                })))
                .await;
            let _ = ui.send(hook(bash("PreToolUse", "cargo test"))).await;
            std::fs::write(login.join("login.rs"), "fn login() {}\n").expect("write");
            let _ = ui
                .send(hook(serde_json::json!({
                    "hook_event_name": "Stop",
                    "last_assistant_message": "세션이 만료된 뒤에도 원래 보던 화면으로 돌아가도록 고쳤고, 테스트 3개를 추가했습니다.\n\n- `login.rs`: 만료 전 주소를 보관합니다.\n- 전체 테스트가 통과합니다.",
                })))
                .await;
            hover(&mut ui, "done", 0.0);
            hover(&mut ui, "state", 18.0);
        }
    });
}

/// Draws the banner that offers to connect the installed agents, over a
/// repository and the welcome screen, and the question it asks.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_the_agent_guide`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_the_agent_guide() {
    use crate::features::settings_view::{AgentRow, Probe};
    let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("shot dir");
    let rows: Vec<_> = gf_agent::provider::ALL
        .into_iter()
        .map(|provider| AgentRow {
            provider,
            file: PathBuf::from("settings.json"),
            found: true,
            hook: Probe::Known(gf_agent::install::HookState::Absent),
            after_install: None,
            line: gf_agent::status_line::LineState::Unavailable,
            additional_hook_file: None,
            messages: Probe::Known(gf_agent::register::ServerState::Absent),
        })
        .collect();
    for theme in ["dark", "modern-light", "studio-dark", "studio-light"] {
        for (screen, mut ui) in [("repo", Ui::open().await), ("welcome", Ui::welcome().await)] {
            ui.app.set_theme(theme);
            ui.app.settings_page.agents.clone_from(&rows);
            ui.settle();
            ui.shoot(&dir, &format!("{theme}-guide-{screen}"));
            let connect = crate::features::agent_guide::Message::Connect;
            let _ = ui.send(Message::AgentGuide(connect)).await;
            ui.shoot(&dir, &format!("{theme}-guide-{screen}-ask"));
        }
    }
}

/// Draws Settings → Connections with a outdated setup, and its offer in the
/// status line, in each look.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_of_an_outdated`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_an_outdated_agent_hook() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::install::HookState;
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let row = |key: &str, hook| AgentRow {
        provider: gf_agent::provider::find(key).expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(hook),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    };
    for theme in ["dark", "modern-light", "studio-dark"] {
        let mut ui = Ui::open().await;
        ui.app.set_theme(theme);
        let rows = vec![
            row("claude", HookState::Outdated("gf-agent-hook".into())),
            row("codex", HookState::Installed("gf-agent-hook".into())),
            row("copilot", HookState::Absent),
            row("antigravity", HookState::Absent),
        ];
        ui.app.settings_page.agents = rows.clone();
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-update-offer"));
        let _ = ui.send(Message::ConnectAgents).await;
        ui.app.settings_page.agents = rows;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-update-settings"));
    }
}

/// Draws the worktrees panel in each look, case by case: only the main
/// tree; then linked trees on a branch with work of its own (open in a tab,
/// touching a file main also changed), detached, locked, and one whose
/// folder is gone; then the linked tree's own tab.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_worktrees() {
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    for theme in [
        "dark",
        "modern-dark",
        "modern-light",
        "studio-dark",
        "studio-light",
    ] {
        let mut ui = Ui::open().await;
        ui.app.set_theme(theme);
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-worktrees-main-only"));

        let root = tempfile::tempdir().expect("trees");
        // git lists trees by their real path (`/private/var/…` on macOS).
        let base = root.path().canonicalize().expect("real path");
        let at = |name: &str| base.join(name);
        let path = |p: &std::path::Path| p.to_str().expect("path").to_owned();
        let repo = &ui.fixture.repo;
        let feat = at("feat-login");
        repo.git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/login",
            &path(&feat),
            "main",
        ]);
        std::fs::write(feat.join("a.txt"), "login form\n").expect("write");
        std::fs::write(feat.join("login.rs"), "fn login() {}\n").expect("write");
        repo.git(&["-C", &path(&feat), "add", "login.rs"]);
        repo.git(&["-C", &path(&feat), "commit", "-qm", "Add the login form"]);
        std::fs::write(feat.join("login.rs"), "fn login() { todo!() }\n").expect("write");
        let detached = at("review");
        repo.git(&[
            "worktree",
            "add",
            "-q",
            "--detach",
            &path(&detached),
            "HEAD~1",
        ]);
        let locked = at("hotfix");
        repo.git(&["worktree", "add", "-q", &path(&locked), "feature"]);
        repo.git(&[
            "worktree",
            "lock",
            "--reason",
            "on a USB drive",
            &path(&locked),
        ]);
        let gone = at("old-spike");
        repo.git(&["worktree", "add", "-q", "-b", "spike", &path(&gone), "main"]);
        std::fs::remove_dir_all(&gone).expect("remove");

        let _ = ui.send(Message::Key(Shortcut::Refresh)).await;
        let _ = ui.send(Message::Open(feat.clone())).await;
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-worktrees-many"));

        let _ = ui
            .send(Message::Worktrees(worktrees::Message::Select(feat.clone())))
            .await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-worktrees-selected"));

        let _ = ui.send(Message::Tabs(tabs::Message::Select(1))).await;
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-worktrees-linked-tab"));
        drop(ui);
    }
}

/// Draws the external editor's places in each look: a file menu naming
/// the editor, Settings → Editor, the editor dialog, and the dialog asking
/// again after a failure.
/// `GF_SHOT_DIR=<dir> cargo test -p gf-app -- --ignored shots_`.
#[tokio::test]
#[ignore = "writes screenshots; run by hand"]
async fn shots_of_the_external_editor() {
    use crate::platform::editors::Found;
    let Some(dir) = std::env::var_os("GF_SHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("shot dir");
    let apps = tempfile::tempdir().expect("apps");
    let found: Vec<Found> = ["Visual Studio Code", "Cursor", "Zed", "IntelliJ IDEA"]
        .into_iter()
        .map(|name| {
            let path = apps.path().join(format!("{name}.app"));
            std::fs::create_dir(&path).expect("app");
            Found {
                name: name.into(),
                path,
            }
        })
        .collect();
    for theme in [
        "dark",
        "modern-dark",
        "modern-light",
        "studio-dark",
        "studio-light",
    ] {
        let mut ui = a_txt_shown().await;
        ui.app.set_theme(theme);
        let _ = ui.send(Message::EditorsFound(found.clone())).await;
        let _ = ui.right_click("a.txt").await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-editor-file-menu"));
        let _ = ui.send(Message::Key(Shortcut::Escape)).await;

        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(
                settings_view::Section::Editor,
            )))
            .await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-editor-settings"));

        let _ = ui
            .send(Message::Settings(settings_view::Message::ToggleEditors))
            .await;
        let _ = ui.send(Message::EditorsFound(found.clone())).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-editor-dropdown"));
        let _ = ui
            .send(Message::Settings(settings_view::Message::CloseEditors))
            .await;
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;

        // The chosen editor is gone: asked again, with the reason.
        ui.app.settings.editor.app = "Zed".into();
        std::fs::remove_dir(apps.path().join("Zed.app")).expect("uninstall");
        let _ = ui.send(Message::Key(Shortcut::OpenInEditor)).await;
        // It looks again (tests find none): what this machine still has.
        let left: Vec<Found> = found.iter().filter(|f| f.path.exists()).cloned().collect();
        let _ = ui.send(Message::EditorsFound(left)).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-editor-failed"));

        // Told where it went: the path dialog, then the row with it.
        let _ = ui
            .send(Message::Settings(settings_view::Message::CloseEditors))
            .await;
        let _ = ui
            .send(Message::Settings(settings_view::Message::PickEditor(
                settings_view::EditorPick::Location,
            )))
            .await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-editor-path-dialog"));
        let moved = apps.path().join("Tools/Zed.app");
        std::fs::create_dir_all(&moved).expect("moved");
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(
                0,
                moved.display().to_string(),
            )))
            .await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        ui.settle();
        ui.shoot(&dir, &format!("{theme}-editor-path-set"));
        std::fs::remove_dir_all(apps.path().join("Tools")).expect("clean");
        ui.app.settings.editor.path = None;
        std::fs::create_dir(apps.path().join("Zed.app")).expect("reinstall");
    }
}

// The shell's environment is read back through the POSIX shell.
#[cfg(unix)]
#[test]
fn an_agent_in_a_shell_shows_what_it_does_and_when_it_asks() {
    use iced_term::BackendCommand;
    use iced_term::Event::BackendCall;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        // Shells name the socket to their agents once gf listens.
        let _ = ui.send(Message::AgentSocket(true)).await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("a shell");

        // The shell tells agents where gf listens and which shell they run in.
        let _ = ui
            .send(Message::Terminal(BackendCall(
                id,
                BackendCommand::Write(b"echo \"<$GF_TERMINAL_ID|$GF_AGENT_SOCKET>\"\r".to_vec()),
            )))
            .await;
        let subscription = ui.app.tabs[0]
            .terminal
            .subscriptions()
            .next()
            .expect("running");
        let mut events = iced::advanced::subscription::into_recipes(subscription)
            .pop()
            .expect("terminal subscription")
            .stream(iced::futures::stream::pending().boxed());
        let expected = format!("<{id}|{}>", ui.app.agent_socket.display());
        // The socket's path may wrap at the shell's width.
        let unwrapped = |ui: &Ui| ui.app.tabs[0].terminal.screen_text(id).replace('\n', "");
        tokio::time::timeout(Duration::from_secs(15), async {
            while !unwrapped(&ui).contains(&expected) {
                if let Some(event) = events.next().await {
                    let _ = ui.send(Message::Terminal(event)).await;
                }
            }
        })
        .await
        .expect("the shell has the agent variables");

        let hook = |json: &str| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(id.to_string()),
                sent: None,
                payload: json.as_bytes().to_vec(),
            })
        };
        let base = r#""session_id":"s","cwd":"/work/repo""#;
        let tool = r#""tool_name":"Bash","tool_input":{"command":"rm x"}"#;
        let _ = ui
            .send(hook(&format!(
                r#"{{{base},"hook_event_name":"PreToolUse",{tool}}}"#
            )))
            .await;
        assert!(ui.shows("TERMINAL · Claude · Bash rm x"));
        assert!(!ui.app.tabs[0].terminal.asking());

        let _ = ui
            .send(hook(&format!(
                r#"{{{base},"hook_event_name":"PermissionRequest",{tool}}}"#
            )))
            .await;
        assert!(ui.shows("TERMINAL · Claude · asks to run Bash rm x"));
        assert!(ui.app.tabs[0].terminal.asking(), "the tab is marked");

        // Allowed: the tool runs, the question is gone.
        let _ = ui
            .send(hook(&format!(
                r#"{{{base},"hook_event_name":"PostToolUse",{tool}}}"#
            )))
            .await;
        assert!(!ui.app.tabs[0].terminal.asking());
        let _ = ui
            .send(hook(&format!(
                r#"{{{base},"hook_event_name":"SessionEnd","reason":"exit"}}"#
            )))
            .await;
        assert!(!ui.shows("TERMINAL · Claude"));
        // Events for shells gf does not have are dropped.
        let _ = ui
            .send(Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some("999999".into()),
                sent: None,
                payload: br#"{"session_id":"s","hook_event_name":"Stop"}"#.to_vec(),
            }))
            .await;
        assert!(!ui.shows("claude") && !ui.shows("Claude"));
    });
}

/// Codex's hooks run in a server shared by every terminal and name the
/// shell that started it; Codex may also report as Claude, through hooks it
/// imported. Neither may touch another shell's agent.
#[cfg(unix)]
#[test]
fn a_codex_event_goes_to_its_session_not_to_the_shell_it_names() {
    // Shells block on their own runtime: not inside a tokio test.
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        use gf_agent::Activity::{Waiting, Working};
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let claude = ui.app.tabs[0].terminal.id().expect("a shell");
        let _ = ui.send(Message::Key(Shortcut::NewTerminal)).await;
        let codex = ui.app.tabs[0].terminal.id().expect("a shell");
        let shells = &mut ui.app.tabs[0].terminal;
        shells.show_session(claude, "claude", "c");
        shells.show_session(codex, "codex", "x");
        for (provider, terminal) in [("codex", Some(claude)), ("claude", Some(claude))] {
            let _ = ui
                .send(Message::Agent(gf_agent::transport::Envelope {
                    provider: provider.into(),
                    terminal: terminal.map(|id| id.to_string()),
                    sent: None,
                    payload: br#"{"session_id":"x","turn_id":"t","cwd":"/work/repo","hook_event_name":"UserPromptSubmit"}"#
                        .to_vec(),
                }))
                .await;
        }
        let shells = &ui.app.tabs[0].terminal;
        assert_eq!(shells.agent_activity(codex), Some(Working));
        assert_eq!(shells.agent_activity(claude), Some(Waiting));
        assert_eq!(shells.shell_of_session("claude", "c"), Some(claude));
    });
}

#[tokio::test]
async fn the_agent_button_offers_to_connect_and_shows_agents_at_work() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::install::HookState;
    let mut ui = Ui::open().await;
    let row = |key: &str, found: bool, hooked: bool| AgentRow {
        provider: gf_agent::provider::find(key).expect("provider"),
        file: PathBuf::from("settings.json"),
        found,
        hook: Probe::Known(if hooked {
            HookState::Installed("gf-agent-hook".into())
        } else {
            HookState::Absent
        }),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    };
    // Installed but not connected: an offer to connect it, leading to
    // Settings → Connections, until that page has been seen.
    ui.app.settings_page.agents = vec![row("claude", true, false), row("codex", false, true)];
    // The banner offers it first; closed, the status line goes on.
    assert!(ui.shows("Connect your AI agents") && !ui.shows("✦"));
    ui.app.state.agent_guide_closed = true;
    assert!(ui.shows("connect agent"));
    let offer = ui
        .targets()
        .into_iter()
        .find(|t| t.label == "✦")
        .expect("the offer")
        .at;
    assert!(matches!(
        ui.press(offer, mouse::Button::Left).as_slice(),
        [Message::ConnectAgents]
    ));
    ui.app.state.agents_seen = true;
    assert!(!ui.shows("✦"));
    // Not installed: nothing to offer.
    ui.app.state.agents_seen = false;
    ui.app.settings_page.agents = vec![row("codex", false, false)];
    assert!(!ui.shows("✦"));

    // Connected, none at work: nothing here (agents start from the
    // worktree cards).
    ui.app.settings_page.agents = vec![row("claude", true, true), row("codex", false, true)];
    assert!(!ui.shows("✦"));
    let button = |ui: &Ui, mark: &str| {
        ui.targets()
            .into_iter()
            .find(|t| t.label == mark)
            .expect("the agent button")
    };
    let agent = |state| worktrees::AgentCard {
        shell: 999,
        folder: PathBuf::from("/work/repo"),
        key: "claude",
        session: None,
        state,
        task: None,
        status: "Bash rm x".into(),
        subagents: Vec::new(),
        since: std::time::Instant::now(),
        recap: worktrees::Recap::default(),
        turn: None,
        turn_files: None,
        waiting: 0,
        address: None,
        elsewhere: false,
        started_by: None,
        role: None,
        usage: None,
    };

    // An agent that asks for permission: its mark, and pressing shows it.
    ui.app.agent_cards = vec![agent(worktrees::AgentState::Asking)];
    let at = button(&ui, "?").at;
    assert!(matches!(
        ui.press(at, mouse::Button::Left).as_slice(),
        [Message::Terminals(terminal::Message::ShowAgent(999))]
    ));
    // At its prompt, with nothing known of its limits: the same.
    ui.app.agent_cards = vec![agent(worktrees::AgentState::Waiting)];
    // Others use this mark too: the status line comes last.
    let mark = ui.targets().into_iter().rfind(|t| t.label == "○");
    let at = mark.expect("the agent button").at;
    assert!(matches!(
        ui.press(at, mouse::Button::Left).as_slice(),
        [Message::Terminals(terminal::Message::ShowAgent(999))]
    ));
    // At work: the same, with the working mark.
    ui.app.agent_cards = vec![agent(worktrees::AgentState::Working)];
    let at = button(&ui, crate::widgets::SPINNER[0]).at;
    assert!(matches!(
        ui.press(at, mouse::Button::Left).as_slice(),
        [Message::Terminals(terminal::Message::ShowAgent(999))]
    ));
    // Several: pressing lists them all, and one is chosen there.
    let mut idle = agent(worktrees::AgentState::Waiting);
    idle.shell = 998;
    ui.app.agent_cards = vec![idle, agent(worktrees::AgentState::Working)];
    assert!(ui.shows("Claude ·2"));
    let at = button(&ui, crate::widgets::SPINNER[0]).at;
    assert!(matches!(
        ui.press(at, mouse::Button::Left).as_slice(),
        [Message::AgentMenu]
    ));
    let _ = ui.app.open_agent_menu();
    let menu = ui.app.menu.as_ref().expect("the list");
    assert_eq!(
        menu.labels(),
        ["Claude · repo — Bash rm x", "Claude · repo — Bash rm x"]
    );
    if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
        for theme in ["studio-dark", "studio-light", "dark", "modern-dark"] {
            ui.app.set_theme(theme);
            ui.shoot(dir.as_ref(), &format!("{theme}-agent-list"));
        }
    }
    ui.app.menu = None;
    ui.app.agent_cards.clear();
    assert!(!ui.shows("claude") && !ui.shows("Claude"));
}

#[tokio::test]
async fn the_offer_to_connect_an_agent_opens_agents_once() {
    let mut ui = Ui::welcome().await;
    assert!(!ui.app.state.agents_seen);
    let _ = ui.send(Message::ConnectAgents).await;
    assert!(ui.app.settings_open);
    assert_eq!(
        ui.app.settings_page.section,
        settings_view::Section::Connections
    );
    // No agent to see there yet: nothing to remember.
    assert!(!ui.app.state.agents_seen);
    // Seen: the status line no longer offers it.
    ui.app.settings_page.agents = vec![super::agent_role_tests::row("codex")];
    let section = settings_view::Section::Connections;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(section)))
        .await;
    assert!(ui.app.state.agents_seen);
    // Pressed again while Settings is open, it stays open.
    let _ = ui.send(Message::ConnectAgents).await;
    assert!(ui.app.settings_open);
}

#[tokio::test]
async fn settings_connect_an_agent_and_disconnect_it() {
    use crate::features::settings_view::Probe;
    use gf_agent::install::HookState;
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    let shipped = home.path().join("shipped-bridge");
    std::fs::write(&shipped, "bridge").expect("bridge");
    ui.app.agent_home = agents::Home::at(home.path(), Some(shipped));
    let file = home.path().join(".claude").join("settings.json");
    std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
    std::fs::write(&file, "{\"model\": \"opus\"}").expect("settings");
    let claude = |ui: &Ui| {
        ui.app
            .settings_page
            .agents
            .iter()
            .find(|r| r.provider.key == "claude")
            .map(|r| r.hook.clone())
    };

    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Connections,
        )))
        .await;
    assert_eq!(
        ui.app.settings_page.agents.len(),
        gf_agent::provider::ALL.len()
    );
    assert_eq!(claude(&ui), Some(Probe::Known(HookState::Absent)));

    // Asked first; then the bridge is copied to gf's data folder and named
    // in Claude's settings, the user's own settings kept.
    let _ = ui
        .send(Message::Settings(settings_view::Message::AgentHook(
            "claude", true,
        )))
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Connect Claude Code")
    );
    assert!(
        !std::fs::read_to_string(&file)
            .expect("settings")
            .contains("gf-agent-hook")
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let placed = ui
        .app
        .paths
        .data_dir()
        .join("bin")
        .join(format!("gf-agent-hook{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(std::fs::read_to_string(&placed).expect("copied"), "bridge");
    let text = std::fs::read_to_string(&file).expect("settings");
    assert!(text.contains("\"model\": \"opus\""), "{text}");
    // The command as written for the platform (`/` and a short name on
    // Windows).
    let command = gf_agent::install::command(
        &crate::platform::hook_path(&placed),
        gf_agent::provider::find("claude").expect("claude"),
    );
    assert!(
        text.contains(&format!("\"command\": \"{command}\"")),
        "{text}"
    );
    assert!(matches!(
        claude(&ui),
        Some(Probe::Known(HookState::Installed(_)))
    ));
    assert!(ui.shows("Claude Code connected from its next start"));

    let _ = ui
        .send(Message::Settings(settings_view::Message::AgentHook(
            "claude", false,
        )))
        .await;
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let text = std::fs::read_to_string(&file).expect("settings");
    assert!(!text.contains("gf-agent-hook"), "{text}");
    assert_eq!(claude(&ui), Some(Probe::Known(HookState::Absent)));
    assert!(ui.shows("Claude Code disconnected"));
}

/// Hooks an older gf put in lack events: the status line and Settings say
/// so, and Update adds them.
#[tokio::test]
async fn settings_update_the_hook_of_an_older_gf() {
    use gf_agent::install::{self, Change, HookState};
    let mut ui = Ui::open().await;
    let home = tempfile::tempdir().expect("home");
    let shipped = home.path().join("shipped-bridge");
    std::fs::write(&shipped, "bridge").expect("bridge");
    ui.app.agent_home = agents::Home::at(home.path(), Some(shipped));
    let claude = gf_agent::provider::find("claude").expect("claude");
    let target = install::target(claude, home.path(), |_| None).expect("target");
    let old_bridge = home.path().join("old").join("gf-agent-hook");
    std::fs::create_dir_all(old_bridge.parent().expect("folder")).expect("folder");
    std::fs::write(&old_bridge, "bridge").expect("old bridge");
    install::apply(&target, &Change::Install(old_bridge.clone(), None)).expect("install");
    let old = std::fs::read_to_string(&target.file)
        .expect("settings")
        .replace("\"SubagentStop\"", "\"Setup\"");
    std::fs::write(&target.file, old).expect("an older gf's hooks");

    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Connections,
        )))
        .await;
    assert!(ui.shows("outdated setup"));
    // Offered only for an agent that is here to use them.
    assert_eq!(ui.app.settings_page.incomplete_agents().count(), 0);
    for row in &mut ui.app.settings_page.agents {
        row.found = true;
    }
    assert!(ui.shows("outdated setup") && ui.shows("update agents"));

    ui.click("[ Update ]").await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Update Claude Code")
    );
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let state = install::state(&target, || None).expect("state");
    assert!(
        matches!(&state, HookState::Installed(c) if !c.contains(&*old_bridge.to_string_lossy())),
        "{state:?}"
    );
    assert!(!ui.shows("outdated setup") && !ui.shows("update agents"));
}

#[tokio::test]
async fn settings_connect_copilot_with_a_hook_file_of_gfs_own() {
    use crate::features::settings_view::Probe;
    use gf_agent::install::HookState;
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    let shipped = home.path().join("shipped-bridge");
    std::fs::write(&shipped, "bridge").expect("bridge");
    let server = format!("gf-agent-mcp{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(home.path().join(server), "server").expect("server");
    ui.app.agent_home = agents::Home::at(home.path(), Some(shipped));
    let copilot_home = home.path().join(".copilot");
    std::fs::create_dir_all(&copilot_home).expect("folder");
    let settings = copilot_home.join("settings.json");
    std::fs::write(&settings, "{\"theme\": \"dim\"}").expect("settings");
    let file = copilot_home.join("hooks").join("gf.json");
    let copilot = |ui: &Ui| {
        ui.app
            .settings_page
            .agents
            .iter()
            .find(|r| r.provider.key == "copilot")
            .map(|r| r.hook.clone())
    };

    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui
        .send(Message::Settings(settings_view::Message::Section(
            settings_view::Section::Connections,
        )))
        .await;
    assert_eq!(copilot(&ui), Some(Probe::Known(HookState::NoFile)));
    // The path as the system writes it (`hooks\gf.json` on Windows).
    let shown = format!("hooks{}gf.json", std::path::MAIN_SEPARATOR);
    assert!(ui.shows(&shown), "{shown}");

    let _ = ui
        .send(Message::Settings(settings_view::Message::AgentHook(
            "copilot", true,
        )))
        .await;
    assert_eq!(
        ui.app.dialog.as_ref().map(|d| d.title.as_str()),
        Some("Connect GitHub Copilot CLI")
    );
    assert!(ui.shows("Adds gf to its settings"));
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    let text = std::fs::read_to_string(&file).expect("hook file");
    assert!(text.contains("\"version\": 1"), "{text}");
    assert!(text.contains("gf-agent-hook"), "{text}");
    assert_eq!(
        std::fs::read_to_string(&settings).expect("settings"),
        "{\"theme\": \"dim\"}",
        "the user's settings are left alone"
    );
    assert!(matches!(
        copilot(&ui),
        Some(Probe::Known(HookState::Installed(_)))
    ));

    let _ = ui
        .send(Message::Settings(settings_view::Message::AgentHook(
            "copilot", false,
        )))
        .await;
    assert!(ui.shows("Takes gf out of"));
    let servers = copilot_home.join("mcp-config.json");
    let read = || std::fs::read_to_string(&servers).expect("servers");
    assert!(read().contains("gf-agent-mcp"), "{}", read());
    let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert!(!read().contains("gf-agent-mcp"), "{}", read());
    assert!(!file.exists());
    assert_eq!(copilot(&ui), Some(Probe::Known(HookState::NoFile)));
    assert!(ui.shows("GitHub Copilot CLI disconnected"));
}

// Replays Copilot's captured permission notice in the app's POSIX shell.
#[cfg(unix)]
#[test]
fn copilot_cancelled_permission_clears_the_card() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let home = tempfile::tempdir().expect("home");
        ui.app.agent_home = agents::Home::at(home.path(), None);
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("shell");
        let root = ui.app.tabs[0].repo.cwd().to_owned();
        let session = "92df4c6d-8e90-40b7-a7f6-6df5ecad680c";
        let hook = |raw: serde_json::Value| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: "copilot".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: raw.to_string().into_bytes(),
            })
        };
        let activity = |ui: &Ui| {
            ui.app.tabs[0]
                .worktrees
                .agent_on(&root)
                .map(|agent| agent.state)
        };
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": session,
                "cwd": root,
                "tool_name": "Bash",
                "tool_input": {"command": "touch made-by-copilot.txt"},
            })))
            .await;
        // A nested subagent names its own session; it is still this agent's.
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "inner",
                "agent_id": "inner",
                "parent_agent_id": "middle",
                "cwd": root,
                "prompt": "look",
            })))
            .await;
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Working));
        let watch = ui.app.update(hook(serde_json::json!({
            "hook_event_name": "Notification",
            "sessionId": session,
            "cwd": root,
            "notification_type": "permission_prompt",
            "message": "Run command: touch made-by-copilot.txt",
        })));
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Asking));
        let log = home
            .path()
            .join(".copilot")
            .join("session-state")
            .join(session);
        std::fs::create_dir_all(&log).expect("session folder");
        // Answered after the notice came: the captured log, moved later.
        let captured =
            include_str!("../../../gf-agent/tests/fixtures/copilot-permission/04-cancelled.jsonl");
        std::fs::write(
            log.join("events.jsonl"),
            captured.replace("\"2026-12-08T", "\"2999-12-08T"),
        )
        .expect("cancelled request");
        let _ = ui.finish(watch).await;
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Waiting));
        // Copilot's notice after the cancel neither asks again nor starts
        // another watch on the log.
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "Notification",
                "sessionId": session,
                "cwd": root,
                "notification_type": "permission_prompt",
                "message": "Run command: touch made-by-copilot.txt",
            })))
            .await;
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Waiting));
        assert!(!ui.app.tabs[0].terminal.watching_permission(shell));
    });
}

// Uses the app's ordinary POSIX shell to replay Claude's captured permission events.
#[cfg(unix)]
#[test]
fn claude_rejection_clears_the_card_and_ignores_a_late_notification() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("shell");
        let root = ui.app.tabs[0].repo.cwd().to_owned();
        let transcript = tempfile::tempdir().expect("transcript directory");
        let session = "02a5b78e-1320-46c2-91f6-87de2a9d67a5";
        let path = transcript.path().join(format!("{session}.jsonl"));
        let hook = |event| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: serde_json::json!({
                    "session_id": session,
                    "cwd": root,
                    "transcript_path": path,
                    "prompt_id": "b8209b9c-3afb-4277-a860-6f53d730af5a",
                    "hook_event_name": event,
                    "tool_name": (event == "PermissionRequest").then_some("Write"),
                    "notification_type": "permission_prompt",
                })
                .to_string()
                .into_bytes(),
            })
        };
        let activity = |ui: &Ui| {
            ui.app.tabs[0]
                .worktrees
                .agent_on(&root)
                .map(|agent| agent.state)
        };
        let watch = ui.app.update(hook("PermissionRequest"));
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Asking));
        std::fs::write(
            &path,
            include_bytes!(
                "../../../gf-agent/tests/fixtures/claude-permission/05-user-rejected.jsonl"
            ),
        )
        .expect("append real denial fixture");
        let _ = ui.finish(watch).await;
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Waiting));
        let _ = ui.send(hook("Notification")).await;
        assert_eq!(activity(&ui), Some(worktrees::AgentState::Waiting));
    });
}

// The shell runs on a PTY; agents report through it (POSIX shells here).
#[cfg(unix)]
#[test]
fn an_agent_session_is_remembered_by_its_title_and_can_be_continued() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::history::History;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.app.settings_page.agents = vec![AgentRow {
            provider: gf_agent::provider::find("claude").expect("provider"),
            file: PathBuf::from("settings.json"),
            found: true,
            hook: Probe::Known(gf_agent::install::HookState::Installed(
                "gf-agent-hook".into(),
            )),
            after_install: None,
            line: gf_agent::status_line::LineState::Unavailable,
            additional_hook_file: None,
            messages: Probe::Known(gf_agent::register::ServerState::Registered(
                "gf-agent-mcp".into(),
            )),
        }];
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("a shell");
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        let _ = ui.send(Message::AgentSessions(History::default())).await;
        let tree = ui.app.tabs[0].worktrees.cards()[0].tree.path.clone();
        let logs = tempfile::tempdir().expect("transcripts");
        let transcript = logs.path().join("s1.jsonl");
        std::fs::write(&transcript, "").expect("transcript");
        let hook = |event: &str| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: serde_json::json!({
                    "session_id": "s1",
                    "cwd": tree,
                    "hook_event_name": event,
                    "transcript_path": transcript,
                    "prompt": "please look at the login",
                })
                .to_string()
                .into_bytes(),
            })
        };
        let saved = |ui: &Ui| crate::store::agent_sessions::load(&ui.app.store).expect("saved");
        let title = |ui: &Ui| {
            ui.app
                .sessions
                .history
                .find("claude", "s1")
                .map(|r| r.title.clone())
        };

        // Stands in for the agent: at its prompt, titles are the shell's.
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                shell,
                iced_term::BackendCommand::Write(b"sleep 300\r".to_vec()),
            )))
            .await;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while !matches!(
            ui.app.tabs[0]
                .terminal
                .session(shell)
                .expect("shell")
                .current_job(),
            crate::features::terminal::Job::Running(Some(program)) if program == "sleep"
        ) {
            assert!(std::time::Instant::now() < deadline, "it never ran");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // One that only started has nothing to go back to.
        let _ = ui.send(hook("SessionStart")).await;
        assert_eq!(title(&ui), None);
        assert!(!ui.app.tabs[0].worktrees.has_sessions(&tree));
        // Its first prompt names it, until the agent does.
        let _ = ui.send(hook("UserPromptSubmit")).await;
        assert_eq!(title(&ui).as_deref(), Some("please look at the login"));
        let _ = ui
            .send(Message::Terminal(iced_term::Event::BackendCall(
                shell,
                iced_term::BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Title(
                    "◐ Fix the login".into(),
                )),
            )))
            .await;
        assert_eq!(title(&ui).as_deref(), Some("Fix the login"));
        assert!(
            ui.app.tabs[0]
                .terminal
                .title()
                .contains("· Fix the login ·")
        );
        assert!(ui.shows("Fix the login"), "the card says what it is about");
        assert_eq!(
            saved(&ui).find("claude", "s1").map(|r| r.title.as_str()),
            Some("Fix the login")
        );

        // Still running: continuing it shows its shell, not a second one.
        let resume = || {
            Message::Worktrees(worktrees::Message::Resume {
                path: tree.clone(),
                key: "claude",
                session: "s1".into(),
            })
        };
        let _ = ui.send(resume()).await;
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(shell));
        assert!(!ui.app.tabs[0].terminal.list_shown(), "one shell");

        // Ended, the card's button lists it.
        let _ = ui.send(hook("SessionEnd")).await;
        assert_eq!(start_buttons(&ui), 1);
        click_start_button(&mut ui).await;
        assert!(ui.shows("Fix the login"));
        assert!(ui.shows("Claude Code"), "to start another");
        let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;
        // The main area's `+` only starts another.
        let _ = ui.send(Message::NewMenu).await;
        assert!(ui.shows("Claude Code") && !ui.shows("past sessions"));
        let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;

        // The agent deleted it: said so, and off the list.
        std::fs::remove_file(&transcript).expect("delete");
        let _ = ui.send(resume()).await;
        assert_eq!(title(&ui), None);
        assert!(!ui.app.tabs[0].terminal.list_shown(), "no shell started");
        assert_eq!(saved(&ui), History::default());

        // The `×` of a session asks, forgets it and shows the rest, where
        // the menu was.
        std::fs::write(&transcript, "").expect("transcript");
        let mut other = History::default();
        other.prompted(gf_agent::history::Record {
            agent: "claude".into(),
            session: "s2".into(),
            title: "Another task".into(),
            titled: true,
            cwd: tree.clone(),
            transcript: None,
            used: 1,
            seen: 1,
            role: None,
            usage: None,
        });
        let _ = ui.send(Message::AgentSessions(other)).await;
        let _ = ui.send(hook("UserPromptSubmit")).await;
        let _ = ui.send(hook("SessionEnd")).await;
        click_start_button(&mut ui).await;
        let at = ui.app.menu.as_ref().expect("menu").at();
        assert!(at.is_some());
        // Every look keeps a session's name as written.
        let theme = ui.app.tokens.name;
        for name in ["dark", "modern-dark", "studio-dark", "studio-light"] {
            ui.app.set_theme(name);
            ui.settle();
            assert!(ui.shows("please look at the login"), "{name}");
            if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir).expect("shot dir");
                ui.shoot(&dir, &format!("agent-sessions-{name}"));
            }
        }
        ui.app.set_theme(theme);
        ui.settle();
        // The card names the session too, without a cross.
        let cross = |ui: &Ui, row: &str| {
            let targets = ui.targets();
            let rows = targets.iter().filter(|t| t.label == row);
            let mut crosses = rows.flat_map(|row| {
                targets
                    .iter()
                    .filter(|t| t.label == "×" && (t.at.y - row.at.y).abs() < 4.0)
            });
            crosses.next().expect("its cross").clone()
        };
        let target = cross(&ui, "please look at the login");
        let _ = ui.click_at(&target, mouse::Button::Left).await;
        assert!(ui.shows("Forget agent session"));
        assert!(title(&ui).is_some(), "asked first");
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert_eq!(title(&ui), None);
        assert!(ui.shows("Another task"), "the list stays open");
        assert_eq!(ui.app.menu.as_ref().expect("menu").at(), at);
        // The last one gone, there is no list to show.
        let target = cross(&ui, "Another task");
        let _ = ui.click_at(&target, mouse::Button::Left).await;
        let _ = ui.send(Message::Dialog(dialog::Message::Submit)).await;
        assert!(ui.app.menu.is_none());
        assert!(!ui.app.tabs[0].worktrees.has_sessions(&tree));
        let saved = saved(&ui);
        assert_eq!(saved.iter().count(), 0);
        assert!(saved.hides("claude", "s1") && saved.hides("claude", "s2"));
    });
}

#[test]
fn a_database_that_fails_is_said_once_in_the_log() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        for _ in 0..2 {
            let failed = Message::StoreFailed(gf_store::StoreError::Busy);
            let _ = ui.send(failed).await;
        }
        assert_eq!(
            ui.app.log.notes_titled("gf could not use its local data"),
            1
        );
    });
}

// The shell runs on a PTY; agents report through it (POSIX shells here).
#[cfg(unix)]
#[test]
fn an_agent_session_run_outside_gf_can_be_continued_here() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::history::History;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let tree = ui.app.tabs[0].worktrees.cards()[0].tree.path.clone();
        let home = tempfile::tempdir().expect("home");
        let folder: String = tree
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let logs = home.path().join(".claude/projects").join(folder);
        std::fs::create_dir_all(&logs).expect("logs");
        let write = |id: &str, title: &str, idle: u64| {
            let lines = [
                serde_json::json!({"type": "user", "cwd": tree, "message": {"content": "hi"}}),
                serde_json::json!({"type": "ai-title", "aiTitle": title}),
            ];
            let path = logs.join(format!("{id}.jsonl"));
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(&path, text).expect("log");
            std::fs::File::options()
                .write(true)
                .open(&path)
                .and_then(|f| {
                    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(idle))
                })
                .expect("time");
        };
        write("old", "Old task", 7200);
        write("fresh", "Fresh task", 60);

        // Found once the agent is connected and the history was read.
        ui.app.agent_home = agents::Home::at(home.path(), None);
        ui.app.settings_page.agents = vec![AgentRow {
            provider: gf_agent::provider::find("claude").expect("provider"),
            file: PathBuf::from("settings.json"),
            found: true,
            hook: Probe::Known(gf_agent::install::HookState::Installed(
                "gf-agent-hook".into(),
            )),
            after_install: None,
            line: gf_agent::status_line::LineState::Unavailable,
            additional_hook_file: None,
            messages: Probe::Known(gf_agent::register::ServerState::Registered(
                "gf-agent-mcp".into(),
            )),
        }];
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        let _ = ui.send(Message::AgentSessions(History::default())).await;
        assert_eq!(ui.app.sessions.outside.len(), 2);
        click_start_button(&mut ui).await;
        assert!(ui.shows("Fresh task") && ui.shows("Old task"));
        assert!(ui.shows("external · 2h"));
        if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir).expect("shot dir");
            let theme = ui.app.tokens.name;
            for name in ["dark", "studio-dark", "studio-light"] {
                ui.app.set_theme(name);
                ui.settle();
                ui.shoot(&dir, &format!("outside-sessions-{name}"));
                let menu = ui.app.menu.take();
                let _ = ui.send(Message::NewMenu).await;
                ui.settle();
                ui.shoot(&dir, &format!("new-menu-{name}"));
                ui.app.menu = menu;
            }
            ui.app.set_theme(theme);
            ui.settle();
        }
        let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;

        // One left in another terminal meanwhile is there on coming back.
        write("late", "Late task", 3600);
        let _ = ui.send(Message::WindowFocus(true)).await;
        assert_eq!(ui.app.sessions.outside.len(), 3);

        let resume = |session: &str| {
            Message::Worktrees(worktrees::Message::Resume {
                path: tree.clone(),
                key: "claude",
                session: session.into(),
            })
        };
        // Used a minute ago, it may still be open there: asked first.
        let _ = ui.send(resume("fresh")).await;
        assert!(ui.shows("Continue agent session"));
        assert!(ui.app.tabs[0].terminal.id().is_none());
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        let _ = ui.send(resume("old")).await;
        assert!(!ui.shows("Continue agent session"));
        let shell = ui.app.tabs[0].terminal.id().expect("a shell");
        // Picked again before the agent is up: the same shell, no second one.
        let _ = ui.send(resume("old")).await;
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(shell));
        assert!(!ui.app.tabs[0].terminal.list_shown(), "one shell");

        // Its next prompt here makes it gf's own, under the name it had.
        let _ = ui
            .send(Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: serde_json::json!({
                    "session_id": "old",
                    "cwd": tree.join("src"),
                    "hook_event_name": "UserPromptSubmit",
                    "prompt": "go on",
                })
                .to_string()
                .into_bytes(),
            }))
            .await;
        let ours = ui.app.sessions.history.find("claude", "old");
        let ours = ours.expect("kept").clone();
        assert_eq!((ours.title.as_str(), &ours.cwd), ("Old task", &tree));

        // Forgotten, it is not found again.
        let forget = ui.app.forget_agent_session(&tree, "claude", "late", None);
        let _ = ui.finish(forget).await;
        let _ = ui.send(Message::WindowFocus(true)).await;
        // `old` is gf's now, and still looked at.
        let mut found: Vec<_> = ui
            .app
            .sessions
            .outside
            .iter()
            .map(|r| r.session.as_str())
            .collect();
        found.sort_unstable();
        assert_eq!(found, ["fresh", "old"]);

        // After a restart: both ran in gf, one went on elsewhere since.
        write("moved", "Moved on", 60);
        write("rested", "Rested", 60);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_secs();
        let mut history = History::default();
        for (id, seen) in [("moved", now - 300), ("rested", now - 58)] {
            history.prompted(gf_agent::history::Record {
                agent: "claude".into(),
                session: id.into(),
                title: String::new(),
                titled: false,
                cwd: tree.clone(),
                transcript: Some(logs.join(format!("{id}.jsonl"))),
                used: now - 300,
                seen,
                role: None,
                usage: None,
            });
        }
        let _ = ui.send(Message::AgentSessions(history)).await;
        let _ = ui.send(Message::WindowFocus(true)).await;
        // Named by the agent's file again, as gf's file has no prompts.
        let title = |ui: &Ui, id: &str| {
            let ours = ui.app.sessions.history.find("claude", id);
            ours.expect("kept").title.clone()
        };
        assert_eq!(title(&ui, "moved"), "Moved on");
        assert_eq!(title(&ui, "rested"), "Rested");
        // It may still be open there: asked, though it is gf's own.
        let _ = ui.send(resume("moved")).await;
        assert!(ui.shows("Continue agent session"));
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(shell));
        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        // What the agent wrote as gf's own shell left it is no use elsewhere.
        let _ = ui.send(resume("rested")).await;
        assert!(!ui.shows("Continue agent session"));
        assert_ne!(ui.app.tabs[0].terminal.id(), Some(shell));
    });
}

// The shell runs on a PTY; agents report through it (POSIX shells here).
// `GF_SHOT_DIR=… cargo test … sessions_tell_what_they_took` saves the menu
// and the hover texts.
#[cfg(unix)]
#[test]
fn sessions_tell_what_they_took_also_after_a_restart() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::history::{History, Record};
    use std::io::Write;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        ui.app.state.agents_seen = true;
        ui.app.settings_page.agents = vec![AgentRow {
            provider: gf_agent::provider::find("claude").expect("provider"),
            file: PathBuf::from("settings.json"),
            found: true,
            hook: Probe::Known(gf_agent::install::HookState::Installed(
                "gf-agent-hook".into(),
            )),
            after_install: None,
            line: gf_agent::status_line::LineState::Unavailable,
            additional_hook_file: None,
            messages: Probe::Known(gf_agent::register::ServerState::Registered(
                "gf-agent-mcp".into(),
            )),
        }];
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        let tree = ui.app.tabs[0].worktrees.cards()[0].tree.path.clone();
        let logs = tempfile::tempdir().expect("logs");
        let log = logs.path().join("s.jsonl");
        // A turn of five minutes with a message of 100,000 tokens: $2.00.
        let turn = |hour: u32, id: &str| {
            let at = |minute: u32| format!("2027-01-01T{hour:02}:{minute:02}:00.000Z");
            let lines = [
                serde_json::json!({"type": "user", "timestamp": at(0), "message": {}}),
                serde_json::json!({"type": "assistant", "timestamp": at(5), "message": {
                    "id": id, "model": "claude-opus-5-6", "usage": {"output_tokens": 100_000}}}),
            ];
            let mut file = std::fs::File::options()
                .create(true)
                .append(true)
                .open(&log)
                .expect("log");
            for line in lines {
                writeln!(file, "{line}").expect("write");
            }
        };
        turn(10, "m1");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_secs()
            + 1;
        let mut history = History::default();
        history.prompted(Record {
            agent: "claude".into(),
            session: "s".into(),
            title: "Fix login redirect".into(),
            titled: true,
            cwd: tree.clone(),
            transcript: Some(log.clone()),
            used: now,
            seen: now,
            role: None,
            usage: None,
        });
        // One of an earlier version, not read for this yet.
        let _ = ui.send(Message::AgentSessions(history)).await;
        let shot = |ui: &Ui, name: &str| {
            if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir).expect("shot dir");
                ui.shoot(&dir, &format!("session-took-{name}"));
            }
        };
        click_start_button(&mut ui).await;
        assert!(ui.shows("worked 5m · just now"));
        shot(&ui, "menu");
        ui.app.menu = None;
        if let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) {
            ui.settle();
            let at = text_center(&ui, "Fix login redirect");
            shoot_hover(&ui, at, &dir, "session-took-tree");
        }

        // Its next turn is read while it works, and once it ended.
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("a shell");
        let hook = |event: &str| {
            let payload = serde_json::json!({
                "session_id": "s",
                "cwd": tree,
                "transcript_path": log,
                "hook_event_name": event,
                "prompt": "go on",
                "tool_name": "Bash",
                "tool_input": {"command": "cargo test"},
            });
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: payload.to_string().into_bytes(),
            })
        };
        let _ = ui.send(hook("UserPromptSubmit")).await;
        turn(12, "m2");
        let _ = ui.send(hook("PreToolUse")).await;
        let card = ui.app.tabs[0].worktrees.agent_on(&tree).expect("an agent");
        assert_eq!(card.state, worktrees::AgentState::Working);
        assert_eq!(card.usage.as_ref().map(|u| u.tokens), Some(200_000));
        if let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) {
            ui.settle();
            let at = text_center(&ui, "Fix login redirect");
            shoot_hover(&ui, at, &dir, "session-took-working");
        }
        // Not again with each tool.
        turn(13, "m3");
        let _ = ui.send(hook("PreToolUse")).await;
        let card = ui.app.tabs[0].worktrees.agent_on(&tree).expect("an agent");
        assert_eq!(card.usage.as_ref().map(|u| u.tokens), Some(200_000));
        let _ = ui.send(hook("Stop")).await;
        let stored = crate::store::agent_sessions::load(&ui.app.store).expect("stored");
        let usage = stored.find("claude", "s").and_then(|r| r.usage.clone());
        let usage = usage.expect("read and stored");
        assert_eq!(
            (usage.worked_ms, usage.tokens, usage.cost_nanos),
            (900_000, 300_000, Some(6_000_000_000))
        );
        let card = ui.app.tabs[0].worktrees.agent_on(&tree).expect("an agent");
        assert_eq!(card.usage.as_ref(), Some(&usage));
        if let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) {
            ui.settle();
            let at = text_center(&ui, "Fix login redirect");
            shoot_hover(&ui, at, &dir, "session-took-agent");
        }
    });
}

// The shell runs on a PTY; agents report through it (POSIX shells here).
#[cfg(unix)]
#[test]
fn the_status_line_shows_how_much_of_the_plan_is_used() {
    use crate::widgets::Used;
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("a shell");
        let tree = ui.app.tabs[0].worktrees.cards()[0].tree.path.clone();
        let envelope = |provider: &str, payload: serde_json::Value| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: provider.into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: payload.to_string().into_bytes(),
            })
        };
        let hook = |event: &str| {
            let tool = serde_json::json!({"command": "cargo test"});
            envelope(
                "claude",
                serde_json::json!({"session_id": "s", "cwd": tree, "hook_event_name": event,
                    "prompt": "go on", "tool_name": "Bash", "tool_input": tool}),
            )
        };
        let limits = |five: u64, week: u64| {
            let resets = super::agent_sessions::now() + 3 * 3600 + 60;
            envelope(
                "claude-limits",
                serde_json::json!({"rate_limits": {
                    "five_hour": {"used_percentage": five, "resets_at": resets},
                    "seven_day": {"used_percentage": week, "resets_at": resets + 400_000}}}),
            )
        };
        let shot = |ui: &mut Ui, name: &str, at: &str| {
            if let Some(dir) = std::env::var_os("GF_SHOT_DIR").map(PathBuf::from) {
                std::fs::create_dir_all(&dir).expect("shot dir");
                ui.settle();
                shoot_hover(ui, text_center(ui, at), &dir, &format!("limits-{name}"));
            }
        };
        let used = |ui: &Ui| match ui.app.agent_button()?.used? {
            Used::Share(share) => Some((share * 100.0).round()),
            Used::Tokens(_) => None,
        };
        // Nothing of an agent that is not open here.
        let _ = ui.send(limits(39, 12)).await;
        assert_eq!(used(&ui), None);
        let _ = ui.send(hook("UserPromptSubmit")).await;
        let _ = ui.send(hook("PreToolUse")).await;
        assert_eq!(used(&ui), Some(39.0));
        shot(&mut ui, "working", "Claude");
        // At its prompt too, and the button goes on showing its shell.
        let _ = ui.send(hook("Stop")).await;
        let _ = ui
            .send(Message::Terminals(terminal::Message::ShowAgent(shell)))
            .await;
        let button = ui.app.agent_button().expect("a button");
        assert_eq!(button.state, Some(worktrees::AgentState::Waiting));
        assert!(matches!(
            button.on,
            Message::Terminals(terminal::Message::ShowAgent(id)) if id == shell
        ));
        assert_eq!(used(&ui), Some(39.0));
        // The limit of the shortest span, though more of the week is used.
        let _ = ui.send(limits(40, 85)).await;
        assert_eq!(used(&ui), Some(40.0));
        let _ = ui.send(limits(85, 40)).await;
        assert_eq!(used(&ui), Some(85.0));
        shot(&mut ui, "tight", "Claude");
        // Of several the one used last is named, and the list has the gauge
        // of each.
        let one = ui.app.agent_cards[0].clone();
        let card = |shell, key, state| worktrees::AgentCard {
            shell,
            key,
            state,
            ..one.clone()
        };
        use worktrees::AgentState::{Waiting, Working};
        ui.app.agent_cards = vec![
            card(shell, "claude", Working),
            card(900, "copilot", Waiting),
            card(901, "codex", Waiting),
            card(902, "claude", Waiting),
        ];
        let week = gf_agent::limits::Window {
            name: "7d".into(),
            of: None,
            used: 20.0,
            resets: None,
        };
        let told = gf_agent::limits::Limits {
            windows: vec![week],
            at: super::agent_sessions::now(),
        };
        ui.app.take_limits("codex", told);
        for card in &mut ui.app.agent_cards[1..] {
            card.session = None;
        }
        let button = ui.app.agent_button().expect("the agents");
        assert_eq!((button.logo, &*button.label), (Some("claude"), "Claude ·4"));
        assert!(matches!(button.on, Message::AgentMenu));
        shot(&mut ui, "several", "Claude ·4");
        let _ = ui.app.open_agent_menu();
        let menu = ui.app.menu.as_ref().expect("the list");
        let share = |share| Some(Used::Share(share));
        assert_eq!(menu.used(), [share(0.85), None, share(0.2), share(0.85)]);
        shot(&mut ui, "list", "▾");
        ui.app.menu = None;
        // Nearly all: the number is written out.
        assert!(!ui.shows("93%"));
        let _ = ui.send(limits(93, 40)).await;
        assert!(ui.shows("93%"));
        shot(&mut ui, "nearly-all", "93%");
        let _ = ui.app.open_agent_menu();
        shot(&mut ui, "nearly-all-list", "93%");
        ui.app.menu = None;
        // A session with an API key has no part in the limits: its tokens are
        // told. The other one of the same agent keeps its gauge.
        let paid = serde_json::json!({"session_id": "s", "answered": true});
        let _ = ui.send(envelope("claude-limits", paid)).await;
        let took = gf_agent::usage::Usage {
            tokens: 1_240_000,
            ..Default::default()
        };
        ui.app.agent_cards = vec![
            worktrees::AgentCard {
                usage: Some(took.clone()),
                ..card(shell, "claude", Working)
            },
            worktrees::AgentCard {
                usage: Some(took),
                session: Some("plan".into()),
                ..card(902, "claude", Waiting)
            },
        ];
        let _ = ui.app.open_agent_menu();
        let menu = ui.app.menu.as_ref().expect("the list");
        assert_eq!(menu.used(), [Some(Used::Tokens(1_240_000)), share(0.93)]);
        assert!(ui.shows("1.2M tokens"));
        shot(&mut ui, "by-use-list", "1.2M tokens");
        ui.app.menu = None;
        ui.app.agent_cards.truncate(1);
        let hint = ui.app.agent_button().expect("the agent").hint;
        assert!(hint.ends_with("1.2M tokens in this session"), "{hint}");
        shot(&mut ui, "by-use", "1.2M tokens");
        // Kept for the next start, and for the other gfs.
        let look = crate::store::agent_limits::look;
        let (stored, ask) =
            look(&ui.app.store, "claude", super::agent_sessions::now()).expect("stored");
        assert_eq!(stored.map(|l| l.windows[0].used), Some(93.0));
        assert!(!ask);
    });
}

// The shell runs on a PTY; agents report through it (POSIX shells here).
#[cfg(unix)]
#[test]
fn worktree_cards_show_the_agent_working_in_them() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let id = ui.app.tabs[0].terminal.id().expect("a shell");
        let _ = ui
            .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
            .await;
        let tree = ui.app.tabs[0].worktrees.cards()[0].tree.path.clone();
        let cwd = tree.join("src").to_string_lossy().into_owned();
        let hook = |event: &str, extra: serde_json::Value| {
            let mut raw = serde_json::json!({
                "session_id": "s",
                "cwd": cwd,
                "hook_event_name": event,
            });
            for (k, v) in extra.as_object().expect("object") {
                raw[k] = v.clone();
            }
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(id.to_string()),
                sent: None,
                payload: raw.to_string().into_bytes(),
            })
        };
        let bash = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "rm x"}});
        // The state the card's border and last line are drawn from.
        let state = |ui: &Ui| ui.app.tabs[0].worktrees.agent_on(&tree).map(|a| a.state);
        assert_eq!(state(&ui), None);
        // `GF_SHOT_DIR=… cargo test … worktree_cards_show` saves each state.
        let shot = |ui: &Ui, name: &str| {
            if let Some(dir) = std::env::var_os("GF_SHOT_DIR") {
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir).expect("shot dir");
                ui.shoot(&dir, &format!("agent-{name}"));
            }
        };

        // At work: the agent on a line of its own.
        let _ = ui.send(hook("PreToolUse", bash.clone())).await;
        assert_eq!(state(&ui), Some(worktrees::AgentState::Working));
        assert!(
            ui.shows(crate::widgets::SPINNER[0]),
            "the state's mark at the left edge"
        );
        assert!(ui.shows("Claude"), "its name, not in capitals");
        assert!(!ui.shows("CLAUDE"));
        shot(&ui, "working");
        // The mark turns: the window asks for its own redraws, only when
        // the mark changes, and a turn sends the app nothing.
        let step = Duration::from_millis(100);
        let settle: Vec<_> = {
            // The first redraw fits the shell to its room.
            let mut sim = ui.simulator();
            let _ = sim.next_redraw(std::time::Instant::now());
            sim.into_messages().collect()
        };
        for message in settle {
            let _ = ui.send(message).await;
        }
        {
            use iced::window::RedrawRequest::At;
            let mut sim = ui.simulator();
            let now = std::time::Instant::now();
            let (At(first), 0) = sim.next_redraw(now) else {
                panic!("a mark at work turns, without a message");
            };
            assert!(first > now && first <= now + step);
            assert_eq!(sim.next_redraw(first), (At(first + step), 0));
        }
        // And it is seen to: as a character and as a line icon.
        let theme = std::mem::replace(&mut ui.app.tokens, crate::theme::preset("dark"));
        for look in ["dark", "studio-dark"] {
            ui.app.tokens = crate::theme::preset(look);
            let colors = ui.app.theme();
            let mut sim = ui.simulator();
            let now = std::time::Instant::now();
            let turn = if ui.app.tokens.look.line_icons {
                crate::widgets::icon::ARC_STEPS
            } else {
                crate::widgets::SPINNER.len()
            };
            let frames: Vec<_> = (0..=turn)
                .map(|n| {
                    sim.set_time(now + Duration::from_secs(1) * n as u32 / turn as u32);
                    sim.frame(&colors)
                })
                .collect();
            let seen: std::collections::HashSet<_> = frames.iter().collect();
            assert_eq!(seen.len(), turn, "{look}: every step looks different");
            assert_eq!(frames[0], frames[turn], "{look}: and nothing else moves");
        }
        ui.app.tokens = theme;
        let status = ui.app.tabs[0].worktrees.cards()[0].status.clone();
        let status = status.expect("read");
        let changes = match status.changed() {
            0 => "clean".to_owned(),
            n => format!("{n} uncommitted"),
        };
        assert!(ui.shows(&changes), "the agent gets a line of its own");
        let subject = status.last_commit.expect("the last commit").subject;
        assert!(!ui.shows(&subject), "only the details tell the last commit");
        assert!(ui.shows("Bash rm x"));
        // Stopped with Esc (no hook): quiet long enough, it waits again,
        // and its next event makes it work again.
        let later = Instant::now() + crate::features::terminal::AGENT_QUIET;
        assert!(ui.app.tabs[0].terminal.end_quiet_turns(later));
        let _ = ui.send(Message::AgentQuiet).await;
        assert_eq!(state(&ui), Some(worktrees::AgentState::Waiting));
        assert_eq!(
            ui.simulator().next_redraw(std::time::Instant::now()).0,
            iced::window::RedrawRequest::Wait,
            "nothing turns at rest"
        );
        let _ = ui.send(hook("PreToolUse", bash.clone())).await;
        assert_eq!(state(&ui), Some(worktrees::AgentState::Working));
        // Asking: the question.
        let _ = ui.send(hook("PermissionRequest", bash.clone())).await;
        assert_eq!(state(&ui), Some(worktrees::AgentState::Asking));
        assert!(ui.shows("?"), "asking has a shape, not only a color");
        shot(&ui, "asking");
        if std::env::var_os("GF_SHOT_DIR").is_some() {
            // The theme that draws tags as pills.
            let before = ui.app.settings.appearance.theme.clone();
            ui.app.set_theme("modern-dark");
            ui.settle();
            shot(&ui, "asking-pills");
            ui.app.set_theme(&before);
            ui.settle();
        }
        assert!(ui.shows("Bash rm x"));
        // A turn that ends in view is seen at once.
        let _ = ui
            .send(hook(
                "Stop",
                serde_json::json!({"last_assistant_message": "Removed it"}),
            ))
            .await;
        assert_eq!(
            state(&ui),
            Some(worktrees::AgentState::Waiting),
            "no border"
        );
        assert!(ui.shows("○"));
        shot(&ui, "waiting");
        assert!(
            ui.shows("Removed it"),
            "at rest it still says what it answered"
        );

        // Out of sight: done until looked at.
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        assert!(!ui.app.tabs[0].terminal.visible());
        let _ = ui
            .send(hook(
                "UserPromptSubmit",
                serde_json::json!({"prompt": "go"}),
            ))
            .await;
        let _ = ui
            .send(hook(
                "Stop",
                serde_json::json!({"last_assistant_message": "Fixed it\nand more"}),
            ))
            .await;
        assert_eq!(state(&ui), Some(worktrees::AgentState::Done));
        assert!(ui.shows("✓"));
        shot(&ui, "done");
        assert!(ui.shows("Fixed it"));
        assert!(!ui.shows("and more"), "one line");
        assert!(
            ui.app.tabs[0]
                .terminal
                .session(id)
                .is_some_and(|s| s.done()),
            "the shell too"
        );

        // Picking its card is looking at it.
        let _ = ui
            .send(Message::Worktrees(worktrees::Message::Select(tree.clone())))
            .await;
        assert_eq!(state(&ui), Some(worktrees::AgentState::Waiting));

        // `a` on the card goes to the agent's shell, which counts as seen.
        let _ = ui
            .send(hook(
                "UserPromptSubmit",
                serde_json::json!({"prompt": "go"}),
            ))
            .await;
        let _ = ui.send(hook("Stop", serde_json::json!({}))).await;
        assert_eq!(
            state(&ui),
            Some(worktrees::AgentState::Done),
            "ended while hidden"
        );
        let _ = ui
            .send(Message::Worktrees(worktrees::Message::Act(
                worktrees::Action::Agent,
            )))
            .await;
        assert!(ui.app.tabs[0].terminal.visible(), "its shell is shown");
        assert_eq!(ui.app.tabs[0].terminal.id(), Some(id));
        assert_eq!(
            state(&ui),
            Some(worktrees::AgentState::Waiting),
            "and the finished turn seen"
        );

        // When the agent quits, its line goes.
        let _ = ui
            .send(hook("SessionEnd", serde_json::json!({"reason": "exit"})))
            .await;
        assert_eq!(state(&ui), None);
        assert!(!ui.shows("claude") && !ui.shows("Claude"));
        assert!(!ui.shows("Fixed it"));
    });
}

/// The line numbers and markers of a diff stay where they are while its
/// code scrolls sideways: the strip left of the code draws the same pixels
/// before and after.
#[tokio::test]
async fn diff_line_numbers_stay_put_when_the_code_scrolls_sideways() {
    let long: String = (0..40)
        .map(|i| format!("line-content-{i:02}-{}\n", "abcdefghij".repeat(40)))
        .collect();
    let mut ui = working_tree(
        Ui::open_with(move |repo| {
            repo.write("long.txt", &long);
        })
        .await,
    )
    .await;
    let _ = ui.click("long.txt").await;
    let number = |ui: &Ui| {
        ui.simulator()
            .find(|candidate: Candidate<'_>| match candidate {
                Candidate::Text {
                    bounds,
                    content: "    6",
                    ..
                } => Some(bounds),
                _ => None,
            })
            .expect("the sixth line's number")
    };
    let before = number(&ui);
    let t = &ui.app.tokens;
    // Both line numbers and the marker, up to the code (inside the row's
    // edges, which fall between pixels).
    let gutter = iced::Rectangle {
        x: before.x - t.cols(5) + 1.0,
        width: t.cols(13) - 2.0,
        ..before
    };
    let at = Point::new(gutter.x + gutter.width + 100.0, before.center_y());
    let code = iced::Rectangle {
        x: gutter.x + gutter.width + 1.0,
        width: 300.0,
        ..gutter
    };
    let strip = |ui: &Ui, area: iced::Rectangle| {
        let gutter = area;
        let mut sim = ui.simulator();
        sim.point_at(at);
        let (size, rgba) = sim.pixels(&ui.app.theme());
        let scale = size.width as f32 / WINDOW.width;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let px = |v: f32| (v * scale) as usize;
        let mut pixels = Vec::new();
        for y in px(gutter.y)..px(gutter.y + gutter.height) {
            let row = y * size.width as usize * 4;
            pixels.extend_from_slice(
                &rgba[row + px(gutter.x) * 4..row + px(gutter.x + gutter.width) * 4],
            );
        }
        pixels
    };
    let numbers = strip(&ui, gutter);
    let text = strip(&ui, code);
    let messages: Vec<_> = {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: -320.0, y: 0.0 },
        })]);
        sim.into_messages().collect()
    };
    let _ = ui.run(messages, true).await;
    assert!(text != strip(&ui, code), "the code scrolled");
    assert!(numbers == strip(&ui, gutter), "the line numbers moved");
}

// Replays a Claude Code turn in the app's POSIX shell: the files it
// changed between its prompt and its answer, and only those, show with `v`.
#[cfg(unix)]
#[test]
fn an_agents_last_turn_shows_what_it_changed() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    pollster::block_on(async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::Key(Shortcut::ToggleTerminal)).await;
        let shell = ui.app.tabs[0].terminal.id().expect("shell");
        let root = ui.app.tabs[0].repo.cwd().to_owned();
        let hook = |raw: serde_json::Value| {
            Message::Agent(gf_agent::transport::Envelope {
                provider: "claude".into(),
                terminal: Some(shell.to_string()),
                sent: None,
                payload: raw.to_string().into_bytes(),
            })
        };
        let agent = |ui: &Ui| ui.app.tabs[0].worktrees.agent_on(&root).cloned();
        // The user's own change, from before the prompt: not the turn's.
        std::fs::write(root.join("mine.txt"), "mine\n").expect("write");
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "s",
                "cwd": root,
                "prompt": "add a file",
            })))
            .await;
        assert_eq!(
            agent(&ui).map(|a| a.state),
            Some(worktrees::AgentState::Working)
        );
        assert_eq!(agent(&ui).and_then(|a| a.turn), None, "not before it ends");
        std::fs::write(root.join("made-by-claude.txt"), "hello\n").expect("write");
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "Stop",
                "session_id": "s",
                "cwd": root,
                "last_assistant_message": "Added it.",
            })))
            .await;
        let card = agent(&ui).expect("the agent on its card");
        assert!(card.turn.is_some(), "{card:?}");
        // Named by its first prompt until the agent names it, and told by
        // what was asked, answered and changed.
        assert_eq!(card.task.as_deref(), Some("add a file"));
        assert_eq!(card.recap.asked.as_deref(), Some("add a file"));
        assert_eq!(card.recap.answer.as_deref(), Some("Added it."));
        assert_eq!(card.turn_files, Some(1));

        let _ = ui
            .send(Message::Worktrees(worktrees::Message::Select(root.clone())))
            .await;
        let _ = ui
            .send(Message::Worktrees(worktrees::Message::Act(
                worktrees::Action::AgentTurn,
            )))
            .await;
        let diff = ui.app.tabs[0].diff(diff_view::Role::Commit);
        assert!(matches!(
            diff.source(),
            Some(diff_view::DiffSource::Turn { agent, .. }) if agent == "claude"
        ));
        assert_eq!(diff.file_paths(), [PathBuf::from("made-by-claude.txt")]);
        // Its sides are trees: the file can be viewed, not blamed or
        // followed through history (both take a commit).
        let _ = ui
            .send(Message::CommitDiff(diff_view::Message::FileMenu(0)))
            .await;
        assert!(ui.shows("view file"));
        assert!(!ui.shows("blame"));
        assert!(!ui.shows("file history"));
        let _ = ui.send(Message::Menu(context_menu::Message::Close)).await;

        // A turn that changes nothing offers nothing to view.
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "s",
                "cwd": root,
                "prompt": "just answer",
            })))
            .await;
        let _ = ui
            .send(hook(serde_json::json!({
                "hook_event_name": "Stop",
                "session_id": "s",
                "cwd": root,
                "last_assistant_message": "Nothing to do.",
            })))
            .await;
        let card = agent(&ui).expect("the agent on its card");
        assert_eq!((card.turn, card.turn_files), (None, None));
        assert_eq!(card.task.as_deref(), Some("add a file"), "the same task");
        assert_eq!(card.recap.asked.as_deref(), Some("just answer"));
    });
}

#[tokio::test]
async fn agents_wait_for_their_own_trees_tab_to_open() {
    use crate::features::settings_view::{AgentRow, Probe};
    use gf_agent::install::HookState;
    let mut ui = Ui::open().await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    ui.app.settings_page.agents = vec![AgentRow {
        provider: gf_agent::provider::find("claude").expect("provider"),
        file: PathBuf::from("settings.json"),
        found: true,
        hook: Probe::Known(HookState::Installed("gf-agent-hook".into())),
        after_install: None,
        line: gf_agent::status_line::LineState::Unavailable,
        additional_hook_file: None,
        messages: Probe::Known(gf_agent::register::ServerState::Registered(
            "gf-agent-mcp".into(),
        )),
    }];
    // The New worktree dialog does not start agents: the card does.
    let _ = ui.send(Message::Worktrees(worktrees::Message::New)).await;
    assert!(ui.shows("New worktree"));
    assert!(!ui.shows("in its terminal"));
    let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;

    // Once a tree's tab opens, its agents start there; another tree's
    // opening leaves them waiting, and two trees opening together each keep
    // their own.
    let tree = PathBuf::from("/work/other-tree");
    let second = PathBuf::from("/work/second-tree");
    let start = terminal::Message::Agent;
    ui.app.agents_after_open = vec![
        (tree.clone(), vec![start("claude")]),
        (second.clone(), vec![start("codex")]),
    ];
    let elsewhere = ui.fixture.repo.path().to_path_buf();
    let _ = ui.send(Message::Open(elsewhere)).await;
    assert_eq!(
        ui.app.agents_after_open,
        [
            (tree, vec![start("claude")]),
            (second, vec![start("codex")])
        ],
        "kept for their own trees"
    );
}

/// Drags across the diff title's path `path` and presses ⌘C, twice:
/// from its first character to its middle, then from its last character
/// to past its start. What each copy sends.
fn copied_from_diff_title(ui: &Ui, path: &str) -> Vec<String> {
    use keyboard::key::Code;
    use keyboard::{Key, Modifiers};
    let at = ui
        .targets()
        .into_iter()
        .filter(|t| t.label == path)
        .max_by(|a, b| a.at.x.total_cmp(&b.at.x))
        .unwrap_or_else(|| panic!("{path} in a diff title"))
        .at;
    let half = ui.app.tokens.cols(path.chars().count()) / 2.0;
    // A quarter column in from each end: still on the first or last
    // character, and inside the label even where the font draws it a
    // little narrower than the grid (Windows).
    let inset = ui.app.tokens.cols(1) / 4.0;
    let mut copies = Vec::new();
    for (from, to) in [
        (Point::new(at.x - half + inset, at.y), at),
        (Point::new(at.x + half - inset, at.y), Point::new(0.0, at.y)),
    ] {
        let mut sim = ui.simulator();
        sim.point_at(from);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: from }),
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        ]);
        // The widget follows the cursor, as the runtime moves it.
        sim.point_at(to);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: to }),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            key_press(Key::Character("c".into()), Code::KeyC, Modifiers::COMMAND),
        ]);
        copies.extend(sim.into_messages().filter_map(|m| match m {
            Message::LocalDiff(diff_view::Message::CopyText(text))
            | Message::CommitDiff(diff_view::Message::CopyText(text)) => Some(text),
            _ => None,
        }));
    }
    copies
}

#[tokio::test]
async fn a_diff_title_path_can_be_drag_selected_and_copied() {
    use keyboard::key::Code;
    use keyboard::{Key, Modifiers};
    let mut ui = Ui::open().await;
    let _ = ui.click("third").await;
    ui.settle();
    let path = "src/lib.rs";
    let copies = copied_from_diff_title(&ui, path);
    let [part, all] = &copies[..] else {
        panic!("two copies of {path}: {copies:?}");
    };
    assert!(
        !part.is_empty() && part.len() < path.len() && path.starts_with(part.as_str()),
        "the start of {path}: {part:?}"
    );
    assert_eq!(all, path);
    // Selecting there drops the diff lines' selection: only one shows,
    // and it is the one ⌘C copies. A plain click selects nothing there,
    // so it leaves the lines alone.
    let at = ui
        .targets()
        .into_iter()
        .filter(|t| t.label == path)
        .max_by(|a, b| a.at.x.total_cmp(&b.at.x))
        .expect("the path")
        .at;
    let clears = |m: &Message| matches!(m, Message::CommitDiff(diff_view::Message::ClearSelection));
    assert!(
        !ui.press(at, mouse::Button::Left).iter().any(clears),
        "a click on the path keeps the lines"
    );
    let mut sim = ui.simulator();
    sim.point_at(at);
    sim.simulate([
        iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
    ]);
    let to = Point::new(at.x + 20.0, at.y);
    sim.point_at(to);
    sim.simulate([
        iced::Event::Mouse(mouse::Event::CursorMoved { position: to }),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ]);
    assert!(
        sim.into_messages().filter(|m| clears(m)).count() == 1,
        "a drag across the path clears the lines, once"
    );
    let copied = ui
        .send(Message::CommitDiff(diff_view::Message::CopyText(
            "src/".into(),
        )))
        .await;
    assert_eq!(copied.clipboard, 1);
    assert_eq!(ui.flash(), "copied src/");

    // Any other key ends the selection: ⌘A then ⌘C copies the diff, and
    // a dialog opened by a key leaves no hidden selection to take ⌘C.
    let at = ui
        .targets()
        .into_iter()
        .filter(|t| t.label == path)
        .max_by(|a, b| a.at.x.total_cmp(&b.at.x))
        .expect("the path")
        .at;
    for (key, code, modifiers) in [
        ("a", Code::KeyA, Modifiers::COMMAND),
        ("]", Code::BracketRight, Modifiers::COMMAND),
    ] {
        let mut sim = ui.simulator();
        sim.point_at(at);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            key_press(Key::Character(key.into()), code, modifiers),
            key_press(Key::Character("c".into()), Code::KeyC, Modifiers::COMMAND),
            // ⌘ let go, as the window reports it: else the next press is
            // a ⌘-click, which starts no selection.
            iced::Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::empty())),
        ]);
        let copied: Vec<_> = sim
            .into_messages()
            .filter(|m| matches!(m, Message::CommitDiff(diff_view::Message::CopyText(_))))
            .collect();
        assert!(copied.is_empty(), "⌘{key} then ⌘C: {copied:?}");
    }

    // The working tree's diff has the same title.
    let mut ui = working_tree(ui).await;
    let _ = ui.click("a.txt").await;
    ui.settle();
    let copies = copied_from_diff_title(&ui, "a.txt");
    assert_eq!(
        copies.last().map(String::as_str),
        Some("a.txt"),
        "{copies:?}"
    );
}

/// What a gf started now would remember.
fn remembered(ui: &Ui) -> crate::app_state::AppState {
    crate::app::Saved::load(&ui.app.paths).state
}

#[tokio::test]
async fn settings_narrow_the_shortcuts_to_what_is_searched_for() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Key(Shortcut::Settings)).await;
    let _ = ui.click("KEYBOARD").await;
    assert!(ui.shows("show or hide the command log"));
    assert!(!ui.shows("[ Reset ]"), "nothing was moved");

    let filter = |text: &str| Message::Settings(settings_view::Message::KeyFilter(text.into()));
    let _ = ui.send(filter("command log")).await;
    assert!(ui.shows("show or hide the command log"));
    assert!(!ui.shows("show all open tabs"));
    let _ = ui.send(filter("no such thing")).await;
    assert!(ui.shows("No shortcut matches your search."));
}
