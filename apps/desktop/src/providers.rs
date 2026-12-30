//! The provider registry: the only file in `parla` that names a provider (the
//! boundary test exempts it). Also the keychain adapter that feeds stored
//! credentials to the provider factory.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use components::sign_in::SignIn;

use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use gpui::App;
use settings::WorkspaceKey;
use sign_in_api::Keychain;
use slack::{CredentialBackend, CredentialSource};
use slack_auth::{
    AuthError, CredentialStore, KeychainStore, WorkspaceCredentials, decode_credentials,
    encode_credentials, entry_url as credentials_url,
};
use zeroize::Zeroizing;

/// Every registered provider factory.
#[derive(Default, Clone)]
pub struct ProviderRegistry {
    /// The GPUI-free part (factories, lookup, running set), shared with the
    /// mobile bridge. Its methods are reachable through `Deref`.
    core: domain::ProviderRegistry,
    sign_ins: Vec<(Option<String>, Rc<dyn SignIn>)>,
}

impl std::ops::Deref for ProviderRegistry {
    type Target = domain::ProviderRegistry;
    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl std::ops::DerefMut for ProviderRegistry {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

/// Why `ProviderRegistry::remove_workspace_opt` did not finish. Every case can
/// be retried.
#[derive(Debug)]
pub enum RemoveError {
    /// The workspace still has a live session; stop it first.
    Running,
    Provider(domain::ProviderError),
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds each provider's catalog to the app localizer (once each).
    pub fn register_catalogs(&self, cx: &mut gpui::App) {
        for catalog in self.catalogs() {
            i18n::gpui::add_catalog(cx, catalog);
        }
    }

    /// Registers a provider's sign-in screen.
    pub fn add_sign_in(&mut self, s: Rc<dyn SignIn>) {
        self.sign_ins.push((None, s));
    }

    /// Registers the sign-in screen of provider `id`, so signing out a
    /// workspace of that provider reaches it.
    pub fn add_sign_in_for(&mut self, id: &str, s: Rc<dyn SignIn>) {
        self.sign_ins.push((Some(id.to_owned()), s));
    }

    /// The sign-in to show. With one provider it opens directly; with several
    /// one screen offers every provider's options.
    pub fn sign_in(&self) -> Option<Rc<dyn SignIn>> {
        match self.sign_ins.as_slice() {
            [] => None,
            [(_, only)] => Some(only.clone()),
            many => Some(Rc::new(crate::multi_sign_in::MultiSignIn::new(
                many.to_vec(),
            ))),
        }
    }

    /// Every registered sign-in, in registration order (the provider picker).
    pub fn sign_ins(&self) -> Vec<Rc<dyn SignIn>> {
        self.sign_ins.iter().map(|(_, s)| s.clone()).collect()
    }

    /// Signs `ws` out for good. Refused while its session is running (stop it
    /// first, so nothing writes to the store being deleted). The stored sign-in
    /// goes first: when it cannot be deleted nothing else is, and the workspace
    /// keeps its row and its data. Then the local store file, WAL and key go
    /// (when the app has one), and the account row last. Each step is safe to
    /// repeat, so a failure part way is retried by calling this again. Other
    /// workspaces are untouched.
    pub async fn remove_workspace_opt(
        &self,
        ws: &WorkspaceKey,
        sqlite: Option<&store_sqlite::SqliteStore>,
    ) -> Result<(), RemoveError> {
        let factory = self
            .factory_for(ws)
            .ok_or(RemoveError::Provider(domain::ProviderError::Unsupported))?;
        if self.is_running(ws) {
            return Err(RemoveError::Running);
        }
        factory
            .delete_sign_in(ws)
            .await
            .map_err(RemoveError::Provider)?;
        if let Some(sqlite) = sqlite {
            sqlite
                .remove(ws)
                .await
                .map_err(|e| RemoveError::Provider(domain::ProviderError::Other(e.to_string())))?;
        }
        factory.remove(ws).await.map_err(RemoveError::Provider)
    }
}

/// The app's registry: every provider, with credentials from the OS keychain.
pub fn registry<C: CredentialBackend + native::SecretStore + 'static>(
    rt: tokio::runtime::Handle,
    creds: Arc<C>,
) -> ProviderRegistry {
    // The provider crates' timing lines (INFO) go to the log file.
    crate::log::add_forwarded_targets(&["slack_", "calls"]);
    #[cfg(feature = "fixture")]
    if let Some(all) = fixture_providers() {
        let mut r = ProviderRegistry::new();
        // The fixture's messages are written in the Slack provider's markup.
        let mut f =
            domain::test_support::FakeFactory::default().with_parser(Arc::new(slack::SlackParser));
        if std::env::var("PARLA_FIXTURE").is_ok_and(|kind| kind == "demo") {
            f = f.with_display_name(domain::test_support::demo::NAME);
        }
        for p in all {
            f = f.with_provider(p);
        }
        r.add(f);
        return r;
    }
    registry_in(rt, creds, &settings::paths::data_dir())
}

/// The providers with their account files under `data_dir`.
pub fn registry_in<C: CredentialBackend + native::SecretStore + 'static>(
    rt: tokio::runtime::Handle,
    creds: Arc<C>,
    data_dir: &std::path::Path,
) -> ProviderRegistry {
    let accounts_path: PathBuf = data_dir.join("accounts.json");
    let mut r = ProviderRegistry::new();
    r.add(
        slack::SlackFactory::new(rt.clone(), accounts_path.clone(), creds.clone())
            .with_backend(creds.clone()),
    );
    r.add_sign_in_for(
        "slack",
        Rc::new(slack::SlackSignIn::new(
            rt.clone(),
            accounts_path,
            creds.clone(),
        )),
    );
    // The self-hosted server: accounts in their own index, tokens in the same
    // store as the other providers' secrets.
    let native_accounts = data_dir.join("native_accounts.json");
    let secrets: Arc<dyn native::SecretStore> = creds;
    r.add(native::NativeFactory::stored(
        rt.clone(),
        native_accounts.clone(),
        secrets.clone(),
    ));
    r.add_sign_in_for(
        "native",
        Rc::new(native::NativeSignIn::new(rt, native_accounts, secrets)),
    );
    r
}

/// The synthetic `perf` workspace when `PARLA_FIXTURE=perf` is
/// set (`perf3` registers three, `html` also opens a rendered HTML file, `demo` is
/// the small realistic workspace for product screenshots); shared instances, so
/// the perf driver can push events into them.
#[cfg(feature = "fixture")]
pub fn fixture_providers() -> Option<Vec<Arc<domain::test_support::FakeProvider>>> {
    static FIXTURE: std::sync::OnceLock<Vec<Arc<domain::test_support::FakeProvider>>> =
        std::sync::OnceLock::new();
    let kind = std::env::var("PARLA_FIXTURE").ok()?;
    matches!(
        kind.as_str(),
        "perf" | "perf3" | "rail-scale" | "sidebar-scale" | "names" | "html" | "demo"
    )
    .then(|| {
        FIXTURE
            .get_or_init(|| match kind.as_str() {
                "sidebar-scale" => {
                    vec![Arc::new(
                        domain::test_support::fixture::sidebar_scale_workspace(),
                    )]
                }
                "names" => {
                    vec![Arc::new(
                        domain::test_support::fixture::unresolved_names_workspace(),
                    )]
                }
                "demo" => {
                    vec![Arc::new(domain::test_support::demo::demo_workspace(
                        crate::demo::now(),
                    ))]
                }
                // Nine workspaces: more than a short window's rail fits.
                "rail-scale" => domain::test_support::fixture::perf_workspaces(1, 9)
                    .into_iter()
                    .map(Arc::new)
                    .collect(),
                "perf3" => domain::test_support::fixture::perf_workspaces(1, 3)
                    .into_iter()
                    .map(Arc::new)
                    .collect(),
                _ => vec![Arc::new(domain::test_support::fixture::perf_workspace(1))],
            })
            .clone()
    })
}

/// The first fixture workspace, the one shown at start.
#[cfg(feature = "fixture")]
pub fn fixture_provider() -> Option<Arc<domain::test_support::FakeProvider>> {
    fixture_providers().and_then(|v| v.first().cloned())
}

/// Deletes, once and in the background, the sign-ins older versions stored
/// under another name. They are never read: those accounts sign in again.
pub fn remove_legacy_credentials(
    backend: crate::dev_credentials::Backend,
    dev_file: Arc<crate::dev_credentials::DevFile>,
    cx: &mut App,
) {
    let data_dir = settings::paths::data_dir();
    cx.spawn(async move |cx| {
        let done = match backend {
            crate::dev_credentials::Backend::DevFile => {
                remove_legacy_dev_items(&dev_file, &data_dir).await
            }
            crate::dev_credentials::Backend::Keychain => {
                slack_auth::remove_legacy_items(
                    &data_dir.join("accounts.json"),
                    &data_dir.join(slack_auth::LEGACY_MARKER),
                    async |url| delete_legacy_item(url, cx).await,
                )
                .await
            }
        };
        match done {
            Ok(0) => {}
            Ok(n) => crate::log::info(&format!("deleted {n} sign-ins stored under the old name")),
            Err(e) => crate::log::warn(&format!("old sign-ins: {e}")),
        }
    })
    .detach();
}

/// The development file shares the data dir with the keychain, so it has its
/// own marker.
async fn remove_legacy_dev_items(
    file: &crate::dev_credentials::DevFile,
    data_dir: &std::path::Path,
) -> Result<usize, AuthError> {
    slack_auth::remove_legacy_items(
        &data_dir.join("accounts.json"),
        &data_dir.join(format!("{}_dev", slack_auth::LEGACY_MARKER)),
        async |url| file.remove(&url).map_err(|e| e.to_string()),
    )
    .await
}

/// GPUI's delete is refused on macOS for an item another build of the app
/// stored, which every old item is.
#[cfg(target_os = "macos")]
async fn delete_legacy_item(url: String, cx: &mut gpui::AsyncApp) -> Result<(), String> {
    delete_by_reference(url, cx.background_executor()).await
}

/// Deletes the item of exactly `url` without reading it and without a prompt,
/// also when another build of the app stored it.
#[cfg(target_os = "macos")]
async fn delete_by_reference(
    url: String,
    executor: &gpui::BackgroundExecutor,
) -> Result<(), String> {
    executor
        .spawn(async move { crate::legacy_keychain::delete_item(&url) })
        .await
        .map_err(|status| status.to_string())
}

/// Only the macOS keychain ties an item to the build that stored it.
#[cfg(not(target_os = "macos"))]
async fn delete_by_reference(_: String, _: &gpui::BackgroundExecutor) -> Result<(), String> {
    Err("unsupported".to_string())
}

#[cfg(not(target_os = "macos"))]
async fn delete_legacy_item(url: String, cx: &mut gpui::AsyncApp) -> Result<(), String> {
    match cx.update(|cx| cx.delete_credentials(&url)).await {
        Ok(()) => Ok(()),
        // Windows reports a missing item as an error, so trying again at every
        // start would never end.
        Err(_) if cfg!(target_os = "windows") => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

type Reply<T> = oneshot::Sender<Result<T, AuthError>>;

enum Request {
    Load(WorkspaceKey, Reply<Option<WorkspaceCredentials>>),
    /// An opaque secret of a provider that keeps its own payload.
    LoadSecret(WorkspaceKey, Reply<Option<Zeroizing<Vec<u8>>>>),
    SaveSecret(WorkspaceKey, Zeroizing<Vec<u8>>, Reply<()>),
    DeleteSecret(WorkspaceKey, Reply<()>),
    /// [`Request::DeleteSecret`] for a workspace the person removes.
    RemoveSecret(WorkspaceKey, Reply<()>),
    /// Credentials travel in their encoded, zeroizing form.
    Save(WorkspaceKey, String, Zeroizing<Vec<u8>>, Reply<()>),
    Delete(WorkspaceKey, Reply<()>),
    /// [`Request::Delete`] for a workspace the person removes.
    Remove(WorkspaceKey, Reply<()>),
}

/// The keychain item of a provider secret and its account label, shared with
/// the mobile bridge (`native::keychain_url`).
fn secret_url(ws: &WorkspaceKey) -> String {
    native::keychain_url(ws)
}

/// The account label of those items.
const SECRET_USER: &str = native::KEYCHAIN_ACCOUNT;

fn keychain_err(e: impl std::fmt::Display) -> AuthError {
    AuthError::Keychain(e.to_string())
}

fn unavailable() -> AuthError {
    AuthError::Keychain("keychain unavailable".to_string())
}

/// `CredentialSource`/`CredentialBackend` over [`KeychainStore`]. The keychain
/// needs GPUI's `AsyncApp`, which is not `Send`, so requests hop to the main
/// thread over a channel and a foreground task answers them.
pub struct KeychainCredentials {
    tx: mpsc::UnboundedSender<Request>,
}

impl KeychainCredentials {
    pub fn new(cx: &mut App) -> Self {
        let (tx, rx) = mpsc::unbounded::<Request>();
        cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            let keychain = sign_in_api::GpuiKeychain(cx.clone());
            serve(rx, keychain, async |url| {
                delete_by_reference(url, &executor).await
            })
            .await;
        })
        .detach();
        Self { tx }
    }

    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, AuthError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .unbounded_send(make(reply))
            .map_err(|_| unavailable())?;
        rx.await.map_err(|_| unavailable())?
    }
}

/// The result of removing the item of `url` after its normal delete: a refused
/// one is deleted by reference. The first error is the one reported.
async fn or_by_reference(
    deleted: Result<(), AuthError>,
    url: String,
    by_reference: &impl AsyncFn(String) -> Result<(), String>,
) -> Result<(), AuthError> {
    let Err(e) = deleted else {
        return Ok(());
    };
    by_reference(url).await.map_err(|_| e)
}

/// Answers [`KeychainCredentials`] over `keychain` until it is dropped.
/// `by_reference` is the second way to delete the item of a url, only for a
/// workspace the person removes: an item another build stored refuses the
/// normal delete.
async fn serve<K: Keychain + Clone>(
    mut rx: mpsc::UnboundedReceiver<Request>,
    keychain: K,
    by_reference: impl AsyncFn(String) -> Result<(), String>,
) {
    let store = KeychainStore::new(keychain.clone());
    while let Some(req) = rx.next().await {
        match req {
            Request::Load(ws, reply) => {
                let _ = reply.send(CredentialStore::load(&store, &ws).await);
            }
            Request::Save(ws, user, bytes, reply) => {
                let r = match decode_credentials(&ws, &user, &bytes) {
                    Ok(c) => CredentialStore::save(&store, &c).await,
                    Err(e) => Err(e),
                };
                let _ = reply.send(r);
            }
            Request::Delete(ws, reply) => {
                let _ = reply.send(CredentialStore::delete(&store, &ws).await);
            }
            Request::Remove(ws, reply) => {
                let deleted = CredentialStore::delete(&store, &ws).await;
                let url = slack_auth::entry_url(&ws);
                let _ = reply.send(or_by_reference(deleted, url, &by_reference).await);
            }
            Request::LoadSecret(ws, reply) => {
                let found = keychain.read(&secret_url(&ws)).await;
                let _ = reply.send(
                    found
                        .map(|f| f.map(|(_, bytes)| Zeroizing::new(bytes)))
                        .map_err(keychain_err),
                );
            }
            Request::SaveSecret(ws, bytes, reply) => {
                let saved = keychain.write(&secret_url(&ws), SECRET_USER, &bytes).await;
                let _ = reply.send(saved.map_err(keychain_err));
            }
            Request::DeleteSecret(ws, reply) => {
                let gone = keychain.delete(&secret_url(&ws)).await;
                let _ = reply.send(gone.map_err(keychain_err));
            }
            Request::RemoveSecret(ws, reply) => {
                let url = secret_url(&ws);
                let deleted = keychain.delete(&url).await.map_err(keychain_err);
                let _ = reply.send(or_by_reference(deleted, url, &by_reference).await);
            }
        }
    }
}

impl CredentialSource for KeychainCredentials {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        Box::pin(self.ask(|r| Request::Load(ws.clone(), r)))
    }
}

impl CredentialBackend for KeychainCredentials {
    fn save<'a>(&'a self, c: &'a WorkspaceCredentials) -> BoxFuture<'a, Result<(), AuthError>> {
        let bytes = encode_credentials(c);
        Box::pin(self.ask(move |r| Request::Save(c.workspace.clone(), c.user_id.clone(), bytes, r)))
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(self.ask(|r| Request::Delete(ws.clone(), r)))
    }

    fn delete_for_removal<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(self.ask(|r| Request::Remove(ws.clone(), r)))
    }
}

impl native::SecretStore for KeychainCredentials {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        Box::pin(async move {
            self.ask(|r| Request::LoadSecret(ws.clone(), r))
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        let bytes = Zeroizing::new(secret.to_vec());
        Box::pin(async move {
            self.ask(|r| Request::SaveSecret(ws.clone(), bytes, r))
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.ask(|r| Request::DeleteSecret(ws.clone(), r))
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn delete_for_removal<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.ask(|r| Request::RemoveSecret(ws.clone(), r))
                .await
                .map_err(|e| e.to_string())
        })
    }
}

/// The credential store the app runs with: the keychain, or the debug-build
/// file (see [`crate::dev_credentials`]).
pub enum AppCredentials {
    Keychain(KeychainCredentials),
    Dev(DevCredentials),
}

impl CredentialSource for AppCredentials {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        match self {
            Self::Keychain(c) => CredentialSource::load(c, ws),
            Self::Dev(c) => CredentialSource::load(c, ws),
        }
    }
}

impl CredentialBackend for AppCredentials {
    fn save<'a>(&'a self, c: &'a WorkspaceCredentials) -> BoxFuture<'a, Result<(), AuthError>> {
        match self {
            Self::Keychain(k) => CredentialBackend::save(k, c),
            Self::Dev(k) => CredentialBackend::save(k, c),
        }
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), AuthError>> {
        match self {
            Self::Keychain(k) => CredentialBackend::delete(k, ws),
            Self::Dev(k) => CredentialBackend::delete(k, ws),
        }
    }

    fn delete_for_removal<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<(), AuthError>> {
        match self {
            Self::Keychain(k) => CredentialBackend::delete_for_removal(k, ws),
            Self::Dev(k) => CredentialBackend::delete_for_removal(k, ws),
        }
    }
}

fn auth_err(_: std::io::Error) -> AuthError {
    AuthError::Keychain("development credentials file unavailable".to_string())
}

/// Credentials in the dev file.
#[derive(Clone)]
pub struct DevCredentials(pub Arc<crate::dev_credentials::DevFile>);

impl CredentialSource for DevCredentials {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        Box::pin(async move {
            match self.0.get(&credentials_url(ws)).map_err(auth_err)? {
                Some((user, bytes)) => decode_credentials(ws, &user, &bytes).map(Some),
                None => Ok(None),
            }
        })
    }
}

impl CredentialBackend for DevCredentials {
    fn save<'a>(&'a self, c: &'a WorkspaceCredentials) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            let bytes = encode_credentials(c);
            self.0
                .put(&credentials_url(&c.workspace), &c.user_id, &bytes)
                .map_err(auth_err)
        })
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(async move { self.0.remove(&credentials_url(ws)).map_err(auth_err) })
    }
}

impl native::SecretStore for DevCredentials {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        Box::pin(async move {
            self.0
                .get(&secret_url(ws))
                .map(|f| f.map(|(_, bytes)| bytes))
                .map_err(|e| auth_err(e).to_string())
        })
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.0
                .put(&secret_url(ws), SECRET_USER, secret)
                .map_err(|e| auth_err(e).to_string())
        })
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.0
                .remove(&secret_url(ws))
                .map_err(|e| auth_err(e).to_string())
        })
    }
}

impl native::SecretStore for AppCredentials {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        match self {
            Self::Keychain(k) => native::SecretStore::load(k, ws),
            Self::Dev(k) => native::SecretStore::load(k, ws),
        }
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        match self {
            Self::Keychain(k) => native::SecretStore::save(k, ws, secret),
            Self::Dev(k) => native::SecretStore::save(k, ws, secret),
        }
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        match self {
            Self::Keychain(k) => native::SecretStore::delete(k, ws),
            Self::Dev(k) => native::SecretStore::delete(k, ws),
        }
    }

    fn delete_for_removal<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        match self {
            Self::Keychain(k) => native::SecretStore::delete_for_removal(k, ws),
            Self::Dev(k) => native::SecretStore::delete_for_removal(k, ws),
        }
    }
}

impl<C: CredentialBackend + native::SecretStore> native::SecretStore for CachingCredentials<C> {
    // Tokens are read once when an account starts and written on a renewal, so
    // there is nothing to cache: the inner store answers.
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        native::SecretStore::load(&self.inner, ws)
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        native::SecretStore::save(&self.inner, ws, secret)
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        native::SecretStore::delete(&self.inner, ws)
    }

    fn delete_for_removal<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        native::SecretStore::delete_for_removal(&self.inner, ws)
    }
}

type Cached = (String, Zeroizing<Vec<u8>>);

/// Reads each workspace's credentials from the inner backend at most once per
/// process: the OS keychain prompts on reads, so reconnects use memory. The
/// cache holds the encoded form, zeroized on drop; `save` and `delete` keep it
/// in step.
pub struct CachingCredentials<C> {
    inner: C,
    cache: futures::lock::Mutex<std::collections::HashMap<WorkspaceKey, Cached>>,
}

impl<C: CredentialBackend> CachingCredentials<C> {
    pub fn new(inner: C) -> Arc<Self> {
        Arc::new(Self::with(inner))
    }

    fn with(inner: C) -> Self {
        Self {
            inner,
            cache: Default::default(),
        }
    }
}

impl<C: CredentialBackend> CredentialSource for CachingCredentials<C> {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        Box::pin(async move {
            let mut cache = self.cache.lock().await;
            if let Some((user, bytes)) = cache.get(ws) {
                return decode_credentials(ws, user, bytes).map(Some);
            }
            let loaded = self.inner.load(ws).await?;
            if let Some(c) = &loaded {
                cache.insert(ws.clone(), (c.user_id.clone(), encode_credentials(c)));
            }
            Ok(loaded)
        })
    }
}

impl<C: CredentialBackend> CredentialBackend for CachingCredentials<C> {
    fn save<'a>(&'a self, c: &'a WorkspaceCredentials) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            let mut cache = self.cache.lock().await;
            cache.remove(&c.workspace);
            self.inner.save(c).await?;
            cache.insert(
                c.workspace.clone(),
                (c.user_id.clone(), encode_credentials(c)),
            );
            Ok(())
        })
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            let mut cache = self.cache.lock().await;
            cache.remove(ws);
            self.inner.delete(ws).await
        })
    }

    fn delete_for_removal<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            let mut cache = self.cache.lock().await;
            cache.remove(ws);
            self.inner.delete_for_removal(ws).await
        })
    }
}

/// Redaction rules of every registered provider, for reports written outside
/// the log path (crash reports).
pub fn redaction_rules() -> Arc<dyn redact::RuleSet> {
    Arc::new(slack_redact::Rules::default())
}

#[cfg(test)]
mod registry_tests {
    //! The registry offers both providers: one sign-in screen with every
    //! provider's options, and a workspace is routed to the provider that owns
    //! it. Account files live in a temporary directory.

    use super::*;

    /// Both stores `registry_in` asks for, in memory.
    #[derive(Default)]
    struct Stores {
        slack: slack_auth::MemoryStore,
        native: native::MemorySecrets,
    }

    impl slack::CredentialSource for Stores {
        fn load<'a>(
            &'a self,
            ws: &'a WorkspaceKey,
        ) -> BoxFuture<'a, Result<Option<slack_auth::WorkspaceCredentials>, slack_auth::AuthError>>
        {
            slack::CredentialSource::load(&self.slack, ws)
        }
    }

    impl slack::CredentialBackend for Stores {
        fn save<'a>(
            &'a self,
            c: &'a slack_auth::WorkspaceCredentials,
        ) -> BoxFuture<'a, Result<(), slack_auth::AuthError>> {
            slack::CredentialBackend::save(&self.slack, c)
        }
        fn delete<'a>(
            &'a self,
            ws: &'a WorkspaceKey,
        ) -> BoxFuture<'a, Result<(), slack_auth::AuthError>> {
            slack::CredentialBackend::delete(&self.slack, ws)
        }
    }

    impl native::SecretStore for Stores {
        fn load<'a>(
            &'a self,
            ws: &'a WorkspaceKey,
        ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
            native::SecretStore::load(&self.native, ws)
        }
        fn save<'a>(
            &'a self,
            ws: &'a WorkspaceKey,
            secret: &'a [u8],
        ) -> BoxFuture<'a, Result<(), String>> {
            native::SecretStore::save(&self.native, ws, secret)
        }
        fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
            native::SecretStore::delete(&self.native, ws)
        }
    }

    #[tokio::test]
    async fn the_registry_lists_both_providers_and_one_sign_in_screen() {
        let dir = tempfile::tempdir().unwrap();
        let r = registry_in(
            tokio::runtime::Handle::current(),
            Arc::new(Stores::default()),
            dir.path(),
        );
        let ids: Vec<_> = r.factories().iter().map(|f| f.id().0.clone()).collect();
        assert_eq!(ids, ["slack", "native"]);
        // Each provider's catalog is registered.
        assert_eq!(r.catalogs().len(), 2);
        assert!(r.accounts().is_empty(), "fresh data directory: no accounts");

        let sign_in = r.sign_in().expect("a sign-in screen");
        let options = sign_in.options();
        assert!(
            options
                .iter()
                .any(|o| o.id.ends_with(":browser") && o.fields.iter().any(|f| f.id == "address")),
            "the server option asks for the address: {options:?}"
        );
        // Slack's own options are still there, under the first position.
        assert!(options.iter().any(|o| o.id.starts_with("0:")));
        assert_eq!(options.iter().filter(|o| o.id.starts_with("1:")).count(), 1);
        // A workspace of the native provider is found through its factory.
        let ws = WorkspaceKey::new("native", "w1");
        assert_eq!(r.factory_for(&ws).unwrap().id().0, "native");
    }
}

#[cfg(test)]
mod removal_tests {
    //! Removing a workspace whose sign-in the keychain refuses to delete, over
    //! the stores the app wires. The keychain is a fake: never the real one.

    use super::*;
    use sign_in_api::KeychainError;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct State {
        items: RefCell<BTreeMap<String, (String, Vec<u8>)>>,
        /// The normal delete is refused (an item another build stored).
        refuses: Cell<bool>,
        /// The delete by reference is refused too.
        refuses_reference: Cell<bool>,
        by_reference: RefCell<Vec<String>>,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<State>);

    impl Fake {
        fn with(urls: &[String]) -> Self {
            let fake = Self::default();
            for url in urls {
                let item = ("U1".to_string(), b"damaged".to_vec());
                fake.0.items.borrow_mut().insert(url.clone(), item);
            }
            fake
        }

        fn stored(&self) -> Vec<String> {
            self.0.items.borrow().keys().cloned().collect()
        }

        fn delete_by_reference(&self, url: String) -> Result<(), String> {
            self.0.by_reference.borrow_mut().push(url.clone());
            if self.0.refuses_reference.get() {
                return Err("refused by reference".into());
            }
            self.0.items.borrow_mut().remove(&url);
            Ok(())
        }
    }

    impl Keychain for Fake {
        async fn read(&self, url: &str) -> Result<Option<(String, Vec<u8>)>, KeychainError> {
            Ok(self.0.items.borrow().get(url).cloned())
        }

        async fn write(&self, url: &str, user: &str, secret: &[u8]) -> Result<(), KeychainError> {
            if self.0.refuses.get() {
                return Err(KeychainError::Failed("refused".into()));
            }
            let item = (user.to_string(), secret.to_vec());
            self.0.items.borrow_mut().insert(url.to_string(), item);
            Ok(())
        }

        async fn delete(&self, url: &str) -> Result<(), KeychainError> {
            if self.0.refuses.get() {
                return Err(KeychainError::Failed("refused".into()));
            }
            match self.0.items.borrow_mut().remove(url) {
                Some(_) => Ok(()),
                None => Err(KeychainError::Failed("not found".into())),
            }
        }
    }

    /// Runs `work` with the app's credential store over `keychain`.
    async fn over<F: Future>(
        keychain: &Fake,
        work: impl FnOnce(Arc<CachingCredentials<AppCredentials>>) -> F,
    ) -> F::Output {
        let (tx, rx) = mpsc::unbounded();
        let store = AppCredentials::Keychain(KeychainCredentials { tx });
        let served = serve(rx, keychain.clone(), async |url: String| {
            keychain.delete_by_reference(url)
        });
        futures::join!(work(CachingCredentials::new(store)), served).0
    }

    /// Two workspaces of each provider: the first one is removed.
    fn workspaces() -> [[WorkspaceKey; 2]; 2] {
        ["slack", "native"].map(|p| ["T1", "T2"].map(|id| WorkspaceKey::new(p, id)))
    }

    fn account_files(dir: &std::path::Path) {
        slack_auth::AccountIndex::update(&dir.join("accounts.json"), |index| {
            for id in ["T1", "T2"] {
                index.upsert(slack_auth::Account {
                    workspace: WorkspaceKey::new("slack", id),
                    name: "Example".into(),
                    url: "https://example.slack.com/".parse().unwrap(),
                    user_id: "U1".into(),
                    enterprise_id: None,
                    enterprise_name: None,
                    icon_url: None,
                });
            }
        })
        .unwrap();
        let row = |id: &str| {
            serde_json::json!({
                "workspace": format!("native/{id}"), "name": "Example",
                "address": "example.com", "user_id": "u1"
            })
        };
        let index = serde_json::json!({ "v": 1, "accounts": [row("T1"), row("T2")] });
        std::fs::write(dir.join("native_accounts.json"), index.to_string()).unwrap();
    }

    /// Removes `ws` through the app's registry over `keychain`: the result and
    /// the accounts of that provider still listed.
    async fn remove(
        ws: &WorkspaceKey,
        keychain: &Fake,
    ) -> (Result<(), RemoveError>, Vec<WorkspaceKey>) {
        let dir = tempfile::tempdir().unwrap();
        account_files(dir.path());
        over(keychain, |creds| async {
            let registry = registry_in(tokio::runtime::Handle::current(), creds, dir.path());
            let done = registry.remove_workspace_opt(ws, None).await;
            (done, registry.factory_for(ws).unwrap().accounts())
        })
        .await
    }

    #[tokio::test]
    async fn a_delete_that_works_never_goes_by_reference() {
        for [ws, other] in workspaces() {
            let keychain = Fake::with(&[ws.keychain_url(), other.keychain_url()]);
            let dir = tempfile::tempdir().unwrap();
            account_files(dir.path());
            over(&keychain, |creds| async {
                let registry = registry_in(tokio::runtime::Handle::current(), creds, dir.path());
                let factory = registry.factory_for(&ws).unwrap();
                factory.remove(&ws).await.unwrap();
                assert_eq!(factory.accounts(), vec![other.clone()]);
            })
            .await;
            assert_eq!(keychain.stored(), [other.keychain_url()]);
            assert!(keychain.0.by_reference.borrow().is_empty());
        }
    }

    #[tokio::test]
    async fn a_refused_delete_goes_by_reference_for_that_workspace_only() {
        for [ws, other] in workspaces() {
            let keychain = Fake::with(&[ws.keychain_url(), other.keychain_url()]);
            keychain.0.refuses.set(true);
            let (done, listed) = remove(&ws, &keychain).await;
            assert!(done.is_ok(), "{done:?}");
            assert_eq!(listed, vec![other.clone()]);
            assert_eq!(keychain.stored(), [other.keychain_url()]);
            let by_reference = keychain.0.by_reference.borrow();
            assert!(!by_reference.is_empty());
            assert!(
                by_reference.iter().all(|url| *url == ws.keychain_url()),
                "{by_reference:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_delete_refused_both_ways_keeps_the_workspace() {
        for [ws, other] in workspaces() {
            let keychain = Fake::with(&[ws.keychain_url(), other.keychain_url()]);
            keychain.0.refuses.set(true);
            keychain.0.refuses_reference.set(true);
            let (done, listed) = remove(&ws, &keychain).await;
            assert!(done.is_err());
            assert_eq!(listed, [ws.clone(), other.clone()]);
            assert_eq!(keychain.stored(), [ws.keychain_url(), other.keychain_url()]);
            assert_eq!(*keychain.0.by_reference.borrow(), [ws.keychain_url()]);
        }
    }

    /// Signing in deletes and replaces with the plain calls: a refused item
    /// stays as it is.
    #[tokio::test]
    async fn only_a_removal_goes_by_reference() {
        let [[slack_ws, _], [native_ws, _]] = workspaces();
        let urls = [native_ws.keychain_url(), slack_ws.keychain_url()];
        let keychain = Fake::with(&urls);
        keychain.0.refuses.set(true);
        over(&keychain, |creds| async move {
            let json =
                r#"{"v":1,"token":"xoxc-1","cookie":"xoxd-1","url":"https://example.slack.com/"}"#;
            let fresh = decode_credentials(&slack_ws, "U1", json.as_bytes()).unwrap();
            assert!(CredentialBackend::save(&*creds, &fresh).await.is_err());
            assert!(CredentialBackend::delete(&*creds, &slack_ws).await.is_err());
            let saved = native::SecretStore::save(&*creds, &native_ws, b"new").await;
            assert!(saved.is_err());
            assert!(
                native::SecretStore::delete(&*creds, &native_ws)
                    .await
                    .is_err()
            );
        })
        .await;
        assert_eq!(keychain.stored(), urls);
        assert!(keychain.0.by_reference.borrow().is_empty());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use slack_auth::MemoryStore;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counting {
        loads: Arc<AtomicUsize>,
        mem: MemoryStore,
    }
    impl CredentialSource for Counting {
        fn load<'a>(
            &'a self,
            ws: &'a WorkspaceKey,
        ) -> BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            CredentialSource::load(&self.mem, ws)
        }
    }
    impl CredentialBackend for Counting {
        fn save<'a>(&'a self, c: &'a WorkspaceCredentials) -> BoxFuture<'a, Result<(), AuthError>> {
            CredentialBackend::save(&self.mem, c)
        }
        fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), AuthError>> {
            CredentialBackend::delete(&self.mem, ws)
        }
    }

    fn creds(ws: &WorkspaceKey, token: &str) -> WorkspaceCredentials {
        let json = format!(
            r#"{{"v":1,"token":"{token}","cookie":"xoxd-abc","url":"https://example.slack.com/"}}"#
        );
        decode_credentials(ws, "U1", json.as_bytes()).unwrap()
    }

    fn setup() -> (CachingCredentials<Counting>, Arc<AtomicUsize>, WorkspaceKey) {
        let loads = Arc::new(AtomicUsize::new(0));
        let c = CachingCredentials::with(Counting {
            loads: loads.clone(),
            mem: MemoryStore::default(),
        });
        (c, loads, WorkspaceKey::new("slack", "T1"))
    }

    #[test]
    fn one_inner_load_across_reconnects() {
        let (c, loads, ws) = setup();
        futures::executor::block_on(async {
            // Seed the inner store directly so the first load must hit it.
            CredentialBackend::save(&c.inner, &creds(&ws, "xoxc-1"))
                .await
                .unwrap();
            for _ in 0..4 {
                let got = CredentialSource::load(&c, &ws).await.unwrap().unwrap();
                assert_eq!(got.token.expose(), "xoxc-1");
            }
        });
        assert_eq!(loads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn save_and_delete_keep_cache_in_step() {
        let (c, loads, ws) = setup();
        futures::executor::block_on(async {
            CredentialBackend::save(&c, &creds(&ws, "xoxc-2"))
                .await
                .unwrap();
            let got = CredentialSource::load(&c, &ws).await.unwrap().unwrap();
            assert_eq!(got.token.expose(), "xoxc-2");
            assert_eq!(loads.load(Ordering::SeqCst), 0);
            CredentialBackend::delete(&c, &ws).await.unwrap();
            assert!(CredentialSource::load(&c, &ws).await.unwrap().is_none());
            assert_eq!(loads.load(Ordering::SeqCst), 1);
        });
    }
}

#[cfg(test)]
mod dev_tests {
    use super::*;
    use crate::dev_credentials::{DevFile, FILE_NAME};

    fn ws() -> WorkspaceKey {
        WorkspaceKey::new("slack", "T1")
    }

    fn creds() -> WorkspaceCredentials {
        let json =
            r#"{"v":1,"token":"xoxc-abc","cookie":"xoxd-abc","url":"https://example.slack.com/"}"#;
        decode_credentials(&ws(), "U1", json.as_bytes()).unwrap()
    }

    #[test]
    fn credentials_round_trip_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let c = DevCredentials(DevFile::new(dir.path().join("d").join(FILE_NAME)));
        futures::executor::block_on(async {
            assert!(CredentialSource::load(&c, &ws()).await.unwrap().is_none());
            CredentialBackend::save(&c, &creds()).await.unwrap();
            let got = CredentialSource::load(&c, &ws()).await.unwrap().unwrap();
            assert_eq!(got.token.expose(), "xoxc-abc");
            assert_eq!(got.user_id, "U1");
            CredentialBackend::delete(&c, &ws()).await.unwrap();
            assert!(CredentialSource::load(&c, &ws()).await.unwrap().is_none());
        });
    }

    #[test]
    fn a_damaged_sign_in_is_told_apart_and_removed_with_its_workspace() {
        use domain::ProviderFactory as _;
        let dir = tempfile::tempdir().unwrap();
        let f = DevFile::new(dir.path().join(FILE_NAME));
        f.put(&credentials_url(&ws()), "U1", b"damaged").unwrap();
        let c = Arc::new(DevCredentials(f.clone()));
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let err = CredentialSource::load(&*c, &ws()).await.unwrap_err();
            let factory = slack::SlackFactory::new(
                tokio::runtime::Handle::current(),
                dir.path().join("accounts.json"),
                c.clone(),
            )
            .with_backend(c.clone());
            let removed = factory.remove(&ws()).await;
            assert!(removed.is_ok(), "{removed:?}");
            assert!(f.get(&credentials_url(&ws())).unwrap().is_none());
            assert!(matches!(err, AuthError::Damaged), "{err:?}");
        });
    }

    #[test]
    fn credentials_and_keys_share_one_file() {
        use store_sqlite::KeySource as _;
        let dir = tempfile::tempdir().unwrap();
        let f = DevFile::new(dir.path().join("d").join(FILE_NAME));
        let (c, k) = (
            DevCredentials(f.clone()),
            crate::dev_credentials::DevKeys(f),
        );
        futures::executor::block_on(async {
            CredentialBackend::save(&c, &creds()).await.unwrap();
            let key = k
                .get_or_create(&store_sqlite::DbId::Workspace(ws()))
                .await
                .unwrap();
            assert!(CredentialSource::load(&c, &ws()).await.unwrap().is_some());
            assert_eq!(
                *k.get_or_create(&store_sqlite::DbId::Workspace(ws()))
                    .await
                    .unwrap()
                    .to_hex(),
                *key.to_hex()
            );
        });
    }

    #[test]
    fn old_names_leave_the_development_file_once() {
        let dir = tempfile::tempdir().unwrap();
        slack_auth::AccountIndex::update(&dir.path().join("accounts.json"), |idx| {
            idx.upsert(slack_auth::Account {
                workspace: ws(),
                name: "Example".into(),
                url: "https://example.slack.com/".parse().unwrap(),
                user_id: "U1".into(),
                enterprise_id: None,
                enterprise_name: None,
                icon_url: None,
            })
        })
        .unwrap();
        let f = DevFile::new(dir.path().join(FILE_NAME));
        f.put("parla://workspace/T1", "U1", b"old").unwrap();
        let c = DevCredentials(f.clone());
        futures::executor::block_on(async {
            assert!(CredentialSource::load(&c, &ws()).await.unwrap().is_none());
            CredentialBackend::save(&c, &creds()).await.unwrap();
            let n = remove_legacy_dev_items(&f, dir.path()).await.unwrap();
            assert_eq!(n, 1);
            assert!(f.get("parla://workspace/T1").unwrap().is_none());
            assert!(CredentialSource::load(&c, &ws()).await.unwrap().is_some());
            assert_eq!(remove_legacy_dev_items(&f, dir.path()).await.unwrap(), 0);
        });
        // The keychain of the same data dir is cleaned on its own.
        assert!(!dir.path().join(slack_auth::LEGACY_MARKER).exists());
    }

    #[test]
    fn both_providers_name_their_items_alike() {
        assert_eq!(credentials_url(&ws()), "parla://account/slack/T1");
        assert_eq!(
            secret_url(&WorkspaceKey::new("native", "a1")),
            "parla://account/native/a1"
        );
    }

    #[cfg(unix)]
    #[test]
    fn credentials_file_is_0600() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let f = DevFile::new(dir.path().join("d").join(FILE_NAME));
        let c = DevCredentials(f.clone());
        futures::executor::block_on(CredentialBackend::save(&c, &creds())).unwrap();
        let mode = std::fs::metadata(f.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
