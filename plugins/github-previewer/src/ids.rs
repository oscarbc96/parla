//! Node ids carry everything a click needs, because the host may drop the
//! plugin instance between drawing a card and the click on it. An id is
//! `verb|argument...`; every argument is checked again when it comes back.

use crate::cards::MAX_CODE_LINES;
use crate::gh::Review;
use crate::target::{self, Repo, Target};

pub const COPY_LOGIN: &str = "copy-login";
/// The part of the Conversation tab that holds the reply form and the
/// review buttons: the node a write or a confirmation redraws.
pub const COMPOSE: &str = "compose";
/// The text field of the reply form.
pub const BODY: &str = "body";
/// The button that submits the reply form. Which write it is comes from the
/// form's id, never from this one.
pub const SUBMIT: &str = "submit";

/// What submitting the reply form posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Post {
    Reply,
    Review(Review),
}

fn review_word(review: Review) -> &'static str {
    match review {
        Review::Approve => "approve",
        Review::RequestChanges => "request-changes",
    }
}

/// The id of the reply form: a submit of it runs `post`.
pub fn post(post: Post, repo: &Repo, number: &str) -> String {
    let verb = match post {
        Post::Reply => "post-reply",
        Post::Review(Review::Approve) => "post-approve",
        Post::Review(Review::RequestChanges) => "post-request-changes",
    };
    format!("{verb}|{}|{number}", repo.slug())
}

/// The button that asks to confirm a review; it runs nothing.
pub fn ask(review: Review, repo: &Repo, number: &str) -> String {
    format!("ask-{}|{}|{number}", review_word(review), repo.slug())
}

/// The button that leaves the confirmation.
pub fn cancel_review(repo: &Repo, number: &str) -> String {
    format!("cancel-review|{}|{number}", repo.slug())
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
    /// Load the panel's pull request again (its button or a tab change).
    RefreshPanel(Repo, String),
    CopyCheckout(String),
    CopyLogin,
    /// Open the link in the browser.
    Open(Target),
    /// Load the card of the link (again).
    Load(Target),
    /// Load the code of the link with this many lines.
    More(usize, Target),
    /// Show the confirmation of a review (a click; runs nothing).
    AskReview(Review, Repo, String),
    /// Leave the confirmation of a review.
    CancelReview(Repo, String),
    /// Post on the pull request. Only a form's id says this, so only a
    /// submit can ask for it.
    Post(Post, Repo, String),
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
            Some(if verb == "open-panel" {
                Action::OpenPanel(repo, number)
            } else {
                Action::RefreshPanel(repo, number)
            })
        }
        "ask-approve"
        | "ask-request-changes"
        | "cancel-review"
        | "post-reply"
        | "post-approve"
        | "post-request-changes" => {
            let (repo, number) = pull(rest)?;
            Some(match verb {
                "ask-approve" => Action::AskReview(Review::Approve, repo, number),
                "ask-request-changes" => Action::AskReview(Review::RequestChanges, repo, number),
                "cancel-review" => Action::CancelReview(repo, number),
                "post-reply" => Action::Post(Post::Reply, repo, number),
                "post-approve" => Action::Post(Post::Review(Review::Approve), repo, number),
                _ => Action::Post(Post::Review(Review::RequestChanges), repo, number),
            })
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
