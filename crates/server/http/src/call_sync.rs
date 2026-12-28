//! The call sync watched and tried again. After each commit the media, the
//! guest sockets and the key group of a call follow what the store says.
//! [`GIVE_UP`] starts with the commit, before those reads, and does not depend
//! on the request that made it. When a read fails nothing is taken from
//! anyone, and the call is read again here, soon at first and then every few
//! seconds; reads that hang are tried once more on another connection. A call
//! the store still cannot speak for when the limit ends has its media cut:
//! someone on the stage or in a meeting, or a guest, who is no longer in the
//! call does not keep the media for longer than that after the commit. People
//! still in it come back with a new ticket.
//!
//! Not covered yet:
//! - A webinar attendee off the stage who loses the channel. Only the audience
//!   changes then, which is read for the key group and not for the media, so
//!   they keep receiving until the call's media is read for another change.
//! - A demotion whose commit hangs. Another connection may read the call and
//!   end the limit, but it reads who is in the call, not their rights: the
//!   person keeps sending until the reads that hang return.
//!
//! One task per call with a commit not read yet, which the reads that work
//! end: nothing runs for a call that was read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use parla_server_ext::{MediaServer, OrgContext};
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::state::AppState;
use crate::store::{EventRow, Storage, blocking, sql};

/// How long after a commit its call may stay unread before its media is cut:
/// within the minute.
pub(crate) const GIVE_UP: Duration = Duration::from_secs(45);
/// The waits before a failed read is done again, then [`LONGEST_WAIT`].
const WAITS: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];
/// Also how long the reads of a commit may take before the call is read on
/// another connection.
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// What a sync could not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Unread {
    /// Calls whose people, guests or stage are not known.
    pub(crate) calls: BTreeSet<String>,
    /// Which calls still live, after a conversation was deleted.
    pub(crate) live: bool,
}

impl Unread {
    pub(crate) fn and(mut self, other: Unread) -> Unread {
        self.calls.extend(other.calls);
        self.live |= other.live;
        self
    }
}

/// The calls the syncs after a commit are about.
pub(crate) fn touched(events: &[EventRow], audience: &[String]) -> Touched {
    let mut t = Touched::default();
    for e in events {
        match e.kind.as_str() {
            "call_started" | "call_updated" | "call_ended" => {
                let call = e.payload["call"].as_str().unwrap_or_default();
                t.whole.calls.insert(call.to_owned());
            }
            "conversation_deleted" => t.whole.live = true,
            _ => {}
        }
    }
    let part = audience.iter().filter(|c| !t.whole.calls.contains(*c));
    t.audience = part.cloned().collect();
    t
}

/// See [`touched`].
#[derive(Default)]
pub(crate) struct Touched {
    /// Read in full.
    whole: Unread,
    /// Webinars of which only the audience changed: their media is not read.
    audience: BTreeSet<String>,
}

/// One call, or `None` for which calls of the organisation still live.
type Key = (String, Option<String>);

/// The commits of one call that no read has followed yet.
struct Watched {
    /// By number, in the order they were made.
    commits: BTreeMap<u64, Commit>,
    /// Tells the task that the reads of a commit failed.
    failed: Arc<Notify>,
    task: AbortHandle,
}

struct Commit {
    made: Instant,
    /// Its reads failed; false while they run.
    failed: bool,
}

#[derive(Default)]
struct Watches {
    last: u64,
    calls: HashMap<Key, Watched>,
}

/// The calls being watched.
pub(crate) struct CallSync {
    app: OnceLock<Weak<AppState>>,
    watches: Mutex<Watches>,
    give_up: Mutex<Duration>,
}

impl Default for CallSync {
    fn default() -> Self {
        Self {
            app: OnceLock::new(),
            watches: Mutex::default(),
            give_up: Mutex::new(GIVE_UP),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The wait before failed read `n` (from 0) is done again.
fn wait(n: usize) -> Duration {
    WAITS.get(n).copied().unwrap_or(LONGEST_WAIT)
}

/// One commit whose calls are about to be read. Dropped before
/// [`read`](Self::read) it counts as a commit whose reads failed.
pub(crate) struct Watch {
    sync: Arc<CallSync>,
    org: String,
    n: u64,
    /// The calls not accounted for, and whether a read of each says all that
    /// a sync asks.
    calls: Vec<(Option<String>, bool)>,
}

impl Watch {
    /// The reads are done, but for `unread`.
    pub(crate) fn read(mut self, unread: &Unread) {
        for (call, whole) in std::mem::take(&mut self.calls) {
            let failed = match &call {
                Some(c) => unread.calls.contains(c),
                None => unread.live,
            };
            let key = (self.org.clone(), call);
            if failed {
                self.sync.failed(&key, self.n);
            } else {
                // These reads began after the commits before this one too.
                let from = if whole { 0 } else { self.n };
                self.sync.followed(&key, from..=self.n);
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for (call, _) in std::mem::take(&mut self.calls) {
            self.sync.failed(&(self.org.clone(), call), self.n);
        }
    }
}

impl CallSync {
    /// Wires the server in (once, when it starts).
    pub(crate) fn attach(&self, app: Weak<AppState>) {
        let _ = self.app.set(app);
    }

    fn app(&self) -> Option<Arc<AppState>> {
        self.app.get().and_then(Weak::upgrade)
    }

    pub(crate) fn set_give_up(&self, after: Duration) {
        *lock(&self.give_up) = after;
    }

    /// Calls being watched.
    pub(crate) fn pending(&self) -> usize {
        lock(&self.watches).calls.len()
    }

    /// Starts the limit of a commit that was just made. Called where the
    /// commit is made, before anything is read, so that neither a request
    /// that is dropped nor a store that hangs puts it off. `storage` is what
    /// the calls are read from again.
    pub(crate) fn watch(
        self: &Arc<Self>,
        org: &str,
        storage: &Arc<dyn Storage>,
        touched: Touched,
    ) -> Watch {
        let whole = touched.whole.calls.into_iter().map(|c| (Some(c), true));
        let part = touched.audience.into_iter().map(|c| (Some(c), false));
        let live = touched.whole.live.then_some((None, true));
        let calls: Vec<_> = whole.chain(part).chain(live).collect();
        let made = Instant::now();
        let mut w = lock(&self.watches);
        w.last += 1;
        let n = w.last;
        for (call, _) in &calls {
            let key = (org.to_owned(), call.clone());
            let watched = w.calls.entry(key.clone()).or_insert_with(|| {
                let failed = Arc::new(Notify::new());
                let task = run(self.clone(), key, storage.clone(), failed.clone());
                Watched {
                    commits: BTreeMap::new(),
                    failed,
                    task: tokio::spawn(task).abort_handle(),
                }
            });
            let commit = Commit {
                made,
                failed: false,
            };
            watched.commits.insert(n, commit);
        }
        drop(w);
        Watch {
            sync: self.clone(),
            org: org.to_owned(),
            n,
            calls,
        }
    }

    /// The reads of commit `n` failed. Nothing to do when a later read
    /// followed it already, or its limit ended.
    fn failed(&self, key: &Key, n: u64) {
        let mut w = lock(&self.watches);
        let Some(watched) = w.calls.get_mut(key) else {
            return;
        };
        let first = !watched.commits.values().any(|c| c.failed);
        if let Some(c) = watched.commits.get_mut(&n) {
            c.failed = true;
            if first {
                watched.failed.notify_one();
            }
        }
    }

    /// The commits `which` of the call are done with. The task ends with the
    /// last one.
    fn followed(&self, key: &Key, which: RangeInclusive<u64>) {
        let mut w = lock(&self.watches);
        let Some(watched) = w.calls.get_mut(key) else {
            return;
        };
        watched.commits.retain(|n, _| !which.contains(n));
        if watched.commits.is_empty()
            && let Some(done) = w.calls.remove(key)
        {
            done.task.abort();
        }
    }

    /// When the oldest commit of the call was made, and whether the reads of
    /// any failed; `None` when all were followed.
    fn oldest(&self, key: &Key) -> Option<(Instant, bool)> {
        let w = lock(&self.watches);
        let commits = &w.calls.get(key)?.commits;
        let made = commits.values().map(|c| c.made).min()?;
        Some((made, commits.values().any(|c| c.failed)))
    }

    /// The commits made until now.
    fn so_far(&self) -> RangeInclusive<u64> {
        0..=lock(&self.watches).last
    }
}

async fn run(sync: Arc<CallSync>, key: Key, storage: Arc<dyn Storage>, news: Arc<Notify>) {
    let mut n = 0;
    while let Some((made, failed)) = sync.oldest(&key) {
        let end = made + *lock(&sync.give_up);
        if Instant::now() >= end {
            let Some(st) = sync.app() else { return };
            // Before the cut: a commit made during it has its own limit.
            let cut = sync.so_far();
            give_up_on(&st, &key);
            sync.followed(&key, cut);
            n = 0;
            continue;
        }
        let pause = if failed { wait(n) } else { LONGEST_WAIT };
        tokio::select! {
            () = tokio::time::sleep_until(end.min(Instant::now() + pause)) => {}
            () = news.notified() => continue,
        }
        if Instant::now() >= end {
            continue;
        }
        n += usize::from(failed);
        let Some(st) = sync.app() else { return };
        let read = sync.so_far();
        // A read that hangs does not put the end off.
        let follow = follow(&st, &key, &storage, failed);
        if tokio::time::timeout_at(end, follow).await.unwrap_or(false) {
            sync.followed(&key, read);
            n = 0;
        }
    }
}

/// One more try. With `announce` the call is announced again once it is read:
/// the frames of a commit whose reads failed went out with what was known
/// before. One whose reads still run sends its frames after this.
async fn follow(
    st: &Arc<AppState>,
    (org, call): &Key,
    storage: &Arc<dyn Storage>,
    announce: bool,
) -> bool {
    let (o, id) = (org.clone(), call.clone());
    let (e2ee, guests, relay) = (st.e2ee.clone(), st.guests.clone(), st.features.relay());
    let read = blocking(storage, move |s| match id {
        Some(call) => {
            let group = e2ee.sync_call(&o, s, &call);
            let media = relay.is_none_or(|r| crate::media::sync_call(&r, &guests, &o, s, &call));
            group && media
        }
        None => {
            let groups = e2ee.sync_live(&o, s);
            let sockets = crate::media::sync_live(&guests, &o, s);
            groups && sockets
        }
    })
    .await;
    match (read, call, st.org_by_id(org)) {
        (true, Some(call), Some(ctx)) if announce => {
            let call = call.clone();
            st.commit_on(&ctx, storage.clone(), move |s| sql(s).touch_call(&call))
                .await
                .is_ok()
        }
        _ => read,
    }
}

/// The store did not answer in time: nobody keeps the media on a guess. The
/// key group stays as it is. A call whose stage could not be read takes no
/// key commit until a read works; one known to be a meeting still takes them,
/// from people the store says are in it: the routes ask with each request.
fn give_up_on(st: &AppState, (org, call): &Key) {
    match call {
        Some(call) => {
            if let Some(relay) = st.features.relay() {
                for user in relay.members(org, call) {
                    relay.cut_for_now(org, call, &user, None);
                }
            }
        }
        None => st.guests.retain_live(org, |_| false),
    }
}

impl AppState {
    /// Before a request uses the call group of `call`: reads who is in the
    /// call when that is not known, because the last read failed or there was
    /// none since the server started. Reads nothing otherwise.
    pub(crate) async fn settle_group(&self, org: &OrgContext<dyn Storage>, call: &str) {
        if self.e2ee.settled(&org.org_id, call) {
            return;
        }
        let (e2ee, o, id) = (self.e2ee.clone(), org.org_id.clone(), call.to_owned());
        if !blocking(&org.storage, move |s| e2ee.sync_call(&o, s, &id)).await {
            let call = Touched {
                whole: Unread {
                    calls: BTreeSet::from([call.to_owned()]),
                    live: false,
                },
                ..Touched::default()
            };
            // Dropped at once: this read failed already.
            drop(self.call_sync.watch(&org.org_id, &org.storage, call));
        }
    }

    /// Calls being read again (for tests).
    #[doc(hidden)]
    pub fn calls_read_again(&self) -> usize {
        self.call_sync.pending()
    }

    /// Another end for reading a call again (for tests).
    #[doc(hidden)]
    pub fn read_calls_again_for(&self, limit: Duration) {
        self.call_sync.set_give_up(limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{OpenOptions, SqliteStorage};

    fn call(name: &str) -> Touched {
        Touched {
            whole: Unread {
                calls: BTreeSet::from([name.to_owned()]),
                live: false,
            },
            ..Touched::default()
        }
    }

    fn audience(name: &str) -> Touched {
        Touched {
            audience: BTreeSet::from([name.to_owned()]),
            ..Touched::default()
        }
    }

    fn unread(name: &str) -> Unread {
        call(name).whole
    }

    fn storage() -> (tempfile::TempDir, Arc<dyn Storage>) {
        let dir = tempfile::tempdir().unwrap();
        let s = SqliteStorage::open(dir.path().join("org.db"), OpenOptions::default()).unwrap();
        (dir, Arc::new(s))
    }

    #[test]
    fn the_waits_grow_and_are_few_until_the_limit() {
        let (mut spent, mut tries) = (Duration::ZERO, 0);
        while spent < GIVE_UP {
            assert!(wait(tries) <= wait(tries + 1));
            spent += wait(tries);
            tries += 1;
        }
        assert_eq!(wait(tries), LONGEST_WAIT);
        assert!(tries < 20, "{tries}");
        assert!(GIVE_UP < Duration::from_secs(60));
    }

    #[tokio::test]
    async fn the_limit_starts_with_the_oldest_commit_not_read() {
        let (_dir, store) = storage();
        let s = Arc::new(CallSync::default());
        let key: Key = ("org".into(), Some("c".into()));
        let first = s.watch("org", &store, call("c"));
        let (made, failed) = s.oldest(&key).expect("watched before the reads");
        assert!(!failed);
        let second = s.watch("org", &store, call("c"));
        second.read(&unread("c"));
        assert_eq!(s.oldest(&key), Some((made, true)), "the end was put off");
        // A sync of the audience does not read the media.
        s.watch("org", &store, audience("c"))
            .read(&Unread::default());
        assert_eq!(s.oldest(&key), Some((made, true)));
        s.watch("org", &store, call("c")).read(&Unread::default());
        assert_eq!(s.pending(), 0, "a later read follows every commit before");
        first.read(&unread("c"));
        assert_eq!(s.pending(), 0);
    }

    #[tokio::test]
    async fn a_read_says_nothing_about_a_later_commit() {
        let (_dir, store) = storage();
        let s = Arc::new(CallSync::default());
        let key: Key = ("org".into(), Some("c".into()));
        let first = s.watch("org", &store, call("c"));
        let _second = s.watch("org", &store, call("c"));
        first.read(&Unread::default());
        assert!(s.oldest(&key).is_some());
    }

    #[tokio::test]
    async fn a_commit_nobody_accounts_for_counts_as_failed() {
        let (_dir, store) = storage();
        let s = Arc::new(CallSync::default());
        drop(s.watch("org", &store, call("c")));
        let key: Key = ("org".into(), Some("c".into()));
        assert!(s.oldest(&key).is_some_and(|(_, failed)| failed));
    }
}
