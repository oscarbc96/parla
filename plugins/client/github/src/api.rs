//! GitHub's REST API, called directly over the host's `http` grant. The
//! plugin holds the user's token from GitHub's device flow ([`crate::login`])
//! and never runs a local program.
//!
//! Reads are plain GETs. The four writes ([`pr_comment`], [`pr_review`],
//! [`issue_create`] and [`file_at_ref`]) run only from the panel's own
//! confirmation step. Every path is built from a checked [`Repo`], number,
//! sha, ref or path; nothing from a link reaches a URL unchecked.

use std::collections::BTreeMap;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{self, Method, Request, Response};
use parla_client_plugin_sdk::host::{self, LogLevel, secrets};
use serde_json::{Value, json};

use crate::target::Repo;

const API: &str = "https://api.github.com";
const ACCEPT: &str = "application/vnd.github+json";
const RAW_ACCEPT: &str = "application/vnd.github.raw+json";
const DIFF_ACCEPT: &str = "application/vnd.github.diff";
const API_VERSION: &str = "2022-11-28";
const TIMEOUT_MS: u32 = 15_000;
const MAX_REASON_CHARS: usize = 200;
const TOKEN_SECRET: &str = "token";

/// Why GitHub gave nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NotSignedIn,
    /// No connection, or the host refused the request.
    Offline,
    /// GitHub's rate limit, or the host's own request limit.
    TooMany,
    /// More data than the host passes on.
    TooLarge,
    NotFound,
    /// Any other HTTP status.
    Status(u16),
    /// GitHub refused the request with a message: a write with a bad field,
    /// a branch that protects the pull request, and so on.
    Refused(String),
}

/// A review the panel can submit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Approve,
    RequestChanges,
}

/// The token saved by the device-flow sign-in, or [`Failure::NotSignedIn`].
pub fn token() -> Result<String, Failure> {
    match secrets::secret_get(TOKEN_SECRET) {
        Ok(Some(token)) if !token.trim().is_empty() => Ok(token),
        Ok(_) => Err(Failure::NotSignedIn),
        Err(error) => Err(host_failure(error)),
    }
}

pub fn signed_in() -> bool {
    token().is_ok()
}

/// A pull request, shaped for the cards and the panel. `panel` also loads
/// the description, the files, the comments and the reviews.
pub fn pr_view(repo: &Repo, number: &str, panel: bool) -> Result<Value, Failure> {
    let path = format!("/repos/{}/pulls/{number}", repo.slug());
    let mut pr = get_json(&path)?;
    let sha = pr
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let checks = if sha.is_empty() {
        Vec::new()
    } else {
        checks(repo, &sha)
    };
    let (reviews, decision) = reviews(repo, number);
    let requested = pr
        .get("requested_reviewers")
        .and_then(Value::as_array)
        .is_some_and(|list| !list.is_empty());
    let review_decision = if decision.is_empty() && requested {
        "REVIEW_REQUIRED"
    } else {
        decision
    };
    if let Some(object) = pr.as_object_mut() {
        if let Some(user) = object.get("user").cloned() {
            object.insert("author".into(), user);
        }
        let base = object
            .get("base")
            .and_then(|base| base.get("ref"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        object.insert("baseRefName".into(), Value::String(base));
        let head = object
            .get("head")
            .and_then(|head| head.get("ref"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        object.insert("headRefName".into(), Value::String(head));
        object.insert(
            "isDraft".into(),
            object.get("draft").cloned().unwrap_or(Value::Bool(false)),
        );
        let changed = object
            .get("changed_files")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        object.insert("changedFiles".into(), Value::from(changed));
        let merged = object
            .get("merged")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let state = match object.get("state").and_then(Value::as_str) {
            Some("open") => "OPEN".to_owned(),
            Some("closed") if merged => "MERGED".to_owned(),
            Some("closed") => "CLOSED".to_owned(),
            Some(other) => other.to_ascii_uppercase(),
            None => String::new(),
        };
        if !state.is_empty() {
            object.insert("state".into(), Value::String(state));
        }
        if let Some(url) = object.get("html_url").cloned() {
            object.insert("url".into(), url);
        }
        object.insert("statusCheckRollup".into(), Value::Array(checks));
        object.insert(
            "reviewDecision".into(),
            Value::String(review_decision.into()),
        );
        if panel {
            object.insert(
                "files".into(),
                Value::Array(files(repo, number).unwrap_or_default()),
            );
            object.insert(
                "comments".into(),
                Value::Array(comments(repo, number).unwrap_or_default()),
            );
            object.insert("reviews".into(), Value::Array(reviews));
        }
    }
    Ok(pr)
}

/// `GET /repos/{owner}/{repo}/pulls/{number}` as a unified diff.
pub fn pr_diff(repo: &Repo, number: &str) -> Result<String, Failure> {
    let path = format!("/repos/{}/pulls/{number}", repo.slug());
    let response = send(Method::Get, &path, DIFF_ACCEPT, None)?;
    check(&response)?;
    Ok(String::from_utf8_lossy(&response.body).into_owned())
}

pub fn issue_view(repo: &Repo, number: &str) -> Result<Value, Failure> {
    let path = format!("/repos/{}/issues/{number}", repo.slug());
    let mut issue = get_json(&path)?;
    if let Some(object) = issue.as_object_mut() {
        if let Some(user) = object.get("user").cloned() {
            object.insert("author".into(), user);
        }
        if let Some(created) = object.get("created_at").cloned() {
            object.insert("createdAt".into(), created);
        }
        if let Some(state) = object.get("state").and_then(Value::as_str) {
            object.insert("state".into(), Value::String(state.to_ascii_uppercase()));
        }
        if let Some(url) = object.get("html_url").cloned() {
            object.insert("url".into(), url);
        }
    }
    Ok(issue)
}

/// `GET /repos/<owner>/<repo>/<rest>`, for commits, workflow runs and jobs.
pub fn api_repo(repo: &Repo, rest: &str) -> Result<Value, Failure> {
    get_json(&format!("/repos/{}/{rest}", repo.slug()))
}

pub fn api_gist(id: &str) -> Result<Value, Failure> {
    get_json(&format!("/gists/{id}"))
}

/// The raw bytes of a file at a ref. The ref is a query field, encoded here
/// so `+` and `@` cannot change its meaning.
pub fn file_at_ref(repo: &Repo, git_ref: &str, path: &str) -> Result<Vec<u8>, Failure> {
    let path = format!(
        "/repos/{}/contents/{path}?ref={}",
        repo.slug(),
        encode(git_ref)
    );
    let response = send(Method::Get, &path, RAW_ACCEPT, None)?;
    check(&response)?;
    Ok(response.body)
}

/// Posts `body` on the pull request as the user. The body is trimmed; an
/// empty one posts nothing.
pub fn pr_comment(repo: &Repo, number: &str, body: &str) -> Result<(), Failure> {
    let body = body.trim();
    if body.is_empty() {
        return Err(Failure::Status(0));
    }
    let path = format!("/repos/{}/issues/{number}/comments", repo.slug());
    post_json(&path, &json!({ "body": body })).map(drop)
}

/// Creates an issue in `repo` and gives back its address. Title and body are
/// trimmed; an empty one posts nothing.
pub fn issue_create(repo: &Repo, title: &str, body: &str) -> Result<String, Failure> {
    let (title, body) = (title.trim(), body.trim());
    if title.is_empty() || body.is_empty() {
        return Err(Failure::Status(0));
    }
    let path = format!("/repos/{}/issues", repo.slug());
    let issue = post_json(&path, &json!({ "title": title, "body": body }))?;
    Ok(issue
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

/// Approves or requests changes as the user. Requesting changes needs a body
/// and posts nothing without one.
pub fn pr_review(
    repo: &Repo,
    number: &str,
    review: Review,
    body: Option<&str>,
) -> Result<(), Failure> {
    let body = body.map(str::trim).filter(|body| !body.is_empty());
    let event = match review {
        Review::Approve => "APPROVE",
        Review::RequestChanges if body.is_none() => return Err(Failure::Status(0)),
        Review::RequestChanges => "REQUEST_CHANGES",
    };
    let mut payload = json!({ "event": event });
    if let Some(body) = body {
        payload["body"] = Value::String(body.into());
    }
    let path = format!("/repos/{}/pulls/{number}/reviews", repo.slug());
    post_json(&path, &payload).map(drop)
}

fn checks(repo: &Repo, sha: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let slug = repo.slug();
    if let Ok(value) = get_json(&format!(
        "/repos/{slug}/commits/{sha}/check-runs?per_page=100"
    )) {
        for run in value
            .get("check_runs")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
        {
            out.push(json!({
                "__typename": "CheckRun",
                "name": run.get("name").cloned().unwrap_or(Value::Null),
                "status": upper(run.get("status")),
                "conclusion": upper(run.get("conclusion")),
                "workflowName": "",
                "startedAt": run.get("started_at").cloned().unwrap_or(Value::Null),
                "completedAt": run.get("completed_at").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    if let Ok(value) = get_json(&format!("/repos/{slug}/commits/{sha}/status")) {
        for status in value
            .get("statuses")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
        {
            out.push(json!({
                "__typename": "StatusContext",
                "context": status.get("context").cloned().unwrap_or(Value::Null),
                "state": upper(status.get("state")),
            }));
        }
    }
    out
}

fn files(repo: &Repo, number: &str) -> Result<Vec<Value>, Failure> {
    let list = get_json(&format!(
        "/repos/{}/pulls/{number}/files?per_page=100",
        repo.slug()
    ))?;
    Ok(list
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|file| {
            json!({
                "path": file.get("filename").cloned().unwrap_or(Value::Null),
                "additions": file.get("additions").cloned().unwrap_or(Value::from(0)),
                "deletions": file.get("deletions").cloned().unwrap_or(Value::from(0)),
            })
        })
        .collect())
}

fn comments(repo: &Repo, number: &str) -> Result<Vec<Value>, Failure> {
    let list = get_json(&format!(
        "/repos/{}/issues/{number}/comments?per_page=100",
        repo.slug()
    ))?;
    Ok(list
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|comment| {
            json!({
                "author": comment.get("user").cloned().unwrap_or(Value::Null),
                "createdAt": comment.get("created_at").cloned().unwrap_or(Value::Null),
                "body": comment.get("body").cloned().unwrap_or(Value::Null),
                "url": comment.get("html_url").cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

/// The reviews (oldest first) and the decision they add up to. A failure here
/// leaves the pull request usable without a review badge.
fn reviews(repo: &Repo, number: &str) -> (Vec<Value>, &'static str) {
    let Ok(value) = get_json(&format!(
        "/repos/{}/pulls/{number}/reviews?per_page=100",
        repo.slug()
    )) else {
        return (Vec::new(), "");
    };
    let list = value.as_array().map_or(&[][..], Vec::as_slice);
    let mut latest: BTreeMap<&str, &str> = BTreeMap::new();
    for review in list {
        let login = review
            .pointer("/user/login")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let state = review
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !login.is_empty() {
            latest.insert(login, state);
        }
    }
    let decision = if latest.values().any(|state| *state == "CHANGES_REQUESTED") {
        "CHANGES_REQUESTED"
    } else if latest.values().any(|state| *state == "APPROVED") {
        "APPROVED"
    } else {
        ""
    };
    let reviews = list
        .iter()
        .map(|review| {
            json!({
                "author": review.get("user").cloned().unwrap_or(Value::Null),
                "submittedAt": review.get("submitted_at").cloned().unwrap_or(Value::Null),
                "state": review.get("state").cloned().unwrap_or(Value::Null),
                "body": review.get("body").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    (reviews, decision)
}

fn upper(value: Option<&Value>) -> Value {
    Value::String(
        value
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_uppercase(),
    )
}

fn get_json(path: &str) -> Result<Value, Failure> {
    let response = send(Method::Get, path, ACCEPT, None)?;
    json(&response, path)
}

fn post_json(path: &str, payload: &Value) -> Result<Value, Failure> {
    let body = serde_json::to_vec(payload).map_err(|_| Failure::Status(0))?;
    let response = send(Method::Post, path, ACCEPT, Some(body))?;
    json(&response, path)
}

fn json(response: &Response, path: &str) -> Result<Value, Failure> {
    check(response)?;
    let _ = host::log(LogLevel::Debug, &format!("{path} {}", response.status));
    serde_json::from_slice(&response.body).map_err(|_| Failure::Status(response.status))
}

fn send(
    method: Method,
    path: &str,
    accept: &str,
    body: Option<Vec<u8>>,
) -> Result<Response, Failure> {
    let token = token()?;
    let request = Request {
        method,
        url: format!("{API}{path}"),
        headers: vec![
            ("accept".into(), accept.into()),
            ("x-github-api-version".into(), API_VERSION.into()),
            ("authorization".into(), format!("Bearer {token}")),
        ],
        body,
        timeout_ms: TIMEOUT_MS,
    };
    let response = http::fetch(&request).map_err(host_failure)?;
    let _ = host::log(LogLevel::Debug, &format!("{path} {}", response.status));
    Ok(response)
}

/// Maps GitHub's status and message to a failure the card can explain.
fn check(response: &Response) -> Result<(), Failure> {
    match response.status {
        200..=299 => Ok(()),
        401 => Err(Failure::NotSignedIn),
        403 => {
            let rate = response.headers.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case("x-ratelimit-remaining") && value.trim() == "0"
            }) || message(response)
                .to_ascii_lowercase()
                .contains("rate limit");
            if rate {
                Err(Failure::TooMany)
            } else {
                Err(Failure::Refused(message(response)))
            }
        }
        404 => Err(Failure::NotFound),
        422 => Err(Failure::Refused(message(response))),
        429 => Err(Failure::TooMany),
        status => {
            let reason = message(response);
            if reason.is_empty() {
                Err(Failure::Status(status))
            } else {
                Err(Failure::Refused(reason))
            }
        }
    }
}

/// GitHub's `message`, on one line and shortened.
fn message(response: &Response) -> String {
    serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(MAX_REASON_CHARS)
        .collect()
}

pub(crate) fn host_failure(error: Error) -> Failure {
    match error {
        Error::Offline | Error::Failed(_) => Failure::Offline,
        Error::Denied(_) => Failure::Offline,
        Error::Limit(what) => {
            let what = what.to_lowercase();
            if ["stdout", "output", "size", "bytes", "body"]
                .iter()
                .any(|word| what.contains(word))
            {
                Failure::TooLarge
            } else {
                Failure::TooMany
            }
        }
        _ => Failure::Status(0),
    }
}

/// Percent-encodes a query or form value (`%20`, not `+`).
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
