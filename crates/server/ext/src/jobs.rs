//! The `JobSource` seam: extra scheduled work (spec 5.6, 11).

use std::sync::Arc;

use tokio::sync::Notify;

use crate::{BoxFuture, OrgContext};

/// A source of scheduled work. The scheduler sleeps until the earliest
/// `next_due_us` of all sources and runs a source when it is due; there is no
/// tick. A source that gains work while the scheduler sleeps calls
/// `notify_one` on the handle from [`waker`](Self::waker).
pub trait JobSource<S: ?Sized>: Send + Sync + 'static {
    /// A short name, used in logs and in action record names
    /// (`ext.{name}.`): a lower-case letter, then lower-case letters, digits,
    /// `-` and `_`, at most 32. The server refuses to start with another.
    fn name(&self) -> &str;

    /// When the next run is due (microseconds since the Unix epoch), or
    /// `None` when there is nothing to do. Must be quick and not block.
    fn next_due_us(&self, now_us: u64) -> Option<u64>;

    /// Runs the due work for `org`. The scheduler asks `next_due_us` again
    /// afterwards, so a run that completes everything makes it return `None`.
    fn run<'a>(&'a self, org: &'a OrgContext<S>, now_us: u64) -> BoxFuture<'a, ()>;

    /// Signalled by the source when `next_due_us` changed.
    fn waker(&self) -> Option<Arc<Notify>> {
        None
    }

    /// Called once when the server is built, with the record log, which takes
    /// names starting `ext.{name}.`. A source is trusted code: what it writes
    /// through the storage it is given is not held to that prefix.
    fn attach_actions(&self, _log: Arc<dyn crate::ActionLog>) {}
}

/// The scheduler's job classes, by name (the `class` argument of
/// [`JobSchedule::next_due`] and [`JobSchedule::waker`]).
pub const JOB_CLASSES: [&str; 5] = ["urgent", "delivery", "heavy", "housekeeping", "text"];

/// How the scheduler learns that work appeared and when the next job is due
/// (spec 5.6, 11). The built-in implementation serves the one organisation of
/// the process: it asks that organisation's job table and wakes the loops
/// in-process. A replacement can keep its own index and its own signalling.
///
/// The scheduler runs one loop per job class. Each loop asks `next_due` for
/// its class, sleeps until then or until its waker fires, and runs the due
/// jobs of its class. There is no tick.
pub trait JobSchedule: Send + Sync + 'static {
    /// A job was enqueued or rescheduled for `org`, due at `due_us`
    /// (microseconds since the Unix epoch). Called from request paths: quick,
    /// no blocking. When the caller only knows that something changed, `due_us`
    /// is the current time.
    fn notice(&self, org: &str, due_us: u64);

    /// [`notice`](Self::notice) for a job of `kind`: an implementation that
    /// maps kinds to classes may wake only that class. The default wakes as
    /// `notice` does.
    fn notice_kind(&self, org: &str, _kind: &str, due_us: u64) {
        self.notice(org, due_us);
    }

    /// The first and longest wait before a failed lookup for one
    /// organisation is repeated. The default ignores it.
    fn set_retry(&self, _first: std::time::Duration, _max: std::time::Duration) {}

    /// The next `(organisation, due time)` to run for `class` (one of
    /// [`JOB_CLASSES`]), or `None` when there is nothing to run. A due time in
    /// the past means run now. `Err` says the lookup itself failed (storage
    /// unavailable): the scheduler asks again after a short, growing delay,
    /// which is not the same as having nothing to run.
    fn next_due<'a>(
        &'a self,
        class: &'a str,
    ) -> BoxFuture<'a, Result<Option<(String, u64)>, String>>;

    /// Signalled when `next_due` for `class` may have changed. The scheduler
    /// awaits it with `notified()`; the implementation calls `notify_one` or
    /// `notify_waiters` on it.
    fn waker(&self, class: &str) -> Arc<Notify>;
}
