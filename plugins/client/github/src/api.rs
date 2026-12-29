//! GitHub's REST API, called directly over the host's `http` grant. The
//! plugin holds the user's token from GitHub's device flow ([`crate::login`])
//! and never runs a local program.
//!
//! Reads are GETs, plus one GraphQL POST for the viewed marks of the files
//! changed ([`viewed_files`]). Lists come newest-last, so the long ones
//! (the timeline, the commits, the review comments) are read from the last
//! page ([`get_newest`]). The writes ([`pr_comment`], [`pr_review`],
//! [`issue_create`] and [`file_at_ref`]) run only from the panel's own
//! confirmation step. Every path is built from a checked [`Repo`], number,
//! sha, ref or path; nothing from a link reaches a URL unchecked.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{self, Method, Request, Response};
use parla_client_plugin_sdk::host::{self, LogLevel, secrets};
use parla_client_plugin_sdk::plugin_state;
use serde_json::{Value, json};

use crate::cards::CheckState;
use crate::graphql;
use crate::permissions::Viewer;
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

/// `GET /repos/<owner>/<repo>`.
pub fn repo_view(repo: &Repo) -> Result<Value, Failure> {
    get_json(&format!("/repos/{}", repo.slug()))
}

/// The README's markdown, or `None` when the repository has none.
pub fn readme(repo: &Repo) -> Result<Option<String>, Failure> {
    let path = format!("/repos/{}/readme", repo.slug());
    let response = send(Method::Get, &path, RAW_ACCEPT, None)?;
    match check(&response) {
        Ok(()) => Ok(Some(String::from_utf8_lossy(&response.body).into_owned())),
        Err(Failure::NotFound) => Ok(None),
        Err(failure) => Err(failure),
    }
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

// ---- Pull request window reads and writes. Each is its own call so the
// window loads them lazily; none of them touches the loaders above.

/// A commit of a pull request. Only the head commit carries a `status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    /// The first line of the message.
    pub message_head: String,
    pub author: String,
    pub date: String,
    pub status: Option<CheckState>,
}

/// An inline review comment. `line` is `None` once the line is outdated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewComment {
    pub path: String,
    pub line: Option<u32>,
    /// `LEFT` or `RIGHT`.
    pub side: String,
    pub author: String,
    pub body: String,
    pub created: String,
}

/// One entry of the conversation timeline. `detail` is the review state,
/// the label, the requested reviewer or the commit sha; `text` the body or
/// the commit's first line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineItem {
    pub kind: String,
    pub author: String,
    pub created: String,
    pub text: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub conclusion: String,
    pub number: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub conclusion: String,
    pub steps: Vec<Step>,
}

/// A check run annotation, which stands in for the failing log (the raw log
/// redirects to a host the plugin has no grant for).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub path: String,
    pub line: u32,
    pub level: String,
    pub message: String,
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn login(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|user| user.get("login"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn first_line(message: &str) -> String {
    message.lines().next().unwrap_or_default().trim().to_owned()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[][..], Vec::as_slice)
}

/// The page number of `rel="last"` in a `Link` header.
fn last_page(headers: &[(String, String)]) -> Option<u32> {
    let link = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("link"))?;
    link.1.split(',').find_map(|part| {
        let (url, rel) = part.split_once(';')?;
        if !rel.contains("rel=\"last\"") {
            return None;
        }
        let query = url.trim().trim_start_matches('<').trim_end_matches('>');
        let query = query.split_once('?')?.1;
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("page=")?.parse().ok())
    })
}

/// A list that GitHub gives oldest first, read from its end: `path` (with
/// `per_page=100`) is read, and when GitHub says there are more pages the
/// last one is read instead, with the one before it when the last is short.
/// A list of one page costs one request. The answer is a JSON array.
fn get_newest(path: &str) -> Result<Value, Failure> {
    /// A last page shorter than this is topped up from the page before.
    const FILL: usize = 50;
    let response = send(Method::Get, path, ACCEPT, None)?;
    let first = decode(&response)?;
    let Some(last) = last_page(&response.headers).filter(|last| *last > 1) else {
        return Ok(first);
    };
    let mut newest = get_json(&format!("{path}&page={last}"))?;
    if array(&newest).len() < FILL
        && let Ok(before) = get_json(&format!("{path}&page={}", last - 1))
    {
        let mut items = array(&before).to_vec();
        items.extend_from_slice(array(&newest));
        newest = Value::Array(items);
    }
    Ok(newest)
}

/// `GET /pulls/{n}/commits`, oldest first (the newest page). The head (last) commit gets the
/// state of its checks; a failure reading them leaves it without one.
pub fn pr_commits(repo: &Repo, number: &str) -> Result<Vec<Commit>, Failure> {
    let list = get_newest(&format!(
        "/repos/{}/pulls/{number}/commits?per_page=100",
        repo.slug()
    ))?;
    let mut commits: Vec<Commit> = array(&list)
        .iter()
        .map(|item| {
            let author = match login(item, "author") {
                login if login.is_empty() => item
                    .pointer("/commit/author/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                login => login,
            };
            Commit {
                sha: text(item, "sha"),
                message_head: first_line(
                    item.pointer("/commit/message")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ),
                author,
                date: item
                    .pointer("/commit/author/date")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                status: None,
            }
        })
        .collect();
    if let Some(head) = commits.last_mut().filter(|c| !c.sha.is_empty()) {
        head.status = head_state(repo, &head.sha);
    }
    Ok(commits)
}

/// The state of the checks of one commit: its check runs and statuses in
/// one batch. A request that fails leaves its part out.
fn head_state(repo: &Repo, sha: &str) -> Option<CheckState> {
    let slug = repo.slug();
    let requests = vec![
        get_request(
            &format!("/repos/{slug}/commits/{sha}/check-runs?per_page=100"),
            ACCEPT,
        )
        .ok()?,
        get_request(&format!("/repos/{slug}/commits/{sha}/status"), ACCEPT).ok()?,
    ];
    let mut answers = send_all(requests).ok()?.into_iter();
    let mut part = || {
        answers
            .next()
            .and_then(Result::ok)
            .and_then(|response| decode(&response).ok())
    };
    let tail = Tail {
        check_runs: part(),
        status: part(),
        ..Tail::default()
    };
    let rollup = json!({ "statusCheckRollup": checks(&tail) });
    let states: Vec<CheckState> = crate::cards::checks(&rollup)
        .iter()
        .map(|check| check.state)
        .collect();
    if states.is_empty() {
        None
    } else if states.contains(&CheckState::Failed) {
        Some(CheckState::Failed)
    } else if states.contains(&CheckState::Running) {
        Some(CheckState::Running)
    } else {
        Some(CheckState::Passed)
    }
}

/// `GET /pulls/{n}/comments`: the inline review comments.
pub fn review_comments(repo: &Repo, number: &str) -> Result<Vec<ReviewComment>, Failure> {
    let list = get_newest(&format!(
        "/repos/{}/pulls/{number}/comments?per_page=100",
        repo.slug()
    ))?;
    Ok(array(&list)
        .iter()
        .map(|comment| ReviewComment {
            path: text(comment, "path"),
            line: comment
                .get("line")
                .and_then(Value::as_u64)
                .and_then(|line| u32::try_from(line).ok()),
            side: text(comment, "side"),
            author: login(comment, "user"),
            body: text(comment, "body"),
            created: text(comment, "created_at"),
        })
        .collect())
}

/// `GET /issues/{n}/timeline`, keeping commented, reviewed, committed,
/// labeled, review_requested, merged, closed and reopened.
pub fn timeline(repo: &Repo, number: &str) -> Result<Vec<TimelineItem>, Failure> {
    let list = get_newest(&format!(
        "/repos/{}/issues/{number}/timeline?per_page=100",
        repo.slug()
    ))?;
    Ok(array(&list).iter().filter_map(timeline_item).collect())
}

fn timeline_item(event: &Value) -> Option<TimelineItem> {
    let kind = event.get("event").and_then(Value::as_str)?;
    let (author, created, text_, detail) = match kind {
        "commented" => (
            login(event, "user"),
            text(event, "created_at"),
            text(event, "body"),
            String::new(),
        ),
        "reviewed" => (
            login(event, "user"),
            text(event, "submitted_at"),
            text(event, "body"),
            text(event, "state"),
        ),
        "committed" => (
            event
                .pointer("/author/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            event
                .pointer("/author/date")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            first_line(&text(event, "message")),
            text(event, "sha"),
        ),
        "labeled" => (
            login(event, "actor"),
            text(event, "created_at"),
            String::new(),
            event
                .pointer("/label/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        ),
        "review_requested" => (
            login(event, "actor"),
            text(event, "created_at"),
            String::new(),
            login(event, "requested_reviewer"),
        ),
        "merged" | "closed" | "reopened" => (
            login(event, "actor"),
            text(event, "created_at"),
            String::new(),
            String::new(),
        ),
        _ => return None,
    };
    Some(TimelineItem {
        kind: kind.to_owned(),
        author,
        created,
        text: text_,
        detail,
    })
}

/// `GET /actions/runs/{run_id}/jobs`, with each job's steps.
pub fn jobs(repo: &Repo, run_id: u64) -> Result<Vec<Job>, Failure> {
    let value = get_json(&format!(
        "/repos/{}/actions/runs/{run_id}/jobs?per_page=100",
        repo.slug()
    ))?;
    Ok(array(value.get("jobs").unwrap_or(&Value::Null))
        .iter()
        .map(|job| Job {
            id: job.get("id").and_then(Value::as_u64).unwrap_or_default(),
            name: text(job, "name"),
            conclusion: text(job, "conclusion"),
            steps: array(job.get("steps").unwrap_or(&Value::Null))
                .iter()
                .map(|step| Step {
                    name: text(step, "name"),
                    conclusion: text(step, "conclusion"),
                    number: step
                        .get("number")
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or_default(),
                })
                .collect(),
        })
        .collect())
}

/// `GET /check-runs/{id}/annotations`.
pub fn annotations(repo: &Repo, check_run_id: u64) -> Result<Vec<Annotation>, Failure> {
    let list = get_json(&format!(
        "/repos/{}/check-runs/{check_run_id}/annotations?per_page=100",
        repo.slug()
    ))?;
    Ok(array(&list)
        .iter()
        .map(|item| Annotation {
            path: text(item, "path"),
            line: item
                .get("start_line")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or_default(),
            level: text(item, "annotation_level"),
            message: text(item, "message"),
        })
        .collect())
}

/// The viewed state of the first 100 files of a pull request, by path
/// (`DISMISSED`, changed since viewed, counts as not viewed), and who the
/// viewer is to it.
pub fn viewed_files(node_id: &str) -> Result<(HashMap<String, bool>, Option<Viewer>), Failure> {
    let data = graphql::run(graphql::VIEWED_FILES, json!({ "id": node_id }))?;
    let viewer = data.get("node").and_then(Viewer::from_node);
    let viewed = array(data.pointer("/node/files/nodes").unwrap_or(&Value::Null))
        .iter()
        .map(|file| {
            (
                text(file, "path"),
                file.get("viewerViewedState").and_then(Value::as_str) == Some("VIEWED"),
            )
        })
        .collect();
    Ok((viewed, viewer))
}

/// `PUT /pulls/{n}/merge` at `sha`, so a push since the user looked is refused.
pub fn merge(repo: &Repo, number: &str, sha: &str) -> Result<(), Failure> {
    let path = format!("/repos/{}/pulls/{number}/merge", repo.slug());
    write(
        Method::Put,
        &path,
        Some(&json!({ "sha": sha, "merge_method": "merge" })),
    )
}

/// `PATCH /pulls/{n}` to close it without merging.
pub fn close(repo: &Repo, number: &str) -> Result<(), Failure> {
    let path = format!("/repos/{}/pulls/{number}", repo.slug());
    write(Method::Patch, &path, Some(&json!({ "state": "closed" })))
}

/// `PATCH /pulls/{n}` to open a closed one again.
pub fn reopen(repo: &Repo, number: &str) -> Result<(), Failure> {
    let path = format!("/repos/{}/pulls/{number}", repo.slug());
    write(Method::Patch, &path, Some(&json!({ "state": "open" })))
}

pub fn rerun_failed(repo: &Repo, run_id: u64) -> Result<(), Failure> {
    let path = format!(
        "/repos/{}/actions/runs/{run_id}/rerun-failed-jobs",
        repo.slug()
    );
    write(Method::Post, &path, None)
}

pub fn rerun_job(repo: &Repo, job_id: u64) -> Result<(), Failure> {
    let path = format!("/repos/{}/actions/jobs/{job_id}/rerun", repo.slug());
    write(Method::Post, &path, None)
}

pub fn convert_to_draft(node_id: &str) -> Result<(), Failure> {
    graphql::run(graphql::CONVERT_TO_DRAFT, json!({ "id": node_id })).map(drop)
}

pub fn set_viewed(node_id: &str, path: &str, viewed: bool) -> Result<(), Failure> {
    let query = if viewed {
        graphql::MARK_VIEWED
    } else {
        graphql::UNMARK_VIEWED
    };
    graphql::run(query, json!({ "id": node_id, "path": path })).map(drop)
}

/// A write whose answer body is not read, only its status.
fn write(method: Method, path: &str, payload: Option<&Value>) -> Result<(), Failure> {
    let body = payload
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|_| Failure::Status(0))?;
    check(&send(method, path, ACCEPT, body)?)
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
                "detailsUrl": run.get("details_url").cloned().unwrap_or(Value::Null),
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

pub(crate) fn post_json(path: &str, payload: &Value) -> Result<Value, Failure> {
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
