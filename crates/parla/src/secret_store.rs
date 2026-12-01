//! The secret backends the app shares, and the store for app-level secrets.
//!
//! - [`RawSecrets`] reads, writes and deletes one secret by its `parla://`
//!   URL: in the OS keychain ([`KeychainSecrets`], release builds and an
//!   opted-in debug build) or the development credentials file
//!   ([`DevFileSecrets`], debug builds), the same split the workspace
//!   credentials use. The plugin secrets store is built on it too.
//! - [`AppSecrets`] keeps the app's own secrets (the API key of an AI server)
//!   under `parla://app/<name>`, with a small index entry (`parla://app`, a
//!   JSON array of names) so "Delete all data" can remove every one.
//! - Values are [`SecretText`]: wiped on drop, redacted in `Debug`, and never
//!   part of an error or a log line.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use domain::SecretText;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use gpui::{App, Global};
use zeroize::Zeroizing;

use crate::dev_credentials::DevFile;

/// Username of every keychain item, as the store keys use.
pub const USER: &str = "parla";

/// Why a raw backend failed. Never carries a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawError {
    /// The development credentials file could not be read.
    DevRead,
    /// The development credentials file could not be written.
    DevWrite,
    /// The keychain refused; the platform's own detail, never a value.
    Keychain(String),
    /// The keychain's main-thread loop is gone (the app is quitting).
    Unavailable,
}

/// Bytes read from a backend, wiped on drop.
pub type SecretBytes = Zeroizing<Vec<u8>>;

/// One secret per `parla://` URL. Object-safe so tests swap in
/// [`MemoryKeychain`].
pub trait RawSecrets: Send + Sync + 'static {
    fn read<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Option<SecretBytes>, RawError>>;
    fn write<'a>(&'a self, url: &'a str, value: &'a [u8]) -> BoxFuture<'a, Result<(), RawError>>;
    /// Deleting a missing entry is fine.
    fn delete<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<(), RawError>>;
}

/// The development credentials file (debug builds).
pub struct DevFileSecrets(pub Arc<DevFile>);

impl RawSecrets for DevFileSecrets {
    fn read<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Option<SecretBytes>, RawError>> {
        let r = self
            .0
            .get(url)
            .map(|found| found.map(|(_, bytes)| bytes))
            .map_err(|_| RawError::DevRead);
        Box::pin(async move { r })
    }

    fn write<'a>(&'a self, url: &'a str, value: &'a [u8]) -> BoxFuture<'a, Result<(), RawError>> {
        let r = self.0.put(url, USER, value).map_err(|_| RawError::DevWrite);
        Box::pin(async move { r })
    }

    fn delete<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<(), RawError>> {
        let r = self.0.remove(url).map_err(|_| RawError::DevWrite);
        Box::pin(async move { r })
    }
}

/// The backend this build uses: the shared development file, or the
/// keychain. Only the chosen one is made, so a debug build never touches the
/// keychain.
pub fn backend(cx: &mut App) -> Arc<dyn RawSecrets> {
    crate::dev_credentials::choose::<Arc<dyn RawSecrets>>(
        crate::dev_credentials::current(),
        || Arc::new(KeychainSecrets::new(cx)),
        || {
            Arc::new(DevFileSecrets(DevFile::shared(
                settings::paths::data_dir().join(crate::dev_credentials::FILE_NAME),
            )))
        },
    )
}

// ------------------------------------------------------------- keychain

type Reply<T> = oneshot::Sender<Result<T, RawError>>;

enum Request {
    Read(String, Reply<Option<SecretBytes>>),
    Write(String, Zeroizing<Vec<u8>>, Reply<()>),
    Delete(String, Reply<()>),
}

/// The OS keychain. GPUI's `AsyncApp` is not `Send`, so requests hop to the
/// main thread over a channel, one at a time; callers on the Tokio runtime
/// wait and never block the main thread.
pub struct KeychainSecrets {
    tx: mpsc::UnboundedSender<Request>,
}

impl KeychainSecrets {
    pub fn new(cx: &mut App) -> Self {
        let (tx, mut rx) = mpsc::unbounded::<Request>();
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(req) = rx.next().await {
                match req {
                    Request::Read(url, reply) => {
                        let r = cx.update(|cx| cx.read_credentials(&url)).await;
                        let _ = reply.send(
                            r.map(|found| found.map(|(_, bytes)| Zeroizing::new(bytes)))
                                .map_err(|e| RawError::Keychain(e.to_string())),
                        );
                    }
                    Request::Write(url, bytes, reply) => {
                        let r = cx
                            .update(|cx| cx.write_credentials(&url, USER, &bytes))
                            .await;
                        let _ = reply.send(r.map_err(|e| RawError::Keychain(e.to_string())));
                    }
                    Request::Delete(url, reply) => {
                        let r = cx.update(|cx| cx.delete_credentials(&url)).await;
                        let _ = reply.send(r.map_err(|e| RawError::Keychain(e.to_string())));
                    }
                }
            }
        })
        .detach();
        Self { tx }
    }

    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, RawError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .unbounded_send(make(reply))
            .map_err(|_| RawError::Unavailable)?;
        rx.await.map_err(|_| RawError::Unavailable)?
    }
}

impl RawSecrets for KeychainSecrets {
    fn read<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Option<SecretBytes>, RawError>> {
        Box::pin(self.ask(move |reply| Request::Read(url.to_owned(), reply)))
    }

    fn write<'a>(&'a self, url: &'a str, value: &'a [u8]) -> BoxFuture<'a, Result<(), RawError>> {
        let value = Zeroizing::new(value.to_vec());
        Box::pin(self.ask(move |reply| Request::Write(url.to_owned(), value, reply)))
    }

    fn delete<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<(), RawError>> {
        Box::pin(self.ask(move |reply| Request::Delete(url.to_owned(), reply)))
    }
}

/// An in-memory keychain for tests and visual scenarios; nothing leaves the
/// process.
#[derive(Default)]
pub struct MemoryKeychain {
    entries: Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>,
}

impl std::fmt::Debug for MemoryKeychain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the values: a failing test may print the whole fixture.
        f.debug_struct("MemoryKeychain")
            .field("urls", &self.lock().keys().collect::<Vec<_>>())
            .finish()
    }
}

impl MemoryKeychain {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Zeroizing<Vec<u8>>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The stored URLs, for assertions; never the values.
    pub fn urls(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }
}

impl RawSecrets for MemoryKeychain {
    fn read<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Option<SecretBytes>, RawError>> {
        let value = self.lock().get(url).cloned();
        Box::pin(async move { Ok(value) })
    }

    fn write<'a>(&'a self, url: &'a str, value: &'a [u8]) -> BoxFuture<'a, Result<(), RawError>> {
        self.lock()
            .insert(url.to_owned(), Zeroizing::new(value.to_vec()));
        Box::pin(async { Ok(()) })
    }

    fn delete<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<(), RawError>> {
        self.lock().remove(url);
        Box::pin(async { Ok(()) })
    }
}

// ------------------------------------------------------------- app secrets

/// Most names the app keeps (the index stays small).
pub const MAX_NAMES: usize = 32;
/// Longest name.
const MAX_NAME_BYTES: usize = 128;
/// The index of the app's secret names.
const INDEX_URL: &str = "parla://app";

/// Why an app secret could not be read or kept. Never carries a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// The name is empty, too long or has a character a URL would mangle.
    InvalidName,
    /// [`MAX_NAMES`] names are kept already.
    TooMany,
    /// The backend failed.
    Backend(RawError),
}

impl From<RawError> for SecretError {
    fn from(e: RawError) -> Self {
        Self::Backend(e)
    }
}

/// `parla://app/<name>`, the keychain entry of one app secret.
pub fn entry_url(name: &str) -> String {
    format!("{INDEX_URL}/{name}")
}

/// A name: `[a-z0-9._:/[]-]`, at most 128 bytes (`ai/localhost:8080`,
/// `ai/[::1]:1234`). It ends up in a keychain URL.
fn check_name(name: &str) -> Result<(), SecretError> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('/')
        && !name.contains("..")
        && name.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'.' | b'_' | b'-' | b':' | b'/' | b'[' | b']')
        });
    if ok {
        Ok(())
    } else {
        Err(SecretError::InvalidName)
    }
}

/// The app's own secrets, a global set at startup (tests set one on a
/// [`MemoryKeychain`]). Cheap to clone.
#[derive(Clone)]
pub struct AppSecrets {
    raw: Arc<dyn RawSecrets>,
}

impl Global for AppSecrets {}

impl std::fmt::Debug for AppSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSecrets").finish_non_exhaustive()
    }
}

impl AppSecrets {
    pub fn new(raw: Arc<dyn RawSecrets>) -> Self {
        Self { raw }
    }

    /// Sets the global on this build's backend. Nothing is read here.
    pub fn install(cx: &mut App) {
        let raw = backend(cx);
        cx.set_global(Self::new(raw));
    }

    /// The stored names, sorted; never the values.
    pub async fn names(&self) -> Result<Vec<String>, SecretError> {
        let Some(bytes) = self.raw.read(INDEX_URL).await? else {
            return Ok(Vec::new());
        };
        let mut names: Vec<String> = serde_json::from_slice(&bytes).unwrap_or_default();
        names.retain(|n| check_name(n).is_ok());
        names.sort();
        names.dedup();
        names.truncate(MAX_NAMES);
        Ok(names)
    }

    async fn write_index(&self, names: &[String]) -> Result<(), SecretError> {
        let json = serde_json::to_vec(names).map_err(|_| RawError::DevWrite)?;
        Ok(self.raw.write(INDEX_URL, &json).await?)
    }

    /// The secret, or `None` when it is not stored.
    pub async fn get(&self, name: &str) -> Result<Option<SecretText>, SecretError> {
        check_name(name)?;
        let bytes = self.raw.read(&entry_url(name)).await?;
        Ok(bytes.map(|bytes| {
            let text = Zeroizing::new(String::from_utf8_lossy(&bytes).into_owned());
            SecretText::new(text.trim())
        }))
    }

    /// Stores `value` under `name`, adding the name to the index.
    pub async fn set(&self, name: &str, value: SecretText) -> Result<(), SecretError> {
        check_name(name)?;
        let mut names = self.names().await?;
        let known = names.iter().any(|n| n == name);
        if !known && names.len() >= MAX_NAMES {
            return Err(SecretError::TooMany);
        }
        self.raw
            .write(&entry_url(name), value.expose().as_bytes())
            .await?;
        if !known {
            names.push(name.to_owned());
            names.sort();
            self.write_index(&names).await?;
        }
        Ok(())
    }

    /// Removes one secret and its index entry. Removing a missing one is fine.
    pub async fn delete(&self, name: &str) -> Result<(), SecretError> {
        check_name(name)?;
        self.raw.delete(&entry_url(name)).await?;
        let mut names = self.names().await?;
        if names.iter().any(|n| n == name) {
            names.retain(|n| n != name);
            self.write_index(&names).await?;
        }
        Ok(())
    }

    /// Removes every app secret and the index ("Delete all data"). Goes on
    /// past a failure and returns the first.
    pub async fn remove_all(&self) -> Result<(), SecretError> {
        let mut first = None;
        for name in self.names().await.unwrap_or_default() {
            if let Err(e) = self.raw.delete(&entry_url(&name)).await {
                first.get_or_insert(SecretError::Backend(e));
            }
        }
        if let Err(e) = self.raw.delete(INDEX_URL).await {
            first.get_or_insert(SecretError::Backend(e));
        }
        match first {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_memory() -> (Arc<MemoryKeychain>, AppSecrets) {
        let raw = Arc::new(MemoryKeychain::new());
        (raw.clone(), AppSecrets::new(raw))
    }

    #[test]
    fn app_secrets_round_trip_on_a_fake_keychain() {
        let (raw, s) = on_memory();
        futures::executor::block_on(async {
            assert!(s.get("ai/localhost:8080").await.unwrap().is_none());
            assert!(s.names().await.unwrap().is_empty());
            s.set("ai/localhost:8080", SecretText::new("sk-one"))
                .await
                .unwrap();
            s.set("ai/[::1]:1234", SecretText::new("sk-two"))
                .await
                .unwrap();
            assert_eq!(
                s.get("ai/localhost:8080").await.unwrap().unwrap().expose(),
                "sk-one"
            );
            assert_eq!(
                s.names().await.unwrap(),
                vec!["ai/[::1]:1234".to_string(), "ai/localhost:8080".to_string()]
            );
            assert_eq!(
                raw.urls(),
                vec![
                    "parla://app".to_string(),
                    "parla://app/ai/[::1]:1234".to_string(),
                    "parla://app/ai/localhost:8080".to_string(),
                ]
            );
            // Saving again replaces the value, not the index.
            s.set("ai/localhost:8080", SecretText::new("sk-new"))
                .await
                .unwrap();
            assert_eq!(
                s.get("ai/localhost:8080").await.unwrap().unwrap().expose(),
                "sk-new"
            );
            s.delete("ai/localhost:8080").await.unwrap();
            assert!(s.get("ai/localhost:8080").await.unwrap().is_none());
            assert_eq!(s.names().await.unwrap(), vec!["ai/[::1]:1234".to_string()]);
            s.delete("ai/missing:1").await.unwrap();
            s.remove_all().await.unwrap();
            assert!(raw.urls().is_empty(), "nothing is left in the keychain");
        });
    }

    #[test]
    fn app_secrets_round_trip_on_the_dev_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(crate::dev_credentials::FILE_NAME);
        let s = AppSecrets::new(Arc::new(DevFileSecrets(DevFile::new(path.clone()))));
        futures::executor::block_on(async {
            s.set("ai/localhost:8080", SecretText::new("sk-dev"))
                .await
                .unwrap();
            assert_eq!(
                s.get("ai/localhost:8080").await.unwrap().unwrap().expose(),
                "sk-dev"
            );
            s.remove_all().await.unwrap();
            assert!(s.get("ai/localhost:8080").await.unwrap().is_none());
        });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn bad_names_are_refused_and_the_index_is_bounded() {
        let (_, s) = on_memory();
        futures::executor::block_on(async {
            for bad in ["", "/ai", "ai/../x", "AI/Host", "ai host", "ai?x"] {
                assert_eq!(
                    s.set(bad, SecretText::new("v")).await.unwrap_err(),
                    SecretError::InvalidName,
                    "{bad}"
                );
            }
            for i in 0..MAX_NAMES {
                s.set(&format!("k{i}"), SecretText::new("v")).await.unwrap();
            }
            assert_eq!(
                s.set("one-more", SecretText::new("v")).await.unwrap_err(),
                SecretError::TooMany
            );
            s.set("k0", SecretText::new("new")).await.unwrap();
        });
    }

    #[test]
    fn values_never_print() {
        let (raw, s) = on_memory();
        futures::executor::block_on(s.set("ai/localhost:8080", SecretText::new("hunter2")))
            .unwrap();
        assert!(!format!("{raw:?}").contains("hunter2"));
        assert!(!format!("{s:?}").contains("hunter2"));
        let got = futures::executor::block_on(s.get("ai/localhost:8080"))
            .unwrap()
            .unwrap();
        assert!(!format!("{got:?}").contains("hunter2"));
    }
}
