//! The conflict resolver over the life of one merge, rebase or pick: how it
//! ends, what moves on with it, and what the two sides are called.

use super::*;
use crate::features::conflict_view::{Message as Conflict, State};
use iced::widget::text_editor::{Action as Typed, Edit};

pub(super) fn key(key: Key) -> Message {
    Message::KeyInput(focus::KeyInput {
        shortcut: None,
        menu: None,
        nav: Some(Nav::plain(key)),
        chord: None,
    })
}

pub(super) fn open_file(ui: &Ui) -> Option<&State> {
    ui.app.active_tab().and_then(|tab| tab.conflict.as_ref())
}

pub(super) async fn refresh(ui: &mut Ui) {
    let id = ui.app.active_tab().expect("tab").repo.id();
    let task = ui.app.request_refresh(id);
    let _ = ui.finish(task).await;
}

fn take(path: &str, side: gf_git::Side) -> Message {
    Message::Changes(changes::Message::Act(changes::Output::TakeSide(
        path.into(),
        side,
    )))
}

/// `feature` merged into main with a.txt and b.txt in conflict, or as
/// `stop` leaves it; the resolver is open on a.txt.
pub(super) async fn stopped(stop: impl FnOnce(&TestRepo)) -> Ui {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            stop(repo);
        })
        .await,
    )
    .await;
    let _ = ui.click("a.txt").await;
    assert!(open_file(&ui).is_some());
    ui
}

pub(super) fn merge(repo: &TestRepo) {
    let _ = repo.git_output(&["merge", "feature"]);
}

/// Two commits of `feature` that both stop on a.txt over main.
fn rebase(repo: &TestRepo) {
    repo.git(&["switch", "-q", "feature"]);
    repo.write("a.txt", "feature two\n");
    repo.commit_all("feature edit 2");
    let _ = repo.git_output(&["rebase", "main"]);
}

fn stash_pop(repo: &TestRepo) {
    repo.write("a.txt", "stashed\n");
    repo.git(&["stash"]);
    repo.write("a.txt", "main two\n");
    repo.commit_all("main edit 2");
    let _ = repo.git_output(&["stash", "pop"]);
}

/// Saves the second side of the open file.
pub(super) async fn save(ui: &mut Ui) {
    let _ = ui.send(key(Key::Char('2'))).await;
    let _ = ui.click("save & stage").await;
}

pub(super) async fn type_text(ui: &mut Ui, text: &str) {
    let _ = ui.send(key(Key::Char('e'))).await;
    let paste = Edit::Paste(std::sync::Arc::new(text.into()));
    for action in [Typed::SelectAll, Typed::Edit(paste)] {
        let _ = ui
            .send(Message::Conflict(Conflict::EditAction(action)))
            .await;
    }
}

/// Saves a result of its own, so the rebase's next commit stops as well.
async fn save_merged(ui: &mut Ui) {
    type_text(ui, "merged\n").await;
    let _ = ui.send(Message::Conflict(Conflict::AcceptEdit)).await;
    let _ = ui.click("save & stage").await;
    assert!(open_file(ui).is_some_and(State::is_resolved));
}

#[tokio::test]
async fn a_merge_ended_in_a_terminal_closes_the_resolver_and_says_so() {
    let mut ui = stopped(merge).await;
    ui.fixture.repo.git(&["merge", "--abort"]);
    refresh(&mut ui).await;
    assert!(open_file(&ui).is_none());
    assert_eq!(
        ui.flash(),
        "the merge is over: finished or aborted outside the resolver"
    );

    // The same once gf staged the last file and a terminal committed.
    let mut ui = stopped(merge).await;
    save(&mut ui).await;
    assert!(open_file(&ui).is_some_and(State::is_resolved));
    ui.fixture.repo.git(&["commit", "-q", "--no-edit"]);
    refresh(&mut ui).await;
    assert!(open_file(&ui).is_none());
    assert!(ui.flash().starts_with("the merge is over"));
}

#[tokio::test]
async fn choices_lost_with_a_merge_are_named_and_return_with_the_same_merge() {
    let mut ui = stopped(merge).await;
    type_text(&mut ui, "typed\n").await;
    assert!(open_file(&ui).is_some_and(State::has_draft));
    ui.fixture.repo.git(&["merge", "--abort"]);
    refresh(&mut ui).await;
    assert!(open_file(&ui).is_none());
    assert!(
        ui.flash().contains("unsaved work in a.txt"),
        "{}",
        ui.flash()
    );
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.conflict_drafts.is_empty() && tab.conflict_completed.is_empty());

    merge(&ui.fixture.repo);
    refresh(&mut ui).await;
    let _ = ui.click("a.txt").await;
    let open = open_file(&ui).expect("resolver");
    assert!(open.editing(), "the typed text is back");
    assert!(!ui.shows("file changed on disk"));
}

#[tokio::test]
async fn a_merge_gf_aborts_closes_the_resolver_without_blaming_a_terminal() {
    let mut ui = stopped(merge).await;
    let _ = ui.send(key(Key::Char('2'))).await;
    let task = ui.app.run_purpose(
        super::super::dialogs::Purpose::AbortOperation,
        vec![],
        vec![],
    );
    let _ = ui.finish(task).await;
    assert!(open_file(&ui).is_none());
    assert_eq!(ui.flash(), "✓ abort");
    let session = &ui.app.active_tab().expect("tab").conflict_session;
    assert!(session.set_aside.is_none(), "the dialog said they go");
}

#[tokio::test]
async fn a_stash_conflict_settled_elsewhere_closes_and_one_staged_here_stays() {
    let mut ui = stopped(stash_pop).await;
    ui.fixture.repo.git(&["reset", "-q", "--hard"]);
    refresh(&mut ui).await;
    assert!(open_file(&ui).is_none());
    assert_eq!(
        ui.flash(),
        "a.txt is no longer in conflict: settled outside the resolver"
    );

    let mut ui = stopped(stash_pop).await;
    save(&mut ui).await;
    refresh(&mut ui).await;
    assert!(open_file(&ui).is_some_and(State::is_resolved));
    assert!(!ui.flash().contains("outside"), "{}", ui.flash());
}

#[tokio::test]
async fn a_refresh_between_staging_and_its_result_changes_nothing() {
    let mut ui = stopped(stash_pop).await;
    let _ = ui.send(key(Key::Char('2'))).await;
    // The save is on its way; git add is done, its result not back yet.
    let saving = ui.app.update(Message::Conflict(Conflict::Apply));
    ui.fixture.repo.write("a.txt", "stashed\n");
    ui.fixture.repo.git(&["add", "a.txt"]);
    refresh(&mut ui).await;
    let open = open_file(&ui).expect("still open");
    assert!(!open.is_resolved(), "waits for the result");
    assert!(!ui.flash().contains("outside"));
    drop(saving);
}

#[tokio::test]
async fn continue_opens_the_next_commits_conflict_with_nothing_of_the_last() {
    let mut ui = stopped(rebase).await;
    save_merged(&mut ui).await;
    assert_eq!(
        ui.app.active_tab().expect("tab").conflict_completed.len(),
        1
    );
    let _ = ui.send(enter()).await;
    let open = open_file(&ui).expect("opens the next conflict");
    assert_eq!(open.path, PathBuf::from("a.txt"));
    assert!(!open.is_resolved() && !open.has_draft());
    assert_eq!(open.unresolved(), Some(1));
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.conflict_completed.is_empty() && tab.conflict_drafts.is_empty());
    assert_eq!(
        ui.flash(),
        "the rebase went on to commit 2 of 2: 1 file in conflict"
    );
    save(&mut ui).await;
    let _ = ui.send(enter()).await;
    assert!(open_file(&ui).is_none());
    assert_eq!(ui.flash(), "✓ continue");
}

#[tokio::test]
async fn a_refresh_before_continue_reports_back_waits_for_it() {
    let mut ui = stopped(rebase).await;
    save_merged(&mut ui).await;
    // gf's own continue is on its way: git is done, its result not back.
    let running = ui.app.update(Message::Conflict(Conflict::Continue));
    let _ = ui
        .fixture
        .repo
        .git_output(&["-c", "core.editor=true", "rebase", "--continue"]);
    refresh(&mut ui).await;
    assert!(open_file(&ui).is_some_and(State::is_resolved));
    assert!(!ui.flash().contains("outside"), "{}", ui.flash());
    drop(running);
    let _ = ui
        .send(Message::IntegrateDone {
            repo: ui.app.active_tab().expect("tab").repo.id(),
            label: "continue".into(),
            result: Ok(gf_git::Integration::Conflicts(1)),
            record: None,
        })
        .await;
    assert_eq!(open_file(&ui).and_then(State::unresolved), Some(1));
    assert!(ui.flash().contains("commit 2 of 2"), "{}", ui.flash());
}

#[tokio::test]
async fn continue_from_the_banner_leaves_the_resolver_closed() {
    let mut ui = stopped(rebase).await;
    save_merged(&mut ui).await;
    let _ = ui.send(Message::Conflict(Conflict::Close)).await;
    let _ = ui
        .send(Message::Banner(
            crate::features::op_banner::Message::Continue,
        ))
        .await;
    assert!(open_file(&ui).is_none());
    assert!(ui.flash().contains("resolve them, then continue"));
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.conflict_completed.is_empty() && tab.conflict_drafts.is_empty());
}

#[tokio::test]
async fn a_rebase_continued_in_a_terminal_leaves_no_draft_of_the_last_commit() {
    let mut ui = stopped(rebase).await;
    let _ = ui.send(key(Key::Char('2'))).await;
    ui.fixture.repo.write("a.txt", "merged\n");
    ui.fixture.repo.git(&["add", "a.txt"]);
    let _ = ui
        .fixture
        .repo
        .git_output(&["-c", "core.editor=true", "rebase", "--continue"]);
    refresh(&mut ui).await;
    let open = open_file(&ui).expect("a.txt is in conflict again");
    assert!(!open.has_draft());
    assert_eq!(open.unresolved(), Some(1));
    assert!(
        ui.flash()
            .contains("the rebase moved on outside the resolver")
    );
    assert!(ui.flash().contains("a.txt"), "{}", ui.flash());
}

#[tokio::test]
async fn the_sides_are_named_by_what_they_are() {
    use gf_git::Side;
    let mut ui = stopped(merge).await;
    let _ = ui.send(Message::Conflict(Conflict::Close)).await;
    let _ = ui.right_click("a.txt").await;
    assert!(ui.shows("take whole file: main") && ui.shows("take whole file: feature"));
    let _ = ui.send(esc()).await;
    let _ = ui.send(take("a.txt", Side::Ours)).await;
    assert!(ui.shows("Keep a.txt from main and stage it?"));
    assert!(ui.shows("The changes to it from feature are left out."));

    // In a rebase `ours` is main with the commits replayed so far.
    let mut ui = stopped(rebase).await;
    let _ = ui.send(Message::Conflict(Conflict::Close)).await;
    let _ = ui.right_click("a.txt").await;
    assert!(ui.shows("take whole file: rebased so far"));
    assert!(ui.shows("take whole file: replaying feature"));
    let _ = ui.send(esc()).await;
    let _ = ui.send(take("a.txt", Side::Ours)).await;
    assert!(ui.shows("Keep a.txt as rebased so far and stage it?"));
    assert!(ui.shows("The changes to it from the commit of feature being replayed are left out."));
}

#[tokio::test]
async fn a_deleted_file_names_the_branch_that_deleted_it() {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            repo.git(&["rm", "-q", "a.txt"]);
            repo.commit_all("main drops it");
            let _ = repo.git_output(&["merge", "feature"]);
        })
        .await,
    )
    .await;
    assert!(ui.shows("deleted · main"));
    let _ = ui.send(take("a.txt", gf_git::Side::Ours)).await;
    assert!(ui.shows("The changes to it from feature are left out."));
}

#[tokio::test]
async fn not_asking_before_mark_resolved_still_asks_before_taking_a_file() {
    let mut ui = stopped(merge).await;
    ui.app.settings.confirm.skip = vec!["resolve".into()];
    let _ = ui.send(take("a.txt", gf_git::Side::Theirs)).await;
    assert!(ui.app.dialog.is_some(), "taking a whole file asks");
    let _ = ui.send(esc()).await;
    ui.fixture.repo.write("a.txt", "merged\n");
    let act = changes::Output::MarkConflictResolved("a.txt".into());
    let _ = ui.send(Message::Changes(changes::Message::Act(act))).await;
    assert!(ui.app.dialog.is_none(), "the older choice holds");

    let mut ui = stopped(merge).await;
    ui.app.settings.confirm.skip = vec!["take-whole-file".into()];
    let _ = ui.send(take("a.txt", gf_git::Side::Theirs)).await;
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.fixture.repo.git(&["show", ":a.txt"]), "feature");
}
