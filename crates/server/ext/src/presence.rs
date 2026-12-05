//! The `PresenceSource` seam: who counts as active (spec 5.5, 11).
//!
//! The server reports, per organisation and user, when the number of local
//! event sockets goes from none to some and back, and when the user changes
//! their presence setting. The source answers `is_active` and tells the
//! server, through the sink it is given, when the answer changes so that
//! subscribers hear it. The built-in source keeps this in process memory;
//! another implementation may keep it elsewhere.

use std::sync::Arc;

use crate::BoxFuture;

/// Told by the source when a user's presence changed.
pub trait PresenceSink: Send + Sync + 'static {
    fn changed(&self, org: &str, user: &str, active: bool);
}

pub trait PresenceSource: Send + Sync + 'static {
    /// Registers the consumer of presence changes. Called once at start.
    fn attach(&self, sink: Arc<dyn PresenceSink>);

    /// The local socket count of `user` went from none to some
    /// (`connected`) or from some to none. `away` is the user's stored
    /// setting; it is only meaningful when `connected` is true.
    fn local_transition(&self, org: &str, user: &str, connected: bool, away: bool);

    /// The user's setting changed (`away` true for `away`).
    fn away_changed(&self, org: &str, user: &str, away: bool);

    /// The user was deactivated: they are no longer active.
    fn user_removed(&self, org: &str, user: &str);

    /// The user went idle (`idle` true: no `active` frame from any of their
    /// devices for ten minutes) or reported activity again. An idle user is
    /// not active until then, whatever their sockets and setting say. The
    /// default ignores it.
    fn idle_changed(&self, _org: &str, _user: &str, _idle: bool) {}

    /// Whether `user` is active now.
    fn is_active(&self, org: &str, user: &str) -> bool;

    /// Wakes the source's timer, if it has one (after a deadline was added
    /// or the clock moved).
    fn wake(&self) {}

    /// The source's background task, started once when sockets are served.
    /// A source with no timer returns a future that never completes.
    fn run(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}
