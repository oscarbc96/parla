//! Node ids carry everything a click needs, because the host may drop the
//! plugin instance between drawing a card and the click on it. An id is
//! `verb|argument...`; every argument is checked again when it comes back.

use crate::api::Review;
use crate::cards::MAX_CODE_LINES;
use crate::target::{self, Repo, Target};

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

/// Opens the link in the browser from the reply form, where `open|<url>`
/// would repeat the id of the Overview tab's button.
pub fn browse(url: &str) -> String {
    format!("browse|{url}")
}

pub fn retry(url: &str) -> String {
    format!("retry|{url}")
}

pub fn preview(url: &str) -> String {
    format!("preview|{url}")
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
    /// The reply form of a pull request. Only a form's id says this, so
    /// only a submit can post; which post, its pressed button says.
    Compose(Repo, String),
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
        "open" | "browse" => target::parse(rest).map(Action::Open),
        "retry" | "preview" => target::parse(rest).map(Action::Load),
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
