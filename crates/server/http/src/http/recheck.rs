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
//! [`TokenValidator`]: parla_server_ext::TokenValidator

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use parla_server_ext::{AuthError, OrgContext};
use protocol::{CLOSE_TOKEN_EXPIRED, CLOSE_TOKEN_REVOKED};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::auth::validator::without_recording;
use crate::state::AppState;
use crate::store::{SocketSession, Storage, StoreError, blocking, sql};

/// How long one check may take, so that a slow validator cannot push the end
/// of a socket past the minute.
const LIMIT: Duration = Duration::from_secs(5);
/// How long of it the answer shared with other sockets may take. After it the
/// socket asks alone, so whatever holds up the others does not hold it up.
const SHARED_LIMIT: Duration = Duration::from_secs(1);
/// How long the first socket of a tick waits for the others.
const GATHER: Duration = Duration::from_millis(10);
/// The most sockets one read answers.
const MOST: usize = 256;

/// What a socket was opened with: all a check needs.
pub struct Subject<'a> {
    pub st: &'a Arc<AppState>,
    pub org: &'a OrgContext<dyn Storage>,
    pub ws: &'a str,
    pub user: &'a str,
    pub device: &'a str,
    pub bearer: &'a str,
    /// The hash of `bearer`, as the store knows it.
    pub hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Open,
    /// Access ended: the code to close the socket with.
    Ended(u16),
    /// No answer (the store failed, the validator is slow): no reason to sign
    /// anyone out, ask again soon.
    Unknown,
}

type Waiting = (SocketSession, oneshot::Sender<bool>);

/// The checks that fall due together, by organisation. An entry lives for
/// [`GATHER`], so this holds nothing for an idle socket.
#[derive(Default)]
pub(crate) struct Together(Mutex<HashMap<String, Vec<Waiting>>>);

impl Together {
    /// Whether the store calls the session plainly open. `false` also when it
    /// gave no answer within [`SHARED_LIMIT`].
    async fn open(
        self: &Arc<Self>,
        org: &str,
        storage: &Arc<dyn Storage>,
        s: SocketSession,
    ) -> bool {
        let (tx, rx) = oneshot::channel();
        let first = {
            let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let waiting = all.entry(org.to_owned()).or_default();
            waiting.push((s, tx));
            waiting.len() == 1
        };
        if first {
            // Its own task: the socket that came first may close meanwhile.
            let (me, org, storage) = (self.clone(), org.to_owned(), storage.clone());
            tokio::spawn(async move {
                tokio::time::sleep(GATHER).await;
                let mut waiting = {
                    let mut all = me.0.lock().unwrap_or_else(PoisonError::into_inner);
                    all.remove(&org).unwrap_or_default()
                };
                while !waiting.is_empty() {
                    let rest = waiting.split_off(waiting.len().min(MOST));
                    let some = std::mem::replace(&mut waiting, rest);
                    let storage = storage.clone();
                    tokio::task::spawn_blocking(move || answer(&storage, some));
                }
            });
        }
        matches!(tokio::time::timeout(SHARED_LIMIT, rx).await, Ok(Ok(true)))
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

    pub fn at(&self) -> Instant {
        self.at
    }

    pub fn is_due(&self) -> bool {
        self.at <= Instant::now()
    }

    /// Plans the check after one that starts now.
    pub fn started(&mut self) {
        self.at = on_tick(Instant::now() + self.every, self.tick);
    }

    /// The last check had no answer.
    pub fn retry(&mut self) {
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

impl Subject<'_> {
    /// Checks the socket. When access ended for the device or the person, the
    /// fan-out is told as the lost notice would have: their other sockets and
    /// their call media in this process end too.
    pub async fn access(&self) -> Access {
        tokio::time::timeout(LIMIT, async {
            if self.plainly_open().await {
                return Access::Open;
            }
            without_recording(self.ask()).await
        })
        .await
        .unwrap_or(Access::Unknown)
    }

    /// The answer shared with the sockets due at the same tick; a validator
    /// that decides more than the store does is always asked itself.
    async fn plainly_open(&self) -> bool {
        if self.device.is_empty() || !self.st.tokens.trusts_store_sessions() {
            return false;
        }
        let s = SocketSession {
            access_hash: self.hash.clone(),
            device: self.device.to_owned(),
            user: self.user.to_owned(),
            workspace: self.ws.to_owned(),
        };
        self.st
            .rechecks
            .open(&self.org.org_id, &self.org.storage, s)
            .await
    }

    async fn ask(&self) -> Access {
        let token = match self.validate().await {
            // A refresh replaces the access token, and the session goes on: so
            // does its socket. Anything else is asked twice, because the
            // built-in validator also says `Invalid` when the store fails.
            Err(AuthError::Invalid) => match self.token_replaced().await {
                Ok(true) => Ok(()),
                Ok(false) => self.validate().await,
                Err(_) => return Access::Unknown,
            },
            v => v,
        };
        match token {
            Ok(()) => {}
            Err(AuthError::Expired) => return Access::Ended(CLOSE_TOKEN_EXPIRED),
            Err(AuthError::Revoked | AuthError::Invalid) => {
                if !self.device.is_empty() {
                    let org = &self.org.org_id;
                    self.st
                        .fanout
                        .close_device(org, self.device, CLOSE_TOKEN_REVOKED);
                }
                return Access::Ended(CLOSE_TOKEN_REVOKED);
            }
        }
        self.person().await
    }

    /// Whether the token still stands for the person who opened the socket.
    async fn validate(&self) -> Result<(), AuthError> {
        let org = &self.org.org_id;
        let p = self.st.tokens.validate(org, self.bearer).await?;
        if p.user_id == self.user {
            Ok(())
        } else {
            Err(AuthError::Revoked)
        }
    }

    async fn token_replaced(&self) -> Result<bool, StoreError> {
        let hash = self.hash.clone();
        let (d, u) = (self.device.to_owned(), self.user.to_owned());
        blocking(&self.org.storage, move |s| {
            sql(s).access_token_replaced(&hash, &d, &u)
        })
        .await
    }

    /// The account and the membership, which a validator need not look at.
    async fn person(&self) -> Access {
        let (w, u) = (self.ws.to_owned(), self.user.to_owned());
        let found = blocking(&self.org.storage, move |s| {
            Ok::<_, StoreError>((sql(s).access_state(&u)?, s.workspace_role(&w, &u)?))
        })
        .await;
        let account_ended = match found {
            Ok((account, role)) => {
                // Held at the enrolment of a second factor: no socket either.
                if account.deactivated || account.must_enrol {
                    true
                } else if role.is_some() {
                    return Access::Open;
                } else {
                    false
                }
            }
            Err(StoreError::NotFound(_)) => true,
            Err(_) => return Access::Unknown,
        };
        if account_ended {
            let org = &self.org.org_id;
            self.st
                .fanout
                .close_user(org, self.user, CLOSE_TOKEN_REVOKED);
        }
        Access::Ended(CLOSE_TOKEN_REVOKED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{OpenOptions, SqliteStorage};

    /// Then the socket asks alone, well within the limit of its own check.
    #[tokio::test]
    async fn a_shared_answer_that_never_comes_holds_nobody_up() {
        let session = || SocketSession {
            access_hash: "h".into(),
            device: "d".into(),
            user: "u".into(),
            workspace: "w".into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let storage: Arc<dyn Storage> = Arc::new(
            SqliteStorage::open(dir.path().join("org.db"), OpenOptions::default()).unwrap(),
        );
        let together = Arc::new(Together::default());
        // Someone is first already, and their read never ends.
        let (tx, _rx) = oneshot::channel();
        let stuck = HashMap::from([("org".to_owned(), vec![(session(), tx)])]);
        *together.0.lock().unwrap() = stuck;
        let asked = together.open("org", &storage, session());
        let open = tokio::time::timeout(LIMIT / 2, asked).await;
        assert_eq!(open, Ok(false));
    }
}
