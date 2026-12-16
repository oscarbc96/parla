//! The preview cards: one view tree per state, built from what Jira
//! returned. The host draws the frame, the plugin name and the URL.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Tone, badge, button, callout, caption, chip, column, heading, row, text,
};
use serde_json::Value;

use crate::api::Failure;
use crate::target::Target;
use crate::{ids, strings};

/// Cache time for an issue still in progress.
pub const CACHE_LIVE: u32 = 60;
/// Cache time for a finished issue.
pub const CACHE_SETTLED: u32 = 600;
/// Cache time for a failure, the host's minimum, so it is asked again soon.
pub const CACHE_FAILURE: u32 = 30;
/// Most labels one card shows.
pub const MAX_LABELS: usize = 6;

/// A card and how long the host may keep it.
pub struct Card {
    pub tree: Builder,
    pub cache: u32,
}

impl Card {
    fn new(tree: Builder, cache: u32) -> Self {
        Self { tree, cache }
    }
}

// JSON access. Jira's answers are read leniently: a missing field is empty.

pub fn s<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The tone of a status category (`new`, `indeterminate`, `done`).
pub fn status_tone(category: &str) -> Tone {
    match category {
        "done" => Tone::Success,
        "indeterminate" => Tone::Info,
        _ => Tone::Muted,
    }
}

/// `2026-12-01T10:15:30.000+0100` as `2026-12-01`.
pub fn date_of(stamp: &str) -> &str {
    stamp.get(..10).unwrap_or(stamp)
}

/// `2026-12-01T10:15:30.000+0100` as `2026-12-01 10:15`.
pub fn time_of(stamp: &str) -> String {
    match stamp.get(..16) {
        Some(short) => short.replacen('T', " ", 1),
        None => stamp.to_owned(),
    }
}

pub fn cannot_preview() -> Card {
    Card::new(
        column().child(caption(strings::t("cannot-preview"))),
        CACHE_SETTLED,
    )
}

/// The card for a tree that breaks the view rules (too big to draw).
pub fn too_large() -> Card {
    Card::new(
        column().child(callout(Tone::Info, strings::t("too-large"))),
        CACHE_FAILURE,
    )
}

/// The one-line card shown while previews do not expand by themselves.
pub fn collapsed(target: &Target) -> Card {
    Card::new(
        row()
            .child(text(format!(
                "{} {}",
                strings::t("kind-issue"),
                target.reference()
            )))
            .child(button(ids::preview(target), strings::t("preview"))),
        CACHE_SETTLED,
    )
}

/// The facts line: type, priority, assignee.
pub fn facts(fields: &Value) -> String {
    let mut parts = Vec::new();
    let kind = s(fields, "/issuetype/name");
    if !kind.is_empty() {
        parts.push(kind.to_owned());
    }
    let priority = s(fields, "/priority/name");
    if !priority.is_empty() {
        parts.push(strings::ta("priority-is", &[("name", priority)]));
    }
    let assignee = s(fields, "/assignee/displayName");
    parts.push(if assignee.is_empty() {
        strings::t("unassigned")
    } else {
        strings::ta("assigned-to", &[("name", assignee)])
    });
    parts.join(" \u{b7} ")
}

fn labels(fields: &Value) -> Vec<String> {
    fields
        .get("labels")
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(Value::as_str)
                .take(MAX_LABELS)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn comment_count(fields: &Value) -> u64 {
    fields
        .pointer("/comment/total")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// The key, the status badge and the summary: the head of a card and of
/// the panel.
pub fn head(target: &Target, issue: &Value) -> Builder {
    let fields = issue.get("fields").unwrap_or(&Value::Null);
    let summary = s(fields, "/summary");
    let summary = if summary.trim().is_empty() {
        strings::t("no-summary")
    } else {
        summary.to_owned()
    };
    column()
        .child(row().child(chip(target.reference())).child(badge(
            s(fields, "/status/name"),
            status_tone(s(fields, "/status/statusCategory/key")),
        )))
        .child(heading(summary))
}

/// The preview card of a loaded issue.
pub fn issue(issue: &Value, target: &Target) -> Card {
    let fields = issue.get("fields").unwrap_or(&Value::Null);
    let mut tree = column().child(head(target, issue));
    tree = tree.child(caption(facts(fields)));
    let labels = labels(fields);
    if !labels.is_empty() {
        tree = tree.child(row().children(labels.into_iter().map(chip)));
    }
    let comments = comment_count(fields);
    if comments > 0 {
        tree = tree.child(caption(strings::comments(comments)));
    }
    tree = tree.child(
        row()
            .child(
                button(ids::open_panel(target), strings::t("open-panel")).look(ButtonLook::Primary),
            )
            .child(
                button(ids::open(target), strings::t("open-in-browser")).look(ButtonLook::Ghost),
            ),
    );
    let done = s(fields, "/status/statusCategory/key") == "done";
    Card::new(tree, if done { CACHE_SETTLED } else { CACHE_LIVE })
}

fn open_button(target: &Target) -> Builder {
    row().child(button(ids::open(target), strings::t("open-in-browser")).look(ButtonLook::Ghost))
}

/// What to show when Jira gave nothing for `target`.
pub fn failure(failure: &Failure, target: &Target) -> Card {
    let retry = button(ids::retry(target), strings::t("retry"));
    let site = target.site.as_str();
    let tree = match failure {
        Failure::NotSignedIn => sign_in_card(site, &strings::t("sign-in-text"), target),
        Failure::OtherSite(current) => sign_in_card(
            site,
            &strings::ta(
                "sign-in-other-text",
                &[("current", current), ("site", site)],
            ),
            target,
        ),
        Failure::Unauthorized => column()
            .child(
                callout(
                    Tone::Danger,
                    strings::ta("unauthorized-text", &[("site", site)]),
                )
                .title(strings::t("unauthorized-title")),
            )
            .child(
                row()
                    .child(
                        button(ids::sign_in(site), strings::t("sign-in")).look(ButtonLook::Primary),
                    )
                    .child(retry.look(ButtonLook::Ghost)),
            ),
        Failure::Forbidden => column()
            .child(callout(Tone::Warning, strings::t("forbidden")))
            .child(open_button(target)),
        Failure::NotFound => column()
            .child(callout(Tone::Info, strings::t("not-found")))
            .child(open_button(target)),
        Failure::Offline | Failure::BadSite => column()
            .child(callout(Tone::Warning, strings::t("offline")))
            .child(row().child(retry)),
        Failure::TooMany => column()
            .child(callout(Tone::Warning, strings::t("too-many")))
            .child(row().child(retry)),
        Failure::TooLarge => column()
            .child(callout(Tone::Info, strings::t("too-large")))
            .child(open_button(target)),
        Failure::Refused(message) => column()
            .child(callout(Tone::Danger, message.clone()).title(strings::t("failed")))
            .child(row().child(retry)),
        Failure::Status(code) => column()
            .child(
                callout(
                    Tone::Danger,
                    strings::ta("jira-returned", &[("code", &code.to_string())]),
                )
                .title(strings::t("failed")),
            )
            .child(row().child(retry)),
    };
    Card::new(tree, CACHE_FAILURE)
}

/// The unsigned card, and the one for a site other than the signed-in one:
/// "Sign in to {site}" opens the sign-in panel for that site.
fn sign_in_card(site: &str, explanation: &str, target: &Target) -> Builder {
    column()
        .child(
            callout(Tone::Warning, explanation.to_owned())
                .title(strings::ta("sign-in-to-site", &[("site", site)])),
        )
        .child(
            row()
                .child(button(ids::sign_in(site), strings::t("sign-in")).look(ButtonLook::Primary))
                .child(
                    button(ids::open(target), strings::t("open-in-browser"))
                        .look(ButtonLook::Ghost),
                ),
        )
}
