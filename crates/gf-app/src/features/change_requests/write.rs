//! What the view sends to the server.
//!
//! One thing at a time, and never again on its own: a request whose answer
//! was lost may have arrived. What was typed stays until the server has it,
//! and the open request is read again after every attempt, so that the
//! screen says what the server has.

use std::collections::HashMap;
use std::sync::Arc;

use gf_hosting::model::{
    ActionId, ActionInputs, Anchor, Capability, ChangeEdit, ChangeNumber, ChangeState, Comment,
    DiffLine, Done, DraftState, HostAction, JobId, LineComment, NewReview, Problem, Risk, Support,
    Terms, ThreadId, Unsent, User, UserId, Verdict,
};
use gf_hosting::{Hosting, HostingError};
use iced::Task;
use iced::widget::{markdown, text_editor};

use super::code::Excerpt;
use super::{Load, Message, Output, Section, State};
use crate::feature::Update;
use crate::features::diff_view::Role;
use crate::nav;

/// The box under the conversation, for a comment or a review's words.
pub const COMPOSER_ID: &str = "gf-change-request-composer";
/// The box for an answer in a thread.
pub const REPLY_ID: &str = "gf-change-request-reply";
/// The box for a comment on lines of the diff.
pub const LINES_ID: &str = "gf-change-request-lines";

/// Where a text being written goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Draft {
    /// A comment on the request, or the words of a review.
    Comment,
    Reply(ThreadId),
    /// A comment on the lines last chosen in the diff.
    Lines,
}

/// Something to do on the server.
#[derive(Debug, Clone)]
pub enum Write {
    Comment,
    Reply(ThreadId),
    Review(Verdict),
    WithdrawApproval,
    Resolve(ThreadId),
    Reopen(ThreadId),
    SetDraft(DraftState),
    /// Closes or reopens it.
    SetState(ChangeState),
    Retry(JobId),
    /// What only this service offers for a job.
    Action {
        job: JobId,
        id: ActionId,
        label: String,
        inputs: ActionInputs,
    },
}

impl Write {
    /// The text it sends, which is dropped once the server has it.
    fn draft(&self) -> Option<Draft> {
        match self {
            Self::Comment | Self::Review(_) => Some(Draft::Comment),
            Self::Reply(thread) => Some(Draft::Reply(thread.clone())),
            _ => None,
        }
    }

    /// Whether it sends the comments collected on lines.
    fn sends_lines(&self) -> bool {
        matches!(self, Self::Comment | Self::Review(_))
    }

    /// What went wrong, before the server's own words.
    fn failed(&self) -> String {
        let what = match self {
            Self::Comment => "send the comment",
            Self::Reply(_) => "send the reply",
            Self::Review(_) => "send the review",
            Self::WithdrawApproval => "take the approval back",
            Self::Resolve(_) => "resolve the thread",
            Self::Reopen(_) => "reopen the thread",
            Self::SetDraft(_) => "change its draft state",
            Self::SetState(ChangeState::Closed) => "close it",
            Self::SetState(_) => "reopen it",
            Self::Retry(_) => "run the job again",
            Self::Action { label, .. } => return format!("could not {label}"),
        };
        format!("could not {what}")
    }
}

/// A comment on lines, waiting to go out with the review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineDraft {
    pub comment: LineComment,
    /// The head the lines were read at.
    pub head_sha: String,
    pub code: Option<Excerpt>,
}

/// The lines the open box is about.
#[derive(Debug, Clone)]
pub(super) struct Chosen {
    pub number: ChangeNumber,
    pub anchor: Anchor,
    /// The head they were read at.
    head_sha: String,
    pub code: Option<Excerpt>,
    /// The comment as it was before it was opened again to change it.
    before: Option<LineDraft>,
    /// What was typed for other lines and left, to go on with after this.
    aside: Option<text_editor::Content>,
}

/// What the server did.
#[derive(Debug, Clone)]
pub struct Written {
    /// Said in the status line.
    pub note: String,
    /// Parts that failed though the rest was done.
    pub problems: Vec<Problem>,
}

impl Written {
    fn new(note: impl Into<String>) -> Self {
        Self {
            note: note.into(),
            problems: Vec::new(),
        }
    }

    fn with<T>(note: impl Into<String>, done: Done<T>) -> Self {
        Self {
            problems: done.problems,
            ..Self::new(note)
        }
    }
}

#[derive(Debug)]
struct Sending {
    id: u64,
    number: ChangeNumber,
    write: Write,
    /// How many of the comments on lines went along: the first ones. Those
    /// kept meanwhile come after them.
    lines: usize,
}

/// Why the last attempt failed, shown until the next one.
#[derive(Debug)]
pub(super) struct Failure {
    pub number: ChangeNumber,
    pub text: String,
    pub error: HostingError,
}

/// What is being written and sent. It outlives a new connection to the
/// same project (another token), so nothing typed is lost to it.
#[derive(Debug, Default)]
pub(super) struct Writing {
    drafts: HashMap<(ChangeNumber, Draft), text_editor::Content>,
    lines: HashMap<ChangeNumber, Vec<LineDraft>>,
    pub chosen: Option<Chosen>,
    /// The request whose box for a comment or a review is open. It is one
    /// line otherwise, to leave the room to what is read.
    pub composing: Option<ChangeNumber>,
    /// The thread whose reply box is open.
    pub replying: Option<ThreadId>,
    sending: Option<Sending>,
    pub failure: Option<Failure>,
    /// Never starts over: the answer to a send for the last project may
    /// still come.
    last_id: u64,
}

impl Writing {
    /// Nothing written, for another project.
    pub fn for_another_project(self) -> Self {
        Self {
            last_id: self.last_id,
            ..Self::default()
        }
    }

    pub fn text(&self, number: ChangeNumber, draft: &Draft) -> String {
        self.drafts
            .get(&(number, draft.clone()))
            .map(|content| content.text().trim_end().to_owned())
            .unwrap_or_default()
    }

    pub fn content(&self, number: ChangeNumber, draft: &Draft) -> Option<&text_editor::Content> {
        self.drafts.get(&(number, draft.clone()))
    }

    pub fn lines(&self, number: ChangeNumber) -> &[LineDraft] {
        self.lines.get(&number).map_or(&[], Vec::as_slice)
    }

    fn keep(&mut self, number: ChangeNumber, line: LineDraft) {
        self.lines.entry(number).or_default().push(line);
    }

    pub fn busy(&self) -> bool {
        self.sending.is_some()
    }

    /// Takes the box for lines away. What was typed for other lines before
    /// is back in its place, for the next ones.
    fn take_chosen(&mut self) -> Option<Chosen> {
        let mut chosen = self.chosen.take()?;
        if let Some(aside) = chosen.aside.take() {
            self.drafts.insert((chosen.number, Draft::Lines), aside);
        }
        Some(chosen)
    }

    /// The box for lines is wanted for `number`. One that is open on
    /// another request closes: a comment that was kept there is kept
    /// again, as it reads now.
    fn leave_other(&mut self, number: ChangeNumber) {
        let Some(other) = self.chosen.as_ref().map(|chosen| chosen.number) else {
            return;
        };
        if other == number {
            return;
        }
        let body = self.text(other, &Draft::Lines);
        if self.chosen.as_ref().is_some_and(|c| c.before.is_some()) {
            self.drafts.remove(&(other, Draft::Lines));
        }
        let before = self.take_chosen().and_then(|chosen| chosen.before);
        if let Some(mut line) = before {
            if !body.trim().is_empty() {
                line.comment.body = body;
            }
            self.keep(other, line);
        }
    }

    /// Whether `draft` is on its way: typing in it would be lost.
    pub fn is_sending(&self, number: ChangeNumber, draft: &Draft) -> bool {
        self.sending.as_ref().is_some_and(|sending| {
            sending.number == number && sending.write.draft().as_ref() == Some(draft)
        })
    }

    /// There must be a content to draw an editor of.
    fn open(&mut self, number: ChangeNumber, draft: Draft) {
        self.drafts.entry((number, draft)).or_default();
    }
}

/// The box for an answer with its buttons.
pub(super) fn reply_box_id() -> iced::widget::Id {
    iced::widget::Id::new("gf-change-request-reply-box")
}

fn number_of(line: DiffLine) -> u32 {
    match line {
        DiffLine::Added { new } | DiffLine::Context { new, .. } => new,
        DiffLine::Removed { old } => old,
    }
}

/// `Lines 12–14`, for a comment drawn under the last of them: which others
/// it is on cannot be seen there. `None` when it is on that one alone.
pub(super) fn lines_above(anchor: &Anchor) -> Option<String> {
    let (first, last) = (number_of(anchor.start?), number_of(anchor.line));
    (first != last).then(|| format!("Lines {first}–{last}"))
}

/// `src/lib.rs:12`, `src/lib.rs:12–14`; the old side says so.
pub(super) fn place(anchor: &Anchor) -> String {
    let (path, side) = match anchor.line {
        DiffLine::Removed { .. } => (&anchor.old_path, " (removed)"),
        _ => (&anchor.new_path, ""),
    };
    let last = number_of(anchor.line);
    match anchor.start.map(number_of) {
        Some(first) if first != last => format!("{path}:{first}–{last}{side}"),
        _ => format!("{path}:{last}{side}"),
    }
}

/// A change the user is asked about before it is sent.
#[derive(Debug, Clone)]
pub struct Question {
    pub title: String,
    pub body: Vec<String>,
    pub label: String,
    /// It removes something.
    pub deletes: bool,
    /// What it wants to know: the key, the label, the placeholder.
    pub fields: Vec<(String, String, String)>,
    pub number: ChangeNumber,
    pub write: Write,
}

/// What goes along with a [`Write`].
struct Parcel {
    text: String,
    head_sha: String,
    lines: Vec<LineComment>,
}

async fn send(
    host: Arc<dyn Hosting>,
    number: ChangeNumber,
    write: Write,
    parcel: Parcel,
) -> Result<Written, HostingError> {
    let Terms { sigil, .. } = host.terms();
    let Parcel {
        text,
        head_sha,
        lines,
    } = parcel;
    let review = |verdict| NewReview {
        verdict,
        body: text.clone(),
        head_sha: head_sha.clone(),
        comments: lines.clone(),
    };
    Ok(match &write {
        Write::Comment if lines.is_empty() => {
            host.comment(number, &text).await?;
            Written::new("comment sent")
        }
        Write::Comment => Written::with(
            "review sent",
            host.submit_review(number, &review(Verdict::Comment))
                .await?,
        ),
        Write::Review(verdict) => {
            let note = match verdict {
                Verdict::Comment => "review sent",
                Verdict::Approve => "approved",
                Verdict::RequestChanges => "asked for changes",
            };
            Written::with(note, host.submit_review(number, &review(*verdict)).await?)
        }
        Write::Reply(thread) => {
            host.reply(number, thread, &text).await?;
            Written::new("reply sent")
        }
        Write::WithdrawApproval => {
            host.withdraw_approval(number).await?;
            Written::new("approval taken back")
        }
        Write::Resolve(thread) => {
            host.resolve_thread(number, thread).await?;
            Written::new("thread resolved")
        }
        Write::Reopen(thread) => {
            host.reopen_thread(number, thread).await?;
            Written::new("thread reopened")
        }
        Write::SetDraft(state) => {
            host.set_draft(number, *state).await?;
            Written::new(match state {
                DraftState::Draft => "marked as a draft",
                DraftState::Ready => "marked as ready for review",
            })
        }
        Write::SetState(state) => {
            let edit = ChangeEdit {
                state: Some(*state),
                ..ChangeEdit::default()
            };
            let done = host.edit_change(number, &edit).await?;
            let word = match state {
                ChangeState::Closed => "closed",
                _ => "reopened",
            };
            Written::with(format!("{word} {sigil}{number}"), done)
        }
        Write::Retry(job) => {
            host.retry_job(job).await?;
            Written::new("the job runs again")
        }
        Write::Action {
            job, id, inputs, ..
        } => Written::new(host.run_action(job, id, inputs).await?),
    })
}

impl State {
    /// Why `capability` is not there; `None` when it is, or when the server
    /// did not say (it then answers for itself).
    pub(super) fn why_not(&self, capability: Capability) -> Option<&str> {
        self.support.as_ref()?.why_not(capability)
    }

    pub(super) fn supported(&mut self, link: u64, answer: Result<Support, HostingError>) {
        if link != self.link_id {
            return;
        }
        match answer {
            Ok(support) => self.support = Some(support),
            Err(error) => tracing::debug!(%error, "the server did not tell what it supports"),
        }
    }

    /// Typing in a box.
    pub(super) fn compose(&mut self, draft: Draft, action: text_editor::Action) {
        let Some(number) = self.picked.as_ref().map(|picked| picked.number) else {
            return;
        };
        // On its way: what is changed now would be dropped with the rest.
        if action.is_edit() && self.writing.is_sending(number, &draft) {
            return;
        }
        self.writing.open(number, draft.clone());
        if let Some(content) = self.writing.drafts.get_mut(&(number, draft)) {
            content.perform(action);
        }
    }

    /// The boxes the picked request needs to be drawn.
    pub(super) fn open_composer(&mut self) {
        if let Some(picked) = &self.picked {
            self.writing.open(picked.number, Draft::Comment);
        }
    }

    pub(super) fn reply_to(&mut self, thread: Option<ThreadId>) -> Task<Message> {
        let left = std::mem::replace(&mut self.writing.replying, thread.clone());
        let Some(picked) = &self.picked else {
            return Task::none();
        };
        let number = picked.number;
        // A quote nothing was added to is not worth keeping.
        if let Some(left) = left.filter(|left| Some(left) != thread.as_ref()) {
            let draft = Draft::Reply(left);
            if !self.answered(number, &draft) {
                self.writing.drafts.remove(&(number, draft));
            }
        }
        let Some(thread) = thread else {
            return Task::none();
        };
        let quote = self.quote_for(&thread);
        let draft = Draft::Reply(thread);
        self.writing.open(number, draft.clone());
        if let Some(quote) = quote
            && let Some(content) = self.writing.drafts.get_mut(&(number, draft))
            && content.text().trim().is_empty()
        {
            *content = text_editor::Content::with_text(&quote);
            content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
        // Opened at the bottom edge, the box would be cut off. Only one of
        // the two lists is on screen.
        let lists = [super::BODY_ID, Role::Request.list_id()];
        let shown = lists.map(|list| nav::reveal_piece(list, reply_box_id(), 0.0));
        let focus = iced::widget::operation::focus(REPLY_ID);
        Task::batch([focus].into_iter().chain(shown))
    }

    /// What an answer to `thread` starts with where the server would not
    /// keep it under the thread: the words it answers.
    fn quote_for(&self, thread: &ThreadId) -> Option<String> {
        let threads = self.picked.as_ref()?.threads();
        let shown = threads.iter().find(|shown| shown.thread.id == *thread)?;
        if shown.thread.takes_answers {
            return None;
        }
        let comment = shown.thread.comments.last()?;
        let mut quote = String::new();
        for line in comment.body.trim().lines() {
            quote.push_str(if line.is_empty() { ">" } else { "> " });
            quote.push_str(line);
            quote.push('\n');
        }
        quote.push('\n');
        Some(quote)
    }

    /// Whether the box for an answer has words of the user's own.
    pub(super) fn answered(&self, number: ChangeNumber, draft: &Draft) -> bool {
        let text = self.writing.text(number, draft);
        let text = text.trim();
        let Draft::Reply(thread) = draft else {
            return !text.is_empty();
        };
        let quote = self.quote_for(thread).unwrap_or_default();
        !text.is_empty() && text != quote.trim()
    }

    /// Shows what was just sent, before the server is read again.
    fn show_sent(&mut self, number: ChangeNumber, write: &Write, text: String) {
        let me = self.link.as_ref().and_then(|link| link.accounts.first());
        let me = me.map(|account| account.username.clone());
        let Some(picked) = self.picked.as_mut().filter(|p| p.number == number) else {
            return;
        };
        match write {
            Write::Reply(thread) => {
                let Load::Ready(threads) = &mut picked.threads else {
                    return;
                };
                let Some(shown) = threads.iter_mut().find(|s| s.thread.id == *thread) else {
                    return;
                };
                if !shown.thread.takes_answers {
                    picked.to_end = true;
                    return;
                }
                let Some(me) = me else {
                    return;
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|now| i64::try_from(now.as_secs()).ok());
                self.notes_old = true;
                shown.bodies.push(markdown::Content::parse(&text));
                shown.thread.comments.push(Comment {
                    author: User {
                        id: UserId::new(me.clone()),
                        login: me.clone(),
                        name: me,
                    },
                    body: text,
                    created_at: now,
                    web_url: None,
                });
            }
            Write::Comment | Write::Review(_) => picked.to_end = !text.trim().is_empty(),
            _ => {}
        }
    }

    /// Opens the box for a comment on lines chosen in the diff.
    pub(super) fn comment_on(&mut self, anchor: Anchor) -> Update<Message, Output> {
        let Some(picked) = &self.picked else {
            return Update::none();
        };
        let (number, range) = (picked.number, &picked.range);
        // The lines are those of the diff on screen, which may be older
        // than what was read since.
        let Load::Ready((_, head)) = range else {
            return Update::none();
        };
        let code = picked.excerpt(&anchor);
        let spot = picked.spot(&anchor);
        let head_sha = head.to_string();
        self.writing.leave_other(number);
        // Other lines for the words that are in the box.
        let (before, aside) = match self.writing.chosen.take() {
            Some(chosen) => (chosen.before, chosen.aside),
            None => (None, None),
        };
        self.writing.chosen = Some(Chosen {
            number,
            anchor,
            head_sha,
            code,
            before,
            aside,
        });
        self.writing.open(number, Draft::Lines);
        self.notes_old = true;
        Update {
            task: iced::widget::operation::focus(LINES_ID),
            output: spot.map(|spot| Output::ShowLine(spot.key())),
        }
    }

    /// Keeps the comment on lines for the review.
    pub(super) fn keep_lines(&mut self) {
        let Some(chosen) = &self.writing.chosen else {
            return;
        };
        let number = chosen.number;
        let body = self.writing.text(number, &Draft::Lines);
        if body.trim().is_empty() {
            return;
        }
        self.writing.drafts.remove(&(number, Draft::Lines));
        let Some(chosen) = self.writing.take_chosen() else {
            return;
        };
        self.writing.keep(
            number,
            LineDraft {
                comment: LineComment {
                    anchor: chosen.anchor,
                    body,
                },
                head_sha: chosen.head_sha,
                code: chosen.code,
            },
        );
        self.notes_old = true;
    }

    /// Closes the box for lines. A comment that was kept before stays as
    /// it was; what was typed for new lines waits for the next ones.
    pub(super) fn close_lines(&mut self) {
        let Some(chosen) = &self.writing.chosen else {
            return;
        };
        if chosen.before.is_some() {
            let number = chosen.number;
            self.writing.drafts.remove(&(number, Draft::Lines));
        }
        let Some(chosen) = self.writing.take_chosen() else {
            return;
        };
        if let Some(before) = chosen.before {
            self.writing.keep(chosen.number, before);
        }
        self.notes_old = true;
    }

    /// Opens a kept comment on lines again, at its lines.
    pub(super) fn edit_line(&mut self, index: usize) -> Update<Message, Output> {
        let Some(number) = self.picked.as_ref().map(|picked| picked.number) else {
            return Update::none();
        };
        if self.writing.is_sending(number, &Draft::Comment) {
            return Update::output(Output::Refused("it is being sent".into()));
        }
        if self.lines_open().is_some() {
            return Update::output(Output::Refused(
                "finish the comment on lines that is open in files first".into(),
            ));
        }
        if index >= self.writing.lines(number).len() {
            return Update::none();
        }
        self.writing.leave_other(number);
        let lines = self.writing.lines.entry(number).or_default();
        let before = lines.remove(index);
        let anchor = before.comment.anchor.clone();
        let mut content = text_editor::Content::with_text(&before.comment.body);
        content.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let left = self.writing.drafts.insert((number, Draft::Lines), content);
        let aside = left.filter(|left| !left.text().trim().is_empty());
        self.writing.chosen = Some(Chosen {
            number,
            anchor: anchor.clone(),
            head_sha: before.head_sha.clone(),
            code: before.code.clone(),
            before: Some(before),
            aside,
        });
        self.notes_old = true;
        let shown = self.show_in_files(anchor);
        Update {
            task: Task::batch([shown.task, iced::widget::operation::focus(LINES_ID)]),
            output: shown.output,
        }
    }

    /// The box for lines, when it is about the picked request.
    pub(super) fn lines_open(&self) -> Option<&Chosen> {
        let picked = self.picked.as_ref()?;
        let chosen = self.writing.chosen.as_ref()?;
        (chosen.number == picked.number).then_some(chosen)
    }

    pub(super) fn drop_line(&mut self, index: usize) {
        let Some(number) = self.picked.as_ref().map(|picked| picked.number) else {
            return;
        };
        let sending = self.writing.is_sending(number, &Draft::Comment);
        if let Some(lines) = self.writing.lines.get_mut(&number)
            && index < lines.len()
            && !sending
        {
            lines.remove(index);
            self.notes_old = true;
        }
    }

    /// Why the comment or the review cannot go out now.
    pub(super) fn review_blocked(&self, verdict: Option<Verdict>) -> Option<String> {
        let Some(picked) = &self.picked else {
            return Some("nothing is open".into());
        };
        let Some(detail) = picked.detail() else {
            return Some("not loaded yet".into());
        };
        if self.writing.busy() {
            return Some("sending…".into());
        }
        let number = picked.number;
        let lines = self.writing.lines(number);
        if lines.iter().any(|l| l.head_sha != detail.branches.head_sha) {
            return Some(
                "the branch moved: a comment on lines is about an older version. Remove it and \
                 comment again"
                    .into(),
            );
        }
        let empty = self.writing.text(number, &Draft::Comment).trim().is_empty();
        match verdict {
            None | Some(Verdict::Comment) if empty && lines.is_empty() => {
                Some("write something first".into())
            }
            Some(Verdict::RequestChanges) => {
                if let Some(why) = self.why_not(Capability::RequestChanges) {
                    return Some(why.to_owned());
                }
                empty.then(|| "say what should change first".into())
            }
            _ => None,
        }
    }

    /// Does `write` to the picked request, asking first when it changes
    /// more than words.
    pub(super) fn write(&mut self, write: Write) -> Update<Message, Output> {
        let Some(number) = self.picked.as_ref().map(|picked| picked.number) else {
            return Update::none();
        };
        match self.question(number, &write) {
            Some(question) => Update::output(Output::Ask(Box::new(question))),
            None => self.start(number, write),
        }
    }

    /// What to ask before `write`. A text is its own question: it was
    /// written and sent on purpose. So is resolving a thread, which its
    /// button takes back.
    fn question(&self, number: ChangeNumber, write: &Write) -> Option<Question> {
        let terms = self.link.as_ref()?.terms;
        let name = format!("{} {}{number}", terms.change, terms.sigil);
        let ask = |title: &str, body: Vec<String>, label: &str| Question {
            title: title.into(),
            body,
            label: label.into(),
            deletes: false,
            fields: Vec::new(),
            number,
            write: write.clone(),
        };
        Some(match write {
            Write::WithdrawApproval => ask(
                "Take back approval",
                vec![format!("Take your approval of {name} back?")],
                "Take back",
            ),
            Write::SetDraft(DraftState::Draft) => ask(
                "Mark as draft",
                vec![
                    format!("Mark {name} as a draft?"),
                    "It cannot be merged until it is ready again.".into(),
                ],
                "Mark as draft",
            ),
            Write::SetDraft(DraftState::Ready) => ask(
                "Ready for review",
                vec![
                    format!("Mark {name} as ready for review?"),
                    "Its reviewers are told.".into(),
                ],
                "Mark as ready",
            ),
            Write::SetState(ChangeState::Closed) => ask(
                "Close",
                vec![
                    format!("Close {name} without merging it?"),
                    "Its branch stays, and it can be reopened.".into(),
                ],
                "Close it",
            ),
            Write::SetState(_) => ask("Reopen", vec![format!("Reopen {name}?")], "Reopen"),
            Write::Retry(_) => ask(
                "Run again",
                vec!["Run this job again on the server?".into()],
                "Run again",
            ),
            _ => return None,
        })
    }

    /// Offers `action`, asking as its risk says.
    pub(super) fn act(&mut self, job: JobId, action: &HostAction) -> Update<Message, Output> {
        let Some(number) = self.picked.as_ref().map(|picked| picked.number) else {
            return Update::none();
        };
        let write = Write::Action {
            job,
            id: action.id.clone(),
            label: action.label.clone(),
            inputs: ActionInputs::new(),
        };
        if action.risk == Risk::Safe && action.fields.is_empty() {
            return self.start(number, write);
        }
        let mut title = action.label.clone();
        if let Some(first) = title.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let mut hint = action.hint.clone();
        if let Some(first) = hint.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        Update::output(Output::Ask(Box::new(Question {
            label: title.clone(),
            title,
            body: vec![format!("{hint}?")],
            deletes: action.risk == Risk::Delete,
            fields: action
                .fields
                .iter()
                .map(|f| (f.key.to_owned(), f.label.clone(), f.placeholder.clone()))
                .collect(),
            number,
            write,
        })))
    }

    /// Sends it now.
    pub(super) fn start(&mut self, number: ChangeNumber, write: Write) -> Update<Message, Output> {
        let Some(host) = self.host() else {
            return Update::output(Output::Refused("not connected to the server".into()));
        };
        if self.writing.busy() {
            return Update::output(Output::Refused("still sending the last one".into()));
        }
        let blocked = match &write {
            Write::Comment => self.review_blocked(None),
            Write::Review(verdict) => self.review_blocked(Some(*verdict)),
            _ => None,
        };
        if let Some(why) = blocked {
            return Update::output(Output::Refused(why));
        }
        let detail = self
            .picked
            .as_ref()
            .filter(|picked| picked.number == number)
            .and_then(|picked| picked.detail());
        let text = write
            .draft()
            .map(|draft| self.writing.text(number, &draft))
            .unwrap_or_default();
        if let Write::Reply(thread) = &write
            && !self.answered(number, &Draft::Reply(thread.clone()))
        {
            return Update::none();
        }
        let parcel = Parcel {
            text,
            head_sha: detail.map_or_else(String::new, |d| d.branches.head_sha.clone()),
            lines: if write.sends_lines() {
                self.writing
                    .lines(number)
                    .iter()
                    .map(|line| line.comment.clone())
                    .collect()
            } else {
                Vec::new()
            },
        };
        self.writing.last_id += 1;
        let id = self.writing.last_id;
        self.writing.failure = None;
        self.writing.sending = Some(Sending {
            id,
            number,
            write: write.clone(),
            lines: parcel.lines.len(),
        });
        Update::task(Task::perform(
            send(host, number, write, parcel),
            move |result| Message::Wrote(id, result),
        ))
    }

    /// The answer to [`Self::start`].
    pub(super) fn wrote(
        &mut self,
        id: u64,
        result: Result<Written, HostingError>,
    ) -> Update<Message, Output> {
        let sending = match self.writing.sending.take() {
            Some(sending) if sending.id == id => sending,
            other => {
                self.writing.sending = other;
                return Update::none();
            }
        };
        let Sending {
            number,
            write,
            lines: sent_lines,
            ..
        } = sending;
        let output = match result {
            Ok(written) => {
                let text = write
                    .draft()
                    .map(|draft| self.writing.text(number, &draft))
                    .unwrap_or_default();
                self.sent(number, &write, sent_lines, &written);
                self.show_sent(number, &write, text);
                if sent_lines > 0
                    && let Some(picked) = &mut self.picked
                {
                    picked.to_end = picked.number == number;
                }
                Output::Wrote(Box::new(written))
            }
            Err(error) => {
                let text = write.failed();
                // Its answer was lost, not the request itself.
                let unsure = matches!(
                    error,
                    HostingError::Unavailable(_) | HostingError::Unexpected(_)
                );
                let text = if unsure {
                    format!(
                        "{text}, or the answer was lost: look whether it arrived before trying again"
                    )
                } else {
                    text
                };
                let note = text.clone();
                self.writing.failure = Some(Failure {
                    number,
                    text,
                    error,
                });
                Output::Refused(note)
            }
        };
        let shown = self.picked.as_ref().map(|picked| picked.number);
        let mut tasks = Vec::new();
        if shown == Some(number) {
            tasks.push(self.load_picked());
        }
        let listed = matches!(write, Write::SetState(_));
        if listed && matches!(output, Output::Wrote(_)) {
            tasks.push(self.list(None));
        }
        Update {
            task: Task::batch(tasks),
            output: Some(output),
        }
    }

    /// Drops what the server has now. What it refused stays, and only
    /// that: sent again, the rest would be there twice.
    fn sent(&mut self, number: ChangeNumber, write: &Write, lines: usize, written: &Written) {
        let problems = &written.problems;
        if let Some(problem) = problems.first() {
            self.writing.failure = Some(Failure {
                number,
                text: format!("{}, but could not {}", written.note, problem.what),
                error: problem.error.clone(),
            });
        }
        let refused = |part| problems.iter().any(|problem| problem.unsent == Some(part));
        if let Some(draft) = write.draft()
            && !refused(Unsent::Body)
        {
            self.writing.drafts.remove(&(number, draft.clone()));
            if draft == Draft::Comment {
                self.writing.open(number, Draft::Comment);
                // The box of another request may be the open one by now.
                if self.writing.composing == Some(number) {
                    self.writing.composing = None;
                }
            }
        }
        if let Write::Reply(thread) = write
            && self.writing.replying.as_ref() == Some(thread)
        {
            self.writing.replying = None;
        }
        if lines > 0
            && let Some(kept) = self.writing.lines.get_mut(&number)
        {
            let mut i = 0;
            kept.retain(|_| {
                let stays = i >= lines || refused(Unsent::Comment(i));
                i += 1;
                stays
            });
            self.notes_old = true;
        }
    }

    /// `c`: to the box for a comment or a review.
    pub(super) fn focus_composer(&mut self) -> Update<Message, Output> {
        self.open_composer();
        self.section = Section::Overview;
        self.writing.composing = self.picked.as_ref().map(|picked| picked.number);
        let load = self.load_section();
        Update {
            task: Task::batch([load.task, iced::widget::operation::focus(COMPOSER_ID)]),
            output: load.output,
        }
    }
}

#[cfg(test)]
mod tests {
    use gf_hosting::model::{Resolution, Thread, ThreadPlace};

    use super::super::{Picked, shown_threads};
    use super::*;

    #[test]
    fn a_comment_under_its_last_line_names_the_others() {
        let on = |start: Option<u32>, new| Anchor {
            old_path: "a.rs".into(),
            new_path: "a.rs".into(),
            start: start.map(|new| DiffLine::Added { new }),
            line: DiffLine::Added { new },
        };
        assert_eq!(lines_above(&on(Some(3), 5)).as_deref(), Some("Lines 3–5"));
        assert_eq!(lines_above(&on(Some(5), 5)), None);
        assert_eq!(lines_above(&on(None, 5)), None);
        assert_eq!(place(&on(Some(3), 5)), "a.rs:3–5");
    }

    #[test]
    fn an_answer_the_server_keeps_no_thread_for_quotes_what_it_is_to() {
        let number = ChangeNumber(7);
        let ann = User {
            id: UserId::new("2"),
            login: "ann".into(),
            name: "Ann".into(),
        };
        let thread = Thread {
            id: ThreadId::new("c"),
            place: ThreadPlace::Change,
            hunk: None,
            resolution: Resolution::None,
            takes_answers: false,
            comments: vec![Comment {
                author: ann,
                body: "Why?\n\nIt works.".into(),
                created_at: None,
                web_url: None,
            }],
        };
        let mut picked = Picked::new(number);
        picked.threads = Load::Ready(shown_threads(vec![thread]));
        let mut state = State {
            picked: Some(picked),
            ..State::default()
        };
        let id = ThreadId::new("c");
        let draft = Draft::Reply(id.clone());

        let _ = state.reply_to(Some(id.clone()));
        let quote = "> Why?\n>\n> It works.";
        assert_eq!(state.writing.text(number, &draft).trim(), quote);
        assert!(!state.answered(number, &draft), "only the quote");

        let word = text_editor::Edit::Paste(Arc::new("Yes".into()));
        state.compose(draft.clone(), text_editor::Action::Edit(word));
        assert!(state.answered(number, &draft));
        assert!(state.writing.text(number, &draft).contains("works.\n\nYes"));

        // Left with words of one's own, it is as it was.
        let _ = state.reply_to(None);
        let _ = state.reply_to(Some(id));
        assert!(state.writing.text(number, &draft).contains("works.\n\nYes"));
    }
}
