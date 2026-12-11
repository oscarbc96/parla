//! The pull request side panel: Overview, Files (with the diff), Checks
//! and Conversation. The description, the comments and the reviews are
//! markdown, drawn by [`crate::markdown`]. The Conversation tab ends with
//! the reply form ([`compose`]): the only part of the plugin that writes.

use parla_client_plugin_sdk::view::{
    self, Builder, ButtonLook, DiffBlock, DiffHunk, DiffLine, DiffLineKind, NodeKind, Tone,
    TreeBlock, TreeEntry, ViewTree, avatar, badge, button, callout, caption, column, divider, form,
    heading, input, label, node, row, skeleton, tabs, text,
};
use serde_json::Value;

use crate::api::Failure;
use crate::cards::{self, CheckState, count, list, login, n, s};
use crate::markdown::{self, Limits};
use crate::target::Repo;
use crate::{ids, strings, time};

/// What the description may take of the tree, and each comment or review:
/// with the most comments, checks and files there is still room for a diff.
const BODY_LIMITS: Limits = Limits {
    nodes: 250,
    bytes: 24 * 1024,
};
const COMMENT_LIMITS: Limits = Limits {
    nodes: 24,
    bytes: 3 * 1024,
};
const MAX_COMMENTS: usize = 30;
const MAX_CHECKS: usize = 100;
const MAX_TREE_ENTRIES: usize = 300;
const MAX_DIFF_FILES: usize = 60;
const MAX_DIFF_LINES: usize = 1_500;
const MAX_DIFF_LINE_CHARS: usize = 300;
/// Room kept free under the tree limits for the notes below a cut diff
/// and for what a notice adds to the reply form.
const SPARE_BYTES: usize = 4_096;
const SPARE_NODES: usize = 12;

/// One file of a unified diff.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffFile {
    pub path: String,
    pub binary: bool,
    pub hunks: Vec<DiffHunk>,
}

/// Parses a unified diff (git's format).
pub fn parse_diff(diff: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest
                .rsplit_once(" b/")
                .map_or(rest, |(_, path)| path)
                .to_string();
            files.push(DiffFile {
                path,
                binary: false,
                hunks: Vec::new(),
            });
            in_hunk = false;
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            file.hunks.push(DiffHunk {
                header: line.to_string(),
                lines: Vec::new(),
                notes: Vec::new(),
                hidden_before: 0,
            });
            in_hunk = true;
        } else if in_hunk {
            let (kind, text) = match line.as_bytes().first() {
                Some(b'+') => (DiffLineKind::Added, &line[1..]),
                Some(b'-') => (DiffLineKind::Removed, &line[1..]),
                Some(b'\\') => continue,
                Some(b' ') => (DiffLineKind::Context, &line[1..]),
                _ => (DiffLineKind::Context, line),
            };
            if let Some(hunk) = file.hunks.last_mut() {
                hunk.lines.push(DiffLine {
                    kind,
                    text: text.chars().take(MAX_DIFF_LINE_CHARS).collect(),
                });
            }
        } else if let Some(path) = line.strip_prefix("+++ b/") {
            file.path = path.to_string();
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            file.binary = true;
        }
    }
    files
}

/// How much of the tree the diff may still take.
#[derive(Clone, Copy)]
struct Budget {
    bytes: usize,
    nodes: usize,
    lines: usize,
}

impl Budget {
    fn take(&mut self, bytes: usize) -> bool {
        if bytes > self.bytes {
            return false;
        }
        self.bytes -= bytes;
        true
    }
}

/// The diff as a label and a `diff` node per file, as far as the budget
/// goes, then a note saying what was left out.
fn diff_nodes(files: &[DiffFile], mut budget: Budget) -> Vec<Builder> {
    let mut out = Vec::new();
    let mut cut = false;
    let mut done = 0;
    for file in files.iter().take(MAX_DIFF_FILES) {
        // A label and a diff node, by the tree size rule (16 a node).
        if budget.nodes < 2 || budget.lines == 0 || !budget.take(32 + file.path.len()) {
            break;
        }
        budget.nodes -= 2;
        done += 1;
        out.push(label(file.path.clone()));
        if file.binary || file.hunks.is_empty() {
            // The second node is paid for; its few bytes fit the spare room.
            out.push(caption(strings::BINARY_DIFF));
            continue;
        }
        let mut hunks = Vec::new();
        'hunks: for hunk in &file.hunks {
            if !budget.take(4 + hunk.header.len()) {
                cut = true;
                break;
            }
            let mut lines = Vec::new();
            for line in &hunk.lines {
                if budget.lines == 0 || !budget.take(4 + line.text.len()) {
                    cut = true;
                    hunks.push(DiffHunk {
                        header: hunk.header.clone(),
                        lines,
                        notes: Vec::new(),
                        hidden_before: 0,
                    });
                    break 'hunks;
                }
                budget.lines -= 1;
                lines.push(line.clone());
            }
            hunks.push(DiffHunk {
                header: hunk.header.clone(),
                lines,
                notes: Vec::new(),
                hidden_before: 0,
            });
        }
        out.push(node(NodeKind::Diff(DiffBlock {
            split: false,
            hunks,
            title: None,
            viewed: None,
        })));
        if cut {
            break;
        }
    }
    if cut {
        out.push(caption(strings::DIFF_CUT));
    }
    if files.len() > done {
        out.push(caption(strings::more_files_on_github(
            (files.len() - done) as u64,
        )));
    }
    out
}

struct Changed<'a> {
    name: &'a str,
    additions: u64,
    deletions: u64,
}

struct FileGroup<'a> {
    dir: &'a str,
    files: Vec<Changed<'a>>,
}

/// The file list as a tree: folders with their totals, files under them.
fn file_tree(pr: &Value) -> Option<Builder> {
    let mut groups: Vec<FileGroup<'_>> = Vec::new();
    for file in list(pr, "files") {
        let path = s(file, "path");
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let entry = Changed {
            name,
            additions: n(file, "additions"),
            deletions: n(file, "deletions"),
        };
        match groups.iter_mut().find(|group| group.dir == dir) {
            Some(group) => group.files.push(entry),
            None => groups.push(FileGroup {
                dir,
                files: vec![entry],
            }),
        }
    }
    let counted = |name: &str, additions: u64, deletions: u64| {
        format!(
            "{name}  {} {}",
            strings::added(additions),
            strings::removed(deletions)
        )
    };
    let mut entries = Vec::new();
    for group in &groups {
        let depth = if group.dir.is_empty() {
            0
        } else {
            entries.push(TreeEntry {
                label: counted(
                    group.dir,
                    group.files.iter().map(|f| f.additions).sum(),
                    group.files.iter().map(|f| f.deletions).sum(),
                ),
                depth: 0,
                expandable: false,
                expanded: true,
                selected: false,
                checked: None,
                note: None,
            });
            1
        };
        entries.extend(group.files.iter().map(|file| TreeEntry {
            label: counted(file.name, file.additions, file.deletions),
            depth,
            expandable: false,
            expanded: false,
            selected: false,
            checked: None,
            note: None,
        }));
    }
    entries.truncate(MAX_TREE_ENTRIES);
    (!entries.is_empty()).then(|| {
        node(NodeKind::Tree(TreeBlock {
            entries,
            filter: None,
        }))
        .id("files")
    })
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('\u{2026}');
    out
}

struct Remark<'a> {
    author: &'a str,
    at: &'a str,
    verb: &'static str,
    body: &'a str,
    /// Where the comment is on GitHub, when the API says.
    url: &'a str,
}

/// Comments and reviews with something to read, oldest first.
fn remarks(pr: &Value) -> Vec<Remark<'_>> {
    let mut out: Vec<Remark<'_>> = list(pr, "comments")
        .iter()
        .map(|c| Remark {
            author: login(c, "author"),
            at: s(c, "createdAt"),
            verb: strings::REVIEW_COMMENTED,
            body: s(c, "body"),
            url: s(c, "url"),
        })
        .collect();
    for review in list(pr, "reviews") {
        let verb = match s(review, "state") {
            "APPROVED" => strings::REVIEW_APPROVED_VERB,
            "CHANGES_REQUESTED" => strings::REVIEW_CHANGES_VERB,
            "DISMISSED" => strings::REVIEW_DISMISSED_VERB,
            "PENDING" => continue,
            _ if s(review, "body").trim().is_empty() => continue,
            _ => strings::REVIEW_COMMENTED,
        };
        out.push(Remark {
            author: login(review, "author"),
            at: s(review, "submittedAt"),
            verb,
            body: s(review, "body"),
            url: "",
        });
    }
    out.sort_by(|a, b| a.at.cmp(b.at));
    out
}

/// A line above the reply form: why nothing was posted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Something the user has to do first.
    Warning(String),
    /// A write failed.
    Error(String),
}

/// What to tell the user when a write failed, or was not allowed.
pub fn write_failure(failure: &Failure) -> Notice {
    let text = match failure {
        Failure::NotSignedIn => strings::NOT_SIGNED_IN_TITLE,
        Failure::Offline => strings::OFFLINE,
        Failure::TooMany => strings::TOO_MANY,
        Failure::TooLarge => strings::TEXT_TOO_LONG,
        Failure::NotFound => strings::NOT_FOUND,
        Failure::Refused(reason) => reason,
        Failure::Status(_) => strings::NOT_POSTED_TEXT,
    };
    Notice::Error(text.to_string())
}

/// The end of the Conversation tab: one text field and, under it, the
/// buttons that post it (Reply, Approve, Request changes) and Open on
/// GitHub, all in one form, so each post carries the text. The app asks
/// before any of them runs; nothing here confirms.
///
/// The text field keeps its id and its (empty) value in every state, so the
/// host keeps what the user typed while this node is drawn again.
pub fn compose(repo: &Repo, number: &str, notice: Option<&Notice>) -> Builder {
    let url = crate::target::Target::Pull {
        repo: repo.clone(),
        number: number.into(),
    }
    .url();
    let field = input(ids::BODY, strings::REPLY_LABEL).placeholder(strings::REPLY_PLACEHOLDER);
    column()
        .id(ids::COMPOSE)
        .children(notice.map(|notice| match notice {
            Notice::Warning(text) => callout(Tone::Warning, text.clone()),
            Notice::Error(text) => callout(Tone::Danger, text.clone()).title(strings::NOT_POSTED),
        }))
        .child(
            form(ids::compose_form(repo, number)).child(field).child(
                row()
                    .child(button(ids::REPLY, strings::REPLY).look(ButtonLook::Primary))
                    .child(button(ids::APPROVE, strings::APPROVE))
                    .child(button(ids::REQUEST_CHANGES, strings::REQUEST_CHANGES))
                    .child(
                        button(ids::browse(&url), strings::OPEN_ON_GITHUB).look(ButtonLook::Ghost),
                    ),
            ),
        )
        .child(caption(strings::POSTED_AS_YOU))
}

/// The confirmation step: the same field, and a Post button that posts the
/// text that is still in it. Cancel draws the reply form again.
pub fn confirm(repo: &Repo, number: &str, post: ids::Post) -> Builder {
    let what = match post {
        ids::Post::Reply => strings::CONFIRM_REPLY,
        ids::Post::Review(crate::api::Review::Approve) => strings::CONFIRM_APPROVE,
        ids::Post::Review(crate::api::Review::RequestChanges) => strings::CONFIRM_CHANGES,
    };
    column()
        .id(ids::COMPOSE)
        .child(callout(Tone::Warning, what).title(strings::CONFIRM_POST))
        .child(
            form(ids::confirm_form(repo, number, post))
                .child(
                    input(ids::BODY, strings::REPLY_LABEL).placeholder(strings::REPLY_PLACEHOLDER),
                )
                .child(
                    row()
                        .child(
                            button(ids::POST_CONFIRM, strings::POST_NOW).look(ButtonLook::Primary),
                        )
                        .child(
                            button(ids::POST_CANCEL, strings::KEEP_EDITING).look(ButtonLook::Ghost),
                        ),
                ),
        )
        .child(caption(strings::POSTED_AS_YOU))
}

/// What takes the place of [`compose`] for a moment after a write, so the
/// host forgets the text that was just posted.
pub fn compose_cleared() -> Builder {
    column().id(ids::COMPOSE)
}

fn build(
    pr: &Value,
    diff: Option<&[DiffFile]>,
    budget: Budget,
    repo: &Repo,
    number: &str,
    now: Option<i64>,
    pending: bool,
) -> Builder {
    let url = crate::target::Target::Pull {
        repo: repo.clone(),
        number: number.into(),
    }
    .url();
    let checks = cards::checks(pr);
    let remarks = remarks(pr);

    let body = s(pr, "body").trim();
    let overview = column()
        .children(cards::pr_summary(pr))
        .child(
            row()
                .child(button(
                    ids::copy_checkout(number),
                    strings::checkout_command(number),
                ))
                .child(button(ids::open(&url), strings::OPEN_IN_BROWSER).look(ButtonLook::Ghost)),
        )
        .child(divider())
        .children(if body.is_empty() {
            vec![caption(strings::NO_BODY)]
        } else {
            markdown::render(body, BODY_LIMITS, &url)
        });

    let mut files = column().child(caption(format!(
        "{} · {}",
        strings::change_stats(
            n(pr, "additions"),
            n(pr, "deletions"),
            n(pr, "changedFiles")
        ),
        strings::commits(count(pr, "commits"))
    )));
    files = if pr.get("filesFailed").and_then(Value::as_bool) == Some(true) {
        files.child(caption(strings::FILES_NOT_LOADED))
    } else {
        files.children(file_tree(pr))
    };
    files = match diff {
        Some(diff) => files.children(diff_nodes(diff, budget)),
        None => files.child(callout(Tone::Info, strings::DIFF_UNAVAILABLE)),
    };

    let mut checks_tab = column();
    if pr.get("checksFailed").and_then(Value::as_bool) == Some(true) {
        checks_tab = checks_tab.child(caption(strings::CHECKS_NOT_LOADED));
    } else if checks.is_empty() {
        checks_tab = checks_tab.child(caption(strings::NO_CHECKS));
    }
    for check in checks.iter().take(MAX_CHECKS) {
        let (state, tone) = match check.state {
            CheckState::Passed => (strings::CHECK_PASSED, Tone::Success),
            CheckState::Failed => (strings::CHECK_FAILED, Tone::Danger),
            CheckState::Running => (strings::CHECK_RUNNING, Tone::Warning),
        };
        let mut detail = check.workflow.clone();
        if let Some(seconds) = check.seconds {
            if !detail.is_empty() {
                detail.push_str(" · ");
            }
            detail.push_str(&strings::duration(seconds));
        }
        let mut line = row()
            .child(badge(state, tone))
            .child(text(clip(&check.name, 200)));
        if !detail.is_empty() {
            line = line.child(caption(clip(&detail, 200)));
        }
        checks_tab = checks_tab.child(line);
    }
    if checks.len() > MAX_CHECKS {
        checks_tab = checks_tab.child(caption(strings::more_checks(
            (checks.len() - MAX_CHECKS) as u64,
        )));
    }

    // The files and checks are still loading: skeletons in their place.
    if pending {
        files = column().child(skeleton()).child(skeleton());
        checks_tab = column().child(skeleton());
    }

    let mut conversation = column();
    if remarks.is_empty() {
        conversation = conversation.child(caption(strings::NO_COMMENTS));
    }
    let skipped = remarks.len().saturating_sub(MAX_COMMENTS);
    if skipped > 0 {
        conversation = conversation.child(caption(strings::more_comments(skipped as u64)));
    }
    for remark in remarks.iter().skip(skipped) {
        let when = time::relative(now, remark.at);
        conversation = conversation.child(
            row()
                .child(avatar(remark.author, None))
                .child(label(remark.author))
                .child(caption(
                    format!("{} {when}", remark.verb).trim().to_string(),
                )),
        );
        // A cut comment links to itself, or to the pull request.
        let whole = if markdown::opens(remark.url) {
            remark.url
        } else {
            &url
        };
        conversation =
            conversation.children(markdown::render(remark.body.trim(), COMMENT_LIMITS, whole));
    }
    conversation = conversation
        .child(divider())
        .child(compose(repo, number, None));

    let failed = cards::count_checks(&checks, CheckState::Failed);
    column()
        .child(heading(strings::panel_heading(
            number,
            &clip(s(pr, "title"), 300),
        )))
        .child(caption(repo.slug()))
        .child(
            tabs(
                ids::tabs(repo, number),
                [
                    strings::TAB_OVERVIEW.to_string(),
                    strings::tab_with_count(strings::TAB_FILES, n(pr, "changedFiles")),
                    strings::tab_with_count(strings::TAB_CHECKS, failed),
                    strings::tab_with_count(strings::TAB_CONVERSATION, remarks.len() as u64),
                ],
            )
            .child(overview)
            .child(files)
            .child(checks_tab)
            .child(conversation),
        )
        .child(
            row()
                .child(caption(strings::via(number, &time::clock(now))))
                .child(
                    button(ids::refresh_panel(repo, number), strings::REFRESH)
                        .look(ButtonLook::Ghost),
                ),
        )
}

/// The panel for a pull request. `diff` is GitHub's unified diff, or `None`
/// when it could not be read. The diff gets whatever room the rest of the
/// tree leaves under the view limits.
pub fn panel(pr: &Value, diff: Option<&str>, repo: &Repo, number: &str) -> ViewTree {
    let now = time::now();
    let files = diff.map(parse_diff);
    let empty = Budget {
        bytes: 0,
        nodes: 0,
        lines: 0,
    };
    let base = build(
        pr,
        files.as_deref().map(|_| &[][..]),
        empty,
        repo,
        number,
        now,
        false,
    )
    .build();
    let budget = Budget {
        bytes: view::MAX_BYTES.saturating_sub(view::size(&base) + SPARE_BYTES),
        nodes: view::MAX_NODES.saturating_sub(base.nodes.len() + SPARE_NODES),
        lines: MAX_DIFF_LINES,
    };
    build(pr, files.as_deref(), budget, repo, number, now, false).build()
}

/// The panel while the first request is out: the heading and the
/// repository, with skeletons where the content will be.
pub fn loading(repo: &Repo, number: &str) -> ViewTree {
    column()
        .child(heading(strings::panel_heading(number, "")))
        .child(caption(repo.slug()))
        .child(skeleton())
        .child(skeleton())
        .child(skeleton())
        .build()
}

/// The panel with the pull request, its description and its conversation,
/// while the files and the checks are still loading (skeletons).
pub fn partial(pr: &Value, repo: &Repo, number: &str) -> ViewTree {
    let empty = Budget {
        bytes: 0,
        nodes: 0,
        lines: 0,
    };
    build(pr, None, empty, repo, number, time::now(), true).build()
}

/// The panel when the pull request could not be loaded.
pub fn failed(failure: &Failure, repo: &Repo, number: &str) -> ViewTree {
    column()
        .child(heading(strings::panel_heading(number, "")))
        .child(caption(repo.slug()))
        .child(cards::failure(failure, ids::refresh_panel(repo, number)).tree)
        .build()
}
