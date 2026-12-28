//! The preview cards: one view tree per kind of link, built from what the
//! GitHub API returned. The host draws the frame, the plugin name and the URL.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, CodeBlock, NodeKind, Span, Tone, avatar, badge, button, callout, caption,
    chip, column, divider, heading, list as view_list, node, rich, row, span, text,
};
use serde_json::Value;

use crate::api::Failure;
use crate::target::{Repo, Target};
use crate::{ids, markdown, strings, time};

/// Cache time for things that still change: open pull requests and
/// issues, running workflows, files at a branch.
pub const CACHE_LIVE: u32 = 60;
/// Cache time for things that are settled: merged, closed, commits, files
/// at a full sha.
pub const CACHE_SETTLED: u32 = 600;
/// Cache time for a failure, the host's minimum, so it is asked again soon.
pub const CACHE_FAILURE: u32 = 30;

/// Most lines one code block shows, whatever the settings and clicks say.
pub const MAX_CODE_LINES: usize = 400;
const MAX_CODE_BYTES: usize = 48 * 1024;
const MAX_LINE_CHARS: usize = 400;
const MAX_LABELS: usize = 12;
const MAX_JOBS: usize = 20;
const MAX_GIST_FILES: usize = 10;

/// A card and how the host should treat it.
pub struct Card {
    pub tree: Builder,
    pub cache: u32,
    /// Still running: worth a `refresh-after`.
    pub live: bool,
}

impl Card {
    fn new(tree: Builder, cache: u32) -> Self {
        Self {
            tree,
            cache,
            live: false,
        }
    }
}

// JSON access. GitHub's answers are read leniently: a missing field is empty.

pub fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub fn n(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// A count GitHub sends as a number (REST) or as the list itself (the
/// fixtures and `gh`'s GraphQL answers).
pub fn count(value: &Value, key: &str) -> u64 {
    match value.get(key) {
        Some(Value::Number(number)) => number.as_u64().unwrap_or(0),
        Some(Value::Array(items)) => items.len() as u64,
        _ => 0,
    }
}

/// The login of a `{ "login": ... }` object, or GitHub's name for a
/// deleted account.
pub fn login<'a>(value: &'a Value, key: &str) -> &'a str {
    match value.get(key).map(|a| s(a, "login")) {
        Some(login) if !login.is_empty() => login,
        _ => strings::GHOST,
    }
}

fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.trim().is_empty() {
        fallback
    } else {
        text
    }
}

fn code_span(text: &str) -> Span {
    Span {
        code: true,
        ..span(text)
    }
}

/// No card at all: the host draws none for an empty tree, so the message
/// keeps its plain link.
pub fn nothing() -> Card {
    Card::new(column(), CACHE_FAILURE)
}

pub fn cannot_preview() -> Card {
    Card::new(
        column().child(caption(strings::t("cannot-preview"))),
        CACHE_SETTLED,
    )
}

/// The one-line card shown while previews do not expand by themselves.
pub fn collapsed(target: &Target) -> Card {
    let (kind, reference) = match target {
        Target::Repo { repo } => (strings::t("kind-repo"), repo.slug()),
        Target::Pull { repo, number } => {
            (strings::t("kind-pull"), format!("{}#{number}", repo.slug()))
        }
        Target::Issue { repo, number } => (
            strings::t("kind-issue"),
            format!("{}#{number}", repo.slug()),
        ),
        Target::Commit { repo, sha } => (
            strings::t("kind-commit"),
            format!("{}@{}", repo.slug(), short_sha(sha)),
        ),
        Target::Run { repo, id } => (strings::t("kind-run"), format!("{}#{id}", repo.slug())),
        Target::Blob { repo, path, .. } => {
            (strings::t("kind-file"), format!("{}: {path}", repo.slug()))
        }
        Target::Gist { id, .. } => (strings::t("kind-gist"), short_sha(id).to_string()),
    };
    Card::new(
        row()
            .child(text(strings::collapsed(&kind, &reference)))
            .child(button(ids::preview(&target.url()), strings::t("preview"))),
        CACHE_SETTLED,
    )
}

/// What to show when GitHub gave nothing; `retry` is the id of the button
/// that runs it again.
pub fn failure(failure: &Failure, retry: String) -> Card {
    let retry = button(retry, strings::t("retry"));
    let tree = match failure {
        Failure::NotSignedIn => column()
            .child(
                callout(Tone::Warning, strings::t("not-signed-in-text"))
                    .title(strings::t("not-signed-in-title")),
            )
            .child(
                row()
                    .child(button(ids::SIGN_IN, strings::t("sign-in")).look(ButtonLook::Primary))
                    .child(retry),
            ),
        Failure::Offline => column()
            .child(callout(Tone::Warning, strings::t("offline")))
            .child(row().child(retry)),
        Failure::TooMany => column()
            .child(callout(Tone::Warning, strings::t("too-many")))
            .child(row().child(retry)),
        Failure::TooLarge => column().child(callout(Tone::Info, strings::t("too-large"))),
        Failure::NotFound => {
            let mut actions = row().child(retry);
            // A private org repo can be invisible until the org approves
            // the OAuth App or the user grants SAML access.
            if crate::login::app_access_url().is_some() {
                actions = actions.child(
                    button(ids::LOGIN_MANAGE, strings::t("manage-access")).look(ButtonLook::Ghost),
                );
            }
            column()
                .child(callout(Tone::Info, strings::t("not-found")))
                .child(actions)
        }
        Failure::Refused(reason) => column()
            .child(callout(Tone::Danger, reason.clone()).title(strings::t("failed")))
            .child(row().child(retry)),
        Failure::Status(code) => {
            let detail = strings::exit_code(i32::from(*code));
            column()
                .child(callout(Tone::Danger, detail).title(strings::t("failed")))
                .child(row().child(retry))
        }
    };
    Card::new(tree, CACHE_FAILURE)
}

// Pull requests.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Passed,
    Failed,
    Running,
}

pub struct Check {
    pub name: String,
    pub workflow: String,
    pub state: CheckState,
    /// Run time of a finished check run.
    pub seconds: Option<u64>,
}

/// The checks of `statusCheckRollup`: check runs and commit statuses.
pub fn checks(pr: &Value) -> Vec<Check> {
    list(pr, "statusCheckRollup")
        .iter()
        .map(|item| {
            let is_status =
                s(item, "__typename") == "StatusContext" || item.get("context").is_some();
            if is_status {
                let state = match s(item, "state") {
                    "SUCCESS" => CheckState::Passed,
                    "PENDING" | "EXPECTED" => CheckState::Running,
                    _ => CheckState::Failed,
                };
                return Check {
                    name: s(item, "context").into(),
                    workflow: String::new(),
                    state,
                    seconds: None,
                };
            }
            let state = if s(item, "status") != "COMPLETED" {
                CheckState::Running
            } else {
                match s(item, "conclusion") {
                    "SUCCESS" | "NEUTRAL" | "SKIPPED" => CheckState::Passed,
                    _ => CheckState::Failed,
                }
            };
            Check {
                name: s(item, "name").into(),
                workflow: s(item, "workflowName").into(),
                state,
                seconds: (state != CheckState::Running)
                    .then(|| time::seconds_between(s(item, "startedAt"), s(item, "completedAt")))
                    .flatten(),
            }
        })
        .collect()
}

pub fn count_checks(checks: &[Check], state: CheckState) -> u64 {
    checks.iter().filter(|c| c.state == state).count() as u64
}

fn pr_state(pr: &Value) -> (String, Tone) {
    match s(pr, "state") {
        "MERGED" => (strings::t("state-merged"), Tone::Info),
        "CLOSED" => (strings::t("state-closed"), Tone::Danger),
        _ if pr.get("isDraft").and_then(Value::as_bool) == Some(true) => {
            (strings::t("state-draft"), Tone::Muted)
        }
        _ => (strings::t("state-open"), Tone::Success),
    }
}

fn pr_settled(pr: &Value) -> bool {
    matches!(s(pr, "state"), "MERGED" | "CLOSED")
}

/// The rows every pull request view shares: state and merge line, checks
/// and review, the change counts, the labels.
pub fn pr_summary(pr: &Value) -> Vec<Builder> {
    let author = login(pr, "author");
    let commits = count(pr, "commits");
    let (state, tone) = pr_state(pr);
    let line = if s(pr, "state") == "MERGED" {
        strings::merged(author, commits)
    } else {
        strings::wants_to_merge(author, commits)
    };
    let mut rows = vec![
        row()
            .child(badge(state, tone))
            .child(avatar(author, None))
            .child(rich([span(line), code_span(s(pr, "baseRefName"))])),
    ];

    let checks = checks(pr);
    let mut status = row();
    let mut any = false;
    let passed = count_checks(&checks, CheckState::Passed);
    if passed > 0 {
        status = status.child(badge(strings::passed(passed), Tone::Success));
        any = true;
    }
    let failed: Vec<&str> = checks
        .iter()
        .filter(|c| c.state == CheckState::Failed)
        .map(|c| c.name.as_str())
        .collect();
    if !failed.is_empty() {
        status = status.child(badge(
            strings::failed(failed.len() as u64, &failed),
            Tone::Danger,
        ));
        any = true;
    }
    let running = count_checks(&checks, CheckState::Running);
    if running > 0 {
        status = status.child(badge(strings::running(running), Tone::Warning));
        any = true;
    }
    let review = match s(pr, "reviewDecision") {
        "REVIEW_REQUIRED" => Some((strings::t("review-required"), Tone::Warning)),
        "APPROVED" => Some((strings::t("review-approved"), Tone::Success)),
        "CHANGES_REQUESTED" => Some((strings::t("review-changes"), Tone::Danger)),
        _ => None,
    };
    if let Some((label, tone)) = review {
        status = status.child(badge(label, tone));
        any = true;
    }
    if any {
        rows.push(status);
    }

    rows.push(text(strings::change_stats(
        n(pr, "additions"),
        n(pr, "deletions"),
        n(pr, "changedFiles"),
    )));
    rows.extend(labels(pr));
    rows
}

fn labels(value: &Value) -> Option<Builder> {
    let names: Vec<&str> = list(value, "labels")
        .iter()
        .map(|l| s(l, "name"))
        .filter(|name| !name.is_empty())
        .take(MAX_LABELS)
        .collect();
    (!names.is_empty()).then(|| row().children(names.into_iter().map(chip)))
}

pub fn pull(pr: &Value, repo: &Repo, number: &str, url: &str) -> Card {
    // The body is the only row of a selectable list, so the host draws it as a
    // tab stop that opens the panel. The buttons stay outside it.
    let body = column()
        .child(caption(strings::repo_number(&repo.slug(), number)))
        .child(heading(or(s(pr, "title"), &strings::t("no-title"))))
        .children(pr_summary(pr));
    let tree = column()
        .child(
            view_list()
                .selectable(true)
                .id(ids::open_panel(repo, number))
                .child(body),
        )
        .child(
            row()
                .child(button(
                    ids::copy_checkout(number),
                    strings::checkout_command(number),
                ))
                .child(
                    button(ids::open(url), strings::t("open-in-browser")).look(ButtonLook::Ghost),
                ),
        );
    let cache = if pr_settled(pr) {
        CACHE_SETTLED
    } else {
        CACHE_LIVE
    };
    Card::new(tree, cache)
}

// Repositories.

/// Non-blank lines of the README a card shows before "Show more".
const README_LINES: usize = 6;
const README_SHORT: markdown::Limits = markdown::Limits {
    nodes: 24,
    bytes: 2 * 1024,
};
const README_FULL: markdown::Limits = markdown::Limits {
    nodes: 1_200,
    bytes: 96 * 1024,
};

/// The start of a README: the badges, pictures and HTML on top are skipped,
/// then at most [`README_LINES`] lines, stopping before a second section.
/// The flag says whether anything was left out.
fn excerpt(readme: &str) -> (String, bool) {
    let mut lines = readme
        .lines()
        .skip_while(|line| {
            let line = line.trim();
            line.is_empty()
                || line.starts_with('<')
                || line.starts_with("![")
                || line.starts_with("[![")
        })
        .peekable();
    let mut out = String::new();
    let (mut taken, mut prose) = (0, false);
    while let Some(line) = lines.peek() {
        let blank = line.trim().is_empty();
        let heading = line.starts_with('#');
        if taken == README_LINES || (heading && prose) {
            break;
        }
        taken += usize::from(!blank);
        prose |= !blank && !heading;
        out.push_str(line);
        out.push('\n');
        lines.next();
    }
    let more = lines.any(|line| !line.trim().is_empty()) || out.len() > README_SHORT.bytes / 2;
    (out, more)
}

/// A repository: its facts as one selectable row (a click opens it), then
/// the README, short or whole.
pub fn repository(info: &Value, repo: &Repo, readme: Option<&str>, expanded: bool) -> Card {
    let url = Target::Repo { repo: repo.clone() }.url();
    let mut body = column().child(heading(or(s(info, "full_name"), &repo.slug())));
    let description = s(info, "description");
    if !description.trim().is_empty() {
        body = body.child(text(description));
    }
    let mut facts = vec![
        strings::stars(n(info, "stargazers_count")),
        strings::forks(n(info, "forks_count")),
    ];
    let language = s(info, "language");
    if !language.is_empty() {
        facts.push(language.into());
    }
    let updated = or(s(info, "pushed_at"), s(info, "updated_at"));
    if !updated.is_empty() {
        facts.push(strings::updated(&time::relative(time::now(), updated)));
    }
    body = body.child(caption(facts.join(" · ")));
    let topics: Vec<&str> = list(info, "topics")
        .iter()
        .filter_map(Value::as_str)
        .take(MAX_LABELS)
        .collect();
    if !topics.is_empty() {
        body = body.child(row().children(topics.into_iter().map(chip)));
    }
    let mut tree = column().child(view_list().selectable(true).id(ids::open(&url)).child(body));
    if let Some(readme) = readme.filter(|r| !r.trim().is_empty()) {
        let (short, more) = excerpt(readme);
        let nodes = if expanded {
            markdown::render(readme, README_FULL, &url)
        } else {
            markdown::render(&short, README_SHORT, &url)
        };
        tree = tree.child(divider()).children(nodes);
        if more {
            let label = strings::t(if expanded {
                "repo-show-less"
            } else {
                "repo-show-more"
            });
            tree = tree.child(
                row().child(button(ids::readme(!expanded, &url), label).look(ButtonLook::Ghost)),
            );
        }
    }
    Card::new(tree, CACHE_SETTLED)
}

// Issues.

pub fn issue(issue: &Value, repo: &Repo, number: &str) -> Card {
    let closed = s(issue, "state") == "CLOSED";
    let (state, tone) = if closed {
        (strings::t("state-closed"), Tone::Info)
    } else {
        (strings::t("state-open"), Tone::Success)
    };
    let when = time::relative(time::now(), s(issue, "createdAt"));
    let mut line = strings::opened_by(&when, login(issue, "author"));
    line.push_str(" · ");
    line.push_str(&strings::comments(count(issue, "comments")));
    let assignees: Vec<&str> = list(issue, "assignees")
        .iter()
        .map(|a| s(a, "login"))
        .filter(|l| !l.is_empty())
        .collect();
    let mut meta = row().child(badge(state, tone));
    if assignees.is_empty() {
        meta = meta.child(text(line));
    } else {
        line.push_str(&format!(
            " · {} {}",
            strings::t("assigned-to"),
            assignees.join(", ")
        ));
        meta = meta
            .child(text(line))
            .children(assignees.iter().take(3).map(|a| avatar(*a, None)));
    }
    // One selectable list row, as on a pull request: a click on the card
    // opens the issue in the browser.
    let body = column()
        .child(caption(strings::repo_issue(&repo.slug(), number)))
        .child(heading(or(s(issue, "title"), &strings::t("no-title"))))
        .child(meta)
        .children(labels(issue));
    let url = Target::Issue {
        repo: repo.clone(),
        number: number.to_string(),
    }
    .url();
    let tree = column().child(view_list().selectable(true).id(ids::open(&url)).child(body));
    Card::new(tree, if closed { CACHE_SETTLED } else { CACHE_LIVE })
}

// Commits.

pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

pub fn commit(commit: &Value, repo: &Repo, sha: &str) -> Card {
    let inner = commit.get("commit").unwrap_or(&Value::Null);
    let message = s(inner, "message");
    let title = message.lines().next().unwrap_or_default();
    let git_author = inner.get("author").unwrap_or(&Value::Null);
    let author = match commit.get("author").map(|a| s(a, "login")) {
        Some(login) if !login.is_empty() => login,
        _ => or(s(git_author, "name"), strings::GHOST),
    };
    let date = match inner.get("committer").map(|c| s(c, "date")) {
        Some(date) if !date.is_empty() => date,
        _ => s(git_author, "date"),
    };
    let stats = commit.get("stats").unwrap_or(&Value::Null);
    let line = format!(
        "{} · {}",
        strings::committed(author, &time::relative(time::now(), date)),
        strings::change_stats_in(
            n(stats, "additions"),
            n(stats, "deletions"),
            list(commit, "files").len() as u64
        )
    );
    let full = or(s(commit, "sha"), sha);
    let tree = column()
        .child(caption(strings::repo_commit(&repo.slug(), short_sha(full))))
        .child(heading(or(title, &strings::t("no-title"))))
        .child(text(line));
    Card::new(tree, CACHE_SETTLED)
}

// Workflow runs.

fn run_state(status: &str, conclusion: &str) -> (String, Tone) {
    match status {
        "completed" => match conclusion {
            "success" => (strings::t("run-success"), Tone::Success),
            "failure" | "startup_failure" => (strings::t("run-failed"), Tone::Danger),
            "cancelled" => (strings::t("run-cancelled"), Tone::Muted),
            "skipped" => (strings::t("run-skipped"), Tone::Muted),
            "timed_out" => (strings::t("run-timed-out"), Tone::Danger),
            "neutral" => (strings::t("run-neutral"), Tone::Muted),
            "action_required" => (strings::t("run-action-required"), Tone::Warning),
            _ => (strings::t("run-completed"), Tone::Muted),
        },
        "in_progress" => (strings::t("run-in-progress"), Tone::Warning),
        _ => (strings::t("run-queued"), Tone::Muted),
    }
}

/// `jobs` is the `.../jobs` answer, when it could be read.
pub fn run(run: &Value, jobs: Option<&Value>, id: &str) -> Card {
    let now = time::now();
    let status = s(run, "status");
    let live = status != "completed";
    let (state, tone) = run_state(status, s(run, "conclusion"));
    let kind_run = strings::t("kind-run");
    let workflow = match s(run, "path").rsplit('/').next() {
        Some(file) if !file.is_empty() => file,
        _ => or(s(run, "name"), &kind_run),
    };
    let number = match n(run, "run_number") {
        0 => id.to_string(),
        number => number.to_string(),
    };
    let started = s(run, "run_started_at");
    let elapsed = if live {
        now.and_then(|now| time::seconds_since(now, started))
    } else {
        time::seconds_between(started, s(run, "updated_at"))
    };
    let mut state_line = match elapsed {
        Some(seconds) => vec![span(format!("· {}", strings::duration(seconds)))],
        None => Vec::new(),
    };
    let branch = s(run, "head_branch");
    if !branch.is_empty() {
        state_line.push(span(format!(" {}", strings::on_branch(""))));
        state_line.push(code_span(branch));
    }
    let mut head = row().child(badge(state, tone));
    if !state_line.is_empty() {
        head = head.child(rich(state_line));
    }
    let mut tree = column()
        .child(caption(strings::run_title(workflow, &number)))
        .child(heading(or(
            s(run, "display_title"),
            or(s(run, "name"), &strings::t("kind-run")),
        )))
        .child(head);
    let all = jobs.map_or(&[][..], |j| list(j, "jobs"));
    for job in all.iter().take(MAX_JOBS) {
        let job_status = s(job, "status");
        let (label, tone) = run_state(job_status, s(job, "conclusion"));
        let detail = match job_status {
            "completed" => time::seconds_between(s(job, "started_at"), s(job, "completed_at"))
                .map(strings::duration)
                .unwrap_or_default(),
            "in_progress" => strings::t("job-running"),
            _ => strings::t("job-queued"),
        };
        let mut line = row()
            .child(text(or(s(job, "name"), &strings::t("kind-run"))))
            .child(badge(label, tone));
        if !detail.is_empty() {
            line = line.child(caption(detail));
        }
        tree = tree.child(line);
    }
    if all.len() > MAX_JOBS {
        tree = tree.child(caption(strings::more_jobs((all.len() - MAX_JOBS) as u64)));
    }
    Card {
        tree,
        cache: if live { CACHE_LIVE } else { CACHE_SETTLED },
        live,
    }
}

// Code.

/// The display name and the `code` node language of a file name.
pub fn language(file: &str) -> (String, Option<&'static str>) {
    let name = file.rsplit('/').next().unwrap_or(file);
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "dockerfile" => return ("Dockerfile".into(), Some("dockerfile")),
        "makefile" => return ("Makefile".into(), Some("makefile")),
        _ => {}
    }
    let extension = match lower.rsplit_once('.') {
        Some((_, extension)) => extension,
        None => return (strings::t("plain-text"), None),
    };
    let (display, id) = match extension {
        "rs" => ("Rust", "rust"),
        "py" => ("Python", "python"),
        "js" | "mjs" | "cjs" => ("JavaScript", "javascript"),
        "jsx" => ("JavaScript", "jsx"),
        "ts" | "mts" | "cts" => ("TypeScript", "typescript"),
        "tsx" => ("TypeScript", "tsx"),
        "go" => ("Go", "go"),
        "rb" => ("Ruby", "ruby"),
        "java" => ("Java", "java"),
        "kt" | "kts" => ("Kotlin", "kotlin"),
        "swift" => ("Swift", "swift"),
        "c" | "h" => ("C", "c"),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => ("C++", "cpp"),
        "cs" => ("C#", "csharp"),
        "php" => ("PHP", "php"),
        "sh" | "bash" | "zsh" => ("Shell", "shell"),
        "json" => ("JSON", "json"),
        "toml" => ("TOML", "toml"),
        "yml" | "yaml" => ("YAML", "yaml"),
        "md" | "markdown" => ("Markdown", "markdown"),
        "html" | "htm" => ("HTML", "html"),
        "css" => ("CSS", "css"),
        "scss" => ("SCSS", "scss"),
        "sql" => ("SQL", "sql"),
        "xml" | "svg" => ("XML", "xml"),
        "lua" => ("Lua", "lua"),
        "zig" => ("Zig", "zig"),
        "ex" | "exs" => ("Elixir", "elixir"),
        "hs" => ("Haskell", "haskell"),
        "scala" => ("Scala", "scala"),
        "dart" => ("Dart", "dart"),
        "wit" => ("WIT", "wit"),
        "ftl" => ("Fluent", "fluent"),
        _ => return (strings::t("plain-text"), None),
    };
    (display.to_string(), Some(id))
}

/// A code block of `content` with its footer.
///
/// Shows the selected `lines` (or the file from its first line), at most
/// `limit` of them. A selection that starts past line 1 carries its real
/// line numbers in the text, because a `code` node numbers from 1.
/// `more` makes the id of the "Show N more lines" button from the next
/// limit; `step` is how many lines one click adds.
fn code_nodes(
    content: &str,
    file: &str,
    lines: Option<(u32, u32)>,
    limit: usize,
    step: usize,
    more: impl Fn(usize) -> String,
) -> Vec<Builder> {
    let all: Vec<&str> = content.lines().collect();
    let total = all.len();
    if total == 0 {
        return vec![caption(strings::t("empty-file"))];
    }
    let mut out = Vec::new();
    let selection = match lines {
        Some((first, _)) if first as usize > total => {
            out.push(caption(strings::t("lines-out-of-range")));
            None
        }
        other => other,
    };
    let (first, last) = match selection {
        Some((first, last)) => (first as usize, (last as usize).min(total)),
        None => (1, total),
    };
    let selected = last - first + 1;
    let wanted = selected.min(limit).min(MAX_CODE_LINES);
    let width = (first + wanted - 1).to_string().len();
    let mut body = String::new();
    let mut shown = 0;
    for (offset, line) in all[first - 1..first - 1 + wanted].iter().enumerate() {
        let line: String = line.chars().take(MAX_LINE_CHARS).collect();
        if shown > 0 && body.len() + line.len() + width + 3 > MAX_CODE_BYTES {
            break;
        }
        if shown > 0 {
            body.push('\n');
        }
        if first > 1 {
            body.push_str(&format!("{:>width$}  ", first + offset));
        }
        body.push_str(&line);
        shown += 1;
    }
    let cut_by_size = shown < wanted;
    let (display, id) = language(file);
    out.push(node(NodeKind::Code(CodeBlock {
        text: body,
        language: id.map(Into::into),
        line_numbers: first == 1,
        highlight: selection.map(|_| (1, shown as u32)),
    })));
    let mut footer = row();
    let remaining = selected - shown;
    if remaining > 0 && !cut_by_size && shown < MAX_CODE_LINES {
        footer = footer.child(button(
            more(shown + step),
            strings::show_more_lines(remaining.min(step) as u64),
        ));
    }
    out.push(footer.child(caption(strings::code_caption(
        &display,
        shown as u64,
        total as u64,
    ))));
    out
}

/// A file at a ref. `content` is `None` while code previews are off.
pub fn blob(target: &Target, content: Option<&[u8]>, limit: usize, step: usize) -> Card {
    let Target::Blob {
        git_ref,
        path,
        lines,
        ..
    } = target
    else {
        return cannot_preview();
    };
    let mut tree = column().child(caption(strings::file_lines(path, *lines)));
    let url = target.url();
    tree = match content {
        None => tree.child(caption(strings::t("code-off"))),
        Some(bytes) => match std::str::from_utf8(bytes) {
            Ok(content) if !content.contains('\0') => {
                tree.children(code_nodes(content, path, *lines, limit, step, |next| {
                    ids::more(next, &url)
                }))
            }
            _ => tree.child(caption(strings::t("binary-file"))),
        },
    };
    let at_sha = git_ref.len() == 40 && git_ref.bytes().all(|b| b.is_ascii_hexdigit());
    Card::new(tree, if at_sha { CACHE_SETTLED } else { CACHE_LIVE })
}

pub fn gist(gist: &Value, target: &Target, show_code: bool, limit: usize, step: usize) -> Card {
    let owner = login(gist, "owner");
    let mut tree = column()
        .child(caption(strings::gist_by(owner)))
        .child(heading(or(
            s(gist, "description"),
            &strings::t("no-description"),
        )));
    let files: Vec<&Value> = gist
        .get("files")
        .and_then(Value::as_object)
        .map(|files| files.values().collect())
        .unwrap_or_default();
    let names: Vec<&str> = files
        .iter()
        .map(|f| s(f, "filename"))
        .filter(|name| !name.is_empty())
        .collect();
    if !names.is_empty() {
        tree =
            tree.child(row().children(names.iter().take(MAX_GIST_FILES).map(|name| chip(*name))));
    }
    if names.len() > MAX_GIST_FILES {
        tree = tree.child(caption(strings::more_files_on_github(
            (names.len() - MAX_GIST_FILES) as u64,
        )));
    }
    if show_code && let Some(first) = files.first() {
        let url = target.url();
        tree = tree.children(code_nodes(
            s(first, "content"),
            s(first, "filename"),
            None,
            limit,
            step,
            |next| ids::more(next, &url),
        ));
    }
    Card::new(tree, CACHE_LIVE)
}
