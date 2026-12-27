//! The check of an open event socket (protocol 5.7, "Sockets"): whether its
//! token and its person would still be let in.
//!
//! A revocation closes the sockets it ends at once, but only those of the
//! process that took it, and not one that was still being opened. So every
//! socket asks again now and then, as one more deadline of the socket (no
//! task, no timer of its own). The answer comes from the [`TokenValidator`],
//! so whatever refuses the next request also ends the socket.
//!
//! [`TokenValidator`]: parla_server_ext::TokenValidator

use std::sync::Arc;
use std::time::Duration;

use parla_server_ext::{AuthError, OrgContext};
use protocol::{CLOSE_TOKEN_EXPIRED, CLOSE_TOKEN_REVOKED};
use tokio::time::Instant;

use crate::auth::tokens::sha256_hex;
use crate::auth::validator::without_recording;
use crate::state::AppState;
use crate::store::{Storage, StoreError, blocking, sql};

/// How long one check may take, so that a slow validator cannot push the end
/// of a socket past the minute.
const LIMIT: Duration = Duration::from_secs(5);

/// What a socket was opened with: all a check needs.
pub struct Subject<'a> {
    pub st: &'a Arc<AppState>,
    pub org: &'a OrgContext<dyn Storage>,
    pub ws: &'a str,
    pub user: &'a str,
    pub device: &'a str,
    pub bearer: &'a str,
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

/// When a socket is checked next.
pub struct Schedule {
    every: Duration,
    at: Instant,
}

impl Schedule {
    /// The first check of a socket opened at `opened`. The interval is up to a
    /// fifth shorter than `every`, by socket: many sockets opened together (a
    /// restart) do not ask together for ever.
    pub fn new(every: Duration, opened: Instant, socket: u64) -> Self {
        let every = every.mul_f64(1.0 - (socket % 16) as f64 / 80.0);
        Self {
            every,
            at: opened + every,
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
        self.at = Instant::now() + self.every;
    }

    /// The last check had no answer.
    pub fn retry(&mut self) {
        self.at = Instant::now() + self.every / 4;
    }
}

impl Subject<'_> {
    /// Checks the socket. When access ended for the device or the person, the
    /// fan-out is told as the lost notice would have: their other sockets and
    /// their call media in this process end too.
    pub async fn access(&self) -> Access {
        tokio::time::timeout(LIMIT, without_recording(self.ask()))
            .await
            .unwrap_or(Access::Unknown)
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
        let hash = sha256_hex(self.bearer);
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
