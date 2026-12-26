//! What the request view must not lose, mix up or claim: words not sent
//! yet, choices nobody made, answers that come late.

use gf_hosting::model::{Anchor, ChangeNumber, DiffLine, Verdict};
use gf_hosting::remote::RemoteProject;
use serde_json::json;

use super::change_requests::{GitLogin, GitServer};
use super::request_tests::{Fake, P};
use super::request_write_tests::SEVEN;
use super::*;
use crate::features::change_requests::{Draft, Message as Requests, Output, Write};
use crate::nav::Key;

const EIGHT: &str = "/api/v4/projects/octo%2Fapp/merge_requests/8";

fn first_line() -> Anchor {
    Anchor {
        old_path: "cache.rs".into(),
        new_path: "cache.rs".into(),
        start: None,
        line: DiffLine::Added { new: 1 },
    }
}

impl Fake {
    async fn go_to(&mut self, number: u64) {
        self.tell(Requests::Pick(ChangeNumber(number))).await;
    }

    async fn keep_line(&mut self, text: &str) {
        self.press(Key::Char('2')).await;
        self.tell(Requests::CommentOn(first_line())).await;
        self.write(Draft::Lines, text).await;
        self.tell(Requests::KeepLines).await;
    }

    /// What was sent to `target`, by its "body".
    fn bodies(&self, target: &str) -> Vec<String> {
        let sent = self.sent().into_iter();
        sent.filter(|(to, _)| to.ends_with(target))
            .map(|(_, body)| body["body"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}

#[tokio::test]
async fn a_kept_comment_opened_again_stays_with_its_request() {
    let mut f = Fake::picked(json!({})).await;
    for target in [SEVEN, EIGHT] {
        let discussions = format!("{target}/discussions");
        f.server.on("POST", &discussions, 201, "{}");
    }
    f.keep_line("About seven").await;
    f.tell(Requests::EditLine(0)).await;
    // Off to the other one with the box still open.
    f.go_to(8).await;
    f.keep_line("About eight").await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.bodies("/8/discussions"), ["About eight"]);

    f.go_to(7).await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.bodies("/7/discussions"), ["About seven"]);
}

#[tokio::test]
async fn words_left_for_other_lines_do_not_block_a_kept_comment() {
    let mut f = Fake::picked(json!({})).await;
    f.keep_line("Kept").await;
    f.tell(Requests::CommentOn(first_line())).await;
    f.write(Draft::Lines, "Half a thou").await;
    f.tell(Requests::CloseLines).await;

    f.tell(Requests::EditLine(0)).await;
    assert!(f.ui.shows("Add to review"), "{}", f.ui.flash());
    f.tell(Requests::KeepLines).await;
    // The words left are there for the next lines.
    f.tell(Requests::CommentOn(first_line())).await;
    f.write(Draft::Lines, "ght. ").await;
    f.tell(Requests::KeepLines).await;
    let discussions = format!("{SEVEN}/discussions");
    f.server.on("POST", &discussions, 201, "{}");
    f.tell(Requests::Write(Write::Comment)).await;
    let bodies = f.bodies("/7/discussions");
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert_eq!(bodies[0], "Kept");
    assert!(bodies[1].contains("Half a thou"), "{bodies:?}");
}

#[tokio::test]
async fn only_what_was_refused_is_sent_again() {
    let mut f = Fake::picked(json!({})).await;
    f.keep_line("First").await;
    f.keep_line("Second").await;
    let discussions = format!("{SEVEN}/discussions");
    let no = json!({ "message": "400 Bad request" });
    f.server.on("POST", &format!("{SEVEN}/approve"), 201, "{}");
    f.server.on("POST", &discussions, 201, "{}");
    f.server.on("POST", &discussions, 400, &no);
    f.server.on("POST", &discussions, 201, "{}");
    f.server.on("POST", &format!("{SEVEN}/notes"), 400, &no);
    f.server.on("POST", &format!("{SEVEN}/notes"), 201, "{}");
    f.write(Draft::Comment, "The summary").await;
    let approve = Write::Review(Verdict::Approve);
    f.tell(Requests::Write(approve)).await;
    assert!(f.ui.shows("approved, but could not post a comment on a line"));

    f.tell(Requests::Write(Write::Comment)).await;
    let bodies = f.bodies("/7/discussions");
    assert_eq!(bodies, ["First", "Second", "Second"]);
    assert_eq!(f.bodies("/7/notes"), ["The summary", "The summary"]);
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.bodies("/7/notes").len(), 2, "all of it arrived");
}

#[tokio::test]
async fn what_was_typed_outlives_a_login_that_is_away() {
    let mut f = Fake::picked(json!({})).await;
    f.server.on("POST", &format!("{SEVEN}/notes"), 201, "{}");
    f.write(Draft::Comment, "kept").await;
    let link = f.tab().requests.link().cloned();
    let requests = &mut f.ui.app.tabs[0].requests;
    assert!(requests.set_link(None));
    assert!(requests.set_link(link.clone()));
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    f.go_to(7).await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.bodies("/7/notes"), ["kept"]);

    // Another project's is another matter.
    f.write(Draft::Comment, "for this project").await;
    let mut other = link.clone().expect("a link");
    other.project = "octo/other".into();
    let requests = &mut f.ui.app.tabs[0].requests;
    requests.set_link(None);
    requests.set_link(Some(other));
    requests.set_link(link);
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    f.go_to(7).await;
    f.tell(Requests::Write(Write::Comment)).await;
    assert_eq!(f.bodies("/7/notes").len(), 1);
}

#[tokio::test]
async fn a_login_would_not_help_with_a_service_gf_cannot_read() {
    let mut f = Fake::with_logins(json!({}), &[], &[]).await;
    let url = "https://bitbucket.org/octo/app.git";
    f.git(&["remote", "set-url", "upstream", url]);
    let id = f.tab().repo.id();
    let refresh = f.ui.app.request_refresh(id);
    let _ = f.ui.finish(refresh).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert!(f.ui.app.dialog.is_none());
    assert!(f.ui.flash().contains("bitbucket.org"), "{}", f.ui.flash());
}

#[tokio::test]
async fn a_login_is_asked_for_only_once_git_has_none() {
    let mut f = Fake::with_logins(json!({}), &[], &["me"]).await;
    let url = format!("http://{}/octo/app.git", f.server.host());
    let project = RemoteProject::parse(&url, &Default::default()).expect("a project");
    let server = GitServer::of(&project);
    // As before git answered.
    let app = &mut f.ui.app;
    app.git_logins.insert(server.clone(), GitLogin::Asking);
    app.tabs[0].requests.set_link(None);
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert!(f.ui.app.dialog.is_none(), "git may still tell one");
    let found = Message::GitLoginFound(server.clone(), Some("me".into()));
    let _ = f.ui.send(found).await;
    assert!(f.ui.app.dialog.is_none());
    assert_eq!(f.tab().code_view, diff_view::Role::Request, "shown");

    let app = &mut f.ui.app;
    app.git_logins.insert(server.clone(), GitLogin::Asking);
    app.tabs[0].requests.set_link(None);
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    let _ = f.ui.send(Message::GitLoginFound(server, None)).await;
    assert!(f.ui.app.dialog.is_some(), "it has none");
}

#[tokio::test]
async fn an_answer_for_one_request_leaves_the_box_of_another_open() {
    let mut f = Fake::picked(json!({})).await;
    f.server.on("POST", &format!("{SEVEN}/notes"), 201, "{}");
    f.press(Key::Char('c')).await;
    f.write(Draft::Comment, "For seven").await;
    let id = f.tab().repo.id();
    let requests = &mut f.ui.app.tabs[0].requests;
    let sending = requests.update(Requests::Write(Write::Comment));
    f.go_to(8).await;
    f.press(Key::Char('c')).await;
    assert!(f.ui.shows("Sending…"), "open, and one is on its way");
    let sending = sending.task.map(move |m| Message::RequestsOf(id, m));
    let _ = f.ui.finish(sending).await;
    assert_eq!(f.bodies("/7/notes"), ["For seven"]);
    assert!(f.ui.shows("[ Comment ⌘⏎ ]"), "still open");
}

#[tokio::test]
async fn the_page_for_a_new_one_is_on_the_account_s_port() {
    let mut f = Fake::open(json!({})).await;
    let (name, _) = f.server.host().split_once(':').expect("a port");
    let url = format!("git@{name}:octo/app.git");
    f.git(&["remote", "set-url", "upstream", &url]);
    f.git(&["switch", "-q", "-c", "work"]);
    f.git(&["update-ref", "refs/remotes/upstream/work", "HEAD"]);
    f.git(&["config", "branch.work.remote", "upstream"]);
    f.git(&["config", "branch.work.merge", "refs/heads/work"]);
    let id = f.tab().repo.id();
    let refresh = f.ui.app.request_refresh(id);
    let _ = f.ui.finish(refresh).await;
    let (page, _) = f.ui.app.new_request_page(id).expect("a page");
    let site = format!("http://{}/octo/app/", f.server.host());
    assert!(page.starts_with(&site), "{page}");
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_conversation_and_the_checks() {
    let mut f = Fake::picked(json!({})).await;
    f.threads().await;
    let down = json!({ "message": "down" });
    let statuses = format!("{P}/repository/commits/{}/statuses?per_page=100", f.head);
    f.server.on("GET", &statuses, 500, &down);
    let discussions = format!("{SEVEN}/discussions?per_page=100");
    f.answer_next(&discussions, 500, down).await;
    assert!(f.ui.shows("cache.rs:1"), "the comments stay");
    assert!(f.ui.shows("[ try again ]"), "and the error is told");
    f.press(Key::Char('3')).await;
    assert!(f.ui.shows("unit tests"), "so do the checks");
}

#[tokio::test]
async fn a_row_not_read_yet_has_its_whole_menu() {
    let mut f = Fake::open(json!({})).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    // Only the press: the answer is still on its way.
    let id = f.tab().repo.id();
    let press = Requests::Menu(ChangeNumber(7));
    let reading = f.ui.app.on_requests(id, press);
    let labels = f.ui.app.menu.take().expect("a menu").labels();
    for label in ["checkout", "mark as draft", "close"] {
        assert!(labels.iter().any(|l| l == label), "{label}: {labels:?}");
    }
    f.press(Key::Char('o')).await;
    assert!(f.ui.app.dialog.is_none(), "not read yet");
    let _ = f.ui.finish(reading).await;
    let dialog = f.ui.app.dialog.as_ref().expect("once it is read");
    assert_eq!(dialog.title, "Check out");
}

#[tokio::test]
async fn a_menu_that_comes_late_stays_with_its_tab() {
    let mut f = Fake::picked(json!({})).await;
    let id = f.tab().repo.id();
    let menu = || Requests::Menu(ChangeNumber(7));
    let _ = f.ui.send(Message::RequestsOf(id, menu())).await;
    assert!(f.ui.app.menu.take().is_some());
    let other = super::ui_sweep::Fixture::new();
    let path = other.repo.path().to_path_buf();
    f.ui.others.push(other);
    let _ = f.ui.send(Message::Open(path)).await;
    let _ = f.ui.send(Message::RequestsOf(id, menu())).await;
    assert!(f.ui.app.menu.is_none(), "another repository is in front");
}

#[tokio::test]
async fn the_clone_search_tells_when_it_did_not_see_all() {
    let mut f = Fake::open(json!({})).await;
    let search = "/api/v4/projects?membership=true&archived=false&order_by=last_activity_at\
                  &sort=desc&per_page=50&search=cache&search_namespaces=true";
    let next = format!(
        "<http://{}/api/v4/projects?page=2>; rel=\"next\"",
        f.server.host()
    );
    f.server
        .on_with("GET", search, 200, vec![("Link", next)], "[]");
    let _ = f.ui.app.clone_dialog(String::new());
    let typed = dialog::Message::Field(0, "cache".into());
    let _ = f.ui.send(Message::Dialog(typed)).await;
    assert!(f.ui.shows("not among your latest repositories"));
}

#[tokio::test]
async fn clone_results_are_shown_from_the_first() {
    let mut f = Fake::open(json!({})).await;
    let search = "/api/v4/projects?membership=true&archived=false&order_by=last_activity_at\
                  &sort=desc&per_page=50&search=cache&search_namespaces=true";
    let found: Vec<_> = (10..40)
        .map(|i| {
            let url = format!("https://x/team/cache{i}");
            json!({ "id": i, "path_with_namespace": format!("team/cache{i}"),
                "visibility": "private", "web_url": url, "default_branch": "main",
                "ssh_url_to_repo": format!("git@x:team/cache{i}.git"),
                "http_url_to_repo": format!("{url}.git") })
        })
        .collect();
    f.server.on("GET", search, 200, json!(found));
    f.ui.scrolls = true;
    let _ = f.ui.app.clone_dialog(String::new());
    let typed = dialog::Message::Field(0, "cache".into());
    let _ = f.ui.send(Message::Dialog(typed)).await;
    assert!(f.ui.shows("10.git"));
    let list = "gf-dialog-suggestions";
    let _ = f.ui.finish(crate::nav::scroll_y(list, 200.0)).await;
    assert!(!f.ui.shows("10.git"), "scrolled down meanwhile");
    let again = super::clone::Search::Paused(f.ui.app.clone_search);
    let _ = f.ui.send(Message::CloneSearch(again)).await;
    assert!(f.ui.shows("10.git"));
}

/// Asks to check out request 7 before it is read, lets `meanwhile` happen,
/// then lets the answers arrive.
async fn check_out_unread(f: &mut Fake, meanwhile: Option<Message>) {
    let _ = f.ui.send(Message::CodeView(diff_view::Role::Request)).await;
    let requests = &mut f.ui.app.tabs[0].requests;
    let reading = requests.update(Requests::Pick(ChangeNumber(7)));
    let asked = requests.update(Requests::CheckOut);
    assert!(
        matches!(asked.output, Some(Output::NotRead)),
        "waits for it"
    );
    if let Some(message) = meanwhile {
        let _ = f.ui.send(message).await;
    }
    let id = f.tab().repo.id();
    let reading = reading.task.map(move |m| Message::RequestsOf(id, m));
    let _ = f.ui.finish(reading).await;
    let requests = &mut f.ui.app.tabs[0].requests;
    assert!(
        matches!(
            requests.update(Requests::CheckOut).output,
            Some(Output::CheckOut(_))
        ),
        "it was read"
    );
}

#[tokio::test]
async fn a_checkout_that_waited_leaves_the_tab_now_in_front_alone() {
    // The project's own branch is switched to at once where it is there;
    // a fork's is asked about.
    let fork = json!({ "source_project_id": 99, "source_branch": "main" });
    for change in [json!({}), fork] {
        let mut f = Fake::open(change).await;
        f.serve_git();
        let other = super::ui_sweep::Fixture::new();
        other.repo.git(&["stash", "push", "-q", "-u"]);
        other.repo.git(&["branch", "-q", "topic"]);
        let path = other.repo.path().to_path_buf();
        f.ui.others.push(other);
        let state = |f: &Fake| {
            let there = &f.ui.others[0].repo;
            let refs = ["for-each-ref"];
            let head = ["symbolic-ref", "HEAD"];
            [
                f.git(&refs),
                f.git(&head),
                there.git(&refs),
                there.git(&head),
            ]
        };
        let before = state(&f);
        check_out_unread(&mut f, Some(Message::Open(path))).await;
        assert_eq!(f.ui.app.active, 1, "the other tab is in front");
        assert!(f.ui.app.dialog.is_none(), "{:?}", f.ui.app.dialog);
        assert_eq!(state(&f), before);

        // Nor does it come up on the way back.
        let _ = f.ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        assert!(f.ui.app.dialog.is_none(), "{:?}", f.ui.app.dialog);
        assert_eq!(state(&f), before);
    }
}

#[tokio::test]
async fn a_checkout_that_waited_goes_on_in_its_own_tab() {
    let mut f = Fake::open(json!({})).await;
    f.serve_git();
    check_out_unread(&mut f, None).await;
    let dialog = f.ui.app.dialog.as_ref().expect("asks first");
    assert_eq!(dialog.title, "Check out");
    f.agree().await;
    assert_eq!(f.git(&["branch", "--show-current"]), "topic");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), f.head);
}
