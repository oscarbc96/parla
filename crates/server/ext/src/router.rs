//! The `RouterExt` seam: extra HTTP routes (spec 11, protocol 13).

use axum::Router;
use protocol::Id;

use crate::Principal;

/// Added to the request's extensions of every route mounted by a
/// [`RouterExt`], so handlers can read who is calling
/// (`Extension<ExtRequest>`).
#[derive(Clone, Debug)]
pub struct ExtRequest {
    pub org_id: Id,
    /// The validated caller; `None` only on routes the extension declared
    /// [`public`](RouterExt::public).
    pub principal: Option<Principal>,
}

/// Adds routes under `/v1/ext/{name}` and an entry in discovery
/// `extensions`.
pub trait RouterExt: Send + Sync + 'static {
    /// The extension name, reverse-DNS style such as `com.example.audit`:
    /// labels of 1 to 63 lower-case letters, digits and `-` (not at either end
    /// of a label) joined by `.`, at least two of them, starting with a letter,
    /// at most 96 characters. Names without a dot are reserved for the core
    /// (protocol section 13). No name of a route extension or job source may
    /// be another one followed by `.` and more. It is the path segment and the
    /// discovery entry's name.
    fn name(&self) -> &str;

    /// The extension's own version, listed in discovery.
    fn version(&self) -> u32 {
        1
    }

    /// The routes, relative to `/v1/ext/{name}`.
    fn router(&self) -> Router;

    /// When false (the default) the server checks the bearer token before
    /// the route runs and answers `401` itself.
    fn public(&self) -> bool {
        false
    }

    /// Fixed path prefixes (for example `/hooks`) for standards that dictate their
    /// own paths. A prefix that collides with the core is refused at start.
    /// The same router answers under each prefix, with the same auth rule.
    fn fixed_prefixes(&self) -> Vec<String> {
        vec![]
    }

    /// Called once when the server is built, with the record log.
    fn attach_actions(&self, _log: std::sync::Arc<dyn crate::ActionLog>) {}
}
