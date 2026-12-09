//! Time and id generation.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Source of "now" in microseconds since the Unix epoch. Tests replace it to
/// freeze time or step it backwards; the write path must stay correct either
/// way (`ts = max(now, last_ts + 1)`).
pub trait Clock: Send + Sync + 'static {
    fn now_us(&self) -> u64;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_us(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(0)
    }
}

/// A clock the test sets by hand.
#[derive(Debug, Default)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new(now_us: u64) -> Self {
        Self(AtomicU64::new(now_us))
    }
    pub fn set(&self, now_us: u64) {
        self.0.store(now_us, Ordering::SeqCst);
    }
    pub fn advance(&self, by_us: u64) {
        self.0.fetch_add(by_us, Ordering::SeqCst);
    }
    /// Steps back (saturating at zero).
    pub fn step_back(&self, by_us: u64) {
        let _ = self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
            Some(v.saturating_sub(by_us))
        });
    }
}

impl ManualClock {
    pub fn now_us(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl Clock for ManualClock {
    fn now_us(&self) -> u64 {
        ManualClock::now_us(self)
    }
}

/// Id type prefixes (P§6.2; the reference server uses prefix plus UUIDv7).
pub mod prefix {
    pub const ORG: &str = "o_";
    pub const USER: &str = "u_";
    pub const WORKSPACE: &str = "w_";
    pub const CONVERSATION: &str = "c_";
    pub const MESSAGE: &str = "m_";
    pub const FILE: &str = "f_";
    pub const DEVICE: &str = "dev_";
    pub const GROUP: &str = "g_";
    pub const EPOCH: &str = "e_";
}

/// A new id: type prefix plus a UUIDv7 in 32 hex digits (time ordered).
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", uuid::Uuid::now_v7().simple())
}
