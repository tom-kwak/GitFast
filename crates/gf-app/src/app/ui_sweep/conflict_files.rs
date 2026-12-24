//! Conflicted files without blocks, in other encodings, and the ways back
//! from inside the resolver.

use super::conflict_session::{key, merge, open_file, refresh, save, stopped, type_text};
use super::*;
use crate::features::conflict_view::{Message as Conflict, State};

/// The resolver open on `f.txt` between main and `topic`; `None` deletes it.
async fn sides(base: &[u8], ours: Option<&[u8]>, theirs: Option<&[u8]>) -> Ui {
    let mut ui = working_tree(
        Ui::open_with(|repo| {
            diverged(repo);
            let put = |bytes: Option<&[u8]>| {
                let file = repo.path().join("f.txt");
                match bytes {
                    Some(bytes) => std::fs::write(file, bytes).expect("write"),
                    None => std::fs::remove_file(file).expect("delete"),
                }
            };
            put(Some(base));
            repo.commit_all("base");
            repo.git(&["switch", "-qc", "topic"]);
            put(theirs);
            repo.commit_all("theirs");
            repo.git(&["switch", "-q", "main"]);
            put(ours);
            repo.commit_all("ours");
            let _ = repo.git_output(&["merge", "topic"]);
        })
        .await,
    )
    .await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "f.txt".into(),
            changes::Group::Conflicts,
        )))
        .await;
    assert!(open_file(&ui).is_some());
    ui
}

fn disk(ui: &Ui, path: &str) -> Option<Vec<u8>> {
    std::fs::read(ui.fixture.repo.path().join(path)).ok()
}

/// Whether the resolver holds this text (code is not among the labels).
fn reads(ui: &Ui, text: &str) -> bool {
    format!("{:?}", open_file(ui)).contains(text)
}

/// Closes the file and opens it again, as it now is on disk.
async fn reopen(ui: &mut Ui) {
    let path = open_file(ui).expect("open").path.clone();
    let _ = ui.send(Message::Conflict(Conflict::Close)).await;
    refresh(ui).await;
    let select = changes::Message::Select(path, changes::Group::Conflicts);
    let _ = ui.send(Message::Changes(select)).await;
}

fn unmerged(ui: &Ui, path: &str) -> String {
    ui.fixture.repo.git(&["ls-files", "--unmerged", path])
}

async fn restore(ui: &mut Ui, path: &str) {
    let _ = ui
        .send(Message::Conflict(Conflict::Restore(path.into())))
        .await;
    assert!(ui.app.dialog.is_some(), "it replaces the file: asks first");
    let _ = ui.click("[ Restore ]").await;
}

#[tokio::test]
async fn a_deleted_and_changed_file_shows_what_would_be_kept() {
    let mut ui = sides(b"one\nremovedline\n", None, Some(b"one\naddedline\n")).await;
    assert!(ui.shows("This file was deleted by main and changed by topic"));
    assert!(
        reads(&ui, "removedline") && reads(&ui, "addedline"),
        "both lines of the change"
    );
    assert!(!ui.shows("mark resolved"), "the same as keeping the file");
    // On screen as it is on disk, and ⌘Z brings the conflict back.
    let _ = ui.click("keep topic's file").await;
    assert!(ui.app.dialog.is_none());
    assert!(open_file(&ui).is_some_and(State::is_resolved));
    assert_eq!(ui.fixture.repo.git(&["show", ":f.txt"]), "one\naddedline");
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert!(!unmerged(&ui, "f.txt").is_empty());

    // The deletion takes the file away: still asked about.
    let _ = ui.click("keep the deletion").await;
    assert!(ui.app.dialog.is_some());
}

#[tokio::test]
async fn a_surviving_file_edited_since_is_not_replaced_without_asking() {
    let mut ui = sides(b"one\n", None, Some(b"two\n")).await;
    ui.fixture.repo.write("f.txt", "by hand\n");
    reopen(&mut ui).await;
    assert!(ui.shows("mark resolved"));
    let _ = ui.send(key(Key::Char('2'))).await;
    assert!(ui.app.dialog.is_some());
    assert_eq!(disk(&ui, "f.txt").as_deref(), Some(&b"by hand\n"[..]));
}

#[tokio::test]
async fn a_file_resolved_elsewhere_is_shown_and_staged_as_it_is() {
    let mut ui = sides(b"base\n", Some(b"ours\n"), Some(b"theirs\n")).await;
    ui.fixture.repo.write("f.txt", "settled\n");
    reopen(&mut ui).await;
    assert!(reads(&ui, "settled"));
    let _ = ui.click("stage this file").await;
    assert!(ui.app.dialog.is_none(), "all of it is on screen");
    assert_eq!(ui.fixture.repo.git(&["show", ":f.txt"]), "settled");
}

#[tokio::test]
async fn what_has_no_blocks_says_why() {
    for (ours, theirs, why) in [
        (&b"a\0b"[..], &b"a\0cd"[..], "This is a binary file"),
        (b"\xff\xfeb\0", b"\xff\xfec\0", "This file is UTF-16 text"),
        (
            b"\xc1\xa4\xb0\xa1\n",
            "할인가\n".as_bytes(),
            "The encoding of this text is not known",
        ),
    ] {
        let ui = sides(b"base", Some(ours), Some(theirs)).await;
        let state = open_file(&ui).expect("open");
        assert!(state.unresolved().is_none_or(|n| n == 0));
        assert!(ui.shows(why), "{why}");
        assert!(ui.shows("keep main's file") && ui.shows("keep topic's file"));
    }
    let long = "x\n".repeat(100_001);
    let ui = sides(b"base\n", Some(long.as_bytes()), Some(b"y\n")).await;
    assert!(ui.shows("conflicts are shown up to 100,000"));
}

#[tokio::test]
async fn a_legacy_encoding_is_named_and_kept() {
    let (ours, theirs) = (
        &b"\xc1\xa4\xb0\xa1\n"[..],
        &b"\xc7\xd2\xc0\xce\xb0\xa1\n"[..],
    );
    let mut ui = sides(b"\xb0\xa1\xb0\xdd\n", Some(ours), Some(theirs)).await;
    assert!(ui.shows("EUC-KR") && reads(&ui, "할인가"));
    type_text(&mut ui, "🎉\n").await;
    let _ = ui.send(Message::Conflict(Conflict::AcceptEdit)).await;
    assert!(open_file(&ui).is_some_and(State::editing), "still there");
    assert!(ui.shows("does not exist in EUC-KR"));
    let mut ui = sides(b"\xb0\xa1\xb0\xdd\n", Some(ours), Some(theirs)).await;
    save(&mut ui).await;
    assert_eq!(disk(&ui, "f.txt").as_deref(), Some(theirs));
}

#[tokio::test]
async fn a_byte_order_mark_outlives_an_edit_of_the_whole_result() {
    let bom = "\u{feff}";
    let [base, ours, theirs] = ["b", "o", "t"].map(|side| format!("{bom}top\n{side}\n"));
    let mut ui = sides(
        base.as_bytes(),
        Some(ours.as_bytes()),
        Some(theirs.as_bytes()),
    )
    .await;
    let _ = ui.send(key(Key::Char('2'))).await;
    let _ = ui.click("edit result").await;
    let paste = iced::widget::text_editor::Edit::Paste(std::sync::Arc::new("new\n".into()));
    for action in [
        iced::widget::text_editor::Action::SelectAll,
        iced::widget::text_editor::Action::Edit(paste),
    ] {
        let _ = ui
            .send(Message::Conflict(Conflict::EditAction(action)))
            .await;
    }
    let _ = ui.send(Message::Conflict(Conflict::AcceptEdit)).await;
    let _ = ui.click("save & stage").await;
    let saved = String::from_utf8(disk(&ui, "f.txt").expect("file")).expect("text");
    assert!(saved.starts_with("\u{feff}new"), "{saved:?}");
    assert_eq!(saved.matches(bom).count(), 1);
}

#[tokio::test]
async fn a_restored_conflict_opens_afresh_and_can_be_taken_back() {
    // Staged from the list.
    let mut ui = stopped(merge).await;
    let stages = unmerged(&ui, "a.txt");
    save(&mut ui).await;
    assert!(unmerged(&ui, "a.txt").is_empty());
    restore(&mut ui, "a.txt").await;
    assert_eq!(unmerged(&ui, "a.txt"), stages);
    assert_eq!(open_file(&ui).and_then(State::unresolved), Some(1));
    let tab = ui.app.active_tab().expect("tab");
    assert!(tab.conflict_completed.is_empty());
    // ⌘Z: staged again, with what was saved.
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert!(unmerged(&ui, "a.txt").is_empty());
    assert_eq!(disk(&ui, "a.txt").as_deref(), Some(&b"feature\n"[..]));
    assert!(open_file(&ui).is_some_and(State::is_resolved));

    // Edited by hand and not staged.
    let mut ui = stopped(merge).await;
    ui.fixture.repo.write("a.txt", "by hand\n");
    reopen(&mut ui).await;
    restore(&mut ui, "a.txt").await;
    assert_eq!(open_file(&ui).and_then(State::unresolved), Some(1));
    let _ = ui.send(resolver_shortcut(Shortcut::Undo)).await;
    assert_eq!(disk(&ui, "a.txt").as_deref(), Some(&b"by hand\n"[..]));

    // One side deleted it.
    let mut ui = sides(b"one\n", None, Some(b"two\n")).await;
    let _ = ui.click("keep topic's file").await;
    restore(&mut ui, "f.txt").await;
    assert!(!unmerged(&ui, "f.txt").is_empty());
    assert!(ui.shows("This file was deleted by main and changed by topic"));
}

#[tokio::test]
async fn the_resolver_aborts_with_the_banners_question() {
    let mut ui = stopped(merge).await;
    let _ = ui.click("abort merge").await;
    assert!(ui.app.dialog.is_some());
    assert!(!unmerged(&ui, "a.txt").is_empty(), "nothing yet");
}

#[tokio::test]
async fn text_typed_in_a_merge_ended_elsewhere_can_be_copied_from_the_log() {
    let mut ui = stopped(merge).await;
    type_text(&mut ui, "worth keeping\n").await;
    ui.fixture.repo.git(&["merge", "--abort"]);
    refresh(&mut ui).await;
    assert!(ui.flash().contains("command log"), "{}", ui.flash());
    let kept: Vec<_> = ui.app.log.kept_texts().collect();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].contains("worth keeping"));
    assert_eq!(ui.fixture.repo.git(&["status", "--porcelain"]), "");

    // Choices alone are nothing to copy.
    let mut ui = stopped(merge).await;
    let _ = ui.send(key(Key::Char('2'))).await;
    ui.fixture.repo.git(&["merge", "--abort"]);
    refresh(&mut ui).await;
    assert_eq!(ui.app.log.kept_texts().count(), 0);
}

#[tokio::test]
async fn a_long_file_is_chosen_from_but_not_edited_whole() {
    let text = |side: &str| format!("{}{side}\n", "x\n".repeat(30_001));
    let [base, ours, theirs] = ["b", "o", "t"].map(text);
    let mut ui = sides(
        base.as_bytes(),
        Some(ours.as_bytes()),
        Some(theirs.as_bytes()),
    )
    .await;
    assert_eq!(open_file(&ui).and_then(State::unresolved), Some(1));
    let _ = ui.send(Message::Conflict(Conflict::EditFile)).await;
    assert!(!open_file(&ui).is_some_and(State::editing));
    assert!(ui.shows("up to 30,000 lines"));
    save(&mut ui).await;
    assert_eq!(disk(&ui, "f.txt").as_deref(), Some(theirs.as_bytes()));
}
