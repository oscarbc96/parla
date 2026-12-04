//! Running the user's `gh`. Only the argument lists built here are ever
//! run, and each one matches a shape in `plugin.toml`: the reads an `allow`
//! shape, the writes ([`pr_comment`], [`pr_review`], [`issue_create`]) a
//! `write` shape, which the host runs only while a user action is handled.

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::exec;
use serde_json::Value;

use crate::target::Repo;

pub const PROGRAM: &str = "gh";

pub const PR_CARD_FIELDS: &str = "number,title,state,isDraft,author,baseRefName,headRefName,\
commits,additions,deletions,changedFiles,labels,reviewDecision,statusCheckRollup,url";
pub const PR_PANEL_FIELDS: &str = "number,title,state,isDraft,author,baseRefName,headRefName,\
commits,additions,deletions,changedFiles,labels,reviewDecision,statusCheckRollup,url,\
body,files,comments,reviews";
pub const ISSUE_FIELDS: &str = "number,title,state,author,createdAt,comments,assignees,labels,url";
const RAW_ACCEPT: &str = "Accept: application/vnd.github.raw+json";

/// Why a `gh` run gave nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NotSignedIn,
    /// The host refused the program or could not find it.
    Missing,
    /// The host's run limit or GitHub's rate limit.
    TooMany,
    /// More output than the host passes on.
    TooLarge,
    NotFound,
    /// Anything else, with gh's exit code when it ran.
    Other(Option<i32>),
    /// A write `gh` refused, with the first line of what it said (for
    /// example that you cannot approve your own pull request).
    Refused(String),
    /// A write the user did not allow in the app's confirmation: `gh` never
    /// ran.
    Declined,
}

/// A review the panel can submit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Approve,
    RequestChanges,
}

/// Longest reason kept from a refused write.
const MAX_REASON_CHARS: usize = 200;

/// `gh pr comment`: posts `body` on the pull request as the user. The body
/// is trimmed; an empty one runs nothing.
pub fn pr_comment(repo: &Repo, number: &str, body: &str) -> Result<(), Failure> {
    let body = body.trim();
    if body.is_empty() {
        return Err(Failure::Other(None));
    }
    write(vec![
        "pr".into(),
        "comment".into(),
        number.into(),
        "-R".into(),
        repo.slug(),
        format!("--body={body}"),
    ])
    .map(drop)
}

/// `gh issue create`: opens an issue in `repo` as the user and gives back
/// its address, the last line gh prints. Title and body are trimmed; each
/// is one argument with its flag, so nothing in them is read as another
/// argument. An empty one runs nothing.
pub fn issue_create(repo: &Repo, title: &str, body: &str) -> Result<String, Failure> {
    let (title, body) = (title.trim(), body.trim());
    if title.is_empty() || body.is_empty() {
        return Err(Failure::Other(None));
    }
    let out = write(vec![
        "issue".into(),
        "create".into(),
        "-R".into(),
        repo.slug(),
        format!("--title={title}"),
        format!("--body={body}"),
    ])?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned())
}

/// `gh pr review`: approves or requests changes as the user. The body is
/// trimmed and an empty one is no body; requesting changes needs one, and
/// runs nothing without it.
pub fn pr_review(
    repo: &Repo,
    number: &str,
    review: Review,
    body: Option<&str>,
) -> Result<(), Failure> {
    let body = body.map(str::trim).filter(|body| !body.is_empty());
    let flag = match review {
        Review::Approve => "--approve",
        Review::RequestChanges if body.is_none() => return Err(Failure::Other(None)),
        Review::RequestChanges => "--request-changes",
    };
    let mut args: Vec<String> = vec![
        "pr".into(),
        "review".into(),
        number.into(),
        "-R".into(),
        repo.slug(),
        flag.into(),
    ];
    // The text is one argument with its flag, so nothing in it is read as
    // another argument.
    args.extend(body.map(|body| format!("--body={body}")));
    write(args).map(drop)
}

/// Runs one write and gives back what gh printed. The host asks the user
/// first and answers `cancelled` for a no. A refusal by gh keeps gh's own
/// first line.
fn write(args: Vec<String>) -> Result<Vec<u8>, Failure> {
    let out = exec::run(PROGRAM, &args).map_err(|error| match error {
        Error::Cancelled => Failure::Declined,
        // A host with nobody to ask refuses every write.
        Error::Denied(why) if why.contains("confirm") => Failure::Declined,
        other => host_failure(other),
    })?;
    if out.exit_code == 0 {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if let Some(known) = known(out.exit_code, &stderr.to_lowercase()) {
        return Err(known);
    }
    let reason = stderr.lines().map(str::trim).find(|line| !line.is_empty());
    Err(match reason {
        Some(line) => Failure::Refused(line.chars().take(MAX_REASON_CHARS).collect()),
        None => Failure::Other(Some(out.exit_code)),
    })
}

pub fn pr_view(repo: &Repo, number: &str, fields: &str) -> Result<Value, Failure> {
    json(&["pr", "view", number, "-R", &repo.slug(), "--json", fields])
}

pub fn pr_diff(repo: &Repo, number: &str) -> Result<String, Failure> {
    let out = run(&["pr", "diff", number, "-R", &repo.slug()])?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub fn issue_view(repo: &Repo, number: &str) -> Result<Value, Failure> {
    json(&[
        "issue",
        "view",
        number,
        "-R",
        &repo.slug(),
        "--json",
        ISSUE_FIELDS,
    ])
}

/// `gh api repos/<owner>/<repo>/<rest>`, a GET.
pub fn api_repo(repo: &Repo, rest: &str) -> Result<Value, Failure> {
    json(&["api", &format!("repos/{}/{rest}", repo.slug())])
}

pub fn api_gist(id: &str) -> Result<Value, Failure> {
    json(&["api", &format!("gists/{id}")])
}

/// The raw bytes of a file at a ref. The ref travels as a field of an
/// explicit GET, which gh sends as the query string.
pub fn file_at_ref(repo: &Repo, git_ref: &str, path: &str) -> Result<Vec<u8>, Failure> {
    run(&[
        "api",
        "-X",
        "GET",
        "-H",
        RAW_ACCEPT,
        &format!("repos/{}/contents/{path}", repo.slug()),
        "-f",
        &format!("ref={git_ref}"),
    ])
}

fn json(args: &[&str]) -> Result<Value, Failure> {
    let out = run(args)?;
    serde_json::from_slice(&out).map_err(|_| Failure::Other(None))
}

fn run(args: &[&str]) -> Result<Vec<u8>, Failure> {
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let out = exec::run(PROGRAM, &args).map_err(host_failure)?;
    if out.exit_code == 0 {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
    Err(classify(out.exit_code, &stderr))
}

fn host_failure(error: Error) -> Failure {
    match error {
        Error::Denied(_) | Error::NotFound => Failure::Missing,
        Error::Limit(what) => {
            let what = what.to_lowercase();
            if ["stdout", "output", "size", "bytes"]
                .iter()
                .any(|w| what.contains(w))
            {
                Failure::TooLarge
            } else {
                Failure::TooMany
            }
        }
        Error::Failed(what) => {
            let what = what.to_lowercase();
            if ["not found", "missing", "no such file"]
                .iter()
                .any(|w| what.contains(w))
            {
                Failure::Missing
            } else {
                Failure::Other(None)
            }
        }
        _ => Failure::Other(None),
    }
}

/// What the exit code and the (lower case) message say on their own. gh
/// exits 4 when it needs authentication; older versions only say so.
fn known(exit_code: i32, stderr: &str) -> Option<Failure> {
    let has = |words: &[&str]| words.iter().any(|w| stderr.contains(w));
    if exit_code == 4
        || has(&[
            "gh auth login",
            "not logged in",
            "http 401",
            "bad credentials",
        ])
    {
        Some(Failure::NotSignedIn)
    } else if has(&["rate limit", "http 429"]) {
        Some(Failure::TooMany)
    } else if has(&["http 404", "could not resolve to", "not found"]) {
        Some(Failure::NotFound)
    } else {
        None
    }
}

fn classify(exit_code: i32, stderr: &str) -> Failure {
    if let Some(known) = known(exit_code, stderr) {
        known
    } else if !signed_in() {
        Failure::NotSignedIn
    } else {
        Failure::Other(Some(exit_code))
    }
}

/// `gh auth status` exits non-zero without a usable account. A run the
/// host refuses says nothing about the account.
fn signed_in() -> bool {
    let args = ["auth".to_string(), "status".to_string()];
    exec::run(PROGRAM, &args).map_or(true, |out| out.exit_code == 0)
}
