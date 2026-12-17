//! Linear's GraphQL endpoint: one POST per query or mutation. Linear answers GraphQL
//! errors with HTTP 200 or 400 and an `errors` list, which is mapped to a
//! [`Failure`] here.

use parla_client_plugin_sdk::host::http::{self, Method, Request, Response};
use parla_client_plugin_sdk::host::{self, LogLevel};
use serde_json::{Value, json};

use crate::api::{self, Failure};

const ENDPOINT: &str = "https://api.linear.app/graphql";
const TIMEOUT_MS: u32 = 15_000;
const MAX_REASON_CHARS: usize = 200;

pub const ISSUE: &str = "query($identifier: String!) { issue(id: $identifier) { \
    identifier title url priority priorityLabel updatedAt \
    state { name type color } assignee { name displayName } \
    labels { nodes { name color } } team { key name } } }";
pub const PROJECT: &str = "query($slugId: String!) { project(id: $slugId) { \
    name url state progress targetDate lead { name } \
    teams { nodes { key name } } } }";
pub const CYCLE: &str = "query($key: String!, $number: Float!) { \
    cycles(filter: {team: {key: {eq: $key}}, number: {eq: $number}}, first: 1) { \
    nodes { number name startsAt endsAt progress team { key name } } } }";

/// The signed-in user: also how a key is checked before it is kept.
pub const VIEWER: &str = "query { viewer { id name } }";
/// One issue in full, for the panel. The comments are the newest 20 (Linear lists newest first); the
/// workflow states and the members are what the two selects offer.
pub const ISSUE_FULL: &str = "query($identifier: String!) { issue(id: $identifier) { \
    id identifier title url description priority updatedAt \
    state { id name type } assignee { id name displayName } \
    labels(first: 20) { nodes { name } } \
    project { name } cycle { number name } \
    team { id key name states(first: 50) { nodes { id name type } } \
    members(first: 50) { nodes { id name displayName } } } \
    comments(first: 20, orderBy: createdAt) { nodes { body createdAt user { name displayName } } } } }";
pub const TEAMS: &str = "query { teams(first: 50) { nodes { id key name } } }";
pub const COMMENT_CREATE: &str = "mutation($input: CommentCreateInput!) { \
    commentCreate(input: $input) { success } }";
pub const ISSUE_UPDATE: &str = "mutation($id: String!, $input: IssueUpdateInput!) { \
    issueUpdate(id: $id, input: $input) { success } }";
pub const ISSUE_CREATE: &str = "mutation($input: IssueCreateInput!) { \
    issueCreate(input: $input) { success issue { identifier url } } }";

/// Runs one query with the saved key and gives back its `data`.
pub fn run(query: &str, variables: Value) -> Result<Value, Failure> {
    run_with(&api::token()?, query, variables)
}

/// Runs one query with this key, which need not be saved yet.
pub fn run_with(token: &str, query: &str, variables: Value) -> Result<Value, Failure> {
    let body = serde_json::to_vec(&json!({ "query": query, "variables": variables }))
        .map_err(|_| Failure::Status(0))?;
    let request = Request {
        method: Method::Post,
        url: ENDPOINT.to_string(),
        headers: vec![
            ("accept".into(), "application/json".into()),
            ("content-type".into(), "application/json".into()),
            ("authorization".into(), api::auth_header(token)),
        ],
        body: Some(body),
        timeout_ms: TIMEOUT_MS,
    };
    let response = http::fetch(&request).map_err(api::host_failure)?;
    let _ = host::log(LogLevel::Debug, &format!("graphql {}", response.status));
    decode(&response)
}

fn decode(response: &Response) -> Result<Value, Failure> {
    match response.status {
        401 | 403 => return Err(Failure::NotSignedIn),
        429 => return Err(Failure::TooMany),
        _ => {}
    }
    let parsed: Option<Value> = serde_json::from_slice(&response.body).ok();
    if let Some(error) = parsed
        .as_ref()
        .and_then(|v| v.get("errors"))
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
    {
        return Err(failure(error));
    }
    if !(200..=299).contains(&response.status) {
        return Err(Failure::Status(response.status));
    }
    let parsed = parsed.ok_or(Failure::Status(response.status))?;
    Ok(parsed.get("data").cloned().unwrap_or(Value::Null))
}

fn failure(error: &Value) -> Failure {
    let code = error
        .pointer("/extensions/code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = reason(error);
    match code {
        "AUTHENTICATION_ERROR" => Failure::NotSignedIn,
        "RATELIMITED" => Failure::TooMany,
        _ if message.starts_with("Entity not found") => Failure::NotFound,
        _ if message.is_empty() => Failure::Status(0),
        _ => Failure::Refused(message),
    }
}

/// The message on one line, shortened.
fn reason(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(MAX_REASON_CHARS)
        .collect()
}
