//! Where the browser keeps the tokens and the account list: a string store
//! ([`KeyValue`]), `sessionStorage` in the page.
//!
//! Design section 7: the access token lives in memory only; `sessionStorage`
//! (gone with the tab) keeps the refresh token, so a reload renews instead of
//! signing in again. Nothing here logs or prints a token.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use native::SecretStore;
use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;
use zeroize::Zeroizing;

/// A string store with the shape of `Storage`.
pub trait KeyValue: Send + Sync + 'static {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn remove(&self, key: &str);
}

/// In memory: host tests and previews.
#[derive(Default)]
pub struct MemoryKeyValue {
    items: Mutex<HashMap<String, String>>,
}

impl KeyValue for MemoryKeyValue {
    fn get(&self, key: &str) -> Option<String> {
        self.items.lock().ok()?.get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.items
            .lock()
            .map_err(|_| "storage unavailable".to_string())?
            .insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn remove(&self, key: &str) {
        if let Ok(mut m) = self.items.lock() {
            m.remove(key);
        }
    }
}

fn secret_key(ws: &WorkspaceKey) -> String {
    format!("parla.native.secret.{}.{}", ws.provider.0, ws.id.0)
}

/// The tokens of each signed-in workspace (`native::SecretStore`). The tab's
/// storage gets the refresh token only; the full set stays in this value's
/// memory (shared by its clones) until it is replaced or deleted.
#[derive(Clone)]
pub struct WebSecrets {
    kv: Arc<dyn KeyValue>,
    live: Arc<Mutex<HashMap<String, Zeroizing<Vec<u8>>>>>,
}

impl WebSecrets {
    pub fn new(kv: Arc<dyn KeyValue>) -> WebSecrets {
        WebSecrets {
            kv,
            live: Arc::default(),
        }
    }

    /// The stored form without the access token (`access` is the empty
    /// string: a reloaded page renews on first use).
    fn persisted(secret: &[u8]) -> Result<Zeroizing<String>, String> {
        let (_, refresh) = native::decode_tokens(secret)?;
        let mut v = serde_json::json!({ "v": 1, "access": "" });
        if let Some(r) = refresh {
            v["refresh"] = serde_json::Value::String(r.to_string());
        }
        Ok(Zeroizing::new(v.to_string()))
    }
}

impl std::fmt::Debug for WebSecrets {
    /// No entry, not even a count: a secret never shows in a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSecrets").finish_non_exhaustive()
    }
}

/// Whether `ws` is the call identity entry of a workspace
/// (`native::call_key_entry`), which is kept as it is, not as tokens.
fn is_call_key(ws: &WorkspaceKey) -> bool {
    ws.id.0.ends_with(CALL_KEY_SUFFIX)
}

const CALL_KEY_SUFFIX: &str = "#call-identity";

impl SecretStore for WebSecrets {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        let key = secret_key(ws);
        let live = self
            .live
            .lock()
            .ok()
            .and_then(|m| m.get(&key).map(|v| Zeroizing::new(v.to_vec())));
        let found = live.or_else(|| self.kv.get(&key).map(|s| Zeroizing::new(s.into_bytes())));
        Box::pin(std::future::ready(Ok(found)))
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        // The stored form is JSON text (`native::encode_tokens`).
        let key = secret_key(ws);
        let done = match std::str::from_utf8(secret) {
            // The call identity key: the tab's storage keeps it as it is,
            // as it keeps the refresh token, and it goes with the tokens.
            Ok(text) if is_call_key(ws) => self.kv.set(&key, text),
            Ok(_) => Self::persisted(secret).and_then(|text| {
                self.kv.set(&key, &text)?;
                self.live
                    .lock()
                    .map_err(|_| "storage unavailable".to_string())?
                    .insert(key, Zeroizing::new(secret.to_vec()));
                Ok(())
            }),
            Err(_) => Err("the secret is not text".to_string()),
        };
        Box::pin(std::future::ready(done))
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        let key = secret_key(ws);
        if let Ok(mut m) = self.live.lock() {
            m.remove(&key);
        }
        self.kv.remove(&key);
        // The call identity key of the workspace goes with its tokens.
        if !is_call_key(ws) {
            self.kv.remove(&secret_key(&native::call_key_entry(ws)));
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

/// One signed-in workspace; no secret in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAccount {
    pub workspace: String,
    pub name: String,
    /// The server address the person typed (or the page's own origin).
    pub address: String,
    pub user_id: String,
    /// The issuer's revocation endpoint, so signing out can revoke the
    /// refresh token (absent when the issuer offers none).
    #[serde(default)]
    pub revocation_endpoint: Option<String>,
    /// The OAuth client the tokens were issued to (the server's
    /// `auth.web_client_id`), for the revocation; absent: `parla-web`.
    #[serde(default)]
    pub client_id: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Index {
    #[serde(default)]
    accounts: Vec<WebAccount>,
}

const INDEX_KEY: &str = "parla.native.accounts";

/// The account list, the web counterpart of the desktop's index file.
#[derive(Clone)]
pub struct WebAccounts {
    kv: Arc<dyn KeyValue>,
}

impl WebAccounts {
    pub fn new(kv: Arc<dyn KeyValue>) -> WebAccounts {
        WebAccounts { kv }
    }

    /// The accounts; an unreadable list is an empty one.
    pub fn list(&self) -> Vec<WebAccount> {
        self.kv
            .get(INDEX_KEY)
            .and_then(|s| serde_json::from_str::<Index>(&s).ok())
            .unwrap_or_default()
            .accounts
    }

    fn put(&self, accounts: Vec<WebAccount>) -> Result<(), String> {
        let text = serde_json::to_string(&Index { accounts }).map_err(|e| e.to_string())?;
        self.kv.set(INDEX_KEY, &text)
    }

    /// Adds `account`, or replaces the one of the same workspace.
    pub fn upsert(&self, account: WebAccount) -> Result<(), String> {
        let mut list = self.list();
        match list.iter_mut().find(|a| a.workspace == account.workspace) {
            Some(slot) => *slot = account,
            None => list.push(account),
        }
        self.put(list)
    }

    pub fn remove(&self, workspace: &str) -> Result<(), String> {
        let mut list = self.list();
        list.retain(|a| a.workspace != workspace);
        self.put(list)
    }
}
