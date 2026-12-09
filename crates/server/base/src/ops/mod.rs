//! Process-wide counters for places that have no handle on the server state.

pub mod metrics {
    use std::sync::atomic::AtomicU64;

    /// Times a database call gave up on a busy lock.
    pub static DB_BUSY: AtomicU64 = AtomicU64::new(0);

    /// Sockets cut because their outbound queue was full.
    pub static SLOW_CONSUMER_CUTS: AtomicU64 = AtomicU64::new(0);
}
