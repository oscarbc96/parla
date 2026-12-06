//! Where the browser keeps the tokens and the account list: a string store
//! ([`KeyValue`]), `sessionStorage` in the page.
//!
//! Design section 7: until the persistent, encrypted store comes with the site
//! copy, tokens live in `sessionStorage` (gone with the tab). Nothing here
//! logs or prints a token.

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

/// The tokens of each signed-in workspace (`native::SecretStore`).
#[derive(Clone)]
pub struct WebSecrets {
    kv: Arc<dyn KeyValue>,
}

impl WebSecrets {
    pub fn new(kv: Arc<dyn KeyValue>) -> WebSecrets {
        WebSecrets { kv }
    }
}

impl SecretStore for WebSecrets {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        let found = self
            .kv
            .get(&secret_key(ws))
            .map(|s| Zeroizing::new(s.into_bytes()));
        Box::pin(std::future::ready(Ok(found)))
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        // The stored form is JSON text (`native::encode_tokens`).
        let done = match std::str::from_utf8(secret) {
            Ok(text) => self.kv.set(&secret_key(ws), text),
            Err(_) => Err("the secret is not text".to_string()),
        };
        Box::pin(std::future::ready(done))
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        self.kv.remove(&secret_key(ws));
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
