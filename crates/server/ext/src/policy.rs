//! The `PolicyProvider` seam (spec 11).

use parla_protocol::Policies;

/// Who is acting, in which workspace.
#[derive(Clone, Copy, Debug)]
pub struct PolicyContext<'a> {
    pub org: &'a str,
    pub workspace: &'a str,
    pub user: &'a str,
    /// The user's role in the workspace.
    pub role: &'a str,
}

/// Can adjust the resolved `policies` object a client sees and veto actions.
/// It never widens what the built-in role rules refuse: `check` can only deny.
pub trait PolicyProvider: Send + Sync + 'static {
    /// Called with the policies the built-in rules resolved for the user;
    /// returns what the client is told.
    fn adjust(&self, _ctx: &PolicyContext<'_>, policies: Policies) -> Policies {
        policies
    }

    /// `Some(reason)` vetoes `action` (`post`, `edit`, `delete`,
    /// `create_conversation`, ...); the reason is shown to the user.
    fn check(&self, _ctx: &PolicyContext<'_>, _action: &str) -> Option<String> {
        None
    }
}

/// The built-in: the workspace settings and roles decide, nothing is changed.
pub struct RolePolicies;

impl PolicyProvider for RolePolicies {}
