//! Node ids. A click carries what it needs in its id and the id is checked
//! again when it comes back. The ids of the panels' buttons, forms and
//! fields are fixed names; what they act on lives in the panel's state.

use crate::target::{self, Target};

/// The signed-out card's button: opens the key panel.
pub const SIGN_IN: &str = "sign-in";

/// The panel ids of the manifest.
pub const LOGIN_PANEL: &str = "login";
pub const ISSUE_PANEL: &str = "issue";
pub const NEW_ISSUE_PANEL: &str = "new-issue";

/// The message action of the manifest.
pub const CREATE_ISSUE_ACTION: &str = "create-issue";
/// What the app hands over when the user picks a message action: a form
/// submit with these fields (`url` once per link in the message).
pub const MESSAGE_ACTION_FORM: &str = "message-action";
pub const MESSAGE_ACTION_ID: &str = "action";
pub const MESSAGE_TEXT: &str = "text";
pub const MESSAGE_LINK: &str = "link";

// The key panel.
pub const LOGIN_FORM: &str = "login-form";
pub const LOGIN_KEY: &str = "login-key";
pub const LOGIN_SAVE: &str = "login-save";
pub const LOGIN_SIGN_OUT: &str = "login-sign-out";
pub const LOGIN_CLOSE: &str = "login-close";

// The issue panel.
pub const ISSUE_REFRESH: &str = "issue-refresh";
pub const COMMENT_BODY: &str = "comment-body";
pub const STATE_PICK: &str = "state-pick";
pub const ASSIGNEE_PICK: &str = "assignee-pick";
/// The value of the assignee choice that removes the assignee.
pub const UNASSIGNED: &str = "none";

// The new issue panel.
pub const NEW_TEAM: &str = "new-team";
pub const NEW_TITLE: &str = "new-title";
pub const NEW_DESCRIPTION: &str = "new-description";
pub const NEW_CLOSE: &str = "new-close";

/// One write the panels can make. Each has a form (first press, asks to
/// confirm) and a confirmation form (second press, writes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Comment,
    State,
    Assignee,
    NewIssue,
}

impl Write {
    pub const ALL: [Write; 4] = [
        Write::Comment,
        Write::State,
        Write::Assignee,
        Write::NewIssue,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::State => "state",
            Self::Assignee => "assignee",
            Self::NewIssue => "new",
        }
    }

    /// The node the form and its confirmation are drawn in.
    pub fn slot(self) -> String {
        format!("{}-slot", self.name())
    }

    pub fn form(self) -> String {
        format!("{}-form", self.name())
    }

    pub fn confirm_form(self) -> String {
        format!("{}-confirm-form", self.name())
    }

    /// The first press, which asks.
    pub fn ask(self) -> String {
        format!("{}-ask", self.name())
    }

    /// The second press, which writes.
    pub fn go(self) -> String {
        format!("{}-go", self.name())
    }

    /// The confirmation's way back to the form.
    pub fn back(self) -> String {
        format!("{}-back", self.name())
    }
}

/// The write a form id belongs to, and whether it is the confirmation.
pub fn write_of(form: &str) -> Option<(Write, bool)> {
    Write::ALL.into_iter().find_map(|write| {
        if form == write.form() {
            Some((write, false))
        } else if form == write.confirm_form() {
            Some((write, true))
        } else {
            None
        }
    })
}

pub fn open(url: &str) -> String {
    format!("open|{url}")
}

pub fn retry(url: &str) -> String {
    format!("retry|{url}")
}

/// Open the issue at this link in the panel.
pub fn panel(url: &str) -> String {
    format!("panel|{url}")
}

pub enum Action {
    SignIn,
    /// Open this linear.app link in the browser.
    Open(String),
    /// Load this target again.
    Load(Target),
    /// Show this issue in the panel.
    Panel(Target),
    /// Load the issue in the panel again.
    RefreshIssue,
    SignOut,
    /// Close the panel.
    Close,
}

/// The action of a node id; `None` for ids the plugin did not make or that
/// no longer pass the checks.
pub fn parse(id: &str) -> Option<Action> {
    match id {
        SIGN_IN => return Some(Action::SignIn),
        ISSUE_REFRESH => return Some(Action::RefreshIssue),
        LOGIN_SIGN_OUT => return Some(Action::SignOut),
        LOGIN_CLOSE | NEW_CLOSE => return Some(Action::Close),
        _ => {}
    }
    let (verb, rest) = id.split_once('|')?;
    match verb {
        // Only linear.app links open, whatever the id says.
        "open" => target::parse(rest).map(|_| Action::Open(rest.to_string())),
        "retry" => target::parse(rest).map(Action::Load),
        // Only an issue link opens the panel.
        "panel" => match target::parse(rest) {
            Some(target @ Target::Issue { .. }) => Some(Action::Panel(target)),
            _ => None,
        },
        _ => None,
    }
}
