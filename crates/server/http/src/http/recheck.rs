//! The check of an open event socket (protocol 5.7, "Sockets"): whether its
//! token and its person would still be let in.
//!
//! A revocation closes the sockets it ends at once, but only those of the
//! process that took it, and not one that was still being opened. So every
//! socket asks again now and then, as one more deadline of the socket (no
//! task, no timer of its own). The answer comes from the [`TokenValidator`],
//! so whatever refuses the next request also ends the socket.
//!
//! Almost every check finds nothing changed, and idle sockets must cost next to
//! nothing. So the checks fall due on common ticks, and with the built-in
//! validator those of one tick first ask the store together ([`Together`]). Only
//! a socket whose session is not plainly open there is looked at on its own,
//! and only that look can end it.
//!
//! Two things must not switch the check off. A client that reads slowly: the
//! check runs beside whatever the socket is sending ([`Checks`]). A store or a
//! validator that hangs: a read that was started is waited for and never
//! repeated, and only so many are started at once ([`Places`]).
//!
//! [`TokenValidator`]: parla_server_ext::TokenValidator

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use parla_server_ext::{AuthError, BoxFuture, OrgContext};
use protocol::{CLOSE_TOKEN_EXPIRED, CLOSE_TOKEN_REVOKED};
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use crate::auth::validator::{store_failed, without_recording};
use crate::state::AppState;
use crate::store::{SocketSession, Storage, StoreError, blocking, sql};

/// How long a check keeps the queued frames of its socket waiting. With the
/// interval and the close it stays within the minute. A later answer still
/// counts.
const LIMIT: Duration = Duration::from_secs(5);
/// How long of it the answer shared with other sockets may take. After it the
/// socket asks alone, so whatever holds up the others does not hold it up.
const SHARED_LIMIT: Duration = Duration::from_secs(1);
/// How long the first socket of a tick waits for the others.
const GATHER: Duration = Duration::from_millis(10);
/// The most sockets one read answers.
const MOST: usize = 256;
/// The most shared reads of one organisation at once.
const SHARED_AT_ONCE: usize = 4;
/// The most sockets of one organisation that ask alone at once.
const ALONE_AT_ONCE: usize = 32;
/// When the call of a custom validator counts as lost and its place is free
/// again. The reads of the store are waited for without a limit.
const LOST: Duration = Duration::from_secs(600);

/// What a socket was opened with: all a check needs.
pub struct Subject {
    pub st: Arc<AppState>,
    pub org: OrgContext<dyn Storage>,
    pub ws: String,
    pub user: String,
    pub device: String,
    /// Never logged.
    pub bearer: String,
    /// The hash of `bearer`, as the store knows it.
    pub hash: String,
    /// The shared read that did not answer this socket in time.
    pub unread: Unread,
}

pub type Unread = Mutex<Option<oneshot::Receiver<bool>>>;

/// Whose access ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whose {
    Socket,
    Device,
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Open,
    /// Access ended: the code to close the socket with.
    Ended(u16, Whose),
    /// No answer (the store failed, too many wait for the validator): no
    /// reason to sign anyone out, ask again soon.
    Unknown,
}

/// The validator could not say.
struct NoAnswer;

/// How much may be under way at once, by organisation: one that does not
/// answer takes its own places only. An entry holds nothing once its places
/// are free.
#[derive(Default)]
struct Places(Mutex<HashMap<String, Weak<Semaphore>>>);

impl Places {
    /// One of the `most` places of `org`; `None` when none gets free `within`.
    /// It is taken until the permit is dropped: by the work, not by whoever
    /// waits for the work.
    async fn take(&self, org: &str, most: usize, within: Duration) -> Option<OwnedSemaphorePermit> {
        let places = {
            let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            all.get(org).and_then(Weak::upgrade).unwrap_or_else(|| {
                all.retain(|_, p| p.strong_count() > 0);
                let places = Arc::new(Semaphore::new(most));
                all.insert(org.to_owned(), Arc::downgrade(&places));
                places
            })
        };
        timeout(within, places.acquire_owned()).await.ok()?.ok()
    }
}

type Waiting = (SocketSession, oneshot::Sender<bool>);

/// The checks that fall due together, by organisation. An entry lives for
/// [`GATHER`], so this holds nothing for an idle socket.
#[derive(Default)]
pub(crate) struct Together {
    gathering: Mutex<HashMap<String, Vec<Waiting>>>,
    reads: Places,
    alone: Places,
}

impl Together {
    /// Whether the store calls the session plainly open. `false` also when it
    /// gave no answer within [`SHARED_LIMIT`]; the socket then takes part in
    /// no other read until that one, kept in `unread`, is over.
    async fn open(
        self: &Arc<Self>,
        org: &str,
        storage: &Arc<dyn Storage>,
        s: SocketSession,
        unread: &Unread,
    ) -> bool {
        {
            let mut last = unread.lock().unwrap_or_else(PoisonError::into_inner);
            let pending = |rx: &mut oneshot::Receiver<bool>| rx.try_recv();
            if last.as_mut().map(pending) == Some(Err(TryRecvError::Empty)) {
                return false;
            }
            *last = None;
        }
        let (tx, mut rx) = oneshot::channel();
        let first = {
            let mut all = self
                .gathering
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let waiting = all.entry(org.to_owned()).or_default();
            waiting.push((s, tx));
            waiting.len() == 1
        };
        if first {
            // Its own task: the socket that came first may close meanwhile.
            tokio::spawn(self.clone().read(org.to_owned(), storage.clone()));
        }
        match timeout(SHARED_LIMIT, &mut rx).await {
            Ok(open) => open == Ok(true),
            Err(_) => {
                *unread.lock().unwrap_or_else(PoisonError::into_inner) = Some(rx);
                false
            }
        }
    }

    /// Answers the sockets that gather now. Without a place the senders are
    /// dropped, as on an error: every socket then asks alone.
    async fn read(self: Arc<Self>, org: String, storage: Arc<dyn Storage>) {
        tokio::time::sleep(GATHER).await;
        let mut waiting = {
            let mut all = self
                .gathering
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            all.remove(&org).unwrap_or_default()
        };
        while !waiting.is_empty() {
            let place = self.reads.take(&org, SHARED_AT_ONCE, SHARED_LIMIT).await;
            let Some(place) = place else { return };
            let rest = waiting.split_off(waiting.len().min(MOST));
            let some = std::mem::replace(&mut waiting, rest);
            let storage = storage.clone();
            tokio::task::spawn_blocking(move || {
                answer(&storage, some);
                drop(place);
            });
        }
    }
}

fn answer(storage: &Arc<dyn Storage>, waiting: Vec<Waiting>) {
    let (asked, tell): (Vec<_>, Vec<_>) = waiting.into_iter().unzip();
    // On an error the senders are dropped: every socket then asks alone.
    if let Ok(open) = sql(&**storage).sessions_open(&asked) {
        for (tx, open) in tell.into_iter().zip(open) {
            let _ = tx.send(open);
        }
    }
}

/// The checks of one socket, one at a time. Whoever serves the socket waits for
/// it beside everything else that can take long.
pub struct Checks {
    subject: Arc<Subject>,
    when: Schedule,
    /// The check without an answer yet, and when it began.
    running: Option<(Instant, BoxFuture<'static, Access>)>,
}

impl Checks {
    pub fn new(subject: Arc<Subject>, when: Schedule) -> Self {
        Self {
            subject,
            when,
            running: None,
        }
    }

    /// Starts the check that is due, unless the last one is still unanswered.
    pub fn start(&mut self) {
        if self.running.is_none() && self.when.is_due() {
            self.when.started();
            let subject = self.subject.clone();
            let check = Box::pin(async move { subject.access().await });
            self.running = Some((Instant::now(), check));
        }
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Until when queued frames wait for the running check at most; `None`
    /// when they do not wait.
    pub fn held_until(&self) -> Option<Instant> {
        let (began, _) = self.running.as_ref()?;
        Some(*began + LIMIT).filter(|until| *until > Instant::now())
    }

    /// When the socket has to look here again, unless there is an answer first.
    pub fn wake(&self) -> Option<Instant> {
        match self.running {
            None => Some(self.when.at()),
            Some(_) => self.held_until(),
        }
    }

    /// Waits for the running check: the code to close the socket with when
    /// access ended. Dropping the wait does not drop the check.
    pub async fn answer(&mut self) -> Option<u16> {
        let (_, check) = self.running.as_mut()?;
        let access = check.await;
        self.running = None;
        match access {
            Access::Open => None,
            Access::Ended(code, whose) => {
                self.subject.end(code, whose);
                Some(code)
            }
            Access::Unknown => {
                self.when.retry();
                None
            }
        }
    }

    /// Checks again and again; returns only when access ended.
    pub async fn ended(&mut self) -> u16 {
        loop {
            if !self.running() {
                sleep_until(self.when.at()).await;
                self.start();
            }
            if let Some(code) = self.answer().await {
                return code;
            }
        }
    }

    /// Before a queued frame goes out: waits for the check that is due, for
    /// [`LIMIT`] at most. The code to close the socket with when access ended.
    pub async fn settled(&mut self) -> Option<u16> {
        self.start();
        let until = self.held_until()?;
        timeout_at(until, self.answer()).await.ok().flatten()
    }
}

/// When a socket is checked next.
pub struct Schedule {
    every: Duration,
    /// The distance between two ticks.
    tick: Duration,
    at: Instant,
}

impl Schedule {
    /// The first check of a socket opened at `opened`. Checks happen on ticks,
    /// a twentieth of `every` apart, never later than `every` and up to a
    /// fifth earlier. The interval differs by socket, so many sockets opened
    /// together (a restart) do not all ask together for ever.
    pub fn new(every: Duration, opened: Instant, socket: u64) -> Self {
        let tick = every / 20;
        let every = every - tick * (socket % 4) as u32;
        Self {
            every,
            tick,
            at: on_tick(opened + every, tick),
        }
    }

    fn at(&self) -> Instant {
        self.at
    }

    fn is_due(&self) -> bool {
        self.at <= Instant::now()
    }

    /// Plans the check after one that starts now.
    fn started(&mut self) {
        self.at = on_tick(Instant::now() + self.every, self.tick);
    }

    /// The last check had no answer.
    fn retry(&mut self) {
        self.at = on_tick(Instant::now() + self.every / 4, self.tick);
    }
}

/// The last tick at or before `at`, the same ticks for every socket.
fn on_tick(at: Instant, tick: Duration) -> Instant {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    let since = at.saturating_duration_since(*START).as_nanos();
    let past = since % tick.as_nanos().max(1);
    at - Duration::from_nanos(u64::try_from(past).unwrap_or(0))
}

impl Subject {
    async fn access(self: &Arc<Self>) -> Access {
        if self.plainly_open().await {
            return Access::Open;
        }
        let (alone, org) = (&self.st.rechecks.alone, &self.org.org_id);
        let within = LIMIT - SHARED_LIMIT;
        let Some(place) = alone.take(org, ALONE_AT_ONCE, within).await else {
            return Access::Unknown;
        };
        // Its own task: a read that was started goes on when the socket is
        // gone, and keeps its place until it is over.
        let me = self.clone();
        let asking = tokio::spawn(async move {
            let _place = place;
            without_recording(me.ask()).await
        });
        asking.await.unwrap_or(Access::Unknown)
    }

    /// Tells the fan-out as the lost notice would have: the other sockets and
    /// the call media of the device or the person in this process end too.
    fn end(&self, code: u16, whose: Whose) {
        let (fanout, org) = (&self.st.fanout, &self.org.org_id);
        match whose {
            Whose::Socket => {}
            Whose::Device => fanout.close_device(org, &self.device, code),
            Whose::Person => fanout.close_user(org, &self.user, code),
        }
    }

    /// The answer shared with the sockets due at the same tick; a validator
    /// that decides more than the store does is always asked itself.
    async fn plainly_open(&self) -> bool {
        if self.device.is_empty() || !self.st.tokens.trusts_store_sessions() {
            return false;
        }
        let s = SocketSession {
            access_hash: self.hash.clone(),
            device: self.device.clone(),
            user: self.user.clone(),
            workspace: self.ws.clone(),
        };
        let (org, storage) = (&self.org.org_id, &self.org.storage);
        self.st.rechecks.open(org, storage, s, &self.unread).await
    }

    async fn ask(&self) -> Access {
        let token = match self.validate().await {
            // A refresh replaces the access token, and the session goes on: so
            // does its socket. Anything else is asked twice, because a custom
            // validator may also say `Invalid` when something of its own fails.
            Ok(Err(AuthError::Invalid)) => match self.token_replaced().await {
                Ok(true) => Ok(Ok(())),
                Ok(false) => self.validate().await,
                Err(_) => Err(NoAnswer),
            },
            v => v,
        };
        match token {
            Ok(Ok(())) => self.person().await,
            Ok(Err(AuthError::Expired)) => Access::Ended(CLOSE_TOKEN_EXPIRED, Whose::Socket),
            Ok(Err(AuthError::Revoked | AuthError::Invalid)) => {
                let whose = if self.device.is_empty() {
                    Whose::Socket
                } else {
                    Whose::Device
                };
                Access::Ended(CLOSE_TOKEN_REVOKED, whose)
            }
            Err(NoAnswer) => Access::Unknown,
        }
    }

    /// Whether the token still stands for the person who opened the socket.
    async fn validate(&self) -> Result<Result<(), AuthError>, NoAnswer> {
        let tokens = &self.st.tokens;
        let call = tokens.validate(&self.org.org_id, &self.bearer);
        let found = if tokens.trusts_store_sessions() {
            call.await
        } else {
            timeout(LOST, call).await.map_err(|_| NoAnswer)?
        };
        match found {
            Ok(p) if p.user_id == self.user => Ok(Ok(())),
            Ok(_) => Ok(Err(AuthError::Revoked)),
            Err(_) if store_failed() => Err(NoAnswer),
            Err(e) => Ok(Err(e)),
        }
    }

    async fn token_replaced(&self) -> Result<bool, StoreError> {
        let hash = self.hash.clone();
        let (d, u) = (self.device.clone(), self.user.clone());
        blocking(&self.org.storage, move |s| {
            sql(s).access_token_replaced(&hash, &d, &u)
        })
        .await
    }

    /// The account and the membership, which a validator need not look at.
    async fn person(&self) -> Access {
        let (w, u) = (self.ws.clone(), self.user.clone());
        let found = blocking(&self.org.storage, move |s| {
            Ok::<_, StoreError>((sql(s).access_state(&u)?, s.workspace_role(&w, &u)?))
        })
        .await;
        match found {
            // Held at the enrolment of a second factor: no socket either.
            Ok((account, _)) if account.deactivated || account.must_enrol => {
                Access::Ended(CLOSE_TOKEN_REVOKED, Whose::Person)
            }
            Ok((_, Some(_))) => Access::Open,
            Ok((_, None)) => Access::Ended(CLOSE_TOKEN_REVOKED, Whose::Socket),
            Err(StoreError::NotFound(_)) => Access::Ended(CLOSE_TOKEN_REVOKED, Whose::Person),
            Err(_) => Access::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::store::{OpenOptions, SqliteStorage};

    fn session() -> SocketSession {
        SocketSession {
            access_hash: "h".into(),
            device: "d".into(),
            user: "u".into(),
            workspace: "w".into(),
        }
    }

    fn storage(dir: &tempfile::TempDir) -> Arc<dyn Storage> {
        let file = dir.path().join("org.db");
        Arc::new(SqliteStorage::open(file, OpenOptions::default()).unwrap())
    }

    fn free(places: &Places, most: usize) -> usize {
        let all = places.0.lock().unwrap();
        let places = all.get("org").and_then(Weak::upgrade);
        places.map_or(most, |p| p.available_permits())
    }

    /// Then the socket asks alone, well within the limit of its own check.
    #[tokio::test]
    async fn a_shared_answer_that_never_comes_holds_nobody_up() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage(&dir);
        let together = Arc::new(Together::default());
        // Someone is first already, and their read never ends.
        let (tx, _rx) = oneshot::channel();
        let stuck = HashMap::from([("org".to_owned(), vec![(session(), tx)])]);
        *together.gathering.lock().unwrap() = stuck;
        let unread = Unread::default();
        let asked = together.open("org", &storage, session(), &unread);
        assert_eq!(timeout(LIMIT / 2, asked).await, Ok(false));
        // It takes part in no other read while that one goes on.
        let again = together.open("org", &storage, session(), &unread);
        assert_eq!(timeout(SHARED_LIMIT / 2, again).await, Ok(false));
        assert_eq!(together.gathering.lock().unwrap()["org"].len(), 2);
    }

    #[tokio::test]
    async fn a_store_that_hangs_gets_a_fixed_number_of_shared_reads() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage(&dir);
        let together = Arc::new(Together::default());
        // Every reader of the store is busy until told otherwise.
        let hang = Arc::new(AtomicBool::new(true));
        let busy: Vec<_> = (0..OpenOptions::default().readers.max(1) * 2)
            .map(|_| {
                let (storage, hang) = (storage.clone(), hang.clone());
                std::thread::spawn(move || {
                    sql(&*storage)
                        .read(|_| {
                            while hang.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Ok(())
                        })
                        .unwrap();
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Each socket comes at a tick of its own.
        let sockets: Vec<_> = (0..SHARED_AT_ONCE * 3)
            .map(|i| {
                let (together, storage) = (together.clone(), storage.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(GATHER * 5 * i as u32).await;
                    let unread = Unread::default();
                    together.open("org", &storage, session(), &unread).await
                })
            })
            .collect();
        for s in sockets {
            assert!(!s.await.unwrap());
        }
        // The reads that started go on, no other did, and nobody waits.
        assert_eq!(free(&together.reads, SHARED_AT_ONCE), 0);
        tokio::time::sleep(SHARED_LIMIT).await;
        assert!(together.gathering.lock().unwrap().is_empty());
        hang.store(false, Ordering::SeqCst);
        for t in busy {
            t.join().unwrap();
        }
        // It answers again.
        while free(&together.reads, SHARED_AT_ONCE) < SHARED_AT_ONCE {
            tokio::time::sleep(GATHER).await;
        }
        let unread = Unread::default();
        together.open("org", &storage, session(), &unread).await;
        assert!(unread.lock().unwrap().is_none(), "the read did not answer");
    }

    #[tokio::test]
    async fn a_place_is_taken_until_the_work_is_over() {
        let places = Places::default();
        let soon = Duration::from_millis(20);
        let first = places.take("org", 1, soon).await.expect("a place");
        assert!(places.take("org", 1, soon).await.is_none());
        // Another organisation has its own.
        assert!(places.take("other", 1, soon).await.is_some());
        drop(first);
        assert!(places.take("org", 1, soon).await.is_some());
        // Nothing stays behind for an organisation that is done.
        assert!(places.take("third", 1, soon).await.is_some());
        assert_eq!(places.0.lock().unwrap().len(), 1);
    }
}
