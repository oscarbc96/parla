//! The call sync tried again. After each commit the media, the guest sockets
//! and the key group of a call follow what the store says. When one of those
//! reads fails nothing is taken from anyone, and the call is read again here,
//! soon at first and then every few seconds, for at most [`GIVE_UP`]. A call
//! the store still cannot speak for then has its media cut: no one removed
//! from it keeps the media for longer than that. People still in it come back
//! with a new ticket.
//!
//! Nothing runs without a failure: one task per call that has one, which ends
//! with the first read that works.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use parla_server_ext::{MediaServer, OrgContext};
use tokio::time::Instant;

use crate::state::AppState;
use crate::store::{Storage, blocking, sql};

/// How long a call is read again before its media is cut: with the longest
/// wait and a slow read, within the minute.
pub(crate) const GIVE_UP: Duration = Duration::from_secs(45);
const WAITS: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];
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

/// One call, or `None` for which calls of the organisation still live.
type Key = (String, Option<String>);

/// The syncs being tried again.
pub(crate) struct CallSync {
    app: OnceLock<Weak<AppState>>,
    /// True when the call changed again since its task last read it.
    pending: Mutex<HashMap<Key, bool>>,
    give_up: Mutex<Duration>,
}

impl Default for CallSync {
    fn default() -> Self {
        Self {
            app: OnceLock::new(),
            pending: Mutex::default(),
            give_up: Mutex::new(GIVE_UP),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The wait before try `n` (from 0), or `None` when `spent` is all there is.
fn wait(n: usize, spent: Duration, give_up: Duration) -> Option<Duration> {
    let next = WAITS.get(n).copied().unwrap_or(LONGEST_WAIT);
    (spent < give_up).then(|| next.min(give_up - spent))
}

impl CallSync {
    /// Wires the server in (once, when it starts).
    pub(crate) fn attach(&self, app: Weak<AppState>) {
        let _ = self.app.set(app);
    }

    pub(crate) fn set_give_up(&self, after: Duration) {
        *lock(&self.give_up) = after;
    }

    /// Calls being read again.
    pub(crate) fn pending(&self) -> usize {
        lock(&self.pending).len()
    }

    /// Reads again, from `storage`, what a sync after a commit could not.
    pub(crate) fn retry(&self, org: &str, storage: &Arc<dyn Storage>, unread: Unread) {
        let live = unread.live.then_some(None);
        for call in unread.calls.into_iter().map(Some).chain(live) {
            let key = (org.to_owned(), call);
            {
                let mut pending = lock(&self.pending);
                if let Some(changed) = pending.get_mut(&key) {
                    *changed = true;
                    continue;
                }
                pending.insert(key.clone(), false);
            }
            let app = self.app.get().cloned().unwrap_or_default();
            tokio::spawn(run(app, key, storage.clone()));
        }
    }

    /// Whether the call changed since [`retry`](Self::retry) or the last
    /// question.
    fn changed(&self, key: &Key) -> bool {
        lock(&self.pending).get_mut(key).is_some_and(std::mem::take)
    }

    /// Ends the task of `key`, unless the call changed meanwhile.
    fn done(&self, key: &Key) -> bool {
        let mut pending = lock(&self.pending);
        if let Some(changed @ true) = pending.get_mut(key) {
            *changed = false;
            return false;
        }
        pending.remove(key);
        true
    }
}

async fn run(app: Weak<AppState>, key: Key, storage: Arc<dyn Storage>) {
    let (mut start, mut n) = (Instant::now(), 0);
    loop {
        let Some(st) = app.upgrade() else { return };
        let give_up = *lock(&st.call_sync.give_up);
        drop(st);
        let next = wait(n, start.elapsed(), give_up);
        if let Some(w) = next {
            tokio::time::sleep(w).await;
        }
        let Some(st) = app.upgrade() else { return };
        let settled = match next {
            None => {
                give_up_on(&st, &key);
                true
            }
            Some(_) => {
                n += 1;
                st.call_sync.changed(&key);
                // A read that hangs does not put the end off.
                let read = follow(&st, &key, &storage);
                tokio::time::timeout_at(start + give_up, read)
                    .await
                    .unwrap_or(false)
            }
        };
        if settled {
            if st.call_sync.done(&key) {
                return;
            }
            (start, n) = (Instant::now(), 0);
        }
    }
}

/// One more try. The call is announced again once it is read, because the
/// frames of the change went out with what was known before.
async fn follow(st: &Arc<AppState>, (org, call): &Key, storage: &Arc<dyn Storage>) -> bool {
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
        (true, Some(call), Some(ctx)) => {
            let call = call.clone();
            st.commit_on(&ctx, storage.clone(), move |s| sql(s).touch_call(&call))
                .await
                .is_ok()
        }
        _ => read,
    }
}

/// The store never answered: nobody keeps the media on a guess. The key group
/// needs nothing here, it takes no commit until its call is read.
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
            let unread = Unread {
                calls: BTreeSet::from([call.to_owned()]),
                live: false,
            };
            self.call_sync.retry(&org.org_id, &org.storage, unread);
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

    #[test]
    fn the_waits_grow_and_end_within_the_minute() {
        let (mut spent, mut tries) = (Duration::ZERO, 0);
        while let Some(w) = wait(tries, spent, GIVE_UP) {
            assert!(w <= LONGEST_WAIT);
            spent += w;
            tries += 1;
        }
        assert_eq!(wait(0, Duration::ZERO, GIVE_UP), Some(WAITS[0]));
        assert_eq!(spent, GIVE_UP);
        assert!(tries < 20, "{tries}");
        assert!(GIVE_UP < Duration::from_secs(60));
    }

    #[test]
    fn a_change_during_a_try_keeps_the_task() {
        let s = CallSync::default();
        let key: Key = ("org".into(), Some("call".into()));
        lock(&s.pending).insert(key.clone(), true);
        assert!(!s.done(&key), "the newer change was not read");
        assert!(s.done(&key));
        assert_eq!(s.pending(), 0);
    }
}
