//! The check of an open event socket and of call media (protocol 5.7,
//! "Sockets", and 9.5.1): whether the token and the person would still be let
//! in.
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
//! Call media ([`call_media`]) is checked the same way, with two differences.
//! It leaves the check to the event socket of the same device while there is
//! one ([`Together::stands`]), and it outlives its access token: the session
//! counts ([`Subject::signed_in`]), because nothing makes a client in a call
//! ask for a new token.
//!
//! [`TokenValidator`]: parla_server_ext::TokenValidator

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use parla_server_ext::{AuthError, BoxFuture, CheckContext, OrgContext};
use protocol::{CLOSE_TOKEN_EXPIRED, CLOSE_TOKEN_REVOKED};
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use super::extract::Authed;
use crate::auth::validator::{store_failed, without_recording};
use crate::state::AppState;
use crate::store::{SocketSession, Standing, Storage, StoreError, blocking, sql};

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
    /// The address the socket was opened from, or the call joined from.
    pub ip: Option<IpAddr>,
    /// The shared read that did not answer this socket in time.
    pub unread: Unread,
    /// For call media; `None` for an event socket.
    pub call: Option<InCall>,
}

/// What the check of call media needs besides.
pub struct InCall {
    /// When the token of the join ends by itself.
    expires_us: Option<u64>,
    stood: Stood,
}

/// When the access of a device was last seen to stand.
type Stood = Arc<Mutex<Instant>>;

/// Whose access it is. The answer of one connection counts for another only
/// when all of it is the same.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Holder {
    org: String,
    ws: String,
    user: String,
    device: String,
    /// The hash of the token when the validator may tell the tokens of one
    /// session apart, else empty.
    token: String,
    /// The address when the validator may tell addresses apart, else `None`.
    ip: Option<IpAddr>,
}

fn seen(stood: &Stood, at: Instant) {
    let mut stood = stood.lock().unwrap_or_else(PoisonError::into_inner);
    *stood = at.max(*stood);
}

pub type Unread = Mutex<Option<oneshot::Receiver<Standing>>>;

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

type Waiting = (SocketSession, oneshot::Sender<Standing>);

/// The checks that fall due together, by organisation. An entry lives for
/// [`GATHER`], so this holds nothing for an idle socket.
#[derive(Default)]
pub(crate) struct Together {
    gathering: Mutex<HashMap<String, Vec<Waiting>>>,
    reads: Places,
    alone: Places,
    /// The devices with call media here. An entry goes with the last of it.
    in_call: Mutex<HashMap<Holder, Weak<Mutex<Instant>>>>,
}

impl Together {
    /// Call media of `who`, let in at `at`.
    fn joined(&self, who: Holder, at: Instant) -> Stood {
        let mut all = self.in_call.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stood) = all.get(&who).and_then(Weak::upgrade) {
            seen(&stood, at);
            return stood;
        }
        all.retain(|_, stood| stood.strong_count() > 0);
        let stood = Arc::new(Mutex::new(at));
        all.insert(who, Arc::downgrade(&stood));
        stood
    }

    /// An event socket found at `at` that the access of `who` stands: call
    /// media of the same device need not ask for that interval.
    fn stands(&self, who: impl FnOnce() -> Option<Holder>, at: Instant) {
        let all = self.in_call.lock().unwrap_or_else(PoisonError::into_inner);
        if !all.is_empty()
            && let Some(stood) = who().and_then(|w| all.get(&w)?.upgrade())
        {
            seen(&stood, at);
        }
    }

    /// What the store says stands. [`Standing::Unclear`] also when it gave no
    /// answer within [`SHARED_LIMIT`]; the socket then takes part in
    /// no other read until that one, kept in `unread`, is over.
    async fn open(
        self: &Arc<Self>,
        org: &str,
        storage: &Arc<dyn Storage>,
        s: SocketSession,
        unread: &Unread,
    ) -> Standing {
        {
            let mut last = unread.lock().unwrap_or_else(PoisonError::into_inner);
            let pending = |rx: &mut oneshot::Receiver<Standing>| rx.try_recv();
            if last.as_mut().map(pending) == Some(Err(TryRecvError::Empty)) {
                return Standing::Unclear;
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
            Ok(open) => open.unwrap_or(Standing::Unclear),
            Err(_) => {
                *unread.lock().unwrap_or_else(PoisonError::into_inner) = Some(rx);
                Standing::Unclear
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
        let (began, check) = self.running.as_mut()?;
        let began = *began;
        let access = check.await;
        self.running = None;
        match access {
            Access::Open => {
                self.subject.stands(began);
                None
            }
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
                if let Some(call) = &self.subject.call {
                    let stood = *call.stood.lock().unwrap_or_else(PoisonError::into_inner);
                    if self.when.put_off(stood) {
                        continue;
                    }
                }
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

    /// For call media let in at `joined`. It goes a tick longer than an event
    /// socket, so the socket of the same device has asked by then.
    fn in_call(every: Duration, joined: Instant) -> Self {
        let tick = every / 20;
        let every = every + tick;
        Self {
            every,
            tick,
            at: on_tick(joined + every, tick),
        }
    }

    fn at(&self) -> Instant {
        self.at
    }

    /// Plans the check from when access was last seen to stand; whether that
    /// is still ahead.
    fn put_off(&mut self, stood: Instant) -> bool {
        let at = on_tick(stood + self.every, self.tick);
        let ahead = at > Instant::now();
        if ahead {
            self.at = at;
        }
        ahead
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

/// When to ping a socket that has been silent since `silent`: `keepalive`
/// later, at the next of sixty ticks in that time. The sockets due within a
/// tick wake the server once, not once each.
pub fn ping_at(silent: Instant, keepalive: Duration) -> Instant {
    let (due, tick) = (silent + keepalive, keepalive / 60);
    let at = on_tick(due, tick);
    if at < due { at + tick } else { at }
}

/// Checks the access of someone let into a call now, who holds `bearer` in
/// workspace `ws`: done, with the close code, once it has ended. It does
/// nothing before the media connection waits for it.
pub fn call_media(
    st: &Arc<AppState>,
    auth: &Authed,
    ws: &str,
    bearer: &str,
) -> BoxFuture<'static, u16> {
    let joined = Instant::now();
    // The relay is part of the state and holds this until the ticket is
    // spent, so this must not hold the state before.
    let st = Arc::downgrade(st);
    let (org, p) = (auth.org.clone(), auth.principal.clone());
    let (ws, bearer, ip) = (ws.to_owned(), bearer.to_owned(), auth.source_ip);
    Box::pin(async move {
        let Some(st) = st.upgrade() else {
            return std::future::pending().await;
        };
        let every = st.config.events_recheck;
        let mut subject = Subject {
            st: st.clone(),
            org,
            ws,
            user: p.user_id,
            device: p.device_id,
            hash: crate::auth::tokens::sha256_hex(&bearer),
            bearer,
            ip,
            unread: Default::default(),
            call: None,
        };
        let stood = match subject.holder() {
            Some(who) => st.rechecks.joined(who, joined),
            None => Arc::new(Mutex::new(joined)),
        };
        subject.call = Some(InCall {
            expires_us: p.expires_us,
            stood,
        });
        let when = Schedule::in_call(every, joined);
        Checks::new(Arc::new(subject), when).ended().await
    })
}

impl Subject {
    /// `None` without a device: then nothing says which connections belong
    /// together.
    fn holder(&self) -> Option<Holder> {
        let by_session = self.st.tokens.trusts_store_sessions();
        (!self.device.is_empty()).then(|| Holder {
            org: self.org.org_id.clone(),
            ws: self.ws.clone(),
            user: self.user.clone(),
            device: self.device.clone(),
            token: if by_session {
                String::new()
            } else {
                self.hash.clone()
            },
            ip: if by_session { None } else { self.ip },
        })
    }

    /// A check that began at `began` found access open.
    fn stands(&self, began: Instant) {
        match &self.call {
            Some(call) => seen(&call.stood, began),
            None => self.st.rechecks.stands(|| self.holder(), began),
        }
    }

    async fn access(self: &Arc<Self>) -> Access {
        let standing = self.standing().await;
        if standing == Standing::Session {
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
            without_recording(me.ask(standing)).await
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
    async fn standing(&self) -> Standing {
        if self.device.is_empty() || !self.st.tokens.trusts_store_sessions() {
            return Standing::Unclear;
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

    /// The closer look. The shared read may have answered for the person a
    /// moment ago ([`Standing::Person`]); then only the token is left to ask.
    async fn ask(&self, standing: Standing) -> Access {
        let first = self.validate().await;
        if self.only_expired(&first) {
            return self.signed_in().await;
        }
        let token = match first {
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
            Ok(Ok(())) if standing == Standing::Person => Access::Open,
            // PROOF ONLY (PAR-469): skip the person for personal and app tokens.
            Ok(Ok(())) if self.device.starts_with(crate::auth::pat::ID_PREFIX) => Access::Open,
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
        let context = CheckContext::of_recheck(self.ip);
        let call = tokens.validate_with(&self.org.org_id, &self.bearer, context);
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

    /// Whether the validator refused the token of call media only because of
    /// its age. Past its time a token may also be unknown: a refresh or the
    /// clean-up took it.
    fn only_expired(&self, found: &Result<Result<(), AuthError>, NoAnswer>) -> bool {
        match (&self.call, found) {
            (Some(_), Ok(Err(AuthError::Expired))) => true,
            (Some(call), Ok(Err(AuthError::Invalid))) => {
                call.expires_us.is_some_and(|e| e <= self.st.clock.now_us())
            }
            _ => false,
        }
    }

    /// The access of call media whose token expired: the session it came from.
    /// A session the store does not know (a custom validator's) counts as
    /// standing, as nobody can say more; the account is still looked at.
    async fn signed_in(&self) -> Access {
        let ours = self.st.tokens.trusts_store_sessions();
        let (d, u) = (self.device.clone(), self.user.clone());
        let found = blocking(&self.org.storage, move |s| {
            let s = sql(s);
            let stands = s.device_signed_in(&d, &u)?
                || (!ours && s.get_device(&d)?.is_none_or(|d| !d.revoked));
            Ok::<_, StoreError>(stands)
        })
        .await;
        match found {
            Ok(true) => self.person().await,
            Ok(false) => Access::Ended(CLOSE_TOKEN_REVOKED, Whose::Socket),
            Err(_) => Access::Unknown,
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

    /// Never before the interval is over (P 10.5), and close to it.
    #[test]
    fn sockets_that_fall_silent_together_are_pinged_together() {
        let keepalive = Duration::from_secs(60);
        // The ticks count from their first use: later than that, on a tick.
        let tick = Duration::from_secs(1);
        on_tick(Instant::now(), tick);
        let start = on_tick(Instant::now() + tick * 2, tick);
        let silent = |ms| start + Duration::from_millis(ms);
        let first = ping_at(silent(1), keepalive);
        for ms in [1, 2, 500, 999] {
            let at = ping_at(silent(ms), keepalive);
            assert_eq!(at, first);
            assert!(at >= silent(ms) + keepalive);
            assert!(at <= silent(ms) + keepalive + tick);
        }
        assert_eq!(ping_at(start, keepalive), start + keepalive);
        assert!(ping_at(silent(1001), keepalive) > first);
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
        assert_eq!(timeout(LIMIT / 2, asked).await, Ok(Standing::Unclear));
        // It takes part in no other read while that one goes on.
        let again = together.open("org", &storage, session(), &unread);
        assert_eq!(
            timeout(SHARED_LIMIT / 2, again).await,
            Ok(Standing::Unclear)
        );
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
            assert_eq!(s.await.unwrap(), Standing::Unclear);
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

    /// The event socket of a device asks first, and the media still ends
    /// within the minute.
    #[test]
    fn call_media_leaves_the_check_to_the_event_socket() {
        let every = crate::config::Config::new("http://x", ".").events_recheck;
        for late in 0..60 {
            let now = Instant::now() + Duration::from_millis(late * 97);
            let media = Schedule::in_call(every, now);
            for socket in 0..4 {
                let socket = Schedule::new(every, now, socket);
                assert!(socket.at() + socket.tick <= media.at());
            }
            let cut = LIMIT + Duration::from_secs(1);
            assert!(media.at() + cut <= now + Duration::from_secs(60));
        }
        let long_ago = Instant::now() - every * 2;
        let mut media = Schedule::in_call(every, long_ago);
        assert!(!media.put_off(long_ago));
        assert!(media.is_due());
        assert!(media.put_off(Instant::now() - every / 2));
        assert!(!media.is_due());
    }

    #[test]
    fn an_answer_counts_only_for_the_same_holder_and_nothing_stays_behind() {
        let together = Together::default();
        let who = |device: &str, token: &str| Holder {
            org: "o".into(),
            ws: "w".into(),
            user: "u".into(),
            device: device.into(),
            token: token.into(),
            ip: None,
        };
        let start = Instant::now();
        let later = start + Duration::from_secs(5);
        let mine = together.joined(who("d", "t"), start);
        let other = together.joined(who("e", "t"), start);
        together.stands(|| Some(who("d", "another")), later);
        assert_eq!(*mine.lock().unwrap(), start);
        together.stands(|| Some(who("d", "t")), later);
        assert_eq!(*mine.lock().unwrap(), later);
        assert_eq!(*other.lock().unwrap(), start);
        // An older answer takes nothing back.
        together.stands(|| Some(who("d", "t")), start);
        assert_eq!(*mine.lock().unwrap(), later);
        drop((mine, other));
        let _last = together.joined(who("f", "t"), start);
        assert_eq!(together.in_call.lock().unwrap().len(), 1);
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
