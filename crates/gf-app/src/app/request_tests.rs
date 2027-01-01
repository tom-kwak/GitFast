//! The pull / merge request view against a local server that answers as
//! GitLab does.

use gf_hosting::Account;
use gf_hosting::model::ChangeNumber;
use gf_hosting::testing::FakeServer;
use iced::futures::StreamExt;
use iced_test::runtime::{Action, task};
use serde_json::{Value, json};

use super::ui_sweep::Ui;
use super::*;
use crate::features::change_requests::{Draft, Message as Requests, Section, Write};
use crate::nav::{Key, Nav, Pane};

pub(super) const P: &str = "/api/v4/projects/octo%2Fapp";
const LIST: &str = "/merge_requests?state=opened&scope=all&order_by=updated_at&sort=desc\
                    &with_labels_details=true&per_page=50";

pub(super) struct Fake {
    pub ui: Ui,
    pub server: FakeServer,
    /// The head of the request, a commit only the "server" has a branch of.
    pub head: String,
    pub base: String,
}

pub(super) fn request(iid: u64, title: &str, head: &str, base: &str) -> Value {
    json!({
        "id": 1000 + iid, "iid": iid, "project_id": 15, "title": title,
        "description": "Keeps **answers** for `60s`.\n\n- one\n- two\n\n```rust\nfn main() {}\n```",
        "state": "opened", "updated_at": "2026-05-14T03:38:31.354Z",
        "target_branch": "main", "source_branch": "topic",
        "author": { "id": 1, "username": "octo", "name": "Octo" },
        "assignees": [], "reviewers": [{ "id": 2, "username": "ann", "name": "Ann" }],
        "source_project_id": 15, "target_project_id": 15,
        "labels": [], "draft": false, "milestone": null,
        "merge_when_pipeline_succeeds": false,
        "merge_status": "can_be_merged", "detailed_merge_status": "mergeable",
        "sha": head, "merge_commit_sha": null, "squash_commit_sha": null,
        "web_url": "https://example.com/octo/app/-/merge_requests/7", "squash": false,
        "diff_refs": { "base_sha": base, "head_sha": head, "start_sha": base },
        "head_pipeline": null,
    })
}

impl Fake {
    /// The fixture with a remote on the server, and an account there.
    /// `change` edits what the server says of request 7.
    pub async fn open(change: Value) -> Self {
        Self::with_accounts(change, &["me"]).await
    }

    async fn with_accounts(change: Value, users: &[&str]) -> Self {
        Self::with_logins(change, users, users).await
    }

    /// `users` are accounts in gf, `logins` what git's helper keeps.
    pub async fn with_logins(change: Value, users: &[&str], logins: &[&str]) -> Self {
        let server = FakeServer::start();
        let mut ui = Ui::welcome().await;
        let repo = &ui.fixture.repo;
        repo.git(&["stash", "push", "-q", "-u"]);
        let base = repo.git(&["rev-parse", "main"]).trim().to_owned();
        repo.git(&["switch", "-q", "-c", "topic"]);
        repo.write("cache.rs", "fn cache() {}\n");
        repo.write("src/lib.rs", "fn main() {\n    cached();\n}\n");
        repo.commit_all("cache answers");
        let head = repo.git(&["rev-parse", "topic"]).trim().to_owned();
        repo.git(&["switch", "-q", "main"]);
        repo.git(&[
            "push",
            "-q",
            "origin",
            "topic",
            "topic:refs/merge-requests/7/head",
        ]);
        repo.git(&["branch", "-q", "-D", "topic"]);
        let url = format!("http://{}/octo/app.git", server.host());
        repo.git(&["remote", "add", "upstream", &url]);

        let mut seven = request(7, "Cache answers", &head, &base);
        for (key, value) in change.as_object().expect("an object") {
            seven[key] = value.clone();
        }
        let eight = request(8, "Fix a typo", &head, &base);
        server.on(
            "GET",
            &format!("{P}{LIST}"),
            200,
            json!([seven.clone(), eight.clone()]),
        );
        server.on("GET", &format!("{P}/merge_requests/7"), 200, &seven);
        server.on("GET", &format!("{P}/merge_requests/8"), 200, &eight);
        for n in [7, 8] {
            let approvals = json!({ "approved_by": [], "approvals_required": 0 });
            let of = format!("{P}/merge_requests/{n}");
            server.on("GET", &format!("{of}/approvals"), 200, approvals);
            let ann = json!({ "id": 2, "username": "ann", "name": "Ann" });
            let reviewers = json!([{ "user": ann, "state": "unreviewed" }]);
            server.on("GET", &format!("{of}/reviewers"), 200, reviewers);
            server.on(
                "GET",
                &format!("{of}/discussions?per_page=100"),
                200,
                json!([{ "id": "a", "individual_note": true, "notes": [{
                    "id": 1, "type": null, "body": "Looks **good**", "system": false,
                    "author": { "id": 2, "username": "ann", "name": "Ann" },
                    "created_at": "2026-05-14T03:38:31.354Z",
                    "updated_at": "2026-05-14T03:38:31.354Z", "resolvable": false }] }]),
            );
        }
        server.on(
            "GET",
            &format!("{P}/repository/commits/{head}/statuses?per_page=100"),
            200,
            json!([{ "id": 90, "name": "unit tests", "status": "failed", "allow_failure": false,
                     "sha": head, "ref": "topic", "target_url": "https://example.com/jobs/90",
                     "description": null }]),
        );

        let commit = format!("{P}/repository/commits/{head}");
        server.on("GET", &format!("{commit}/merge_requests"), 200, "[]");
        let fork = json!({ "path_with_namespace": "ann/app" });
        server.on("GET", "/api/v4/projects/99", 200, fork);

        // The credential store is a file of the test's own.
        let home = ui.app.paths.data_dir().to_path_buf();
        std::fs::create_dir_all(&home).expect("home");
        let (store, config) = (home.join("credentials"), home.join("gitconfig"));
        let logins: String = logins
            .iter()
            .map(|user| format!("http://{user}:tok@{}\n", server.host()))
            .collect();
        for user in users {
            ui.app.settings.remember_account(Account {
                protocol: "http".into(),
                host: server.host().into(),
                username: (*user).into(),
            });
        }
        std::fs::write(&store, logins).expect("credentials");
        let store = store.display().to_string().replace('\\', "/");
        std::fs::write(
            &config,
            format!("[credential]\n\thelper = store --file={store}\n\tuseHttpPath = false\n"),
        )
        .expect("gitconfig");
        let runner = ui.app.runner.clone();
        ui.app.runner = runner.with_env([("GIT_CONFIG_GLOBAL", config.into_os_string())]);
        ui.app.settings.set_service(server.host(), Some("gitlab"));
        ui.app.hosting_api = crate::hosting::HostingApi::new();

        let path = ui.fixture.repo.path().to_path_buf();
        let _ = ui.send(Message::Open(path)).await;
        Self {
            ui,
            server,
            head,
            base,
        }
    }

    /// The view open with request 7 picked.
    pub async fn picked(change: Value) -> Self {
        let mut f = Self::open(change).await;
        let _ = f.ui.send(Message::CodeView(diff_view::Role::Request)).await;
        let seven = Requests::Pick(gf_hosting::model::ChangeNumber(7));
        let _ = f.ui.send(Message::Requests(seven)).await;
        assert!(f.ui.shows("Cache answers"));
        f
    }

    /// From now on git reaches the server's repository: the fixture's own
    /// remote.
    pub fn serve_git(&self) {
        let remote = self.ui.fixture.repo.path().join(".git/remote.git");
        let remote = remote.display().to_string().replace('\\', "/");
        let key = format!("url.{remote}.insteadOf");
        let url = format!("http://{}/octo/app.git", self.server.host());
        self.ui.fixture.repo.git(&["config", &key, &url]);
    }

    /// Reads request 7 again until `target` gives this answer: the server
    /// gives each of its answers once, the last one from then on.
    pub async fn answer_next(&mut self, target: &str, status: u16, body: Value) {
        self.server.on("GET", target, status, body);
        for _ in 0..2 {
            let _ = self.ui.send(Message::Requests(Requests::Reload)).await;
        }
    }

    pub async fn press(&mut self, key: Key) {
        let _ = self
            .ui
            .send(Message::KeyInput(focus::KeyInput {
                shortcut: None,
                menu: None,
                nav: Some(Nav::plain(key)),
                chord: None,
            }))
            .await;
    }

    /// What the API was asked (git lists the remote's tags on its own).
    pub fn asked(&self) -> Vec<String> {
        let requests = self.server.requests().into_iter();
        requests
            .filter(|r| r.target.starts_with("/api/"))
            .map(|r| format!("{} {}", r.method, r.target))
            .collect()
    }

    /// Tells the view something without waiting for what it asks for.
    fn ask(&mut self, message: Requests) -> Task<Message> {
        self.ui.app.update(Message::Requests(message))
    }

    /// Request 7 as it is once its detail was read, with the task that
    /// reads the rest.
    async fn detailed(&mut self) -> Task<Message> {
        let _ = self.ui.send(Message::Key(Shortcut::Requests)).await;
        let pick = self.ask(Requests::Pick(ChangeNumber(7)));
        let [settled] = answers(pick).await.try_into().expect("one timer");
        let read = self.ui.app.update(settled);
        let [detailed] = answers(read).await.try_into().expect("one answer");
        self.ui.app.update(detailed)
    }

    /// How often `target` was asked for.
    fn times(&self, target: &str) -> usize {
        let asked = self.asked();
        asked.iter().filter(|r| r.ends_with(target)).count()
    }

    pub fn git(&self, args: &[&str]) -> String {
        self.ui.fixture.repo.git(args).trim().to_owned()
    }

    pub fn tab(&self) -> &RepoTab {
        &self.ui.app.tabs[0]
    }
}

/// What `task` answers, not told to the app: the test says when.
async fn answers(task: Task<Message>) -> Vec<Message> {
    let mut answers = Vec::new();
    if let Some(mut actions) = task::into_stream(task) {
        while let Some(action) = actions.next().await {
            if let Action::Output(message) = action {
                answers.push(message);
            }
        }
    }
    answers
}

/// The answer to a reading of the picked request, had it failed.
async fn failed_detail(task: Task<Message>) -> Message {
    let answers = answers(task).await.into_iter();
    let mut failed = answers.filter_map(|message| match message {
        Message::RequestsOf(id, Requests::Detailed(request, _)) => {
            let gone = Err(gf_hosting::HostingError::NotFound);
            Some(Message::RequestsOf(id, Requests::Detailed(request, gone)))
        }
        _ => None,
    });
    failed.next().expect("the request was read")
}

pub(super) fn shots() -> Option<std::path::PathBuf> {
    std::env::var_os("GF_SHOT_DIR").map(Into::into)
}

#[tokio::test]
async fn the_tab_is_there_only_with_an_account_on_the_server() {
    let mut f = Fake::with_accounts(json!({}), &[]).await;
    assert!(f.tab().requests.link().is_none());
    assert!(!f.ui.shows("MERGE REQUESTS"));
    // Not over a window the user has gone on to meanwhile.
    let tab = f.tab().repo.clone();
    let open = f.ui.app.open_new_session(tab.cwd().to_owned());
    let _ = f.ui.finish(open).await;
    f.ui.app.requests_wanted = Some(tab.id());
    let server = (f.ui.app.git_logins.keys().next().cloned()).expect("asked about");
    let _ = f.ui.send(Message::GitLoginFound(server, None)).await;
    assert!(f.ui.app.dialog.is_none() && f.ui.app.requests_wanted.is_none());
    let cancel = crate::features::new_session::Message::Cancel;
    let _ = f.ui.send(Message::NewSession(cancel)).await;

    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert!(f.ui.shows("Log in to see this repository's pull or merge requests."));
    let _ = f.ui.send(Message::Dialog(dialog::Message::Cancel)).await;

    let account = Account {
        protocol: "http".into(),
        host: f.server.host().into(),
        username: "me".into(),
    };
    f.ui.app.settings.remember_account(account.clone());
    let _ = f.ui.app.accounts_changed(Some(&account));
    let link = f.tab().requests.link().expect("linked");
    assert_eq!(
        (link.remote.as_str(), link.project.as_str()),
        ("upstream", "octo/app")
    );
    assert!(
        f.asked().is_empty(),
        "nothing is asked before the view is opened"
    );

    // Logged out while it is open: back to the history.
    f.ui.app.tabs[0].code_view = diff_view::Role::Request;
    f.ui.app.settings.accounts.clear();
    let _ = f.ui.app.accounts_changed(None);
    assert_eq!(f.tab().code_view, diff_view::Role::Commit);
}

#[tokio::test]
async fn the_tab_is_opened_from_the_new_menu_and_closed_again() {
    let mut f = Fake::open(json!({})).await;
    assert!(!f.ui.shows("MERGE REQUESTS"), "not opened yet");
    // All but the last are installed.
    let agents = gf_agent::provider::ALL.iter().enumerate();
    f.ui.app.settings_page.agents = agents
        .map(|(i, provider)| crate::features::settings_view::AgentRow {
            provider,
            file: "settings".into(),
            found: i + 1 < gf_agent::provider::ALL.len(),
            hook: crate::features::settings_view::Probe::Known(
                gf_agent::install::HookState::Absent,
            ),
            after_install: None,
            line: gf_agent::status_line::LineState::Unavailable,
            additional_hook_file: None,
            messages: crate::features::settings_view::Probe::Known(
                gf_agent::register::ServerState::Absent,
            ),
        })
        .collect();
    let _ = f.ui.send(Message::NewMenu).await;
    assert!(f.ui.shows("merge requests"), "the service's word");
    if let Some(dir) = shots() {
        f.ui.shoot(&dir, "new-menu");
    }
    let _ = f.ui.click("merge requests").await;
    assert_eq!(f.tab().code_view, diff_view::Role::Request);
    assert!(f.ui.shows("Cache answers"));

    // Behind another tab it stays; its × closes it without showing it.
    let _ = f.ui.click("◆ HISTORY").await;
    assert!(f.ui.shows("MERGE REQUESTS"));
    let _ = f.ui.send(Message::CloseRequests).await;
    assert_eq!(f.tab().code_view, diff_view::Role::Commit);
    assert!(!f.ui.shows("MERGE REQUESTS"));

    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    let targets = f.ui.targets();
    let tab = targets.iter().find(|t| t.label.contains("MERGE REQUESTS"));
    let y = tab.expect("the tab").at.y;
    let on_strip = |label: &str| {
        let mut row = targets.iter().filter(|t| (t.at.y - y).abs() < 4.0);
        let found = row.find(|t| t.label == label);
        found.expect("on the strip").clone()
    };
    let (close, plus) = (on_strip("×"), on_strip("+"));
    if let Some(dir) = shots() {
        for theme in ["dark", "studio-dark", "studio-light"] {
            f.ui.app.set_theme(theme);
            let _ = f.ui.send(Message::NewMenu).await;
            f.ui.shoot(&dir, &format!("strip-{theme}"));
            f.ui.app.menu = None;
        }
        f.ui.app.set_theme("dark");
    }
    let _ = f.ui.click_at(&plus, iced::mouse::Button::Left).await;
    assert!(f.ui.app.menu.take().is_some(), "+ opens the menu");
    let _ = f.ui.click_at(&close, iced::mouse::Button::Left).await;
    assert_eq!(f.tab().code_view, diff_view::Role::Local, "the tab beside");
    assert!(!f.ui.shows("MERGE REQUESTS"));
}

#[tokio::test]
async fn a_login_git_has_is_enough() {
    let mut f = Fake::with_logins(json!({}), &[], &["me"]).await;
    let link = f.tab().requests.link().expect("linked");
    assert_eq!(link.accounts[0].username, "me");
    assert!(f.asked().is_empty(), "the server is not asked yet");
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert!(f.ui.shows("Cache answers"));
    assert!(
        f.ui.app.settings.accounts.is_empty(),
        "gf's own accounts stay as they were"
    );
}

#[tokio::test]
async fn a_login_made_outside_gf_is_found_when_asked_again() {
    let mut f = Fake::with_logins(json!({}), &[], &[]).await;
    assert!(f.tab().requests.link().is_none());
    let store = f.ui.app.paths.data_dir().join("credentials");
    let login = format!("http://me:tok@{}\n", f.server.host());
    std::fs::write(store, login).expect("credentials");
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert!(f.tab().requests.link().is_some());
}

#[tokio::test]
async fn a_request_is_read_section_by_section() {
    let mut f = Fake::open(json!({})).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert_eq!(f.tab().code_view, diff_view::Role::Request);
    assert_eq!(f.ui.app.pane(), Pane::Requests);
    assert!(f.ui.shows("Fix a typo"), "the list");

    f.press(Key::Down).await;
    assert!(f.ui.shows("ready to merge"));
    assert!(f.ui.shows("1 failed"), "{:#?}", f.asked());
    assert!(f.ui.shows("ann"), "reviewers");
    let dir = shots();
    if let Some(dir) = &dir {
        f.ui.shoot(dir, "overview");
    }

    f.press(Key::Char('2')).await;
    let source = f.tab().request_diff.source().cloned();
    assert_eq!(
        source,
        Some(diff_view::DiffSource::Request {
            label: "!7".into(),
            from: f.base.parse().expect("oid"),
            to: f.head.parse().expect("oid"),
        })
    );
    assert!(f.ui.shows("cache.rs"), "its files");
    assert!(f.ui.shows("FILES ("), "named as the request's own tab");
    assert!(f.ui.app.panes().contains(&Pane::Files));
    if let Some(dir) = &dir {
        f.ui.shoot(dir, "files");
    }

    f.press(Key::Char('3')).await;
    assert!(f.ui.shows("unit tests"));
    if let Some(dir) = &dir {
        f.ui.shoot(dir, "checks");
    }
    f.press(Key::Char('1')).await;
    if let Some(dir) = &dir {
        f.ui.shoot(dir, "conversation");
        f.ui.app.set_theme("modern-light");
        f.press(Key::Char('1')).await;
        f.ui.shoot(dir, "modern-overview");
        f.press(Key::Char('2')).await;
        f.ui.shoot(dir, "modern-files");
    }
    let asked = f.asked();
    assert!(
        asked.iter().any(|r| r.contains("/discussions")),
        "{asked:?}"
    );
    assert!(asked.iter().all(|r| r.starts_with("GET ")), "only reads");
}

#[tokio::test]
async fn checking_out_makes_the_branch_and_follows_it() {
    let mut f = Fake::picked(json!({})).await;
    f.serve_git();
    f.press(Key::Char('o')).await;
    let dialog = f.ui.app.dialog.as_ref().expect("asks first");
    assert_eq!(dialog.title, "Check out");
    assert_eq!(f.git(&["branch", "--list", "topic"]), "", "nothing yet");
    let _ = f.ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(f.git(&["branch", "--show-current"]), "topic");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), f.head);
    assert_eq!(f.git(&["config", "branch.topic.remote"]), "upstream");
    assert!(f.ui.app.sync.is_none(), "not left running");
}

#[tokio::test]
async fn a_fork_s_branch_gets_the_request_s_number() {
    // A fork's `main` must not touch the one here.
    let fork = json!({ "source_project_id": 99, "source_branch": "main" });
    let mut f = Fake::picked(fork).await;
    f.serve_git();
    f.press(Key::Char('o')).await;
    let _ = f.ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(
        f.git(&["branch", "--show-current"]),
        "mr/7",
        "{:?} {:?}",
        f.ui.flash(),
        f.ui.app.dialog
    );
    assert_eq!(f.git(&["rev-parse", "main"]), f.base, "main stays");
}

#[tokio::test]
async fn late_answers_about_another_request_are_dropped() {
    let mut f = Fake::picked(json!({})).await;
    let requests = &mut f.ui.app.tabs[0].requests;
    let eight = gf_hosting::model::ChangeNumber(8);
    let _ = requests.update(Requests::Pick(eight));
    // Before it is read there is nothing to bring, and that is said.
    let update = requests.update(Requests::CheckOut);
    assert!(matches!(
        update.output,
        Some(crate::features::change_requests::Output::NotRead)
    ));
    let gone = Err(gf_hosting::HostingError::NotFound);
    let _ = requests.update(Requests::Detailed(1, gone));
    assert!(f.ui.shows("loading…"), "not the old one's error");
}

#[tokio::test]
async fn several_accounts_are_asked_about_once() {
    let mut f = Fake::with_accounts(json!({}), &["me", "work"]).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    assert!(f.ui.shows("work"), "asks which");
    assert!(f.asked().is_empty());
    if let Some(dir) = shots() {
        f.ui.shoot(&dir, "accounts");
    }
    let second = f.tab().requests.link().expect("link").accounts[1].clone();
    let _ = f.ui.send(Message::Requests(Requests::UseAccount(1))).await;
    assert_eq!(f.tab().requests.link().expect("link").accounts, [second]);
    assert!(f.ui.shows("Cache answers"), "connected");
    assert_eq!(f.ui.app.state.project_accounts.len(), 1, "remembered");
}

#[tokio::test]
async fn a_refused_token_offers_a_new_one() {
    let mut f = Fake::open(json!({})).await;
    let _ = f.ui.send(Message::CodeView(diff_view::Role::Request)).await;
    let merged = format!("{P}{}", LIST.replace("opened", "merged"));
    f.server.on(
        "GET",
        &merged,
        401,
        json!({ "message": "401 Unauthorized" }),
    );
    let state = Requests::State(gf_hosting::model::ChangeState::Merged);
    let _ = f.ui.send(Message::Requests(state)).await;
    assert!(!f.ui.shows("Cache answers"), "not the old filter's rows");
    let _ = f.ui.click("[ update the token ]").await;
    assert!(f.ui.app.dialog.is_some(), "the login dialog");
}

#[tokio::test]
async fn links_in_a_description_open_web_pages_only() {
    let mut f = Fake::picked(json!({})).await;
    for url in ["file:///etc/passwd", "vscode://x", "/relative"] {
        let update = f.ui.app.tabs[0].requests.update(Requests::Link(url.into()));
        assert!(update.output.is_none(), "{url}");
    }
    let web = Requests::Link("https://example.com".into());
    assert!(f.ui.app.tabs[0].requests.update(web).output.is_some());
}

#[tokio::test]
async fn a_view_dropped_behind_another_tab_connects_when_its_tab_is_shown() {
    let mut f = Fake::open(json!({})).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    let other = super::ui_sweep::Fixture::new();
    let path = other.repo.path().to_path_buf();
    f.ui.others.push(other);
    let _ = f.ui.send(Message::Open(path)).await;
    let account = f.ui.app.settings.accounts[0].clone();
    let renewed = f.ui.app.accounts_changed(Some(&account));
    let _ = f.ui.finish(renewed).await;
    let _ = f.ui.send(Message::Tabs(tabs::Message::Select(0))).await;
    assert!(f.ui.shows("Fix a typo"), "the list is read again");

    // Closing the tab in front shows it too.
    let _ = f.ui.send(Message::Tabs(tabs::Message::Select(1))).await;
    let renewed = f.ui.app.accounts_changed(Some(&account));
    let _ = f.ui.finish(renewed).await;
    let _ = f.ui.send(Message::Tabs(tabs::Message::Close(1))).await;
    assert!(f.ui.shows("Fix a typo"));
}

#[tokio::test]
async fn a_failed_refresh_keeps_what_was_read_and_still_sees_a_push_after_it() {
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('2')).await;
    assert!(f.ui.shows("cache.rs"));
    let seven = format!("{P}/merge_requests/7");
    f.answer_next(&seven, 500, json!({ "message": "down" }))
        .await;
    assert!(f.ui.shows("cache.rs"), "the diff stays");
    assert!(f.ui.shows("[ try again ]"), "and the error is told");

    let repo = &f.ui.fixture.repo;
    repo.git(&["switch", "-q", "--detach", &f.head]);
    repo.write("later.rs", "fn later() {}\n");
    let newer = repo.commit_all("later");
    repo.git(&["switch", "-q", "main"]);
    let moved = request(7, "Cache answers", newer.trim(), &f.base);
    f.answer_next(&seven, 200, moved).await;
    assert!(f.ui.shows("later.rs"), "the new commit's files");
    assert!(!f.ui.shows("[ try again ]"));
}

#[tokio::test]
async fn a_failed_refresh_reads_again_what_it_made_late() {
    let mut f = Fake::open(json!({})).await;
    let rest = f.detailed().await;
    let files = f.ask(Requests::Section(Section::Files));
    assert!(f.ui.shows("fetching its commits…"));

    // Refreshed before any of it is here.
    let refresh = f.ask(Requests::Reload);
    for task in [rest, files] {
        for late in answers(task).await {
            let _ = f.ui.send(late).await;
        }
    }
    assert!(f.ui.shows("fetching its commits…"), "those came too late");

    let failed = failed_detail(refresh).await;
    // Only the request itself is read with its reviewers.
    let reads = f.times("/merge_requests/7/reviewers");
    let _ = f.ui.send(failed).await;
    assert!(f.ui.shows("cache.rs"), "the open section");
    assert!(f.ui.shows("1 comment"), "the conversation");
    assert!(f.ui.shows("1 failed"), "the checks");
    assert!(f.ui.shows("[ try again ]"), "and the error is told");
    assert_eq!(f.times("/merge_requests/7/reviewers"), reads, "not again");
    f.press(Key::Char('1')).await;
    assert!(!f.ui.shows("loading…"));
    f.press(Key::Char('3')).await;
    assert!(f.ui.shows("unit tests"));
}

#[tokio::test]
async fn a_failed_refresh_leaves_alone_what_was_asked_for_since() {
    let mut f = Fake::open(json!({})).await;
    drop(f.detailed().await);
    let refresh = f.ask(Requests::Reload);
    // Opened while the refresh is on its way.
    let threads = f.ask(Requests::Section(Section::Overview));
    let files = f.ask(Requests::Section(Section::Files));

    let failed = failed_detail(refresh).await;
    let again = f.ui.app.update(failed);
    let again = answers(again).await;
    assert!(
        matches!(
            again.as_slice(),
            [Message::RequestsOf(_, Requests::Checked(..))]
        ),
        "only what nobody asked for: {again:?}"
    );
    for task in [threads, files] {
        let _ = f.ui.finish(task).await;
    }
    assert!(f.ui.shows("cache.rs"));
    assert!(f.ui.shows("1 comment"));
}

#[tokio::test]
async fn a_request_that_was_never_read_only_tells_why() {
    let mut f = Fake::open(json!({})).await;
    let _ = f.ui.send(Message::Key(Shortcut::Requests)).await;
    let pick = f.ask(Requests::Pick(ChangeNumber(7)));
    drop(pick);
    let failed = failed_detail(f.ask(Requests::Reload)).await;
    let after = f.ui.app.update(failed);
    assert!(answers(after).await.is_empty(), "nothing to read more of");
    assert!(!f.ui.shows("loading…"));
    assert!(f.ui.shows("[ try again ]"));
    f.tell(Requests::Reload).await;
    assert!(f.ui.shows("1 comment"), "read after all");
}

#[tokio::test]
async fn an_answer_about_the_last_project_leaves_a_new_comment_alone() {
    let mut f = Fake::picked(json!({})).await;
    let notes = |project: &str| format!("/api/v4/projects/octo%2F{project}/merge_requests/7/notes");
    f.server.on("POST", &notes("app"), 201, "{}");
    f.server
        .on("POST", &notes("other"), 403, json!({ "message": "no" }));
    f.server.on("POST", &notes("other"), 201, "{}");
    let seven = request(7, "Another one", &f.head, &f.base);
    let other = P.replace("app", "other");
    f.server
        .on("GET", &format!("{other}{LIST}"), 200, json!([seven]));
    f.server
        .on("GET", &format!("{other}/merge_requests/7"), 200, &seven);
    let approvals = json!({ "approved_by": [], "approvals_required": 0 });
    for (part, answer) in [("approvals", approvals), ("reviewers", json!([]))] {
        let target = format!("{other}/merge_requests/7/{part}");
        f.server.on("GET", &target, 200, answer);
    }

    f.write(Draft::Comment, "old").await;
    let old = f.ask(Requests::Write(Write::Comment));
    let url = format!("http://{}/octo/other.git", f.server.host());
    f.git(&["remote", "set-url", "upstream", &url]);
    let id = f.tab().repo.id();
    let refresh = f.ui.app.request_refresh(id);
    let _ = f.ui.finish(refresh).await;
    let link = f.tab().requests.link().expect("linked");
    assert_eq!(link.project, "octo/other");
    f.tell(Requests::Pick(ChangeNumber(7))).await;
    f.write(Draft::Comment, "new").await;
    let new = f.ask(Requests::Write(Write::Comment));

    f.ui.settle();
    let _ = f.ui.finish(old).await;
    assert_eq!(f.ui.flash(), "", "nothing to say about this project");
    // Its own answer counts: refused, so the text is still there.
    let _ = f.ui.finish(new).await;
    assert!(f.ui.shows("could not send the comment"));
    f.tell(Requests::Write(Write::Comment)).await;
    assert!(f.ui.flash().contains("comment sent"), "{}", f.ui.flash());
    f.tell(Requests::Write(Write::Comment)).await;
    let sent: Vec<Value> = f.sent().into_iter().map(|(_, body)| body).collect();
    let body = |text: &str| json!({ "body": text });
    assert_eq!(sent, [body("old"), body("new"), body("new")]);
}

#[tokio::test]
async fn a_request_that_goes_into_another_branch_gets_another_diff() {
    let mut f = Fake::picked(json!({})).await;
    f.press(Key::Char('2')).await;
    // Its own first commit as the base: nothing is left to show.
    let mut moved = request(7, "Cache answers", &f.head, &f.head);
    moved["target_branch"] = json!("release");
    f.answer_next(&format!("{P}/merge_requests/7"), 200, moved)
        .await;
    let source = f.tab().request_diff.source().cloned();
    let Some(diff_view::DiffSource::Request { from, .. }) = source else {
        panic!("{source:?}");
    };
    assert_eq!(from.to_string(), f.head);
}

/// A fork's request checked out as `mr/7`, with a commit of the user's on
/// it, whose author then rewrote it. Returns the user's commit.
async fn diverged() -> (Fake, String) {
    let fork = json!({ "source_project_id": 99, "source_branch": "main" });
    let mut f = Fake::picked(fork).await;
    let repo = &f.ui.fixture.repo;
    repo.git(&["branch", "-q", "mr/7", &f.base]);
    repo.git(&["switch", "-q", "mr/7"]);
    repo.write("mine.rs", "fn mine() {}\n");
    let mine = repo.commit_all("mine").trim().to_owned();
    repo.git(&["switch", "-q", "main"]);
    let id = f.tab().repo.id();
    let refresh = f.ui.app.request_refresh(id);
    let _ = f.ui.finish(refresh).await;
    f.serve_git();
    (f, mine)
}

#[tokio::test]
async fn a_diverged_branch_is_switched_to_as_it_is_once_agreed() {
    let (mut f, mine) = diverged().await;
    f.press(Key::Char('o')).await;
    let dialog = f.ui.app.dialog.as_ref().expect("says so");
    assert_eq!(dialog.title, "Branch has diverged");
    assert_eq!(f.git(&["branch", "--show-current"]), "main", "not yet");
    let _ = f.ui.send(Message::Dialog(dialog::Message::Submit)).await;
    assert_eq!(f.git(&["branch", "--show-current"]), "mr/7");
    assert_eq!(f.git(&["rev-parse", "mr/7"]), mine);
}
