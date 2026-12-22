//! GitHub's GraphQL endpoint, for the two things REST has no call for: a
//! file's viewed state and converting a pull request to a draft. Same token
//! and `api.github.com` grant as [`crate::api`]; GraphQL answers HTTP 200 with
//! an `errors` list, which is mapped to a [`Failure`] here.

use serde_json::{Value, json};

use crate::api::{Failure, post_json};

const ENDPOINT: &str = "/graphql";
const MAX_REASON_CHARS: usize = 200;

/// Runs one query or mutation and gives back its `data`.
pub fn run(query: &str, variables: Value) -> Result<Value, Failure> {
    let response = post_json(ENDPOINT, &json!({ "query": query, "variables": variables }))?;
    if let Some(error) = response
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
    {
        return Err(failure(error));
    }
    Ok(response.get("data").cloned().unwrap_or(Value::Null))
}

/// `FORBIDDEN` is a refusal and `NOT_FOUND` a missing node; anything else
/// is a refusal with GitHub's message.
fn failure(error: &Value) -> Failure {
    match error.get("type").and_then(Value::as_str) {
        Some("NOT_FOUND") => Failure::NotFound,
        kind => {
            let message: String = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or_default()
                .chars()
                .take(MAX_REASON_CHARS)
                .collect();
            if kind == Some("FORBIDDEN") || !message.is_empty() {
                Failure::Refused(message)
            } else {
                Failure::Status(0)
            }
        }
    }
}

/// The viewed state of the files, and who the viewer is to the pull request.
pub const VIEWED_FILES: &str = "query($id: ID!) { node(id: $id) { ... on PullRequest { \
    viewerDidAuthor viewerCanClose viewerCanReopen \
    repository { viewerPermission isArchived } \
    files(first:100) { nodes { path viewerViewedState } } } } }";
pub const CONVERT_TO_DRAFT: &str = "mutation($id: ID!) { \
    convertPullRequestToDraft(input: {pullRequestId: $id}) { pullRequest { id } } }";
pub const MARK_VIEWED: &str = "mutation($id: ID!, $path: String!) { \
    markFileAsViewed(input: {pullRequestId: $id, path: $path}) { clientMutationId } }";
pub const UNMARK_VIEWED: &str = "mutation($id: ID!, $path: String!) { \
    unmarkFileAsViewed(input: {pullRequestId: $id, path: $path}) { clientMutationId } }";
