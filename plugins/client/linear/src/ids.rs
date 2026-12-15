//! Node ids. A click carries what it needs in its id and the id is checked
//! again when it comes back; the plugin keeps no state.

use crate::target::{self, Target};

/// The signed-out card's button. Phase 2 opens the key panel from it.
pub const SIGN_IN: &str = "sign-in";

pub fn open(url: &str) -> String {
    format!("open|{url}")
}

pub fn retry(url: &str) -> String {
    format!("retry|{url}")
}

pub enum Action {
    SignIn,
    /// Open this linear.app link in the browser.
    Open(String),
    /// Load this target again.
    Load(Target),
}

/// The action of a node id; `None` for ids the plugin did not make or that
/// no longer pass the checks.
pub fn parse(id: &str) -> Option<Action> {
    if id == SIGN_IN {
        return Some(Action::SignIn);
    }
    let (verb, rest) = id.split_once('|')?;
    match verb {
        // Only linear.app links open, whatever the id says.
        "open" => target::parse(rest).map(|_| Action::Open(rest.to_string())),
        "retry" => target::parse(rest).map(Action::Load),
        _ => None,
    }
}
