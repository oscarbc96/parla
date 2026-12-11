//! The Commits tab: the commits under a heading for each day.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Span, Tone, badge, button, caption, column, label, rich, row, span,
};

use super::WindowState;
use crate::cards::CheckState;
use crate::panel::clip;
use crate::{ids, strings, time};

/// Most commits drawn (a long list is cut so the tabs of the window fit one tree).
const MAX_COMMITS: usize = 60;
/// Characters of a sha shown.
const SHORT_SHA: usize = 7;

fn status(state: CheckState) -> (String, Tone) {
    match state {
        CheckState::Passed => (strings::t("check-passed").to_string(), Tone::Success),
        CheckState::Failed => (strings::t("check-failed").to_string(), Tone::Danger),
        CheckState::Running => (strings::t("check-running").to_string(), Tone::Warning),
    }
}

pub fn body(state: &WindowState) -> Builder {
    let Some(commits) = state.commits.as_deref() else {
        return column();
    };
    if commits.is_empty() {
        return column().child(caption(strings::t("pr-no-commits")));
    }
    let mut out = column();
    // The newest ones, so the head is always there.
    let skipped = commits.len().saturating_sub(MAX_COMMITS);
    if skipped > 0 {
        out = out.child(caption(strings::ta(
            "pr-commits-capped",
            &[
                ("shown", &MAX_COMMITS.to_string()),
                ("total", &commits.len().to_string()),
            ],
        )));
    }
    let mut day = String::new();
    for commit in commits.iter().skip(skipped) {
        let this = time::day(&commit.date);
        if this != day {
            day = this;
            if !day.is_empty() {
                out = out.child(label(day.clone()));
            }
        }
        let mut line = row();
        if let Some(state) = commit.status {
            let (text, tone) = status(state);
            line = line.child(badge(text, tone));
        }
        let short: String = commit.sha.chars().take(SHORT_SHA).collect();
        line = line
            .child(label(clip(&commit.message_head, 200)))
            .child(caption(clip(&commit.author, 80)))
            .child(rich([Span {
                code: true,
                ..span(short)
            }]))
            .child(
                button(ids::copy_sha(&commit.sha), strings::t("pr-commit-copy"))
                    .look(ButtonLook::Ghost),
            );
        out = out.child(line);
    }
    out
}
