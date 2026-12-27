//! Failure throttling with exponential backoff. The counters live in the
//! organisation's database (table `auth_throttle`), so they
//! survive a restart. The table is bounded: past `cap` rows, forgotten and
//! then oldest rows are dropped, and the hourly housekeeping job removes rows
//! that no longer matter. When the counters cannot be written (disk full, a
//! read-only database) an attempt is not let through: [`Denied::Unavailable`]
//! makes the caller answer `503` with `Retry-After`, so guesses never become
//! unlimited.

use parla_server_ext::{ActionRecord, NewAction};

use crate::store::{Storage, ThrottleHold, ThrottleLimits, sql};

#[derive(Clone, Debug)]
pub struct ThrottleConfig {
    /// Failures per account before the backoff starts.
    pub free_account: u32,
    /// Failures per address before the backoff starts.
    pub free_address: u32,
    /// First delay, seconds; each further failure doubles it.
    pub base_s: u64,
    pub max_s: u64,
    /// Rows kept.
    pub cap: usize,
}

impl Default for ThrottleConfig {
    fn default() -> Self {
        Self {
            free_account: 5,
            free_address: 30,
            base_s: 2,
            max_s: 900,
            cap: 10_000,
        }
    }
}

/// Why an attempt may not go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    /// Locked out for this many seconds.
    Locked(u64),
    /// The counters could not be read or written: no attempt without them.
    Unavailable,
}

#[derive(Clone)]
pub struct Throttle {
    cfg: ThrottleConfig,
}

impl Throttle {
    pub fn new(cfg: ThrottleConfig) -> Self {
        Self { cfg }
    }

    pub fn config(&self) -> &ThrottleConfig {
        &self.cfg
    }

    fn limits(&self) -> ThrottleLimits {
        ThrottleLimits {
            base_s: self.cfg.base_s,
            max_s: self.cfg.max_s,
            cap: self.cfg.cap,
        }
    }

    /// Rows held.
    pub fn len(&self, s: &dyn Storage) -> usize {
        sql(s).throttle_len().unwrap_or(0)
    }

    pub fn is_empty(&self, s: &dyn Storage) -> bool {
        self.len(s) == 0
    }

    /// `Err(seconds)` while `key` is locked out.
    pub fn check(&self, s: &dyn Storage, key: &str, now: u64) -> Result<(), u64> {
        match sql(s).throttle_check(key, now) {
            Ok(Some(secs)) => Err(secs),
            _ => Ok(()),
        }
    }

    /// Checks every `(key, free)` and, when none is locked, charges an attempt
    /// to each, in one step: concurrent attempts cannot all pass a check made
    /// before any of them has failed. The caller reports a failure with
    /// [`fail`](Self::fail) (which then costs nothing more) or a success with
    /// [`settle`](Self::settle); an unreported attempt stops counting after
    /// two minutes. `Err(Locked(seconds))` is the longest lock-out; a storage
    /// error is `Err(Unavailable)`, never a pass. `Ok` holds what a success
    /// settles, and the records the attempt committed (what was refused before
    /// it), for the observers.
    pub fn reserve(
        &self,
        s: &dyn Storage,
        keys: &[(&str, u32)],
        now: u64,
    ) -> Result<(Vec<ThrottleHold>, Vec<ActionRecord>), Denied> {
        let keys: Vec<(String, u32)> = keys.iter().map(|(k, f)| ((*k).to_owned(), *f)).collect();
        match sql(s).throttle_reserve(&self.limits(), &keys, now) {
            Ok(c) => match c.value {
                Err(secs) => Err(Denied::Locked(secs)),
                Ok(held) => Ok((held, c.actions)),
            },
            Err(_) => Err(Denied::Unavailable),
        }
    }

    /// Ends a reserved attempt that succeeded: the keys it `held` are as they
    /// were before it, failures included, and those in `clear` are forgotten.
    pub fn settle(&self, s: &dyn Storage, held: &[ThrottleHold], clear: &[String], now: u64) {
        let _ = sql(s).throttle_settle(held, clear, now);
    }

    /// Ties the failure a request's attempt `hold` became to `id`, the hash of
    /// the secret it sent out (see [`take_back`](Self::take_back)).
    pub fn keep_failure(
        &self,
        s: &dyn Storage,
        id: &str,
        hold: &ThrottleHold,
        now: u64,
        expires: u64,
    ) {
        let _ = sql(s).throttle_keep_failure(id, hold, now, expires);
    }

    /// Ties a reserved attempt to `id` in the same way.
    pub fn keep_attempt(
        &self,
        s: &dyn Storage,
        id: &str,
        hold: &ThrottleHold,
        now: u64,
        expires: u64,
    ) {
        let _ = sql(s).throttle_keep_attempt(id, hold, now, expires);
    }

    /// The secret `id` is the hash of was used: what its own request counted
    /// is taken back, once.
    pub fn take_back(&self, s: &dyn Storage, id: &str, now: u64) {
        let _ = sql(s).throttle_take_back(id, now);
    }

    /// [`fail`](Self::fail) for several keys in one transaction, with the
    /// record of the failure. Answers what was committed, for the observers.
    pub fn fail_many(
        &self,
        s: &dyn Storage,
        keys: &[(String, u32)],
        now: u64,
        record: Option<NewAction>,
    ) -> Vec<ActionRecord> {
        sql(s)
            .throttle_fail_many(&self.limits(), keys, now, record)
            .map(|c| c.actions)
            .unwrap_or_default()
    }

    /// [`succeed`](Self::succeed) for several keys in one transaction.
    pub fn succeed_many(&self, s: &dyn Storage, keys: &[String]) {
        let _ = sql(s).throttle_succeed_many(keys);
    }

    /// Failures held against `key` right now.
    pub fn fails(&self, s: &dyn Storage, key: &str) -> u32 {
        sql(s).throttle_fails(key).unwrap_or(0)
    }

    /// Records a failure; after `free` of them the delay starts and doubles.
    pub fn fail(&self, s: &dyn Storage, key: &str, now: u64, free: u32) {
        let _ = sql(s).throttle_fail(&self.limits(), key, now, free);
    }

    /// Forgets a key after a success.
    pub fn succeed(&self, s: &dyn Storage, key: &str) {
        let _ = sql(s).throttle_succeed(key);
    }
}
