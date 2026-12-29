//! Node ids carry everything a click needs, because the host may drop the
//! plugin instance between drawing a card and the click on it. An id is
//! `verb|argument...`; every argument is checked again when it comes back.

use crate::api::Review;
use crate::cards::MAX_CODE_LINES;
use crate::target::{self, Repo, Target};

/// Longest file path a `viewed` id carries.
const MAX_PATH_BYTES: usize = 500;

/// The card button that opens the GitHub sign-in panel.
pub const SIGN_IN: &str = "sign-in";
/// The sign-in panel, its setup form and its buttons.
pub const LOGIN_OPEN: &str = "login-open";
pub const LOGIN_COPY: &str = "login-copy";
pub const LOGIN_RETRY: &str = "login-retry";
pub const LOGIN_CLOSE: &str = "login-close";
/// Opens the user's authorized-app page, where org access is requested.
pub const LOGIN_MANAGE: &str = "login-manage";
pub const LOGIN_SIGNOUT: &str = "login-signout";
/// The part of the Conversation tab that holds the reply form: the node a
/// write redraws.
pub const COMPOSE: &str = "compose";
/// The text field of the reply form.
pub const BODY: &str = "body";
/// The text field of the window slot's confirmation: its own id, because the
/// Conversation tab's reply form already has [`BODY`].
pub const SLOT_BODY: &str = "slot-body";
/// The three buttons of the reply form that ask to post. The host names the
/// pressed one last in the submit's values; the pull request comes from the
/// form's id, never from a button.
pub const REPLY: &str = "reply";
pub const APPROVE: &str = "approve";
pub const REQUEST_CHANGES: &str = "request-changes";
/// The two buttons of the confirmation step: one posts, the other leaves
/// the text as it was.
pub const POST_CONFIRM: &str = "post-confirm";
pub const POST_CANCEL: &str = "post-cancel";

/// The form the app hands the plugin when the user picks "Create issue
/// from message" in a message's menu: the message's text, its link and the
/// links in it. Nothing is created from it; it only opens the issue form.
pub const ISSUE_DRAFT: &str = "issue-draft";
pub const ISSUE_TEXT: &str = "text";
pub const ISSUE_LINK: &str = "link";
/// One per link of the message, in order.
pub const ISSUE_URL: &str = "url";

/// The issue form in the "New issue" panel, its fields and its buttons.
pub const ISSUE_PANEL: &str = "issue";
pub const ISSUE_FORM: &str = "issue-form";
pub const ISSUE_CONFIRM_FORM: &str = "issue-confirm-form";
pub const ISSUE_CONFIRM: &str = "issue-confirm";
pub const ISSUE_REPO: &str = "issue-repo";
pub const ISSUE_REPO_TYPED: &str = "issue-repo-typed";
pub const ISSUE_TITLE: &str = "issue-title";
pub const ISSUE_BODY: &str = "issue-body";
pub const ISSUE_CREATE: &str = "issue-create";
pub const ISSUE_CANCEL: &str = "issue-cancel";
pub const ISSUE_BACK: &str = "issue-back";
pub const ISSUE_CLOSE: &str = "issue-close";

/// What a submit of the reply form posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Post {
    Reply,
    Review(Review),
}

/// The post a button of the reply form asks for.
pub fn post_of(button: &str) -> Option<Post> {
    match button {
        REPLY => Some(Post::Reply),
        APPROVE => Some(Post::Review(Review::Approve)),
        REQUEST_CHANGES => Some(Post::Review(Review::RequestChanges)),
        _ => None,
    }
}

/// The id of the reply form: it names the pull request a submit posts on.
pub fn compose_form(repo: &Repo, number: &str) -> String {
    format!("compose-form|{}|{number}", repo.slug())
}

/// The form id of the confirmation step: it names the post, so the pressed
/// button that comes back cannot change what is posted.
pub fn confirm_form(repo: &Repo, number: &str, post: Post) -> String {
    let what = match post {
        Post::Reply => "reply",
        Post::Review(Review::Approve) => "approve",
        Post::Review(Review::RequestChanges) => "request-changes",
    };
    format!("compose-confirm|{}|{number}|{what}", repo.slug())
}

pub fn open_panel(repo: &Repo, number: &str) -> String {
    format!("open-panel|{}|{number}", repo.slug())
}

pub fn refresh_panel(repo: &Repo, number: &str) -> String {
    format!("refresh-panel|{}|{number}", repo.slug())
}

/// The id of the panel's `tabs` node.
pub fn tabs(repo: &Repo, number: &str) -> String {
    format!("tab|{}|{number}", repo.slug())
}

pub fn copy_checkout(number: &str) -> String {
    format!("copy-checkout|{number}")
}

pub fn open(url: &str) -> String {
    format!("open|{url}")
}

/// The disabled Merge button of the Conversation banner. Nothing parses it:
/// it is never enabled.
pub fn banner_merge(repo: &Repo, number: &str) -> String {
    format!("banner-merge|{}|{number}", repo.slug())
}

/// The header's Open in browser action.
pub fn open_browser(url: &str) -> String {
    format!("open-browser|{url}")
}

/// The header's Pop out: opens the pull request window.
pub fn open_window(repo: &Repo, number: &str) -> String {
    format!("open-window|{}|{number}", repo.slug())
}

/// The file picker of the Files tab; each option's value is a [`file`] id.
pub const FILE_SELECT: &str = "file-select";
/// The node the Files tab is drawn in, so a file change patches only it.
pub const FILES_PANE: &str = "files-pane";
/// The window's Unified/Split control.
pub const DIFF_MODE: &str = "diff-mode";
/// The window's file tree.
pub const FILES_TREE: &str = "files-tree";
/// The window's Files split.
pub const FILES_SPLIT: &str = "files-split";
/// The window's Checks split and its list of checks.
pub const CONVERSATION_SPLIT: &str = "conversation-split";
pub const CHECKS_SPLIT: &str = "checks-split";
pub const CHECKS_LIST: &str = "checks-list";
/// The slot above the tabs that holds a menu action's confirmation step.
pub const MENU_SLOT: &str = "menu-slot";
/// The confirmation step's Cancel.
pub const MENU_CANCEL: &str = "menu-cancel";

/// Shows file `index` of the Files tab.
pub fn file(repo: &Repo, number: &str, index: usize) -> String {
    format!("file|{}|{number}|{index}", repo.slug())
}

/// The previous or next file from file `index`, wrapping at both ends.
pub fn file_step(repo: &Repo, number: &str, index: usize, next: bool) -> String {
    let verb = if next { "file-next" } else { "file-prev" };
    format!("{verb}|{}|{number}|{index}", repo.slug())
}

/// The header's Copy link action.
pub fn copy_link(url: &str) -> String {
    format!("copy-link|{url}")
}

/// A commit's Copy button: copies its full sha.
pub fn copy_sha(sha: &str) -> String {
    format!("copy-sha|{sha}")
}

/// The Checks tab's Re-run job button.
pub fn rerun_job(repo: &Repo, number: &str, job: u64) -> String {
    format!("rerun-job|{}|{number}|{job}", repo.slug())
}

/// The confirmation step's button for a job re-run.
pub fn rerun_job_confirm(repo: &Repo, number: &str, job: u64) -> String {
    format!("rerun-job-confirm|{}|{number}|{job}", repo.slug())
}

/// The window header's Back to side panel action.
pub fn back_to_panel(repo: &Repo, number: &str) -> String {
    format!("back-to-panel|{}|{number}", repo.slug())
}

/// The diff node of a file: its Viewed box sends a change for this id.
pub fn viewed(repo: &Repo, number: &str, path: &str) -> String {
    format!("viewed|{}|{number}|{path}", repo.slug())
}

/// A More menu item.
pub fn menu(repo: &Repo, number: &str, item: MenuAction) -> String {
    format!("menu|{}|{number}|{}", repo.slug(), item.name())
}

/// The confirmation step's button for a menu action.
pub fn menu_confirm(repo: &Repo, number: &str, item: MenuAction) -> String {
    format!("menu-confirm|{}|{number}|{}", repo.slug(), item.name())
}

/// A review from the window's header: asks for the same confirmation as the
/// reply form's buttons.
pub fn review(repo: &Repo, number: &str, review: Review) -> String {
    let verb = match review {
        Review::Approve => "approve",
        Review::RequestChanges => "request-changes",
    };
    format!("{verb}|{}|{number}", repo.slug())
}

/// What the More menu can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Merge,
    ConvertToDraft,
    RerunFailed,
    CopyBranch,
    Close,
    Reopen,
}

impl MenuAction {
    fn name(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::ConvertToDraft => "draft",
            Self::RerunFailed => "rerun-failed",
            Self::CopyBranch => "copy-branch",
            Self::Close => "close",
            Self::Reopen => "reopen",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "merge" => Self::Merge,
            "draft" => Self::ConvertToDraft,
            "rerun-failed" => Self::RerunFailed,
            "copy-branch" => Self::CopyBranch,
            "close" => Self::Close,
            "reopen" => Self::Reopen,
            _ => return None,
        })
    }

    /// Whether it changes the pull request, so it needs a confirmation.
    pub fn writes(self) -> bool {
        self != Self::CopyBranch
    }
}

pub fn retry(url: &str) -> String {
    format!("retry|{url}")
}

pub fn preview(url: &str) -> String {
    format!("preview|{url}")
}

/// Show the README of `url` whole (`expanded`) or short.
pub fn readme(expanded: bool, url: &str) -> String {
    let what = if expanded { "more" } else { "less" };
    format!("readme|{what}|{url}")
}

/// Show the code of `url` again with up to `limit` lines. The URL comes
/// last so nothing in it can be read as another field.
pub fn more(limit: usize, url: &str) -> String {
    format!("more|{limit}|{url}")
}

/// What a node id asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenPanel(Repo, String),
    /// Load the panel's pull request again (its Refresh button).
    RefreshPanel(Repo, String),
    /// A tab of the panel was picked. The host shows it from the tree it
    /// already has: nothing is loaded.
    Tab(Repo, String),
    CopyCheckout(String),
    /// Open the sign-in panel.
    SignIn,
    /// A button in the sign-in panel.
    Login(String),
    /// Open the link in the browser.
    Open(Target),
    /// Load the card of the link (again).
    Load(Target),
    /// Load the code of the link with this many lines.
    More(usize, Target),
    /// Show a repository's README whole or short.
    Readme(bool, Target),
    /// The reply form of a pull request. Only a form's id says this, so
    /// only a submit can post; which post, its pressed button says.
    Compose(Repo, String),
    /// Open the pull request window.
    OpenWindow(Repo, String),
    /// Show this file (by index) in the Files tab.
    File(Repo, String, usize),
    /// The file before or after this index, wrapping.
    FileStep(Repo, String, usize, bool),
    /// The Viewed box of this path was toggled (the value comes with the event).
    Viewed(Repo, String, String),
    /// A More menu item was picked.
    Menu(Repo, String, MenuAction),
    /// A menu action's confirmation step was accepted.
    MenuConfirm(Repo, String, MenuAction),
    /// Copy the link of the pull request.
    CopyLink(Target),
    /// Back to the side panel from the window.
    BackToPanel(Repo, String),
    /// Copy this commit sha.
    CopySha(String),
    /// Re-run this job: asks first.
    RerunJob(Repo, String, u64),
    /// The confirmation of a job re-run.
    RerunJobConfirm(Repo, String, u64),
    /// Approve or request changes from the window's header.
    Review(Repo, String, Review),
    /// The confirmation step of the reply form: posts if its confirm
    /// button is pressed, redraws the form if Cancel is.
    ConfirmCompose(Repo, String, Post),
}

/// The action of a node id; `None` for ids the plugin did not make or that
/// no longer pass the checks.
pub fn parse(id: &str) -> Option<Action> {
    if id == SIGN_IN {
        return Some(Action::SignIn);
    }
    if let Some(action) = login_action(id) {
        return Some(action);
    }
    let (verb, rest) = id.split_once('|')?;
    match verb {
        "open-panel" | "refresh-panel" | "tab" => {
            let (repo, number) = pull(rest)?;
            Some(match verb {
                "open-panel" => Action::OpenPanel(repo, number),
                "tab" => Action::Tab(repo, number),
                _ => Action::RefreshPanel(repo, number),
            })
        }
        "copy-link" => target::parse(rest).map(Action::CopyLink),
        "back-to-panel" => {
            let (repo, number) = pull(rest)?;
            Some(Action::BackToPanel(repo, number))
        }
        "copy-sha" => {
            (rest.len() >= 4 && rest.len() <= 64 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| Action::CopySha(rest.to_string()))
        }
        "rerun-job" | "rerun-job-confirm" => {
            let (repo_and_number, job) = rest.rsplit_once('|')?;
            let (repo, number) = pull(repo_and_number)?;
            if job.len() > 20 || !job.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let job: u64 = job.parse().ok()?;
            Some(if verb == "rerun-job" {
                Action::RerunJob(repo, number, job)
            } else {
                Action::RerunJobConfirm(repo, number, job)
            })
        }
        "open-window" => {
            let (repo, number) = pull(rest)?;
            Some(Action::OpenWindow(repo, number))
        }
        "approve" | "request-changes" => {
            let (repo, number) = pull(rest)?;
            let review = if verb == "approve" {
                Review::Approve
            } else {
                Review::RequestChanges
            };
            Some(Action::Review(repo, number, review))
        }
        "file" | "file-prev" | "file-next" => {
            let (repo_and_number, index) = rest.rsplit_once('|')?;
            let (repo, number) = pull(repo_and_number)?;
            if index.len() > 4 || !index.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let index: usize = index.parse().ok()?;
            Some(match verb {
                "file" => Action::File(repo, number, index),
                other => Action::FileStep(repo, number, index, other == "file-next"),
            })
        }
        "viewed" => {
            let (slug, rest) = rest.split_once('|')?;
            let (number, path) = rest.split_once('|')?;
            let repo = Repo::from_slug(slug)?;
            (target::number_ok(number) && !path.is_empty() && path.len() <= MAX_PATH_BYTES)
                .then(|| Action::Viewed(repo, number.to_string(), path.to_string()))
        }
        "menu" | "menu-confirm" => {
            let (repo_and_number, name) = rest.rsplit_once('|')?;
            let (repo, number) = pull(repo_and_number)?;
            let item = MenuAction::from_name(name)?;
            Some(if verb == "menu" {
                Action::Menu(repo, number, item)
            } else {
                Action::MenuConfirm(repo, number, item)
            })
        }
        "compose-form" => {
            let (repo, number) = pull(rest)?;
            Some(Action::Compose(repo, number))
        }
        "compose-confirm" => {
            let (repo_and_number, what) = rest.rsplit_once('|')?;
            let (slug, number) = repo_and_number.split_once('|')?;
            let repo = Repo::from_slug(slug)?;
            if !target::number_ok(number) {
                return None;
            }
            let post = match what {
                "reply" => Post::Reply,
                "approve" => Post::Review(Review::Approve),
                "request-changes" => Post::Review(Review::RequestChanges),
                _ => return None,
            };
            Some(Action::ConfirmCompose(repo, number.to_string(), post))
        }
        "copy-checkout" => target::number_ok(rest).then(|| Action::CopyCheckout(rest.into())),
        "open" | "open-browser" => target::parse(rest).map(Action::Open),
        "retry" | "preview" => target::parse(rest).map(Action::Load),
        "readme" => {
            let (what, url) = rest.split_once('|')?;
            let expanded = match what {
                "more" => true,
                "less" => false,
                _ => return None,
            };
            let target = target::parse(url)?;
            matches!(target, Target::Repo { .. }).then_some(Action::Readme(expanded, target))
        }
        "more" => {
            let (limit, url) = rest.split_once('|')?;
            if limit.len() > 4 || !limit.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let limit: usize = limit.parse().ok()?;
            let target = target::parse(url)?;
            matches!(target, Target::Blob { .. } | Target::Gist { .. })
                .then(|| Action::More(limit.clamp(1, MAX_CODE_LINES), target))
        }
        _ => None,
    }
}

/// The sign-in panel's buttons, all constants.
fn login_action(id: &str) -> Option<Action> {
    match id {
        LOGIN_RETRY | LOGIN_SIGNOUT | LOGIN_OPEN | LOGIN_COPY | LOGIN_CLOSE | LOGIN_MANAGE => {
            Some(Action::Login(id.to_owned()))
        }
        _ => None,
    }
}

/// `<owner>/<repo>|<number>`, both checked.
fn pull(rest: &str) -> Option<(Repo, String)> {
    let (slug, number) = rest.split_once('|')?;
    let repo = Repo::from_slug(slug)?;
    target::number_ok(number).then(|| (repo, number.to_string()))
}
