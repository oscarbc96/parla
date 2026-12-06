//! Rate limiting for the whole API: token buckets per credential
//! and per address, one tier per route class. Memory is bounded (a capped map
//! that evicts idle buckets first) and nothing runs on a timer: a bucket's
//! refill is worked out from the clock when the next request arrives.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::sync::{Mutex, MutexGuard};

use axum::http::Method;

const SEC: u64 = 1_000_000;

/// One bucket's size and refill rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tier {
    /// Requests allowed in a burst (the bucket's size).
    pub burst: u32,
    /// Requests added back per second.
    pub per_s: f64,
}

impl Tier {
    pub const fn new(burst: u32, per_s: f64) -> Self {
        Self { burst, per_s }
    }

    fn scaled(self, factor: u32) -> Self {
        Self {
            burst: self.burst.saturating_mul(factor.max(1)),
            per_s: self.per_s * f64::from(factor.max(1)),
        }
    }
}

/// The route classes of the API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    Read,
    Write,
    Upload,
    Search,
    Auth,
    Webhook,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Upload => "upload",
            Self::Search => "search",
            Self::Auth => "auth",
            Self::Webhook => "webhook",
        }
    }
}

/// Limits per route class. A token's bucket uses the tier; an address's
/// bucket uses the tier times `address_factor` (many people may share one
/// address).
#[derive(Clone, Debug)]
pub struct RateLimits {
    pub enabled: bool,
    pub address_factor: u32,
    /// Buckets kept; the oldest idle ones go first.
    pub cap: usize,
    pub read: Tier,
    pub write: Tier,
    pub upload: Tier,
    pub search: Tier,
    pub auth: Tier,
    /// Per webhook.
    pub webhook: Tier,
    /// Frames a client may send on one event socket.
    pub socket: Tier,
    /// Mail posted through one forwarding address.
    pub inbound_mail: Tier,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self {
            enabled: true,
            address_factor: 10,
            cap: 50_000,
            read: Tier::new(1_000, 200.0),
            write: Tier::new(600, 100.0),
            upload: Tier::new(300, 50.0),
            search: Tier::new(300, 50.0),
            auth: Tier::new(300, 30.0),
            webhook: Tier::new(120, 20.0),
            socket: Tier::new(200, 50.0),
            inbound_mail: Tier::new(20, 0.1),
        }
    }
}

impl RateLimits {
    pub fn tier(&self, c: Class) -> Tier {
        match c {
            Class::Read => self.read,
            Class::Write => self.write,
            Class::Upload => self.upload,
            Class::Search => self.search,
            Class::Auth => self.auth,
            Class::Webhook => self.webhook,
        }
    }
}

/// A request was over its limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limited {
    pub class: Class,
    /// Whole seconds until a request would pass (at least 1).
    pub retry_after_s: u64,
}

struct Bucket {
    tokens: f64,
    last: u64,
    burst: f64,
    per_s: f64,
}

impl Bucket {
    fn refill(&mut self, now: u64) {
        let dt = now.saturating_sub(self.last) as f64 / SEC as f64;
        self.tokens = (self.tokens + dt * self.per_s).min(self.burst);
        self.last = self.last.max(now);
    }

    /// Takes one token; otherwise the seconds to wait.
    fn take(&mut self, now: u64) -> Result<(), u64> {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else if self.per_s <= 0.0 {
            Err(3600)
        } else {
            Err((((1.0 - self.tokens) / self.per_s).ceil() as u64).max(1))
        }
    }

    fn idle(&self, now: u64) -> bool {
        let dt = now.saturating_sub(self.last) as f64 / SEC as f64;
        self.tokens + dt * self.per_s >= self.burst
    }
}

/// The limiter shared by every request.
pub struct RateLimiter {
    cfg: RateLimits,
    prefix: String,
    seed: RandomState,
    map: Mutex<HashMap<u64, Bucket>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl RateLimiter {
    /// `prefix` is the URL path prefix the API is mounted under.
    pub fn new(cfg: RateLimits, prefix: &str) -> Self {
        Self {
            cfg,
            prefix: prefix.to_owned(),
            seed: RandomState::new(),
            map: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &RateLimits {
        &self.cfg
    }

    /// Buckets held now.
    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The map key of a credential or address: a seeded hash, so the secret
    /// itself is never kept.
    pub fn key(&self, kind: &str, class: Class, subject: &str) -> u64 {
        let mut h = self.seed.build_hasher();
        kind.hash(&mut h);
        class.hash(&mut h);
        subject.hash(&mut h);
        h.finish()
    }

    /// Takes one token from the bucket `key` of `tier` at `now`.
    pub fn take(&self, key: u64, class: Class, tier: Tier, now: u64) -> Result<(), Limited> {
        let mut map = lock(&self.map);
        if !map.contains_key(&key) && map.len() >= self.cfg.cap.max(1) {
            evict(&mut map, now, self.cfg.cap.max(1));
        }
        let b = map.entry(key).or_insert_with(|| Bucket {
            tokens: f64::from(tier.burst),
            last: now,
            burst: f64::from(tier.burst),
            per_s: tier.per_s,
        });
        b.take(now).map_err(|retry_after_s| Limited {
            class,
            retry_after_s,
        })
    }

    /// Whether the bucket `key` would pass a request at `now`, without
    /// taking from it (a bucket not made yet passes).
    pub fn peek(&self, key: u64, class: Class, now: u64) -> Result<(), Limited> {
        let mut map = lock(&self.map);
        let Some(b) = map.get_mut(&key) else {
            return Ok(());
        };
        b.refill(now);
        if b.tokens >= 1.0 {
            return Ok(());
        }
        let retry_after_s = if b.per_s <= 0.0 {
            3600
        } else {
            (((1.0 - b.tokens) / b.per_s).ceil() as u64).max(1)
        };
        Err(Limited {
            class,
            retry_after_s,
        })
    }

    /// Checks a request: its credential's bucket (when it has one) and its
    /// address's bucket. A webhook post is limited per webhook instead.
    pub fn check(
        &self,
        class: Class,
        org: &str,
        credential: Option<&str>,
        address: &str,
        hook: Option<&str>,
        now: u64,
    ) -> Result<(), Limited> {
        if !self.cfg.enabled {
            return Ok(());
        }
        let tier = self.cfg.tier(class);
        if let Some(h) = hook {
            let k = self.key("hook", class, &format!("{org}\u{0}{h}"));
            self.take(k, class, self.cfg.webhook, now)?;
        }
        let atier = if class == Class::Webhook {
            self.cfg.write.scaled(self.cfg.address_factor)
        } else {
            tier.scaled(self.cfg.address_factor)
        };
        let aclass = if class == Class::Webhook {
            Class::Write
        } else {
            class
        };
        // The address first: a credential bucket (a random token costs one)
        // is only created for an address still within its own limit, so one
        // address cannot churn the table with made-up tokens. Buckets are
        // per organisation.
        let k = self.key("addr", aclass, &format!("{org}\u{0}{address}"));
        self.take(k, class, atier, now)?;
        if let Some(c) = credential {
            let k = self.key("token", class, &format!("{org}\u{0}{c}"));
            self.take(k, class, tier, now)?;
        }
        Ok(())
    }

    /// The route class of a request.
    pub fn classify(&self, method: &Method, path: &str) -> Class {
        let p = path.strip_prefix(self.prefix.as_str()).unwrap_or(path);
        let read = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
        if p.starts_with("/v1/hooks/") {
            return Class::Webhook;
        }
        if !p.starts_with("/v1/") {
            return if p.starts_with("/.well-known") {
                Class::Read
            } else {
                Class::Auth
            };
        }
        if p.contains("/search/") {
            Class::Search
        } else if !read && (p.contains("/files/") || p.ends_with("/files")) {
            Class::Upload
        } else if read {
            Class::Read
        } else {
            Class::Write
        }
    }
}

/// Makes room: idle buckets first, then the least recently used eighth.
fn evict(map: &mut HashMap<u64, Bucket>, now: u64, cap: usize) {
    map.retain(|_, b| !b.idle(now));
    if map.len() < cap {
        return;
    }
    let mut by_age: Vec<(u64, u64)> = map.iter().map(|(k, b)| (b.last, *k)).collect();
    by_age.sort_unstable();
    let drop = map.len() - cap + (cap / 8).max(1);
    for (_, k) in by_age.into_iter().take(drop) {
        map.remove(&k);
    }
}

/// A bucket owned by one event socket: no map, no sharing.
pub struct LocalBucket {
    b: Bucket,
}

impl LocalBucket {
    pub fn new(tier: Tier, now: u64) -> Self {
        Self {
            b: Bucket {
                tokens: f64::from(tier.burst),
                last: now,
                burst: f64::from(tier.burst),
                per_s: tier.per_s,
            },
        }
    }

    /// True while the socket is within its limit.
    pub fn take(&mut self, now: u64) -> bool {
        self.b.take(now).is_ok()
    }
}
