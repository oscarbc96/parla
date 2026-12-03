//! Retries of a write with the same `idempotency_key` return the first
//! result without a second prompt or send: per client name (without its
//! version, so an upgrade keeps its keys), the last 64 keys for 10 minutes. A
//! key is claimed before the user is asked, so a concurrent retry waits for
//! the first call and then replays its result. Keys outlive the connection
//! but not the app: they live in memory only. The app's ledger forgets an old
//! settled key after ten minutes once it holds over 256 (and beyond 1024 at
//! once), so a key is not remembered forever. Only a successful result is
//! stored here; what happens to a send that is queued, failed or discarded is
//! the app backend's ledger (`SendRequest`), which answers a replay itself.
//! A result is stored with a fingerprint of its request: a key reused for a
//! different request is refused, never answered with the first result.

use std::{
    collections::{HashMap, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

pub const MAX_KEYS: usize = 64;
/// Distinct client names kept at once.
pub const MAX_CLIENTS: usize = 64;
pub const TTL: Duration = Duration::from_secs(10 * 60);
pub const MAX_KEY_LEN: usize = 64;

/// What a request asked for, so a reused key is told apart from a retry.
/// Only compared within this process, so the hasher need not be stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint(u64);

impl Fingerprint {
    pub fn of(request: &impl Hash) -> Fingerprint {
        let mut h = DefaultHasher::new();
        request.hash(&mut h);
        Fingerprint(h.finish())
    }
}

/// What a held key says about a request.
#[derive(Debug, PartialEq)]
pub enum Replay {
    /// Nothing stored (or it expired): do the write.
    Fresh,
    /// The same request already ran: this is its result.
    Stored(Value),
    /// The key holds the result of a different request.
    Mismatch,
}

type Stored = Option<(Instant, Fingerprint, Value)>;

/// One key's claim: empty until the first call stores its result.
#[derive(Default)]
pub struct Slot(Arc<AsyncMutex<Stored>>);

/// Exclusive use of a key until dropped.
pub struct Held(OwnedMutexGuard<Stored>);

impl Slot {
    /// Waits for any call already working on this key.
    pub async fn acquire(&self) -> Held {
        Held(self.0.clone().lock_owned().await)
    }

    fn is_idle(&self, now: Instant) -> bool {
        Arc::strong_count(&self.0) == 1
            && self.0.try_lock().is_ok_and(|s| {
                s.as_ref()
                    .is_none_or(|(at, ..)| now.saturating_duration_since(*at) >= TTL)
            })
    }
}

impl Held {
    /// The result stored less than [`TTL`] ago, when it answers `request`.
    pub fn replay(&self, request: Fingerprint, now: Instant) -> Replay {
        match self.0.as_ref() {
            Some((at, _, _)) if now.saturating_duration_since(*at) >= TTL => Replay::Fresh,
            Some((_, stored, v)) if *stored == request => Replay::Stored(v.clone()),
            Some(_) => Replay::Mismatch,
            None => Replay::Fresh,
        }
    }

    pub fn store(&mut self, request: Fingerprint, result: Value, now: Instant) {
        *self.0 = Some((now, request, result));
    }
}

struct Entry {
    key: String,
    slot: Arc<Slot>,
}

#[derive(Default)]
pub struct Idempotency {
    clients: Mutex<HashMap<String, VecDeque<Entry>>>,
}

impl Idempotency {
    /// The slot for `key` of the client called `client`, created when new.
    pub fn slot(&self, client: &str, key: &str, now: Instant) -> Arc<Slot> {
        let mut map = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, q| {
            q.retain(|e| Arc::strong_count(&e.slot) > 1 || !e.slot.is_idle(now));
            !q.is_empty()
        });
        if !map.contains_key(client) && map.len() >= MAX_CLIENTS {
            // Any victim will do: the keys only guard retries.
            if let Some(victim) = map.keys().next().cloned() {
                map.remove(&victim);
            }
        }
        let q = map.entry(client.to_string()).or_default();
        if let Some(e) = q.iter().find(|e| e.key == key) {
            return e.slot.clone();
        }
        let slot = Arc::new(Slot::default());
        q.push_back(Entry {
            key: key.to_string(),
            slot: slot.clone(),
        });
        while q.len() > MAX_KEYS {
            q.pop_front();
        }
        slot
    }
}
