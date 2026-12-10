//! The neutral OS-keychain seam. A provider that stores credentials takes a
//! [`Keychain`] instead of a UI-toolkit handle; the desktop host supplies the
//! implementation (`sign_in_api::GpuiKeychain`). Futures are not `Send`: the
//! host's keychain handle lives on the UI thread.

use std::fmt;
use std::future::Future;

/// A keychain failure, as text. It never carries the stored secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeychainError(pub String);

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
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
