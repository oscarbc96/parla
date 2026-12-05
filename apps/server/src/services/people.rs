//! Presence, typing limits and the status-expiry timer.
//!
//! Nothing here polls. Each timer sleeps until the earliest deadline it
//! knows about and is woken when that changes: the presence debounce keeps
//! one deadline per user, the status timer asks the store for the earliest
//! pending expiry.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use parla_protocol::{Ephemeral, Id};
use parla_server_ext::{BoxFuture, PresenceSink, PresenceSource};
use tokio::sync::Notify;

use crate::realtime::{SocketObserver, WsKey};
use crate::state::AppState;
use crate::store::{Clock, Storage, sql};

/// How long a user stays "active" after their last socket closes.
pub const AWAY_DEBOUNCE_US: u64 = 30_000_000;
/// Typing events per user and conversation: one per this many microseconds.
pub const TYPING_EVERY_US: u64 = 3_000_000;
/// Users one socket may watch.
pub const MAX_SUBSCRIPTIONS: usize = 500;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct PState {
    /// Whether the user has a local socket.
    connected: bool,
    away: bool,
    /// No `active` frame for the idle span (see `store::IDLE_AWAY_US`).
    idle: bool,
    /// What subscribers were last told.
    reported: bool,
    /// When to report away after the last socket closed.
    deadline: Option<u64>,
}

/// The built-in [`PresenceSource`]: presence derived from the local socket
/// transitions and the user's `auto` or `away` setting, kept in memory.
pub struct PresenceHub {
    sink: OnceLock<Arc<dyn PresenceSink>>,
    clock: Arc<dyn Clock>,
    users: Mutex<HashMap<(Id, Id), PState>>,
    wake: Notify,
}

impl PresenceHub {
    pub fn new(clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            sink: OnceLock::new(),
            clock,
            users: Mutex::new(HashMap::new()),
            wake: Notify::new(),
        })
    }

    fn report(&self, org: &str, user: &str, active: bool) {
        if let Some(s) = self.sink.get() {
            s.changed(org, user, active);
        }
    }

    /// Reports away for every user whose debounce has run out.
    pub fn fire_due(&self) {
        let now = self.clock.now_us();
        let mut users = lock(&self.users);
        let due: Vec<(Id, Id)> = users
            .iter()
            .filter(|(_, s)| s.deadline.is_some_and(|d| d <= now))
            .map(|(k, _)| k.clone())
            .collect();
        for key in due {
            if let Some(st) = users.get_mut(&key) {
                st.deadline = None;
                if !st.connected {
                    if st.reported {
                        st.reported = false;
                        self.report(&key.0, &key.1, false);
                    }
                    users.remove(&key);
                }
            }
        }
    }

    fn next_deadline(&self) -> Option<u64> {
        lock(&self.users).values().filter_map(|s| s.deadline).min()
    }
}

impl PresenceSource for PresenceHub {
    fn attach(&self, sink: Arc<dyn PresenceSink>) {
        let _ = self.sink.set(sink);
    }

    fn local_transition(&self, org: &str, user: &str, connected: bool, away: bool) {
        let k = (org.to_owned(), user.to_owned());
        let mut users = lock(&self.users);
        if connected {
            let st = users.entry(k).or_insert(PState {
                connected: false,
                away,
                idle: false,
                reported: false,
                deadline: None,
            });
            st.connected = true;
            st.deadline = None;
            let want = !st.away && !st.idle;
            if st.reported != want {
                st.reported = want;
                self.report(org, user, want);
            }
        } else {
            let Some(st) = users.get_mut(&k) else { return };
            st.connected = false;
            if st.reported {
                st.deadline = Some(self.clock.now_us() + AWAY_DEBOUNCE_US);
                drop(users);
                self.wake();
            } else {
                users.remove(&k);
            }
        }
    }

    fn away_changed(&self, org: &str, user: &str, away: bool) {
        let key = (org.to_owned(), user.to_owned());
        let mut users = lock(&self.users);
        let Some(st) = users.get_mut(&key) else {
            return;
        };
        st.away = away;
        let want = if away {
            false
        } else if st.connected {
            !st.idle
        } else {
            st.reported
        };
        if away {
            st.deadline = None;
        }
        if st.reported != want {
            st.reported = want;
            self.report(org, user, want);
        }
        if !st.connected && !st.reported {
            users.remove(&key);
        }
    }

    fn idle_changed(&self, org: &str, user: &str, idle: bool) {
        let key = (org.to_owned(), user.to_owned());
        let mut users = lock(&self.users);
        let Some(st) = users.get_mut(&key) else {
            return;
        };
        st.idle = idle;
        // Only a connected person who is not away by hand shows as active.
        if st.connected {
            let want = !st.away && !idle;
            if st.reported != want {
                st.reported = want;
                self.report(org, user, want);
            }
        }
    }

    fn user_removed(&self, org: &str, user: &str) {
        let removed = lock(&self.users).remove(&(org.to_owned(), user.to_owned()));
        if removed.is_some_and(|s| s.reported) {
            self.report(org, user, false);
        }
    }

    fn is_active(&self, org: &str, user: &str) -> bool {
        lock(&self.users)
            .get(&(org.to_owned(), user.to_owned()))
            .is_some_and(|s| s.reported)
    }

    fn wake(&self) {
        self.wake.notify_one();
    }

    /// The timer: one task, sleeping until the earliest deadline.
    fn run(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            loop {
                match self.next_deadline() {
                    Some(d) => {
                        let now = self.clock.now_us();
                        if d <= now {
                            self.fire_due();
                            continue;
                        }
                        tokio::select! {
                            _ = self.wake.notified() => {}
                            _ = tokio::time::sleep(Duration::from_micros(d - now)) => {}
                        }
                    }
                    None => self.wake.notified().await,
                }
            }
        })
    }
}

/// Counts the local sockets of each user and reports the transitions
/// (none to some, some to none) to the presence source.
pub struct PresenceObserver {
    source: Arc<dyn PresenceSource>,
    sockets: Mutex<HashMap<(Id, Id), u32>>,
}

impl PresenceObserver {
    pub fn new(source: Arc<dyn PresenceSource>) -> Arc<Self> {
        Arc::new(Self {
            source,
            sockets: Mutex::new(HashMap::new()),
        })
    }
}

impl SocketObserver for PresenceObserver {
    /// The count changes and the transition is reported under one lock, so
    /// the source sees a user's transitions in the order the sockets came and
    /// went (a fast connect then disconnect cannot leave a user active with no
    /// socket). The storage read for a first socket happens before the lock
    /// is taken, never under it.
    fn connected(&self, key: &WsKey, user: &str, storage: &dyn Storage) {
        let k = (key.org.clone(), user.to_owned());
        let mut away: Option<bool> = None;
        loop {
            let mut m = lock(&self.sockets);
            if let Some(n) = m.get_mut(&k) {
                *n += 1;
                return;
            }
            let Some(away) = away else {
                // No socket yet: read the user's setting without the lock,
                // then look again (another socket may have come meanwhile).
                drop(m);
                away = Some(
                    sql(storage)
                        .presence_setting(user)
                        .map(|s| s == "away")
                        .unwrap_or(false),
                );
                continue;
            };
            m.insert(k, 1);
            self.source.local_transition(&key.org, user, true, away);
            return;
        }
    }

    fn disconnected(&self, key: &WsKey, user: &str) {
        let k = (key.org.clone(), user.to_owned());
        let mut m = lock(&self.sockets);
        match m.get_mut(&k) {
            Some(n) if *n > 1 => *n -= 1,
            Some(_) => {
                m.remove(&k);
                self.source.local_transition(&key.org, user, false, false);
            }
            None => {}
        }
    }
}

/// `presence_subscribe`: replaces the socket's watched set and answers with
/// the current state of each user (people outside the workspace are skipped).
pub async fn subscribe(
    st: &AppState,
    org: &parla_server_ext::OrgContext<dyn Storage>,
    ws: &str,
    socket: u64,
    users: Vec<Id>,
) {
    if users.len() > MAX_SUBSCRIPTIONS {
        return;
    }
    let (w, ids) = (ws.to_owned(), users);
    let known: Vec<Id> = crate::store::blocking(&org.storage, move |s| {
        let s = sql(s);
        ids.into_iter()
            .filter(|u| s.is_workspace_member(&w, u).unwrap_or(false))
            .collect::<Vec<_>>()
    })
    .await;
    let key = WsKey {
        org: org.org_id.clone(),
        ws: ws.to_owned(),
    };
    let set: HashSet<Id> = known.iter().cloned().collect();
    st.fanout.set_subscriptions(&key, socket, set);
    for user in known {
        let active = st.people.presence.is_active(&org.org_id, &user);
        st.fanout
            .send_to(&key, socket, &Ephemeral::Presence { user, active });
    }
}

/// Everything B4 keeps in memory, all of it bounded by live users.
pub struct People {
    pub presence: Arc<dyn PresenceSource>,
    typing: Mutex<HashMap<(Id, Id, Id), u64>>,
    /// Woken when a status with an earlier expiry was set.
    pub expiry: Notify,
}

impl People {
    pub fn new(presence: Arc<dyn PresenceSource>) -> Self {
        Self {
            presence,
            typing: Mutex::new(HashMap::new()),
            expiry: Notify::new(),
        }
    }

    /// Whether this typing signal goes out: at most one per user and
    /// conversation every 3 s.
    pub fn typing_allowed(&self, now: u64, ws: &str, conv: &str, user: &str) -> bool {
        let mut m = lock(&self.typing);
        let key = (ws.to_owned(), conv.to_owned(), user.to_owned());
        if m.get(&key).is_some_and(|&t| now < t + TYPING_EVERY_US) {
            return false;
        }
        if m.len() >= 4096 {
            m.retain(|_, t| now < *t + TYPING_EVERY_US);
        }
        m.insert(key, now);
        true
    }
}

/// The status timer: sleeps until the earliest pending expiry, clears what is
/// due (events go to the workspace) and goes back to sleep.
pub async fn run_status_expiry(st: Arc<AppState>) {
    loop {
        // The earliest pending expiry over every organisation served now.
        let mut earliest: Option<u64> = None;
        let mut due = Vec::new();
        let now = st.clock.now_us();
        for org in st.orgs() {
            let next = crate::store::blocking(&org.storage, |s| sql(s).next_status_expiry())
                .await
                .ok()
                .flatten();
            match next {
                Some(t) if t <= now => due.push(org),
                Some(t) => earliest = Some(earliest.map_or(t, |e| e.min(t))),
                None => {}
            }
        }
        if !due.is_empty() {
            let mut failed = false;
            for org in due {
                let r = st.commit(&org, |s| sql(s).expire_statuses()).await;
                failed |= r.is_err();
            }
            if failed {
                // Back off a little rather than spin on a failing store.
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            continue;
        }
        match earliest {
            Some(t) => {
                tokio::select! {
                    _ = st.people.expiry.notified() => {}
                    _ = tokio::time::sleep(Duration::from_micros(t - now)) => {}
                }
            }
            None => st.people.expiry.notified().await,
        }
    }
}
