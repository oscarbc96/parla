//! Extension seams of the Parla server: the traits other crates implement to
//! change server behaviour without forking it (spec section 11).
//!
//! This crate knows `protocol` and nothing about storage engines. Seams
//! that must hand the server a storage handle are generic over the handle
//! type `S` (the server uses `dyn Storage`), so the storage trait can stay in
//! the server crate with its SQLite types.

pub mod auth;
pub mod blob;
pub mod bus;
pub mod conversations;
pub mod hooks;
pub mod jobs;
pub mod keys;
pub mod media;
pub mod policy;
pub mod presence;
pub mod push;
pub mod redirect;
pub mod router;

mod actions;

pub use actions::{
    ActionCursor, ActionError, ActionLog, ActionPage, ActionRecord, Actor, NewAction, Outcome,
    Target,
};
pub use auth::{Authenticator, SignIn};
pub use blob::{ArchiveWriter, BlobBody, BlobError, BlobPut, BlobRead, BlobStore, HEAD_BYTES};
pub use bus::{Bus, BusSink};
pub use conversations::ConversationHome;
pub use hooks::{EventObserver, HookContext, MessageChange, MessageHook, ObservedEvent, Rejection};
pub use jobs::{JOB_CLASSES, JobSchedule, JobSource};
pub use keys::{DataKey, KeyError, KeyProvider, NoKeys};
pub use media::{
    MediaAccess, MediaError, MediaJoin, MediaJoinRequest, MediaLimits, MediaRights, MediaServer,
    MediaSink, MediaTransport, NoMedia,
};
pub use policy::{PolicyContext, PolicyProvider, RolePolicies};
pub use presence::{PresenceSink, PresenceSource};
pub use push::{NoPush, PushError, PushOutcome, PushRequest, PushSender};
pub use redirect::{
    AccountError, NewAccount, PendingSignIn, RedirectSignIn, RedirectStart, RedirectTo,
    SignInServer, StartFailed,
};
pub use router::{ExtRequest, RouterExt};

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;

use protocol::Id;

/// A boxed, sendable future (async methods in object-safe traits).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The organisation a request belongs to: its id and storage handle. One
/// organisation is one database (spec 5.2).
pub struct OrgContext<S: ?Sized> {
    pub org_id: Id,
    pub storage: Arc<S>,
}

impl<S: ?Sized> Clone for OrgContext<S> {
    fn clone(&self) -> Self {
        Self {
            org_id: self.org_id.clone(),
            storage: self.storage.clone(),
        }
    }
}

/// Maps a request to an organisation (spec 5.3 step 2).
///
/// The defaults of `resolve_id`, `org_ids` and `public_url` suit a resolver of
/// one organisation only. A resolver that serves more than one organisation
/// must implement all three; the server checks at start that they agree
/// (every listed id resolves by id, each organisation has its own public URL)
/// and refuses to start otherwise.
pub trait OrgResolver<S: ?Sized>: Send + Sync + 'static {
    /// `host` is the request's `Host` header, `path` the request path as
    /// received. `None` answers `404`.
    fn resolve(&self, host: Option<&str>, path: &str) -> Option<OrgContext<S>>;

    /// The organisation with this id, for work that does not come from a
    /// request (scheduled jobs, timers, mail delivery). `None` when the
    /// resolver does not know it (any more). The default knows the one
    /// organisation `resolve(None, "/")` answers.
    fn resolve_id(&self, org_id: &str) -> Option<OrgContext<S>> {
        self.resolve(None, "/").filter(|o| o.org_id == org_id)
    }

    /// The ids of the organisations this resolver serves now, for work that
    /// has to visit each one (timers, seeding of recurring jobs). Must be
    /// quick and bounded. The default is the one organisation of
    /// `resolve(None, "/")`.
    fn org_ids(&self) -> Vec<Id> {
        self.resolve(None, "/")
            .map(|o| o.org_id)
            .into_iter()
            .collect()
    }

    /// The public URL of the organisation, with any path prefix: where links
    /// in mail point, the issuer of sign-in answers and the origin of passkeys.
    /// `None` uses the process's configured `public_url`.
    fn public_url(&self, _org_id: &str) -> Option<String> {
        None
    }
}

/// Who a valid bearer token stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    pub user_id: Id,
    pub device_id: Id,
    /// Space separated scopes (`chat`, `admin`, `read`; protocol 5.3).
    pub scope: String,
    /// When the token stops being valid (microseconds since the Unix epoch);
    /// `None` for tokens that do not expire. An open socket closes then.
    pub expires_us: Option<u64>,
}

impl Principal {
    /// True when the scope lets the holder change things.
    pub fn can_write(&self) -> bool {
        self.scope
            .split_whitespace()
            .any(|s| s == "chat" || s == "admin")
    }
}

/// Why a token was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// Unknown or malformed token.
    Invalid,
    /// Known but expired: the client refreshes and retries once.
    Expired,
    /// Known but revoked: the session is over.
    Revoked,
}

/// What discovery says about sign-in (`auth.methods`, `auth.dev_tokens`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthDescription {
    pub methods: Vec<String>,
    pub dev_tokens: bool,
}

/// What the server knows about one check of a token
/// ([`TokenValidator::validate_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckContext {
    /// The client's address: the peer, or what a trusted proxy says it is.
    /// IPv4-mapped IPv6 is given as IPv4. For a re-check, the address of the
    /// request that opened the socket or joined the call.
    ///
    /// `None` when the client is unknown: a trusted proxy did not name it. It
    /// is never that proxy's own address. A rule by address has to decide what
    /// `None` means; refusing is the safe choice. The address is only as good
    /// as the proxy set-up: "Client address" in `docs/server/operations.md`.
    pub client_ip: Option<IpAddr>,
    /// The server looks after an open connection by itself: nobody used the
    /// token, so do not record it as activity. `false` for a request and for
    /// the opening of a socket.
    pub recheck: bool,
}

impl CheckContext {
    /// Someone at `client_ip` uses the token.
    pub fn of_use(client_ip: Option<IpAddr>) -> Self {
        Self {
            client_ip,
            recheck: false,
        }
    }

    /// The server checks a connection opened from `client_ip` again.
    pub fn of_recheck(client_ip: Option<IpAddr>) -> Self {
        Self {
            client_ip,
            recheck: true,
        }
    }
}

/// Decides whether a bearer token is valid, and for whom (spec 5.3 step 3).
pub trait TokenValidator: Send + Sync + 'static {
    /// `org` is the organisation id the request resolved to. The regular check
    /// of an open socket waits for the answer and does not repeat the call, so
    /// give whatever you ask in turn a time limit.
    fn validate<'a>(
        &'a self,
        org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>>;

    /// `validate`, told where the client is and whether the token is being
    /// used. The server calls only this one; the default asks `validate`. A
    /// validator that wraps another passes the context on.
    fn validate_with<'a>(
        &'a self,
        org: &'a str,
        bearer: &'a str,
        _context: CheckContext,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        self.validate(org, bearer)
    }

    fn describe(&self) -> AuthDescription;

    /// Whether this validator says yes to every session the server's own store
    /// calls open. Then the regular check of open sockets asks the store for
    /// many of them at once, and this validator only about the others. Leave
    /// it `false` unless `validate` adds nothing to the store's answer.
    fn trusts_store_sessions(&self) -> bool {
        false
    }
}
