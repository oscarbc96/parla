//! Every string the user can see. The text lives in the plugin catalog
//! (`i18n/*.ftl`) and is read through [`t`] and [`ta`]; the helpers here
//! assemble the sentences that carry counts, names and times. Plurals pick a
//! `-one` or `-other` key in code because plugin arguments reach the host as
//! text, which a Fluent selector cannot match by plural category.

/// GitHub's name for a deleted account. It is data, not interface text.
pub const GHOST: &str = "ghost";
/// The address the device flow asks the user to open.
pub const LOGIN_DEVICE_URL: &str = "https://github.com/login/device";

fn plural(n: u64, base: &str) -> String {
    let key = format!("{base}-{}", if n == 1 { "one" } else { "other" });
    ta(&key, &[("n", &n.to_string())])
}

/// "1 commit", "3 commits".
pub fn commits(n: u64) -> String {
    plural(n, "n-commits")
}

pub fn files(n: u64) -> String {
    plural(n, "n-files")
}

pub fn comments(n: u64) -> String {
    plural(n, "n-comments")
}

pub fn lines(n: u64) -> String {
    plural(n, "n-lines")
}

/// "jweber wants to merge 1 commit into " (the branch follows as code).
pub fn wants_to_merge(author: &str, commits_n: u64) -> String {
    let text = ta(
        "wants-to-merge",
        &[("author", author), ("commits", &commits(commits_n))],
    );
    format!("{text} ")
}

pub fn merged(author: &str, commits_n: u64) -> String {
    let text = ta(
        "merged-into",
        &[("author", author), ("commits", &commits(commits_n))],
    );
    format!("{text} ")
}

pub fn passed(n: u64) -> String {
    ta("n-passed", &[("n", &n.to_string())])
}

pub fn running(n: u64) -> String {
    ta("n-running", &[("n", &n.to_string())])
}

/// "1 failed clippy", "3 failed clippy, test +1".
pub fn failed(n: u64, names: &[&str]) -> String {
    let shown: Vec<&str> = names.iter().take(2).copied().collect();
    let mut out = plural(n, "n-failed");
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
    ta(
        "change-stats-in",
        &[
            ("added", &added(additions)),
            ("removed", &removed(deletions)),
            ("files", &files(files_n)),
        ],
    )
}

/// "opened 2 hours ago by praman".
pub fn opened_by(when: &str, author: &str) -> String {
    if when.is_empty() {
        ta("opened-by", &[("author", author)])
    } else {
        ta("opened-when-by", &[("when", when), ("author", author)])
    }
}

/// "mvidal committed 4 minutes ago".
pub fn committed(author: &str, when: &str) -> String {
    if when.is_empty() {
        ta("committed", &[("author", author)])
    } else {
        ta("committed-when", &[("author", author), ("when", when)])
    }
}

pub fn repo_number(repo: &str, number: &str) -> String {
    format!("{repo} · #{number}")
}

pub fn repo_issue(repo: &str, number: &str) -> String {
    ta("repo-issue", &[("repo", repo), ("number", number)])
}

pub fn repo_commit(repo: &str, short_sha: &str) -> String {
    ta("repo-commit", &[("repo", repo), ("sha", short_sha)])
}

/// "Actions · ci.yml · run #2048".
pub fn run_title(workflow: &str, number: &str) -> String {
    ta("run-title", &[("workflow", workflow), ("number", number)])
}

pub fn on_branch(branch: &str) -> String {
    ta("on-branch", &[("branch", branch)])
}

pub fn more_jobs(n: u64) -> String {
    plural(n, "n-more-jobs")
}

pub fn more_checks(n: u64) -> String {
    plural(n, "n-more-checks")
}

pub fn more_comments(n: u64) -> String {
    plural(n, "n-more-comments-on-github")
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
    plural(n, "show-more-lines")
}

/// "Rust · 19 / 212 lines".
pub fn code_caption(language: &str, shown: u64, total: u64) -> String {
    format!("{language} · {shown} / {}", lines(total))
}

pub fn gist_by(owner: &str) -> String {
    ta("gist-by", &[("owner", owner)])
}

pub fn more_files_on_github(n: u64) -> String {
    plural(n, "n-more-files-on-github")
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
        t("failed")
    } else {
        ta("github-returned", &[("code", &code.to_string())])
    }
}

/// "PR title" heading in the panel: "#385 Title".
pub fn panel_heading(number: &str, title: &str) -> String {
    format!("#{number} {title}")
}

pub fn stars(n: u64) -> String {
    plural(n, "n-stars")
}

pub fn forks(n: u64) -> String {
    plural(n, "n-forks")
}

pub fn updated(when: &str) -> String {
    ta("repo-updated", &[("when", when)])
}

/// One-line placeholder when previews do not expand by themselves.
pub fn collapsed(kind: &str, reference: &str) -> String {
    format!("{kind} {reference}")
}

pub fn minutes_ago(n: u64) -> String {
    plural(n, "n-minutes-ago")
}

pub fn hours_ago(n: u64) -> String {
    plural(n, "n-hours-ago")
}

pub fn days_ago(n: u64) -> String {
    plural(n, "n-days-ago")
}

pub fn on_date(date: &str) -> String {
    ta("on-date", &[("date", date)])
}

/// "45s", "3m 12s", "1h 02m".
pub fn duration(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if h > 0 {
        ta(
            "duration-hm",
            &[("h", &h.to_string()), ("m", &format!("{m:02}"))],
        )
    } else if m > 0 {
        ta(
            "duration-ms",
            &[("m", &m.to_string()), ("s", &format!("{s:02}"))],
        )
    } else {
        ta("duration-s", &[("s", &s.to_string())])
    }
}

/// Progress steps the host shows beside its spinner while the panel loads.
pub fn loading_pull_request(number: &str) -> String {
    ta("loading-pull-request", &[("number", number)])
}

pub fn loading_files(n: u64) -> String {
    match n {
        0 => t("loading-files-zero"),
        n => plural(n, "loading-files"),
    }
}

/// A string of the plugin's catalog (`i18n/*.ftl`) in the app's language.
/// A key the host does not know comes back as the key itself.
pub fn t(key: &str) -> String {
    ta(key, &[])
}

/// [`t`] with `{ $name }` placeholders filled.
pub fn ta(key: &str, args: &[(&str, &str)]) -> String {
    parla_client_plugin_sdk::host::t(key, args).unwrap_or_else(|_| key.to_string())
}
