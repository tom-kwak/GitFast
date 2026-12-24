//! GitHub's GraphQL API, for what REST lacks: review threads, draft and
//! auto-merge.

use gf_hosting::HostingError;
use reqwest::Method;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::project::Project;

pub(crate) const TO_DRAFT: &str = "mutation($id: ID!) {
  convertPullRequestToDraft(input: {pullRequestId: $id}) { clientMutationId }
}";
pub(crate) const TO_READY: &str = "mutation($id: ID!) {
  markPullRequestReadyForReview(input: {pullRequestId: $id}) { clientMutationId }
}";
pub(crate) const RESOLVE: &str = "mutation($id: ID!) {
  resolveReviewThread(input: {threadId: $id}) { clientMutationId }
}";
pub(crate) const REOPEN: &str = "mutation($id: ID!) {
  unresolveReviewThread(input: {threadId: $id}) { clientMutationId }
}";
pub(crate) const AUTO_MERGE_ON: &str = "mutation($id: ID!, $head: GitObjectID!, \
$method: PullRequestMergeMethod!, $title: String, $body: String) {
  enablePullRequestAutoMerge(input: {pullRequestId: $id, expectedHeadOid: $head, \
mergeMethod: $method, commitHeadline: $title, commitBody: $body}) { clientMutationId }
}";
pub(crate) const AUTO_MERGE_OFF: &str = "mutation($id: ID!) {
  disablePullRequestAutoMerge(input: {pullRequestId: $id}) { clientMutationId }
}";

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphError>,
}

#[derive(Debug, Deserialize)]
struct GraphError {
    /// Missing for queries the server cannot read.
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    message: String,
}

impl Project {
    pub(crate) async fn query<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<T, HostingError> {
        // Errors come with status 200, and with `data` null or in part: read
        // it loosely first, so they win over a shape that does not fit.
        let answer: Answer<Value> = self
            .graphql
            .call(Method::POST, ["graphql"])
            .json(&json!({ "query": query, "variables": variables }))
            .fetch()
            .await?;
        if !answer.errors.is_empty() {
            return Err(error_of(&answer.errors));
        }
        let data = answer
            .data
            .ok_or_else(|| HostingError::Unexpected("an answer without data".into()))?;
        serde_json::from_value(data).map_err(|e| HostingError::Unexpected(e.to_string()))
    }

    pub(crate) async fn mutate(&self, query: &str, variables: Value) -> Result<(), HostingError> {
        self.query::<Value>(query, variables).await.map(drop)
    }
}

fn error_of(errors: &[GraphError]) -> HostingError {
    let message = errors
        .iter()
        .map(|e| e.message.as_str())
        .collect::<Vec<_>>()
        .join("; ");
    match errors.first().and_then(|e| e.kind.as_deref()) {
        Some("NOT_FOUND") => HostingError::NotFound,
        Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => HostingError::Forbidden(message),
        Some("RATE_LIMITED" | "RATE_LIMIT") => HostingError::RateLimited { retry_after: None },
        Some(_) => HostingError::Rejected(message),
        // An older Enterprise Server without a field gf asks for.
        None => HostingError::Unexpected(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_told_apart_by_their_type() {
        let error = |kind: Option<&str>| {
            error_of(&[GraphError {
                kind: kind.map(str::to_owned),
                message: "why".into(),
            }])
        };
        assert_eq!(error(Some("NOT_FOUND")), HostingError::NotFound);
        assert_eq!(
            error(Some("FORBIDDEN")),
            HostingError::Forbidden("why".into())
        );
        assert_eq!(
            error(Some("UNPROCESSABLE")),
            HostingError::Rejected("why".into())
        );
        assert_eq!(error(None), HostingError::Unexpected("why".into()));
    }
}
