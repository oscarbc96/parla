//! Node ids. A click carries what it needs in its id and the id is checked
//! again when it comes back. The ids of the panels' buttons, forms and
//! fields are fixed names; what they act on lives in the panel's state.

use crate::target::{self, Target};

/// The signed-out card's button: opens the token panel.
pub const SIGN_IN: &str = "sign-in";

/// The panel ids of the manifest.
pub const LOGIN_PANEL: &str = "login";
pub const PAGE_PANEL: &str = "page";
pub const NEW_ROW_PANEL: &str = "new-row";

/// The message action of the manifest.
pub const SAVE_MESSAGE_ACTION: &str = "save-message";
/// The slash command of the manifest, without its `/`.
pub const SLASH_NAME: &str = "notion";
/// What the app hands over when the user picks a message action: a form
/// submit with these fields.
pub const MESSAGE_ACTION_FORM: &str = "message-action";
pub const MESSAGE_ACTION_ID: &str = "action";
pub const MESSAGE_TEXT: &str = "text";
pub const MESSAGE_LINK: &str = "link";

// The token panel. The token itself is the `token` secret setting.
pub const LOGIN_TOKEN_PAGE: &str = "login-token-page";
pub const LOGIN_CHECK: &str = "login-check";
pub const LOGIN_CLOSE: &str = "login-close";

// The page panel.
pub const PAGE_REFRESH: &str = "page-refresh";
pub const COMMENT_BODY: &str = "comment-body";

// The new row panel.
pub const NEW_DATABASE: &str = "new-database";
pub const NEW_TITLE: &str = "new-title";
pub const NEW_BODY: &str = "new-body";
pub const NEW_CLOSE: &str = "new-close";

/// One write the panels can make. Each has a form (first press, asks to
/// confirm) and a confirmation form (second press, writes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Comment,
    NewRow,
}

impl Write {
    pub const ALL: [Write; 2] = [Write::Comment, Write::NewRow];

    pub fn name(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::NewRow => "new",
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

/// Open the page at this link in the panel.
pub fn panel(url: &str) -> String {
    format!("panel|{url}")
}

pub enum Action {
    SignIn,
    /// Open this Notion link in the browser.
    Open(String),
    /// Load this target again.
    Load(Target),
    /// Show this page in the panel.
    Panel(Target),
    /// Load the page in the panel again.
    RefreshPage,
    /// Open Notion's integrations page in the browser.
    OpenTokenPage,
    /// Check the token Settings holds.
    CheckLogin,
    /// Close the panel.
    Close,
}

/// The action of a node id; `None` for ids the plugin did not make or that
/// no longer pass the checks.
pub fn parse(id: &str) -> Option<Action> {
    match id {
        SIGN_IN => return Some(Action::SignIn),
        PAGE_REFRESH => return Some(Action::RefreshPage),
        LOGIN_TOKEN_PAGE => return Some(Action::OpenTokenPage),
        LOGIN_CHECK => return Some(Action::CheckLogin),
        LOGIN_CLOSE | NEW_CLOSE => return Some(Action::Close),
        _ => {}
    }
    let (verb, rest) = id.split_once('|')?;
    match verb {
        // Only Notion links open, whatever the id says.
        "open" => target::parse(rest).map(|_| Action::Open(rest.to_string())),
        "retry" => target::parse(rest).map(Action::Load),
        "panel" => target::parse(rest).map(Action::Panel),
        _ => None,
    }
}
