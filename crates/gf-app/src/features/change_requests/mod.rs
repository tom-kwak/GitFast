//! Pull requests and merge requests of the project the repository is a
//! clone of: a list on the left, the picked one on the right.
//!
//! ```text
//! ┌ PULL REQUESTS ───── ⟳ ┐ ┌ #12 Add a cache ───────────────────┐
//! │ Open  Merged  Closed   │ │ open · octo · topic → main · 2h    │
//! │ All   Mine    To review│ │ Check out  New worktree  Browser   │
//! │ #12 Add a cache        │ │ Overview  Files  Checks  Discussion│
//! │     octo · topic · 2h  │ │ …                                  │
//! └────────────────────────┘ └────────────────────────────────────┘
//! ```
//!
//! The view says what the service says ([`Terms`]) and never learns which
//! one it is. Nothing is asked of the server before the view is first
//! shown. Every answer carries the number of the request it belongs to, so
//! a late one for something no longer shown is dropped.

mod view;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gf_core::model::Oid;
use gf_git::{Incoming, IncomingBranch};
use gf_hosting::model::{
    ChangeDetail, ChangeFilter, ChangeNumber, ChangeScope, ChangeState, ChangeSummary, CheckReport,
    HeadRepo, Page, PageToken, Terms, Thread, WebTarget,
};
use gf_hosting::{Account, Hosting, HostingError};
use iced::Task;
use iced::widget::markdown;

use crate::feature::Update;
use crate::features::context_menu::{Entry, Menu};
use crate::nav::{self, Key, Moved, Nav};
use crate::theme::Tokens;
use crate::widgets::virtual_list::ScrollPos;

const LIST_ID: &str = "gf-change-requests";
const BODY_ID: &str = "gf-change-request";
pub const SEARCH_ID: &str = "gf-change-requests-search";
/// Coming back to the view reads the list again when it is older than this.
const STALE: Duration = Duration::from_secs(60);
/// Moving through the list with the keys loads only where it stops.
const SETTLE: Duration = Duration::from_millis(150);
/// Threads drawn at first; the newest.
const THREADS_SHOWN: usize = 30;

/// The project on the server and who asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The Git remote that points there.
    pub remote: String,
    pub host: String,
    /// `owner/name`.
    pub project: String,
    pub terms: Terms,
    /// Never empty. With several, the user is asked which.
    pub accounts: Vec<Account>,
}

/// Why there is no connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// Git's credential helper no longer has the token.
    NoToken,
    Failed(HostingError),
}

#[derive(Debug, Clone, Default)]
enum Connection {
    #[default]
    None,
    Opening,
    Ready(Arc<dyn Hosting>),
    Failed(ConnectError),
}

/// Something read from the server.
#[derive(Debug, Default)]
enum Load<T, E = HostingError> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(E),
}

impl<T, E> From<Result<T, E>> for Load<T, E> {
    fn from(result: Result<T, E>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Overview,
    Files,
    Checks,
    Discussion,
}

impl Section {
    const ALL: [Self; 4] = [Self::Overview, Self::Files, Self::Checks, Self::Discussion];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Files => "files",
            Self::Checks => "checks",
            Self::Discussion => "discussion",
        }
    }
}

/// A thread with its Markdown parsed.
#[derive(Debug)]
struct ShownThread {
    thread: Thread,
    bodies: Vec<markdown::Content>,
}

/// The picked request.
#[derive(Debug)]
struct Picked {
    number: ChangeNumber,
    detail: Load<Box<ChangeDetail>>,
    /// Why reading it again failed; `detail` is then the older answer.
    stale: Option<HostingError>,
    body: markdown::Content,
    checks: Load<CheckReport>,
    threads: Load<Vec<ShownThread>>,
    threads_shown: usize,
    /// The commits its diff is between.
    range: Load<(Oid, Oid), String>,
}

impl Picked {
    fn new(number: ChangeNumber) -> Self {
        Self {
            number,
            detail: Load::Idle,
            stale: None,
            body: markdown::Content::default(),
            checks: Load::Idle,
            threads: Load::Idle,
            threads_shown: THREADS_SHOWN,
            range: Load::Idle,
        }
    }

    fn detail(&self) -> Option<&ChangeDetail> {
        match &self.detail {
            Load::Ready(detail) => Some(detail),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    link: Option<Link>,
    connection: Connection,
    filter: ChangeFilter,
    /// The search field; it narrows the list on ⏎.
    search: String,
    rows: Vec<ChangeSummary>,
    next: Option<PageToken>,
    listing: bool,
    list_error: Option<HostingError>,
    listed_at: Option<Instant>,
    scroll: ScrollPos,
    section: Section,
    picked: Option<Picked>,
    /// The latest list (or connection) and picked request asked for.
    list_request: u64,
    pick_request: u64,
}

#[derive(Debug, Clone)]
pub enum Message {
    Connected(u64, Result<Arc<dyn Hosting>, ConnectError>),
    Reload,
    State(ChangeState),
    Scope(ChangeScope),
    Search(String),
    SearchNow,
    More,
    /// `true`: a further page.
    Listed(u64, bool, Result<Page<ChangeSummary>, HostingError>),
    Scrolled(ScrollPos),
    Pick(ChangeNumber),
    /// The pick stood for a moment: load it.
    Settled(u64),
    Detailed(u64, Result<Box<ChangeDetail>, HostingError>),
    Checked(u64, Result<CheckReport, HostingError>),
    Threaded(u64, Result<Vec<Thread>, HostingError>),
    EarlierThreads,
    /// The commits of the diff are here.
    Ranged(u64, Result<(Oid, Oid), String>),
    Section(Section),
    CheckOut,
    NewWorktree,
    OpenPage,
    CopyLink,
    Menu(ChangeNumber),
    /// A link in a description, a comment or a check.
    Link(String),
    UseAccount(usize),
    LogIn,
}

#[derive(Debug, Clone)]
pub enum Output {
    /// Open the connection for [`State::link`]'s account.
    Connect(u64),
    /// Fetch the commits, then answer [`Message::Ranged`].
    Fetch(u64, Incoming),
    /// Show what differs between the commits.
    ShowDiff {
        label: String,
        from: Oid,
        to: Oid,
    },
    CheckOut(Bring),
    NewWorktree(Bring),
    Open(String),
    Copy(String),
    Menu(Menu<Message>),
    UseAccount(Account),
    LogIn(Account),
    /// The picked request is not read yet: there is no branch to bring.
    NotRead,
}

/// A request to work on here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bring {
    /// `pull request #12`.
    pub label: String,
    pub incoming: IncomingBranch,
    /// Where the server's branch was.
    pub head: Oid,
}

impl State {
    pub fn link(&self) -> Option<&Link> {
        self.link.as_ref()
    }

    /// Points the view at another project or account (or none), forgetting
    /// what it read. `false` when it is the same one.
    pub fn set_link(&mut self, link: Option<Link>) -> bool {
        if self.link == link {
            return false;
        }
        self.link = link;
        self.disconnect();
        true
    }

    /// Forgets the connection and what came over it: the token changed.
    pub fn disconnect(&mut self) {
        let old = std::mem::take(self);
        *self = Self {
            link: old.link,
            filter: old.filter,
            search: old.search,
            section: old.section,
            list_request: old.list_request + 1,
            pick_request: old.pick_request + 1,
            ..Self::default()
        };
        if self.filter.state.is_none() {
            self.filter.state = Some(ChangeState::Open);
        }
    }

    /// The view came to the front: connects, or reads an old list again.
    pub fn shown(&mut self) -> Update<Message, Output> {
        match &self.connection {
            Connection::None | Connection::Failed(_) => self.connect(),
            Connection::Opening => Update::none(),
            Connection::Ready(_) => {
                let fresh = self.listed_at.is_some_and(|at| at.elapsed() < STALE);
                if fresh || self.listing {
                    Update::none()
                } else {
                    Update::task(self.list(None))
                }
            }
        }
    }

    pub fn in_files(&self) -> bool {
        self.section == Section::Files
            && self
                .picked
                .as_ref()
                .is_some_and(|picked| matches!(picked.range, Load::Ready(_)))
    }

    pub fn has_picked(&self) -> bool {
        self.picked.is_some()
    }

    fn connect(&mut self) -> Update<Message, Output> {
        if self.link.as_ref().is_none_or(|l| l.accounts.len() != 1) {
            return Update::none();
        }
        self.connection = Connection::Opening;
        self.list_request += 1;
        Update::output(Output::Connect(self.list_request))
    }

    fn host(&self) -> Option<Arc<dyn Hosting>> {
        match &self.connection {
            Connection::Ready(host) => Some(host.clone()),
            _ => None,
        }
    }

    /// Reads the first page, or the one at `page`.
    fn list(&mut self, page: Option<PageToken>) -> Task<Message> {
        let Some(host) = self.host() else {
            return Task::none();
        };
        self.list_request += 1;
        self.listing = true;
        self.list_error = None;
        let (request, more, filter) = (self.list_request, page.is_some(), self.filter.clone());
        Task::perform(
            async move { host.changes(&filter, page.as_ref()).await },
            move |result| Message::Listed(request, more, result),
        )
    }

    /// Narrows the list by something else: from the top.
    fn relist(&mut self) -> Update<Message, Output> {
        self.rows.clear();
        self.next = None;
        self.scroll = ScrollPos::default();
        Update::task(Task::batch([nav::scroll_y(LIST_ID, 0.0), self.list(None)]))
    }

    fn pick(&mut self, number: ChangeNumber) -> Update<Message, Output> {
        if self.picked.as_ref().is_some_and(|p| p.number == number) {
            return Update::none();
        }
        self.picked = Some(Picked::new(number));
        self.pick_request += 1;
        let request = self.pick_request;
        Update::task(Task::batch([
            nav::scroll_y(BODY_ID, 0.0),
            Task::perform(tokio::time::sleep(SETTLE), move |()| {
                Message::Settled(request)
            }),
        ]))
    }

    /// Reads the picked request (again).
    fn load_picked(&mut self) -> Task<Message> {
        let (Some(host), Some(picked)) = (self.host(), self.picked.as_mut()) else {
            return Task::none();
        };
        self.pick_request += 1;
        let (request, number) = (self.pick_request, picked.number);
        // What is on screen stays until the new answer is here.
        picked.stale = None;
        if picked.detail().is_none() {
            picked.detail = Load::Loading;
        }
        Task::perform(
            async move { host.change(number).await.map(Box::new) },
            move |result| Message::Detailed(request, result),
        )
    }

    /// Reads what the open section shows, unless it is here.
    fn load_section(&mut self) -> Update<Message, Output> {
        let request = self.pick_request;
        let (Some(host), Some(link), Some(picked)) =
            (self.host(), self.link.as_ref(), self.picked.as_mut())
        else {
            return Update::none();
        };
        let number = picked.number;
        let Load::Ready(detail) = &picked.detail else {
            return Update::none();
        };
        match self.section {
            Section::Overview | Section::Checks => Update::none(),
            Section::Discussion => {
                if matches!(picked.threads, Load::Ready(_) | Load::Loading) {
                    return Update::none();
                }
                picked.threads = Load::Loading;
                Update::task(Task::perform(
                    async move { host.threads(number).await },
                    move |result| Message::Threaded(request, result),
                ))
            }
            Section::Files => match &picked.range {
                Load::Loading => Update::none(),
                Load::Ready((from, to)) => Update::output(Output::ShowDiff {
                    label: format!("{}{number}", link.terms.sigil),
                    from: from.clone(),
                    to: to.clone(),
                }),
                Load::Idle | Load::Failed(_) => {
                    let Ok(head) = detail.branches.head_sha.parse() else {
                        picked.range = Load::Failed("the server did not tell its commit".into());
                        return Update::none();
                    };
                    let incoming = Incoming {
                        remote: link.remote.clone(),
                        head_ref: host.head_ref(number),
                        head,
                        base_branch: detail.branches.base.clone(),
                        base: detail.base_sha.as_deref().and_then(|sha| sha.parse().ok()),
                    };
                    picked.range = Load::Loading;
                    Update::output(Output::Fetch(request, incoming))
                }
            },
        }
    }

    fn detailed(&mut self, detail: Box<ChangeDetail>) -> Update<Message, Output> {
        let host = self.host();
        let request = self.pick_request;
        let Some(picked) = self.picked.as_mut() else {
            return Update::none();
        };
        // A push since the last look: its checks and diff are other ones.
        // So is the diff when it goes into another branch now.
        let old = picked.detail();
        let moved = old.is_some_and(|old| old.branches.head_sha != detail.branches.head_sha);
        let rebased = old.is_some_and(|old| {
            old.branches.base != detail.branches.base || old.base_sha != detail.base_sha
        });
        if moved || rebased || !matches!(picked.range, Load::Ready(_)) {
            picked.range = Load::Idle;
        }
        if moved {
            picked.checks = Load::Idle;
        }
        if let Some(row) = self.rows.iter_mut().find(|r| r.number == picked.number) {
            *row = detail.summary.clone();
        }
        picked.body = markdown::Content::parse(&detail.body);
        let sha = detail.branches.head_sha.clone();
        picked.detail = Load::Ready(detail);
        picked.threads = Load::Idle;
        if !matches!(picked.checks, Load::Ready(_)) {
            picked.checks = Load::Loading;
        }
        let checks = host.map_or_else(Task::none, |host| {
            Task::perform(async move { host.checks(&sha).await }, move |result| {
                Message::Checked(request, result)
            })
        });
        let section = self.load_section();
        Update {
            task: Task::batch([checks, section.task]),
            output: section.output,
        }
    }

    fn summary(&self, number: ChangeNumber) -> Option<&ChangeSummary> {
        let picked = self
            .picked
            .as_ref()
            .filter(|picked| picked.number == number)
            .and_then(Picked::detail)
            .map(|detail| &detail.summary);
        picked.or_else(|| self.rows.iter().find(|row| row.number == number))
    }

    /// The picked request as a local branch: the project's own keeps its
    /// name. A fork's (which may be called `main`), or one that may be
    /// deleted by now, gets the request's number.
    fn bring(&self) -> Option<Bring> {
        let (host, link) = (self.host()?, self.link.as_ref()?);
        let picked = self.picked.as_ref()?;
        let detail = picked.detail()?;
        let (number, branches) = (picked.number, &detail.branches);
        let open = detail.summary.state == ChangeState::Open;
        let (source, branch) = match &branches.head_repo {
            HeadRepo::Same if open => (
                format!("refs/heads/{}", branches.head),
                branches.head.clone(),
            ),
            _ => (
                host.head_ref(number),
                format!("{}/{number}", link.terms.short.to_lowercase()),
            ),
        };
        Some(Bring {
            label: format!("{} {}{number}", link.terms.change, link.terms.sigil),
            incoming: IncomingBranch {
                remote: link.remote.clone(),
                source,
                branch,
            },
            head: branches.head_sha.parse().ok()?,
        })
    }

    pub fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message {
            Message::Connected(request, result) => {
                if request != self.list_request {
                    return Update::none();
                }
                match result {
                    Ok(host) => {
                        self.connection = Connection::Ready(host);
                        Update::task(self.list(None))
                    }
                    Err(error) => {
                        self.connection = Connection::Failed(error);
                        Update::none()
                    }
                }
            }
            Message::Reload => {
                if self.host().is_none() {
                    return self.shown();
                }
                let picked = self.load_picked();
                Update::task(Task::batch([self.list(None), picked]))
            }
            Message::State(state) => {
                self.filter.state = Some(state);
                self.relist()
            }
            Message::Scope(scope) => {
                self.filter.scope = scope;
                self.relist()
            }
            Message::Search(text) => {
                self.search = text;
                Update::none()
            }
            Message::SearchNow => {
                let text = self.search.trim();
                let search = (!text.is_empty()).then(|| text.to_owned());
                if self.filter.search == search {
                    return Update::none();
                }
                self.filter.search = search;
                self.relist()
            }
            Message::More => match self.next.clone() {
                Some(page) if !self.listing => Update::task(self.list(Some(page))),
                _ => Update::none(),
            },
            Message::Listed(request, more, result) => {
                if request != self.list_request {
                    return Update::none();
                }
                self.listing = false;
                match result {
                    Ok(page) => {
                        if !more {
                            self.rows.clear();
                            self.listed_at = Some(Instant::now());
                        }
                        // One updated meanwhile moved to an earlier page.
                        for row in page.items {
                            if !self.rows.iter().any(|r| r.number == row.number) {
                                self.rows.push(row);
                            }
                        }
                        self.next = page.next;
                    }
                    Err(error) => self.list_error = Some(error),
                }
                Update::none()
            }
            Message::Scrolled(pos) => {
                self.scroll = pos;
                Update::none()
            }
            Message::Pick(number) => self.pick(number),
            Message::Settled(request) if request == self.pick_request => {
                Update::task(self.load_picked())
            }
            Message::Detailed(request, result) if request == self.pick_request => match result {
                Ok(detail) => self.detailed(detail),
                Err(error) => {
                    if let Some(picked) = &mut self.picked {
                        // What was read stays: the next answer is compared
                        // with it.
                        match picked.detail {
                            Load::Ready(_) => picked.stale = Some(error),
                            _ => picked.detail = Load::Failed(error),
                        }
                    }
                    Update::none()
                }
            },
            Message::Checked(request, result) if request == self.pick_request => {
                if let Some(picked) = &mut self.picked {
                    picked.checks = result.into();
                }
                Update::none()
            }
            Message::Threaded(request, result) if request == self.pick_request => {
                if let Some(picked) = &mut self.picked {
                    picked.threads = result.map(shown_threads).into();
                }
                Update::none()
            }
            Message::Ranged(request, result) if request == self.pick_request => {
                if let Some(picked) = &mut self.picked {
                    picked.range = result.into();
                    if matches!(picked.range, Load::Failed(_)) {
                        return Update::none();
                    }
                }
                self.load_section()
            }
            // Answers about a request no longer shown.
            Message::Settled(_)
            | Message::Detailed(..)
            | Message::Checked(..)
            | Message::Threaded(..)
            | Message::Ranged(..) => Update::none(),
            Message::EarlierThreads => {
                if let Some(picked) = &mut self.picked {
                    picked.threads_shown += THREADS_SHOWN;
                }
                Update::none()
            }
            Message::Section(section) => {
                self.section = section;
                let load = self.load_section();
                Update {
                    task: Task::batch([nav::scroll_y(BODY_ID, 0.0), load.task]),
                    output: load.output,
                }
            }
            Message::CheckOut => self.bring_as(Output::CheckOut),
            Message::NewWorktree => self.bring_as(Output::NewWorktree),
            Message::OpenPage => match self.page_url() {
                Some(url) => Update::output(Output::Open(url)),
                None => Update::none(),
            },
            Message::CopyLink => match self.page_url() {
                Some(url) => Update::output(Output::Copy(url)),
                None => Update::none(),
            },
            Message::Menu(number) => {
                let pick = self.pick(number);
                let menu = self.menu(number).map(Output::Menu);
                Update {
                    task: pick.task,
                    output: menu,
                }
            }
            // Others wrote these: only web pages, never a file or a program.
            Message::Link(url) if url.starts_with("https://") || url.starts_with("http://") => {
                Update::output(Output::Open(url))
            }
            Message::Link(_) => Update::none(),
            Message::UseAccount(i) => {
                match self.link.as_ref().and_then(|link| link.accounts.get(i)) {
                    Some(account) => Update::output(Output::UseAccount(account.clone())),
                    None => Update::none(),
                }
            }
            Message::LogIn => match self.link.as_ref().and_then(|link| link.accounts.first()) {
                Some(account) => Update::output(Output::LogIn(account.clone())),
                None => Update::none(),
            },
        }
    }

    fn bring_as(&self, output: impl FnOnce(Bring) -> Output) -> Update<Message, Output> {
        match self.bring() {
            Some(bring) => Update::output(output(bring)),
            None => Update::output(Output::NotRead),
        }
    }

    /// The picked request's page.
    fn page_url(&self) -> Option<String> {
        let number = self.picked.as_ref()?.number;
        Some(self.host()?.web_url(&WebTarget::Change(number)))
    }

    /// The menu works on what is picked by the time an entry is chosen,
    /// which is the row it was opened on.
    fn menu(&self, number: ChangeNumber) -> Option<Menu<Message>> {
        let terms = self.link.as_ref()?.terms;
        let title = &self.summary(number)?.title;
        Some(Menu {
            title: format!("{}{number} {title}", terms.sigil),
            entries: vec![
                Entry::item(
                    'o',
                    "checkout",
                    "switch to its branch here",
                    Message::CheckOut,
                ),
                Entry::item(
                    'w',
                    "new worktree…",
                    "check it out in its own folder",
                    Message::NewWorktree,
                ),
                Entry::Separator,
                Entry::item(
                    'v',
                    "view in browser",
                    "open its page on the server",
                    Message::OpenPage,
                ),
                Entry::item('y', "copy link", "copy its address", Message::CopyLink),
            ],
        })
    }

    /// Keys on the list.
    pub fn nav(&self, n: Nav, t: &Tokens) -> Option<Moved<Message>> {
        if let Some(message) = self.letter(n.key) {
            return Some(Moved::message(message));
        }
        let current = self
            .picked
            .as_ref()
            .and_then(|picked| self.rows.iter().position(|r| r.number == picked.number));
        let height = view::row_height(t);
        let next = nav::step(
            current,
            self.rows.len(),
            n.key,
            nav::page(self.scroll, height),
        )?;
        if Some(next) == current {
            // At the end of what is loaded: the next page.
            return Some(match n.key {
                Key::Down | Key::PageDown | Key::End if self.next.is_some() => {
                    Moved::message(Message::More)
                }
                _ => Moved::stay(),
            });
        }
        Some(
            Moved::message(Message::Pick(self.rows[next].number)).with_task(nav::reveal(
                LIST_ID,
                self.scroll,
                next,
                height,
            )),
        )
    }

    /// Keys on the picked request's text.
    pub fn body_nav(&self, n: Nav, t: &Tokens) -> Option<Moved<Message>> {
        if let Some(message) = self.letter(n.key) {
            return Some(Moved::message(message));
        }
        let line = t.row(3.0);
        let page = t.row(20.0);
        let task = match n.key {
            Key::Up => nav::scroll_by(BODY_ID, -line),
            Key::Down => nav::scroll_by(BODY_ID, line),
            Key::PageUp => nav::scroll_by(BODY_ID, -page),
            Key::PageDown | Key::Space => nav::scroll_by(BODY_ID, page),
            Key::Home => nav::scroll_y(BODY_ID, 0.0),
            _ => return None,
        };
        Some(Moved::stay().with_task(task))
    }

    /// Letters do the same on the list and on the request.
    fn letter(&self, key: Key) -> Option<Message> {
        let picked = self.picked.as_ref()?;
        Some(match key {
            Key::Char('o') => Message::CheckOut,
            Key::Char('w') => Message::NewWorktree,
            Key::Char('v') => Message::OpenPage,
            Key::Char('y') => Message::CopyLink,
            Key::Char('.') => Message::Menu(picked.number),
            Key::Char(digit @ '1'..='4') => {
                Message::Section(Section::ALL[digit as usize - '1' as usize])
            }
            _ => return None,
        })
    }
}

fn shown_threads(threads: Vec<Thread>) -> Vec<ShownThread> {
    threads
        .into_iter()
        .map(|thread| ShownThread {
            bodies: thread
                .comments
                .iter()
                .map(|comment| markdown::Content::parse(&comment.body))
                .collect(),
            thread,
        })
        .collect()
}
