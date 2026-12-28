//! Connects a tab's pull / merge request view to the project its remote
//! points at, and does what the view asks for.
//!
//! The view is offered only where a login speaks for the project: an
//! account saved in gf, else the one git itself uses for the server.
//! Which service it is matters nowhere but in `hosting::PROVIDERS`.

use gf_core::model::{Branch, DiffLine, LineKind, Oid, RefKind, RefName, RepoId};
use gf_git::ops::credential;
use gf_git::{Brought, GitRunner};
use gf_hosting::http::Connection;
use gf_hosting::model::{Anchor, ChangeNumber, DiffLine as HostLine, WebTarget};
use gf_hosting::remote::{AccountChoice, HostAliases, RemoteProject, Transport};
use gf_hosting::{Account, HostingError};
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::settings::LoginAsk;
use super::{App, Message, OpKind};
use crate::app_state::ProjectKey;
use crate::features::change_requests;
use crate::features::change_requests::{
    Bring, ConnectError, Link, Message as Requests, Output, Question, Write, Written,
};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::{DiffSource, LineSpan, Role};
use crate::hosting::PROVIDERS;
use crate::nav::Pane;
use crate::widgets::pointer::Field;

/// A server git may have a login for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitServer {
    pub protocol: String,
    pub host: String,
    /// The user the remote's URL names.
    pub user: Option<String>,
}

/// What git's credential helper said about a [`GitServer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitLogin {
    Asking,
    Missing,
    User(String),
}

impl GitServer {
    pub(super) fn of(project: &RemoteProject) -> Self {
        let protocol = match project.transport {
            Transport::Http => "http",
            // An SSH remote's website is taken to be on HTTPS.
            Transport::Https | Transport::Ssh => "https",
        };
        Self {
            protocol: protocol.into(),
            host: project.host.clone(),
            user: project.user.clone(),
        }
    }

    /// Who git logs in as there. Never prompts.
    async fn login(&self, runner: &GitRunner) -> gf_core::Result<Option<String>> {
        let Self {
            protocol,
            host,
            user,
        } = self;
        match user {
            Some(user) => {
                let login = credential::saved_login(runner, protocol, host, user).await?;
                Ok(login.map(|login| login.username))
            }
            None => credential::default_user(runner, protocol, host).await,
        }
    }
}

impl App {
    /// The project the remotes of tab `id` point at, with who can ask for
    /// it. `upstream` first: a fork's requests are made there. Servers git
    /// has yet to be asked about are added to `unasked`.
    fn request_link(&self, id: &RepoId, unasked: &mut Vec<GitServer>) -> Option<Link> {
        let snap = self
            .tabs
            .iter()
            .find(|tab| tab.repo.id() == *id)?
            .snapshot
            .as_ref()?;
        let mut remotes: Vec<_> = snap.remotes.iter().collect();
        remotes.sort_by_key(|remote| match remote.name.as_str() {
            "upstream" => 0,
            "origin" => 1,
            _ => 2,
        });
        remotes.into_iter().find_map(|remote| {
            let project = RemoteProject::parse(&remote.fetch_url, &HostAliases::new())?;
            let accounts: Vec<Account> = match project.choose_account(&self.settings.accounts) {
                AccountChoice::Missing => {
                    let server = GitServer::of(&project);
                    let kind = PROVIDERS.for_host(&self.settings.services, &server.host);
                    PROVIDERS.terms(kind)?;
                    let Some(login) = self.git_logins.get(&server) else {
                        if !unasked.contains(&server) {
                            unasked.push(server);
                        }
                        return None;
                    };
                    let GitLogin::User(username) = login else {
                        return None;
                    };
                    vec![Account {
                        username: username.clone(),
                        protocol: server.protocol,
                        host: server.host,
                    }]
                }
                AccountChoice::One(account) => vec![account.clone()],
                AccountChoice::Several(accounts) => {
                    let key = project_key(&project.host, &project.path);
                    let chosen = self.state.project_accounts.get(&key);
                    match accounts.iter().find(|a| Some(&a.username) == chosen) {
                        Some(account) => vec![(*account).clone()],
                        None => accounts.into_iter().cloned().collect(),
                    }
                }
            };
            let kind = PROVIDERS.for_host(&self.settings.services, &accounts.first()?.host);
            Some(Link {
                remote: remote.name.clone(),
                terms: PROVIDERS.terms(kind)?,
                host: project.host,
                project: project.path,
                accounts,
            })
        })
    }

    /// Looks again at what tab `id`'s remotes point at (they, or the saved
    /// accounts, may have changed).
    pub(super) fn relink_requests(&mut self, id: &RepoId) -> Task<Message> {
        let mut unasked = Vec::new();
        let link = self.request_link(id, &mut unasked);
        let asked = Task::batch(unasked.into_iter().map(|server| self.ask_git_login(server)));
        Task::batch([asked, self.set_request_link(id, link)])
    }

    /// Asks git's credential helper, once a session for each server.
    fn ask_git_login(&mut self, server: GitServer) -> Task<Message> {
        self.git_logins.insert(server.clone(), GitLogin::Asking);
        let runner = self.runner.clone();
        Task::future(async move {
            let user = server.login(&runner).await.unwrap_or_else(|error| {
                tracing::debug!(%error, host = %server.host, "no login from git");
                None
            });
            Message::GitLoginFound(server, user)
        })
    }

    pub(super) fn git_login_found(
        &mut self,
        server: GitServer,
        user: Option<String>,
    ) -> Task<Message> {
        let Some(user) = user else {
            self.git_logins.insert(server, GitLogin::Missing);
            return self.go_on_to_requests();
        };
        self.git_logins.insert(server, GitLogin::User(user));
        let relinked = self.relink_all();
        Task::batch([relinked, self.go_on_to_requests()])
    }

    /// The servers of tab `id`'s remotes, those whose service has requests
    /// gf can read, and the others.
    fn request_servers(&self, id: &RepoId) -> (Vec<GitServer>, Vec<GitServer>) {
        let tab = self.tabs.iter().find(|tab| tab.repo.id() == *id);
        let remotes = tab
            .and_then(|tab| tab.snapshot.as_ref())
            .map_or(&[][..], |snap| snap.remotes.as_slice());
        remotes
            .iter()
            .filter_map(|r| RemoteProject::parse(&r.fetch_url, &HostAliases::new()))
            .map(|project| GitServer::of(&project))
            .partition(|server| {
                let kind = PROVIDERS.for_host(&self.settings.services, &server.host);
                PROVIDERS.terms(kind).is_some()
            })
    }

    /// The view was asked for where no login was known: shows it once git
    /// told one, and asks the user once git has none for any server.
    fn go_on_to_requests(&mut self) -> Task<Message> {
        let Some(id) = self.requests_wanted else {
            return Task::none();
        };
        let tab = self.active_tab().filter(|tab| tab.repo.id() == id);
        let Some(linked) = tab.map(|tab| tab.requests.link().is_some()) else {
            // The user went on to something else.
            self.requests_wanted = None;
            return Task::none();
        };
        let asking = |server: &GitServer| self.git_logins.get(server) == Some(&GitLogin::Asking);
        if !linked && self.request_servers(&id).0.iter().any(asking) {
            return Task::none();
        }
        self.requests_wanted = None;
        if self.dialog.is_some() || self.settings_open || self.new_session.is_some() {
            return Task::none();
        }
        if linked {
            return self.show_requests();
        }
        self.login_dialog(LoginAsk {
            reason: Some("Log in to see this repository's pull or merge requests.".into()),
            ..LoginAsk::default()
        })
    }

    fn relink_all(&mut self) -> Task<Message> {
        let ids: Vec<RepoId> = self.tabs.iter().map(|tab| tab.repo.id()).collect();
        Task::batch(ids.iter().map(|id| self.relink_requests(id)))
    }

    fn set_request_link(&mut self, id: &RepoId, link: Option<Link>) -> Task<Message> {
        let active = self.active_tab().is_some_and(|tab| tab.repo.id() == *id);
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.repo.id() == *id) else {
            return Task::none();
        };
        if !tab.requests.set_link(link) {
            return Task::none();
        }
        tab.request_diff.close();
        if tab.code_view != Role::Request {
            return Task::none();
        }
        if tab.requests.link().is_none() {
            tab.code_view = Role::Commit;
            return Task::none();
        }
        if active {
            self.requests_shown()
        } else {
            Task::none()
        }
    }

    /// The saved accounts changed: every tab looks again. The account whose
    /// token is new connects anew.
    pub(super) fn accounts_changed(&mut self, renewed: Option<&Account>) -> Task<Message> {
        for tab in &mut self.tabs {
            let uses = |link: &Link| link.accounts.iter().any(|a| Some(a) == renewed);
            if tab.requests.link().is_some_and(uses) {
                tab.requests.disconnect();
                tab.request_diff.close();
            }
        }
        let relinked = self.relink_all();
        Task::batch([relinked, self.tab_requests_shown()])
    }

    /// Another tab came to the front (or its connection was dropped): its
    /// view, when open there, connects or reads an old list again.
    pub(super) fn tab_requests_shown(&mut self) -> Task<Message> {
        match self.active_tab() {
            Some(tab) if tab.git_view() == Some(Role::Request) => self.requests_shown(),
            _ => Task::none(),
        }
    }

    /// The active tab's view came to the front.
    pub(super) fn requests_shown(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let id = tab.repo.id();
        let scroll = Task::batch([
            tab.request_diff.restore_scroll(),
            tab.requests
                .restore_scroll()
                .map(move |m| Message::RequestsOf(id, m)),
        ]);
        let update = tab.requests.shown();
        Task::batch([scroll, self.requests_updated(id, update)])
    }

    /// Closes the view's tab. What it read stays, for when it is opened
    /// again.
    pub(super) fn close_requests(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.requests_open = false;
        if tab.code_view != Role::Request {
            return Task::none();
        }
        // Working Tree takes its place. A tab in front stays there.
        tab.code_view = Role::Local;
        if tab.git_view().is_some() {
            self.focus_pane(Pane::Changes);
        }
        self.show_first_change()
    }

    /// Opens the view (`+`, ⌘⇧P, `:requests`), or says why there is none.
    pub(super) fn show_requests(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.requests_open = true;
        if tab.requests.link().is_none() {
            let id = tab.repo.id();
            let (known, others) = self.request_servers(&id);
            if known.is_empty() {
                // A login would not bring them.
                let why = match others.first() {
                    None => "no pull or merge requests here: this repository has no remote on a \
                             server"
                        .to_owned(),
                    Some(GitServer { host, .. }) => format!(
                        "no pull or merge requests from {host}: gf reads GitHub and GitLab. If it \
                         is one of them, log in to it in Settings and choose its service"
                    ),
                };
                self.flash(NoteKind::Info, why);
                return Task::none();
            }
            // Git may have got a login since.
            self.git_logins
                .retain(|_, login| *login != GitLogin::Missing);
            let relink = self.relink_requests(&id);
            self.requests_wanted = Some(id);
            return Task::batch([relink, self.go_on_to_requests()]);
        }
        self.focus_pane(Pane::Requests);
        self.update(Message::CodeView(Role::Request))
    }

    /// What Esc closes in the view, when the keys are its own: it is on
    /// screen and `field` is none or one of its boxes.
    pub(super) fn escape_request(&self, field: &Field) -> Option<Requests> {
        let tab = self.active_tab()?;
        if tab.git_view() != Some(Role::Request) {
            return None;
        }
        let ours = match field {
            Field::None => {
                let selected = self.focus == Pane::Diff && tab.request_diff.has_selection();
                !selected
                    && matches!(
                        self.focus,
                        Pane::Requests | Pane::Request | Pane::Files | Pane::Diff
                    )
            }
            Field::Unnamed => false,
            Field::Named(_) => change_requests::BOXES.iter().any(|id| field.is(id)),
        };
        ours.then(|| tab.requests.escape()).flatten()
    }

    pub(super) fn on_requests(&mut self, id: RepoId, m: Requests) -> Task<Message> {
        match m {
            Requests::Pick(_) | Requests::Menu(_) => self.focus_pane(Pane::Requests),
            _ => {}
        }
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let was_in_files = tab.requests.in_files();
        let section = matches!(m, Requests::Section(_));
        let update = tab.requests.update(m);
        let scroll = if section && !was_in_files && tab.requests.in_files() {
            tab.request_diff.restore_scroll()
        } else {
            Task::none()
        };
        Task::batch([scroll, self.requests_updated(id, update)])
    }

    /// The diff of a request is loaded: its comments get their code.
    pub(super) fn request_diff_ready(&mut self, id: RepoId) -> Task<Message> {
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let Some((from, to, diff)) = tab.request_diff.request_diff() else {
            return Task::none();
        };
        let update = tab.requests.diffed(&from, &to, diff);
        self.requests_updated(id, update)
    }

    fn requests_updated(
        &mut self,
        id: RepoId,
        update: crate::feature::Update<Requests, Output>,
    ) -> Task<Message> {
        if let Some(tab) = self.tab_mut(id)
            && let Some(notes) = tab.requests.take_notes()
        {
            tab.request_diff.set_notes(notes);
        }
        let of = id;
        let task = update.task.map(move |m| Message::RequestsOf(of, m));
        match update.output {
            Some(output) => Task::batch([task, self.on_requests_output(id, output)]),
            None => task,
        }
    }

    fn on_requests_output(&mut self, id: RepoId, output: Output) -> Task<Message> {
        match output {
            Output::Connect(request) => self.connect_requests(id, request),
            Output::Fetch(request, incoming) => {
                let Some(tab) = self.tab_mut(id) else {
                    return Task::none();
                };
                let repo = tab.repo.clone();
                Task::perform(
                    async move {
                        let range = repo.incoming_range(&incoming).await;
                        range.map_err(|error| error.to_string())
                    },
                    move |range| Message::RequestsOf(id, Requests::Ranged(request, range)),
                )
            }
            Output::ShowDiff { label, from, to } => {
                let Some(tab) = self.tab_mut(id) else {
                    return Task::none();
                };
                let source = DiffSource::Request { label, from, to };
                if tab.request_diff.is_current(&source) {
                    return self.request_diff_ready(id);
                }
                super::ops::load_diff(tab, source)
            }
            Output::ShowLine(key) => {
                let tokens = self.tokens.clone();
                let Some(tab) = self.tab_mut(id) else {
                    return Task::none();
                };
                let role = Role::Request;
                let go = tab
                    .request_diff
                    .go_to_note(key, &tokens)
                    .map(move |done| Message::DiffFinished(id, role, done));
                Task::batch([go, self.reveal_picked_file(id, role)])
            }
            Output::CheckOut(bring) => {
                // Asked before the request was read, it comes late: the
                // folder of a tab now in front is not the one meant.
                if self.active_tab().is_none_or(|tab| tab.repo.id() != id) {
                    return Task::none();
                }
                self.check_out_request(bring)
            }
            Output::NotRead => {
                self.flash(NoteKind::Info, "reading it first…");
                Task::none()
            }
            Output::Copy(text) => self.copy_text(text, "text"),
            Output::Open(url) => self.open_url(&url),
            Output::Menu(menu) => {
                // A job's comes from the server: another tab may be in
                // front by now.
                if self.active_tab().is_none_or(|tab| tab.repo.id() != id) {
                    return Task::none();
                }
                self.open_menu(menu.map(move |m| Message::RequestsOf(id, m)))
            }
            Output::UseAccount(account) => {
                let link = self
                    .tab_mut(id)
                    .and_then(|tab| tab.requests.link().cloned());
                let Some(link) = link else {
                    return Task::none();
                };
                let key = project_key(&link.host, &link.project);
                self.state.use_account(key, account.username);
                self.relink_requests(&id)
            }
            Output::LogIn(account) => self.login_dialog(LoginAsk {
                server: Some(format!("{}://{}", account.protocol, account.host)),
                user: Some(account.username.clone()),
                updating: Some(account),
                ..LoginAsk::default()
            }),
            Output::Ask(question) => self.ask_request_write(id, *question),
            Output::Refused(why) => {
                self.flash(NoteKind::Error, why);
                Task::none()
            }
            Output::Wrote(written) => {
                self.request_written(*written);
                Task::none()
            }
            Output::OpenNew => self.open_new_request(id),
        }
    }

    fn ask_request_write(&mut self, repo: RepoId, question: Question) -> Task<Message> {
        let Question {
            title,
            body,
            label,
            deletes,
            fields,
            number,
            write,
        } = question;
        let purpose = Purpose::WriteRequest {
            repo,
            number,
            write: Box::new(write),
            keys: fields.iter().map(|(key, ..)| key.clone()).collect(),
        };
        let mut confirm = if deletes {
            Confirm::delete(title, body, label, purpose)
        } else {
            Confirm::change("request-write", title, body, label, purpose).always()
        };
        for (_, label, placeholder) in fields {
            confirm = confirm.field(label, String::new(), placeholder);
        }
        self.confirm(confirm)
    }

    /// The user agreed. `inputs` are the values typed for the action.
    pub(super) fn write_request(
        &mut self,
        repo: RepoId,
        number: ChangeNumber,
        mut write: Write,
        values: impl Iterator<Item = (String, String)>,
    ) -> Task<Message> {
        if let Write::Action { inputs, .. } = &mut write {
            inputs.extend(values);
        }
        self.on_requests(repo, Requests::Agreed(number, write))
    }

    /// Says what the server did, and which parts of it failed.
    fn request_written(&mut self, written: Written) {
        let Written { note, problems, .. } = written;
        if problems.is_empty() {
            self.flash(NoteKind::Info, format!("✓ {note}"));
            return;
        }
        let failed: Vec<String> = problems
            .iter()
            .map(|problem| format!("could not {}: {}", problem.what, problem.error))
            .collect();
        self.flash(
            NoteKind::Error,
            format!("{note}, but {}", failed.join("; ")),
        );
        self.log
            .note(NoteKind::Error, format!("{note}, with problems"), failed);
    }

    /// Opens the service's page for a new request.
    fn open_new_request(&mut self, id: RepoId) -> Task<Message> {
        match self.new_request_page(id) {
            Ok((url, unpushed)) => {
                if unpushed > 0 {
                    let s = if unpushed == 1 { "" } else { "s" };
                    let note = format!("{unpushed} commit{s} of this branch not pushed yet");
                    self.flash(NoteKind::Info, note);
                }
                self.open_url(&url)
            }
            Err(why) => {
                self.flash(NoteKind::Error, why);
                Task::none()
            }
        }
    }

    /// The page for a new request from the checked-out branch, and how many
    /// commits the server lacks. It is the page of the project the branch
    /// is in: a fork's offers the project it came from.
    pub(super) fn new_request_page(&self, id: RepoId) -> Result<(String, u32), String> {
        let tab = self.tabs.iter().find(|tab| tab.repo.id() == id);
        let (link, snap) = tab
            .and_then(|tab| tab.requests.link().zip(tab.snapshot.as_ref()))
            .ok_or("the repository is still loading")?;
        let branch = snap
            .branches
            .iter()
            .find(|b| b.is_head)
            .ok_or("check out a branch first: the request is made from it")?;
        let remotes: Vec<&str> = snap.remotes.iter().map(|r| r.name.as_str()).collect();
        let (remote, head) = published(branch, &snap.branches, &remotes, &self.default_remote())
            .ok_or_else(|| {
                let local = branch.name.short();
                format!("push {local} first: the server does not have it yet")
            })?;
        let path = snap
            .remotes
            .iter()
            .find(|r| r.name == remote)
            .and_then(|r| RemoteProject::parse(r.effective_push_url(), &HostAliases::new()))
            .filter(|project| project.host == link.host)
            .map_or_else(|| link.project.clone(), |project| project.path);
        // The website's address is the account's: an SSH remote does not tell
        // its port.
        let account = link.accounts.first();
        let host = account.map_or(&link.host, |account| &account.host);
        // Only names a page: nothing is asked, so no token is needed.
        let connection = Connection {
            client: self.hosting_api.requests().map_err(|e| e.to_string())?,
            protocol: account.map_or("https", |a| &a.protocol).to_owned(),
            host: host.clone(),
            token: String::new(),
        };
        let kind = PROVIDERS.for_host(&self.settings.services, host);
        let project = PROVIDERS
            .project(kind, connection, &path)
            .map_err(|e| e.to_string())?;
        let page = project.web_url(&WebTarget::NewChange { head, base: None });
        let unpushed = branch.upstream.as_ref().map_or(0, |up| up.ahead);
        Ok((page, unpushed))
    }

    fn connect_requests(&mut self, id: RepoId, request: u64) -> Task<Message> {
        let client = self.hosting_api.requests();
        let runner = self.runner.clone();
        let services = self.settings.services.clone();
        let link = self
            .tab_mut(id)
            .and_then(|tab| tab.requests.link().cloned());
        let Some((project, account)) =
            link.and_then(|link| Some((link.project, link.accounts.into_iter().next()?)))
        else {
            return Task::none();
        };
        let open = async move {
            let unavailable = |why: String| ConnectError::Failed(HostingError::Unavailable(why));
            let client = client.map_err(ConnectError::Failed)?;
            let Account {
                protocol,
                host,
                username,
            } = account;
            let login = credential::saved_login(&runner, &protocol, &host, &username)
                .await
                .map_err(|error| unavailable(error.to_string()))?
                .ok_or(ConnectError::NoToken)?;
            let kind = PROVIDERS.for_host(&services, &host);
            let connection = Connection {
                client,
                protocol,
                host,
                token: login.token,
            };
            PROVIDERS
                .project(kind, connection, &project)
                .map_err(ConnectError::Failed)
        };
        Task::perform(open, move |result| {
            Message::RequestsOf(id, Requests::Connected(request, result))
        })
    }

    /// Switches to the request's branch. One that is not here yet is
    /// created, which is asked first.
    fn check_out_request(&mut self, bring: Bring) -> Task<Message> {
        let Some(snap) = self.active_tab().and_then(|tab| tab.snapshot.clone()) else {
            return Task::none();
        };
        let branch = &bring.incoming.branch;
        if snap.status.head.branch.as_ref() == Some(branch) {
            self.flash(NoteKind::Info, format!("already on {branch}"));
            return Task::none();
        }
        let local = RefName::local_branch(branch);
        let here = snap.branches.iter().find(|b| b.name == local).cloned();
        // A branch of the project's own is switched to as any other. So is
        // one another worktree has: that offers to go there.
        if let Some(here) = here.as_ref()
            && (bring.incoming.source == local.as_str() || snap.worktree_holding(here).is_some())
        {
            return self.checkout(here.clone());
        }
        let body = vec![
            format!("Fetch {} into a new local branch {branch}?", bring.label),
            "This folder then switches to it.".into(),
        ];
        self.confirm(
            Confirm::change(
                "request-checkout",
                "Check out",
                body,
                "Check out",
                Purpose::CheckOutRequest(bring),
            )
            .skip_if(here.is_some()),
        )
    }

    /// Fetches the branch; [`Self::request_brought`] then switches to it.
    pub(super) fn bring_request(&mut self, bring: Bring) -> Task<Message> {
        let Bring {
            label,
            incoming,
            head,
        } = bring;
        let kind = move |branch, brought| OpKind::BringRequest {
            branch,
            head,
            brought,
        };
        self.sync_op_telling(
            format!("fetch {label}"),
            kind.clone()(incoming.branch.clone(), Brought::Ready),
            move |repo, opts| async move {
                let brought = repo.bring_branch(&incoming, opts).await?;
                Ok(kind(incoming.branch, brought))
            },
        )
    }

    /// The branch is here. One that went another way than the server's is
    /// used only after saying so.
    pub(super) fn request_brought(
        &mut self,
        branch: String,
        head: Oid,
        brought: Brought,
    ) -> Task<Message> {
        if brought == Brought::Ready {
            return self.use_request(&branch, head);
        }
        let body = vec![
            format!("{branch} here and the one on the server have diverged."),
            "Each has commits the other lacks, so yours was left as it was.".into(),
            "Switch to it as it is?".into(),
        ];
        self.confirm(
            Confirm::change(
                "request-diverged",
                "Branch has diverged",
                body,
                "Switch",
                Purpose::UseRequest(branch, head),
            )
            .always(),
        )
    }

    /// Switches to a request's branch.
    pub(super) fn use_request(&mut self, branch: &str, head: Oid) -> Task<Message> {
        self.checkout(Branch {
            name: RefName::local_branch(branch),
            target: head,
            upstream: None,
            is_head: false,
        })
    }
}

/// How [`AppState::project_accounts`](crate::app_state::AppState) names a
/// project.
fn project_key(host: &str, path: &str) -> ProjectKey {
    ProjectKey {
        host: host.to_owned(),
        path: path.to_owned(),
    }
}

/// The remote that has `branch`, and its name there; `None` when it was
/// not pushed.
fn published(
    branch: &Branch,
    all: &[Branch],
    remotes: &[&str],
    default_remote: &str,
) -> Option<(String, String)> {
    let local = branch.name.short();
    let upstream = branch
        .upstream
        .as_ref()
        .filter(|up| up.name.kind() == RefKind::RemoteBranch && !up.gone);
    // Remote names may contain `/`: match the configured ones.
    let followed = upstream.and_then(|up| {
        let split = |remote: &&str| {
            let name = up.name.short().strip_prefix(remote)?.strip_prefix('/')?;
            Some(((*remote).to_owned(), name.to_owned()))
        };
        let found = remotes.iter().filter_map(split);
        found.max_by_key(|(remote, _)| remote.len())
    });
    let remote = match followed {
        Some((remote, name)) => {
            // `git switch -c topic origin/main` follows what it started
            // from: that is not where the branch is published.
            let started_from = name != local
                && (matches!(name.as_str(), "main" | "master" | "develop")
                    || all.iter().any(|b| b.name == RefName::local_branch(&name)));
            if !started_from {
                return Some((remote, name));
            }
            remote
        }
        None => default_remote.to_owned(),
    };
    let there = format!("{remote}/{local}");
    all.iter()
        .any(|b| b.name.kind() == RefKind::RemoteBranch && b.name.short() == there)
        .then(|| (remote, local.to_owned()))
}

/// The lines selected in the diff, as the server is told of them.
pub(super) fn anchor(span: &LineSpan) -> Anchor {
    let line = |line: DiffLine| {
        let (old, new) = (line.old_lineno(), line.new_lineno());
        match line.kind {
            LineKind::Added => HostLine::Added {
                new: new.unwrap_or_default(),
            },
            LineKind::Removed => HostLine::Removed {
                old: old.unwrap_or_default(),
            },
            LineKind::Context => HostLine::Context {
                old: old.unwrap_or_default(),
                new: new.unwrap_or_default(),
            },
        }
    };
    // Servers name files with `/`, whatever this system does.
    let path = |path: &std::path::Path| {
        let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
        parts.join("/")
    };
    let (first, last) = (line(span.first), line(span.last));
    Anchor {
        old_path: path(&span.old_path),
        new_path: path(&span.new_path),
        start: (first != last).then_some(first),
        line: last,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_core::model::Upstream;

    fn branch(name: &str, id: char, upstream: Option<(&str, u32)>) -> Branch {
        Branch {
            name: RefName::new(name),
            target: id.to_string().repeat(40).parse().expect("oid"),
            upstream: upstream.map(|(name, ahead)| Upstream {
                name: RefName::new(name),
                ahead,
                behind: 0,
                gone: false,
            }),
            is_head: false,
        }
    }

    #[test]
    fn a_new_request_is_made_from_where_the_branch_was_pushed() {
        let ask = |b: &Branch, all: &[Branch]| {
            let found = published(b, all, &["origin", "team/fork"], "origin");
            found.map(|(remote, name)| format!("{remote} {name}"))
        };
        let topic = |upstream| branch("refs/heads/topic", 'a', upstream);
        let own = topic(Some(("refs/remotes/origin/topic", 0)));
        assert_eq!(ask(&own, &[]).as_deref(), Some("origin topic"));
        let other = topic(Some(("refs/remotes/team/fork/other", 2)));
        assert_eq!(ask(&other, &[]).as_deref(), Some("team/fork other"));
        // It follows the branch it started from.
        let started = topic(Some(("refs/remotes/origin/main", 1)));
        assert_eq!(ask(&started, &[]), None);
        let there = [branch("refs/remotes/origin/topic", 'a', None)];
        assert_eq!(ask(&started, &there).as_deref(), Some("origin topic"));
        assert_eq!(ask(&topic(None), &there).as_deref(), Some("origin topic"));
        assert_eq!(ask(&topic(None), &[]), None);
    }
}
