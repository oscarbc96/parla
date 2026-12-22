//! The Conversation tab: the description and the timeline beside the
//! reviewers, labels and milestone, with the merge banner and the reply form.

use parla_client_plugin_sdk::view::{
    Builder, Tone, avatar, badge, button, callout, caption, column, divider, label, row, split,
};
use serde_json::Value;

use super::WindowState;
use crate::api::{ReviewComment, TimelineItem};
use crate::cards::{list, s};
use crate::markdown::{self, Limits};
use crate::panel::{self, PanelData, clip, place};
use crate::target::Repo;
use crate::{ids, strings, time};

/// The description is cut early so the tabs of the window fit one tree.
const BODY_LIMITS: Limits = Limits {
    nodes: 120,
    bytes: 12 * 1024,
};
const COMMENT_LIMITS: Limits = Limits {
    nodes: 12,
    bytes: 2 * 1024,
};
/// Most timeline entries drawn: the latest ones.
const MAX_ENTRIES: usize = 20;

enum Entry<'a> {
    Event(&'a TimelineItem),
    /// A review comment on a line the diff does not show.
    Inline(&'a ReviewComment),
}

impl Entry<'_> {
    fn at(&self) -> &str {
        match self {
            Self::Event(item) => &item.created,
            Self::Inline(comment) => &comment.created,
        }
    }
}

fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

fn body_of(text: &str, url: &str) -> Vec<Builder> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    markdown::render(text, COMMENT_LIMITS, url)
}

/// The review state's badge text and tone; `None` for a pending review.
fn review_state(state: &str) -> Option<(String, Tone)> {
    Some(match state.to_ascii_uppercase().as_str() {
        "APPROVED" => (strings::t("pr-review-approved"), Tone::Success),
        "CHANGES_REQUESTED" => (strings::t("pr-review-changes"), Tone::Danger),
        "DISMISSED" => (strings::t("pr-review-dismissed"), Tone::Muted),
        "PENDING" => return None,
        _ => (strings::t("pr-review-commented"), Tone::Info),
    })
}

fn entry(out: Builder, entry: &Entry<'_>, now: Option<i64>, url: &str) -> Builder {
    match entry {
        Entry::Inline(comment) => {
            let when = time::relative(now, &comment.created);
            let mut out = out.child(
                row()
                    .child(avatar(&comment.author, None))
                    .child(label(clip(&comment.author, 80)))
                    .child(caption(format!(
                        "{} {when}",
                        strings::ta("pr-comment-on", &[("path", &clip(&comment.path, 200))])
                    ))),
            );
            for node in body_of(&comment.body, url) {
                out = out.child(node);
            }
            out
        }
        Entry::Event(item) => {
            let author = clip(&item.author, 80);
            let when = time::relative(now, &item.created);
            match item.kind.as_str() {
                "commented" | "reviewed" => {
                    let mut head = row()
                        .child(avatar(&author, None))
                        .child(label(author.clone()));
                    if item.kind == "reviewed" {
                        match review_state(&item.detail) {
                            Some((text, tone)) => head = head.child(badge(text, tone)),
                            None => return out,
                        }
                    }
                    let mut out = out.child(head.child(caption(when)));
                    for node in body_of(&item.text, url) {
                        out = out.child(node);
                    }
                    out
                }
                kind => {
                    let text = match kind {
                        "committed" => strings::ta(
                            "pr-event-committed",
                            &[
                                ("author", &author),
                                ("message", &clip(&item.text, 120)),
                                ("sha", &short(&item.detail)),
                            ],
                        ),
                        "labeled" => strings::ta(
                            "pr-event-labeled",
                            &[("author", &author), ("label", &clip(&item.detail, 60))],
                        ),
                        "review_requested" => strings::ta(
                            "pr-event-requested",
                            &[("author", &author), ("reviewer", &clip(&item.detail, 80))],
                        ),
                        "merged" => strings::ta("pr-event-merged", &[("author", &author)]),
                        "closed" => strings::ta("pr-event-closed", &[("author", &author)]),
                        "reopened" => strings::ta("pr-event-reopened", &[("author", &author)]),
                        _ => return out,
                    };
                    out.child(caption(format!("{text} {when}")))
                }
            }
        }
    }
}

/// Why Merge is unavailable, when it is.
fn merge_block(pr: &Value) -> Option<String> {
    if !panel::pr_is_open(pr) {
        return None;
    }
    panel::merge_block(pr)
}

fn value_row(name: &str, values: Vec<String>) -> Builder {
    let value = if values.is_empty() {
        strings::t("pr-none")
    } else {
        values.join(", ")
    };
    column()
        .child(caption(name))
        .child(label(clip(&value, 400)))
}

fn side(pr: &Value) -> Builder {
    let reviewers = list(pr, "requested_reviewers")
        .iter()
        .map(|r| clip(s(r, "login"), 80))
        .collect();
    let labels = list(pr, "labels")
        .iter()
        .map(|l| clip(s(l, "name"), 60))
        .collect();
    let milestone: Vec<String> = pr
        .pointer("/milestone/title")
        .and_then(Value::as_str)
        .map(|t| vec![clip(t, 120)])
        .unwrap_or_default();
    column()
        .child(value_row(&strings::t("pr-reviewers"), reviewers))
        .child(value_row(&strings::t("pr-labels"), labels))
        .child(value_row(&strings::t("pr-milestone"), milestone))
}

pub fn body(
    data: &PanelData,
    repo: &Repo,
    number: &str,
    url: &str,
    state: &WindowState,
) -> Builder {
    let pr = &data.pr;
    let now = time::now();
    let mut main = column();
    let description = s(pr, "body").trim();
    if description.is_empty() {
        main = main.child(caption(strings::t("no-body")));
    } else {
        for node in markdown::render(description, BODY_LIMITS, url) {
            main = main.child(node);
        }
    }
    main = main.child(divider());

    let placed = place(data.diff.as_deref().unwrap_or_default(), &data.comments);
    let mut entries: Vec<Entry<'_>> = state
        .timeline
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(Entry::Event)
        .collect();
    entries.extend(
        placed
            .unmapped
            .iter()
            .map(|c| Entry::Inline(&data.comments[*c])),
    );
    entries.sort_by(|a, b| a.at().cmp(b.at()));
    if state.timeline.is_some() && entries.is_empty() {
        main = main.child(caption(strings::t("no-comments")));
    }
    let skipped = entries.len().saturating_sub(MAX_ENTRIES);
    if skipped > 0 {
        main = main.child(caption(strings::ta(
            "pr-timeline-capped",
            &[
                ("shown", &MAX_ENTRIES.to_string()),
                ("total", &entries.len().to_string()),
            ],
        )));
    }
    for e in entries.iter().skip(skipped) {
        main = entry(main, e, now, url);
    }

    let allowed = data.allowed();
    if let Some(reason) = merge_block(pr) {
        main = main
            .child(divider())
            .child(callout(Tone::Warning, reason).title(strings::t("pr-merge-blocked-title")));
        if allowed.merge {
            main = main.child(
                button(ids::banner_merge(repo, number), strings::t("pr-menu-merge")).disabled(true),
            );
        }
    }
    main = main
        .child(divider())
        .child(panel::compose(repo, number, &allowed, None));

    column().child(split(ids::CONVERSATION_SPLIT).child(main).child(side(pr)))
}
