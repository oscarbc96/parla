//! The `RedirectSignIn` seam: a sign-in method that sends the browser to
//! another site and names the user when it comes back (spec 11).
//!
//! The server owns everything around the method: the button, the one-time
//! `state`, the browser session, the second factor, the records and the rest
//! of the authorisation flow. The method owns the address it sends people to
//! and the check of the answer. Its callback is a route of its own, from a
//! [`public`](crate::RouterExt::public) [`RouterExt`](crate::RouterExt):
//!
//! 1. The person presses the button; the server calls
//!    [`start`](RedirectSignIn::start) and sends the browser to its address.
//! 2. The other site sends the browser to the callback, which calls
//!    [`take`](SignInServer::take) with the request and the `state` in it.
//! 3. The callback checks the answer and returns what
//!    [`complete`](PendingSignIn::complete) or [`fail`](PendingSignIn::fail)
//!    gives it.

use std::sync::Arc;

use axum::http::request::Parts;
use axum::response::Response;
use protocol::Id;

use crate::{BoxFuture, OrgContext};

/// What a method gets when a person presses its button.
#[derive(Clone)]
#[non_exhaustive]
pub struct RedirectStart {
    /// The one-time value the callback must bring back. Made by the server and
    /// bound to this browser.
    pub state: String,
    /// The page language (`en`, `es`, ...).
    pub lang: &'static str,
}

impl RedirectStart {
    pub fn new(state: impl Into<String>, lang: &'static str) -> Self {
        Self {
            state: state.into(),
            lang,
        }
    }
}

impl std::fmt::Debug for RedirectStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedirectStart")
            .field("lang", &self.lang)
            .finish_non_exhaustive()
    }
}

/// Where a method sends the browser.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RedirectTo {
    /// An `https` address, or an `http` one on a loopback host.
    pub url: String,
    /// Kept by the server until the browser is back, and given to the callback
    /// as [`PendingSignIn::data`]. It never reaches the browser, so it can hold
    /// a nonce or a verifier. At most 4096 bytes.
    pub data: String,
}

impl RedirectTo {
    pub fn new(url: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            data: data.into(),
        }
    }
}

impl std::fmt::Debug for RedirectTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedirectTo").finish_non_exhaustive()
    }
}

/// The method cannot be used right now. The person sees the sign-in page with
/// a general message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, thiserror::Error)]
#[error("the sign-in method is unavailable")]
#[non_exhaustive]
pub struct StartFailed;

impl StartFailed {
    pub fn new() -> Self {
        Self
    }
}

/// A sign-in method that redirects the browser. Installed next to the
/// `Authenticator`, which keeps judging the form.
pub trait RedirectSignIn<S: ?Sized>: Send + Sync + 'static {
    /// The method's name in addresses, records and `auth.methods`: 1 to 26
    /// characters, words of lower-case letters joined by `_`, without digits.
    /// Any other name, and the names of the built-in methods, are refused at
    /// start.
    fn name(&self) -> &str;

    /// The text of the button, in `lang` when the method has it.
    fn label(&self, org_id: &str, lang: &str) -> String;

    /// Whether the organisation has this method. Asked for every sign-in page:
    /// answer from memory.
    fn offered(&self, _org_id: &str) -> bool {
        true
    }

    /// Called once when the server is built, with the handle the callback
    /// uses. It only takes sign-ins of this method.
    fn attach(&self, server: Arc<dyn SignInServer<S>>);

    /// Where to send the browser.
    fn start<'a>(
        &'a self,
        org: &'a OrgContext<S>,
        start: RedirectStart,
    ) -> BoxFuture<'a, Result<RedirectTo, StartFailed>>;

    /// Whether a user may sign in with a password or an emailed code. One
    /// offered method that says no is enough. Asked for every attempt, with
    /// `None` when what was typed names no account (that answer is ignored),
    /// and it should take about the same time for both. The person sees the
    /// message for wrong credentials, so the page never says which accounts
    /// exist.
    fn password_allowed<'a>(
        &'a self,
        _org: &'a OrgContext<S>,
        _user_id: Option<&'a str>,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
}

/// An account to make at a first sign-in.
///
/// The server makes it whatever the sign-up setting and the list of sign-up
/// domains say: who may have an account is the method's decision.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NewAccount {
    /// 1 to 32 letters, digits, `.`, `_` and `-`, starting with a letter or a
    /// digit. Made lower case.
    pub handle: String,
    pub display_name: String,
    pub email: Option<String>,
    /// Whether the address is proven to be the person's.
    pub email_verified: bool,
    /// The workspace to join; `None` for the organisation's first one.
    pub workspace: Option<Id>,
}

impl NewAccount {
    /// An account with no address, in the organisation's first workspace.
    pub fn new(handle: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            handle: handle.into(),
            display_name: display_name.into(),
            email: None,
            email_verified: false,
            workspace: None,
        }
    }

    /// With this address; `verified` says whether it is proven to be the
    /// person's.
    pub fn with_email(mut self, email: impl Into<String>, verified: bool) -> Self {
        self.email = Some(email.into());
        self.email_verified = verified;
        self
    }

    pub fn with_workspace(mut self, workspace: impl Into<Id>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AccountError {
    /// The handle or the address belongs to an account already.
    ///
    /// This does not say that the account is the same person's. Its address may
    /// never have been verified, and the server cannot tell: somebody else may
    /// have typed it. So never sign the person in to an account found by its
    /// address or handle alone. Keep the other site's own stable id for a
    /// person with the user id, and make that link only after the person has
    /// signed in to the account in another way, or when an administrator does
    /// it. Until then, refuse with [`fail`](PendingSignIn::fail).
    #[error("the handle or the email address is taken")]
    Taken,
    /// This field is not valid (`handle`, `email` or `workspace`).
    #[error("{0} is not valid")]
    Invalid(&'static str),
    #[error("the server cannot make the account now")]
    Unavailable,
}

/// What the server does for a method: the other half of [`RedirectSignIn`].
pub trait SignInServer<S: ?Sized>: Send + Sync + 'static {
    /// The organisation with this id, with its storage. A callback reads the
    /// id from [`ExtRequest`](crate::ExtRequest).
    fn org(&self, org_id: &str) -> Option<OrgContext<S>>;

    /// Takes the sign-in `state` was made for, once. `parts` is the callback's
    /// request, with its extensions (axum hands a handler `Parts`).
    ///
    /// Fails when the state is unknown, used, expired or another browser's; the
    /// error is the page to answer with. The server records that as a failed
    /// sign-in. Many from one address are refused and counted instead, which
    /// limits neither a valid callback nor any other way to sign in.
    fn take<'a>(
        &'a self,
        parts: &'a Parts,
        state: &'a str,
    ) -> BoxFuture<'a, Result<Box<dyn PendingSignIn>, Response>>;

    /// Makes a member account with no password. Neither the sign-up setting nor
    /// the list of sign-up domains is applied: check first that the person may
    /// have an account. See [`AccountError::Taken`] before linking to one that
    /// exists.
    fn create_account<'a>(
        &'a self,
        org_id: &'a str,
        account: NewAccount,
    ) -> BoxFuture<'a, Result<Id, AccountError>>;
}

/// A sign-in whose browser is back. Dropping it leaves the person signed out.
pub trait PendingSignIn: Send + Sync {
    /// What [`RedirectTo::data`] held.
    fn data(&self) -> &str;

    /// The person is this user. The server refuses an unknown or deactivated
    /// account and a bot, asks for a second factor when the user has one,
    /// changes the session and goes on as after a password.
    fn complete<'a>(self: Box<Self>, user_id: &'a str) -> BoxFuture<'a, Response>;

    /// The person was not signed in. `reason` is one fixed word for the
    /// records, lower-case words joined by `_`. Shows the sign-in page.
    fn fail<'a>(self: Box<Self>, reason: &'a str) -> BoxFuture<'a, Response>;
}

#[cfg(test)]
mod tests {
    use super::RedirectStart;

    #[test]
    fn the_state_is_not_printed() {
        let start = RedirectStart::new("one-time-value", "en");
        let shown = format!("{start:?}");
        assert!(!shown.contains("one-time-value"), "{shown}");
        assert!(shown.contains("en"), "{shown}");
    }
}
