//! The `Authenticator` seam: who a browser user is at the authorisation
//! endpoint (spec 11).

use std::collections::BTreeMap;

use parla_protocol::Id;

use crate::{BoxFuture, OrgContext};

/// What an authenticator decided about one sign-in form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// The user is who they say. `second_factor` asks the server to ask for
    /// the second step before finishing.
    Accepted { user_id: Id, second_factor: bool },
    /// Not accepted. `user_id` is the account the attempt named, if known,
    /// for the security log (an id, never the input).
    Rejected { user_id: Option<Id> },
}

/// A sign-in method. The built-in one checks a password.
pub trait Authenticator<S: ?Sized>: Send + Sync + 'static {
    /// The method names discovery lists in `auth.methods`.
    fn methods(&self) -> Vec<String>;

    /// Judges the submitted form fields (`identifier`, `password`, ...).
    /// Must take about the same time for an unknown account and a wrong
    /// credential. Throttling and the session are the server's job.
    fn authenticate<'a>(
        &'a self,
        org: &'a OrgContext<S>,
        form: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, SignIn>;
}
