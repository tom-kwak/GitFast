//! Pull requests and merge requests of the project the repository is a
//! clone of: a list on the left, the picked one on the right.
//!
//! ```text
//! ┌ PULL REQUESTS ───── ⟳ ┐ ┌────────────────────────────────────┐
//! │ Open  Merged  Closed   │ │ #12 Add a cache                ↗ ⋯ │
//! │ All   Mine    To review│ │ open · octo · topic → main         │
//! │ #12 Add a cache        │ │ Overview  Files  Checks            │
//! │     octo · topic · 2h  │ │ …                                  │
//! └────────────────────────┘ └────────────────────────────────────┘
//! ```
//!
//! `code` finds the lines a comment is about, `write` sends comments,
//! reviews and changes of state, `log` reads a CI job's log. Making one,
//! editing one and merging one are left to the service's own pages.
//!
//! The view says what the service says ([`Terms`]) and never learns which
//! one it is. Nothing is asked of the server before the view is first
//! shown. Every answer carries the number of the request it belongs to, so
//! a late one for something no longer shown is dropped.

mod code;
mod log;
mod view;
mod write;

use crate::widgets::text_area;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gf_core::model::Oid;
use gf_git::{Incoming, IncomingBranch};
use gf_hosting::model::{
    Anchor, Capability, ChangeDetail, ChangeFilter, ChangeNumber, ChangeScope, ChangeState,
    ChangeSummary, CheckReport, CheckState, DraftState, HeadRepo, HostAction, JobId, Page,
    PageToken, ReviewState, Support, Terms, Thread, ThreadId, ThreadPlace, WebTarget,
};
use gf_hosting::{Account, Hosting, HostingError};
use iced::Task;
use iced::widget::markdown;

use crate::feature::Update;
use crate::features::context_menu::{Entry, Menu};
use crate::features::diff_view::{LineKey, LoadedDiff, Notes};
use crate::nav::{self, Key, Moved, Nav};
use crate::theme::Tokens;
use crate::widgets::virtual_list::ScrollPos;

use code::{Excerpt, Spot};
use log::{JobLog, Lines};
use write::Writing;
pub use write::{Draft, Question, Write, Written};

/// The view's own fields, which Esc closes along with what they are in.
pub const BOXES: [&str; 3] = [write::COMPOSER_ID, write::REPLY_ID, write::LINES_ID];
const LIST_ID: &str = "gf-change-requests";
const BODY_ID: &str = "gf-change-request";
const LOG_ID: &str = "gf-change-request-log";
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

impl<T, E> Load<T, E> {
    /// No answer will come for what is being read.
    fn give_up(&mut self) {
        if matches!(self, Self::Loading) {
            *self = Self::Idle;
        }
    }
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
    /// What it is about and what was said about it, in one read.
    #[default]
    Overview,
    Files,
    Checks,
}

impl Section {
    const ALL: [Self; 3] = [Self::Overview, Self::Files, Self::Checks];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Files => "files",
            Self::Checks => "checks",
        }
    }
}

/// A thread with its Markdown parsed.
#[derive(Debug)]
struct ShownThread {
    thread: Thread,
    bodies: Vec<markdown::Content>,
    /// The code it is about.
    code: Option<Excerpt>,
    /// Where that is in the diff, once the diff is here.
    spot: Option<Spot>,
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
    /// Why reading them again failed; `checks` are then the older ones.
    checks_stale: Option<HostingError>,
    threads: Load<Vec<ShownThread>>,
    /// The same for the conversation.
    threads_stale: Option<HostingError>,
    /// The threads are of an earlier look: read again when shown.
    threads_old: bool,
    threads_shown: usize,
    /// Threads that are dealt with are one line until they are opened.
    unfolded: HashSet<ThreadId>,
    /// The diff of `range`, once it is loaded.
    diff: Option<Arc<LoadedDiff>>,
    /// Lines to show as soon as the diff is here.
    wanted: Option<Anchor>,
    /// Asked for before it was read: done as soon as it is.
    once_read: Option<Message>,
    /// The job whose log covers the checks.
    log: Option<JobLog>,
    /// Something was added at the end of the conversation: go there once
    /// it is here.
    to_end: bool,
    /// How far the overview is scrolled.
    read: f32,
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
            checks_stale: None,
            threads: Load::Idle,
            threads_stale: None,
            threads_old: false,
            threads_shown: THREADS_SHOWN,
            unfolded: HashSet::new(),
            diff: None,
            wanted: None,
            once_read: None,
            log: None,
            to_end: false,
            read: 0.0,
            range: Load::Idle,
        }
    }

    fn detail(&self) -> Option<&ChangeDetail> {
        match &self.detail {
            Load::Ready(detail) => Some(detail),
            _ => None,
        }
    }

    /// Why some of what is shown is older than the last look.
    fn outdated(&self) -> Option<&HostingError> {
        let parts = [&self.stale, &self.threads_stale, &self.checks_stale];
        parts.into_iter().find_map(Option::as_ref)
    }

    fn threads(&self) -> &[ShownThread] {
        match &self.threads {
            Load::Ready(threads) => threads,
            _ => &[],
        }
    }

    fn spot(&self, anchor: &Anchor) -> Option<Spot> {
        code::locate(&self.diff.as_ref()?.files, anchor)
    }

    fn excerpt(&self, anchor: &Anchor) -> Option<Excerpt> {
        Excerpt::of(&self.diff.as_ref()?.files, self.spot(anchor)?)
    }

    /// Finds the code of every thread on lines: in the diff, else what the
    /// server kept of it.
    fn quote(&mut self) {
        let Load::Ready(threads) = &mut self.threads else {
            return;
        };
        let files = self.diff.as_ref().map(|diff| diff.files.as_slice());
        for shown in threads {
            let anchor = match &shown.thread.place {
                ThreadPlace::Change => continue,
                ThreadPlace::Line(anchor) => Some(anchor),
                ThreadPlace::File { .. } => None,
            };
            shown.spot = files
                .zip(anchor)
                .and_then(|(files, anchor)| code::locate(files, anchor));
            shown.code = files
                .zip(shown.spot)
                .and_then(|(files, spot)| Excerpt::of(files, spot))
                .or_else(|| Excerpt::from_hunk(shown.thread.hunk.as_deref()?, anchor));
        }
    }

    /// It is of other commits now.
    fn forget_diff(&mut self) {
        self.diff = None;
        if let Load::Ready(threads) = &mut self.threads {
            for shown in threads {
                shown.spot = None;
            }
        }
    }

    /// Whether a comment is on lines whose code only the diff has.
    fn needs_diff(&self) -> bool {
        self.diff.is_none()
            && self.threads().iter().any(|shown| {
                matches!(shown.thread.place, ThreadPlace::Line(_)) && shown.code.is_none()
            })
    }
}

/// Where in the diff what the user writes on lines stands; `None` when the
/// diff does not have the lines (any more).
#[derive(Debug, Default)]
struct Placed {
    /// By index of the comments that wait for the review.
    unsent: Vec<Option<LineKey>>,
    /// The open box.
    open: Option<LineKey>,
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
    /// Changes with each connection.
    link_id: u64,
    /// What the server cannot do; `None` until it says.
    support: Option<Support>,
    writing: Writing,
    /// The project that is for, by host and path. It outlives the
    /// link: the login may only be away for a moment.
    written_for: Option<(String, String)>,
    /// The dots in the diff are not what they should be.
    notes_old: bool,
    placed: Placed,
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
    /// The overview was scrolled.
    Read(f32),
    CheckOut,
    OpenPage,
    /// All that can be done with a row of the list.
    Menu(ChangeNumber),
    /// `⋯`: all that has no button beside it.
    Others,
    /// A link in a description, a comment or a check.
    Link(String),
    /// ⌘C on text selected in a description or a comment.
    Copy(String),
    UseAccount(usize),
    LogIn,
    Supported(u64, Result<Support, HostingError>),
    /// Typing in one of the boxes.
    Compose(Draft, text_area::Action),
    /// `c`: to the box for a comment or a review.
    Composer,
    /// Folds that box; what is in it stays.
    CloseComposer,
    /// Opens the box under a thread, or closes it.
    ReplyTo(Option<ThreadId>),
    Write(Write),
    /// The user agreed to the [`Question`] about this.
    Agreed(ChangeNumber, Write),
    Wrote(u64, Result<Written, HostingError>),
    /// Lines chosen in the diff.
    CommentOn(Anchor),
    KeepLines,
    CloseLines,
    /// Opens a kept comment on lines again.
    EditLine(usize),
    /// From a comment to its lines in the diff.
    ShowInFiles(Anchor),
    /// A line of the diff with comments: opens them under it.
    /// Opens a thread that is dealt with, or folds it.
    Fold(ThreadId),
    /// Takes a comment on lines out of the review.
    DropLine(usize),
    /// A menu entry that cannot run, with the reason.
    Refuse(String),
    Act(JobId, HostAction),
    Log(JobId, String),
    LogRead(JobId, Result<Lines, HostingError>),
    LogScrolled(ScrollPos),
    CloseLog,
    /// What else can be done with a job.
    JobMenu(JobId, String),
    JobActions(
        ChangeNumber,
        JobId,
        String,
        Result<Vec<HostAction>, HostingError>,
    ),
    /// Hides why the last attempt failed.
    DropFailure,
    /// To the service's page for a new one, from the checked-out branch.
    New,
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
    /// Go to this line of the diff that is loaded.
    ShowLine(LineKey),
    CheckOut(Bring),
    /// Text selected in what was written.
    Copy(String),
    Open(String),
    Menu(Menu<Message>),
    UseAccount(Account),
    LogIn(Account),
    /// The picked request is not read yet: what was asked for waits.
    NotRead,
    /// Ask, then answer [`Message::Agreed`].
    Ask(Box<Question>),
    Wrote(Box<Written>),
    /// Say why nothing happened.
    Refused(String),
    /// Open the service's page for a new request.
    OpenNew,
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
        // Another account may go on with what was typed; another project
        // has nothing to do with it. No link at all is neither.
        if let Some(link) = &link {
            let project = Some((link.host.clone(), link.project.clone()));
            if self.written_for != project {
                self.writing = std::mem::take(&mut self.writing).for_another_project();
                self.written_for = project;
            }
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
            link_id: old.link_id + 1,
            writing: old.writing,
            written_for: old.written_for,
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
        self.notes_old = true;
        self.section = Section::Overview;
        self.writing.replying = None;
        self.open_composer();
        self.pick_request += 1;
        let request = self.pick_request;
        Update::task(Task::batch([
            nav::scroll_y(BODY_ID, 0.0),
            Task::perform(tokio::time::sleep(SETTLE), move |()| {
                Message::Settled(request)
            }),
        ]))
    }

    /// What Esc closes: the innermost box or list that is open. What was
    /// typed in a box stays.
    pub fn escape(&self) -> Option<Message> {
        let picked = self.picked.as_ref()?;
        if self.section == Section::Files && self.lines_open().is_some() {
            return Some(Message::CloseLines);
        }
        if self.section != Section::Checks && self.writing.replying.is_some() {
            return Some(Message::ReplyTo(None));
        }
        match self.section {
            Section::Overview => {
                (self.writing.composing == Some(picked.number)).then_some(Message::CloseComposer)
            }
            Section::Files => None,
            Section::Checks => picked.log.as_ref().map(|_| Message::CloseLog),
        }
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
        // Answers still on their way are to the last request, so they will
        // be dropped: what waits for one has to be asked for again.
        picked.checks.give_up();
        picked.threads.give_up();
        picked.range.give_up();
        Task::perform(
            async move { host.change(number).await.map(Box::new) },
            move |result| Message::Detailed(request, result),
        )
    }

    /// Reads what the open section shows, unless it is here.
    /// Goes back to where the overview was left: a scrollable that comes
    /// back on screen starts at its top.
    pub fn restore_scroll(&self) -> Task<Message> {
        let read = self.picked.as_ref().map_or(0.0, |picked| picked.read);
        let overview = self.section == Section::Overview;
        nav::scroll_y(BODY_ID, if overview { read } else { 0.0 })
    }

    fn load_section(&mut self) -> Update<Message, Output> {
        match self.section {
            Section::Checks => Update::none(),
            Section::Overview => {
                let threads = self.load_threads();
                let diff = self.load_quoted();
                Update {
                    task: Task::batch([threads, diff.task]),
                    output: diff.output,
                }
            }
            Section::Files => self.load_diff(),
        }
    }

    /// Reading the request again failed. What [`Self::load_picked`] gave up
    /// on is read for the older answer, which stays on screen. None of it
    /// reads the request itself again, so a server that is down is not
    /// asked in a loop.
    fn load_given_up(&mut self) -> Update<Message, Output> {
        let Some(picked) = &self.picked else {
            return Update::none();
        };
        let no_checks = matches!(picked.checks, Load::Idle);
        let no_threads = matches!(picked.threads, Load::Idle);
        let checks = if no_checks {
            self.load_checks()
        } else {
            Task::none()
        };
        let threads = if no_threads {
            self.load_threads()
        } else {
            Task::none()
        };
        let section = self.load_section();
        Update {
            task: Task::batch([checks, threads, section.task]),
            output: section.output,
        }
    }

    /// The checks of the commit that was read. Older ones stay on screen
    /// until the new ones are here.
    fn load_checks(&mut self) -> Task<Message> {
        let request = self.pick_request;
        let (Some(host), Some(picked)) = (self.host(), self.picked.as_mut()) else {
            return Task::none();
        };
        let Some(detail) = picked.detail() else {
            return Task::none();
        };
        let sha = detail.branches.head_sha.clone();
        if !matches!(picked.checks, Load::Ready(_)) {
            picked.checks = Load::Loading;
        }
        Task::perform(async move { host.checks(&sha).await }, move |result| {
            Message::Checked(request, result)
        })
    }

    /// The conversation: its count is on its tab and its dots are in the
    /// diff, so it is read whatever section shows.
    fn load_threads(&mut self) -> Task<Message> {
        let request = self.pick_request;
        let (Some(host), Some(picked)) = (self.host(), self.picked.as_mut()) else {
            return Task::none();
        };
        if picked.detail().is_none() {
            return Task::none();
        }
        match picked.threads {
            Load::Loading => return Task::none(),
            // They stay on screen until the new ones are here.
            Load::Ready(_) if !std::mem::take(&mut picked.threads_old) => return Task::none(),
            Load::Ready(_) => {}
            Load::Idle | Load::Failed(_) => picked.threads = Load::Loading,
        }
        let number = picked.number;
        Task::perform(async move { host.threads(number).await }, move |result| {
            Message::Threaded(request, result)
        })
    }

    /// The diff, when the conversation on screen quotes lines of it.
    fn load_quoted(&mut self) -> Update<Message, Output> {
        let wanted = self.section == Section::Overview
            && self.picked.as_ref().is_some_and(Picked::needs_diff);
        if wanted {
            self.load_diff()
        } else {
            Update::none()
        }
    }

    fn load_diff(&mut self) -> Update<Message, Output> {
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
        match &picked.range {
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
        }
    }

    /// The diff between `from` and `to` is on screen.
    pub fn diffed(
        &mut self,
        from: &Oid,
        to: &Oid,
        diff: Arc<LoadedDiff>,
    ) -> Update<Message, Output> {
        let Some(picked) = &mut self.picked else {
            return Update::none();
        };
        let asked = matches!(&picked.range, Load::Ready((a, b)) if (a, b) == (from, to));
        let known = picked.diff.as_ref();
        if !asked || known.is_some_and(|known| Arc::ptr_eq(known, &diff)) {
            return Update::none();
        }
        picked.diff = Some(diff);
        picked.quote();
        self.notes_old = true;
        self.show_wanted()
    }

    /// Shows the files at `anchor`, reading them first if need be.
    fn show_in_files(&mut self, anchor: Anchor) -> Update<Message, Output> {
        let Some(picked) = &mut self.picked else {
            return Update::none();
        };
        self.section = Section::Files;
        picked.log = None;
        picked.wanted = Some(anchor);
        if picked.diff.is_some() {
            self.show_wanted()
        } else {
            self.load_diff()
        }
    }

    fn show_wanted(&mut self) -> Update<Message, Output> {
        let Some(picked) = &mut self.picked else {
            return Update::none();
        };
        let Some(anchor) = picked.wanted.take() else {
            return Update::none();
        };
        let Some(key) = picked.spot(&anchor).map(Spot::key) else {
            return Update::output(Output::Refused(
                "those lines are not in the diff now".into(),
            ));
        };
        self.notes_old = true;
        Update::output(Output::ShowLine(key))
    }

    /// What stands under the lines of the diff, when it changed.
    pub fn take_notes(&mut self) -> Option<Notes> {
        if !std::mem::take(&mut self.notes_old) {
            return None;
        }
        let mut notes = Notes::default();
        self.placed = Placed::default();
        let Some(picked) = &self.picked else {
            return Some(notes);
        };
        let mut add = |key: Option<LineKey>, comments| {
            if let Some(key) = key {
                *notes.under.entry(key).or_default() += comments;
            }
        };
        for shown in picked.threads() {
            add(shown.spot.map(Spot::key), shown.thread.comments.len());
        }
        let unsent = self.writing.lines(picked.number).iter();
        let key = |anchor| picked.spot(anchor).map(Spot::key);
        self.placed.unsent = unsent.map(|line| key(&line.comment.anchor)).collect();
        for key in &self.placed.unsent {
            add(*key, 1);
        }
        let open = self.lines_open().and_then(|open| picked.spot(&open.anchor));
        self.placed.open = open.map(Spot::key);
        add(self.placed.open, 0);
        notes.lit = open.map(Spot::lines);
        Some(notes)
    }

    fn detailed(&mut self, detail: Box<ChangeDetail>) -> Update<Message, Output> {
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
        if moved || rebased {
            picked.forget_diff();
            self.notes_old = true;
        }
        if moved {
            picked.checks = Load::Idle;
        }
        if let Some(row) = self.rows.iter_mut().find(|r| r.number == picked.number) {
            *row = detail.summary.clone();
        }
        picked.body = markdown::Content::parse(&detail.body);
        picked.detail = Load::Ready(detail);
        // One being read may be from before.
        if matches!(picked.threads, Load::Ready(_)) {
            picked.threads_old = true;
        } else {
            picked.threads = Load::Idle;
        }
        let asked = picked.once_read.take().map_or_else(Task::none, Task::done);
        let checks = self.load_checks();
        let threads = self.load_threads();
        let section = self.load_section();
        Update {
            task: Task::batch([checks, threads, section.task, asked]),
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
                        self.connection = Connection::Ready(host.clone());
                        let link = self.link_id;
                        let support =
                            Task::perform(async move { host.support().await }, move |answer| {
                                Message::Supported(link, answer)
                            });
                        Update::task(Task::batch([self.list(None), support]))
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
                // Emptied: there is nothing to press ⏎ for.
                if self.search.is_empty() && self.filter.search.take().is_some() {
                    return self.relist();
                }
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
                        picked.once_read = None;
                        // What was read stays: the next answer is compared
                        // with it.
                        match picked.detail {
                            Load::Ready(_) => picked.stale = Some(error),
                            _ => picked.detail = Load::Failed(error),
                        }
                    }
                    self.load_given_up()
                }
            },
            Message::Checked(request, result) if request == self.pick_request => {
                if let Some(picked) = &mut self.picked {
                    match result {
                        // What was read stays, with why it is not newer.
                        Err(error) if matches!(picked.checks, Load::Ready(_)) => {
                            picked.checks_stale = Some(error);
                        }
                        result => {
                            picked.checks = result.map(failed_first).into();
                            picked.checks_stale = None;
                        }
                    }
                }
                Update::none()
            }
            Message::Threaded(request, result) if request == self.pick_request => {
                let mut to_end = false;
                if let Some(picked) = &mut self.picked {
                    if let Err(error) = result {
                        if matches!(picked.threads, Load::Ready(_)) {
                            picked.threads_stale = Some(error);
                            // Asked for again when it is shown next.
                            picked.threads_old = true;
                        } else {
                            picked.threads = Load::Failed(error);
                        }
                        return Update::none();
                    }
                    picked.threads = result.map(shown_threads).into();
                    picked.threads_stale = None;
                    picked.threads_old = false;
                    picked.quote();
                    to_end = std::mem::take(&mut picked.to_end);
                    self.notes_old = true;
                }
                let load = self.load_quoted();
                if !(to_end && self.section == Section::Overview) {
                    return load;
                }
                Update {
                    task: Task::batch([nav::scroll_y(BODY_ID, f32::MAX), load.task]),
                    output: load.output,
                }
            }
            Message::Ranged(request, result) if request == self.pick_request => {
                if let Some(picked) = &mut self.picked {
                    picked.range = result.into();
                    if matches!(picked.range, Load::Failed(_)) {
                        picked.wanted = None;
                        return Update::none();
                    }
                }
                self.load_diff()
            }
            Message::LogRead(job, result) => {
                let log = self.picked.as_mut().and_then(|picked| picked.log.as_mut());
                if let Some(log) = log.filter(|log| log.job == job) {
                    log.text = result.into();
                    // What failed is told last.
                    return Update::task(nav::scroll_y(LOG_ID, f32::MAX));
                }
                Update::none()
            }
            Message::JobActions(number, job, name, result) => {
                if self.picked.as_ref().map(|picked| picked.number) != Some(number) {
                    return Update::none();
                }
                match result {
                    Ok(actions) => Update::output(job_menu(&job, name, &actions)),
                    Err(error) => Update::output(Output::Refused(error.to_string())),
                }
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
                // Chosen again: back from a job's log.
                if let Some(picked) = &mut self.picked {
                    picked.log = None;
                }
                let scroll = self.restore_scroll();
                let load = self.load_section();
                Update {
                    task: Task::batch([scroll, load.task]),
                    output: load.output,
                }
            }
            Message::Read(offset) => {
                if let Some(picked) = &mut self.picked {
                    picked.read = offset;
                }
                Update::none()
            }
            Message::CheckOut => match self.bring() {
                Some(bring) => Update::output(Output::CheckOut(bring)),
                None => self.once_read(Message::CheckOut),
            },
            Message::OpenPage => match self.page_url() {
                Some(url) => Update::output(Output::Open(url)),
                None => Update::none(),
            },
            Message::Others => {
                let number = self.picked.as_ref().map(|picked| picked.number);
                Update {
                    task: Task::none(),
                    output: number.and_then(|n| self.others(n)).map(Output::Menu),
                }
            }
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
            Message::Copy(text) => Update::output(Output::Copy(text)),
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
            Message::Supported(link, answer) => {
                self.supported(link, answer);
                Update::none()
            }
            Message::Compose(draft, action) => {
                self.compose(draft, action);
                Update::none()
            }
            Message::Composer => self.focus_composer(),
            Message::CloseComposer => {
                self.writing.composing = None;
                Update::none()
            }
            Message::ReplyTo(thread) => Update::task(self.reply_to(thread)),
            Message::Write(write) => self.write(write),
            Message::Agreed(number, write) => self.start(number, write),
            Message::Wrote(id, result) => self.wrote(id, result),
            Message::CommentOn(anchor) => self.comment_on(anchor),
            Message::KeepLines => {
                self.keep_lines();
                Update::none()
            }
            Message::CloseLines => {
                self.close_lines();
                Update::none()
            }
            Message::EditLine(index) => self.edit_line(index),
            Message::ShowInFiles(anchor) => self.show_in_files(anchor),
            Message::Fold(thread) => {
                if let Some(picked) = &mut self.picked
                    && !picked.unfolded.remove(&thread)
                {
                    picked.unfolded.insert(thread);
                }
                Update::none()
            }
            Message::DropLine(index) => {
                self.drop_line(index);
                Update::none()
            }
            Message::Refuse(why) => Update::output(Output::Refused(why)),
            Message::Act(job, action) => self.act(job, &action),
            Message::Log(job, name) => self.read_log(job, name),
            Message::LogScrolled(pos) => {
                if let Some(log) = self.picked.as_mut().and_then(|picked| picked.log.as_mut()) {
                    log.scroll = pos;
                }
                Update::none()
            }
            Message::CloseLog => {
                if let Some(picked) = &mut self.picked {
                    picked.log = None;
                }
                Update::none()
            }
            Message::JobMenu(job, name) => {
                let Some(host) = self.host() else {
                    return Update::none();
                };
                let Some(number) = self.picked.as_ref().map(|picked| picked.number) else {
                    return Update::none();
                };
                let asked = job.clone();
                Update::task(Task::perform(
                    async move { host.actions(&asked).await },
                    move |result| Message::JobActions(number, job.clone(), name.clone(), result),
                ))
            }
            Message::DropFailure => {
                self.writing.failure = None;
                Update::none()
            }
            Message::New => Update::output(Output::OpenNew),
        }
    }

    fn read_log(&mut self, job: JobId, name: String) -> Update<Message, Output> {
        let (Some(host), Some(picked)) = (self.host(), self.picked.as_mut()) else {
            return Update::none();
        };
        picked.log = Some(JobLog {
            job: job.clone(),
            name,
            text: Load::Loading,
            scroll: ScrollPos::default(),
        });
        let of = job.clone();
        Update::task(Task::perform(
            async move { host.job_log(&job).await.map(|log| Lines::parse(&log)) },
            move |result| Message::LogRead(of.clone(), result),
        ))
    }

    fn is_open(&self, picked: &Picked) -> bool {
        self.summary(picked.number)
            .is_some_and(|summary| summary.state == ChangeState::Open)
    }

    /// Does `message` once the picked request is read.
    fn once_read(&mut self, message: Message) -> Update<Message, Output> {
        let Some(picked) = &mut self.picked else {
            return Update::none();
        };
        match picked.detail {
            Load::Idle | Load::Loading => {
                picked.once_read = Some(message);
                Update::output(Output::NotRead)
            }
            Load::Ready(_) | Load::Failed(_) => {
                Update::output(Output::Refused("it could not be read".into()))
            }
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
        let page = Entry::item(
            'v',
            "view in browser",
            "open its page on the server",
            Message::OpenPage,
        );
        self.menu_with(number, vec![check_out(), page])
    }

    /// What can be done with the picked one besides opening its page, which
    /// has its own button. `None` before it is read.
    fn others(&self, number: ChangeNumber) -> Option<Menu<Message>> {
        self.picked.as_ref()?.detail()?;
        self.menu_with(number, vec![check_out()])
    }

    fn menu_with(
        &self,
        number: ChangeNumber,
        entries: Vec<Entry<Message>>,
    ) -> Option<Menu<Message>> {
        let title = self.menu_title(number)?;
        let mut menu = Menu { title, entries };
        menu.add_group(self.change_entries(number));
        Some(menu)
    }

    fn menu_title(&self, number: ChangeNumber) -> Option<String> {
        let sigil = self.link.as_ref()?.terms.sigil;
        Some(format!("{sigil}{number} {}", self.summary(number)?.title))
    }

    /// What can be changed about it. What this server or account cannot do
    /// is there too, and says why. A row that was just picked is not read
    /// yet: the list tells enough for all but an approval and the service's
    /// own actions.
    fn change_entries(&self, number: ChangeNumber) -> Vec<Entry<Message>> {
        let picked = self.picked.as_ref().filter(|p| p.number == number);
        let Some((picked, summary)) = picked.zip(self.summary(number)) else {
            return Vec::new();
        };
        let state = summary.state;
        if state == ChangeState::Merged {
            return Vec::new();
        }
        let entry = |key, label: &str, hint: &str, needs: Option<Capability>, write| match needs
            .and_then(|capability| self.why_not(capability))
        {
            Some(why) => Entry::item(key, label, why, Message::Refuse(why.to_owned())),
            None => Entry::item(key, label, hint, Message::Write(write)),
        };
        let mut entries = Vec::new();
        if state == ChangeState::Closed {
            entries.push(entry(
                'k',
                "reopen",
                "open it again",
                None,
                Write::SetState(ChangeState::Open),
            ));
            return entries;
        }
        let draft = Some(Capability::ToggleDraft);
        entries.push(if summary.draft {
            let hint = "ask for its review";
            entry(
                't',
                "mark as ready",
                hint,
                draft,
                Write::SetDraft(DraftState::Ready),
            )
        } else {
            let hint = "keep it from being merged for now";
            entry(
                't',
                "mark as draft",
                hint,
                draft,
                Write::SetDraft(DraftState::Draft),
            )
        });
        let approved = |r: &gf_hosting::model::Reviewer| r.verdict == ReviewState::Approved;
        let detail = picked.detail();
        if detail.is_some_and(|detail| detail.reviewers.iter().any(approved)) {
            entries.push(entry(
                'u',
                "take back approval",
                "withdraw your own approval",
                Some(Capability::WithdrawApproval),
                Write::WithdrawApproval,
            ));
        }
        entries.push(entry(
            'k',
            "close",
            "close it without merging",
            None,
            Write::SetState(ChangeState::Closed),
        ));
        entries
    }

    /// Keys on the list.
    pub fn nav(&self, n: Nav, t: &Tokens) -> Option<Moved<Message>> {
        if n.key == Key::Char('n') {
            return Some(Moved::message(Message::New));
        }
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
        if let Some(log) = self
            .picked
            .as_ref()
            .and_then(|picked| picked.log.as_ref())
            .filter(|_| self.section == Section::Checks)
        {
            let row = view::log_row_height(t);
            let page = log.scroll.height.max(row * 2.0) - row;
            let task = match n.key {
                Key::Up => nav::scroll_by(LOG_ID, -row),
                Key::Down => nav::scroll_by(LOG_ID, row),
                Key::PageUp => nav::scroll_by(LOG_ID, -page),
                Key::PageDown | Key::Space => nav::scroll_by(LOG_ID, page),
                Key::Home => nav::scroll_y(LOG_ID, 0.0),
                Key::End => nav::scroll_y(LOG_ID, f32::MAX),
                _ => return None,
            };
            return Some(Moved::stay().with_task(task));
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
    pub fn letter(&self, key: Key) -> Option<Message> {
        let picked = self.picked.as_ref()?;
        Some(match key {
            Key::Char('c') => Message::Composer,
            Key::Char('m') if self.is_open(picked) => Message::OpenPage,
            Key::Char('o') => Message::CheckOut,
            Key::Char('v') => Message::OpenPage,
            Key::Char('.') => Message::Others,
            Key::Char(digit @ '1'..='3') => {
                Message::Section(Section::ALL[digit as usize - '1' as usize])
            }
            _ => return None,
        })
    }
}

/// What `actions` a job has, or that it has none.
fn job_menu(job: &JobId, name: String, actions: &[HostAction]) -> Output {
    if actions.is_empty() {
        return Output::Refused(format!("nothing else can be done with {name} now"));
    }
    Output::Menu(Menu {
        title: name,
        entries: actions
            .iter()
            .zip('1'..='9')
            .map(|(action, key)| {
                let act = Message::Act(job.clone(), action.clone());
                Entry::item(key, action.label.clone(), action.hint.clone(), act)
            })
            .collect(),
    })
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
            code: None,
            spot: None,
            thread,
        })
        .collect()
}

/// What needs a look comes first.
fn failed_first(mut report: CheckReport) -> CheckReport {
    report.checks.sort_by_key(|check| match check.state {
        CheckState::Failed => 0,
        CheckState::Running => 1,
        CheckState::Manual => 2,
        CheckState::Cancelled => 3,
        CheckState::Passed => 4,
        CheckState::Skipped => 5,
    });
    report
}

fn check_out() -> Entry<Message> {
    let hint = "switch to its branch here";
    Entry::item('o', "checkout", hint, Message::CheckOut)
}
