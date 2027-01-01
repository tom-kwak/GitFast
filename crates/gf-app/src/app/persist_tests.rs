//! What gf remembers across starts, and how it gets written.

use std::fs::File;
use std::time::{Duration, Instant};

use super::layout::{Divider, Resize};
use super::repo_tabs::restore_tabs;
use super::ui_sweep::{Fixture, Ui};
use super::*;
use crate::app_state::{AppState, Layout};

fn remembered(ui: &Ui) -> AppState {
    Saved::load(&ui.app.paths).state
}

/// Another gf on the same files, as far as its boot goes before the tasks.
pub(super) fn boot(ui: &Ui) -> App {
    let paths = ui.app.paths.clone();
    let saved = Saved::load(&paths);
    let (mut app, _) = App::boot(paths, ui.app.settings.clone(), saved);
    app.runner = ui.app.runner.clone();
    app.hosting_api = crate::hosting::HostingApi::off();
    app.updates_api = super::update::UpdateApi::off();
    app.agent_home = agents::Home::at(&home(ui), None);
    app
}

pub(super) async fn restore(ui: &mut Ui) {
    let task = restore_tabs(&ui.app.state.tabs, &ui.app.runner);
    let _ = ui.finish(task).await;
}

/// Another repository, open in a second tab.
pub(super) async fn open_another(ui: &mut Ui) -> PathBuf {
    let other = Fixture::new();
    let path = other.repo.path().to_path_buf();
    ui.others.push(other);
    let _ = ui.send(Message::Open(path)).await;
    ui.app.tabs[ui.app.active].repo.cwd().to_path_buf()
}

/// What another gf in the middle of a write holds.
fn hold_the_write_lock(ui: &Ui) -> File {
    let path = ui.app.paths.store_file().with_extension("lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .expect("lock file");
    file.lock().expect("lock");
    file
}

fn notices(ui: &Ui) -> usize {
    ui.app.log.notes_titled("gf could not use its local data")
}

/// The test's own folder, where [`Ui`]'s files are.
fn home(ui: &Ui) -> PathBuf {
    let data = ui.app.paths.data_dir();
    data.parent().expect("home").to_path_buf()
}

#[tokio::test]
async fn tabs_panels_and_recent_repositories_come_back_after_a_restart() {
    let mut ui = Ui::open().await;
    let first = ui.app.tabs[0].repo.cwd().to_path_buf();
    let second = open_another(&mut ui).await;
    let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;

    ui.app = boot(&ui);
    assert!(!ui.app.state.layout.show_refs);
    assert_eq!(ui.app.state.recent[0], second);
    restore(&mut ui).await;
    let open: Vec<_> = ui.app.tabs.iter().map(|t| t.repo.cwd()).collect();
    assert_eq!(open, [first.as_path(), second.as_path()]);
    assert_eq!(ui.app.active, 0);
}

#[tokio::test]
async fn what_changed_just_before_quitting_is_kept() {
    let mut ui = Ui::open().await;
    // Changed with no update to send it: only quitting can.
    ui.app.state.layout.show_history = false;
    ui.app.state.close_agent_guide();
    let _ = ui.app.exit();
    let saved = remembered(&ui);
    assert!(!saved.layout.show_history && saved.agent_guide_closed);
}

#[tokio::test]
async fn nothing_empties_the_stored_tabs_before_they_are_restored() {
    let mut ui = Ui::open().await;
    let stored = remembered(&ui).tabs;
    assert_eq!(stored.open.len(), 1);

    ui.app = boot(&ui);
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    assert_eq!(remembered(&ui).tabs, stored);
    let _ = ui.app.exit();
    assert_eq!(remembered(&ui).tabs, stored);
}

#[tokio::test]
async fn tabs_none_of_which_can_be_restored_stay_stored_until_the_tabs_change() {
    let mut ui = Ui::open().await;
    let stored = remembered(&ui).tabs;
    ui.app = boot(&ui);
    ui.app.state.tabs.open = vec![home(&ui).join("unplugged")];
    restore(&mut ui).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    assert_eq!(remembered(&ui).tabs, stored);

    let second = open_another(&mut ui).await;
    assert_eq!(remembered(&ui).tabs.open, [second]);
}

#[tokio::test]
async fn two_gfs_both_keep_the_repository_they_opened_as_recent() {
    let mut ui = Ui::welcome().await;
    let two = boot(&ui);
    let first = open_another(&mut ui).await;
    let one = std::mem::replace(&mut ui.app, two);
    let second = open_another(&mut ui).await;
    let recent = remembered(&ui).recent;
    assert_eq!(recent[..2], [second, first]);
    drop(one);
}

#[tokio::test]
async fn a_dragged_divider_is_written_where_it_is_let_go() {
    let mut ui = Ui::open().await;
    let before = remembered(&ui).layout;
    for event in [Resize::Start, Resize::Moved(120.0)] {
        let _ = ui.send(Message::Resize(Divider::Refs, event)).await;
    }
    assert_ne!(ui.app.state.layout, before);
    assert_eq!(remembered(&ui).layout, before);
    let _ = ui.send(Message::Resize(Divider::Refs, Resize::Done)).await;
    assert_eq!(remembered(&ui).layout, ui.app.state.layout);
}

#[tokio::test]
async fn without_the_database_gf_starts_with_the_defaults_and_says_so_once() {
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    let paths = gf_config::AppPaths::under(home.path());
    // A folder where the file goes: it cannot be opened.
    std::fs::create_dir_all(paths.store_file()).expect("in the way");
    let saved = Saved::load(&paths);
    ui.app = App::boot(paths, ui.app.settings.clone(), saved).0;
    assert_eq!(ui.app.state.layout, Layout::default());
    assert_eq!(notices(&ui), 1);

    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    assert!(!ui.app.state.layout.show_refs, "the panels still move");
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    assert_eq!(notices(&ui), 1);
    assert!(!ui.app.quit_at_stake(), "a failed write holds no logout up");
}

#[tokio::test]
async fn a_write_under_way_holds_the_systems_quit_which_then_leaves_without_asking() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Tick).await;
    assert!(!ui.app.quit_at_stake());
    let lock = hold_the_write_lock(&ui);
    ui.app.state.see_agents();
    let written = ui.app.update(Message::Tick);
    assert!(ui.app.quit_at_stake());

    let start = Instant::now();
    let fx = ui.send(Message::QuitRequested).await;
    assert!(fx.window > 0 && ui.app.dialog.is_none());
    let took = start.elapsed();
    assert!(took < Duration::from_secs(3), "waited {took:?}");
    drop(lock);
    let _ = ui.finish(written).await;
}

#[tokio::test]
async fn a_failed_write_holds_nothing_up_and_is_tried_again_on_the_way_out() {
    let mut ui = Ui::welcome().await;
    let _ = ui.send(Message::Tick).await;
    let lock = hold_the_write_lock(&ui);
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    assert_eq!(notices(&ui), 1);
    assert!(!ui.app.quit_at_stake());
    drop(lock);
    assert!(!remembered(&ui).agents_seen);
    let _ = ui.app.exit();
    assert!(remembered(&ui).agents_seen);
}

#[tokio::test]
async fn what_could_not_be_written_goes_with_the_next_change() {
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    let paths = gf_config::AppPaths::under(home.path());
    // Not opened yet, with a folder where the file goes.
    std::fs::create_dir_all(paths.store_file()).expect("in the way");
    let saved = Saved {
        store: gf_store::Store::new(paths.store_file()),
        state: AppState::default(),
        error: None,
    };
    ui.app = App::boot(paths.clone(), ui.app.settings.clone(), saved).0;
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    assert_eq!(notices(&ui), 1);

    std::fs::remove_dir(paths.store_file()).expect("out of the way");
    ui.app.state.close_agent_guide();
    let _ = ui.send(Message::Tick).await;
    let saved = remembered(&ui);
    assert!(saved.agents_seen && saved.agent_guide_closed);
}

const DAMAGED: &str = "gf's local data was damaged and started over";

#[tokio::test]
async fn a_damaged_database_is_replaced_and_gf_says_so_once() {
    let mut ui = Ui::welcome().await;
    let home = tempfile::tempdir().expect("home");
    let paths = gf_config::AppPaths::under(home.path());
    std::fs::create_dir_all(paths.data_dir()).expect("data");
    std::fs::write(paths.store_file(), "not a database").expect("damage");
    let saved = Saved::load(&paths);
    ui.app = App::boot(paths, ui.app.settings.clone(), saved).0;
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    let _ = ui.send(Message::Tick).await;
    assert_eq!(ui.app.log.notes_titled(DAMAGED), 1);
    assert_eq!(notices(&ui), 0);
    assert!(!remembered(&ui).layout.show_refs);
}

/// All that gf has in memory, but for the tabs, which are read as they were
/// at the start.
fn all_of(app: &App) -> (String, gf_agent::history::History) {
    let mut state = app.state.clone();
    state.tabs = Default::default();
    (format!("{state:#?}"), (*app.sessions.history).clone())
}

#[tokio::test]
async fn all_that_is_remembered_goes_into_the_database_that_replaces_a_damaged_one() {
    use gf_agent::history::{Change, Record};
    let mut ui = Ui::open().await;
    let read = ui.app.load_agent_sessions();
    let _ = ui.finish(read).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    let state = &mut ui.app.state;
    for path in ["/a", "/b", "/c"] {
        state.remember_repo(std::path::Path::new(path));
    }
    state.update_checked(7);
    state.see_agents();
    state.close_agent_guide();
    state.use_agent("codex");
    for path in ["o/a", "o/b"] {
        let project = crate::app_state::ProjectKey {
            host: "github.com".into(),
            path: path.into(),
        };
        state.use_account(project, format!("for {path}"));
    }
    let samples: Vec<_> = gf_agent::role::samples().map(|r| r.id).collect();
    for id in ["r2", "r1", &samples[1]] {
        state.save_role(crate::app_state::SavedRole {
            id: id.into(),
            name: format!("Role {id}"),
            instructions: "Brief".into(),
        });
    }
    state.delete_role(&samples[0]);
    let session = |id: &str, used| Record {
        agent: "claude".into(),
        session: id.into(),
        title: format!("Session {id}"),
        titled: true,
        cwd: "/a".into(),
        transcript: None,
        used,
        seen: used + 5,
        role: Some(gf_agent::role::Assigned::written("Brief")),
        usage: None,
    };
    let forgotten = |id: &str| Change::Forgotten {
        agent: "claude".into(),
        session: id.into(),
    };
    ui.app.change_agent_sessions(vec![
        Change::Prompted(session("s1", 10)),
        Change::Prompted(session("s2", 20)),
        forgotten("h2"),
        forgotten("h1"),
    ]);
    let _ = ui.send(Message::Tick).await;
    let before = all_of(&ui.app);
    let tabs = remembered(&ui).tabs;

    // Found by the next write, which also has to be kept.
    let file = ui.app.paths.store_file();
    ui.app.writer = writer::Writer::new(gf_store::Store::new(&file));
    std::fs::write(&file, "not a database").expect("damage");
    ui.app.state.update_checked(8);
    let _ = ui.send(Message::Tick).await;
    let _ = ui.send(Message::Tick).await;
    assert_eq!(ui.app.log.notes_titled(DAMAGED), 1);

    assert_eq!(remembered(&ui).tabs, tabs);
    ui.app = boot(&ui);
    let read = ui.app.load_agent_sessions();
    let _ = ui.finish(read).await;
    let after = all_of(&ui.app);
    let expected = before.0.replace("7,\n", "8,\n");
    assert_ne!(expected, before.0);
    assert_eq!(after.0, expected);
    assert_eq!(after.1, before.1);
}

#[tokio::test]
async fn a_database_found_damaged_on_the_way_out_is_replaced_whole() {
    let mut ui = Ui::welcome().await;
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    let file = ui.app.paths.store_file();
    ui.app.writer = writer::Writer::new(gf_store::Store::new(&file));
    std::fs::write(&file, "not a database").expect("damage");
    ui.app.state.close_agent_guide();
    let _ = ui.app.exit();
    let saved = remembered(&ui);
    assert!(saved.agent_guide_closed && saved.agents_seen);
}

/// Damage that opening the file does not see: the read that finds it moves
/// the file aside, and the start reads the new one.
#[tokio::test]
async fn a_page_damaged_at_the_start_leaves_a_database_that_is_written() {
    const PAGE: usize = 4096;
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    let whole = std::fs::read(ui.app.paths.store_file()).expect("read");
    let pages =
        (1..whole.len() / PAGE).filter(|page| whole[page * PAGE..][..PAGE].iter().any(|b| *b != 0));
    for at in pages.flat_map(|page| [0, 2, 3, 8, 12].map(|byte| page * PAGE + byte)) {
        let home = tempfile::tempdir().expect("home");
        let paths = gf_config::AppPaths::under(home.path());
        std::fs::create_dir_all(paths.data_dir()).expect("data");
        let mut bytes = whole.clone();
        bytes[at] = 0xff;
        std::fs::write(paths.store_file(), bytes).expect("damage");
        let error = Saved::load(&paths).error;
        assert!(error.is_none(), "byte {at}: {error:?}");
    }
}

/// Saves `order` for `common_dir`, as dragging a card does.
async fn set_order(ui: &mut Ui, common_dir: &std::path::Path, order: &str) {
    let order = vec![PathBuf::from(order)];
    ui.app
        .state
        .set_worktree_order(common_dir.to_path_buf(), order);
    let _ = ui.send(Message::Tick).await;
}

const ORDER_NOT_SAVED: &str = "could not save the order of the worktrees";

#[tokio::test]
async fn an_order_for_a_repository_that_is_gone_is_dropped_quietly() {
    let mut ui = Ui::welcome().await;
    let gone = home(&ui).join("gone");
    set_order(&mut ui, &gone, "/a").await;
    assert_eq!(ui.app.log.notes_titled(ORDER_NOT_SAVED), 0);

    // Not tried again: a folder made there since gets nothing.
    std::fs::create_dir(&gone).expect("a folder");
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    assert!(!gone.join("gf").exists());
}

#[tokio::test]
async fn an_order_that_cannot_be_written_is_said_once_and_saved_later() {
    let mut ui = Ui::welcome().await;
    let common = home(&ui).join("repository");
    std::fs::create_dir(&common).expect("a folder");
    std::fs::write(common.join("gf"), "").expect("in the way");
    set_order(&mut ui, &common, "/a").await;
    set_order(&mut ui, &common, "/b").await;
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    assert_eq!(ui.app.log.notes_titled(ORDER_NOT_SAVED), 1);

    std::fs::remove_file(common.join("gf")).expect("out of the way");
    ui.app.state.close_agent_guide();
    let _ = ui.send(Message::Tick).await;
    let saved = crate::store::worktree_order::load(&common);
    assert_eq!(saved, [PathBuf::from("/b")]);
}

#[tokio::test]
async fn gf_goes_on_without_the_thread_that_writes() {
    let mut ui = Ui::welcome().await;
    ui.app.writer.panic();
    ui.app.state.see_agents();
    let _ = ui.send(Message::Tick).await;
    let _ = ui.send(Message::Key(Shortcut::ToggleRefs)).await;
    assert_eq!(notices(&ui), 1);
    assert!(!ui.app.quit_at_stake());
    let start = Instant::now();
    let _ = ui.app.exit();
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn worktree_cards_keep_their_order_after_a_restart() {
    let mut ui = Ui::open_with(|r| {
        let trees = r.path().with_extension("trees");
        for name in ["alpha", "beta"] {
            let path = trees.join(name);
            r.git(&["worktree", "add", "-b", name, path.to_str().expect("path")]);
        }
    })
    .await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    let paths = |app: &App| -> Vec<PathBuf> {
        let cards = app.tabs[0].worktrees.cards().iter();
        cards.map(|c| c.tree.path.clone()).collect()
    };
    let mut order = paths(&ui.app);
    order.swap(1, 2);
    let common = ui.app.tabs[0].repo.common_dir().to_path_buf();
    ui.app.state.set_worktree_order(common, order.clone());
    let _ = ui.send(Message::Tick).await;

    ui.app = boot(&ui);
    restore(&mut ui).await;
    let _ = ui
        .send(Message::RefsMode(worktrees::RefsMode::Worktrees))
        .await;
    assert_eq!(paths(&ui.app), order);
    let trees = ui.fixture.repo.path().with_extension("trees");
    let _ = std::fs::remove_dir_all(trees);
}
