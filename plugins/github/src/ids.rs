//! Node ids carry everything a click needs, because the host may drop the
//! plugin instance between drawing a card and the click on it. An id is
//! `verb|argument...`; every argument is checked again when it comes back.

use crate::cards::MAX_CODE_LINES;
use crate::gh::Review;
use crate::target::{self, Repo, Target};

pub const COPY_LOGIN: &str = "copy-login";
/// The part of the Conversation tab that holds the reply form: the node a
/// write redraws.
pub const COMPOSE: &str = "compose";
/// The text field of the reply form.
pub const BODY: &str = "body";
/// The three buttons of the reply form that post. The host names the
/// pressed one last in the submit's values; the pull request comes from the
/// form's id, never from a button.
pub const REPLY: &str = "reply";
pub const APPROVE: &str = "approve";
pub const REQUEST_CHANGES: &str = "request-changes";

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
pub const ISSUE_REPO: &str = "issue-repo";
pub const ISSUE_REPO_TYPED: &str = "issue-repo-typed";
pub const ISSUE_TITLE: &str = "issue-title";
pub const ISSUE_BODY: &str = "issue-body";
pub const ISSUE_CREATE: &str = "issue-create";
pub const ISSUE_CANCEL: &str = "issue-cancel";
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
    CopyLogin,
    /// Open the link in the browser.
    Open(Target),
    /// Load the card of the link (again).
    Load(Target),
    /// Load the code of the link with this many lines.
    More(usize, Target),
    /// The reply form of a pull request. Only a form's id says this, so
    /// only a submit can post; which post, its pressed button says.
    Compose(Repo, String),
}

/// The action of a node id; `None` for ids the plugin did not make or that
/// no longer pass the checks.
pub fn parse(id: &str) -> Option<Action> {
    if id == COPY_LOGIN {
        return Some(Action::CopyLogin);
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

/// `<owner>/<repo>|<number>`, both checked.
fn pull(rest: &str) -> Option<(Repo, String)> {
    let (slug, number) = rest.split_once('|')?;
    let repo = Repo::from_slug(slug)?;
    target::number_ok(number).then(|| (repo, number.to_string()))
}
