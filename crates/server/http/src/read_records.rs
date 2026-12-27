//! Records of data leaving the server (file downloads, exports, CSV downloads,
//! API-token use). They are written outside the request: a bounded queue, one
//! writer thread, one transaction per organisation and batch. A crash loses at
//! most the queue and the batch being written ([`MAX_LOST`]).
//!
//! Observers are shown the records from a second thread, so one that stalls
//! holds up neither requests nor the log.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use parla_server_ext::{ActionRecord, Actor, EventObserver, NewAction, OrgResolver, Outcome};

use crate::config::ActionsConfig;
use crate::ops::Ops;
use crate::store::{Clock, Storage, only_ids, sql};

/// Records waiting to be written; more are dropped.
const QUEUE: usize = 1024;
/// Records written per batch.
const BATCH: usize = 256;
/// Most records a crash can lose.
pub const MAX_LOST: usize = QUEUE + BATCH;
/// How long the writer waits for more records before it writes.
const LINGER: Duration = Duration::from_millis(100);
/// Range requests for one file, from one person and address, are one download
/// within this time.
const RANGE_WINDOW_US: u64 = 60_000_000;
/// Least time between two "queue is full" warnings.
const WARN_EVERY: Duration = Duration::from_secs(60);
/// Most keys remembered to fold repeats. When full, the expired ones go, then
/// all of them: that repeats a record, it never loses one.
const SEEN: usize = 4096;

type Observers = Vec<Arc<dyn EventObserver>>;

/// Actor, workspace, file, address and outcome.
type RangeKey = (String, Option<String>, String, Option<IpAddr>, u8);

/// `action` with each odd id as `unknown`, when it then validates. Nothing
/// else reaches a repeat map or the queue, so both are bounded in bytes.
fn admit(action: NewAction) -> Option<NewAction> {
    let action = only_ids(action);
    action.validate().is_ok().then_some(action)
}

struct Seen<K>(Mutex<HashMap<K, u64>>);

impl<K: Hash + Eq> Seen<K> {
    fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    /// Notes `key` at `now`; `true` when it was not noted within `window`.
    fn first(&self, key: K, now: u64, window: u64) -> bool {
        let mut seen = lock(&self.0);
        let fresh = |at: u64| now.saturating_sub(at) < window;
        if seen.get(&key).is_some_and(|at| fresh(*at)) {
            return false;
        }
        if seen.len() >= SEEN {
            seen.retain(|_, at| fresh(*at));
            if seen.len() >= SEEN {
                seen.clear();
            }
        }
        seen.insert(key, now);
        true
    }

    /// The record `key` stood for was dropped: the next one is the first.
    fn forget(&self, key: &K) {
        lock(&self.0).remove(key);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(String, NewAction)>,
    writing: bool,
    /// Someone waits for the queue to empty: do not linger.
    flushing: bool,
    closed: bool,
    /// When the queue was last reported full.
    warned: Option<Instant>,
    /// A record was queued since that warning.
    recovered: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    /// The writer waits here for work.
    work: Condvar,
    /// [`ReadLog::flush`] waits here.
    idle: Condvar,
}

/// The read records of one server.
pub struct ReadLog {
    shared: Arc<Shared>,
    pub(crate) cfg: ActionsConfig,
    clock: Arc<dyn Clock>,
    ops: Arc<Ops>,
    ranges: Seen<RangeKey>,
    tokens: Seen<(String, Option<IpAddr>)>,
}

impl ReadLog {
    pub(crate) fn new(
        cfg: ActionsConfig,
        clock: Arc<dyn Clock>,
        ops: Arc<Ops>,
        resolver: Arc<dyn OrgResolver<dyn Storage>>,
        observers: &Arc<Observers>,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let hints = hints(Arc::downgrade(observers));
        let (s, o) = (shared.clone(), ops.clone());
        let spawned = std::thread::Builder::new()
            .name("read-records".into())
            .spawn(move || write_loop(&s, &o, &*resolver, hints.as_ref()));
        if let Err(e) = spawned {
            ops.log.warn(&format!("read records are off: {e}"), &[]);
            lock(&shared.queue).closed = true;
        }
        Self {
            shared,
            cfg,
            clock,
            ops,
            ranges: Seen::new(),
            tokens: Seen::new(),
        }
    }

    /// Queues a record of organisation `org`; never waits for storage. `false`
    /// when it was dropped.
    pub(crate) fn push(&self, org: &str, action: NewAction) -> bool {
        let Some(action) = admit(action) else {
            return false;
        };
        let mut q = lock(&self.shared.queue);
        if q.closed || q.waiting.len() >= QUEUE {
            let warn = q
                .warned
                .is_none_or(|at| q.recovered && at.elapsed() >= WARN_EVERY);
            if warn {
                q.warned = Some(Instant::now());
                q.recovered = false;
            }
            drop(q);
            if warn {
                self.ops
                    .log
                    .warn("the read record queue is full: records are dropped", &[]);
            }
            return false;
        }
        q.recovered = true;
        q.waiting.push_back((org.to_owned(), action));
        self.shared.work.notify_one();
        true
    }

    /// Records that a file's content was served (or refused). `range` folds the
    /// requests of one download into one record.
    pub(crate) fn file(&self, org: &str, action: NewAction, range: bool) {
        if !self.cfg.file_downloads {
            return;
        }
        let Some(action) = admit(action) else {
            return;
        };
        let actor = match &action.actor {
            Actor::User(id) | Actor::App(id) => id.clone(),
            _ => action.ids.get("via").cloned().unwrap_or_default(),
        };
        let key = (
            actor,
            action.workspace.clone(),
            action.target.id.clone(),
            action.source_ip,
            action.outcome as u8,
        );
        let new = self
            .ranges
            .first(key.clone(), self.clock.now_us(), RANGE_WINDOW_US);
        // A request for the whole file is always a download of its own, and
        // every failure is recorded.
        let folds = match action.outcome {
            // Files with odd ids share `unknown`, so they are not folded.
            Outcome::Ok => range && action.target.id != "unknown",
            Outcome::Denied => true,
            _ => false,
        };
        if folds && !new {
            return;
        }
        if !self.push(org, action) && new {
            self.ranges.forget(&key);
        }
    }

    /// Records that the API token `token` of `user` was used from `ip`, at most
    /// once per interval.
    pub(crate) fn token_used(&self, org: &str, user: &str, token: &str, ip: Option<IpAddr>) {
        if !self.cfg.token_use {
            return;
        }
        let window = self
            .cfg
            .token_use_interval_seconds
            .saturating_mul(1_000_000);
        let mut a = NewAction::new("token.used", Actor::User(user.to_owned()), "token", token);
        a.source_ip = ip;
        a.device = Some(token.to_owned());
        let Some(a) = admit(a) else {
            return;
        };
        let key = (token.to_owned(), ip);
        if self.tokens.first(key.clone(), self.clock.now_us(), window) && !self.push(org, a) {
            self.tokens.forget(&key);
        }
    }

    /// Records a CSV download.
    pub(crate) fn csv(&self, org: &str, action: NewAction) {
        if self.cfg.csv_downloads {
            self.push(org, action);
        }
    }

    /// Records an export's download.
    pub(crate) fn export(&self, org: &str, action: NewAction) {
        if self.cfg.exports {
            self.push(org, action);
        }
    }

    /// Waits until everything queued is written, or `timeout`. Blocks.
    pub(crate) fn flush(&self, timeout: Duration) {
        let end = Instant::now() + timeout;
        let mut q = lock(&self.shared.queue);
        while !q.closed && (q.writing || !q.waiting.is_empty()) {
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                break;
            };
            q.flushing = true;
            self.shared.work.notify_one();
            q = self
                .shared
                .idle
                .wait_timeout(q, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for ReadLog {
    fn drop(&mut self) {
        lock(&self.shared.queue).closed = true;
        self.shared.work.notify_one();
    }
}

/// The thread that shows written records to the observers. A record it has no
/// room for is not shown: the log holds it.
fn hints(observers: Weak<Observers>) -> Option<SyncSender<Vec<ActionRecord>>> {
    let (tx, rx) = sync_channel::<Vec<ActionRecord>>(QUEUE / BATCH * 2);
    std::thread::Builder::new()
        .name("read-record-hints".into())
        .spawn(move || {
            while let Ok(records) = rx.recv() {
                let Some(observers) = observers.upgrade() else {
                    break;
                };
                crate::actions::deliver(&observers, &records);
            }
        })
        .ok()
        .map(|_| tx)
}

fn write_loop(
    shared: &Shared,
    ops: &Ops,
    resolver: &dyn OrgResolver<dyn Storage>,
    hints: Option<&SyncSender<Vec<ActionRecord>>>,
) {
    loop {
        let batch: Vec<(String, NewAction)> = {
            let mut q = lock(&shared.queue);
            while q.waiting.is_empty() {
                q.flushing = false;
                shared.idle.notify_all();
                if q.closed {
                    return;
                }
                q = shared.work.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
            let end = Instant::now() + LINGER;
            while q.waiting.len() < BATCH && !q.closed && !q.flushing {
                let Some(left) = end.checked_duration_since(Instant::now()) else {
                    break;
                };
                q = shared
                    .work
                    .wait_timeout(q, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            q.writing = true;
            let n = q.waiting.len().min(BATCH);
            q.waiting.drain(..n).collect()
        };
        let mut orgs: BTreeMap<String, Vec<NewAction>> = BTreeMap::new();
        for (org, action) in batch {
            orgs.entry(org).or_default().push(action);
        }
        for (org, actions) in orgs {
            let Some(ctx) = resolver.resolve_id(&org) else {
                continue;
            };
            let written = sql(&*ctx.storage).write(|t| {
                for a in actions {
                    t.record_read(a)?;
                }
                Ok(())
            });
            match written {
                Ok(c) => {
                    if let Some(h) = hints {
                        let _ = h.try_send(c.actions);
                    }
                }
                Err(e) => ops
                    .log
                    .warn(&format!("read records were not written: {e}"), &[]),
            }
        }
        lock(&shared.queue).writing = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoOrgs;

    impl OrgResolver<dyn Storage> for NoOrgs {
        fn resolve(
            &self,
            _: Option<&str>,
            _: &str,
        ) -> Option<parla_server_ext::OrgContext<dyn Storage>> {
            None
        }
    }

    #[test]
    fn a_record_that_does_not_validate_is_not_remembered() {
        let log = ReadLog::new(
            ActionsConfig::default(),
            Arc::new(crate::store::SystemClock),
            Arc::new(Ops::new(&crate::ops::OpsConfig::default())),
            Arc::new(NoOrgs),
            &Arc::new(Vec::new()),
        );
        let id = "x ".repeat(40_000);
        let a = NewAction::new("file.downloaded", Actor::System, "file", &id);
        log.file("o", a, false);
        assert!(lock(&log.ranges.0).keys().all(|k| k.2.len() < 64));
    }

    /// A resolver that holds the writer until the test lets it go.
    struct Held(Mutex<std::sync::mpsc::Receiver<()>>, SyncSender<()>);

    impl OrgResolver<dyn Storage> for Held {
        fn resolve(
            &self,
            _: Option<&str>,
            _: &str,
        ) -> Option<parla_server_ext::OrgContext<dyn Storage>> {
            let _ = self.1.send(());
            let _ = lock(&self.0).recv();
            None
        }
    }

    #[test]
    fn a_dropped_record_does_not_count_as_recorded() {
        let (release, held) = std::sync::mpsc::channel();
        let (entered, writing) = sync_channel(QUEUE);
        let log = ReadLog::new(
            ActionsConfig::default(),
            Arc::new(crate::store::SystemClock),
            Arc::new(Ops::new(&crate::ops::OpsConfig::default())),
            Arc::new(Held(Mutex::new(held), entered)),
            &Arc::new(Vec::new()),
        );
        let file = |id: &str| NewAction::new("file.downloaded", Actor::System, "file", id);
        log.push("o", file("f"));
        writing.recv().unwrap();
        for _ in 0..QUEUE {
            log.push("o", file("f"));
        }
        log.file("o", file("g"), true);
        log.token_used("o", "u", "t", None);
        assert!(lock(&log.ranges.0).is_empty());
        assert!(lock(&log.tokens.0).is_empty());
        drop(release);
    }
}
