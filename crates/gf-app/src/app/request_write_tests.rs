//! What the request view sends: comments, reviews, new requests and jobs.

use gf_hosting::model::{ChangeNumber, ChangeState, Verdict};
use iced::widget::text_editor::{Action, Edit};
use serde_json::{Value, json};

use super::request_tests::{Fake, P, request, shots};
use super::*;
use crate::features::change_requests::{Draft, Message as Requests, Write};
use crate::nav::Key;

pub(super) const SEVEN: &str = "/api/v4/projects/octo%2Fapp/merge_requests/7";

pub(super) fn paste(text: &str) -> crate::widgets::text_area::Action {
    Action::Edit(Edit::Paste(Arc::new(text.to_owned()))).into()
}

impl Fake {
    pub(super) async fn tell(&mut self, message: Requests) {
        let _ = self.ui.send(Message::Requests(message)).await;
    }

    pub(super) async fn write(&mut self, draft: Draft, text: &str) {
        self.tell(Requests::Compose(draft, paste(text))).await;
    }

    pub(super) async fn agree(&mut self) {
        let _ = self.ui.send(Message::Dialog(dialog::Message::Submit)).await;
    }

    /// What was sent, with its body.
    pub(super) fn sent(&self) -> Vec<(String, Value)> {
        let requests = self.server.requests().into_iter();
        requests
            .filter(|r| r.target.starts_with("/api/") && r.method != "GET")
            .map(|r| {
                let body = if r.body.is_empty() {
                    Value::Null
                } else {
                    r.json()
                };
                let target = r.target.replace(P, "");
                (format!("{} {target}", r.method), body)
            })
            .collect()
    }

    fn shoot(&mut self, name: &str) {
        if let Some(dir) = shots() {
            self.ui.shoot(&dir, name);
        }
    }

    pub(super) async fn threads(&mut self) {
        let ann = json!({ "id": 2, "username": "ann", "name": "Ann" });
        let note = |resolved: bool| {
            json!([{ "id": "b", "individual_note": false, "notes": [{
                "id": 5, "type": "DiffNote", "body": "Why this?", "system": false,
                "author": ann, "created_at": "2026-05-14T03:38:31.354Z",
                "resolvable": true, "resolved": resolved,
                "position": { "head_sha": self.head, "old_path": "cache.rs",
                              "new_path": "cache.rs", "new_line": 1 } }] }])
        };
        let target = format!("{SEVEN}/discussions?per_page=100");
        self.server.on("GET", &target, 200, note(false));
        self.server.on("GET", &target, 200, note(true));
        // The first answer, without them, is used up here.
        self.tell(Requests::Reload).await;
        self.press(Key::Char('1')).await;
        self.tell(Requests::Reload).await;
    }
}

#[tokio::test]
async fn a_comment_is_sent_once_and_its_box_is_empty_again() {
    let mut f = Fake::picked(json!({})).await;
    f.server.on("POST", &format!("{SEVEN}/notes"), 201, "{}");
    assert!(!f.ui.shows("[ Comment ⌘⏎ ]"), "one line until it is wanted");
    f.press(Key::Char('c')).await;
    assert!(
        f.ui.shows("[ Comment ⌘⏎ ]"),
        "the box under the conversation"
    );
    f.tell(Requests::Write(Write::Comment)).await;
    assert!(f.sent().is_empty(), "nothing written yet");

    f.write(Draft::Comment, "Nice **work**").await;
    f.shoot("write-comment");
    // Pressed twice before the server answered.
    let requests = &mut f.ui.app.tabs[0].requests;
    let first = requests.update(Requests::Write(Write::Comment));
    let second = requests.update(Requests::Write(Write::Comment));
    assert!(second.output.is_some(), "says why not");
    let _ = requests.update(Requests::Compose(Draft::Comment, paste("lost?")));
    let id = f.tab().repo.id();
    let task = first.task.map(move |m| Message::RequestsOf(id, m));
    let _ = f.ui.finish(task).await;
    assert_eq!(
        f.sent(),
        [(
            "POST /merge_requests/7/notes".to_owned(),
            json!({ "body": "Nice **work**" })
        )]
    );
    assert!(f.ui.flash().contains("comment sent"), "{}", f.ui.flash());
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.sent().len(), 1, "the box is empty");
}

#[tokio::test]
async fn a_comment_that_failed_stays_and_is_not_sent_again_by_itself() {
    let mut f = Fake::picked(json!({})).await;
    let notes = format!("{SEVEN}/notes");
    f.server
        .on("POST", &notes, 403, json!({ "message": "403 Forbidden" }));
    f.press(Key::Char('c')).await;
    f.write(Draft::Comment, "kept").await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.sent().len(), 1);
    assert!(f.ui.shows("could not send the comment"));
    f.shoot("write-failed");

    // Another request, and back: still there.
    f.tell(Requests::Pick(ChangeNumber(8))).await;
    assert!(!f.ui.shows("[ update the token ]"), "not about it");
    f.tell(Requests::Pick(ChangeNumber(7))).await;
    f.server.on("POST", &notes, 201, "{}");
    f.server.on("POST", &notes, 201, "{}");
    f.tell(Requests::Write(Write::Comment)).await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert!(f.sent().iter().all(|(_, body)| body["body"] == "kept"));
    assert!(!f.ui.shows("[ update the token ]"));
}

#[tokio::test]
async fn what_was_typed_outlives_a_new_token() {
    let mut f = Fake::picked(json!({})).await;
    f.server.on("POST", &format!("{SEVEN}/notes"), 201, "{}");
    f.press(Key::Char('c')).await;
    f.write(Draft::Comment, "kept").await;
    let account = f.ui.app.settings.accounts[0].clone();
    let renewed = f.ui.app.accounts_changed(Some(&account));
    let _ = f.ui.finish(renewed).await;
    f.tell(Requests::Pick(ChangeNumber(7))).await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.sent()[0].1, json!({ "body": "kept" }));
}

#[tokio::test]
async fn a_thread_is_answered_and_resolved() {
    let mut f = Fake::picked(json!({})).await;
    f.threads().await;
    assert!(f.ui.shows("cache.rs:1"));
    let thread = gf_hosting::model::ThreadId::new("b");
    let discussion = format!("{SEVEN}/discussions/b");
    f.server
        .on("POST", &format!("{discussion}/notes"), 201, "{}");
    f.server.on("PUT", &discussion, 200, "{}");
    let _ = f.ui.click("reply…").await;
    f.write(Draft::Reply(thread.clone()), "Because").await;
    f.shoot("write-reply");
    f.tell(Requests::Write(Write::Reply(thread))).await;
    // Dealt with by now, so it is folded.
    let _ = f.ui.click("[ show ]").await;
    let _ = f.ui.click("[ reopen ]").await;
    let sent = f.sent();
    assert_eq!(
        sent[0],
        (
            "POST /merge_requests/7/discussions/b/notes".to_owned(),
            json!({ "body": "Because" })
        )
    );
    assert_eq!(sent[1].1, json!({ "resolved": false }));
}

#[tokio::test]
async fn a_comment_on_lines_brings_its_code_and_leads_to_the_diff() {
    let mut f = Fake::picked(json!({})).await;
    f.threads().await;
    assert!(
        f.ui.shows("reviewers"),
        "read with the rest of the overview"
    );
    assert!(f.ui.shows("fn cache() {}"), "read without opening files");
    f.shoot("thread-code");

    let _ = f.ui.click("cache.rs:1").await;
    assert!(f.tab().requests.in_files());
    // (Markdown is not among the texts that `shows` finds.)
    // In the diff, not in a place of its own under it.
    let at = |f: &Fake, label: &str| {
        let targets = f.ui.targets();
        let found = targets.iter().find(|t| t.label.contains(label));
        found
            .unwrap_or_else(|| panic!("no {label:?} on screen"))
            .at
            .y
    };
    assert!(at(&f, "@@") < at(&f, "reply…"));
    assert!(at(&f, "reply…") < at(&f, "drag over lines"));
    f.shoot("thread-in-files");

    // Dealt with: one line in the conversation, until it is opened.
    f.press(Key::Char('1')).await;
    f.tell(Requests::Reload).await;
    assert!(!f.ui.shows("fn cache() {}"));
    let _ = f.ui.click("[ show ]").await;
    assert!(f.ui.shows("fn cache() {}"));
}

#[tokio::test]
async fn a_kept_comment_on_lines_can_be_changed() {
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('2')).await;
    let anchor = gf_hosting::model::Anchor {
        old_path: "cache.rs".into(),
        new_path: "cache.rs".into(),
        start: None,
        line: gf_hosting::model::DiffLine::Added { new: 1 },
    };
    f.tell(Requests::CommentOn(anchor)).await;
    f.write(Draft::Lines, "Cache what?").await;
    f.tell(Requests::KeepLines).await;
    f.press(Key::Char('c')).await;
    assert!(f.ui.shows("fn cache() {}"), "with its code");

    let _ = f.ui.click("[ edit ]").await;
    assert!(f.tab().requests.in_files());
    assert!(!f.ui.shows("not sent yet"), "it is open");
    assert!(f.ui.shows("Add to review"), "under its line");
    f.write(Draft::Lines, "Never mind. ").await;
    f.tell(Requests::CloseLines).await;
    f.press(Key::Char('c')).await;
    assert!(f.ui.shows("Cache what?"), "as it was before");
    assert!(!f.ui.shows("Never mind"));
}

#[tokio::test]
async fn more_has_all_but_the_page() {
    let mut f = Fake::picked(json!({})).await;
    let labels = |f: &Fake| -> Vec<String> {
        let menu = f.ui.app.menu.as_ref().expect("a menu");
        menu.labels()
    };
    assert!(f.ui.shows("⋯"));
    f.press(Key::Char('.')).await;
    let more = labels(&f);
    assert_eq!(more[0], "checkout");
    assert!(more.iter().any(|l| l == "close"), "{more:?}");
    // Editing it is left to its page.
    for other in ["view in browser", "edit…"] {
        assert!(more.iter().all(|l| l != other), "{more:?}");
    }
    // On the row there are no buttons beside it.
    f.tell(Requests::Menu(ChangeNumber(7))).await;
    assert!(labels(&f).iter().any(|l| l == "view in browser"));

    let mut merged = Fake::picked(json!({ "state": "merged" })).await;
    merged.press(Key::Char('.')).await;
    assert_eq!(labels(&merged), ["checkout"]);
}

#[tokio::test]
async fn an_approval_names_the_commit_that_was_read() {
    let mut f = Fake::picked(json!({})).await;
    f.server.on("POST", &format!("{SEVEN}/approve"), 201, "{}");
    f.press(Key::Char('c')).await;
    let _ = f.ui.click("[ approve ]").await;
    assert_eq!(
        f.sent(),
        [(
            "POST /merge_requests/7/approve".to_owned(),
            json!({ "sha": f.head })
        )]
    );
}

#[tokio::test]
async fn a_push_since_it_was_read_stops_the_approval() {
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('c')).await;
    let moved = request(7, "Cache answers", &f.base, &f.base);
    // The first is the one already read.
    f.server.on("GET", SEVEN, 200, &moved);
    f.tell(Requests::Pick(ChangeNumber(8))).await;
    f.tell(Requests::Pick(ChangeNumber(7))).await;
    f.tell(Requests::Write(Write::Review(Verdict::Approve)))
        .await;
    assert!(f.sent().is_empty(), "{:?}", f.sent());
    assert!(f.ui.shows("could not send the review"));
}

#[tokio::test]
async fn asking_for_changes_says_why_an_old_server_cannot() {
    let mut f = Fake::open(json!({})).await;
    let version = json!({ "version": "18.1.0", "revision": "x" });
    f.server.on("GET", "/api/v4/version", 200, version);
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    f.tell(Requests::Pick(ChangeNumber(7))).await;
    f.press(Key::Char('c')).await;
    f.write(Draft::Comment, "no").await;
    f.tell(Requests::Write(Write::Review(Verdict::RequestChanges)))
        .await;
    assert!(f.sent().is_empty());
    assert!(f.ui.flash().contains("19.7"), "{}", f.ui.flash());
}

#[tokio::test]
async fn closing_asks_first() {
    let mut f = Fake::picked(json!({})).await;
    f.server.on("PUT", SEVEN, 200, request(7, "x", "a", "b"));
    f.press(Key::Char('.')).await;
    assert!(f.ui.shows("mark as draft"), "the menu");
    f.shoot("write-menu");
    f.ui.app.menu = None;
    f.tell(Requests::Write(Write::SetState(ChangeState::Closed)))
        .await;
    assert!(f.sent().is_empty(), "not before the user agreed");
    f.agree().await;
    assert_eq!(f.sent()[0].1, json!({ "state_event": "close" }));
}

#[tokio::test]
async fn merging_is_left_to_the_page() {
    let f = Fake::picked(json!({})).await;
    let open = f.ui.app.tabs[0].requests.letter(Key::Char('m'));
    assert!(matches!(open, Some(Requests::OpenPage)));
    let merged = Fake::picked(json!({ "state": "merged" })).await;
    let merge = merged.ui.app.tabs[0].requests.letter(Key::Char('m'));
    assert!(merge.is_none(), "it is merged already");
    for one in [&f, &merged] {
        assert!(one.ui.shows("↗"), "its page is always a press away");
    }
}

#[tokio::test]
async fn a_comment_on_lines_goes_out_with_the_review() {
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('2')).await;
    let anchor = gf_hosting::model::Anchor {
        old_path: "cache.rs".into(),
        new_path: "cache.rs".into(),
        start: None,
        line: gf_hosting::model::DiffLine::Added { new: 1 },
    };
    f.tell(Requests::CommentOn(anchor)).await;
    f.write(Draft::Lines, "Cache what?").await;
    f.shoot("write-line");
    f.tell(Requests::KeepLines).await;
    assert!(f.ui.shows("1 comment on lines, not sent yet"));
    assert!(f.sent().is_empty(), "kept until the review");

    f.press(Key::Char('c')).await;
    f.write(Draft::Comment, "One question").await;
    f.shoot("write-review");
    f.server
        .on("POST", &format!("{SEVEN}/discussions"), 201, "{}");
    f.server.on("POST", &format!("{SEVEN}/notes"), 201, "{}");
    f.tell(Requests::Write(Write::Comment)).await;
    let sent = f.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].1["body"], "Cache what?");
    assert_eq!(sent[0].1["position"]["new_line"], 1);
    assert_eq!(sent[0].1["position"]["head_sha"], f.head.as_str());
    f.press(Key::Char('2')).await;
    assert!(!f.ui.shows("not sent yet"));
}

#[tokio::test]
async fn selected_lines_of_the_diff_are_commented_on() {
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('2')).await;
    let diff = &mut f.ui.app.tabs[0].request_diff;
    let no_lines = diff.update(diff_view::Message::Comment);
    assert!(matches!(
        no_lines.output,
        Some(diff_view::Output::Comment(Err(_)))
    ));
    diff.select_lines(0, 0..1);
    let update = diff.update(diff_view::Message::Comment);
    let Some(diff_view::Output::Comment(Ok(span))) = update.output else {
        panic!("{:?}", update.output);
    };
    let anchor = super::change_requests::anchor(&span);
    assert_eq!(anchor.new_path, "cache.rs");
    assert_eq!(
        anchor.line,
        gf_hosting::model::DiffLine::Added { new: 1 },
        "one line has no start: {anchor:?}"
    );
    assert_eq!(anchor.start, None);
}

#[tokio::test]
async fn a_job_s_log_is_read_and_the_job_runs_again() {
    let mut f = Fake::open(json!({})).await;
    let statuses = format!("{P}/repository/commits/{}/statuses?per_page=100", f.head);
    let link = "https://example.com/octo/app/-/jobs/90";
    let failed = json!([{ "id": 90, "name": "unit tests", "status": "failed",
                          "allow_failure": false, "target_url": link }]);
    // The first look has no job behind the check.
    f.server.on("GET", &statuses, 200, failed);
    let trace = "\u{1b}[31mpanicked\u{1b}[0m at lib.rs\nexit 1\n";
    f.server
        .on("GET", &format!("{P}/jobs/90/trace"), 200, trace);
    f.server
        .on("POST", &format!("{P}/jobs/90/retry"), 201, "{}");
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    f.tell(Requests::Pick(ChangeNumber(7))).await;
    f.tell(Requests::Reload).await;
    f.press(Key::Char('3')).await;
    let _ = f.ui.click("[ log ]").await;
    assert!(f.ui.shows("panicked at lib.rs"), "{:#?}", f.asked());
    f.shoot("job-log");
    let _ = f.ui.click("[ ‹ checks ]").await;
    f.shoot("job-list");
    let _ = f.ui.click("[ run again ]").await;
    assert!(f.sent().is_empty(), "asked first");
    f.agree().await;
    assert_eq!(f.sent()[0].0, "POST /jobs/90/retry");
}

#[tokio::test]
async fn a_new_request_is_left_to_the_server_s_page() {
    let mut f = Fake::picked(json!({})).await;
    let repo = &f.ui.fixture.repo;
    repo.git(&["switch", "-q", "-c", "work/new-cache"]);
    let id = f.tab().repo.id();
    let refresh = f.ui.app.request_refresh(id);
    let _ = f.ui.finish(refresh).await;
    f.press(Key::Char('n')).await;
    assert!(f.ui.flash().contains("push work/new-cache first"));

    f.git(&["update-ref", "refs/remotes/upstream/work/new-cache", "HEAD"]);
    f.git(&["config", "branch.work/new-cache.remote", "upstream"]);
    let merge = "refs/heads/work/new-cache";
    f.git(&["config", "branch.work/new-cache.merge", merge]);
    let refresh = f.ui.app.request_refresh(id);
    let _ = f.ui.finish(refresh).await;
    assert!(f.ui.shows("+ new"));
    let page = format!("http://{}/octo/app/-/merge_requests/new", f.server.host());
    let (opened, _) = f.ui.app.new_request_page(id).expect("a page");
    assert!(opened.starts_with(&page), "{opened}");
    assert!(opened.contains("new-cache"), "{opened}");
    assert!(f.sent().is_empty());
}

#[tokio::test]
async fn the_clone_dialog_finds_the_account_s_repositories() {
    let mut f = Fake::open(json!({})).await;
    let found = json!([{ "id": 15, "path_with_namespace": "octo/cache-app",
        "visibility": "private", "default_branch": "main",
        "http_url_to_repo": "https://example.com/octo/cache-app.git",
        "ssh_url_to_repo": "git@example.com:octo/cache-app.git",
        "web_url": "https://example.com/octo/cache-app" }]);
    let search = "/api/v4/projects?membership=true&archived=false&order_by=last_activity_at\
                  &sort=desc&per_page=50&search=cache&search_namespaces=true";
    f.server.on("GET", search, 200, found);
    let _ = f.ui.app.clone_dialog(String::new());
    let typed = |text: &str| Message::Dialog(dialog::Message::Field(0, text.into()));
    let _ = f.ui.send(typed("https://exam")).await;
    assert!(f.asked().is_empty(), "an address is not searched for");
    let _ = f.ui.send(typed("cache")).await;
    let dialog = f.ui.app.dialog.as_ref().expect("dialog");
    assert!(dialog.suggestions_open(), "{:?} {:?}", dialog, f.asked());
    f.shoot("clone-search");
    let url = "https://example.com/octo/cache-app.git";
    let pick = dialog::Message::Suggest(0, url.into());
    let _ = f.ui.send(Message::Dialog(pick)).await;
    let dialog = f.ui.app.dialog.as_ref().expect("dialog");
    assert_eq!(dialog.fields[0].value, url);
    assert!(dialog.fields[1].value.ends_with("cache-app"), "the folder");
}

#[tokio::test]
async fn text_is_copied_from_a_description_through_a_comment_and_its_code() {
    let mut f = Fake::picked(json!({})).await;
    f.threads().await;
    let at = |f: &Fake, label: &str| {
        let shown = f.ui.targets();
        let target = shown.iter().find(|target| target.label == label);
        target.unwrap_or_else(|| panic!("{label} is shown")).at
    };
    let far = |at: iced::Point, x: f32| iced::Point::new(at.x + x, at.y);
    let (code, comment) = (at(&f, "fn cache() {}"), at(&f, "Why this?"));
    let _ = f.ui.drag(far(code, -80.0), far(comment, 200.0)).await;
    f.shoot("thread-selected");
    let copied = f.ui.copy().await.messages.concat();
    assert!(
        copied.contains(r#"Copy("fn cache() {}\nWhy this?")"#),
        "neither its number nor who wrote it: {}",
        copied
    );
    assert!(f.ui.flash().contains("copied"), "{}", f.ui.flash());

    let words = at(&f, "one");
    let _ = f.ui.drag(far(words, -35.0), far(comment, 200.0)).await;
    let copied = f.ui.copy().await.messages.concat();
    let all = r#"Copy("one\ntwo\nfn main() {}\nfn cache() {}\nWhy this?")"#;
    assert!(copied.contains(all), "{}", copied);
}

#[tokio::test]
async fn an_answer_is_clicked_open_typed_and_sent_by_hand() {
    use iced::keyboard::{Modifiers, key::Named};
    let mut f = Fake::picked(json!({})).await;
    let target = format!("{SEVEN}/discussions/a/notes");
    f.server.on("POST", &target, 201, "{}");
    let closed = f.ui.targets().into_iter().find(|t| t.label == "reply…");
    let closed = closed.expect("a box for an answer");
    let _ = f.ui.click_at(&closed, iced::mouse::Button::Left).await;
    // It opens where it was pressed. (The tests do not run the task that
    // gives it the focus.)
    f.ui.click_into(&closed).await;
    f.ui.type_in("Thanks").await;
    let _ =
        f.ui.key(Named::Enter.into(), Modifiers::COMMAND, None)
            .await;
    let answer = json!({ "body": "Thanks" });
    let path = "POST /merge_requests/7/discussions/a/notes".to_owned();
    assert_eq!(f.sent(), [(path, answer)], "{}", f.ui.flash());
}

#[tokio::test]
async fn an_answer_shows_before_the_server_is_read_again() {
    let mut f = Fake::picked(json!({})).await;
    f.server
        .on("POST", &format!("{SEVEN}/discussions/a/notes"), 201, "{}");
    let thread = gf_hosting::model::ThreadId::new("a");
    f.tell(Requests::ReplyTo(Some(thread.clone()))).await;
    f.write(Draft::Reply(thread.clone()), "Thanks").await;
    let requests = &mut f.ui.app.tabs[0].requests;
    let sent = requests.update(Requests::Write(Write::Reply(thread)));
    let mut answer = iced_test::runtime::task::into_stream(sent.task).expect("a request");
    let Some(iced_test::runtime::Action::Output(message)) = answer.next().await else {
        panic!("the server's answer");
    };
    let _ = f.ui.app.tabs[0].requests.update(message);
    assert!(f.ui.shows("me"), "who wrote it");
    assert!(f.ui.shows("2 comments"));
}

#[tokio::test]
async fn esc_closes_what_is_open_and_keeps_what_was_typed() {
    let mut f = Fake::picked(json!({})).await;
    let escape = || focus::KeyInput {
        shortcut: Some(Shortcut::Escape),
        menu: None,
        nav: None,
        chord: None,
    };
    let thread = gf_hosting::model::ThreadId::new("a");
    f.ui.app.focus = Pane::Request;
    f.tell(Requests::ReplyTo(Some(thread.clone()))).await;
    f.write(Draft::Reply(thread), "Later").await;
    assert!(!f.ui.shows("reply…"));
    let task = f.ui.app.on_key_input(escape());
    let _ = f.ui.finish(task).await;
    assert!(f.ui.shows("finish the reply (not sent yet)…"));

    f.press(Key::Char('c')).await;
    assert!(f.ui.shows("[ Comment ⌘⏎ ]"));
    let task = f.ui.app.on_key_input(escape());
    let _ = f.ui.finish(task).await;
    assert!(!f.ui.shows("[ Comment ⌘⏎ ]"));
}
