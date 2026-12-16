//! Node ids carry everything a click needs, because the host may drop the
//! plugin instance between drawing a card and the click on it. An id is
//! `verb|argument`; every argument is checked again when it comes back.

use crate::target::{self, Target};

/// The sign-in panel: its buttons.
pub const LOGIN_CHECK: &str = "login-check";
pub const LOGIN_TOKEN_PAGE: &str = "login-token-page";
pub const LOGIN_CLOSE: &str = "login-close";
/// The panel's root, and the slots a write draws into.
pub const PANEL_ROOT: &str = "issue-panel";
pub const COMMENT_SLOT: &str = "comment-slot";
pub const MOVE_SLOT: &str = "move-slot";
/// The comment field, in the form and in its confirmation step.
pub const COMMENT_BODY: &str = "comment-body";
pub const COMMENT_POST: &str = "comment-post";
pub const COMMENT_CONFIRM: &str = "comment-confirm";
pub const COMMENT_BACK: &str = "comment-back";
/// The move picker, in the form and in its confirmation step.
pub const MOVE_CHOICE: &str = "move-choice";
pub const MOVE_GO: &str = "move-go";
pub const MOVE_CONFIRM: &str = "move-confirm";
pub const MOVE_BACK: &str = "move-back";
/// The create panel.
/// The panel's manifest id, and the root of its tree.
pub const CREATE_PANEL_ID: &str = "create";
pub const CREATE_PANEL: &str = "create-panel";
pub const CREATE_FORM: &str = "create-form";
pub const CREATE_CONFIRM_FORM: &str = "create-confirm-form";
pub const CREATE_PROJECT: &str = "create-project";
pub const CREATE_PROJECT_TYPED: &str = "create-project-typed";
pub const CREATE_TYPE: &str = "create-type";
pub const CREATE_SUMMARY: &str = "create-summary";
pub const CREATE_DESCRIPTION: &str = "create-description";
pub const CREATE_SUBMIT: &str = "create-submit";
pub const CREATE_TYPES: &str = "create-types";
pub const CREATE_CANCEL: &str = "create-cancel";
pub const CREATE_CONFIRM: &str = "create-confirm";
pub const CREATE_BACK: &str = "create-back";
pub const CREATE_CLOSE: &str = "create-close";
/// What the app hands over for the "Create Jira issue" message action:
/// the form, and its `text`, `link` and `url` fields.
pub const MESSAGE_FORM: &str = "message-action";
pub const MESSAGE_TEXT: &str = "text";
pub const MESSAGE_LINK: &str = "link";
pub const MESSAGE_URL: &str = "url";
/// The slash command and the manifest id of the message action.
pub const SLASH: &str = "/jira";

/// What a click means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Sign in; the site is the one the card is about (empty from the panel).
    SignIn(String),
    OpenPanel(Target),
    Refresh(Target),
    Open(Target),
    Preview(Target),
    Retry(Target),
    /// The Move button: reads the moves open to the issue.
    Moves(Target),
}

fn with(verb: &str, target: &Target) -> String {
    format!("{verb}|{}|{}", target.site, target.key)
}

pub fn sign_in(site: &str) -> String {
    format!("sign-in|{site}")
}
pub fn open_panel(target: &Target) -> String {
    with("open-panel", target)
}
pub fn refresh(target: &Target) -> String {
    with("refresh", target)
}
pub fn open(target: &Target) -> String {
    with("open", target)
}
pub fn preview(target: &Target) -> String {
    with("preview", target)
}
pub fn retry(target: &Target) -> String {
    with("retry", target)
}
pub fn moves(target: &Target) -> String {
    with("moves", target)
}

/// The forms of the issue panel; each names the issue it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    Comment(Target),
    CommentConfirm(Target),
    Move(Target),
    MoveConfirm(Target),
}

pub fn comment_form(target: &Target) -> String {
    with("comment", target)
}
pub fn comment_confirm_form(target: &Target) -> String {
    with("comment-confirm", target)
}
pub fn move_form(target: &Target) -> String {
    with("move", target)
}
pub fn move_confirm_form(target: &Target) -> String {
    with("move-confirm", target)
}

/// The form a form id names, with its site and key checked again.
pub fn parse_form(id: &str) -> Option<Form> {
    let (verb, target) = split(id)?;
    match verb {
        "comment" => Some(Form::Comment(target)),
        "comment-confirm" => Some(Form::CommentConfirm(target)),
        "move" => Some(Form::Move(target)),
        "move-confirm" => Some(Form::MoveConfirm(target)),
        _ => None,
    }
}

/// `verb|site|key` with the site and the key checked.
fn split(id: &str) -> Option<(&str, Target)> {
    let mut parts = id.split('|');
    let verb = parts.next()?;
    let site = target::normalise_site(parts.next()?)?;
    let key = target::valid_key(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((verb, Target { site, key }))
}

/// The action an id names, with its site and key checked again.
pub fn parse(id: &str) -> Option<Action> {
    let mut parts = id.split('|');
    let verb = parts.next()?;
    if verb == "sign-in" {
        let site = parts.next().unwrap_or_default();
        if parts.next().is_some() {
            return None;
        }
        return if site.is_empty() {
            Some(Action::SignIn(String::new()))
        } else {
            target::normalise_site(site).map(Action::SignIn)
        };
    }
    let (verb, target) = split(id)?;
    match verb {
        "moves" => Some(Action::Moves(target)),
        "open-panel" => Some(Action::OpenPanel(target)),
        "refresh" => Some(Action::Refresh(target)),
        "open" => Some(Action::Open(target)),
        "preview" => Some(Action::Preview(target)),
        "retry" => Some(Action::Retry(target)),
        _ => None,
    }
}
