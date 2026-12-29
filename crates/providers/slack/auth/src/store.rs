//! Credential storage. The trait keeps tests off the real OS keychain.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;
use sign_in::{Keychain, KeychainError};
use slack_api::{SessionCookie, XoxcToken};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::AuthError;

/// Everything needed to talk to one workspace. `Debug` redacts both secrets.
#[derive(Debug)]
pub struct WorkspaceCredentials {
    pub workspace: WorkspaceKey,
    pub user_id: String,
    pub url: Url,
    pub token: XoxcToken,
    pub cookie: SessionCookie,
}

pub trait CredentialStore {
    fn save(&self, c: &WorkspaceCredentials) -> impl Future<Output = Result<(), AuthError>>;
    fn load(
        &self,
        ws: &WorkspaceKey,
    ) -> impl Future<Output = Result<Option<WorkspaceCredentials>, AuthError>>;
    fn delete(&self, ws: &WorkspaceKey) -> impl Future<Output = Result<(), AuthError>>;
}

/// Keychain entry URL for a workspace: one item per team, named by the helper
/// every provider shares.
pub fn entry_url(ws: &WorkspaceKey) -> String {
    ws.keychain_url()
}

#[derive(Serialize)]
struct WireOut<'a> {
    v: u32,
    token: &'a str,
    cookie: &'a str,
    url: &'a str,
}

/// Only the version, which every format has.
#[derive(Deserialize)]
struct WireVersion {
    v: u32,
}

#[derive(Deserialize)]
struct WireIn {
    token: String,
    cookie: String,
    url: String,
}

/// Serializes the secret payload into a buffer that is zeroized on drop.
pub fn encode_credentials(c: &WorkspaceCredentials) -> Zeroizing<Vec<u8>> {
    let cookie = Zeroizing::new(c.cookie.header_value());
    let bytes = serde_json::to_vec(&WireOut {
        v: 1,
        token: c.token.expose(),
        cookie: &cookie,
        url: c.url.as_str(),
    })
    .expect("plain strings always serialize");
    Zeroizing::new(bytes)
}

/// Inverse of [`encode_credentials`]. Errors never include the payload. One that
/// can never be used is [`AuthError::Damaged`]; one of another version is not,
/// because a newer app can read it.
pub fn decode_credentials(
    ws: &WorkspaceKey,
    user_id: &str,
    bytes: &[u8],
) -> Result<WorkspaceCredentials, AuthError> {
    let version: WireVersion = serde_json::from_slice(bytes).map_err(|_| AuthError::Damaged)?;
    if version.v != 1 {
        return Err(AuthError::Keychain(
            "unsupported stored credentials version".to_string(),
        ));
    }
    let mut w: WireIn = serde_json::from_slice(bytes).map_err(|_| AuthError::Damaged)?;
    let out = (|| {
        Ok(WorkspaceCredentials {
            workspace: ws.clone(),
            user_id: user_id.to_string(),
            url: Url::parse(&w.url)
                .ok()
                .filter(crate::is_workspace_url)
                .ok_or(AuthError::Damaged)?,
            token: XoxcToken::parse(&w.token).map_err(|_| AuthError::Damaged)?,
            cookie: SessionCookie::parse(&w.cookie).map_err(|_| AuthError::Damaged)?,
        })
    })();
    w.token.zeroize();
    w.cookie.zeroize();
    out
}

/// One stored entry: the account label and the encoded secret payload.
type StoredItem = (String, Zeroizing<Vec<u8>>);

/// In-memory store for tests and previews. Holds the same encoded payload the
/// keychain would.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<WorkspaceKey, StoredItem>>,
}

impl CredentialStore for MemoryStore {
    async fn save(&self, c: &WorkspaceCredentials) -> Result<(), AuthError> {
        self.items.lock().unwrap().insert(
            c.workspace.clone(),
            (c.user_id.clone(), encode_credentials(c)),
        );
        Ok(())
    }

    async fn load(&self, ws: &WorkspaceKey) -> Result<Option<WorkspaceCredentials>, AuthError> {
        let items = self.items.lock().unwrap();
        items
            .get(ws)
            .map(|(user, bytes)| decode_credentials(ws, user, bytes))
            .transpose()
    }

    async fn delete(&self, ws: &WorkspaceKey) -> Result<(), AuthError> {
        self.items.lock().unwrap().remove(ws);
        Ok(())
    }
}

/// The OS keychain through the host's neutral [`Keychain`]. The desktop host
/// backs it with the platform credentials API, which tests do not reach, so the
/// real path is covered by an ignored smoke test only.
pub struct KeychainStore<K> {
    keychain: K,
}

impl<K: Keychain> KeychainStore<K> {
    pub fn new(keychain: K) -> KeychainStore<K> {
        KeychainStore { keychain }
    }
}

fn keychain_err(e: KeychainError) -> AuthError {
    match e {
        KeychainError::Damaged => AuthError::Damaged,
        KeychainError::Failed(text) => AuthError::Keychain(text),
    }
}

impl<K: Keychain> CredentialStore for KeychainStore<K> {
    async fn save(&self, c: &WorkspaceCredentials) -> Result<(), AuthError> {
        let url = entry_url(&c.workspace);
        let payload = encode_credentials(c);
        self.keychain
            .write(&url, &c.user_id, &payload)
            .await
            .map_err(keychain_err)
    }

    async fn load(&self, ws: &WorkspaceKey) -> Result<Option<WorkspaceCredentials>, AuthError> {
        let url = entry_url(ws);
        let found = self.keychain.read(&url).await.map_err(keychain_err)?;
        let Some((user, bytes)) = found else {
            return Ok(None);
        };
        let bytes = Zeroizing::new(bytes);
        decode_credentials(ws, &user, &bytes).map(Some)
    }

    async fn delete(&self, ws: &WorkspaceKey) -> Result<(), AuthError> {
        let url = entry_url(ws);
        self.keychain.delete(&url).await.map_err(keychain_err)
    }
}
