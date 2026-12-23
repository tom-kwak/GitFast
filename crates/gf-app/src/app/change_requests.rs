//! Connects a tab's pull / merge request view to the project its remote
//! points at, and does what the view asks for.
//!
//! The view is offered only where a login speaks for the project: an
//! account saved in gf, else the one git itself uses for the server.
//! Which service it is matters nowhere but in `hosting::PROVIDERS`.

use gf_core::model::{Branch, RefName, RepoId};
use gf_git::ops::credential;
use gf_git::{Brought, GitRunner, IncomingBranch};
use gf_hosting::http::Connection;
use gf_hosting::remote::{AccountChoice, HostAliases, RemoteProject, Transport};
use gf_hosting::{Account, HostingError};
use iced::Task;

use super::dialogs::{Confirm, Purpose};
use super::settings::LoginAsk;
use super::worktree_ops::WorktreeBranch;
use super::{AfterBring, App, Message, OpKind};
use crate::features::change_requests::{Bring, ConnectError, Link, Message as Requests, Output};
use crate::features::command_log::NoteKind;
use crate::features::diff_view::{DiffSource, Role};
use crate::hosting::PROVIDERS;
use crate::nav::Pane;

/// A server git may have a login for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitServer {
    pub protocol: String,
    pub host: String,
    /// The user the remote's URL names.
    pub user: Option<String>,
}

impl GitServer {
    fn of(project: &RemoteProject) -> Self {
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
                    vec![Account {
                        username: login.clone()?,
                        protocol: server.protocol,
                        host: server.host,
                    }]
                }
                AccountChoice::One(account) => vec![account.clone()],
                AccountChoice::Several(accounts) => {
                    let key = project_key(&project.host, &project.path);
                    let chosen = self.settings.project_accounts.get(&key);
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
        self.git_logins.insert(server.clone(), None);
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
        if user.is_none() {
            return Task::none();
        }
        self.git_logins.insert(server, user);
        self.relink_all()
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
            Some(tab) if tab.code_view == Role::Request => self.requests_shown(),
            _ => Task::none(),
        }
    }

    /// The active tab's view came to the front.
    pub(super) fn requests_shown(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        let id = tab.repo.id();
        let update = tab.requests.shown();
        self.requests_updated(id, update)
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
        // The tab to its left. A terminal in front stays there.
        tab.code_view = Role::Local;
        if !tab.terminal.tab_selected() {
            self.focus_pane(Pane::Changes);
        }
        Task::none()
    }

    /// Opens the view (`+`, ⌘⇧P, `:requests`), or says why there is none.
    pub(super) fn show_requests(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab_mut() else {
            return Task::none();
        };
        tab.requests_open = true;
        if tab.requests.link().is_none() {
            self.flash(
                NoteKind::Info,
                "no pull or merge requests here: log in to this repository's server in Settings (⌘,)",
            );
            // Git may have got a login since: the tab then appears.
            self.git_logins.retain(|_, user| user.is_some());
            return self.relink_all();
        }
        self.focus_pane(Pane::Requests);
        self.update(Message::CodeView(Role::Request))
    }

    pub(super) fn on_requests(&mut self, id: RepoId, m: Requests) -> Task<Message> {
        match m {
            Requests::Pick(_) | Requests::Menu(_) => self.focus_pane(Pane::Requests),
            _ => {}
        }
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        let update = tab.requests.update(m);
        self.requests_updated(id, update)
    }

    fn requests_updated(
        &mut self,
        id: RepoId,
        update: crate::feature::Update<Requests, Output>,
    ) -> Task<Message> {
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
                    return Task::none();
                }
                super::ops::load_diff(tab, source)
            }
            Output::CheckOut(bring) => self.check_out_request(bring),
            Output::NewWorktree(bring) => self.request_worktree(bring),
            Output::NotRead => {
                self.flash(NoteKind::Info, "not loaded yet: try again in a moment");
                Task::none()
            }
            Output::Open(url) => self.open_url(&url),
            Output::Copy(url) => self.copy_text(url, "link"),
            Output::Menu(menu) => self.open_menu(menu.map(Message::Requests)),
            Output::UseAccount(account) => {
                let link = self
                    .tab_mut(id)
                    .and_then(|tab| tab.requests.link().cloned());
                let Some(link) = link else {
                    return Task::none();
                };
                let key = project_key(&link.host, &link.project);
                self.settings.project_accounts.insert(key, account.username);
                self.save_settings();
                self.relink_requests(&id)
            }
            Output::LogIn(account) => self.login_dialog(LoginAsk {
                server: Some(format!("{}://{}", account.protocol, account.host)),
                user: Some(account.username.clone()),
                updating: Some(account),
                ..LoginAsk::default()
            }),
        }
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
        let then = AfterBring::CheckOut { head: bring.head };
        self.fetch_request(&bring.label, bring.incoming, then)
    }

    /// Fetches the branch of the request `label` names, then goes on with
    /// `then`.
    pub(super) fn fetch_request(
        &mut self,
        label: &str,
        incoming: IncomingBranch,
        then: AfterBring,
    ) -> Task<Message> {
        let kind = move |branch, brought| OpKind::BringRequest {
            branch,
            then,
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
        then: AfterBring,
        brought: Brought,
    ) -> Task<Message> {
        if brought == Brought::Ready {
            return self.use_request(&branch, then);
        }
        let (question, label) = match &then {
            AfterBring::CheckOut { .. } => ("Switch to it as it is?", "Switch"),
            AfterBring::Worktree { .. } => ("Add the worktree with it as it is?", "Add"),
        };
        let body = vec![
            format!("{branch} here and the one on the server have diverged."),
            "Each has commits the other lacks, so yours was left as it was.".into(),
            question.into(),
        ];
        self.confirm(
            Confirm::change(
                "request-diverged",
                "Branch has diverged",
                body,
                label,
                Purpose::UseRequest(branch, then),
            )
            .always(),
        )
    }

    /// Switches to a request's branch, or adds its worktree.
    pub(super) fn use_request(&mut self, branch: &str, then: AfterBring) -> Task<Message> {
        match then {
            AfterBring::CheckOut { head } => self.checkout(Branch {
                name: RefName::local_branch(branch),
                target: head,
                upstream: None,
                is_head: false,
            }),
            AfterBring::Worktree { path, base, open } => self.add_worktree(
                path,
                branch.to_owned(),
                WorktreeBranch::Existing,
                base,
                open,
            ),
        }
    }

    fn request_worktree(&mut self, bring: Bring) -> Task<Message> {
        let holder = self
            .active_tab()
            .and_then(|tab| tab.snapshot.as_ref())
            .and_then(|snap| {
                let held = |w: &&gf_git::Worktree| {
                    !w.bare && !w.prunable && w.branch.as_ref() == Some(&bring.incoming.branch)
                };
                snap.worktrees.iter().find(held).map(|w| w.path.clone())
            });
        match holder {
            Some(path) => self.ask_worktree_tab(&bring.incoming.branch, path),
            None => self.new_worktree_dialog(None, Some(bring)),
        }
    }
}

/// How `Settings::project_accounts` names a project.
fn project_key(host: &str, path: &str) -> String {
    format!("{host}/{path}")
}
