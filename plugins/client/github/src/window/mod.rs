//! The pull request window: one header on every tab, and the tabs
//! Conversation, Commits, Checks and Files changed.

use std::collections::HashMap;

use parla_client_plugin_sdk::view::{Builder, ButtonLook, HeaderBuilder};
use parla_client_plugin_sdk::view::{
    Choice, ViewTree, caption, column, header_action, heading, segmented, tabs,
};

use crate::api::{self, Commit, Failure, TimelineItem};
use crate::cards::{n, s};
use crate::panel::{self, PanelData};
use crate::target::{Repo, Target};
use crate::{ids, strings};

pub mod checks;
pub mod commits;
pub mod conversation;
pub mod files;

/// The key in the plugin's storage that keeps Unified or Split.
pub const DIFF_MODE_KEY: &str = "diff-mode";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowTab {
    #[default]
    Conversation,
    Commits,
    Checks,
    Files,
}

impl WindowTab {
    pub fn from_index(index: u32) -> Self {
        match index {
            1 => Self::Commits,
            2 => Self::Checks,
            3 => Self::Files,
            _ => Self::Conversation,
        }
    }
}

/// What the window remembers between draws.
#[derive(Clone, Debug, Default)]
pub struct WindowState {
    pub diff_split: bool,
    pub selected_file: Option<usize>,
    /// The check shown in the Checks tab; `None` is the first failed one.
    pub selected_check: Option<usize>,
    /// What the Conversation, Commits and Checks tabs read when first shown;
    /// `None` until then.
    pub timeline: Option<Vec<TimelineItem>>,
    pub commits: Option<Vec<Commit>>,
    pub check: Option<checks::Detail>,
    /// Viewed marks changed in this window; they win over the loaded ones.
    pub viewed: HashMap<String, bool>,
}

impl WindowState {
    pub fn is_viewed(&self, data: &PanelData, path: &str) -> bool {
        self.viewed
            .get(path)
            .or_else(|| data.viewed.get(path))
            .copied()
            .unwrap_or(false)
    }
}

/// What a tab needs read when it is first shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    Timeline,
    Commits,
    /// The check at this index: its workflow run and job.
    Check(usize, Option<u64>, Option<u64>),
}

/// What was read for a [`Need`].
pub enum Loaded {
    Timeline(Vec<TimelineItem>),
    Commits(Vec<Commit>),
    Check(checks::Detail),
}

impl WindowState {
    /// Keeps what was read.
    pub fn apply(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::Timeline(items) => self.timeline = Some(items),
            Loaded::Commits(commits) => self.commits = Some(commits),
            Loaded::Check(detail) => self.check = Some(detail),
        }
    }

    /// Forgets what the lazy tabs read, so the next view of them asks again.
    pub fn forget_loaded(&mut self) {
        self.timeline = None;
        self.commits = None;
        self.check = None;
    }
}

/// What `tab` still has to read, if anything: each tab is read once.
pub fn need(data: &PanelData, tab: WindowTab, state: &WindowState) -> Option<Need> {
    match tab {
        WindowTab::Conversation => state.timeline.is_none().then_some(Need::Timeline),
        WindowTab::Commits => state.commits.is_none().then_some(Need::Commits),
        WindowTab::Checks => {
            let items = checks::items(&data.pr);
            let index = checks::selected(state, &items)?;
            let item = &items[index];
            let loaded = state.check.as_ref().is_some_and(|d| d.index == index);
            (!loaded && item.job.is_some()).then_some(Need::Check(index, item.run, item.job))
        }
        WindowTab::Files => None,
    }
}

/// Reads what a tab needs. A read that failed gives an empty answer, so the
/// tab is not asked again, and the failure for a toast.
pub fn fetch(repo: &Repo, number: &str, need: &Need) -> (Loaded, Option<Failure>) {
    fn or_empty<T>(result: Result<Vec<T>, Failure>) -> (Vec<T>, Option<Failure>) {
        match result {
            Ok(list) => (list, None),
            Err(failure) => (Vec::new(), Some(failure)),
        }
    }
    match need {
        Need::Timeline => {
            let (items, failure) = or_empty(api::timeline(repo, number));
            (Loaded::Timeline(items), failure)
        }
        Need::Commits => {
            let (commits, failure) = or_empty(api::pr_commits(repo, number));
            (Loaded::Commits(commits), failure)
        }
        Need::Check(index, run, job) => {
            let mut failure = None;
            let mut steps = Vec::new();
            if let (Some(run), Some(job)) = (run, job) {
                let (jobs, f) = or_empty(api::jobs(repo, *run));
                failure = f;
                steps = jobs
                    .into_iter()
                    .find(|j| j.id == *job)
                    .map(|j| j.steps)
                    .unwrap_or_default();
            }
            let annotations = match job {
                Some(job) => {
                    let (list, f) = or_empty(api::annotations(repo, *job));
                    failure = failure.or(f);
                    list
                }
                None => Vec::new(),
            };
            (
                Loaded::Check(checks::Detail {
                    index: *index,
                    steps,
                    annotations,
                }),
                failure,
            )
        }
    }
}

/// The header every tab shares: the panel's badge, subtitle and menu, and
/// the window's actions.
fn header(data: &PanelData, repo: &Repo, number: &str, url: &str) -> HeaderBuilder {
    let header = panel::header_base(data, repo, number)
        .action(
            header_action(ids::copy_link(url), strings::t("pr-action-copy-link"))
                .icon("link")
                .icon_only(),
        )
        .action(
            header_action(ids::open_browser(url), strings::t("pr-open-in-browser"))
                .icon("external")
                .icon_only(),
        )
        .action(
            header_action(
                ids::back_to_panel(repo, number),
                strings::t("pr-action-back"),
            )
            .icon("panel-right")
            .icon_only(),
        );
    if !data.allowed().review {
        return header;
    }
    header
        .action(header_action(
            ids::review(repo, number, crate::api::Review::RequestChanges),
            strings::t("request-changes"),
        ))
        .action(
            header_action(
                ids::review(repo, number, crate::api::Review::Approve),
                strings::t("approve"),
            )
            .look(ButtonLook::Primary),
        )
}

/// The window's tree for `tab`. Every tab is in the tree, so switching is
/// the host's; `tab` is the one the Files diffs may take the room of.
pub fn build(
    data: &PanelData,
    repo: &Repo,
    number: &str,
    tab: WindowTab,
    state: &WindowState,
) -> ViewTree {
    let pr = &data.pr;
    let url = Target::Pull {
        repo: repo.clone(),
        number: number.into(),
    }
    .url();
    let failed =
        crate::cards::count_checks(&crate::cards::checks(pr), crate::cards::CheckState::Failed);
    column()
        .header(header(data, repo, number, &url))
        .child(heading(panel::clip(s(pr, "title"), 300)))
        .child(caption(repo.slug()))
        .child(column().id(ids::MENU_SLOT))
        .child(tab_row(data, repo, number, &url, tab, state))
        .build()
}

/// The four tabs, and on Files the Unified or Split control at the right end
/// of their row.
fn tab_row(
    data: &PanelData,
    repo: &Repo,
    number: &str,
    url: &str,
    tab: WindowTab,
    state: &WindowState,
) -> Builder {
    let pr = &data.pr;
    let failed =
        crate::cards::count_checks(&crate::cards::checks(pr), crate::cards::CheckState::Failed);
    let files = tab == WindowTab::Files;
    let row = tabs(
        ids::tabs(repo, number),
        [
            strings::t("pr-tab-conversation"),
            strings::t("pr-tab-commits"),
            strings::tab_with_count(&strings::t("pr-tab-checks"), failed),
            strings::tab_with_count(&strings::t("pr-tab-files"), n(pr, "changedFiles")),
        ],
    )
    .child(conversation::body(data, repo, number, url, state))
    .child(commits::body(state))
    .child(checks::body(data, repo, number, state))
    .child(files::body(data, repo, number, url, files, state));
    if !files {
        return row;
    }
    let mode = if state.diff_split { "split" } else { "unified" };
    row.child(
        segmented(
            ids::DIFF_MODE,
            strings::t("pr-diff-view"),
            vec![
                Choice {
                    value: "unified".into(),
                    label: strings::t("pr-diff-unified"),
                },
                Choice {
                    value: "split".into(),
                    label: strings::t("pr-diff-split"),
                },
            ],
        )
        .value(mode),
    )
}
