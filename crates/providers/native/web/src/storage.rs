//! Where the browser keeps the tokens and the account list: a string store
//! ([`KeyValue`]), `sessionStorage` in the page.
//!
//! Design section 7: the access token lives in memory only; `sessionStorage`
//! (gone with the tab) keeps the refresh token, so a reload renews instead of
//! signing in again. Nothing here logs or prints a token.

use std::collections::{HashMap, HashSet};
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

/// The storage name of the call key entry `entry` (what
/// `native::call_key_entry` gives), apart from every token entry.
fn call_key_name(entry: &WorkspaceKey) -> String {
    format!("parla.native.callkey.{}.{}", entry.provider.0, entry.id.0)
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
    /// The call key entries wiped by a sign-out of this page and not signed
    /// in again: no new seed is made for them, so a join in flight cannot
    /// bring a seed back after the wipe.
    wiped: Arc<Mutex<HashSet<String>>>,
    /// Call keys the tab could not keep, for the session of this page.
    session: SessionKeys,
}

type SessionKeys = Arc<Mutex<HashMap<String, Zeroizing<Vec<u8>>>>>;

impl WebSecrets {
    pub fn new(kv: Arc<dyn KeyValue>) -> WebSecrets {
        WebSecrets {
            kv,
            live: Arc::default(),
            wiped: Arc::default(),
            session: Arc::default(),
        }
    }

    /// Keeps the tokens of a new sign-in, which lets a call key be made again
    /// after a wipe (a token refresh, [`SecretStore::save`], does not).
    pub async fn save_signed_in(&self, ws: &WorkspaceKey, secret: &[u8]) -> Result<(), String> {
        self.save(ws, secret).await?;
        if let Ok(mut w) = self.wiped.lock() {
            w.remove(&call_key_name(&native::call_key_entry(ws)));
        }
        Ok(())
    }

    /// The store of the call identity keys (`native::NativeAccount::call_keys`):
    /// its own storage namespace, so no workspace id can alias a token entry.
    /// It shares the wipe of this value: deleting a workspace's tokens deletes
    /// its seed.
    pub fn call_keys(&self) -> WebCallKeys {
        WebCallKeys {
            kv: self.kv.clone(),
            wiped: self.wiped.clone(),
            session: self.session.clone(),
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
        // The call identity key of the workspace goes with its tokens, and
        // none is made again until the next sign-in.
        let seed = call_key_name(&native::call_key_entry(ws));
        if let Ok(mut w) = self.wiped.lock() {
            w.insert(seed.clone());
        }
        self.kv.remove(&seed);
        if let Ok(mut m) = self.session.lock() {
            m.remove(&seed);
        }
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The call identity keys of the tab (`native::SecretStore`, entries from
/// `native::call_key_entry`), kept as they are in the tab's storage beside the
/// refresh token. Its `Debug` shows nothing.
#[derive(Clone)]
pub struct WebCallKeys {
    kv: Arc<dyn KeyValue>,
    wiped: Arc<Mutex<HashSet<String>>>,
    session: SessionKeys,
}

impl std::fmt::Debug for WebCallKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebCallKeys").finish_non_exhaustive()
    }
}

impl SecretStore for WebCallKeys {
    fn load<'a>(
        &'a self,
        entry: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        let name = call_key_name(entry);
        let found = self
            .kv
            .get(&name)
            .map(|s| Zeroizing::new(s.into_bytes()))
            .or_else(|| {
                let m = self.session.lock().ok()?;
                m.get(&name).map(|v| Zeroizing::new(v.to_vec()))
            });
        Box::pin(std::future::ready(Ok(found)))
    }

    fn save<'a>(
        &'a self,
        entry: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        let name = call_key_name(entry);
        let signed_out = self.wiped.lock().map_or(true, |w| w.contains(&name));
        let done = if signed_out {
            // Refused: a sign-out came first.
            log::warn!("native web: no call identity key is made after a sign-out");
            Err("signed out".to_string())
        } else {
            match std::str::from_utf8(secret) {
                Ok(text) => {
                    if self.kv.set(&name, text).is_err() {
                        // The key lasts for this page's session; a reload
                        // after it makes another.
                        log::warn!("native web: the call identity key could not be kept");
                        if let Ok(mut m) = self.session.lock() {
                            m.insert(name, Zeroizing::new(secret.to_vec()));
                        }
                    }
                    Ok(())
                }
                Err(_) => Err("the secret is not text".to_string()),
            }
        };
        Box::pin(std::future::ready(done))
    }

    fn delete<'a>(&'a self, entry: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        let name = call_key_name(entry);
        self.kv.remove(&name);
        if let Ok(mut m) = self.session.lock() {
            m.remove(&name);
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
