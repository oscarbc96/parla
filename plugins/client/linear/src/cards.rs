//! The preview cards: one view tree per kind of link, built from what the
//! Linear API returned. The host draws the frame, the plugin name and the
//! URL. Linear's own colours are not used; chips and badges follow the theme.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Tone, badge, button, callout, caption, chip, column, heading, progress,
    row, text,
};
use serde_json::Value;

use crate::api::Failure;
use crate::{ids, strings};

/// Cache time for things that still change.
pub const CACHE_LIVE: u32 = 60;
/// Cache time for things that are settled: done or canceled.
pub const CACHE_SETTLED: u32 = 600;
/// Cache time for a failure, the host's minimum, so it is asked again soon.
pub const CACHE_FAILURE: u32 = 30;

const MAX_LABELS: usize = 12;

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

// JSON access. Linear's answers are read leniently: a missing field is empty.

pub(crate) fn s<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn n(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn f(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

pub(crate) fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.trim().is_empty() {
        fallback
    } else {
        text
    }
}

/// The `YYYY-MM-DD` start of an ISO timestamp.
pub(crate) fn day(timestamp: &str) -> &str {
    timestamp.get(..10).unwrap_or(timestamp)
}

fn open_button(url: &str) -> Builder {
    row().child(button(ids::open(url), strings::t("open-in-browser")))
}

pub fn cannot_preview() -> Card {
    Card::new(
        column().child(caption(strings::t("cannot-preview"))),
        CACHE_SETTLED,
    )
}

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
        Failure::NotFound => column()
            .child(callout(Tone::Info, strings::t("not-found")))
            .child(row().child(retry)),
        Failure::Refused(reason) => column()
            .child(callout(Tone::Danger, reason.clone()).title(strings::t("failed")))
            .child(row().child(retry)),
        Failure::Status(_) => column()
            .child(callout(Tone::Danger, strings::t("failed")))
            .child(row().child(retry)),
    };
    Card::new(tree, CACHE_FAILURE)
}

pub(crate) fn state_tone(kind: &str) -> Tone {
    match kind {
        "completed" => Tone::Success,
        "started" => Tone::Info,
        "triage" => Tone::Warning,
        _ => Tone::Muted,
    }
}

fn settled(kind: &str) -> bool {
    matches!(kind, "completed" | "canceled")
}

pub fn issue(issue: &Value) -> Card {
    let state = issue.get("state").unwrap_or(&Value::Null);
    let team = issue.get("team").unwrap_or(&Value::Null);
    let assignee = issue.get("assignee").unwrap_or(&Value::Null);
    let name = or(s(assignee, "name"), s(assignee, "displayName"));
    let line = format!(
        "{} · {}",
        strings::assignee(name),
        strings::priority(n(issue, "priority"))
    );
    let labels: Vec<&str> = issue
        .pointer("/labels/nodes")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|label| s(label, "name"))
        .filter(|name| !name.is_empty())
        .take(MAX_LABELS)
        .collect();
    let mut tree = column()
        .child(caption(strings::issue_line(
            or(s(team, "name"), s(team, "key")),
            s(issue, "identifier"),
        )))
        .child(heading(or(s(issue, "title"), &strings::t("no-title"))))
        .child(
            row()
                .child(badge(s(state, "name"), state_tone(s(state, "type"))))
                .child(text(line)),
        );
    if !labels.is_empty() {
        tree = tree.child(row().children(labels.into_iter().map(chip)));
    }
    let url = s(issue, "url");
    let tree =
        tree.child(open_button(url).child(button(ids::panel(url), strings::t("open-panel"))));
    let cache = if settled(s(state, "type")) {
        CACHE_SETTLED
    } else {
        CACHE_LIVE
    };
    Card::new(tree, cache)
}

pub fn project(project: &Value) -> Card {
    let teams: Vec<&str> = project
        .pointer("/teams/nodes")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|team| or(s(team, "name"), s(team, "key")))
        .filter(|name| !name.is_empty())
        .collect();
    let status = s(project, "state");
    let lead = project
        .get("lead")
        .map(|lead| s(lead, "name"))
        .unwrap_or_default();
    let mut line = strings::lead(lead);
    let target = s(project, "targetDate");
    if !target.is_empty() {
        line.push_str(" · ");
        line.push_str(&strings::target_date(day(target)));
    }
    let tree = column()
        .child(caption(strings::project_line(&teams.join(", "))))
        .child(heading(or(s(project, "name"), &strings::t("no-title"))))
        .child(
            row()
                .child(badge(strings::project_status(status), state_tone(status)))
                .child(text(line)),
        )
        .child(
            progress(Some(f(project, "progress").clamp(0.0, 1.0) as f32))
                .label(strings::progress(f(project, "progress"))),
        )
        .child(open_button(s(project, "url")));
    let cache = if settled(status) {
        CACHE_SETTLED
    } else {
        CACHE_LIVE
    };
    Card::new(tree, cache)
}

/// `url` is the cycle's link as parsed, since the API gives none.
pub fn cycle(cycle: &Value, url: &str) -> Card {
    let team = cycle.get("team").unwrap_or(&Value::Null);
    let number = n(cycle, "number");
    let title = match s(cycle, "name") {
        "" => strings::cycle_title(number),
        name => name.to_string(),
    };
    let tree = column()
        .child(caption(strings::cycle_line(
            or(s(team, "name"), s(team, "key")),
            number,
        )))
        .child(heading(title))
        .child(text(strings::cycle_dates(
            day(s(cycle, "startsAt")),
            day(s(cycle, "endsAt")),
        )))
        .child(
            progress(Some(f(cycle, "progress").clamp(0.0, 1.0) as f32))
                .label(strings::progress(f(cycle, "progress"))),
        )
        .child(open_button(url));
    Card::new(tree, CACHE_LIVE)
}
