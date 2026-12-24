//! Review threads, comments and verdicts.

use gf_hosting::HostingError;
use gf_hosting::model::*;
use gf_hosting::time::unix_seconds;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::changes::expect_head;
use crate::project::Project;
use crate::wire;

/// A guard against a server whose pages never end.
const MAX_PAGES: usize = 50;

/// One page of each kind of comment; a kind already read to its end is left
/// out of the next request.
const CONVERSATION: &str = "query($owner: String!, $name: String!, $number: Int!, \
$threads: Boolean!, $threadsAfter: String, $comments: Boolean!, $commentsAfter: String, \
$reviews: Boolean!, $reviewsAfter: String) {
  repository(owner: $owner, name: $name) { pullRequest(number: $number) {
    reviewThreads(first: 50, after: $threadsAfter) @include(if: $threads) {
      pageInfo { hasNextPage endCursor }
      nodes {
        id isResolved isOutdated path line startLine diffSide startDiffSide subjectType
        comments(first: 50) {
          pageInfo { hasNextPage endCursor }
          nodes { fullDatabaseId state body createdAt url diffHunk author { login } }
        }
      }
    }
    comments(first: 100, after: $commentsAfter) @include(if: $comments) {
      pageInfo { hasNextPage endCursor }
      nodes { id body createdAt url author { login } }
    }
    reviews(first: 100, after: $reviewsAfter) @include(if: $reviews) {
      pageInfo { hasNextPage endCursor }
      nodes { id state body createdAt: submittedAt url author { login } }
    }
  } }
}";

const THREAD_COMMENTS: &str = "query($id: ID!, $after: String) {
  node(id: $id) { ... on PullRequestReviewThread {
    comments(first: 100, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes { fullDatabaseId state body createdAt url diffHunk author { login } }
    }
  } }
}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

impl<T> Connection<T> {
    /// Where the next page starts; `None` after the last.
    fn next(&self) -> Option<String> {
        self.page_info
            .end_cursor
            .clone()
            .filter(|_| self.page_info.has_next_page)
    }
}

#[derive(Deserialize)]
struct ConversationAnswer {
    repository: Option<RepositoryNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryNode {
    pull_request: Option<Conversation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Conversation {
    review_threads: Option<Connection<ThreadNode>>,
    comments: Option<Connection<CommentNode>>,
    reviews: Option<Connection<CommentNode>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadNode {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u32>,
    start_line: Option<u32>,
    diff_side: Option<String>,
    start_diff_side: Option<String>,
    subject_type: String,
    comments: Connection<CommentNode>,
}

#[derive(Deserialize)]
struct ThreadAnswer {
    node: Option<ThreadPage>,
}

#[derive(Deserialize)]
struct ThreadPage {
    comments: Connection<CommentNode>,
}

/// A comment of any kind, or a review with its text.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentNode {
    #[serde(default)]
    id: String,
    /// A 64-bit number, written as text.
    full_database_id: Option<Value>,
    state: Option<String>,
    body: String,
    created_at: Option<String>,
    url: Option<String>,
    /// Only a comment on lines has one.
    diff_hunk: Option<String>,
    author: Option<wire::User>,
}

impl CommentNode {
    /// The user's own draft, which nobody else sees yet.
    fn is_draft(&self) -> bool {
        self.state.as_deref() == Some("PENDING")
    }
}

impl From<CommentNode> for Comment {
    fn from(node: CommentNode) -> Self {
        Self {
            author: wire::user_or_ghost(node.author),
            body: node.body,
            created_at: node.created_at.as_deref().and_then(unix_seconds),
            web_url: node.url,
        }
    }
}

/// What a [`ThreadId`] says: GitHub resolves threads by node and answers
/// them by their first comment, and has neither for the rest.
enum Place<'a> {
    Lines { node: &'a str, comment: &'a str },
    General,
}

const LINES: &str = "lines";
const GENERAL: &str = "general";

fn place_of(thread: &ThreadId) -> Result<Place<'_>, HostingError> {
    let mut parts = thread.as_str().split(' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(LINES), Some(node), Some(comment)) => Ok(Place::Lines { node, comment }),
        (Some(GENERAL), Some(_), None) => Ok(Place::General),
        _ => Err(HostingError::Unexpected("not a GitHub thread".into())),
    }
}

fn diff_line(side: Option<&str>, line: u32) -> DiffLine {
    match side {
        Some("LEFT") => DiffLine::Removed { old: line },
        _ => DiffLine::Added { new: line },
    }
}

/// The side and number GitHub knows a line by.
fn side_of(line: DiffLine) -> (&'static str, u32) {
    match line {
        DiffLine::Removed { old } => ("LEFT", old),
        DiffLine::Added { new } | DiffLine::Context { new, .. } => ("RIGHT", new),
    }
}

impl ThreadNode {
    /// GitHub does not say whether a line of the new side was added or is
    /// unchanged: both are given as [`DiffLine::Added`].
    fn place(&self) -> ThreadPlace {
        match self.line {
            Some(line) if self.subject_type == "LINE" && !self.is_outdated => {
                ThreadPlace::Line(Anchor {
                    old_path: self.path.clone(),
                    new_path: self.path.clone(),
                    start: self
                        .start_line
                        .map(|start| diff_line(self.start_diff_side.as_deref(), start)),
                    line: diff_line(self.diff_side.as_deref(), line),
                })
            }
            _ => ThreadPlace::File {
                path: self.path.clone(),
                outdated: self.is_outdated,
            },
        }
    }

    /// `None` when all of it is the user's draft.
    fn into_thread(self) -> Option<Thread> {
        let place = self.place();
        let mut nodes: Vec<CommentNode> = self
            .comments
            .nodes
            .into_iter()
            .filter(|comment| !comment.is_draft())
            .collect();
        let first = nodes.first_mut()?;
        let hunk = first.diff_hunk.take().filter(|hunk| !hunk.is_empty());
        let comment = match &first.full_database_id {
            Some(Value::String(id)) => id.clone(),
            Some(id) => id.to_string(),
            None => String::new(),
        };
        Some(Thread {
            id: ThreadId::new(format!("{LINES} {} {comment}", self.id)),
            place,
            hunk,
            resolution: if self.is_resolved {
                Resolution::Resolved
            } else {
                Resolution::Open
            },
            takes_answers: true,
            comments: nodes.into_iter().map(Into::into).collect(),
        })
    }
}

/// A comment or a review's text as a thread of its own; nothing for a
/// review without text.
fn general(node: CommentNode) -> Option<Thread> {
    if node.is_draft() || node.body.trim().is_empty() {
        return None;
    }
    Some(Thread {
        id: ThreadId::new(format!("{GENERAL} {}", node.id)),
        place: ThreadPlace::Change,
        hunk: None,
        resolution: Resolution::None,
        takes_answers: false,
        comments: vec![node.into()],
    })
}

impl Project {
    pub(crate) async fn read_threads(
        &self,
        change: ChangeNumber,
    ) -> Result<Vec<Thread>, HostingError> {
        // Per kind: whether to read on, and from where.
        let mut threads = (true, None::<String>);
        let mut comments = (true, None::<String>);
        let mut reviews = (true, None::<String>);
        let mut found = Vec::new();
        for _ in 0..MAX_PAGES {
            let answer: ConversationAnswer = self
                .query(
                    CONVERSATION,
                    json!({
                        "owner": self.owner,
                        "name": self.name,
                        "number": change.0,
                        "threads": threads.0,
                        "threadsAfter": threads.1,
                        "comments": comments.0,
                        "commentsAfter": comments.1,
                        "reviews": reviews.0,
                        "reviewsAfter": reviews.1,
                    }),
                )
                .await?;
            let page = answer
                .repository
                .and_then(|repository| repository.pull_request)
                .ok_or(HostingError::NotFound)?;
            threads = (false, None);
            if let Some(list) = page.review_threads {
                let next = list.next();
                threads = (next.is_some(), next);
                for mut thread in list.nodes {
                    self.read_rest(&mut thread).await?;
                    found.extend(thread.into_thread());
                }
            }
            for (list, cursor) in [(page.comments, &mut comments), (page.reviews, &mut reviews)] {
                *cursor = (false, None);
                if let Some(list) = list {
                    let next = list.next();
                    *cursor = (next.is_some(), next);
                    found.extend(list.nodes.into_iter().filter_map(general));
                }
            }
            if !(threads.0 || comments.0 || reviews.0) {
                found.sort_by_key(|thread| thread.comments.first().and_then(|c| c.created_at));
                return Ok(found);
            }
        }
        Err(too_many())
    }

    /// Adds a long thread's comments past its first page.
    async fn read_rest(&self, thread: &mut ThreadNode) -> Result<(), HostingError> {
        let mut after = thread.comments.next();
        for _ in 0..MAX_PAGES {
            let Some(cursor) = after else {
                return Ok(());
            };
            let answer: ThreadAnswer = self
                .query(THREAD_COMMENTS, json!({ "id": thread.id, "after": cursor }))
                .await?;
            let page = answer.node.ok_or(HostingError::NotFound)?.comments;
            after = page.next();
            thread.comments.nodes.extend(page.nodes);
        }
        if after.is_some() {
            return Err(too_many());
        }
        Ok(())
    }

    pub(crate) async fn add_comment(
        &self,
        change: ChangeNumber,
        body: &str,
    ) -> Result<(), HostingError> {
        self.call(Method::POST, &["issues", &change.to_string(), "comments"])
            .json(&json!({ "body": body }))
            .send()
            .await
    }

    /// Over REST: GraphQL would add the answer to a review the user started
    /// elsewhere and not send it.
    pub(crate) async fn reply_to(
        &self,
        change: ChangeNumber,
        thread: &ThreadId,
        body: &str,
    ) -> Result<(), HostingError> {
        match place_of(thread)? {
            Place::General => self.add_comment(change, body).await,
            Place::Lines { comment, .. } => {
                self.call(
                    Method::POST,
                    &["pulls", &change.to_string(), "comments", comment, "replies"],
                )
                .json(&json!({ "body": body }))
                .send()
                .await
            }
        }
    }

    pub(crate) async fn mark_thread(
        &self,
        thread: &ThreadId,
        mutation: &str,
    ) -> Result<(), HostingError> {
        match place_of(thread)? {
            Place::Lines { node, .. } => self.mutate(mutation, json!({ "id": node })).await,
            Place::General => Err(HostingError::Unsupported(
                "GitHub resolves only threads on files".into(),
            )),
        }
    }

    pub(crate) async fn send_review(
        &self,
        change: ChangeNumber,
        review: &NewReview,
    ) -> Result<Done<()>, HostingError> {
        // GitHub records an approval of an older commit without a word.
        if review.verdict == Verdict::Approve {
            expect_head(&self.pull(change).await?, &review.head_sha)?;
        }
        let comments: Vec<Value> = review
            .comments
            .iter()
            .map(|comment| {
                let anchor = &comment.anchor;
                let (side, line) = side_of(anchor.line);
                let mut json = json!({
                    "path": anchor.new_path,
                    "body": comment.body,
                    "line": line,
                    "side": side,
                });
                if let Some(start) = anchor.start {
                    let (side, line) = side_of(start);
                    json["start_line"] = json!(line);
                    json["start_side"] = json!(side);
                }
                json
            })
            .collect();
        let mut request = json!({
            "commit_id": review.head_sha,
            "event": match review.verdict {
                Verdict::Comment => "COMMENT",
                Verdict::Approve => "APPROVE",
                Verdict::RequestChanges => "REQUEST_CHANGES",
            },
            "comments": comments,
        });
        if !review.body.is_empty() {
            request["body"] = json!(review.body);
        }
        self.call(Method::POST, &["pulls", &change.to_string(), "reviews"])
            .json(&request)
            .send()
            .await?;
        Ok(Done::all(()))
    }

    pub(crate) async fn dismiss_own_approval(
        &self,
        change: ChangeNumber,
    ) -> Result<(), HostingError> {
        let me: wire::User = self.rest.call(Method::GET, ["user"]).fetch().await?;
        let reviews = self.reviews(change).await?;
        let approvals: Vec<u64> = reviews
            .iter()
            .filter(|review| {
                review.state == "APPROVED"
                    && review.user.as_ref().is_some_and(|u| u.login == me.login)
            })
            .map(|review| review.id)
            .collect();
        // Only the last one counts, but dismissing it brings an older one
        // back.
        if approvals.is_empty() {
            return Err(HostingError::Rejected(
                "you have not approved this pull request".into(),
            ));
        }
        for id in approvals {
            self.call(
                Method::PUT,
                &[
                    "pulls",
                    &change.to_string(),
                    "reviews",
                    &id.to_string(),
                    "dismissals",
                ],
            )
            .json(&json!({ "message": "Approval withdrawn", "event": "DISMISS" }))
            .send()
            .await?;
        }
        Ok(())
    }
}

fn too_many() -> HostingError {
    HostingError::Unexpected("the conversation has too many pages".into())
}
