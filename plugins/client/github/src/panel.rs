//! The pull request side panel: Conversation, Checks and Files (one file's
//! diff at a time, with the inline review comments as notes). The description, the comments and the reviews are
//! markdown, drawn by [`crate::markdown`]. The Conversation tab ends with
//! the reply form ([`compose`]): the only part of the plugin that writes.

use std::collections::HashMap;

use parla_client_plugin_sdk::view::{
    self, Builder, ButtonLook, Choice, DiffHunk, DiffLine, DiffLineKind, DiffNote, Span, Tone,
    ViewTree, avatar, badge, button, callout, caption, column, diff, divider, form, header_action,
    heading, input, label, menu_item, row, select, skeleton, span, tabs, text,
};
use serde_json::Value;

use crate::api::{Failure, ReviewComment};
use crate::cards::{self, CheckState, list, login, n, s};
use crate::ids::MenuAction;
use crate::markdown::{self, Limits};
use crate::permissions::{self, Allowed, Viewer};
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
/// Most files the file picker offers.
pub(crate) const MAX_FILES: usize = 300;
pub(crate) const MAX_NOTE_CHARS: usize = 1_500;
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

/// Where a review comment lands in a file's diff: hunk, then line index.
pub fn locate(file: &DiffFile, comment: &ReviewComment) -> Option<(usize, u32)> {
    let wanted = comment.line?;
    let left = comment.side == "LEFT";
    for (h, hunk) in file.hunks.iter().enumerate() {
        let (mut old, mut new) = hunk_start(&hunk.header)?;
        for (i, line) in hunk.lines.iter().enumerate() {
            let (here, counts_old, counts_new) = match line.kind {
                DiffLineKind::Context => (if left { old } else { new }, true, true),
                DiffLineKind::Removed => (old, true, false),
                DiffLineKind::Added => (new, false, true),
            };
            let on_side = match line.kind {
                DiffLineKind::Context => true,
                DiffLineKind::Removed => left,
                DiffLineKind::Added => !left,
            };
            if on_side && here == wanted {
                return Some((h, i as u32));
            }
            old += u32::from(counts_old);
            new += u32::from(counts_new);
        }
    }
    None
}

/// The first old and new line numbers of `@@ -a,b +c,d @@`.
fn hunk_start(header: &str) -> Option<(u32, u32)> {
    let rest = header.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let new = rest.split(" @@").next()?;
    let first = |range: &str| range.split(',').next()?.parse().ok();
    Some((first(old)?, first(new)?))
}

/// Which comments sit on a file's hunks (`placed`: comment index, hunk, line
/// index) and which sit nowhere (`unmapped`, for the Conversation tab).
#[derive(Default)]
pub(crate) struct Placed {
    pub(crate) placed: Vec<(usize, usize, u32, usize)>,
    pub(crate) unmapped: Vec<usize>,
}

pub(crate) fn place(files: &[DiffFile], comments: &[ReviewComment]) -> Placed {
    let mut out = Placed::default();
    for (c, comment) in comments.iter().enumerate() {
        let found = files
            .iter()
            .position(|f| f.path == comment.path)
            .and_then(|f| locate(&files[f], comment).map(|(h, i)| (f, h, i)));
        match found {
            Some((f, h, i)) => out.placed.push((f, h, i, c)),
            None => out.unmapped.push(c),
        }
    }
    out
}

pub(crate) fn diff_cost(file: &DiffFile) -> (usize, usize) {
    let mut bytes = 0;
    let mut lines = 0;
    for hunk in &file.hunks {
        bytes += 4 + hunk.header.len();
        for line in &hunk.lines {
            bytes += 4 + line.text.len();
            lines += 1;
        }
    }
    (bytes, lines)
}

/// Everything the panel shows, kept for the clicks that only change what is
/// drawn (a file, a Viewed box). One panel at a time, so one of these.
#[derive(Clone, Debug)]
pub struct PanelData {
    pub pr: Value,
    /// `None` when GitHub's diff could not be read.
    pub diff: Option<Vec<DiffFile>>,
    pub comments: Vec<ReviewComment>,
    pub viewed: HashMap<String, bool>,
    /// Who the user is to the pull request; `None` until GitHub says.
    pub viewer: Option<Viewer>,
    pub selected: usize,
    /// The files and the checks are still loading: skeletons stand in.
    pub pending: bool,
}

impl PanelData {
    pub fn new(
        pr: Value,
        diff: Option<&str>,
        comments: Vec<ReviewComment>,
        viewed: HashMap<String, bool>,
    ) -> Self {
        Self {
            pr,
            diff: diff.map(parse_diff),
            comments,
            viewed,
            viewer: None,
            selected: 0,
            pending: false,
        }
    }

    /// The actions this pull request offers the user.
    pub fn allowed(&self) -> Allowed {
        permissions::allowed(&self.pr, self.viewer.as_ref())
    }

    pub(crate) fn files(&self) -> &[DiffFile] {
        self.diff.as_deref().unwrap_or_default()
    }

    /// The file shown, clamped to the files there are.
    pub fn selected(&self) -> usize {
        self.selected.min(self.files().len().saturating_sub(1))
    }

    /// How many files the Files tab can step through.
    pub fn file_count(&self) -> usize {
        self.files().len().min(MAX_FILES)
    }
}

/// The id of the check run's workflow run, for the first failed check run.
pub fn failed_run(pr: &Value) -> Option<u64> {
    list(pr, "statusCheckRollup").iter().find_map(|item| {
        let failed = s(item, "status") == "COMPLETED"
            && !matches!(s(item, "conclusion"), "SUCCESS" | "NEUTRAL" | "SKIPPED");
        if !failed {
            return None;
        }
        let rest = s(item, "detailsUrl").split("/actions/runs/").nth(1)?;
        rest.split('/').next()?.parse().ok()
    })
}

pub(crate) fn pr_is_open(pr: &Value) -> bool {
    s(pr, "state") == "OPEN"
}

pub(crate) fn pr_is_draft(pr: &Value) -> bool {
    pr.get("isDraft").and_then(Value::as_bool) == Some(true)
}

/// Why Merge is unavailable for an open pull request, when it is: a draft,
/// a conflict or a missing requirement, or GitHub still working it out.
/// `clean`, `unstable` (a non-required check failed), `has_hooks` and
/// `behind` (the branch only needs an update) can merge.
pub(crate) fn merge_block(pr: &Value) -> Option<String> {
    if pr_is_draft(pr) {
        return Some(strings::t("pr-note-draft"));
    }
    match s(pr, "mergeable_state") {
        "clean" | "unstable" | "has_hooks" | "behind" => None,
        "dirty" | "blocked" => Some(strings::t("pr-note-blocked")),
        // `unknown` while GitHub computes it, or nothing yet.
        _ => Some(strings::t("pr-note-checking")),
    }
}

/// The state badge's text and tone.
fn state_badge(pr: &Value) -> (String, Tone) {
    match s(pr, "state") {
        "MERGED" => (strings::t("pr-state-merged"), Tone::Info),
        "CLOSED" => (strings::t("pr-state-closed"), Tone::Danger),
        _ if pr_is_draft(pr) => (strings::t("pr-state-draft"), Tone::Muted),
        _ => (strings::t("pr-state-open"), Tone::Success),
    }
}

/// The header both the panel and the window start from: state badge,
/// `#n · head → base` and the More menu, with only the actions the user may
/// take on it now.
pub(crate) fn header_base(data: &PanelData, repo: &Repo, number: &str) -> view::HeaderBuilder {
    let pr = &data.pr;
    let (text, tone) = state_badge(pr);
    let code = |text: &str| Span {
        code: true,
        ..span(text)
    };
    let allowed = data.allowed();
    let item = |action: MenuAction, label: &str| {
        menu_item(ids::menu(repo, number, action), strings::t(label))
    };
    let mut header = view::header().badge(text, tone).subtitle([
        span(format!("#{number} \u{b7} ")),
        code(s(pr, "headRefName")),
        span(" \u{2192} "),
        code(s(pr, "baseRefName")),
    ]);
    if allowed.merge {
        let note = merge_block(pr);
        let mut merge = item(MenuAction::Merge, "pr-menu-merge").disabled(note.is_some());
        if let Some(note) = note {
            merge = merge.note(note);
        }
        header = header.menu_item(merge);
    }
    if allowed.draft {
        header = header.menu_item(item(MenuAction::ConvertToDraft, "pr-menu-draft"));
    }
    if allowed.rerun && failed_run(pr).is_some() {
        header = header.menu_item(item(MenuAction::RerunFailed, "pr-menu-rerun"));
    }
    header = header.menu_item(item(MenuAction::CopyBranch, "pr-menu-copy-branch"));
    if allowed.reopen {
        header = header.menu_item(item(MenuAction::Reopen, "pr-menu-reopen").separator_before());
    }
    if allowed.close {
        header = header.menu_item(
            item(MenuAction::Close, "pr-menu-close")
                .danger()
                .separator_before(),
        );
    }
    header
}

/// The panel's header: the base, Open in browser, and Pop out, which opens
/// the window.
fn header(data: &PanelData, repo: &Repo, number: &str, url: &str) -> view::HeaderBuilder {
    header_base(data, repo, number)
        .action(
            header_action(ids::open_browser(url), strings::t("pr-open-in-browser"))
                .icon("external")
                .icon_only(),
        )
        .pop_out(ids::open_window(repo, number))
}

/// The Files tab: a file picker with previous and next, and the diff of the
/// chosen file. `budget` is what the tree has left for the diff; `None`
/// draws the tab without it, to measure the rest.
fn files_pane(
    data: &PanelData,
    repo: &Repo,
    number: &str,
    url: &str,
    budget: Option<Budget>,
) -> Builder {
    let pane = column().id(ids::FILES_PANE);
    if data.pending {
        return pane.child(skeleton()).child(skeleton());
    }
    // The list of files did not load; the diff, when it did, still shows.
    let pane = if data.pr.get("filesFailed").and_then(Value::as_bool) == Some(true) {
        pane.child(caption(strings::t("files-not-loaded")))
    } else {
        pane
    };
    let Some(files) = data.diff.as_deref() else {
        return pane.child(callout(Tone::Info, strings::t("diff-unavailable")));
    };
    if files.is_empty() {
        return pane.child(caption(strings::t("pr-no-files")));
    }
    let shown = data.file_count();
    let selected = data.selected();
    let options = files
        .iter()
        .take(shown)
        .enumerate()
        .map(|(i, file)| Choice {
            value: ids::file(repo, number, i),
            label: clip(&file.path, 200),
        });
    let mut pane = pane.child(
        row()
            .child(
                select(
                    ids::FILE_SELECT,
                    strings::t("pr-file-label"),
                    options.collect(),
                )
                .value(ids::file(repo, number, selected)),
            )
            .child(
                button(
                    ids::file_step(repo, number, selected, false),
                    strings::t("pr-file-prev"),
                )
                .look(ButtonLook::Ghost)
                .disabled(shown < 2),
            )
            .child(
                button(
                    ids::file_step(repo, number, selected, true),
                    strings::t("pr-file-next"),
                )
                .look(ButtonLook::Ghost)
                .disabled(shown < 2),
            ),
    );
    let total = n(&data.pr, "changedFiles") as usize;
    if total > shown {
        pane = pane.child(caption(strings::ta(
            "pr-files-capped",
            &[("shown", &shown.to_string()), ("total", &total.to_string())],
        )));
    }
    let file = &files[selected];
    if file.binary || file.hunks.is_empty() {
        return pane
            .child(label(clip(&file.path, 300)))
            .child(caption(strings::t("binary-diff")));
    }
    let Some(budget) = budget else {
        return pane;
    };
    let (bytes, lines) = diff_cost(file);
    let placed = place(files, &data.comments);
    let notes_bytes: usize = placed
        .placed
        .iter()
        .filter(|(f, ..)| *f == selected)
        .map(|(.., c)| 16 + data.comments[*c].body.len().min(MAX_NOTE_CHARS))
        .sum();
    if budget.nodes < 1
        || lines > budget.lines
        || bytes + notes_bytes + 64 + file.path.len() > budget.bytes
    {
        return pane
            .child(label(clip(&file.path, 300)))
            .child(callout(Tone::Info, strings::t("pr-file-too-large")))
            .child(
                button(ids::open(url), strings::t("pr-open-in-browser")).look(ButtonLook::Ghost),
            );
    }
    let now = time::now();
    let mut hunks: Vec<DiffHunk> = file.hunks.clone();
    for (f, h, i, c) in &placed.placed {
        if *f != selected {
            continue;
        }
        let comment = &data.comments[*c];
        hunks[*h].notes.push(DiffNote {
            line: *i,
            author: comment.author.clone(),
            body: comment.body.chars().take(MAX_NOTE_CHARS).collect(),
            when: time::relative(now, &comment.created),
        });
    }
    let viewed = data.viewed.get(&file.path).copied().unwrap_or(false);
    pane.child(
        diff(ids::viewed(repo, number, &file.path), hunks)
            .title(clip(&file.path, 300))
            .viewed(viewed),
    )
}

pub(crate) fn clip(text: &str, max: usize) -> String {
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
    verb: String,
    body: &'a str,
    /// Where the comment is on GitHub, when the API says.
    url: &'a str,
}

/// Comments and reviews with something to read, oldest first.
fn remarks<'a>(pr: &'a Value, unmapped: &[&'a ReviewComment]) -> Vec<Remark<'a>> {
    let mut out: Vec<Remark<'_>> = list(pr, "comments")
        .iter()
        .map(|c| Remark {
            author: login(c, "author"),
            at: s(c, "createdAt"),
            verb: strings::t("review-commented").to_string(),
            body: s(c, "body"),
            url: s(c, "url"),
        })
        .collect();
    out.extend(unmapped.iter().map(|c| Remark {
        author: &c.author,
        at: &c.created,
        verb: strings::ta("pr-comment-on", &[("path", &c.path)]),
        body: &c.body,
        url: "",
    }));
    for review in list(pr, "reviews") {
        let verb = match s(review, "state") {
            "APPROVED" => strings::t("review-approved-verb").to_string(),
            "CHANGES_REQUESTED" => strings::t("review-changes-verb").to_string(),
            "DISMISSED" => strings::t("review-dismissed-verb").to_string(),
            "PENDING" => continue,
            _ if s(review, "body").trim().is_empty() => continue,
            _ => strings::t("review-commented").to_string(),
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
        Failure::NotSignedIn => strings::t("not-signed-in-title"),
        Failure::Offline => strings::t("offline"),
        Failure::TooMany => strings::t("too-many"),
        Failure::TooLarge => strings::t("text-too-long"),
        Failure::NotFound => strings::t("not-found"),
        Failure::Refused(reason) => reason.clone(),
        Failure::Status(_) => strings::t("not-posted-text"),
    };
    Notice::Error(text.to_string())
}

/// The end of the Conversation tab: one text field and, under it, the
/// buttons that post it (Reply, Approve, Request changes), all in one form, so each post carries the text. The app asks
/// before any of them runs; nothing here confirms.
///
/// The text field keeps its id and its (empty) value in every state, so the
/// host keeps what the user typed while this node is drawn again. Only the
/// posts in `allowed` are offered; with none there is no form.
pub fn compose(repo: &Repo, number: &str, allowed: &Allowed, notice: Option<&Notice>) -> Builder {
    if !allowed.comment {
        return column().id(ids::COMPOSE);
    }
    let field =
        input(ids::BODY, strings::t("reply-label")).placeholder(strings::t("reply-placeholder"));
    let mut buttons =
        row().child(button(ids::REPLY, strings::t("reply")).look(ButtonLook::Primary));
    if allowed.review {
        buttons = buttons
            .child(button(ids::APPROVE, strings::t("approve")))
            .child(button(ids::REQUEST_CHANGES, strings::t("request-changes")));
    }
    column()
        .id(ids::COMPOSE)
        .children(notice.map(|notice| match notice {
            Notice::Warning(text) => callout(Tone::Warning, text.clone()),
            Notice::Error(text) => {
                callout(Tone::Danger, text.clone()).title(strings::t("not-posted"))
            }
        }))
        .child(
            form(ids::compose_form(repo, number))
                .child(field)
                .child(buttons),
        )
        .child(caption(strings::t("posted-as-you")))
}

/// The confirmation step: the same field, and a Post button that posts the
/// text that is still in it. Cancel draws the reply form again.
pub fn confirm(repo: &Repo, number: &str, post: ids::Post) -> Builder {
    confirm_in(repo, number, post, ids::COMPOSE, ids::BODY)
}

/// The same step in the slot above the tabs, for the window's header
/// buttons. Its field has an id of its own: the Conversation tab's reply
/// form is in the same tree and already has [`ids::BODY`].
pub fn confirm_slot(repo: &Repo, number: &str, post: ids::Post) -> Builder {
    confirm_in(repo, number, post, ids::MENU_SLOT, ids::SLOT_BODY)
}

fn confirm_in(repo: &Repo, number: &str, post: ids::Post, id: &str, field: &str) -> Builder {
    let what = match post {
        ids::Post::Reply => strings::t("confirm-reply"),
        ids::Post::Review(crate::api::Review::Approve) => strings::t("confirm-approve"),
        ids::Post::Review(crate::api::Review::RequestChanges) => strings::t("confirm-changes"),
    };
    column()
        .id(id)
        .child(callout(Tone::Warning, what).title(strings::t("confirm-post")))
        .child(
            form(ids::confirm_form(repo, number, post))
                .child(
                    input(field, strings::t("reply-label"))
                        .placeholder(strings::t("reply-placeholder")),
                )
                .child(
                    row()
                        .child(
                            button(ids::POST_CONFIRM, strings::t("post-now"))
                                .look(ButtonLook::Primary),
                        )
                        .child(
                            button(ids::POST_CANCEL, strings::t("keep-editing"))
                                .look(ButtonLook::Ghost),
                        ),
                ),
        )
        .child(caption(strings::t("posted-as-you")))
}

/// What takes the place of [`compose`] for a moment after a write, so the
/// host forgets the text that was just posted.
pub fn compose_cleared() -> Builder {
    column().id(ids::COMPOSE)
}

/// The tabs and what is above them. `budget` is what the Files tab may take.
fn build(
    data: &PanelData,
    repo: &Repo,
    number: &str,
    now: Option<i64>,
    budget: Option<Budget>,
) -> Builder {
    let pr = &data.pr;
    let url = crate::target::Target::Pull {
        repo: repo.clone(),
        number: number.into(),
    }
    .url();
    let checks = cards::checks(pr);
    let placed = place(data.files(), &data.comments);
    let unmapped: Vec<&ReviewComment> =
        placed.unmapped.iter().map(|c| &data.comments[*c]).collect();
    let remarks = remarks(pr, &unmapped);

    let body = s(pr, "body").trim();
    let mut conversation = column();
    if body.is_empty() {
        conversation = conversation.child(caption(strings::t("no-body")));
    } else {
        conversation = conversation.children(markdown::render(body, BODY_LIMITS, &url));
    }
    conversation = conversation.child(divider());

    let mut checks_tab = column();
    if data.pending {
        checks_tab = checks_tab.child(skeleton());
    } else if pr.get("checksFailed").and_then(Value::as_bool) == Some(true) {
        checks_tab = checks_tab.child(caption(strings::t("checks-not-loaded")));
    } else if checks.is_empty() {
        checks_tab = checks_tab.child(caption(strings::t("no-checks")));
    }
    for check in checks.iter().take(MAX_CHECKS) {
        let (state, tone) = match check.state {
            CheckState::Passed => (strings::t("check-passed"), Tone::Success),
            CheckState::Failed => (strings::t("check-failed"), Tone::Danger),
            CheckState::Running => (strings::t("check-running"), Tone::Warning),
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

    if remarks.is_empty() {
        conversation = conversation.child(caption(strings::t("no-comments")));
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
    conversation =
        conversation
            .child(divider())
            .child(compose(repo, number, &data.allowed(), None));

    let failed = cards::count_checks(&checks, CheckState::Failed);
    column()
        .header(header(data, repo, number, &url))
        .child(heading(clip(s(pr, "title"), 300)))
        .child(caption(repo.slug()))
        .child(column().id(ids::MENU_SLOT))
        .child(
            tabs(
                ids::tabs(repo, number),
                [
                    strings::tab_with_count(
                        &strings::t("pr-tab-conversation"),
                        remarks.len() as u64,
                    ),
                    strings::tab_with_count(&strings::t("pr-tab-checks"), failed),
                    strings::tab_with_count(&strings::t("pr-tab-files"), n(pr, "changedFiles")),
                ],
            )
            .child(conversation)
            .child(checks_tab)
            .child(files_pane(data, repo, number, &url, budget)),
        )
}

/// What the diff may take of the tree: whatever the rest leaves under the
/// view limits.
fn diff_budget(data: &PanelData, repo: &Repo, number: &str, now: Option<i64>) -> Budget {
    let base = build(data, repo, number, now, None).build();
    Budget {
        bytes: view::MAX_BYTES.saturating_sub(view::size(&base) + SPARE_BYTES),
        nodes: view::MAX_NODES.saturating_sub(base.nodes.len() + SPARE_NODES),
        lines: MAX_DIFF_LINES,
    }
}

/// The panel for a pull request: Conversation, Checks and Files, and the
/// header with its menu. The diff gets whatever room the rest of the tree
/// leaves under the view limits, one file at a time.
pub fn panel(data: &PanelData, repo: &Repo, number: &str) -> ViewTree {
    let now = time::now();
    let budget = diff_budget(data, repo, number, now);
    build(data, repo, number, now, Some(budget)).build()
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
/// while the files and the checks are still loading (skeletons). `data` has
/// `pending` set.
pub fn partial(data: &PanelData, repo: &Repo, number: &str) -> ViewTree {
    build(data, repo, number, time::now(), None).build()
}

/// Just the Files tab, to patch it in when the file or a Viewed box changes.
pub fn files_tree(data: &PanelData, repo: &Repo, number: &str) -> ViewTree {
    let now = time::now();
    let budget = diff_budget(data, repo, number, now);
    let url = crate::target::Target::Pull {
        repo: repo.clone(),
        number: number.into(),
    }
    .url();
    files_pane(data, repo, number, &url, Some(budget)).build()
}

/// The confirmation step of a More menu item, drawn in the slot above the
/// tabs. Nothing runs until its button is pressed.
pub fn confirm_menu(repo: &Repo, number: &str, item: MenuAction, base: &str) -> Builder {
    let (title, text) = match item {
        MenuAction::Merge => (
            "pr-confirm-merge-title",
            strings::ta("pr-confirm-merge", &[("base", base)]),
        ),
        MenuAction::ConvertToDraft => ("pr-confirm-draft-title", strings::t("pr-confirm-draft")),
        MenuAction::RerunFailed => ("pr-confirm-rerun-title", strings::t("pr-confirm-rerun")),
        MenuAction::Reopen => ("pr-confirm-reopen-title", strings::t("pr-confirm-reopen")),
        _ => ("pr-confirm-close-title", strings::t("pr-confirm-close")),
    };
    // Closing is the one step that is hard to take back: it reads as danger.
    let closing = item == MenuAction::Close;
    let (tone, yes, look) = if closing {
        (
            Tone::Danger,
            strings::t("pr-confirm-close-yes"),
            ButtonLook::Danger,
        )
    } else {
        (
            Tone::Warning,
            strings::t("pr-confirm-yes"),
            ButtonLook::Primary,
        )
    };
    column()
        .id(ids::MENU_SLOT)
        .child(callout(tone, text).title(strings::t(title)))
        .child(
            row()
                .child(button(ids::menu_confirm(repo, number, item), yes).look(look))
                .child(
                    button(ids::MENU_CANCEL, strings::t("pr-confirm-cancel"))
                        .look(ButtonLook::Ghost),
                ),
        )
}

/// The confirmation step of a job re-run, drawn in the slot above the tabs.
pub fn confirm_rerun_job(repo: &Repo, number: &str, job: u64) -> Builder {
    column()
        .id(ids::MENU_SLOT)
        .child(
            callout(Tone::Warning, strings::t("pr-confirm-rerun-job"))
                .title(strings::t("pr-confirm-rerun-job-title")),
        )
        .child(
            row()
                .child(
                    button(
                        ids::rerun_job_confirm(repo, number, job),
                        strings::t("pr-rerun-job"),
                    )
                    .look(ButtonLook::Primary),
                )
                .child(
                    button(ids::MENU_CANCEL, strings::t("pr-confirm-cancel"))
                        .look(ButtonLook::Ghost),
                ),
        )
}

/// The slot with nothing in it.
pub fn menu_slot_empty() -> Builder {
    column().id(ids::MENU_SLOT)
}

/// The panel when the pull request could not be loaded.
pub fn failed(failure: &Failure, repo: &Repo, number: &str) -> ViewTree {
    column()
        .child(heading(strings::panel_heading(number, "")))
        .child(caption(repo.slug()))
        .child(cards::failure(failure, ids::refresh_panel(repo, number)).tree)
        .build()
}
