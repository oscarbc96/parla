//! The Checks tab: the checks beside the steps and annotations of the one
//! picked, with a Re-run job button.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Tone, badge, button, caption, code, column, label, list, row, split, text,
};
use serde_json::Value;

use super::WindowState;
use crate::api::{Annotation, Step};
use crate::cards::{self, CheckState, list as items_of, s};
use crate::panel::{PanelData, clip};
use crate::target::Repo;
use crate::{ids, strings};

/// Most checks listed.
const MAX_CHECKS: usize = 60;
/// Most steps drawn.
const MAX_STEPS: usize = 40;
/// Most annotations in the code block, and the longest message of one.
const MAX_ANNOTATIONS: usize = 50;
const MAX_MESSAGE: usize = 600;

/// What the shown check's job and annotations say, loaded when it is picked.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub index: usize,
    pub steps: Vec<Step>,
    pub annotations: Vec<Annotation>,
}

/// One check of the pull request, with the ids its details come from. For a
/// GitHub Actions check the job id is also the check run's id.
#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub state: CheckState,
    pub run: Option<u64>,
    pub job: Option<u64>,
}

/// `.../actions/runs/{run}/job/{job}`.
fn ids_of(url: &str) -> (Option<u64>, Option<u64>) {
    let Some(rest) = url.split("/actions/runs/").nth(1) else {
        return (None, None);
    };
    let mut parts = rest.split('/');
    let run = parts.next().and_then(|p| p.parse().ok());
    let job = match parts.next() {
        Some("job") => parts.next().and_then(|p| p.split('?').next()?.parse().ok()),
        _ => None,
    };
    (run, job)
}

pub fn items(pr: &Value) -> Vec<Item> {
    cards::checks(pr)
        .into_iter()
        .zip(items_of(pr, "statusCheckRollup"))
        .take(MAX_CHECKS)
        .map(|(check, raw)| {
            let (run, job) = ids_of(s(raw, "detailsUrl"));
            Item {
                name: check.name,
                state: check.state,
                run,
                job,
            }
        })
        .collect()
}

/// The check shown: the user's pick, else the first failed one, else the
/// first.
pub fn selected(state: &WindowState, items: &[Item]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let picked = state.selected_check.map(|i| i.min(items.len() - 1));
    picked.or_else(|| {
        Some(
            items
                .iter()
                .position(|item| item.state == CheckState::Failed)
                .unwrap_or(0),
        )
    })
}

fn state_badge(state: CheckState) -> Builder {
    let (text, tone) = match state {
        CheckState::Passed => (strings::t("check-passed"), Tone::Success),
        CheckState::Failed => (strings::t("check-failed"), Tone::Danger),
        CheckState::Running => (strings::t("check-running"), Tone::Warning),
    };
    badge(text, tone)
}

fn step_badge(conclusion: &str) -> Builder {
    match conclusion {
        "success" => badge(strings::t("check-passed"), Tone::Success),
        "skipped" | "neutral" | "cancelled" => badge(strings::t("pr-step-skipped"), Tone::Muted),
        "" | "in_progress" | "queued" | "pending" => {
            badge(strings::t("check-running"), Tone::Warning)
        }
        _ => badge(strings::t("check-failed"), Tone::Danger),
    }
}

fn annotation_text(annotations: &[Annotation]) -> String {
    annotations
        .iter()
        .take(MAX_ANNOTATIONS)
        .map(|a| {
            format!(
                "{} {}:{}\n{}",
                a.level,
                clip(&a.path, 300),
                a.line,
                clip(&a.message, MAX_MESSAGE)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn body(data: &PanelData, repo: &Repo, number: &str, state: &WindowState) -> Builder {
    let items = items(&data.pr);
    let Some(shown) = selected(state, &items) else {
        return column().child(caption(strings::t("pr-checks-none")));
    };
    let mut side = list().id(ids::CHECKS_LIST).selectable(true);
    for item in &items {
        side = side.child(
            row()
                .child(state_badge(item.state))
                .child(label(clip(&item.name, 200))),
        );
    }

    let item = &items[shown];
    let mut main = column().child(label(clip(&item.name, 200)));
    match (&state.check, item.job) {
        (Some(detail), Some(job)) if detail.index == shown => {
            main = main.child(label(strings::t("pr-check-steps")));
            for step in detail.steps.iter().take(MAX_STEPS) {
                main = main.child(
                    row()
                        .child(step_badge(&step.conclusion))
                        .child(text(clip(&step.name, 200))),
                );
            }
            main = main.child(label(strings::t("pr-check-annotations")));
            main = if detail.annotations.is_empty() {
                main.child(caption(strings::t("pr-check-no-annotations")))
            } else {
                main.child(code(annotation_text(&detail.annotations), None))
            };
            // GitHub re-runs only a finished job.
            if data.allowed().rerun && item.state != CheckState::Running {
                main = main.child(
                    button(
                        ids::rerun_job(repo, number, job),
                        strings::t("pr-rerun-job"),
                    )
                    .look(ButtonLook::Default),
                );
            }
        }
        _ => main = main.child(caption(strings::t("pr-check-no-details"))),
    }
    column().child(
        split(ids::CHECKS_SPLIT)
            .side_start()
            .child(main)
            .child(side),
    )
}
