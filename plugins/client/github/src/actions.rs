//! The writes behind the More menu and the review buttons, shared by the
//! side panel and the window: what a confirmed action calls and says. Each
//! caller asks first (the confirmation step) and redraws after.

use parla_client_plugin_sdk::host::ui::{self, ToastKind};

use crate::api::{self, Failure, Review};
use crate::cards;
use crate::ids::MenuAction;
use crate::panel::{self, Notice, PanelData};
use crate::strings;
use crate::target::Repo;

/// What the actions need from the pull request, read once.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub head: String,
    pub base: String,
    pub sha: String,
    pub node: String,
    /// The workflow run of the first failed check.
    pub run: Option<u64>,
}

pub fn facts(data: &PanelData) -> Facts {
    let pr = &data.pr;
    Facts {
        head: cards::s(pr, "headRefName").to_string(),
        base: cards::s(pr, "baseRefName").to_string(),
        sha: pr
            .pointer("/head/sha")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        node: cards::s(pr, "node_id").to_string(),
        run: panel::failed_run(pr),
    }
}

/// The write of a confirmed menu item and the key of what the toast says
/// when it worked. `None` when there is nothing to do (a re-run with no
/// failed run, or copying the branch name).
pub fn run_menu(
    repo: &Repo,
    number: &str,
    item: MenuAction,
    facts: &Facts,
) -> Option<(Result<(), Failure>, &'static str)> {
    Some(match item {
        MenuAction::Merge => (api::merge(repo, number, &facts.sha), "pr-done-merged"),
        MenuAction::ConvertToDraft => (api::convert_to_draft(&facts.node), "pr-done-draft"),
        MenuAction::Close => (api::close(repo, number), "pr-done-closed"),
        MenuAction::RerunFailed => (api::rerun_failed(repo, facts.run?), "pr-done-rerun"),
        MenuAction::Reopen => (api::reopen(repo, number), "pr-done-reopened"),
        MenuAction::CopyBranch => return None,
    })
}

/// The write of a confirmed job re-run, and the key of its toast.
pub fn run_rerun_job(repo: &Repo, job: u64) -> (Result<(), Failure>, &'static str) {
    (api::rerun_job(repo, job), "pr-done-rerun-job")
}

/// A review from the window's header: the write, and what the toast says.
pub fn run_review(
    repo: &Repo,
    number: &str,
    review: Review,
    text: &str,
) -> (Result<(), Failure>, String) {
    let done = match review {
        Review::Approve => strings::t("pr-approved"),
        Review::RequestChanges => strings::t("changes-requested"),
    };
    (api::pr_review(repo, number, review, Some(text)), done)
}

pub fn notice_text(failure: &Failure) -> String {
    match panel::write_failure(failure) {
        Notice::Warning(text) | Notice::Error(text) => text,
    }
}

/// The toast of a finished write; true when it worked.
pub fn toast_result(result: &Result<(), Failure>, done: &str) -> bool {
    match result {
        Ok(()) => {
            let _ = ui::toast(done, ToastKind::Success);
            true
        }
        Err(failure) => {
            let _ = ui::toast(&notice_text(failure), ToastKind::Error);
            false
        }
    }
}
