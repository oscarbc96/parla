//! The neutral OS-keychain seam. A provider that stores credentials takes a
//! [`Keychain`] instead of a UI-toolkit handle; the desktop host supplies the
//! implementation (`sign_in_api::GpuiKeychain`). Futures are not `Send`: the
//! host's keychain handle lives on the UI thread.

use std::fmt;
use std::future::Future;

/// A keychain failure. It never carries the stored secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeychainError {
    /// The entry is there and can never be read again (its bytes are broken or
    /// its key is gone). Only a host that is sure of that says so: a store that
    /// is locked, denied or failing for any other reason is [`Self::Failed`].
    Damaged,
    /// Any other failure, as text.
    Failed(String),
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Damaged => f.write_str("the stored entry is damaged"),
            Self::Failed(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for KeychainError {}

/// One entry per `url`: an account name and a secret payload.
pub trait Keychain {
    /// The `(account, secret)` stored under `url`, or `None`.
    fn read(
        &self,
        url: &str,
    ) -> impl Future<Output = Result<Option<(String, Vec<u8>)>, KeychainError>>;

    /// Stores `secret` for `account` under `url`, replacing any entry.
    fn write(
        &self,
        url: &str,
        account: &str,
        secret: &[u8],
    ) -> impl Future<Output = Result<(), KeychainError>>;

    /// Removes the entry under `url`.
    fn delete(&self, url: &str) -> impl Future<Output = Result<(), KeychainError>>;
}

/// A [`Keychain`] that is `Send + Sync` and answers without ever suspending:
/// each call is a plain synchronous platform call wrapped in an `async fn`
/// (the mobile bridge's callback keychain). [`Keychain`] futures are not `Send`,
/// so a provider store behind a `Send` future
/// can only sit over a keychain that promises this;
/// it polls each call once and treats a pending one as a failure. A keychain
/// that hops to another thread (the desktop's GPUI one) does not implement it.
pub trait ImmediateKeychain: Keychain + Send + Sync {}
