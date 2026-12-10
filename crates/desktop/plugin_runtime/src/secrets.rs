//! The plugin secrets store: one entry per plugin and key in the OS keychain
//! (release builds) or the development credentials file (debug builds, the
//! same split the workspace credentials use).
//!
//! - Keychain entries are named by URL `parla://plugin/<id>/<key>`, username
//!   `parla`, like the store keys' `parla://store/...`, through the backends
//!   the app shares (`app_core::secret_store`).
//! - The names of a plugin's keys are tracked in a small index entry
//!   (`parla://plugin/<id>`, a JSON array), so `remove_all` works. At most
//!   [`MAX_KEYS`] names are kept.
//! - Values are [`SecretText`]: wiped on drop, redacted in `Debug`, and never
//!   part of an error or a log line.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use client_plugin_host::install::PluginSecrets;
use client_plugin_host::manifest::PluginId;
use domain::SecretText;
use futures::future::BoxFuture;
use gpui::App;

use app_core::dev_credentials::DevFile;
use app_core::secret_store::{DevFileSecrets, KeychainSecrets, RawError, RawSecrets, SecretBytes};

/// Most key names one plugin may have (the index stays small).
pub const MAX_KEYS: usize = 32;
/// Longest key name.
const MAX_KEY_BYTES: usize = 64;

/// The app's secrets store, behind one object-safe trait so tests script it.
pub trait Secrets: Send + Sync + 'static {
    fn get<'a>(
        &'a self,
        plugin: &str,
        key: &str,
    ) -> BoxFuture<'a, Result<Option<SecretText>, String>>;
    fn set<'a>(
        &'a self,
        plugin: &str,
        key: &str,
        value: SecretText,
    ) -> BoxFuture<'a, Result<(), String>>;
    fn delete<'a>(&'a self, plugin: &str, key: &str) -> BoxFuture<'a, Result<(), String>>;
    /// The plugin's key names, sorted; never the values.
    fn keys<'a>(&'a self, plugin: &str) -> BoxFuture<'a, Result<Vec<String>, String>>;
    /// Every secret of `plugin` and its index ("Delete all data").
    fn remove_all<'a>(&'a self, plugin: &str) -> BoxFuture<'a, Result<(), String>>;
}

/// `parla://plugin/<id>/<key>`, the keychain entry of one secret.
pub fn entry_url(plugin: &str, key: &str) -> String {
    format!("parla://plugin/{plugin}/{key}")
}

/// `parla://plugin/<id>`, the index of the plugin's key names.
pub fn index_url(plugin: &str) -> String {
    format!("parla://plugin/{plugin}")
}

/// A plugin id (as the manifest rules spell it) and a key name
/// (`[a-z0-9_-]`, at most 64 bytes): both end up in a keychain URL.
fn check_names(plugin: &str, key: &str) -> Result<(), String> {
    if PluginId::parse(plugin).is_none() {
        return Err("invalid plugin id".into());
    }
    if key.is_empty()
        || key.len() > MAX_KEY_BYTES
        || !key.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
        })
    {
        return Err("invalid secret key".into());
    }
    Ok(())
}

/// A backend failure in the words the plugin host has always logged.
fn raw_error(e: RawError, writing: bool) -> String {
    match e {
        RawError::DevRead if !writing => "cannot read the development credentials file".to_owned(),
        RawError::DevRead | RawError::DevWrite => {
            "cannot write the development credentials file".to_owned()
        }
        RawError::Keychain(e) => format!("keychain: {e}"),
        RawError::Unavailable => unavailable(),
    }
}

/// The shared per-URL backend (`app_core::secret_store`), with the plugin
/// store's error strings.
struct Raw(Arc<dyn RawSecrets>);

impl Raw {
    async fn get(&self, url: &str) -> Result<Option<SecretBytes>, String> {
        self.0.read(url).await.map_err(|e| raw_error(e, false))
    }

    async fn put(&self, url: &str, value: &[u8]) -> Result<(), String> {
        self.0
            .write(url, value)
            .await
            .map_err(|e| raw_error(e, true))
    }

    async fn delete(&self, url: &str) -> Result<(), String> {
        self.0.delete(url).await.map_err(|e| raw_error(e, true))
    }
}

/// The plugin secrets of the app, in the keychain or the development file.
pub struct PluginSecretStore {
    raw: Raw,
}

impl PluginSecretStore {
    /// Debug builds, `PARLA_DEV_USE_KEYCHAIN` unset: the JSON file.
    pub fn dev(file: Arc<DevFile>) -> Self {
        Self::on(Arc::new(DevFileSecrets(file)))
    }

    /// Release builds (and an opted-in debug build): the keychain.
    pub fn keychain(cx: &mut App) -> Self {
        Self::on(Arc::new(KeychainSecrets::new(cx)))
    }

    /// Any backend (tests use `secret_store::MemoryKeychain`).
    pub fn on(raw: Arc<dyn RawSecrets>) -> Self {
        Self { raw: Raw(raw) }
    }

    /// The plugin's key names from its index entry.
    pub async fn keys(&self, plugin: &str) -> Result<Vec<String>, String> {
        let url = index_url(plugin);
        let Some(bytes) = self.raw.get(&url).await? else {
            return Ok(Vec::new());
        };
        let mut keys: Vec<String> = serde_json::from_slice(&bytes).unwrap_or_default();
        keys.retain(|k| check_names(plugin, k).is_ok());
        keys.sort();
        keys.dedup();
        keys.truncate(MAX_KEYS);
        Ok(keys)
    }

    async fn write_index(&self, plugin: &str, keys: &[String]) -> Result<(), String> {
        let json =
            serde_json::to_vec(keys).map_err(|_| "cannot encode the key index".to_owned())?;
        self.raw.put(&index_url(plugin), &json).await
    }

    /// Stores `value` for `plugin`'s `key`, adding the name to its index.
    pub async fn set(&self, plugin: &str, key: &str, value: SecretText) -> Result<(), String> {
        check_names(plugin, key)?;
        let mut keys = self.keys(plugin).await?;
        let known = keys.iter().any(|k| k == key);
        if !known && keys.len() >= MAX_KEYS {
            return Err("too many secrets".into());
        }
        self.raw
            .put(&entry_url(plugin, key), value.expose().as_bytes())
            .await?;
        if !known {
            keys.push(key.to_owned());
            keys.sort();
            self.write_index(plugin, &keys).await?;
        }
        Ok(())
    }

    /// The secret's value, or `None` when the key is not stored.
    pub async fn get(&self, plugin: &str, key: &str) -> Result<Option<SecretText>, String> {
        check_names(plugin, key)?;
        let bytes = self.raw.get(&entry_url(plugin, key)).await?;
        Ok(bytes.map(|bytes| {
            let text = String::from_utf8_lossy(&bytes);
            SecretText::new(text.trim())
        }))
    }

    /// Removes one secret and its index entry. Removing a missing key is fine.
    pub async fn delete(&self, plugin: &str, key: &str) -> Result<(), String> {
        check_names(plugin, key)?;
        self.raw.delete(&entry_url(plugin, key)).await?;
        let mut keys = self.keys(plugin).await?;
        if keys.iter().any(|k| k == key) {
            keys.retain(|k| k != key);
            self.write_index(plugin, &keys).await?;
        }
        Ok(())
    }

    /// Removes every secret of `plugin` and its index (uninstall).
    pub async fn remove_all(&self, plugin: &str) -> Result<(), String> {
        if PluginId::parse(plugin).is_none() {
            return Err("invalid plugin id".into());
        }
        let mut first_error = None;
        let keys = self.keys(plugin).await.unwrap_or_default();
        for key in keys {
            if let Err(e) = self.raw.delete(&entry_url(plugin, &key)).await
                && first_error.is_none()
            {
                first_error = Some(e);
            }
        }
        if let Err(e) = self.raw.delete(&index_url(plugin)).await
            && first_error.is_none()
        {
            first_error = Some(format!("cannot remove the key index: {e}"));
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Secrets for PluginSecretStore {
    fn get<'a>(
        &'a self,
        plugin: &str,
        key: &str,
    ) -> BoxFuture<'a, Result<Option<SecretText>, String>> {
        let (plugin, key) = (plugin.to_owned(), key.to_owned());
        Box::pin(async move { PluginSecretStore::get(self, &plugin, &key).await })
    }

    fn set<'a>(
        &'a self,
        plugin: &str,
        key: &str,
        value: SecretText,
    ) -> BoxFuture<'a, Result<(), String>> {
        let (plugin, key) = (plugin.to_owned(), key.to_owned());
        Box::pin(async move { PluginSecretStore::set(self, &plugin, &key, value).await })
    }

    fn delete<'a>(&'a self, plugin: &str, key: &str) -> BoxFuture<'a, Result<(), String>> {
        let (plugin, key) = (plugin.to_owned(), key.to_owned());
        Box::pin(async move { PluginSecretStore::delete(self, &plugin, &key).await })
    }

    fn keys<'a>(&'a self, plugin: &str) -> BoxFuture<'a, Result<Vec<String>, String>> {
        let plugin = plugin.to_owned();
        Box::pin(async move { PluginSecretStore::keys(self, &plugin).await })
    }

    fn remove_all<'a>(&'a self, plugin: &str) -> BoxFuture<'a, Result<(), String>> {
        let plugin = plugin.to_owned();
        Box::pin(async move { PluginSecretStore::remove_all(self, &plugin).await })
    }
}

/// The uninstall hook of `client_plugin_host::install`. Blocking: the installer's
/// own docs require it off the main thread (a keychain request is answered by
/// the main thread, so this must never run there).
impl PluginSecrets for PluginSecretStore {
    fn remove_all(&self, id: &PluginId) -> Result<(), String> {
        futures::executor::block_on(PluginSecretStore::remove_all(self, id.as_str()))
    }
}

/// An in-memory [`Secrets`] for tests and fixtures. Values are plain strings
/// here; nothing leaves the process.
#[derive(Default)]
pub struct MemorySecrets {
    entries: Mutex<BTreeMap<(String, String), String>>,
}

impl std::fmt::Debug for MemorySecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the values: a failing test may print the whole fixture.
        f.debug_struct("MemorySecrets")
            .field("keys", &self.lock().keys().collect::<Vec<_>>())
            .finish()
    }
}

impl MemorySecrets {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), String>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores `value` without a future, for a fixture's first state.
    pub fn insert(&self, plugin: &str, key: &str, value: &str) {
        self.lock()
            .insert((plugin.to_owned(), key.to_owned()), value.to_owned());
    }

    /// The stored value, for assertions.
    pub fn value(&self, plugin: &str, key: &str) -> Option<String> {
        self.lock()
            .get(&(plugin.to_owned(), key.to_owned()))
            .cloned()
    }
}

impl Secrets for MemorySecrets {
    fn get<'a>(
        &'a self,
        plugin: &str,
        key: &str,
    ) -> BoxFuture<'a, Result<Option<SecretText>, String>> {
        let value = self.value(plugin, key).map(SecretText::new);
        Box::pin(async move { Ok(value) })
    }

    fn set<'a>(
        &'a self,
        plugin: &str,
        key: &str,
        value: SecretText,
    ) -> BoxFuture<'a, Result<(), String>> {
        self.insert(plugin, key, value.expose());
        Box::pin(async { Ok(()) })
    }

    fn delete<'a>(&'a self, plugin: &str, key: &str) -> BoxFuture<'a, Result<(), String>> {
        self.lock().remove(&(plugin.to_owned(), key.to_owned()));
        Box::pin(async { Ok(()) })
    }

    fn keys<'a>(&'a self, plugin: &str) -> BoxFuture<'a, Result<Vec<String>, String>> {
        let mut keys: Vec<String> = self
            .lock()
            .keys()
            .filter(|(id, _)| id == plugin)
            .map(|(_, key)| key.clone())
            .collect();
        keys.sort();
        Box::pin(async move { Ok(keys) })
    }

    fn remove_all<'a>(&'a self, plugin: &str) -> BoxFuture<'a, Result<(), String>> {
        self.lock().retain(|(id, _), _| id != plugin);
        Box::pin(async { Ok(()) })
    }
}

impl PluginSecrets for MemorySecrets {
    fn remove_all(&self, id: &PluginId) -> Result<(), String> {
        let plugin = id.as_str();
        self.lock().retain(|(id, _), _| id != plugin);
        Ok(())
    }
}

fn unavailable() -> String {
    "keychain unavailable".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &tempfile::TempDir) -> PluginSecretStore {
        PluginSecretStore::dev(DevFile::new(
            dir.path().join("development_credentials.json"),
        ))
    }

    #[test]
    fn secrets_round_trip_on_the_dev_file() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        futures::executor::block_on(async {
            assert!(s.get("giphy", "api_key").await.unwrap().is_none());
            assert!(s.keys("giphy").await.unwrap().is_empty());
            s.set("giphy", "api_key", SecretText::new("first"))
                .await
                .unwrap();
            s.set("giphy", "other", SecretText::new("second"))
                .await
                .unwrap();
            let key = s.get("giphy", "api_key").await.unwrap().unwrap();
            assert_eq!(key.expose(), "first");
            assert_eq!(
                s.keys("giphy").await.unwrap(),
                vec!["api_key".to_string(), "other".to_string()]
            );
            s.delete("giphy", "other").await.unwrap();
            assert_eq!(s.keys("giphy").await.unwrap(), vec!["api_key".to_string()]);
            s.remove_all("giphy").await.unwrap();
            assert!(s.get("giphy", "api_key").await.unwrap().is_none());
            assert!(s.keys("giphy").await.unwrap().is_empty());
        });
    }

    #[test]
    fn secrets_are_namespaced_by_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        futures::executor::block_on(async {
            s.set("giphy", "api_key", SecretText::new("a"))
                .await
                .unwrap();
            s.set("klipy", "api_key", SecretText::new("b"))
                .await
                .unwrap();
            assert_eq!(
                s.get("giphy", "api_key").await.unwrap().unwrap().expose(),
                "a"
            );
            s.remove_all("giphy").await.unwrap();
            assert!(s.get("giphy", "api_key").await.unwrap().is_none());
            assert!(s.get("klipy", "api_key").await.unwrap().is_some());
        });
    }

    #[test]
    fn the_index_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        futures::executor::block_on(async {
            for i in 0..MAX_KEYS {
                s.set("giphy", &format!("k{i}"), SecretText::new("v"))
                    .await
                    .unwrap();
            }
            let err = s
                .set("giphy", "one_more", SecretText::new("v"))
                .await
                .unwrap_err();
            assert_eq!(err, "too many secrets");
            // Overwriting an existing key still works.
            s.set("giphy", "k0", SecretText::new("new")).await.unwrap();
        });
    }

    #[test]
    fn bad_names_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        futures::executor::block_on(async {
            assert!(
                s.set("../x", "api_key", SecretText::new("v"))
                    .await
                    .is_err()
            );
            assert!(s.set("giphy", "../x", SecretText::new("v")).await.is_err());
            assert!(s.set("giphy", "", SecretText::new("v")).await.is_err());
            assert!(s.get("giphy", "API KEY").await.is_err());
            assert!(s.remove_all("not a plugin").await.is_err());
        });
    }

    #[test]
    fn the_file_is_private_and_never_prints_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(&dir);
        futures::executor::block_on(s.set("giphy", "api_key", SecretText::new("hunter2"))).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let path = dir.path().join("development_credentials.json");
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let memory = MemorySecrets::new();
        memory.insert("giphy", "api_key", "hunter2");
        assert!(!format!("{memory:?}").contains("hunter2"));
    }
}
