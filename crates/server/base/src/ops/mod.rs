//! Process-wide counters for places that have no handle on the server state.

pub mod metrics {
    use std::sync::atomic::AtomicU64;

    /// Times a database call gave up on a busy lock.
    pub static DB_BUSY: AtomicU64 = AtomicU64::new(0);
}
