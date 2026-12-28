//! Where an account's tokens live. The app supplies the store (the OS
//! keychain in a release build, the development file in a debug build, the
//! same stores the other providers use); this crate only says what to keep.
//! Nothing here logs or prints a token.

use std::collections::HashMap;
use std::sync::Mutex;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;
use zeroize::{Zeroize, Zeroizing};

use crate::auth::Tokens;

/// One opaque secret per account. Errors are fixed texts, never the secret.
pub trait SecretStore: Send + Sync {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>>;
    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>>;
    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>>;

    /// [`Self::delete`] when the person removes the workspace. A host may try
    /// harder here than anywhere else: signing in never calls it.
    fn delete_for_removal<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        self.delete(ws)
    }
}

/// The keychain item of an account's secret: one per workspace, named by the
/// helper every provider shares. Hosts that keep the secret in an OS keychain
/// use this url and [`KEYCHAIN_ACCOUNT`].
pub fn keychain_url(ws: &WorkspaceKey) -> String {
    ws.keychain_url()
}

/// The account label of those keychain items.
pub const KEYCHAIN_ACCOUNT: &str = "parla";

/// The secrets in the host's OS keychain, one item per account at
/// [`keychain_url`] under [`KEYCHAIN_ACCOUNT`], so every host lays them out
/// alike. Modelled on `slack_auth::KeychainStore`; the keychain must be an
/// [`sign_in::ImmediateKeychain`] because `SecretStore` futures are `Send`
/// (a keychain that hops to a UI thread keeps its own `SecretStore`). Errors are
/// the keychain's own text, never the secret, and the secret is zeroized.
#[cfg(feature = "desktop")]
pub struct KeychainSecrets<K> {
    keychain: K,
}

#[cfg(feature = "desktop")]
impl<K: sign_in::ImmediateKeychain> KeychainSecrets<K> {
    pub fn new(keychain: K) -> Self {
        Self { keychain }
    }
}

/// The result of a keychain call that must already be ready.
#[cfg(feature = "desktop")]
fn settled<T>(
    call: impl std::future::Future<Output = Result<T, sign_in::KeychainError>>,
) -> Result<T, String> {
    use futures::FutureExt;
    match call.now_or_never() {
        Some(done) => done.map_err(|e| e.to_string()),
        None => Err("keychain did not answer".to_string()),
    }
}

#[cfg(feature = "desktop")]
impl<K: sign_in::ImmediateKeychain> SecretStore for KeychainSecrets<K> {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        let found = settled(self.keychain.read(&keychain_url(ws)))
            .map(|f| f.map(|(_, secret)| Zeroizing::new(secret)));
        Box::pin(std::future::ready(found))
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        let done = settled(
            self.keychain
                .write(&keychain_url(ws), KEYCHAIN_ACCOUNT, secret),
        );
        Box::pin(std::future::ready(done))
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        let done = settled(self.keychain.delete(&keychain_url(ws)));
        Box::pin(std::future::ready(done))
    }
}

/// An in-memory store (tests and previews).
#[derive(Default)]
pub struct MemorySecrets {
    items: Mutex<HashMap<WorkspaceKey, Zeroizing<Vec<u8>>>>,
}

impl SecretStore for MemorySecrets {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        let found = self
            .items
            .lock()
            .map(|m| m.get(ws).map(|v| Zeroizing::new(v.to_vec())))
            .map_err(|_| "secret store unavailable".to_string());
        Box::pin(std::future::ready(found))
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        let done = self
            .items
            .lock()
            .map(|mut m| {
                m.insert(ws.clone(), Zeroizing::new(secret.to_vec()));
            })
            .map_err(|_| "secret store unavailable".to_string());
        Box::pin(std::future::ready(done))
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        let done = self
            .items
            .lock()
            .map(|mut m| {
                m.remove(ws);
            })
            .map_err(|_| "secret store unavailable".to_string());
        Box::pin(std::future::ready(done))
    }
}

#[derive(Serialize)]
struct WireOut<'a> {
    v: u32,
    access: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh: Option<&'a str>,
}

#[derive(Deserialize)]
struct WireIn {
    v: u32,
    access: String,
    #[serde(default)]
    refresh: Option<String>,
}

/// The stored form of a set of tokens, zeroized on drop.
pub fn encode(t: &Tokens) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(
        serde_json::to_vec(&WireOut {
            v: 1,
            access: &t.access,
            refresh: t.refresh.as_deref(),
        })
        .expect("plain strings always serialize"),
    )
}

/// Inverse of [`encode`]: the access token and the refresh token. Errors never
/// include the payload.
pub fn decode(bytes: &[u8]) -> Result<(Zeroizing<String>, Option<Zeroizing<String>>), String> {
    let mut w: WireIn = serde_json::from_slice(bytes)
        .map_err(|_| "stored credentials are unreadable".to_string())?;
    let out = if w.v == 1 {
        Ok((
            Zeroizing::new(std::mem::take(&mut w.access)),
            w.refresh.take().map(Zeroizing::new),
        ))
    } else {
        Err("unsupported stored credentials version".to_string())
    };
    w.access.zeroize();
    if let Some(r) = &mut w.refresh {
        r.zeroize();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(refresh: Option<&str>) -> Tokens {
        Tokens {
            access: "a".repeat(32),
            refresh: refresh.map(str::to_owned),
            expires_in: Some(3600),
            device_id: Some("dev".into()),
            user_id: None,
        }
    }

    #[test]
    fn tokens_round_trip_without_the_extras() {
        let (a, r) = decode(&encode(&tokens(Some(&"r".repeat(32))))).unwrap();
        assert_eq!(a.as_str(), "a".repeat(32));
        assert_eq!(
            r.as_deref().map(String::as_str),
            Some("r".repeat(32).as_str())
        );
        let (_, none) = decode(&encode(&tokens(None))).unwrap();
        assert!(none.is_none());
    }

    #[test]
    fn unreadable_payloads_name_nothing() {
        let e = decode(b"{\"v\":2,\"access\":\"secret-value\"}").unwrap_err();
        assert!(!e.contains("secret-value"));
        let e = decode(b"not json secret-value").unwrap_err();
        assert!(!e.contains("secret-value"));
    }

    #[test]
    fn memory_store_keeps_deletes_and_forgets() {
        let s = MemorySecrets::default();
        let ws = WorkspaceKey::new("native", "w");
        futures::executor::block_on(async {
            assert!(s.load(&ws).await.unwrap().is_none());
            s.save(&ws, b"x").await.unwrap();
            assert_eq!(s.load(&ws).await.unwrap().unwrap().as_slice(), b"x");
            s.delete(&ws).await.unwrap();
            assert!(s.load(&ws).await.unwrap().is_none());
        });
    }
}
