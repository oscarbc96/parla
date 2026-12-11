//! GitHub's REST API, called directly over the host's `http` grant. The
//! plugin holds the user's token from GitHub's device flow ([`crate::login`])
//! and never runs a local program.
//!
//! Reads are plain GETs. The four writes ([`pr_comment`], [`pr_review`],
//! [`issue_create`] and [`file_at_ref`]) run only from the panel's own
//! confirmation step. Every path is built from a checked [`Repo`], number,
//! sha, ref or path; nothing from a link reaches a URL unchecked.

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{self, Method, Request, Response};
use parla_client_plugin_sdk::host::{self, LogLevel, secrets};
use parla_client_plugin_sdk::plugin_state;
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

/// What the first wave of requests gives: the pull request, its reviews
/// and, for the panel, its comments. Only the pull request is required.
pub struct Head {
    pr: Value,
    reviews: Option<Value>,
    comments: Option<Value>,
}

impl Head {
    /// The number of changed files GitHub reports.
    pub fn changed_files(&self) -> u64 {
        self.pr
            .get("changed_files")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    }
}

/// What the second wave gives: the files, the diff and the checks, each
/// missing when its request failed.
#[derive(Default)]
pub struct Tail {
    pub diff: Option<String>,
    files: Option<Value>,
    check_runs: Option<Value>,
    status: Option<Value>,
    /// The files, or the checks, were asked for and did not come back.
    files_failed: bool,
    checks_failed: bool,
}

/// The first wave: the pull request, its reviews and (`panel`) its comments,
/// in one batch. A failure of the pull request is the failure of the load.
pub fn load_head(repo: &Repo, number: &str, panel: bool) -> Result<Head, Failure> {
    let slug = repo.slug();
    let mut requests = vec![
        get_request(&format!("/repos/{slug}/pulls/{number}"), ACCEPT)?,
        get_request(
            &format!("/repos/{slug}/pulls/{number}/reviews?per_page=100"),
            ACCEPT,
        )?,
    ];
    if panel {
        requests.push(get_request(
            &format!("/repos/{slug}/issues/{number}/comments?per_page=100"),
            ACCEPT,
        )?);
    }
    let mut answers = send_all(requests)?.into_iter();
    let pr = answers.next().ok_or(Failure::Status(0))??;
    let pr = decode(&pr)?;
    let mut optional = || {
        answers
            .next()
            .and_then(Result::ok)
            .and_then(|response| decode(&response).ok())
    };
    let reviews = optional();
    let comments = optional();
    Ok(Head {
        pr,
        reviews,
        comments,
    })
}

/// The second wave: the checks and (`panel`) the files and the diff, in one
/// batch. A request that fails leaves its part out, like an empty one.
pub fn load_tail(repo: &Repo, number: &str, head: &Head, panel: bool) -> Tail {
    #[derive(Clone, Copy)]
    enum Part {
        Files,
        Diff,
        CheckRuns,
        Status,
    }
    let slug = repo.slug();
    let sha = head
        .pr
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut wanted = Vec::new();
    if panel {
        wanted.push((
            Part::Files,
            format!("/repos/{slug}/pulls/{number}/files?per_page=100"),
            ACCEPT,
        ));
        wanted.push((
            Part::Diff,
            format!("/repos/{slug}/pulls/{number}"),
            DIFF_ACCEPT,
        ));
    }
    if !sha.is_empty() {
        wanted.push((
            Part::CheckRuns,
            format!("/repos/{slug}/commits/{sha}/check-runs?per_page=100"),
            ACCEPT,
        ));
        wanted.push((
            Part::Status,
            format!("/repos/{slug}/commits/{sha}/status"),
            ACCEPT,
        ));
    }
    let mut parts = Vec::new();
    let mut requests = Vec::new();
    for (part, path, accept) in wanted {
        if let Ok(request) = get_request(&path, accept) {
            parts.push(part);
            requests.push(request);
        }
    }
    let mut tail = Tail::default();
    if requests.is_empty() {
        return tail;
    }
    let answers = match send_all(requests) {
        Ok(answers) => answers,
        Err(_) => {
            tail.files_failed = panel;
            tail.checks_failed = !sha.is_empty();
            return tail;
        }
    };
    for (part, answer) in parts.into_iter().zip(answers) {
        let response = answer.ok();
        match part {
            Part::Files => {
                tail.files = response.and_then(|r| decode(&r).ok());
                tail.files_failed = tail.files.is_none();
            }
            Part::Diff => {
                tail.diff = response.and_then(|response| {
                    check(&response)
                        .ok()
                        .map(|()| String::from_utf8_lossy(&response.body).into_owned())
                });
            }
            Part::CheckRuns => {
                tail.check_runs = response.and_then(|r| decode(&r).ok());
                tail.checks_failed |= tail.check_runs.is_none();
            }
            Part::Status => {
                tail.status = response.and_then(|r| decode(&r).ok());
                tail.checks_failed |= tail.status.is_none();
            }
        }
    }
    tail
}

/// A pull request, shaped for the cards and the panel. `panel` also loads
/// the description, the files, the comments and the reviews.
pub fn pr_view(repo: &Repo, number: &str, panel: bool) -> Result<Value, Failure> {
    let head = load_head(repo, number, panel)?;
    let tail = load_tail(repo, number, &head, panel);
    Ok(shape(&head, Some(&tail), panel))
}

/// The JSON the cards and the panel read. Without a `tail` the checks and
/// the files are empty: the header of a pull request still being loaded.
pub fn shape(head: &Head, tail: Option<&Tail>, panel: bool) -> Value {
    let mut pr = head.pr.clone();
    let checks = tail.map_or_else(Vec::new, checks);
    let (reviews, decision) = reviews(head.reviews.as_ref());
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
        let head_ref = object
            .get("head")
            .and_then(|head| head.get("ref"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        object.insert("headRefName".into(), Value::String(head_ref));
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
                Value::Array(tail.map_or_else(Vec::new, files)),
            );
            object.insert(
                "comments".into(),
                Value::Array(comments(head.comments.as_ref())),
            );
            object.insert("reviews".into(), Value::Array(reviews));
            object.insert(
                "filesFailed".into(),
                Value::Bool(tail.is_some_and(|t| t.files_failed)),
            );
            object.insert(
                "checksFailed".into(),
                Value::Bool(tail.is_some_and(|t| t.checks_failed)),
            );
        }
    }
    pr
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

fn checks(tail: &Tail) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(value) = &tail.check_runs {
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
    if let Some(value) = &tail.status {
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

fn files(tail: &Tail) -> Vec<Value> {
    tail.files
        .as_ref()
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|file| {
            json!({
                "path": file.get("filename").cloned().unwrap_or(Value::Null),
                "additions": file.get("additions").cloned().unwrap_or(Value::from(0)),
                "deletions": file.get("deletions").cloned().unwrap_or(Value::from(0)),
            })
        })
        .collect()
}

fn comments(list: Option<&Value>) -> Vec<Value> {
    list.and_then(Value::as_array)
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
        .collect()
}

/// The reviews (oldest first) and the decision they add up to. A failed
/// request leaves the pull request usable without a review badge.
fn reviews(value: Option<&Value>) -> (Vec<Value>, &'static str) {
    let Some(value) = value else {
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
    decode(&response)
}

fn post_json(path: &str, payload: &Value) -> Result<Value, Failure> {
    let body = serde_json::to_vec(payload).map_err(|_| Failure::Status(0))?;
    let response = send(Method::Post, path, ACCEPT, Some(body))?;
    decode(&response)
}

fn decode(response: &Response) -> Result<Value, Failure> {
    check(response)?;
    serde_json::from_slice(&response.body).map_err(|_| Failure::Status(response.status))
}

fn send(
    method: Method,
    path: &str,
    accept: &str,
    body: Option<Vec<u8>>,
) -> Result<Response, Failure> {
    let request = request(method, path, accept, body)?;
    let cached = snapshot(&request);
    let response = http::fetch(&request).map_err(host_failure)?;
    let _ = host::log(LogLevel::Debug, &format!("{path} {}", response.status));
    Ok(settle(&request, response, cached))
}

pub(crate) fn get_request(path: &str, accept: &str) -> Result<Request, Failure> {
    request(Method::Get, path, accept, None)
}

/// Sends the requests as one batch (the host runs several at once); the
/// answers come in the order of the requests.
pub(crate) fn send_all(requests: Vec<Request>) -> Result<Vec<Result<Response, Failure>>, Failure> {
    // Taken before any answer is stored: a store can evict what a later 304
    // in this batch needs.
    let cached: Vec<_> = requests.iter().map(snapshot).collect();
    let answers = http::fetch_all(&requests).map_err(host_failure)?;
    Ok(answers
        .into_iter()
        .zip(&requests)
        .zip(cached)
        .map(|((answer, request), cached)| {
            let response = answer.map_err(host_failure)?;
            let _ = host::log(
                LogLevel::Debug,
                &format!("{} {}", request.url, response.status),
            );
            Ok(settle(request, response, cached))
        })
        .collect())
}

fn request(
    method: Method,
    path: &str,
    accept: &str,
    body: Option<Vec<u8>>,
) -> Result<Request, Failure> {
    let token = token()?;
    let url = format!("{API}{path}");
    let mut headers = vec![
        ("accept".into(), accept.into()),
        ("x-github-api-version".into(), API_VERSION.into()),
        ("authorization".into(), format!("Bearer {token}")),
    ];
    if method == Method::Get {
        let etag = CACHE.with(|cache| {
            cache.bind(&token);
            cache.get(&cache_key(&url, accept)).map(|e| e.etag.clone())
        });
        if let Some(etag) = etag {
            headers.push(("if-none-match".into(), etag));
        }
    }
    Ok(Request {
        method,
        url,
        headers,
        body,
        timeout_ms: TIMEOUT_MS,
    })
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The stored body the request's `If-None-Match` stands for.
fn snapshot(request: &Request) -> Option<Rc<Vec<u8>>> {
    header(&request.headers, "if-none-match")?;
    let accept = header(&request.headers, "accept").unwrap_or_default();
    let key = cache_key(&request.url, accept);
    CACHE.with(|cache| cache.get(&key).map(|e| e.body.clone()))
}

/// Applies the conditional-request cache to an answer: a 304 becomes the
/// body the request was sent with (`cached`) as a 200, a 200 with an ETag is
/// stored when its body is small enough. Errors are never kept.
fn settle(request: &Request, mut response: Response, cached: Option<Rc<Vec<u8>>>) -> Response {
    if request.method != Method::Get {
        return response;
    }
    match response.status {
        304 => match cached {
            Some(body) => {
                response.status = 200;
                response.body = Rc::try_unwrap(body).unwrap_or_else(|shared| (*shared).clone());
                response
            }
            None => response,
        },
        200 if response.body.len() <= CACHE_BODY_MAX => {
            if let Some(etag) = header(&response.headers, "etag") {
                let etag = etag.to_owned();
                let accept = header(&request.headers, "accept").unwrap_or_default();
                let key = cache_key(&request.url, accept);
                let body = response.body.clone();
                CACHE.with(|cache| cache.put(key, etag, body));
            }
            response
        }
        _ => response,
    }
}

fn cache_key(url: &str, accept: &str) -> String {
    format!("{url}\n{accept}")
}

/// Most entries and most bytes of bodies the cache keeps.
pub const CACHE_ENTRIES: usize = 48;
pub const CACHE_BYTES: usize = 1024 * 1024;
/// A body over this is never kept (the diff and a big file list are
/// fetched again): the guest has little memory.
pub const CACHE_BODY_MAX: usize = 256 * 1024;

pub struct Entry {
    key: String,
    etag: String,
    body: Rc<Vec<u8>>,
}

/// ETags and bodies of earlier GETs, oldest first, for conditional
/// requests. Bound by [`CACHE_ENTRIES`] and [`CACHE_BYTES`]; it belongs to
/// one token and is emptied when the token changes.
#[derive(Default)]
pub struct Cache {
    token: String,
    entries: VecDeque<Entry>,
    bytes: usize,
}

impl Cache {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.key == key)
    }

    pub fn put(&mut self, key: String, etag: String, body: Vec<u8>) {
        self.remove(&key);
        if body.len() > CACHE_BODY_MAX {
            return;
        }
        self.bytes += body.len();
        self.entries.push_back(Entry {
            key,
            etag,
            body: Rc::new(body),
        });
        while self.entries.len() > CACHE_ENTRIES || self.bytes > CACHE_BYTES {
            if let Some(oldest) = self.entries.pop_front() {
                self.bytes -= oldest.body.len();
            }
        }
    }

    fn remove(&mut self, key: &str) {
        if let Some(at) = self.entries.iter().position(|entry| entry.key == key)
            && let Some(old) = self.entries.remove(at)
        {
            self.bytes -= old.body.len();
        }
    }

    /// Keeps the cache for `token` only.
    fn bind(&mut self, token: &str) {
        if self.token != token {
            self.clear();
            self.token = token.to_owned();
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.token.clear();
    }
}

plugin_state!(static CACHE: Cache = Cache {
    token: String::new(),
    entries: VecDeque::new(),
    bytes: 0,
});

/// Forgets every stored answer: the token changed or was removed.
pub fn clear_cache() {
    CACHE.with(Cache::clear);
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
