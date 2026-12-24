//! Threads, comments and reviews.

use gf_hosting::HostingError;
use gf_hosting::model::*;
use gf_hosting::time::unix_seconds;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::project::{FULL_PAGE, Project};
use crate::wire::{WireDiffRefs, WireUser};
use crate::{explain, not_allowed};

#[derive(Debug, Deserialize)]
struct WireDiscussion {
    id: String,
    #[serde(default)]
    notes: Vec<WireNote>,
}

#[derive(Debug, Deserialize)]
struct WireNote {
    id: u64,
    body: String,
    author: WireUser,
    created_at: Option<String>,
    #[serde(default)]
    system: bool,
    #[serde(default)]
    resolvable: bool,
    #[serde(default)]
    resolved: bool,
    position: Option<WirePosition>,
}

#[derive(Debug, Deserialize)]
struct WirePosition {
    head_sha: Option<String>,
    old_path: Option<String>,
    new_path: Option<String>,
    old_line: Option<u32>,
    new_line: Option<u32>,
    line_range: Option<WireRange>,
}

#[derive(Debug, Deserialize)]
struct WireRange {
    start: Option<WireRangeEnd>,
}

#[derive(Debug, Deserialize)]
struct WireRangeEnd {
    old_line: Option<u32>,
    new_line: Option<u32>,
}

fn line_of(old: Option<u32>, new: Option<u32>) -> Option<DiffLine> {
    match (old, new) {
        (Some(old), Some(new)) => Some(DiffLine::Context { old, new }),
        (None, Some(new)) => Some(DiffLine::Added { new }),
        (Some(old), None) => Some(DiffLine::Removed { old }),
        (None, None) => None,
    }
}

impl WirePosition {
    /// `head` is the change's present head: GitLab moves the position of a
    /// thread along with each push until its lines are gone.
    fn place(self, head: Option<&str>) -> ThreadPlace {
        let outdated = head.is_some() && self.head_sha.as_deref() != head;
        let paths = match (self.old_path, self.new_path) {
            (Some(old), Some(new)) => Some((old, new)),
            (Some(path), None) | (None, Some(path)) => Some((path.clone(), path)),
            (None, None) => None,
        };
        let Some((old_path, new_path)) = paths else {
            return ThreadPlace::Change;
        };
        match line_of(self.old_line, self.new_line) {
            Some(line) if !outdated => ThreadPlace::Line(Anchor {
                old_path,
                new_path,
                start: self
                    .line_range
                    .and_then(|range| range.start)
                    .and_then(|start| line_of(start.old_line, start.new_line))
                    .filter(|start| *start != line),
                line,
            }),
            _ => ThreadPlace::File {
                path: new_path,
                outdated,
            },
        }
    }
}

/// The thread, unless it is GitLab's own notes ("added 2 commits").
fn thread_of(discussion: WireDiscussion, head: Option<&str>, change_url: &str) -> Option<Thread> {
    let mut notes: Vec<WireNote> = discussion.notes;
    notes.retain(|note| !note.system);
    let place = match notes.first_mut()?.position.take() {
        Some(position) => position.place(head),
        None => ThreadPlace::Change,
    };
    let mut resolvable = notes.iter().filter(|note| note.resolvable).peekable();
    let resolution = if resolvable.peek().is_none() {
        Resolution::None
    } else if resolvable.all(|note| note.resolved) {
        Resolution::Resolved
    } else {
        Resolution::Open
    };
    Some(Thread {
        id: ThreadId::new(discussion.id),
        place,
        hunk: None,
        resolution,
        takes_answers: true,
        comments: notes
            .into_iter()
            .map(|note| Comment {
                author: note.author.into(),
                body: note.body,
                created_at: note.created_at.as_deref().and_then(unix_seconds),
                web_url: Some(format!("{change_url}#note_{}", note.id)),
            })
            .collect(),
    })
}

/// Where a new thread goes. An unchanged line needs its number on both
/// sides, a changed one only its own.
fn position(refs: &DiffRefs, anchor: &Anchor) -> Value {
    fn lines(line: DiffLine) -> Value {
        match line {
            DiffLine::Added { new } => json!({ "new_line": new }),
            DiffLine::Removed { old } => json!({ "old_line": old }),
            DiffLine::Context { old, new } => json!({ "old_line": old, "new_line": new }),
        }
    }
    fn range_end(line: DiffLine) -> Value {
        let mut end = lines(line);
        match line {
            DiffLine::Added { .. } => end["type"] = json!("new"),
            DiffLine::Removed { .. } => end["type"] = json!("old"),
            DiffLine::Context { .. } => {}
        }
        end
    }
    let mut position = lines(anchor.line);
    position["position_type"] = json!("text");
    position["base_sha"] = json!(refs.base);
    position["start_sha"] = json!(refs.start);
    position["head_sha"] = json!(refs.head);
    position["old_path"] = json!(anchor.old_path);
    position["new_path"] = json!(anchor.new_path);
    if let Some(start) = anchor.start {
        position["line_range"] = json!({
            "start": range_end(start),
            "end": range_end(anchor.line),
        });
    }
    position
}

/// The three commits GitLab places a line comment by.
struct DiffRefs {
    base: String,
    start: String,
    head: String,
}

impl DiffRefs {
    /// GitLab fills them in a moment after the merge request is created.
    fn new(refs: Option<WireDiffRefs>) -> Result<Self, HostingError> {
        refs.and_then(|refs| {
            Some(Self {
                base: refs.base_sha?,
                start: refs.start_sha?,
                head: refs.head_sha?,
            })
        })
        .ok_or_else(|| {
            HostingError::Rejected(
                "GitLab is still preparing the diff; try again in a moment".into(),
            )
        })
    }
}

/// The requests of a review, one after another: what failed, and whether
/// anything arrived.
#[derive(Default)]
struct Sending {
    arrived: bool,
    problems: Vec<Problem>,
}

impl Sending {
    fn note(&mut self, what: &'static str, part: Unsent, result: Result<(), HostingError>) {
        match result {
            Ok(()) => self.arrived = true,
            Err(error) => self.problems.push(Problem {
                what,
                error: explain(error),
                unsent: Some(part),
            }),
        }
    }

    fn finish(mut self) -> Result<Done<()>, HostingError> {
        if !self.arrived && !self.problems.is_empty() {
            return Err(self.problems.swap_remove(0).error);
        }
        Ok(Done {
            value: (),
            problems: self.problems,
        })
    }
}

impl Project {
    pub(crate) async fn read_threads(
        &self,
        change: ChangeNumber,
    ) -> Result<Vec<Thread>, HostingError> {
        let request = self.merge_request(change).await?;
        let discussions: Vec<WireDiscussion> = self
            .call_change(Method::GET, change, &["discussions"])
            .query("per_page", FULL_PAGE)
            .all()
            .await?;
        let head = request.diff_refs.and_then(|refs| refs.head_sha);
        let mut threads: Vec<Thread> = discussions
            .into_iter()
            .filter_map(|discussion| thread_of(discussion, head.as_deref(), &request.web_url))
            .collect();
        threads.sort_by_key(|thread| thread.comments.first().and_then(|c| c.created_at));
        Ok(threads)
    }

    pub(crate) async fn post_comment(
        &self,
        change: ChangeNumber,
        body: &str,
    ) -> Result<(), HostingError> {
        self.call_change(Method::POST, change, &["notes"])
            .json(&json!({ "body": body }))
            .send()
            .await
    }

    pub(crate) async fn post_reply(
        &self,
        change: ChangeNumber,
        thread: &ThreadId,
        body: &str,
    ) -> Result<(), HostingError> {
        self.call_change(
            Method::POST,
            change,
            &["discussions", thread.as_str(), "notes"],
        )
        .json(&json!({ "body": body }))
        .send()
        .await
    }

    pub(crate) async fn set_resolved(
        &self,
        change: ChangeNumber,
        thread: &ThreadId,
        resolved: bool,
    ) -> Result<(), HostingError> {
        self.call_change(Method::PUT, change, &["discussions", thread.as_str()])
            .json(&json!({ "resolved": resolved }))
            .send()
            .await
    }

    /// Sends the verdict first: if that is refused nothing was sent, and
    /// the comments are still the user's to change.
    ///
    /// Comments go out as threads of their own, not as draft notes:
    /// publishing drafts could take along those begun on the website.
    pub(crate) async fn send_review(
        &self,
        change: ChangeNumber,
        review: &NewReview,
    ) -> Result<Done<()>, HostingError> {
        let request = self.merge_request_at(change, &review.head_sha).await?;
        if review.verdict == Verdict::Comment
            && review.comments.is_empty()
            && review.body.trim().is_empty()
        {
            return Err(HostingError::Rejected("the review is empty".into()));
        }
        let refs = if review.comments.is_empty() {
            None
        } else {
            Some(DiffRefs::new(request.diff_refs)?)
        };

        let mut sending = Sending::default();
        match review.verdict {
            Verdict::Comment => {}
            Verdict::Approve => {
                self.call_change(Method::POST, change, &["approve"])
                    .json(&json!({ "sha": review.head_sha }))
                    .send()
                    .await
                    .map_err(not_allowed("approve this merge request"))?;
                sending.arrived = true;
            }
            Verdict::RequestChanges => {
                self.request_changes(change).await?;
                sending.arrived = true;
                if !self.asked_for_changes(change).await {
                    sending.problems.push(Problem {
                        what: "request changes",
                        error: HostingError::Rejected(
                            "GitLab took it as a plain review; this account may not block the merge"
                                .into(),
                        ),
                        unsent: None,
                    });
                }
            }
        }
        if let Some(refs) = refs {
            for (i, comment) in review.comments.iter().enumerate() {
                let sent = self
                    .call_change(Method::POST, change, &["discussions"])
                    .json(&json!({
                        "body": comment.body,
                        "position": position(&refs, &comment.anchor),
                    }))
                    .send()
                    .await;
                sending.note("post a comment on a line", Unsent::Comment(i), sent);
            }
        }
        if !review.body.trim().is_empty() {
            let sent = self.post_comment(change, &review.body).await;
            sending.note("post the summary", Unsent::Body, sent);
        }
        sending.finish()
    }

    /// Sets the reviewer state alone. `ids: []` publishes no draft, but
    /// only from 19.7 on: an older server ignores it and publishes them
    /// all, so the version is checked right here.
    async fn request_changes(&self, change: ChangeNumber) -> Result<(), HostingError> {
        let support = self.read_support().await?;
        if let Some(why) = support.why_not(Capability::RequestChanges) {
            return Err(HostingError::Unsupported(why.to_owned()));
        }
        self.call_change(Method::POST, change, &["draft_notes", "bulk_publish"])
            .json(&json!({ "ids": [], "reviewer_state": "requested_changes" }))
            .send()
            .await
    }

    /// Whether the request took: GitLab quietly records `reviewed` for
    /// someone who may not ask for changes. Not being able to tell counts
    /// as yes.
    async fn asked_for_changes(&self, change: ChangeNumber) -> bool {
        #[derive(Deserialize)]
        struct Reviewer {
            user: WireUser,
            state: Option<String>,
        }
        let me = self.api.call(Method::GET, ["user"]).fetch::<WireUser>();
        let Ok(me) = me.await else { return true };
        let reviewers = self
            .call_change(Method::GET, change, &["reviewers"])
            .fetch::<Vec<Reviewer>>();
        let Ok(reviewers) = reviewers.await else {
            return true;
        };
        reviewers
            .iter()
            .find(|reviewer| reviewer.user.id == me.id)
            .is_some_and(|reviewer| reviewer.state.as_deref() == Some("requested_changes"))
    }

    pub(crate) async fn unapprove(&self, change: ChangeNumber) -> Result<(), HostingError> {
        self.call_change(Method::POST, change, &["unapprove"])
            .send()
            .await
            .map_err(|error| match error {
                HostingError::NotFound => {
                    HostingError::Rejected("there is no approval of yours to take back".into())
                }
                other => other,
            })
    }
}
