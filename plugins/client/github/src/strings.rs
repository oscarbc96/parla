//! Every string the user can see, in one place so the plugin can be
//! localised later. English only for now.

pub const CANNOT_PREVIEW: &str = "Cannot preview this link";

pub const KIND_PULL: &str = "Pull request";
pub const KIND_ISSUE: &str = "Issue";
pub const KIND_COMMIT: &str = "Commit";
pub const KIND_RUN: &str = "Workflow run";
pub const KIND_FILE: &str = "File";
pub const KIND_GIST: &str = "Gist";

pub const PREVIEW: &str = "Preview";
pub const OPEN_PANEL: &str = "Open PR panel";
pub const OPEN_IN_BROWSER: &str = "Open in browser";
pub const RETRY: &str = "Retry";
pub const REFRESH: &str = "Refresh";

pub const STATE_OPEN: &str = "Open";
pub const STATE_MERGED: &str = "Merged";
pub const STATE_CLOSED: &str = "Closed";
pub const STATE_DRAFT: &str = "Draft";

pub const REVIEW_REQUIRED: &str = "Review required";
pub const REVIEW_APPROVED: &str = "Approved";
pub const REVIEW_CHANGES: &str = "Changes requested";
pub const REVIEW_COMMENTED: &str = "commented";
pub const REVIEW_APPROVED_VERB: &str = "approved";
pub const REVIEW_CHANGES_VERB: &str = "requested changes";
pub const REVIEW_DISMISSED_VERB: &str = "review dismissed";

pub const NOT_SIGNED_IN_TITLE: &str = "Not signed in to GitHub";
pub const NOT_SIGNED_IN_TEXT: &str = "Sign in with GitHub to preview links and post from the panel. Parla keeps the token in your system keychain.";
pub const SIGN_IN: &str = "Sign in to GitHub";
pub const OFFLINE: &str = "Could not reach GitHub. Check your connection and try again.";
pub const TOO_MANY: &str = "Too many requests, try again in a minute";
pub const NOT_FOUND: &str = "Not found, or your GitHub account cannot see it";
pub const MANAGE_ACCESS: &str = "Manage GitHub access";
pub const TOO_LARGE: &str = "This is too large to preview";
pub const FAILED: &str = "Could not load this preview";

pub const LOGIN_TITLE: &str = "Sign in to GitHub";
pub const LOGIN_NOT_CONFIGURED_TITLE: &str = "GitHub sign-in is not configured";
pub const LOGIN_NOT_CONFIGURED_TEXT: &str =
    "This build of the plugin has no GitHub client ID. Install the official package.";
pub const LOGIN_DEVICE_URL: &str = "https://github.com/login/device";
pub const LOGIN_CODE_TEXT: &str = "Enter this code on GitHub to authorize Parla:";
pub const LOGIN_CODE_EXPIRES: &str =
    "The code works for 15 minutes. Parla checks again every few seconds.";
pub const LOGIN_OPEN: &str = "Open GitHub sign-in";
pub const LOGIN_COPY_CODE: &str = "Copy code";
pub const LOGIN_WAITING: &str = "Waiting for you to authorize Parla…";
pub const LOGIN_SIGNED_IN_TITLE: &str = "Signed in to GitHub";
pub const LOGIN_SIGNED_IN_TEXT: &str = "Previews and posts use this GitHub account.";
pub const LOGIN_CLOSE: &str = "Close";
pub const LOGIN_SIGN_OUT: &str = "Sign out";
pub const LOGIN_RETRY: &str = "Try again";
pub const LOGIN_SIGNED_OUT_TITLE: &str = "Signed out of GitHub";
pub const LOGIN_SIGNED_OUT_TEXT: &str = "The GitHub token was removed from your keychain.";
pub const LOGIN_EXPIRED_TITLE: &str = "The code expired";
pub const LOGIN_EXPIRED_TEXT: &str = "Start again for a new code.";
pub const LOGIN_DENIED_TITLE: &str = "Sign-in cancelled";
pub const LOGIN_DENIED_TEXT: &str = "Nothing was saved. Try again when you are ready.";
pub const LOGIN_FAILED_TITLE: &str = "Could not sign in";
pub const LOGIN_FAILED_TEXT: &str = "GitHub did not answer. Try again.";

pub const GHOST: &str = "ghost";
pub const NO_TITLE: &str = "(no title)";
pub const NO_DESCRIPTION: &str = "(no description)";
pub const CODE_OFF: &str = "Code previews are turned off in this plugin's settings";
pub const BINARY_FILE: &str = "Binary file not shown";
pub const EMPTY_FILE: &str = "Empty file";
pub const LINES_OUT_OF_RANGE: &str = "The linked lines are past the end of this file";
pub const PLAIN_TEXT: &str = "Text";

pub const RUN_QUEUED: &str = "Queued";
pub const RUN_IN_PROGRESS: &str = "In progress";
pub const RUN_SUCCESS: &str = "Success";
pub const RUN_FAILED: &str = "Failed";
pub const RUN_CANCELLED: &str = "Cancelled";
pub const RUN_SKIPPED: &str = "Skipped";
pub const RUN_TIMED_OUT: &str = "Timed out";
pub const RUN_NEUTRAL: &str = "Neutral";
pub const RUN_ACTION_REQUIRED: &str = "Action required";
pub const RUN_COMPLETED: &str = "Completed";
pub const JOB_RUNNING: &str = "running";
pub const JOB_QUEUED: &str = "queued";
pub const ACTIONS: &str = "Actions";

pub const CHECK_PASSED: &str = "Passed";
pub const CHECK_FAILED: &str = "Failed";
pub const CHECK_RUNNING: &str = "Running";
pub const NO_CHECKS: &str = "No checks";

pub const TAB_OVERVIEW: &str = "Overview";
pub const TAB_FILES: &str = "Files";
pub const TAB_CHECKS: &str = "Checks";
pub const TAB_CONVERSATION: &str = "Conversation";
pub const NO_BODY: &str = "No description provided.";
/// Under a description or a comment that was cut to fit the panel.
pub const SHOW_ON_GITHUB: &str = "Show on GitHub";
/// The same, when there is no GitHub address to link to.
pub const TEXT_CUT: &str = "This text was cut short.";
/// An image without alt text: plugin views do not draw images.
pub const IMAGE: &str = "Image";
pub const ALERT_NOTE: &str = "Note";
pub const ALERT_TIP: &str = "Tip";
pub const ALERT_IMPORTANT: &str = "Important";
pub const ALERT_WARNING: &str = "Warning";
pub const ALERT_CAUTION: &str = "Caution";
pub const NO_COMMENTS: &str = "No comments yet";
pub const REPLY_LABEL: &str = "Reply";
pub const REPLY_PLACEHOLDER: &str = "Write a reply";
pub const REPLY: &str = "Reply";
pub const APPROVE: &str = "Approve";
pub const REQUEST_CHANGES: &str = "Request changes";
pub const OPEN_ON_GITHUB: &str = "Open on GitHub";
pub const POSTED_AS_YOU: &str = "Posted as you through GitHub. Parla asks before each post.";
pub const CONFIRM_POST: &str = "Post this as you?";
pub const CONFIRM_REPLY: &str = "Reply on this pull request";
pub const CONFIRM_APPROVE: &str = "Approve this pull request";
pub const CONFIRM_CHANGES: &str = "Request changes on this pull request";
pub const POST_NOW: &str = "Post";
pub const KEEP_EDITING: &str = "Keep editing";
pub const CONFIRM_ISSUE: &str = "Create this issue as you?";
pub const ISSUE_CREATE_NOW: &str = "Create issue";
pub const WRITE_FIRST: &str = "Write what should change first.";
pub const REPLY_POSTED: &str = "Reply posted";
pub const PR_APPROVED: &str = "Pull request approved";
pub const CHANGES_REQUESTED: &str = "Changes requested";
pub const NOT_POSTED: &str = "Not posted";
pub const NOT_POSTED_TEXT: &str = "GitHub could not post this. Try again.";
pub const TEXT_TOO_LONG: &str = "This text is too long to post";
pub const ISSUE_HEADING: &str = "New issue";
pub const ISSUE_INTRO: &str =
    "Filled in from the message. Created as you through GitHub after a confirmation.";
pub const ISSUE_REPO_LABEL: &str = "Repository";
pub const ISSUE_REPO_OTHER: &str = "Or another repository";
pub const ISSUE_REPO_PLACEHOLDER: &str = "owner/repo";
pub const ISSUE_TITLE_LABEL: &str = "Title";
pub const ISSUE_BODY_LABEL: &str = "Description";
pub const ISSUE_CREATE: &str = "Create issue";
pub const ISSUE_CANCEL: &str = "Cancel";
pub const ISSUE_CLOSE: &str = "Close";
pub const ISSUE_REPO_FIRST: &str = "Choose a repository, or type one as owner/repo.";
pub const ISSUE_TITLE_FIRST: &str = "Write a title first.";
pub const ISSUE_BODY_FIRST: &str = "Write a description first.";
pub const ISSUE_NOT_CREATED: &str = "Not created";
pub const ISSUE_NOT_CREATED_TEXT: &str = "GitHub could not create the issue. Try again.";
pub const ISSUE_CREATED: &str = "Issue created";
pub const ISSUE_CREATED_TEXT: &str = "GitHub created the issue as you.";
pub const DIFF_UNAVAILABLE: &str =
    "The diff is too large or could not be loaded. Open the pull request on GitHub to see it.";
pub const DIFF_CUT: &str = "This diff was cut short. See the rest on GitHub.";
pub const FILES_NOT_LOADED: &str = "Files did not load.";
pub const CHECKS_NOT_LOADED: &str = "Checks did not load.";
pub const REFRESH_FAILED: &str = "Could not update. Showing what was loaded before.";
pub const BINARY_DIFF: &str = "Binary file";

/// "1 commit", "3 commits".
pub fn count(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

pub fn commits(n: u64) -> String {
    count(n, "commit", "commits")
}

pub fn files(n: u64) -> String {
    count(n, "file", "files")
}

pub fn comments(n: u64) -> String {
    count(n, "comment", "comments")
}

pub fn lines(n: u64) -> String {
    count(n, "line", "lines")
}

/// "jweber wants to merge 1 commit into " (the branch follows as code).
pub fn wants_to_merge(author: &str, commits_n: u64) -> String {
    format!("{author} wants to merge {} into ", commits(commits_n))
}

pub fn merged(author: &str, commits_n: u64) -> String {
    format!("{author} merged {} into ", commits(commits_n))
}

pub fn passed(n: u64) -> String {
    format!("{n} passed")
}

pub fn running(n: u64) -> String {
    format!("{n} running")
}

/// "1 failed clippy", "3 failed clippy, test +1".
pub fn failed(n: u64, names: &[&str]) -> String {
    let shown: Vec<&str> = names.iter().take(2).copied().collect();
    let mut out = format!("{n} failed");
    if !shown.is_empty() {
        out.push(' ');
        out.push_str(&shown.join(", "));
    }
    if names.len() > shown.len() {
        out.push_str(&format!(" +{}", names.len() - shown.len()));
    }
    out
}

pub fn added(n: u64) -> String {
    format!("+{n}")
}

/// With the minus sign U+2212, as the design draws it.
pub fn removed(n: u64) -> String {
    format!("\u{2212}{n}")
}

/// "+142 −37 · 14 files".
pub fn change_stats(additions: u64, deletions: u64, files_n: u64) -> String {
    format!(
        "{} {} · {}",
        added(additions),
        removed(deletions),
        files(files_n)
    )
}

/// "+6 −6 in 3 files".
pub fn change_stats_in(additions: u64, deletions: u64, files_n: u64) -> String {
    format!(
        "{} {} in {}",
        added(additions),
        removed(deletions),
        files(files_n)
    )
}

/// "opened 2 hours ago by praman".
pub fn opened_by(when: &str, author: &str) -> String {
    if when.is_empty() {
        format!("opened by {author}")
    } else {
        format!("opened {when} by {author}")
    }
}

pub const ASSIGNED_TO: &str = "assigned to";

/// "mvidal committed 4 minutes ago".
pub fn committed(author: &str, when: &str) -> String {
    if when.is_empty() {
        format!("{author} committed")
    } else {
        format!("{author} committed {when}")
    }
}

pub fn repo_number(repo: &str, number: &str) -> String {
    format!("{repo} · #{number}")
}

pub fn repo_issue(repo: &str, number: &str) -> String {
    format!("{repo} · issue #{number}")
}

pub fn repo_commit(repo: &str, short_sha: &str) -> String {
    format!("{repo} · commit {short_sha}")
}

/// "Actions · ci.yml · run #2048".
pub fn run_title(workflow: &str, number: &str) -> String {
    format!("{ACTIONS} · {workflow} · run #{number}")
}

pub fn on_branch(branch: &str) -> String {
    format!("on {branch}")
}

pub fn more_jobs(n: u64) -> String {
    format!("{} more", count(n, "job", "jobs"))
}

pub fn more_checks(n: u64) -> String {
    format!("{} more", count(n, "check", "checks"))
}

pub fn more_comments(n: u64) -> String {
    format!("{} on GitHub", count(n, "more comment", "more comments"))
}

/// "crates/themes/src/theme.rs · L40–58".
pub fn file_lines(path: &str, lines: Option<(u32, u32)>) -> String {
    match lines {
        Some((a, b)) if a == b => format!("{path} · L{a}"),
        Some((a, b)) => format!("{path} · L{a}\u{2013}{b}"),
        None => path.to_string(),
    }
}

pub fn show_more_lines(n: u64) -> String {
    format!("Show {} more {}", n, if n == 1 { "line" } else { "lines" })
}

/// "Rust · 19 / 212 lines".
pub fn code_caption(language: &str, shown: u64, total: u64) -> String {
    format!("{language} · {shown} / {}", lines(total))
}

pub fn gist_by(owner: &str) -> String {
    format!("Gist by {owner}")
}

pub fn more_files_on_github(n: u64) -> String {
    format!("{} on GitHub", count(n, "more file", "more files"))
}

/// "via api.github.com · 09:14 UTC".
pub fn via(_number: &str, when: &str) -> String {
    if when.is_empty() {
        "via api.github.com".to_string()
    } else {
        format!("via api.github.com · {when}")
    }
}

pub fn checkout_command(number: &str) -> String {
    format!("gh pr checkout {number}")
}

pub fn tab_with_count(tab: &str, n: u64) -> String {
    if n == 0 {
        tab.to_string()
    } else {
        format!("{tab} {n}")
    }
}

pub fn exit_code(code: i32) -> String {
    if code == 0 {
        FAILED.to_string()
    } else {
        format!("GitHub returned {code}")
    }
}

/// Progress steps the host shows beside its spinner while the panel loads.
pub fn loading_pull_request(number: &str) -> String {
    format!("Loading pull request #{number}…")
}

pub fn loading_files(n: u64) -> String {
    match n {
        0 => "Loading changed files…".to_string(),
        1 => "Loading 1 changed file…".to_string(),
        n => format!("Loading {n} changed files…"),
    }
}

pub const UPDATING: &str = "Updating…";
pub const POSTING: &str = "Posting…";

/// "PR title" heading in the panel: "#385 Title".
pub fn panel_heading(number: &str, title: &str) -> String {
    format!("#{number} {title}")
}

/// One-line placeholder when previews do not expand by themselves.
pub fn collapsed(kind: &str, reference: &str) -> String {
    format!("{kind} {reference}")
}

pub const JUST_NOW: &str = "just now";

pub fn minutes_ago(n: u64) -> String {
    format!("{} ago", count(n, "minute", "minutes"))
}

pub fn hours_ago(n: u64) -> String {
    format!("{} ago", count(n, "hour", "hours"))
}

pub fn days_ago(n: u64) -> String {
    format!("{} ago", count(n, "day", "days"))
}

pub fn on_date(date: &str) -> String {
    format!("on {date}")
}

pub fn clock_utc(hour: u64, minute: u64) -> String {
    format!("{hour:02}:{minute:02} UTC")
}

/// "45s", "3m 12s", "1h 02m".
pub fn duration(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}
