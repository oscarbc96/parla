//! The official GIF plugins in the app: install them on demand, load the
//! installed packages and answer the picker.
//!
//! The app ships no plugin code. A catalog entry names the release package
//! (`crate::official`); the user presses Install in the picker or
//! Settings, the package is downloaded and checksum-verified, staged and
//! committed through [`client_plugin_host::install::Installer`], and only then can
//! its component run.
//!
//! - Created at startup as a GPUI global, doing no work then: no engine, no
//!   installer, no file access, no thread. The installer, the wasmtime engine
//!   and the precompile worker come with the first call.
//! - One instance per plugin behind an async mutex, so calls to one provider
//!   are serialised. `activate(invoked)` runs once per instance. A trapped
//!   instance is dropped and the next call makes a new one; three crashes in
//!   a row within a minute stop the retries until the picker is closed.
//! - Installed components run from `plugins/<id>/<version>/plugin.wasm` with
//!   the grant read from `app.db`; `Installer::load` checks the files digest.
//! - Nothing runs until the plugin is installed, enabled and has an
//!   `api_key` secret.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use client_plugin_host::backend::{AppInfo, Appearance, Density};
use client_plugin_host::cache::{
    Compiler, CwasmHashes, MemoryCwasmHashes, PRECOMPILE_SUBCOMMAND, PrecompileCache,
};
use client_plugin_host::caps::Grant;
use client_plugin_host::context::PluginContext;
use client_plugin_host::engine::{PluginEngine, PluginInstance};
use client_plugin_host::install::{
    Blocklist, ConsentRequest, Installer, InstallerConfig, LoadOutcome, PluginSecrets,
    PrecompileQueue, SettingsFile, Staged, grant_from_rows, grant_rows,
};
use client_plugin_host::lifecycle::{BlockEntry, FailureReason, PluginState};
use client_plugin_host::manifest::{Manifest, PluginId};
use client_plugin_host::media::{self, ContentRating, MediaError, MediaItem, MediaPage};
use client_plugin_host::wasmtime::component::Val;
use components::gif_picker::folder::{FOLDER_LIMIT, MY_GIFS, filter, list_folder};
use components::gif_picker::{
    GifError, GifItem, GifPage, GifSource, GifSources, GifTab, GifTabState,
};
use gpui::{App, Global, SharedString, Task};
use settings::{ConfigPaths, GifSettings, PluginsSettings, Settings, SettingsStore};
use tokio::sync::Mutex as AsyncMutex;

use super::backend::{AppBackend, HttpTransport, Transport};
use super::download::{Downloader, HttpDownloader};
use super::exec::ExecResolver;
use super::official::{self, Official, PackageMeta};
use super::safe_mode::{LoadGuard, LoadingMarker};
use super::secrets::{PluginSecretStore, Secrets};
use super::ui::{NoUi, UiSink};

/// The secret the providers read.
pub const API_KEY: &str = "api_key";
/// Items per page (the picker's grid).
pub const PAGE_SIZE: u32 = 24;
/// Crashes in a row that stop the retries.
const CRASH_LIMIT: u32 = 3;
/// The window the crash counter counts over.
const CRASH_WINDOW: Duration = Duration::from_secs(60);
/// `activate`'s deadline (`lifecycle.activate` in the plugin API).
const ACTIVATE_DEADLINE: Duration = Duration::from_secs(1);
/// Debug builds read packages and the packer's unsigned `index.json` from
/// here when set (`mise run client-plugins:package`), instead of the signed
/// index.
#[cfg(debug_assertions)]
const OFFICIAL_PLUGINS_DIR: &str = "PARLA_OFFICIAL_CLIENT_PLUGINS_DIR";
/// How long [`PluginManager::program_found`] keeps its answer.
pub const PROGRAM_FOUND_FOR: Duration = Duration::from_secs(30);
/// Official plugins whose id changed, as (old, new). An install under the
/// old id moves to the new one when the installed plugins load
/// ([`PluginManager::migrate_renamed`]).
const RENAMED: &[(&str, &str)] = &[("github-previewer", "github")];

/// One answer of [`PluginManager::program_found`].
struct Found {
    plugin: String,
    program: String,
    at: Instant,
    found: bool,
}

/// Where the manager works and how it names itself to the plugins.
#[derive(Clone)]
pub struct ManagerConfig {
    /// `$CACHE/parla`: the compiled components live below it.
    pub cache_dir: PathBuf,
    /// `settings.json`, where `plugins.<id>.enabled` is written.
    pub settings_file: PathBuf,
    /// `$CONFIG/parla/plugins`, where installed packages live.
    pub plugins_dir: PathBuf,
    pub app_version: String,
    pub platform: String,
    pub locale: String,
    /// The program that runs the hidden precompile subcommand. `None` is the
    /// running binary; tests point it at `CARGO_BIN_EXE_parla` because the
    /// test harness is not the app.
    pub compiler_program: Option<PathBuf>,
    /// The `app.db` view the installer writes. Opened by the app lazily.
    pub store: Option<Arc<dyn store::AppStore>>,
    /// `app.db` itself, opened on the installer's first use.
    pub sqlite: Option<store_sqlite::SqliteStore>,
    /// Whether official packages are offered at all (tests turn it off).
    packages: bool,
    /// The plugin index's public keys; empty: no index, no official package.
    index_keys: Vec<String>,
    /// Where the last good index and its signature are kept (`<data_dir>`).
    /// `None` keeps it in memory only.
    index_cache_dir: Option<PathBuf>,
    /// A folder with packages and the packer's unsigned `index.json`, used
    /// instead of the signed index (debug builds, tests).
    local_packages: Option<PathBuf>,
    /// Where a package comes from (tests script it).
    downloader: Arc<dyn Downloader>,
    /// Where the plugin's `ui` calls go. The app hops them to the UI thread;
    /// tests that never run a view keep the refusing default.
    ui: Arc<dyn UiSink>,
    /// Who asks the user before a plugin's write runs. The app gives its
    /// confirmation window; with `None` (tests that post nothing) every
    /// write is refused.
    confirmer: Option<Arc<dyn write_confirm::Confirmer>>,
    /// `<data_dir>/plugins-loading`, written around every load and install
    /// commit (plugin safe mode). `None` (most tests) writes nothing.
    loading_marker: Option<Arc<LoadingMarker>>,
    /// Multiplies every plugin deadline; 1 in the app.
    deadline_scale: u32,
    /// What "now" is when the held index's `expires` is checked (tests set
    /// it; the app reads the wall clock at the moment of the action).
    clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
}

impl ManagerConfig {
    pub fn new(cache_dir: impl Into<PathBuf>, settings_file: impl Into<PathBuf>) -> Self {
        let settings_file = settings_file.into();
        let plugins_dir = settings_file
            .parent()
            .map(|p| p.join("plugins"))
            .unwrap_or_else(|| PathBuf::from("plugins"));
        Self {
            cache_dir: cache_dir.into(),
            settings_file,
            plugins_dir,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            platform: std::env::consts::OS.to_owned(),
            locale: "en".to_owned(),
            compiler_program: None,
            store: None,
            sqlite: None,
            packages: true,
            index_keys: super::index::public_keys(),
            index_cache_dir: None,
            #[cfg(debug_assertions)]
            local_packages: std::env::var_os(OFFICIAL_PLUGINS_DIR).map(PathBuf::from),
            #[cfg(not(debug_assertions))]
            local_packages: None,
            downloader: Arc::new(HttpDownloader::new()),
            ui: Arc::new(NoUi),
            confirmer: None,
            loading_marker: None,
            deadline_scale: 1,
            clock: Arc::new(jiff::Timestamp::now),
        }
    }

    /// Tests only: the time the index's `expires` is compared with.
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    pub fn with_compiler_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.compiler_program = Some(program.into());
        self
    }

    pub fn with_plugins_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.plugins_dir = dir.into();
        self
    }

    pub fn with_store(mut self, store: Arc<dyn store::AppStore>) -> Self {
        self.store = Some(store);
        self
    }

    pub fn with_sqlite(mut self, sqlite: store_sqlite::SqliteStore) -> Self {
        self.store = Some(sqlite.app());
        self.sqlite = Some(sqlite);
        self
    }

    pub fn with_downloader(mut self, downloader: Arc<dyn Downloader>) -> Self {
        self.downloader = downloader;
        self
    }

    /// Where a plugin's UI requests are carried.
    pub fn with_ui(mut self, ui: Arc<dyn UiSink>) -> Self {
        self.ui = ui;
        self
    }

    /// Who is asked before a plugin's write runs.
    pub fn with_confirmer(mut self, confirmer: Arc<dyn write_confirm::Confirmer>) -> Self {
        self.confirmer = Some(confirmer);
        self
    }

    /// Where a load in flight is recorded, so a launch after a crash mid-load
    /// turns that plugin off ([`super::safe_mode`]).
    pub fn with_loading_marker(mut self, marker: Arc<LoadingMarker>) -> Self {
        self.loading_marker = Some(marker);
        self
    }

    /// Tests only: multiplies every plugin deadline (instantiation and
    /// calls) for a loaded machine; the app keeps 1.
    pub fn with_deadline_scale(mut self, scale: u32) -> Self {
        self.deadline_scale = scale.max(1);
        self
    }

    /// The plugin index's public keys (the build's baked-in ones by default).
    pub fn with_index_keys(mut self, keys: Vec<String>) -> Self {
        self.index_keys = keys;
        self
    }

    /// Keeps the last good plugin index in `dir`, for offline launches.
    pub fn with_index_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.index_cache_dir = Some(dir.into());
        self
    }

    /// Reads official packages from `dir` and its unsigned `index.json`
    /// (what `mise run client-plugins:package` writes) instead of the signed
    /// index.
    pub fn with_local_packages(mut self, dir: impl Into<PathBuf>) -> Self {
        self.local_packages = Some(dir.into());
        self
    }

    /// Tests only: pretend this build has no package, so entries show
    /// `Unavailable`.
    pub fn without_packages(mut self) -> Self {
        self.packages = false;
        self
    }
}

/// A provider as the picker and the settings page show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderInfo {
    pub id: String,
    /// The service's own spelling (`GIPHY`, `KLIPY`).
    pub title: String,
    /// The components catalog key of its one-line description.
    pub description_key: &'static str,
    /// The hosts it will talk to, from the catalog.
    pub hosts: Vec<String>,
    /// Where the user creates a key (https).
    pub key_url: Option<String>,
    pub state: ProviderState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderState {
    /// Installed, enabled and with a key.
    Ready,
    /// Installed but not enabled or without a key.
    NeedsSetup,
    /// The catalog names it but the user has not installed it.
    NotInstalled,
    /// No package in this build.
    Unavailable,
}

impl ProviderState {
    pub fn installed(self) -> bool {
        matches!(self, Self::Ready | Self::NeedsSetup)
    }
}

/// Why and when a plugin last stopped: the Plugins card shows it until the
/// user restarts or disables the plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginStop {
    pub reason: FailureReason,
    /// The memory cap the store had, in MiB (the manifest's `memory_mb`).
    pub memory_mb: u32,
    pub at: Instant,
}

/// One loaded instance and the settings entry it was made for.
struct Loaded {
    instance: PluginInstance,
    entry: String,
    /// The installed version it was built from.
    version: String,
    /// The stop generation it was made in; a stale one is rebuilt.
    guard: super::ui::StopGuard,
}

/// Three crashes in a row within a minute stop the retries.
#[derive(Default)]
struct Crashes {
    first: Option<Instant>,
    count: u32,
    blocked: bool,
}

impl Crashes {
    /// Counts one crash; returns whether retries are now blocked.
    fn record(&mut self) -> bool {
        let now = Instant::now();
        match self.first {
            Some(first) if now.duration_since(first) <= CRASH_WINDOW => self.count += 1,
            _ => {
                self.first = Some(now);
                self.count = 1;
            }
        }
        if self.count >= CRASH_LIMIT {
            self.blocked = true;
        }
        self.blocked
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// One plugin's instance slot and crash counter.
struct Slot {
    loaded: AsyncMutex<Option<Loaded>>,
    crashes: Mutex<Crashes>,
}

impl Slot {
    fn new() -> Self {
        Self {
            loaded: AsyncMutex::new(None),
            crashes: Mutex::new(Crashes::default()),
        }
    }

    fn crash(&self) -> bool {
        self.crashes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .record()
    }

    fn blocked(&self) -> bool {
        self.crashes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .blocked
    }

    fn survived(&self) {
        self.crashes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

/// An installed package as the picker runs it.
#[derive(Clone)]
struct InstalledPlugin {
    version: String,
    manifest: Arc<Manifest>,
    grant: Arc<Grant>,
    /// Whose data it keeps: the install row's source and authors.
    owner: super::web::PluginOwner,
}

/// Whose data a plugin keeps: its install row's source and authors.
fn owner_of_row(source: &str, authors: Option<&str>) -> super::web::PluginOwner {
    super::web::PluginOwner {
        source: source.to_owned(),
        authors: authors.unwrap_or_default().to_owned(),
    }
}

/// One precompile job: nothing waits for it.
enum PrecompileJob {
    Compile {
        id: String,
        version: String,
        wasm: PathBuf,
    },
    Forget {
        id: String,
        version: String,
    },
}

/// The background `.cwasm` queue over [`PrecompileCache`]. One worker thread,
/// created with the installer and idle on its channel until a job arrives.
struct Precompiler {
    tx: std::sync::mpsc::Sender<PrecompileJob>,
    cache: Arc<PrecompileCache>,
}

impl Precompiler {
    fn new(cache: Arc<PrecompileCache>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<PrecompileJob>();
        let worker = cache.clone();
        std::thread::Builder::new()
            .name("parla-client-plugin-precompile".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        PrecompileJob::Compile { id, version, wasm } => {
                            let _ = worker.ensure(&id, &version, &wasm);
                        }
                        PrecompileJob::Forget { id, version } => {
                            let _ = worker.invalidate(&id, &version);
                        }
                    }
                }
            })
            .expect("spawn the plugin precompile worker");
        Self { tx, cache }
    }
}

impl PrecompileQueue for Precompiler {
    fn queue(&self, id: &PluginId, version: &str, wasm: PathBuf) {
        let _ = self.tx.send(PrecompileJob::Compile {
            id: id.as_str().to_owned(),
            version: version.to_owned(),
            wasm,
        });
    }

    fn forget(&self, id: &PluginId, version: &str) {
        let _ = self.tx.send(PrecompileJob::Forget {
            id: id.as_str().to_owned(),
            version: version.to_owned(),
        });
    }

    fn with_packages_closed(
        &self,
        f: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.cache.with_packages_closed(f)
    }
}

struct State {
    config: ManagerConfig,
    transport: Arc<dyn Transport>,
    engine: PluginEngine,
    cache: OnceLock<Result<Arc<PrecompileCache>, String>>,
    precompiler: OnceLock<Arc<Precompiler>>,
    /// One slot per plugin id that was called (installed plugins only).
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    /// Whether a provider's `api_key` exists, as last read (`None` unknown).
    keys: Mutex<HashMap<&'static str, bool>>,
    /// The install pipeline; made on first use.
    installer: AsyncMutex<Option<Installer>>,
    /// The installed packages, from the last load or install.
    installed: Mutex<HashMap<String, InstalledPlugin>>,
    /// Staged packages waiting for the install dialog's answer, with the
    /// grant it shows, and whether the user asked for the channel's latest
    /// (no explicit version, no pin followed): that choice never writes a
    /// pin. At most one per catalog plugin; a cancel drops it, which removes
    /// the staging folder.
    pending: Mutex<HashMap<&'static str, (Staged, Grant, bool)>>,
    /// The package chosen with "Install from file…" waiting for the install
    /// dialog's answer, with the grant it shows. At most one.
    pending_file: Mutex<Option<(Staged, Grant)>>,
    /// The last stop of each catalog plugin (keyed by the static catalog
    /// id, so at most one entry per plugin).
    stops: Mutex<HashMap<&'static str, PluginStop>>,
    loaded: AtomicBool,
    /// The last answer of [`PluginManager::program_found`]. One entry.
    found: Mutex<Option<Found>>,
    /// One stop generation per plugin id that stopped or ran.
    gens: Mutex<HashMap<String, super::ui::StopGen>>,
    /// One cancel signal per plugin id (what its panel's Cancel reaches).
    cancels: Mutex<HashMap<String, super::backend::CancelSignal>>,
    /// Installed plugins the last load could not run, with the reason
    /// (bounded by the installed plugins).
    incompatible: Mutex<HashMap<String, String>>,
    /// The last verified plugin index (one), or the local packer index.
    /// Shared with the installer's blocklist, which reads it per check.
    index: Arc<Mutex<Option<Arc<CurrentIndex>>>>,
    /// The installed plugins the signed index blocks, as of the last capture
    /// (bounded by the installed plugins).
    blocks: Mutex<HashMap<String, PluginBlock>>,
    /// Whether the on-disk index cache was read (once per launch).
    index_cache_read: AtomicBool,
    /// Pins an automatic install dropped, waiting for the toast: one per
    /// plugin id (the latest wins).
    pin_notices: Mutex<HashMap<String, PinDropped>>,
    /// Automatic update outcomes waiting for the toast: one per plugin id
    /// (the latest wins).
    update_notices: Mutex<HashMap<String, UpdateNotice>>,
    /// Plugins the index newly blocked, waiting for the toast: one per
    /// plugin id (bounded by the installed plugins).
    block_notices: Mutex<HashMap<String, BlockNotice>>,
    /// The launch's background index refresh and auto-update (one).
    launch_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The channel `set_channel` saved while a commit of that plugin ran
    /// (the commit's reset of the entry must not undo it).
    channel_saved: Mutex<HashMap<String, settings::PluginChannel>>,
}

/// A pin an automatic install could not keep: the plugin was installed at
/// `installed` instead of `pinned`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinDropped {
    pub id: String,
    pub pinned: String,
    pub installed: String,
}

/// What an automatic update did to one plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateNoticeKind {
    /// The newer version is installed.
    Updated,
    /// The newer version asks for new permissions: it waits for the user.
    NeedsConsent,
}

/// An automatic update's outcome for the toast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateNotice {
    pub id: String,
    /// The version installed, or the one that waits for consent.
    pub version: String,
    pub kind: UpdateNoticeKind,
}

/// Why the signed index turned an installed plugin off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginBlock {
    /// The index's reason (English); empty when it gave none.
    pub reason: String,
    /// An `https` advisory URL.
    pub advisory: Option<String>,
    /// Flagged malicious.
    pub malicious: bool,
}

impl From<&BlockEntry> for PluginBlock {
    fn from(e: &BlockEntry) -> Self {
        Self {
            reason: cap_reason(&e.reason),
            advisory: e.advisory.clone(),
            malicious: e.malicious,
        }
    }
}

/// The longest reason shown, in characters: the index is signed but its
/// text is the registry's, and a toast or card is not the place for an essay.
const REASON_MAX: usize = 200;

fn cap_reason(reason: &str) -> String {
    if reason.chars().count() <= REASON_MAX {
        return reason.to_owned();
    }
    let mut out: String = reason.chars().take(REASON_MAX - 1).collect();
    out.push('\u{2026}');
    out
}

/// A plugin the index newly blocked, for the toast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockNotice {
    pub id: String,
    /// The name to show: the catalog title or the manifest's.
    pub name: String,
    pub block: PluginBlock,
}

/// The installer's [`Blocklist`]: the verified index the manager holds now
/// (cache or fetched), read at each check. A plugin is matched by its id and
/// installed version whatever its source: an id the signed index names is
/// the official one, and a package from a file claiming it is blocked too
/// (failing closed is the safe side). A local (unsigned) index blocks
/// nothing.
struct IndexBlocklist(Arc<Mutex<Option<Arc<CurrentIndex>>>>);

impl Blocklist for IndexBlocklist {
    fn entry(&self, row: &store::PluginRow) -> Option<BlockEntry> {
        let current = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        let CurrentIndex::Signed(index) = &*current else {
            return None;
        };
        let version = semver::Version::parse(&row.version).ok();
        let b = index.block_for(&row.id, version.as_ref())?;
        Some(BlockEntry {
            reason: b.reason.clone(),
            advisory: b.advisory.clone(),
            malicious: b.malicious,
        })
    }

    fn authoritative(&self) -> bool {
        matches!(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_deref(),
            Some(CurrentIndex::Signed(_))
        )
    }
}

/// What must still hold when an automatic update commits.
struct AutoUpdateGuard {
    version: semver::Version,
    channel: settings::PluginChannel,
}

/// Whether an update's grant points a program at a different binary than
/// the one granted ([`Grant::diff`] ignores paths). A program missing from
/// `old` is the diff's business; one without a path in `old` or `new` counts
/// as rebound.
fn exec_rebound(old: &Grant, new: &Grant) -> bool {
    new.exec.iter().any(|n| {
        old.exec
            .iter()
            .find(|o| o.program == n.program)
            .is_some_and(|o| o.path.is_none() || o.path != n.path)
    })
}

/// Keeps `notice` as the one for its plugin (the latest wins).
fn record_notice(map: &Mutex<HashMap<String, UpdateNotice>>, notice: UpdateNotice) {
    map.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(notice.id.clone(), notice);
}

/// Where official packages come from right now.
enum CurrentIndex {
    Signed(super::index::Index),
    Local(Vec<super::index::LocalEntry>),
}

impl State {
    /// `id`'s stop generation, made on first use.
    fn stop_gen(&self, id: &str) -> super::ui::StopGen {
        self.gens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.to_owned())
            .or_default()
            .clone()
    }

    /// `id`'s cancel signal, made on first use.
    fn cancel_signal(&self, id: &str) -> super::backend::CancelSignal {
        self.cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.to_owned())
            .or_default()
            .clone()
    }

    fn installed(&self, id: &str) -> Option<InstalledPlugin> {
        self.installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    fn is_installed(&self, id: &str) -> bool {
        self.installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
    }

    /// Replaces the snapshot from the installer's loaded set.
    fn capture(&self, installer: &Installer) {
        let mut map = HashMap::new();
        for manifest in installer.installed().manifests() {
            let Some(grant) = installer.grant(&manifest.id) else {
                continue;
            };
            let owner = installer
                .row(&manifest.id)
                .map(|row| owner_of_row(&row.source, row.authors.as_deref()))
                .unwrap_or_default();
            map.insert(
                manifest.id.as_str().to_owned(),
                InstalledPlugin {
                    version: manifest.version.to_string(),
                    manifest: manifest.clone(),
                    grant: Arc::new(grant.clone()),
                    owner,
                },
            );
        }
        *self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = map;
        *self.blocks.lock().unwrap_or_else(PoisonError::into_inner) = installer
            .blocks()
            .iter()
            .map(|(id, e)| (id.as_str().to_owned(), PluginBlock::from(e)))
            .collect();
    }

    /// Why `id` is blocked, if it is.
    fn block_of(&self, id: &str) -> Option<PluginBlock> {
        self.blocks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// Whether the user's settings let `id` run: on, and not blocked.
    fn runs(&self, plugins: &PluginsSettings, id: &str) -> bool {
        enabled(plugins, id) && self.block_of(id).is_none()
    }

    /// Keeps the in-memory grant in step with a re-grant written to app.db.
    fn capture_installed_grant(&self, id: &str, grant: Grant) {
        if let Some(p) = self
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(id)
        {
            p.grant = Arc::new(grant);
        }
    }

    fn remove_installed(&self, id: &str) {
        self.installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }
}

/// Why installing an official plugin did not happen. Nothing was
/// installed. The settings page words each one; the underlying error is
/// logged where it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallFailure {
    /// A program the plugin runs (`gh`) was not found, or its saved path is
    /// unusable.
    ProgramMissing(String),
    /// This build carries no package for the plugin.
    NotInBuild,
    /// The plugin index could not be loaded (offline, nothing cached, or
    /// refused), so whether a package exists is unknown.
    IndexUnavailable,
    /// The signed plugin index held is past its `expires` and no fresh one
    /// could be fetched: installs and updates wait for one.
    IndexExpired,
    /// The download could not reach the server.
    Offline,
    /// The release has no such package (HTTP 404).
    NotPublished,
    /// Any other download failure (server error, too large, bad response).
    Download,
    /// The downloaded package did not match this build's checksum or is
    /// not a valid package.
    Verification,
    /// The plugin needs a newer Parla.
    NeedsNewerApp,
    /// What the plugin may do, or where its program is, changed between the
    /// dialog and Install.
    GrantChanged,
    /// The plugin index blocks it.
    Blocked,
    /// The chosen version is not a runnable entry of the plugin index.
    VersionUnavailable,
    /// It is already installed.
    AlreadyInstalled,
    /// Nothing waits for the install dialog's answer.
    NotPending,
    /// The plugins folder, store or installer failed.
    Failed,
}

/// Why a package chosen with "Install from file…" was refused. Nothing was
/// installed. The settings page words each one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileInstallError {
    /// Not a `.parlaclientplugin` file.
    NotAPackage,
    /// Over the package size, file or folder limits.
    TooLarge,
    /// Not a valid package, or its `plugin.toml` does not parse.
    Invalid,
    /// Its id is an official plugin's, which installs only from the catalog.
    OfficialId,
    /// A plugin with its id is already installed.
    AlreadyInstalled,
    /// It declares `exec`: only official plugins may run programs.
    RunsPrograms,
    /// It needs a newer Parla.
    NeedsNewerApp,
    /// The plugins folder, store or installer failed.
    Failed,
}

/// An installed plugin that came from a file, as the Plugins page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
}

/// The app's GIF providers. Cheap to clone; the work sits in one shared state.
#[derive(Clone)]
pub struct PluginManager {
    state: Arc<State>,
    secrets: Arc<dyn Secrets>,
    secret_remover: Arc<dyn PluginSecrets>,
}

impl Global for PluginManager {}

impl PluginManager {
    /// Builds the manager without touching the disk, the engine, the installer
    /// or the network.
    pub fn with_parts(
        config: ManagerConfig,
        secrets: Arc<dyn Secrets>,
        secret_remover: Arc<dyn PluginSecrets>,
        transport: Arc<dyn Transport>,
    ) -> Self {
        let engine = PluginEngine::new().with_deadline_scale(config.deadline_scale);
        Self {
            state: Arc::new(State {
                config,
                transport,
                engine,
                cache: OnceLock::new(),
                precompiler: OnceLock::new(),
                slots: Mutex::new(HashMap::new()),
                keys: Mutex::new(HashMap::new()),
                installer: AsyncMutex::new(None),
                installed: Mutex::new(HashMap::new()),
                pending: Mutex::new(HashMap::new()),
                pending_file: Mutex::new(None),
                stops: Mutex::new(HashMap::new()),
                loaded: AtomicBool::new(false),
                found: Mutex::new(None),
                gens: Mutex::new(HashMap::new()),
                cancels: Mutex::new(HashMap::new()),
                incompatible: Mutex::new(HashMap::new()),
                index: Arc::new(Mutex::new(None)),
                blocks: Mutex::new(HashMap::new()),
                index_cache_read: AtomicBool::new(false),
                pin_notices: Mutex::new(HashMap::new()),
                update_notices: Mutex::new(HashMap::new()),
                block_notices: Mutex::new(HashMap::new()),
                launch_task: Mutex::new(None),
                channel_saved: Mutex::new(HashMap::new()),
            }),
            secrets,
            secret_remover,
        }
    }

    /// True once the wasmtime engine exists.
    pub fn engine_created(&self) -> bool {
        self.state.engine.is_created()
    }

    /// True once the installer exists (the first install, load or uninstall).
    pub fn installer_created(&self) -> bool {
        self.state.installer.try_lock().is_ok_and(|g| g.is_some())
    }

    /// Instances loaded now (0 or 1 per plugin).
    pub fn instance_count(&self, id: &str) -> usize {
        let Some(slot) = self.slot_of(id) else {
            return 0;
        };
        match slot.loaded.try_lock() {
            Ok(loaded) => usize::from(loaded.is_some()),
            // A call holds it: there is an instance.
            Err(_) => 1,
        }
    }

    /// Whether `id`'s `api_key` is known to exist (`None` until read).
    pub fn key_known(&self, id: &str) -> Option<bool> {
        self.state
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .copied()
    }

    /// Loads the installed packages once (the settings page or picker asks
    /// when it opens). No engine and no component run.
    pub async fn refresh(&self, plugins: &PluginsSettings) {
        if self.state.loaded.load(Ordering::Relaxed) {
            return;
        }
        if let Err(e) = self.load_installed(plugins).await {
            app_core::log::warn(&format!("gif plugins: {e:?}"));
        }
    }

    async fn load_installed(&self, plugins: &PluginsSettings) -> Result<(), GifError> {
        self.ensure_installer().await?;
        if self.state.loaded.load(Ordering::Relaxed) {
            return Ok(());
        }
        // The cached index first: the load blocks what it names, with no
        // network (an offline start keeps a blocked plugin off).
        self.read_index_cache();
        let mut guard = self.state.installer.lock().await;
        // The launch load and a picker or preview can race: the loser finds
        // the set loaded once it holds the lock (`loaded` turns true under it).
        if self.state.loaded.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(installer) = guard.as_mut() else {
            return Err(GifError::Failed("the installer is unavailable".to_owned()));
        };
        let outcomes = installer
            .load(plugins, Instant::now())
            .await
            .map_err(install_error)?;
        let blocked = installer.take_newly_blocked();
        self.state.capture(installer);
        self.record_incompatible(&outcomes);
        for (id, entry) in &blocked {
            self.notify_blocked(id, entry);
        }
        let first = !self.state.loaded.swap(true, Ordering::Relaxed);
        // Every install row, loaded or not, owns its web data store.
        let stores = if first {
            installer.rows().await.ok().map(|rows| {
                rows.iter()
                    .map(|row| {
                        let owner = owner_of_row(&row.source, row.authors.as_deref());
                        super::web::data_store_id(&row.id, &owner)
                    })
                    .collect::<Vec<_>>()
            })
        } else {
            None
        };
        drop(guard);
        if let Some(stores) = stores {
            // The retry of a removal that failed: once, at start.
            self.state.config.ui.installed_stores(stores);
        }
        if first {
            self.migrate_renamed(plugins).await;
            // The cached index right away. A plugin built for an old plugin
            // API cannot run until it is reinstalled, so that waits (the
            // install fetches the index first). Otherwise the network when an
            // official plugin is installed, in the background (a slow or
            // stuck fetch must not hold the plugins back), or inline below.
            self.read_index_cache();
            // A plugin the user turned on that is not installed (its install
            // record lost) and that the held index offers no package for
            // (a cached index from before this build's plugin API): fetch
            // the index now, so it shows as installable, not as missing
            // from this build. Bounded by the downloader's timeout.
            let fetched = self.wanted_but_not_offered(plugins);
            if fetched {
                self.refresh_index().await;
            }
            if self.official_incompatible() {
                self.reinstall_incompatible(plugins, !fetched).await;
            } else {
                if self.official_installed() {
                    let this = self.clone();
                    let auto = plugins.auto_update;
                    let settings = plugins.clone();
                    let run = async move {
                        if !fetched {
                            this.refresh_index().await;
                        }
                        // Launch only: never on a timer.
                        if auto {
                            this.auto_update(&settings).await;
                        }
                    };
                    match tokio::runtime::Handle::try_current() {
                        Ok(handle) => {
                            *self
                                .state
                                .launch_task
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner) = Some(handle.spawn(run));
                        }
                        Err(_) => run.await,
                    }
                }
                // Only third-party ones, which are logged, not reinstalled.
                self.reinstall_incompatible(plugins, !fetched).await;
            }
        }
        Ok(())
    }

    /// Waits for the launch's background index refresh and auto-update, if
    /// one is running (tests and shutdown; nothing else needs it).
    pub async fn wait_launch_tasks(&self) {
        let task = self
            .state
            .launch_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = task {
            drop(task.await);
        }
    }

    /// Installs the newer version of each installed official plugin whose
    /// permissions fit what the user granted. One that asks for more is not
    /// downloaded and waits for the Update chip and the install dialog. A
    /// pinned, turned-off, held, incompatible or being-installed plugin is
    /// left alone, and so is everything under a local (unsigned) index. One
    /// plugin's failure never stops the others; a failure leaves no notice,
    /// so the next launch tries again.
    async fn auto_update(&self, plugins: &PluginsSettings) {
        if self.index_expired() {
            app_core::log::info("plugin index: expired, no automatic updates");
            return;
        }
        for official in official::all() {
            if let Err(e) = self.auto_update_one(official.id, plugins).await {
                app_core::log::warn(&format!("plugin {}: auto-update: {e}", official.id));
            }
        }
    }

    async fn auto_update_one(&self, id: &str, plugins: &PluginsSettings) -> Result<(), String> {
        let Some(installed) = self.state.installed(id) else {
            return Ok(());
        };
        let entry = plugins.entry(id).cloned().unwrap_or_default();
        if !entry.enabled
            || entry.pin.is_some()
            || self.install_pending(id)
            || self
                .state
                .incompatible
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(id)
            || self.held_state(id).await.is_some()
        {
            return Ok(());
        }
        let Some(package) = self.package_for(id, &entry, None, true) else {
            return Ok(());
        };
        if package.version <= installed.manifest.version {
            return Ok(());
        }
        // A local index has no manifest text: nothing to compare.
        let Some(text) = package.manifest.as_deref() else {
            return Ok(());
        };
        let version = package.version.to_string();
        let notice = |kind| UpdateNotice {
            id: id.to_owned(),
            version: version.clone(),
            kind,
        };
        let resolver = super::exec::ExecResolver::new(&self.state.config.settings_file);
        let resolve = |program: &str| resolver.resolve(id, program).filter(|p| p.is_absolute());
        if !Self::fits(&installed.grant, text, resolve) {
            self.push_update_notice(notice(UpdateNoticeKind::NeedsConsent));
            return Ok(());
        }
        // Staged privately: the install dialog's pending entry is never used.
        let (staged, consent, _, latest) = self
            .stage_pick(id, &entry, None, true, false)
            .await
            .map_err(|e| format!("{e:?}"))?;
        // The staged manifest and resolved paths are the authoritative ones.
        if installed.grant.diff(staged.manifest()).added != Grant::default()
            || exec_rebound(&installed.grant, &consent.grant)
        {
            drop(staged);
            self.push_update_notice(notice(UpdateNoticeKind::NeedsConsent));
            return Ok(());
        }
        let only_if = AutoUpdateGuard {
            version: installed.manifest.version.clone(),
            channel: entry.channel,
        };
        if self
            .commit_staged(id, staged, consent.grant, latest, Some(&only_if))
            .await
            .map_err(|e| format!("{e:?}"))?
        {
            self.push_update_notice(notice(UpdateNoticeKind::Updated));
        } else {
            app_core::log::info(&format!("plugin {id}: auto-update dropped, state changed"));
        }
        Ok(())
    }

    /// Whether the manifest in `text` asks for nothing `grant` lacks and
    /// leaves every granted program on the same binary (`resolve` gives a
    /// program's path now). An unparsable one does not fit.
    fn fits(grant: &Grant, text: &str, resolve: impl Fn(&str) -> Option<PathBuf>) -> bool {
        let Ok(m) = client_plugin_host::manifest::parse(
            text,
            client_plugin_host::manifest::ManifestSource::Package,
        ) else {
            return false;
        };
        let mut new = Grant::from_manifest(&m);
        for e in &mut new.exec {
            e.path = resolve(&e.program);
        }
        grant.diff(&m).added == Grant::default() && !exec_rebound(grant, &new)
    }

    fn push_update_notice(&self, notice: UpdateNotice) {
        record_notice(&self.state.update_notices, notice);
        self.state.config.ui.pin_notices();
    }

    /// The automatic update outcomes since the last call, one per plugin,
    /// for the toast.
    pub fn take_update_notices(&self) -> Vec<UpdateNotice> {
        let mut notices: Vec<UpdateNotice> = self
            .state
            .update_notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, n)| n)
            .collect();
        notices.sort_by(|a, b| a.id.cmp(&b.id));
        notices
    }

    /// Replaces the incompatible set with the last load's.
    fn record_incompatible(&self, outcomes: &[LoadOutcome]) {
        let mut map = self
            .state
            .incompatible
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.clear();
        map.extend(outcomes.iter().filter_map(|o| match o {
            LoadOutcome::Incompatible(id, reason) => Some((id.as_str().to_owned(), reason.clone())),
            _ => None,
        }));
    }

    /// Reinstalls each official plugin built for a plugin API this app no
    /// longer provides with this build's package, keeping its data and the
    /// user's `plugins.<id>` entry (on or off, settings, program paths). A
    /// local one is only logged: the user installs a new build. A failed
    /// reinstall (offline, no package) is logged and tried at the next launch.
    /// `refresh: false` when the caller just fetched the index.
    async fn reinstall_incompatible(&self, plugins: &PluginsSettings, refresh: bool) {
        let found: Vec<(String, String)> = self
            .state
            .incompatible
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(id, reason)| (id.clone(), reason.clone()))
            .collect();
        for (id, reason) in found {
            if official::get(&id).is_none() {
                app_core::log::warn(&format!("plugin {id}: not loaded: {reason}"));
                continue;
            }
            match self.reinstall(&id, plugins, refresh).await {
                Ok(()) => {
                    self.state
                        .incompatible
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&id);
                    app_core::log::info(&format!("plugin {id}: reinstalled for this plugin API"));
                }
                Err(e) => app_core::log::warn(&format!("plugin {id}: not reinstalled: {e}")),
            }
        }
    }

    async fn reinstall(
        &self,
        id: &str,
        plugins: &PluginsSettings,
        refresh: bool,
    ) -> Result<(), String> {
        let mut entry = plugins.entry(id).cloned().unwrap_or_default();
        let package = self
            .prepare_pick_with(id, &entry, None, true, refresh)
            .await
            .map_err(|e| format!("{e:?}"))?
            .1;
        self.commit_install(id, true)
            .await
            .map_err(|e| format!("{e:?}"))?;
        if self.note_dropped_pin(id, &package) {
            entry.pin = None;
        }
        // The install wrote `{ "enabled": true }`; the user's entry wins.
        self.write_entry(id, &entry)?;
        if !entry.enabled {
            self.disable(id).await?;
        }
        Ok(())
    }

    /// Moves an install of an official plugin under its old id
    /// ([`RENAMED`]) to the new id: the new package is installed with the
    /// permissions the user already accepted for the same manifest, the
    /// user's `plugins.<old>` entry (on or off, settings, program paths)
    /// becomes `plugins.<new>`, and the old install and entry are removed.
    /// When both ids are installed (a move that stopped after the new
    /// install, or `new` installed by hand) only the old one is removed.
    /// A quarantined or blocked old install is left as it is. When a move
    /// fails (offline, no package in this build) the old install stays and
    /// the next load tries again.
    async fn migrate_renamed(&self, plugins: &PluginsSettings) {
        for (old, new) in RENAMED {
            if !self.state.is_installed(old) {
                continue;
            }
            if let Some(state) = self.held_state(old).await {
                app_core::log::info(&format!("plugin {old}: {state:?}, not moved to {new}"));
                continue;
            }
            let moved = if self.state.is_installed(new) {
                self.finish_rename(old, new, plugins).await
            } else {
                self.migrate(old, new, plugins).await
            };
            match moved {
                Ok(()) => app_core::log::info(&format!("plugin {old}: moved to {new}")),
                Err(e) => app_core::log::warn(&format!("plugin {old}: not moved to {new}: {e}")),
            }
        }
    }

    /// `Quarantined` or `Blocked` when `id` is held by the host.
    async fn held_state(&self, id: &str) -> Option<PluginState> {
        let plugin = PluginId::parse(id)?;
        let guard = self.state.installer.lock().await;
        let state = guard.as_ref()?.lifecycle(&plugin)?.state;
        matches!(state, PluginState::Quarantined | PluginState::Blocked).then_some(state)
    }

    async fn migrate(&self, old: &str, new: &str, plugins: &PluginsSettings) -> Result<(), String> {
        let mut entry = plugins.entry(old).cloned().unwrap_or_default();
        // The new id resolves the user's program paths from its own entry.
        self.write_entry(new, &entry)?;
        let package = self
            .prepare_pick(new, &entry, None, true)
            .await
            .map_err(|e| format!("{e:?}"))?
            .1;
        self.commit_install(new, true)
            .await
            .map_err(|e| format!("{e:?}"))?;
        if self.note_dropped_pin(new, &package) {
            entry.pin = None;
        }
        // The install wrote `{ "enabled": true }`; the user's entry wins.
        self.write_entry(new, &entry)?;
        if !entry.enabled {
            self.disable(new).await?;
        }
        self.drop_renamed(old).await
    }

    /// Both ids are installed: the new entry keeps its own settings unless
    /// it is missing or untouched, then takes the old one's.
    async fn finish_rename(
        &self,
        old: &str,
        new: &str,
        plugins: &PluginsSettings,
    ) -> Result<(), String> {
        let untouched = plugins
            .entry(new)
            .is_none_or(|e| *e == settings::PluginEntry::default());
        if let Some(entry) = plugins.entry(old).filter(|_| untouched) {
            self.write_entry(new, entry)?;
            if !entry.enabled {
                self.disable(new).await?;
            }
        }
        self.drop_renamed(old).await
    }

    fn write_entry(&self, id: &str, entry: &settings::PluginEntry) -> Result<(), String> {
        let json = serde_json::to_string(entry).map_err(|e| e.to_string())?;
        settings::edit_file(&self.state.config.settings_file, &["plugins", id], &json)
            .map_err(|e| format!("cannot save the plugin setting: {e}"))
            .map(drop)
    }

    async fn disable(&self, id: &str) -> Result<(), String> {
        let plugin = PluginId::parse(id).ok_or_else(|| id.to_owned())?;
        let mut guard = self.state.installer.lock().await;
        let installer = guard.as_mut().ok_or("the installer is unavailable")?;
        installer
            .set_enabled(&plugin, false, Instant::now())
            .await
            .map_err(|e| e.to_string())?;
        self.state.capture(installer);
        Ok(())
    }

    /// Removes the old id's install and entry. Its keychain secrets failing
    /// to clear is logged, not fatal: the install and entry are gone.
    async fn drop_renamed(&self, old: &str) -> Result<(), String> {
        let old_id = PluginId::parse(old).ok_or_else(|| old.to_owned())?;
        if let Some(e) = self
            .remove_reporting_secrets(&old_id)
            .await
            .map_err(|e| format!("{e:?}"))?
        {
            app_core::log::warn(&format!("plugin {old}: secrets not removed: {e}"));
        }
        settings::remove_key_in_file(&self.state.config.settings_file, &["plugins", old])
            .map_err(|e| format!("cannot save the plugin setting: {e}"))
            .map(drop)
    }

    /// Creates the installer on first use. `app.db` is opened here, once.
    async fn ensure_installer(&self) -> Result<(), GifError> {
        if self.state.installer.try_lock().is_ok_and(|g| g.is_some()) {
            return Ok(());
        }
        let mut guard = self.state.installer.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let config = &self.state.config;
        if let Some(sqlite) = &config.sqlite {
            sqlite.open_app().await.map_err(|e| {
                app_core::log::warn(&format!("gif plugins: cannot open app.db: {e}"));
                GifError::Failed("the plugin store is unavailable".to_owned())
            })?;
        }
        let Some(store) = config.store.clone() else {
            return Err(GifError::Failed(
                "the plugin store is unavailable".to_owned(),
            ));
        };
        let cache = self.cache()?;
        let precompile: Arc<dyn PrecompileQueue> = self.precompiler(cache);
        let app_version = semver::Version::parse(&config.app_version)
            .unwrap_or_else(|_| semver::Version::new(0, 0, 0));
        *guard = Some(Installer::new(InstallerConfig {
            plugins_dir: config.plugins_dir.clone(),
            app_version,
            store,
            settings: Arc::new(SettingsFile(config.settings_file.clone())),
            secrets: self.secret_remover.clone(),
            precompile,
            blocklist: Arc::new(IndexBlocklist(self.state.index.clone())) as Arc<dyn Blocklist>,
            resolve_exec: super::exec::installer_resolver(super::exec::ExecResolver::new(
                &config.settings_file,
            )),
        }));
        Ok(())
    }

    /// Installs official plugin `id` without asking: [`Self::prepare_install`]
    /// then [`Self::commit_install`] with the manifest's own capabilities.
    /// For a caller that cannot show the install dialog (the GIF picker).
    pub async fn install(&self, id: &str) -> Result<(), GifError> {
        let gif_error = |e: InstallFailure| match e {
            InstallFailure::IndexExpired => GifError::IndexExpired,
            e => GifError::Failed(format!("{e:?}")),
        };
        let entry = self.entry_in_file(id);
        let package = self
            .prepare_pick(id, &entry, None, true)
            .await
            .map_err(gif_error)?
            .1;
        self.commit_install(id, true).await.map_err(gif_error)?;
        // The pin was dropped by the commit; say so.
        self.note_dropped_pin(id, &package);
        Ok(())
    }

    /// The `plugins.<id>` entry in the settings file (default when absent).
    fn entry_in_file(&self, id: &str) -> settings::PluginEntry {
        settings::plugin_entry_in_file(&self.state.config.settings_file, id).unwrap_or_default()
    }

    /// Records that `package` replaced a pin that no longer resolves; true
    /// when it did.
    fn note_dropped_pin(&self, id: &str, package: &PackageMeta) -> bool {
        let Some(pinned) = package.dropped_pin.clone() else {
            return false;
        };
        self.state
            .pin_notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                id.to_owned(),
                PinDropped {
                    id: id.to_owned(),
                    pinned,
                    installed: package.version.to_string(),
                },
            );
        // Whatever path ran this, the app shows it (one place).
        self.state.config.ui.pin_notices();
        true
    }

    /// The pins automatic installs dropped since the last call, one per
    /// plugin, for the toast.
    pub fn take_pin_notices(&self) -> Vec<PinDropped> {
        let mut map = self
            .state
            .pin_notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut notices: Vec<PinDropped> = map.drain().map(|(_, n)| n).collect();
        notices.sort_by(|a, b| a.id.cmp(&b.id));
        notices
    }

    /// Saves `id`'s channel. Nothing else in its entry changes; the caller
    /// then installs the new channel's pick through consent.
    pub fn set_channel(&self, id: &str, channel: settings::PluginChannel) -> Result<(), String> {
        let file = &self.state.config.settings_file;
        self.state
            .channel_saved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_owned(), channel);
        match channel {
            settings::PluginChannel::Beta => {
                settings::edit_file(file, &["plugins", id, "channel"], "\"beta\"").map(drop)
            }
            settings::PluginChannel::Stable => {
                settings::remove_key_in_file(file, &["plugins", id, "channel"]).map(drop)
            }
        }
        .map_err(|e| format!("cannot save the plugin setting: {e}"))
    }

    /// Downloads, verifies and stages official plugin `id`, and returns what
    /// the install dialog shows. Nothing is installed: the staged package
    /// waits for [`Self::commit_install`]. A second prepare for the same
    /// plugin replaces the first.
    ///
    /// `version` is the exact version to stage (the version picker's
    /// choice); without it the newest runnable one on the plugin's channel.
    /// A version that is not a runnable, unblocked index entry is
    /// [`InstallFailure::VersionUnavailable`].
    pub async fn prepare_install(
        &self,
        id: &str,
        version: Option<semver::Version>,
    ) -> Result<ConsentRequest, InstallFailure> {
        let entry = self.entry_in_file(id);
        self.prepare_pick(id, &entry, version, false)
            .await
            .map(|(consent, _)| consent)
    }

    /// [`Self::prepare_install`] for `entry`'s channel. `follow_pin`: with no
    /// `version`, the entry's pin picks the package (the automatic paths);
    /// a pin that no longer resolves falls back to the channel's newest and
    /// the package says so in `dropped_pin`.
    async fn prepare_pick(
        &self,
        id: &str,
        entry: &settings::PluginEntry,
        version: Option<semver::Version>,
        follow_pin: bool,
    ) -> Result<(ConsentRequest, PackageMeta), InstallFailure> {
        self.prepare_pick_with(id, entry, version, follow_pin, true)
            .await
    }

    /// [`Self::prepare_pick`]; `refresh: false` keeps the index as it is
    /// (the caller just refreshed it).
    async fn prepare_pick_with(
        &self,
        id: &str,
        entry: &settings::PluginEntry,
        version: Option<semver::Version>,
        follow_pin: bool,
        refresh: bool,
    ) -> Result<(ConsentRequest, PackageMeta), InstallFailure> {
        let official = official::get(id).ok_or(InstallFailure::NotInBuild)?;
        // An earlier staged package for this plugin goes first.
        self.drop_pending(official.id);
        let (staged, consent, package, latest) = self
            .stage_pick(id, entry, version, follow_pin, refresh)
            .await?;
        let previous = self
            .state
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(official.id, (staged, consent.grant.clone(), latest));
        drop(previous);
        Ok((consent, package))
    }

    /// Downloads, verifies and stages the pick without touching the pending
    /// map: the caller owns the [`Staged`] package. `latest` is whether the
    /// commit should leave no pin.
    async fn stage_pick(
        &self,
        id: &str,
        entry: &settings::PluginEntry,
        version: Option<semver::Version>,
        follow_pin: bool,
        refresh: bool,
    ) -> Result<(Staged, ConsentRequest, PackageMeta, bool), InstallFailure> {
        let official = official::get(id).ok_or(InstallFailure::NotInBuild)?;
        if !self.state.config.packages {
            return Err(InstallFailure::NotInBuild);
        }
        // An install start reads the newest index (or keeps the cached one).
        if refresh {
            self.refresh_index().await;
        }
        // Checked after the refresh: a fresh index clears it.
        if self.index_expired() {
            app_core::log::warn(&format!("plugin {id}: the plugin index has expired"));
            return Err(InstallFailure::IndexExpired);
        }
        let Some(package) = self.package_for(id, entry, version.as_ref(), follow_pin) else {
            if version.is_some() && !self.index_expected_but_missing() {
                app_core::log::warn(&format!("plugin {id}: that version is not in the index"));
                return Err(InstallFailure::VersionUnavailable);
            }
            if self.index_expected_but_missing() {
                app_core::log::warn(&format!("plugin {id}: the plugin index is not loaded"));
                return Err(InstallFailure::IndexUnavailable);
            }
            app_core::log::warn(&format!("plugin {id}: no package in the plugin index"));
            return Err(InstallFailure::NotInBuild);
        };
        // The UI disables Install until every declared program resolves. Do
        // the same check here: a missing gh must not download or stage a
        // package that cannot be granted.
        if official.kind == official::OfficialKind::Renderer {
            let resolver = super::exec::ExecResolver::new(&self.state.config.settings_file);
            let manifest = official::manifest(id).ok_or(InstallFailure::NotInBuild)?;
            for rule in &manifest.capabilities.exec {
                if resolver.resolve(id, &rule.program).is_none() {
                    app_core::log::warn(&format!(
                        "plugin {id}: {} not found: {:?}",
                        rule.program,
                        resolver.user_path(id, &rule.program)
                    ));
                    return Err(InstallFailure::ProgramMissing(rule.program.clone()));
                }
            }
        }
        // "Latest" is what the user asked for here, whatever the index says
        // by the time the commit runs.
        let latest = version.is_none() && !(follow_pin && entry.pin.is_some());
        let bytes = self.download(official.id, &package).await?;
        self.ensure_installer().await.map_err(|e| {
            app_core::log::warn(&format!("plugin {id}: installer: {e:?}"));
            InstallFailure::Failed
        })?;
        std::fs::create_dir_all(&self.state.config.plugins_dir).map_err(|e| {
            app_core::log::warn(&format!(
                "gif plugins: cannot create the plugins folder: {e}"
            ));
            InstallFailure::Failed
        })?;
        let guard = self.state.installer.lock().await;
        let Some(installer) = guard.as_ref() else {
            return Err(InstallFailure::Failed);
        };
        let staged = installer
            .stage_from_bytes(&bytes, package.sha256)
            .map_err(|e| install_failure(id, e))?;
        // The package must be the one the index describes, not only bytes
        // with its checksum: same id, version and plugin API.
        let m = staged.manifest();
        if m.id.as_str() != id
            || m.version != package.version
            || package.api.is_some_and(|api| api != m.api)
        {
            app_core::log::warn(&format!(
                "plugin {id}: the package says {} {} api {}.{}, the index {} {:?}",
                m.id.as_str(),
                m.version,
                m.api.0,
                m.api.1,
                package.version,
                package.api
            ));
            return Err(InstallFailure::Verification);
        }
        let consent = installer
            .consent_request(&staged)
            .await
            .map_err(|e| install_failure(id, e))?;
        drop(guard);
        Ok((staged, consent, package, latest))
    }

    /// Whether a staged package of `id` waits for the install dialog.
    pub fn install_pending(&self, id: &str) -> bool {
        self.state
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
    }

    /// Answers the install dialog for `id`: `accepted` commits the staged
    /// package with the grant the dialog showed; otherwise the staged
    /// package is dropped and nothing is written.
    pub async fn commit_install(&self, id: &str, accepted: bool) -> Result<(), InstallFailure> {
        let pending = self
            .state
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        let Some((staged, grant, latest)) = pending else {
            return Err(InstallFailure::NotPending);
        };
        if !accepted {
            drop(staged);
            return Ok(());
        }
        self.commit_staged(id, staged, grant, latest, None)
            .await
            .map(drop)
    }

    /// Commits `staged` with `grant`: the part of [`Self::commit_install`]
    /// after the pending entry is taken.
    async fn commit_staged(
        &self,
        id: &str,
        staged: Staged,
        grant: Grant,
        latest: bool,
        only_if: Option<&AutoUpdateGuard>,
    ) -> Result<bool, InstallFailure> {
        // The dialog may have stayed open, or the download run long, past
        // the index's expiry.
        if self.index_expired() {
            drop(staged);
            return Err(InstallFailure::IndexExpired);
        }
        let mut guard = self.state.installer.lock().await;
        let Some(installer) = guard.as_mut() else {
            return Err(InstallFailure::Failed);
        };
        // Under the installer lock, nothing else installs or removes: what
        // an automatic update decided on must still hold.
        if let Some(only_if) = only_if
            && !self.auto_update_still_applies(id, only_if)
        {
            return Ok(false);
        }
        let _loading = self.loading(id, &staged.manifest().name);
        let chosen = staged.manifest().version.clone();
        let before = self.entry_in_file(id);
        self.state
            .channel_saved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        if self.state.is_installed(id) {
            // The running instance goes first: its views and prompts belong
            // to code that is about to be replaced, and the next call loads
            // whichever version the commit leaves installed (the old one
            // when it fails).
            self.stop(id);
            self.drop_slot(id);
        }
        installer
            .commit(staged, grant)
            .await
            .map_err(|e| install_failure(id, e))?;
        self.state.capture(installer);
        self.state.loaded.store(true, Ordering::Relaxed);
        self.drop_slot(id);
        drop(guard);
        if let Err(e) = self.write_pin(id, &before, &chosen, latest) {
            app_core::log::warn(&format!("plugin {id}: pin not saved: {e}"));
        }
        Ok(true)
    }

    /// Whether `id` is still installed at the version an automatic update
    /// started from, still on, unpinned, on the same channel, and the user's
    /// install dialog has nothing staged for it.
    fn auto_update_still_applies(&self, id: &str, only_if: &AutoUpdateGuard) -> bool {
        let entry = self.entry_in_file(id);
        self.state
            .installed(id)
            .is_some_and(|p| p.manifest.version == only_if.version)
            && entry.enabled
            && entry.pin.is_none()
            && entry.channel == only_if.channel
            && !self.install_pending(id)
    }

    /// After an install of `installed`: the entry keeps its channel and
    /// carries no pin when `installed` is the channel's newest, else pins it.
    fn write_pin(
        &self,
        id: &str,
        before: &settings::PluginEntry,
        installed: &semver::Version,
        latest: bool,
    ) -> Result<(), String> {
        let current = self.entry_in_file(id);
        let mut entry = current.clone();
        // A channel saved during the commit beats the one it started with.
        let channel = self
            .state
            .channel_saved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id)
            .unwrap_or(before.channel);
        entry.channel = channel;
        entry.pin = self
            .versions_for(id, channel)
            .first()
            .filter(|newest| !latest && newest.version != *installed)
            .map(|_| installed.to_string());
        if entry == current {
            return Ok(());
        }
        self.write_entry(id, &entry)
    }

    /// Stages a `.parlaclientplugin` chosen with "Install from file…" and returns
    /// what the install dialog shows: an unverified file (no checksum) with
    /// every capability its manifest declares. Nothing is installed: the
    /// staged package waits for [`Self::commit_file_install`]. A package
    /// with an official plugin's id, one that asks to run programs, or a
    /// malformed or oversized one is refused and its staging folder removed. Nothing from the package is
    /// logged.
    pub async fn prepare_file_install(
        &self,
        path: &std::path::Path,
    ) -> Result<ConsentRequest, FileInstallError> {
        if path.extension().and_then(|e| e.to_str()) != Some(client_plugin_host::package::EXTENSION)
        {
            return Err(FileInstallError::NotAPackage);
        }
        // An earlier staged file goes first: at most one waits.
        self.drop_pending_file();
        self.ensure_installer()
            .await
            .map_err(|_| FileInstallError::Failed)?;
        std::fs::create_dir_all(&self.state.config.plugins_dir).map_err(|e| {
            app_core::log::warn(&format!(
                "plugins: cannot create the plugins folder: {}",
                e.kind()
            ));
            FileInstallError::Failed
        })?;
        let guard = self.state.installer.lock().await;
        let Some(installer) = guard.as_ref() else {
            return Err(FileInstallError::Failed);
        };
        let staged = installer
            .stage_from_file(path)
            .map_err(file_install_error)?;
        // Official plugins install only from the catalog, checksum verified.
        if official::get(staged.manifest().id.as_str()).is_some() {
            return Err(FileInstallError::OfficialId);
        }
        // Only official plugins may run programs (`exec`) for now.
        if !staged.manifest().capabilities.exec.is_empty() {
            return Err(FileInstallError::RunsPrograms);
        }
        let consent = installer
            .consent_request(&staged)
            .await
            .map_err(file_install_error)?;
        drop(guard);
        let previous = self
            .state
            .pending_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace((staged, consent.grant.clone()));
        drop(previous);
        Ok(consent)
    }

    /// Whether a package chosen from a file waits for the install dialog.
    pub fn file_install_pending(&self) -> bool {
        self.state
            .pending_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Answers the install dialog for the package chosen from a file:
    /// `accepted` commits it with the grant the dialog showed (the
    /// manifest's capabilities, nothing more); otherwise the staged package
    /// is dropped and nothing is written.
    pub async fn commit_file_install(&self, accepted: bool) -> Result<(), FileInstallError> {
        let pending = self
            .state
            .pending_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((staged, grant)) = pending else {
            return Err(FileInstallError::Failed);
        };
        if !accepted {
            drop(staged);
            return Ok(());
        }
        let installed_id = staged.manifest().id.to_string();
        let mut guard = self.state.installer.lock().await;
        let Some(installer) = guard.as_mut() else {
            return Err(FileInstallError::Failed);
        };
        let _loading = self.loading(&installed_id, &staged.manifest().name);
        let replaces = self.state.is_installed(&installed_id);
        installer
            .commit(staged, grant)
            .await
            .map_err(file_install_error)?;
        self.state.capture(installer);
        self.state.loaded.store(true, Ordering::Relaxed);
        if replaces {
            // The new package replaces the running one.
            self.stop(&installed_id);
        }
        self.drop_slot(&installed_id);
        Ok(())
    }

    /// The installed plugins that came from a file (every installed plugin
    /// that is not in the official catalog), by name.
    pub fn local_plugins(&self) -> Vec<LocalPlugin> {
        let mut out: Vec<LocalPlugin> = self
            .state
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(id, _)| official::get(id).is_none())
            .map(|(id, p)| LocalPlugin {
                id: id.clone(),
                name: match &p.manifest.name {
                    client_plugin_host::manifest::LocalisedText::Literal(name) => name.clone(),
                    client_plugin_host::manifest::LocalisedText::Key(_) => id.clone(),
                },
                version: p.version.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Drops the staged file package, if any (its folder goes with it).
    fn drop_pending_file(&self) {
        let previous = self
            .state
            .pending_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(previous);
    }

    /// Drops `id`'s staged package, if any (its folder goes with it).
    fn drop_pending(&self, id: &str) {
        let previous = self
            .state
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        drop(previous);
    }

    /// Removes `id`: folder, `app.db` rows, grants and its keychain secrets.
    pub async fn uninstall(&self, id: &str, plugins: &PluginsSettings) -> Result<(), GifError> {
        let plugin = PluginId::parse(id).ok_or(GifError::NeedsSetup)?;
        self.load_installed(plugins).await?;
        self.remove(&plugin).await
    }

    /// [`Self::uninstall`] once the installed plugins are loaded.
    async fn remove(&self, plugin: &PluginId) -> Result<(), GifError> {
        match self.remove_reporting_secrets(plugin).await? {
            Some(e) => Err(GifError::Failed(e)),
            None => Ok(()),
        }
    }

    /// [`Self::remove`], with a keychain error returned apart: the plugin is
    /// removed either way.
    async fn remove_reporting_secrets(
        &self,
        plugin: &PluginId,
    ) -> Result<Option<String>, GifError> {
        let id = plugin.as_str();
        let mut guard = self.state.installer.lock().await;
        let Some(installer) = guard.as_mut() else {
            return Err(GifError::Failed("the installer is unavailable".to_owned()));
        };
        // Its web data store, named before the install row is gone.
        let store = self
            .state
            .installed(id)
            .map(|p| super::web::data_store_id(id, &p.owner));
        let removed = installer
            .uninstall(plugin, false)
            .await
            .map_err(install_error)?;
        self.state.capture(installer);
        self.state.remove_installed(id);
        self.state
            .pin_notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        self.forget_stop(id);
        self.drop_slot(id);
        // Its open panels and pending write prompts go with it.
        self.stop(id);
        // The web data it kept goes too, once its views are closed.
        self.state.config.ui.uninstalled(id, store);
        self.state
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        Ok(removed.secrets_error)
    }

    /// The package an install of official plugin `id` uses now: the signed
    /// index's entry for the plugin's channel and pin in `plugins`, or the
    /// local packer index's row. A pin that no longer resolves (blocked, gone
    /// or not runnable here) falls back to the channel's newest and is named
    /// in `dropped_pin`. `None` before an index was read, without a key, or
    /// when no entry fits. Memory only: no disk or network.
    pub fn package(&self, id: &str, plugins: &PluginsSettings) -> Option<PackageMeta> {
        let entry = plugins.entry(id).cloned().unwrap_or_default();
        self.package_for(id, &entry, None, true)
    }

    /// The versions a picker offers for `id`, newest first, on its channel in
    /// `plugins`. Empty without a signed index.
    pub fn versions(&self, id: &str, plugins: &PluginsSettings) -> Vec<PackageMeta> {
        let channel = plugins
            .entry(id)
            .map_or_else(Default::default, |e| e.channel);
        self.versions_for(id, channel)
    }

    fn versions_for(&self, id: &str, channel: settings::PluginChannel) -> Vec<PackageMeta> {
        if !self.state.config.packages {
            return Vec::new();
        }
        let Some(current) = self
            .state
            .index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return Vec::new();
        };
        let CurrentIndex::Signed(index) = &*current else {
            return Vec::new();
        };
        let Ok(app) = semver::Version::parse(&self.state.config.app_version) else {
            return Vec::new();
        };
        super::index::versions(index, id, &app, parla_client_plugin_api::supports, channel)
            .into_iter()
            .map(|e| meta_of(e, None))
            .collect()
    }

    /// [`Self::package`] for one entry. `version` asks for exactly that one
    /// (no fallback); otherwise the entry's pin is followed when
    /// `follow_pin`, and the channel's newest is picked when it is not.
    fn package_for(
        &self,
        id: &str,
        entry: &settings::PluginEntry,
        version: Option<&semver::Version>,
        follow_pin: bool,
    ) -> Option<PackageMeta> {
        if !self.state.config.packages {
            return None;
        }
        let current = self
            .state
            .index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        match &*current {
            CurrentIndex::Local(rows) => rows
                .iter()
                .find(|r| r.id == id)
                .filter(|r| version.is_none_or(|v| r.version == *v))
                .map(|r| PackageMeta {
                    version: r.version.clone(),
                    file: r.file.clone(),
                    sha256: r.sha256,
                    url: String::new(),
                    api: None,
                    dropped_pin: None,
                    manifest: None,
                }),
            CurrentIndex::Signed(index) => {
                let app = semver::Version::parse(&self.state.config.app_version).ok()?;
                let pick = |pin: Option<&semver::Version>| {
                    super::index::select(
                        index,
                        id,
                        &app,
                        parla_client_plugin_api::supports,
                        entry.channel,
                        pin,
                    )
                };
                if let Some(version) = version {
                    return pick(Some(version)).map(|e| meta_of(e, None));
                }
                let pin = entry.pin.as_deref().filter(|_| follow_pin);
                let parsed = pin.and_then(|p| semver::Version::parse(p).ok());
                if let Some(found) = parsed.as_ref().and_then(|p| pick(Some(p))) {
                    return Some(meta_of(found, None));
                }
                pick(None).map(|e| meta_of(e, pin.map(str::to_owned)))
            }
        }
    }

    /// Whether an official plugin turned on in `plugins` is not installed and
    /// the held index (if any) offers no package of it this build can run.
    /// Only with a signed index to fetch.
    fn wanted_but_not_offered(&self, plugins: &PluginsSettings) -> bool {
        let config = &self.state.config;
        if !config.packages || config.local_packages.is_some() || config.index_keys.is_empty() {
            return false;
        }
        official::all().any(|o| {
            plugins.entry(o.id).is_some_and(|e| e.enabled)
                && !self.state.is_installed(o.id)
                && self.package(o.id, plugins).is_none()
        })
    }

    /// Whether an official plugin is installed.
    fn official_installed(&self) -> bool {
        official::all().any(|o| self.state.is_installed(o.id))
    }

    /// Whether an official plugin failed to load for its plugin API (and
    /// needs a reinstall from the index).
    fn official_incompatible(&self) -> bool {
        let incompatible = self
            .state
            .incompatible
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        official::all().any(|o| incompatible.contains_key(o.id))
    }

    /// Whether this build has an index key but holds no index (offline with
    /// nothing cached, or every copy refused): the plugin browser then
    /// fetches it once when it opens.
    pub fn index_expected_but_missing(&self) -> bool {
        let config = &self.state.config;
        config.local_packages.is_none()
            && !config.index_keys.is_empty()
            && self
                .state
                .index
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
    }

    /// Whether the signed index held is past its `expires` now. Installs,
    /// version picks and updates are refused meanwhile; installed plugins
    /// keep running and the index's block list still applies. Read at the
    /// moment of the action: no timer. A local (unsigned) index or none held
    /// never expires.
    pub fn index_expired(&self) -> bool {
        let current = self
            .state
            .index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match current.as_deref() {
            Some(CurrentIndex::Signed(index)) => index.expired_at((self.state.config.clock)()),
            _ => false,
        }
    }

    /// Fetches the signed plugin index once, verifies it and keeps it (in
    /// memory and in the cache folder) unless it is older than the one held.
    /// Called at launch with an official plugin installed (in the
    /// background) or turned on with no package held for it, and when an
    /// install starts; never on a timer. Offline or
    /// on a bad index the last good one stays. Without a key nothing is
    /// fetched.
    pub async fn refresh_index(&self) {
        let config = &self.state.config;
        if !config.packages {
            return;
        }
        if let Some(dir) = &config.local_packages {
            let rows = std::fs::read(dir.join(super::index::INDEX_FILE))
                .map(|b| super::index::parse_local(&b))
                .unwrap_or_else(|e| {
                    app_core::log::warn(&format!("plugin index: cannot read the local index: {e}"));
                    Vec::new()
                });
            self.set_index(CurrentIndex::Local(rows));
            return;
        }
        if config.index_keys.is_empty() {
            return;
        }
        self.read_index_cache();
        let fetch = |file: &'static str| {
            let url = super::index::index_url(file);
            let downloader = config.downloader.clone();
            async move { downloader.fetch(&url).await }
        };
        let (bytes, sig) = match futures::future::join(
            fetch(super::index::INDEX_FILE),
            fetch(super::index::SIG_FILE),
        )
        .await
        {
            (Ok(bytes), Ok(sig)) => (bytes, sig),
            (Err(e), _) | (_, Err(e)) => {
                app_core::log::info(&format!("plugin index: not fetched: {e}"));
                return;
            }
        };
        let Ok(sig) = String::from_utf8(sig) else {
            app_core::log::warn("plugin index: the signature is not text");
            return;
        };
        match self.accept_index(&bytes, &sig, true) {
            // A newer index may name a plugin that is installed.
            Ok(true) => self.enforce_blocklist().await,
            Ok(false) => {}
            Err(e) => app_core::log::warn(&format!("plugin index: refused: {e}")),
        }
    }

    /// Checks the installed plugins against the index just accepted: each
    /// newly listed one is stopped, turned Blocked and reported once. Nothing
    /// happens before the installer loaded the plugins (the load reads the
    /// same index itself).
    async fn enforce_blocklist(&self) {
        let mut guard = self.state.installer.lock().await;
        let Some(installer) = guard.as_mut() else {
            return;
        };
        let done = installer.enforce_blocklist(Instant::now()).await;
        self.state.capture(installer);
        drop(guard);
        for (id, e) in &done.failed {
            app_core::log::warn(&format!("plugin index: {id} not blocked: {e}"));
        }
        for (id, entry) in &done.newly {
            self.cancel(id.as_str());
            self.stop(id.as_str());
            self.drop_slot(id.as_str());
            self.notify_blocked(id, entry);
        }
    }

    /// Queues the toast for a plugin the index blocked (one per plugin).
    fn notify_blocked(&self, id: &PluginId, entry: &BlockEntry) {
        let id = id.as_str();
        let name = official::get(id).map_or_else(
            || {
                self.state
                    .installed(id)
                    .and_then(|p| match &p.manifest.name {
                        client_plugin_host::manifest::LocalisedText::Literal(n) => Some(n.clone()),
                        client_plugin_host::manifest::LocalisedText::Key(_) => None,
                    })
                    .unwrap_or_else(|| id.to_owned())
            },
            |o| o.title.to_owned(),
        );
        self.state
            .block_notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                id.to_owned(),
                BlockNotice {
                    id: id.to_owned(),
                    name,
                    block: PluginBlock::from(entry),
                },
            );
        self.state.config.ui.pin_notices();
    }

    /// The plugins the index blocked since the last call, one each, for the
    /// toast.
    pub fn take_block_notices(&self) -> Vec<BlockNotice> {
        let mut notices: Vec<BlockNotice> = self
            .state
            .block_notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, n)| n)
            .collect();
        notices.sort_by(|a, b| a.id.cmp(&b.id));
        notices
    }

    /// Why the signed index turned `id` off, if it did: its card shows it in
    /// place of the switch.
    pub fn block_of(&self, id: &str) -> Option<PluginBlock> {
        self.state.block_of(id)
    }

    /// Verifies an index and keeps it unless it is older than the one held.
    /// With `persist`, a kept index is also written to the cache folder while
    /// the index lock is held, so two refreshes cannot leave the older one on
    /// disk. `Ok(true)` when it was kept.
    fn accept_index(
        &self,
        bytes: &[u8],
        sig: &str,
        persist: bool,
    ) -> Result<bool, super::index::IndexError> {
        let index = super::index::verify(bytes, sig, &self.state.config.index_keys)?;
        let mut current = self
            .state
            .index
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let last = match current.as_deref() {
            Some(CurrentIndex::Signed(held)) => Some(held.sequence),
            _ => None,
        };
        super::index::accept(&index, last)?;
        if last == Some(index.sequence) {
            return Ok(false);
        }
        *current = Some(Arc::new(CurrentIndex::Signed(index)));
        if persist {
            self.write_index_cache(bytes, sig);
        }
        Ok(true)
    }

    fn set_index(&self, index: CurrentIndex) {
        *self
            .state
            .index
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(index));
    }

    /// Reads the cached index once per launch, verified like a fetched one.
    fn read_index_cache(&self) {
        if self.state.config.index_keys.is_empty()
            || self.state.index_cache_read.swap(true, Ordering::Relaxed)
        {
            return;
        }
        let Some(dir) = &self.state.config.index_cache_dir else {
            return;
        };
        let (Ok(bytes), Ok(sig)) = (
            std::fs::read(dir.join(super::index::INDEX_FILE)),
            std::fs::read_to_string(dir.join(super::index::SIG_FILE)),
        ) else {
            return;
        };
        if let Err(e) = self.accept_index(&bytes, &sig, false) {
            app_core::log::warn(&format!("plugin index: the cached copy is refused: {e}"));
        }
    }

    /// Keeps the index and its signature for offline launches. Each file is
    /// replaced whole through its own temporary file (unique per process and
    /// write, so another launch writing at once never shares it); a pair
    /// torn by a crash fails verification and is ignored. Called only with
    /// the index lock held.
    fn write_index_cache(&self, bytes: &[u8], sig: &str) {
        static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(dir) = &self.state.config.index_cache_dir else {
            return;
        };
        let write = |name: &str, data: &[u8]| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let n = WRITES.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!("{name}.{}.{n}.tmp", std::process::id()));
            // A failed write removes its temporary file: names never repeat,
            // so a leftover would stay for good.
            std::fs::write(&tmp, data)
                .and_then(|()| std::fs::rename(&tmp, dir.join(name)))
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&tmp);
                })
        };
        if let Err(e) = write(super::index::INDEX_FILE, bytes)
            .and_then(|()| write(super::index::SIG_FILE, sig.as_bytes()))
        {
            app_core::log::warn(&format!("plugin index: not cached: {e}"));
        }
    }

    async fn download(&self, id: &str, package: &PackageMeta) -> Result<Vec<u8>, InstallFailure> {
        if let Some(dir) = &self.state.config.local_packages {
            let path = dir.join(&package.file);
            return std::fs::read(&path).map_err(|e| {
                app_core::log::warn(&format!("gif plugin {id}: cannot read the package: {e}"));
                InstallFailure::Download
            });
        }
        self.state
            .config
            .downloader
            .fetch(&package.url)
            .await
            .map_err(|e| {
                app_core::log::warn(&format!("gif plugin {id}: download failed: {e}"));
                download_failure(&e)
            })
    }

    /// The catalog providers in `gifs.providers` order, reading each one's key
    /// from the secret store.
    pub async fn providers(
        &self,
        gifs: &GifSettings,
        plugins: &PluginsSettings,
    ) -> Vec<ProviderInfo> {
        self.refresh(plugins).await;
        let mut out = Vec::new();
        for id in &gifs.providers {
            let Some(official) = official::get(id) else {
                continue;
            };
            let has_key = self
                .secrets
                .keys(id)
                .await
                .is_ok_and(|keys| keys.iter().any(|k| k == API_KEY));
            self.state
                .keys
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(official.id, has_key);
            out.push(self.info(official, self.state_for(official, plugins)));
        }
        out
    }

    /// [`providers`](Self::providers) for render, without the secret store: an
    /// enabled provider whose key was not read yet is `Ready`, and a missing
    /// key comes back as [`GifError::NeedsSetup`] from [`load`](Self::load).
    pub fn providers_cached(
        &self,
        gifs: &GifSettings,
        plugins: &PluginsSettings,
    ) -> Vec<ProviderInfo> {
        let mut out = Vec::new();
        for id in &gifs.providers {
            let Some(official) = official::get(id) else {
                continue;
            };
            out.push(self.info(official, self.state_for(official, plugins)));
        }
        out
    }

    fn state_for(&self, official: Official, plugins: &PluginsSettings) -> ProviderState {
        if !self.state.config.packages {
            return ProviderState::Unavailable;
        }
        // An installed plugin runs whether or not the index is reachable.
        if !self.state.is_installed(official.id) {
            return if self.package(official.id, plugins).is_some() {
                ProviderState::NotInstalled
            } else {
                ProviderState::Unavailable
            };
        }
        // A blocked provider is not "needs set-up" (a key would not help):
        // the picker shows it as unavailable.
        if self.state.block_of(official.id).is_some() {
            return ProviderState::Unavailable;
        }
        let has_key = self.key_known(official.id);
        if self.state.runs(plugins, official.id) && has_key != Some(false) {
            ProviderState::Ready
        } else {
            ProviderState::NeedsSetup
        }
    }

    /// Reads every catalog provider's key names once (the settings page and
    /// the picker call it when they first open).
    pub async fn prime_keys(&self) {
        for official in official::media() {
            let has_key = self
                .secrets
                .keys(official.id)
                .await
                .is_ok_and(|keys| keys.iter().any(|k| k == API_KEY));
            self.state
                .keys
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(official.id, has_key);
        }
    }

    /// Stores `key` (an empty one is ignored) and enables the provider. The
    /// settings file watcher applies `plugins.<id>.enabled` like a hand edit.
    pub async fn set_up(&self, id: &str, key: &str) -> Result<(), GifError> {
        let official = official::get(id).ok_or(GifError::NeedsSetup)?;
        if !self.state.is_installed(id) {
            return Err(GifError::NeedsSetup);
        }
        let key = key.trim();
        if !key.is_empty() {
            self.secrets
                .set(official.id, API_KEY, domain::SecretText::new(key))
                .await
                .map_err(GifError::Failed)?;
            self.state
                .keys
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(official.id, true);
        }
        set_enabled(&self.state.config.settings_file, official.id, true).map_err(GifError::Failed)
    }

    /// Removes the provider's key (the switch stays as it is; the tab then
    /// asks for set-up again).
    pub async fn remove_key(&self, id: &str) -> Result<(), GifError> {
        let official = official::get(id).ok_or(GifError::NeedsSetup)?;
        self.secrets
            .delete(official.id, API_KEY)
            .await
            .map_err(GifError::Failed)?;
        self.state
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(official.id, false);
        Ok(())
    }

    /// One page: `media::trending` when `query` is blank, else
    /// `media::search`.
    pub async fn load(
        &self,
        id: &str,
        query: Option<&str>,
        cursor: Option<&str>,
        gifs: &GifSettings,
        plugins: &PluginsSettings,
    ) -> Result<GifPage, GifError> {
        let Some(_official) = official::get(id).filter(|_| self.state.config.packages) else {
            return Err(GifError::NeedsSetup);
        };
        self.load_installed(plugins).await?;
        if !self.state.runs(plugins, id) {
            return Err(GifError::NeedsSetup);
        }
        let Some(installed) = self.state.installed(id) else {
            return Err(GifError::NeedsSetup);
        };
        // Nothing runs without a key: no instance is made and no request is
        // sent until the set-up card has stored one. The answer is cached
        // until the next set-up or removal.
        let has_key = match self.key_known(id) {
            Some(known) => known,
            None => {
                let has = self
                    .secrets
                    .keys(id)
                    .await
                    .is_ok_and(|keys| keys.iter().any(|k| k == API_KEY));
                self.state
                    .keys
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(official::get(id).map_or("", |o| o.id), has);
                has
            }
        };
        if !has_key {
            return Err(GifError::NeedsSetup);
        }
        let slot = self.slot(id);
        if slot.blocked() {
            return Err(GifError::Failed(format!(
                "the {id} provider keeps crashing; close the picker to try again"
            )));
        }
        let entry = entry_fingerprint(plugins, id);
        let mut guard = slot.loaded.lock().await;
        // A block that landed while this waited for the slot: nothing is
        // built for a plugin that no longer runs.
        if !self.state.runs(plugins, id) {
            return Err(GifError::NeedsSetup);
        }
        if guard
            .as_ref()
            .is_none_or(|loaded| loaded.instance.trapped() || !loaded.guard.is_live())
        {
            *guard = None;
        }
        if guard
            .as_ref()
            .is_some_and(|loaded| loaded.entry != entry || loaded.version != installed.version)
        {
            // The plugin's settings changed: a new instance reads them.
            *guard = None;
            self.reload(id);
        }
        if guard.is_none() {
            match self.build(id, &installed, plugins).await {
                Ok(loaded) => *guard = Some(loaded),
                Err(e) => {
                    fail(&slot, &e);
                    return Err(e);
                }
            }
        }
        let loaded = guard.as_mut().expect("made above");
        let rating = ContentRating::from_setting(&gifs.rating);
        let query = query.filter(|q| !q.trim().is_empty());
        let media_id = media_id(&installed.manifest, id);
        let page = match query {
            Some(query) => {
                media::search(
                    &self.state.engine,
                    &mut loaded.instance,
                    &media_id,
                    query,
                    cursor,
                    PAGE_SIZE,
                    rating,
                )
                .await
            }
            None => {
                media::trending(
                    &self.state.engine,
                    &mut loaded.instance,
                    &media_id,
                    cursor,
                    PAGE_SIZE,
                    rating,
                )
                .await
            }
        };
        match page {
            Ok(page) => {
                slot.survived();
                Ok(gif_page(page))
            }
            Err(e) => {
                let trapped = loaded.instance.trapped();
                self.note_failure(id, &loaded.instance);
                if trapped {
                    *guard = None;
                    self.stop(id);
                }
                let mapped = map_error(id, e);
                if trapped {
                    fail(&slot, &mapped);
                }
                Err(mapped)
            }
        }
    }

    /// Records that `id`'s store ended for `reason` with a cap of
    /// `memory_mb` MiB. Only catalog plugins are kept, one entry each.
    pub fn record_stop(&self, id: &str, reason: FailureReason, memory_mb: u32) {
        let Some(official) = official::get(id) else {
            return;
        };
        self.state
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                official.id,
                PluginStop {
                    reason,
                    memory_mb,
                    at: Instant::now(),
                },
            );
    }

    /// The last stop of `id`, until Restart, Disable or uninstall clears it.
    pub fn last_stop(&self, id: &str) -> Option<PluginStop> {
        self.state
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .copied()
    }

    /// Forgets `id`'s stop (the user disabled it, or it was uninstalled).
    pub fn forget_stop(&self, id: &str) {
        self.state
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }

    /// **Restart** on the stopped card: forgets the stop, the crash counter
    /// and any instance, so the next use loads the plugin fresh.
    pub fn restart(&self, id: &str) {
        self.forget_stop(id);
        self.stop(id);
        self.drop_slot(id);
    }

    /// Cancels the HTTP requests `id` has in flight (the Cancel button of a
    /// slow panel): each ends with `cancelled`. Requests it starts later are
    /// not affected, and nothing else about the plugin changes.
    pub fn cancel(&self, id: &str) {
        self.state.cancel_signal(id).cancel();
    }

    /// Bumps `id`'s stop generation: what its running instance still has in
    /// flight (a panel to open, a write already approved) is refused from now
    /// on. Nothing is told to the UI.
    pub fn bump_stop(&self, id: &str) {
        self.state.stop_gen(id).bump();
    }

    /// `id` stopped: its generation is bumped, then the app closes its panels
    /// and declines its write prompts. The bump comes first, so a call that
    /// races the UI hop is already stale.
    fn stop(&self, id: &str) {
        self.bump_stop(id);
        self.state.config.ui.stopped(id);
    }

    /// `id`'s instance is rebuilt for a settings change: the generation is
    /// bumped, its panels close and the write prompts of the old instance are
    /// declined (they can no longer be approved).
    fn reload(&self, id: &str) {
        self.bump_stop(id);
        self.state.config.ui.reloaded(id);
    }

    /// Drops `id`'s instance, crash counter and block.
    fn drop_slot(&self, id: &str) {
        self.state
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }

    /// Records a stop when `instance`'s failed call was the plugin's doing.
    fn note_failure(&self, id: &str, instance: &PluginInstance) {
        if let Some(reason) = instance.failure() {
            self.record_stop(id, reason, instance.memory_mb());
        }
    }

    /// The picker closed: drop the instances (the engine stays) and clear the
    /// crash counters, so reopening retries.
    pub fn closed(&self) {
        self.state
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    // ------------------------------------------------------------ internals

    /// Lists `id` in the loading marker until the guard drops (no marker,
    /// no guard).
    fn loading(
        &self,
        id: &str,
        name: &client_plugin_host::manifest::LocalisedText,
    ) -> Option<LoadGuard> {
        let marker = self.state.config.loading_marker.as_ref()?;
        Some(marker.begin(id, &literal_or(name, id)))
    }

    /// Test hook: holds `id`'s instance slot while `during` runs, as a call
    /// that is mid-build would, so a test can land a block behind it.
    #[doc(hidden)]
    pub async fn hold_slot_during<R>(&self, id: &str, during: impl Future<Output = R>) -> R {
        let slot = self.slot(id);
        let _held = slot.loaded.lock().await;
        during.await
    }

    fn slot(&self, id: &str) -> Arc<Slot> {
        let mut slots = self
            .state
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        slots.get(id).cloned().unwrap_or_else(|| {
            // Keyed by the plugin's own id: two local plugins never share
            // an instance or a crash counter.
            let slot = Arc::new(Slot::new());
            slots.insert(id.to_owned(), slot.clone());
            slot
        })
    }

    fn slot_of(&self, id: &str) -> Option<Arc<Slot>> {
        self.state
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    fn info(&self, official: Official, state: ProviderState) -> ProviderInfo {
        ProviderInfo {
            id: official.id.to_owned(),
            title: official.title.to_owned(),
            description_key: official.description_key,
            hosts: official.hosts.iter().map(|h| (*h).to_owned()).collect(),
            key_url: official.key_url.map(str::to_owned),
            state,
        }
    }

    fn app_info(&self) -> AppInfo {
        AppInfo {
            app_version: self.state.config.app_version.clone(),
            platform: self.state.config.platform.clone(),
            locale: self.state.config.locale.clone(),
            // The picker's appearance does not change what a provider asks
            // for; the host API needs a value.
            appearance: Appearance::Light,
            density: Density::Cozy,
        }
    }

    /// The compiled-component cache, made on first use. Its hashes live in
    /// memory for now: a new launch compiles each installed plugin once.
    fn cache(&self) -> Result<Arc<PrecompileCache>, GifError> {
        let cache = self.state.cache.get_or_init(|| {
            let compiler = precompiler_command(self.state.config.compiler_program.as_deref())
                .map_err(|e| format!("cannot name the app binary: {e}"))?;
            // TODO(app.db): keep the `.cwasm` hashes across launches with a
            // store-backed `CwasmHashes`; in memory, each launch compiles the
            // installed plugins once (about 0.2 s each in the child process).
            let hashes: Arc<dyn CwasmHashes> = Arc::new(MemoryCwasmHashes::default());
            Ok(Arc::new(PrecompileCache::new(
                self.state.config.cache_dir.join("plugins/compiled"),
                compiler,
                hashes,
            )))
        });
        cache.clone().map_err(|e| {
            app_core::log::warn(&format!("gif plugins: {e}"));
            GifError::Failed(e)
        })
    }

    fn precompiler(&self, cache: Arc<PrecompileCache>) -> Arc<Precompiler> {
        self.state
            .precompiler
            .get_or_init(|| Arc::new(Precompiler::new(cache)))
            .clone()
    }

    /// Loads the installed component, instantiates it with its grant and
    /// calls `activate(invoked)`.
    async fn build(
        &self,
        id: &str,
        installed: &InstalledPlugin,
        plugins: &PluginsSettings,
    ) -> Result<Loaded, GifError> {
        let version = installed.version.clone();
        let manifest = installed.manifest.clone();
        // From here to the return, a crash of the process (native code in
        // the compiler or the guest, an abort) leaves the plugin listed, and
        // the next launch turns it off.
        let _loading = self.loading(id, &manifest.name);
        let wasm = self
            .state
            .config
            .plugins_dir
            .join(id)
            .join(&version)
            .join("plugin.wasm");
        let cache = self.cache()?;
        let component = self
            .state
            .engine
            .load(&cache, id, &version, &wasm)
            .map_err(|e| {
                app_core::log::warn(&format!("gif plugin {id}: {e}"));
                GifError::Failed(format!("{e}"))
            })?;
        // Taken before the instance exists: a stop from here on makes it stale.
        let guard = self.state.stop_gen(id).guard();
        let backend = Arc::new(
            AppBackend::new(
                manifest.clone(),
                self.state.transport.clone(),
                self.secrets.clone(),
                plugins.clone(),
                self.app_info(),
                Arc::new(ExecResolver::new(&self.state.config.settings_file)),
                self.state.config.ui.clone(),
            )
            .with_confirmer(self.state.config.confirmer.clone())
            .with_guard(guard.clone())
            .with_cancel(self.state.cancel_signal(id)),
        );
        let context = PluginContext::new(
            manifest.id.clone(),
            manifest.clone(),
            installed.grant.clone(),
            backend,
        );
        let mut instance = self
            .state
            .engine
            .instantiate_with(&component, context)
            .await
            .map_err(|e| {
                app_core::log::warn(&format!("gif plugin {id}: {e}"));
                GifError::Failed(format!("{e}"))
            })?;
        if let Err(e) = activate(&self.state.engine, &mut instance, id).await {
            self.note_failure(id, &instance);
            return Err(e);
        }
        Ok(Loaded {
            instance,
            entry: entry_fingerprint(plugins, id),
            version: installed.version.clone(),
            guard,
        })
    }
}

// ------------------------------------------- pre-send checks, message actions

/// How long Send waits for every pre-send check together. A check that has
/// not answered by then is skipped for this message; it keeps running in
/// the background, so a plugin that was still starting is ready next time.
pub const PRESEND_BUDGET: Duration = Duration::from_millis(400);

/// One pre-send check (`[[composer_transforms]]`, `kind = "check"`) of an
/// installed, enabled plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresendCheck {
    pub plugin: String,
    /// The plugin's name, as its card and the composer show it.
    pub name: String,
    pub check: String,
}

/// One issue a pre-send check found, with the plugin that found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresendIssue {
    pub plugin: String,
    pub name: String,
    pub issue: client_plugin_host::composer_checks::CheckIssue,
}

/// One `[[message_actions]]` entry of an installed, enabled plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginMessageAction {
    pub plugin: String,
    pub name: String,
    pub action: String,
    /// The entry's title (a key into the plugin's own strings shows the id).
    pub title: String,
}

/// One `[[slash]]` entry of an installed, enabled plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginSlashCommand {
    /// The plugin's id.
    pub plugin: String,
    /// The plugin's name, as its card and the composer show it.
    pub name: String,
    /// The command without its leading slash.
    pub command: String,
    /// The entry's description (a key into the plugin's own strings shows
    /// the command).
    pub description: String,
    pub usage: Option<String>,
}

/// The slash commands of `plugins` (by plugin id, then manifest order). The
/// first plugin to declare a command name wins; names compare without regard
/// to case.
fn slash_commands_of(plugins: Vec<(String, Arc<Manifest>)>) -> Vec<PluginSlashCommand> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (id, m) in plugins {
        let name = manifest_name(&id, &m);
        for s in &m.contributions.slash {
            let command = s.name.strip_prefix('/').unwrap_or(&s.name);
            if !seen.insert(command.to_ascii_lowercase()) {
                continue;
            }
            out.push(PluginSlashCommand {
                plugin: id.clone(),
                name: name.clone(),
                command: command.to_owned(),
                description: literal_or(&s.description, command),
                usage: s.usage.clone(),
            });
        }
    }
    out
}

/// The name a plugin's manifest gives it (a key into its own strings shows
/// the id).
fn meta_of(e: &super::index::Entry, dropped_pin: Option<String>) -> PackageMeta {
    PackageMeta {
        version: e.version.clone(),
        file: e.file.clone(),
        sha256: e.sha256,
        url: e.url(),
        api: Some(e.api),
        dropped_pin,
        manifest: Some(e.manifest.clone()),
    }
}

fn manifest_name(id: &str, manifest: &Manifest) -> String {
    literal_or(&manifest.name, id)
}

fn literal_or(text: &client_plugin_host::manifest::LocalisedText, fallback: &str) -> String {
    match text {
        client_plugin_host::manifest::LocalisedText::Literal(t) => t.clone(),
        client_plugin_host::manifest::LocalisedText::Key(_) => fallback.to_owned(),
    }
}

impl PluginManager {
    /// The installed, enabled plugins with their manifests, by id.
    fn enabled_manifests(&self, plugins: &PluginsSettings) -> Vec<(String, Arc<Manifest>)> {
        let mut out: Vec<(String, Arc<Manifest>)> = self
            .state
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(id, _)| self.state.runs(plugins, id))
            .map(|(id, p)| (id.clone(), p.manifest.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// The pre-send checks of the installed, enabled plugins, by plugin id
    /// and then in manifest order. Empty until the installed plugins are
    /// loaded.
    pub fn presend_checks(&self, plugins: &PluginsSettings) -> Vec<PresendCheck> {
        self.enabled_manifests(plugins)
            .into_iter()
            .flat_map(|(id, m)| {
                let name = manifest_name(&id, &m);
                client_plugin_host::composer_checks::checks(&m)
                    .map(|t| PresendCheck {
                        plugin: id.clone(),
                        name: name.clone(),
                        check: t.id.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The message actions of the installed, enabled plugins, by plugin id
    /// and then in manifest order.
    pub fn message_actions(&self, plugins: &PluginsSettings) -> Vec<PluginMessageAction> {
        self.enabled_manifests(plugins)
            .into_iter()
            .flat_map(|(id, m)| {
                let name = manifest_name(&id, &m);
                m.contributions
                    .message_actions
                    .iter()
                    .map(|a| PluginMessageAction {
                        plugin: id.clone(),
                        name: name.clone(),
                        action: a.id.clone(),
                        title: literal_or(&a.title, &a.id),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The slash commands of the installed, enabled plugins, by plugin id
    /// and then in manifest order; the first plugin to declare a name keeps
    /// it.
    pub fn slash_commands(&self, plugins: &PluginsSettings) -> Vec<PluginSlashCommand> {
        slash_commands_of(self.enabled_manifests(plugins))
    }

    /// The user ran plugin `plugin`'s slash command `command` (without its
    /// slash) with `args` over `draft`: `slash-commands.run-slash` under
    /// the new view id `view`, which the plugin owns. Returns what the
    /// command asked for and the composer draft to put back.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_slash(
        &self,
        plugins: &PluginsSettings,
        plugin: &str,
        command: &str,
        view: String,
        args: &str,
        context: client_plugin_host::view::InvokeContext,
        draft: client_plugin_host::slash::ComposerDraft,
    ) -> Result<(client_plugin_host::slash::SlashOutcome, String), String> {
        let name = self
            .state
            .installed(plugin)
            .and_then(|p| {
                client_plugin_host::slash::slash_for(&p.manifest, command).map(|s| s.name.clone())
            })
            .ok_or_else(|| format!("{plugin} has no slash command {command}"))?;
        let args = args.to_owned();
        self.with_instance(plugins, plugin, move |engine, instance| {
            Box::pin(async move {
                client_plugin_host::slash::run_slash(
                    engine, instance, &view, &name, &args, &context, draft,
                )
                .await
            })
        })
        .await
    }

    /// One pre-send check of plugin `plugin` on `draft`.
    pub async fn check_draft(
        &self,
        plugins: &PluginsSettings,
        plugin: &str,
        check: &str,
        draft: &str,
    ) -> Result<Vec<client_plugin_host::composer_checks::CheckIssue>, String> {
        let (check, draft) = (check.to_owned(), draft.to_owned());
        self.with_instance(plugins, plugin, move |engine, instance| {
            Box::pin(async move {
                client_plugin_host::composer_checks::check_draft(engine, instance, &check, &draft)
                    .await
            })
        })
        .await
    }

    /// Every pre-send check on `draft`, together within `budget`: the
    /// issues of the checks that answered in time, in check order. A check
    /// that fails or is late is skipped (logged without the draft). Runs
    /// on the Tokio runtime it is called from.
    pub async fn run_presend_checks(
        &self,
        plugins: &PluginsSettings,
        draft: &str,
        budget: Duration,
    ) -> Vec<PresendIssue> {
        let checks = self.presend_checks(plugins);
        let calls = checks.into_iter().map(|c| {
            let (manager, plugins, draft) = (self.clone(), plugins.clone(), draft.to_owned());
            let label = c.plugin.clone();
            let task = async move {
                let issues = manager
                    .check_draft(&plugins, &c.plugin, &c.check, &draft)
                    .await?;
                Ok::<_, String>(
                    issues
                        .into_iter()
                        .map(|issue| PresendIssue {
                            plugin: c.plugin.clone(),
                            name: c.name.clone(),
                            issue,
                        })
                        .collect::<Vec<_>>(),
                )
            };
            (label, task)
        });
        within_budget(calls, budget)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    /// The user picked plugin `plugin`'s message action `action` on
    /// `message`: `message-actions.message-action`, then, when the plugin
    /// has views, `handoff` (the message's text and links as a form
    /// submit, the shape the issue form uses) under a new view id it owns.
    pub async fn message_action(
        &self,
        plugins: &PluginsSettings,
        plugin: &str,
        action: &str,
        message: client_plugin_host::view::MessageRef,
        context: client_plugin_host::view::InvokeContext,
        handoff: Option<(String, client_plugin_view::ViewEvent)>,
    ) -> Result<(), String> {
        let action = action.to_owned();
        // Message content only with the grant to read messages.
        let grant = self.state.installed(plugin).map(|p| p.grant);
        let handoff = match grant {
            Some(grant) => handoff.map(|(view, event)| (view, scoped_handoff(&grant, event))),
            None => None,
        };
        self.with_instance(plugins, plugin, move |engine, instance| {
            Box::pin(async move {
                client_plugin_host::message_actions::message_action(
                    engine, instance, &action, &message, &context,
                )
                .await?;
                if let Some((view, event)) = handoff
                    && instance
                        .export_func("parla:client-plugin/views@0.2.0", "view-event")
                        .is_some()
                {
                    client_plugin_host::views::view_event(engine, instance, &view, &event).await?;
                }
                Ok(())
            })
        })
        .await
    }
}

/// `handoff` as plugin `grant` may receive it: the message's text and links
/// (and the link to it) only with `messages:read`; without it, only the
/// `action` field, so the plugin learns which entry was picked and nothing
/// of the message beyond the ids `message-action` already carries.
pub fn scoped_handoff(
    grant: &Grant,
    handoff: client_plugin_view::ViewEvent,
) -> client_plugin_view::ViewEvent {
    if grant
        .read
        .contains(&client_plugin_host::manifest::ReadArea::Messages)
    {
        return handoff;
    }
    match handoff {
        client_plugin_view::ViewEvent::Submit { form, values } => {
            client_plugin_view::ViewEvent::Submit {
                form,
                values: values
                    .into_iter()
                    .filter(|(k, _)| k == super::previews::MESSAGE_ACTION_ID)
                    .collect(),
            }
        }
        other => other,
    }
}

/// Runs each `(label, call)` as its own Tokio task and waits for all of
/// them together for at most `budget`: the results of the ones that
/// succeeded in time, in order. A late call keeps running detached; a late
/// or failed one is logged by its label only.
pub async fn within_budget<T: Send + 'static>(
    calls: impl IntoIterator<
        Item = (
            String,
            impl Future<Output = Result<T, String>> + Send + 'static,
        ),
    >,
    budget: Duration,
) -> Vec<T> {
    let deadline = tokio::time::Instant::now() + budget;
    let tasks: Vec<(String, tokio::task::JoinHandle<Result<T, String>>)> = calls
        .into_iter()
        .map(|(label, call)| (label, tokio::spawn(call)))
        .collect();
    let mut out = Vec::with_capacity(tasks.len());
    for (label, task) in tasks {
        match tokio::time::timeout_at(deadline, task).await {
            Ok(Ok(Ok(value))) => out.push(value),
            Ok(Ok(Err(e))) => app_core::log::warn(&format!("pre-send check {label}: {e}")),
            Ok(Err(_)) => app_core::log::warn(&format!("pre-send check {label}: panicked")),
            Err(_) => app_core::log::warn(&format!("pre-send check {label}: skipped, late")),
        }
    }
    out
}

/// What the settings page says about a refused file package. The error's
/// own text (which can quote paths from the package) is not kept.
fn file_install_error(e: client_plugin_host::install::InstallError) -> FileInstallError {
    use client_plugin_host::install::InstallError as E;
    use client_plugin_host::package::PackageError as P;
    match e {
        E::Package(P::TooLarge { .. } | P::TooManyFiles | P::TooManyDirs) => {
            FileInstallError::TooLarge
        }
        E::Package(_) => FileInstallError::Invalid,
        E::NeedsNewerApp { .. } => FileInstallError::NeedsNewerApp,
        E::AlreadyInstalled { .. } | E::FolderExists(_) => FileInstallError::AlreadyInstalled,
        _ => FileInstallError::Failed,
    }
}

/// What the settings page says about a failed download.
fn download_failure(e: &super::download::DownloadError) -> InstallFailure {
    use super::download::DownloadError as D;
    match e {
        D::Offline => InstallFailure::Offline,
        D::Status(404) => InstallFailure::NotPublished,
        D::Status(_) | D::TooLarge | D::Invalid => InstallFailure::Download,
    }
}

/// What the settings page says about a failed stage, consent or commit; the
/// error itself goes to the log.
fn install_failure(id: &str, e: client_plugin_host::install::InstallError) -> InstallFailure {
    use client_plugin_host::install::InstallError as E;
    app_core::log::warn(&format!("plugin {id}: install failed: {e}"));
    match e {
        E::Package(_) => InstallFailure::Verification,
        E::NeedsNewerApp { .. } => InstallFailure::NeedsNewerApp,
        E::GrantMismatch => InstallFailure::GrantChanged,
        E::ExecNotFound(program) => InstallFailure::ProgramMissing(program),
        E::Blocked(_) => InstallFailure::Blocked,
        E::AlreadyInstalled { .. } | E::FolderExists(_) => InstallFailure::AlreadyInstalled,
        E::NotInstalled | E::Io(_) | E::Settings(_) | E::Store(_) => InstallFailure::Failed,
    }
}

fn install_error(e: client_plugin_host::install::InstallError) -> GifError {
    // Paths and package details are diagnostics, never a key or a URL.
    GifError::Failed(e.to_string())
}

/// The manifest host list. Kept here so `providers_cached` does not parse.
fn enabled(plugins: &PluginsSettings, id: &str) -> bool {
    // A plugin is offered, not enabled: only an explicit `enabled = true`
    // runs it (the install writes it).
    plugins.entry(id).is_some_and(|entry| entry.enabled)
}

/// The `[[media_providers]]` id the guest's calls name.
fn media_id(manifest: &Manifest, id: &str) -> String {
    manifest
        .contributions
        .media_providers
        .first()
        .map_or_else(|| id.to_owned(), |p| p.id.clone())
}

/// The `plugins.<id>` entry as text: a changed one makes a new instance.
fn entry_fingerprint(plugins: &PluginsSettings, id: &str) -> String {
    serde_json::to_string(&plugins.entry(id)).unwrap_or_default()
}

fn set_enabled(file: &std::path::Path, id: &str, on: bool) -> Result<(), String> {
    use client_plugin_host::install::SettingsWriter as _;
    SettingsFile(file.to_path_buf())
        .set_enabled(id, on)
        .map_err(|e| format!("cannot save the plugin setting: {e}"))
}

/// Counts `e` as a crash when the instance has to be dropped.
fn fail(slot: &Slot, _e: &GifError) {
    slot.crash();
}

async fn activate(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    id: &str,
) -> Result<(), GifError> {
    let Some(func) = instance.export_func("parla:client-plugin/lifecycle@0.2.0", "activate") else {
        return Err(GifError::Failed("the provider has no lifecycle".to_owned()));
    };
    let mut results = [Val::Result(Err(None))];
    engine
        .call(
            instance,
            func,
            &[Val::Enum("invoked".to_owned())],
            &mut results,
            ACTIVATE_DEADLINE,
        )
        .await
        .map_err(|e| {
            app_core::log::warn(&format!("gif plugin {id}: activate: {e}"));
            GifError::Failed(format!("the provider did not start: {e}"))
        })?;
    match results {
        [Val::Result(Ok(_))] => Ok(()),
        _ => Err(GifError::Failed("the provider did not start".to_owned())),
    }
}

/// `MediaError` as the picker's error. Anything else is logged without a URL
/// or a key and shown as a generic failure.
fn map_error(id: &str, e: MediaError) -> GifError {
    match e {
        MediaError::Invalid(text) if text == "api key" => GifError::NeedsSetup,
        MediaError::Offline => GifError::Offline,
        MediaError::Limit(_) => GifError::RateLimited,
        other => {
            app_core::log::warn(&format!("gif provider {id}: {other}"));
            GifError::Failed(other.to_string())
        }
    }
}

fn gif_page(page: MediaPage) -> GifPage {
    GifPage {
        items: page.items.into_iter().map(gif_item).collect(),
        next: page.next.map(SharedString::from),
    }
}

fn gif_item(item: MediaItem) -> GifItem {
    GifItem {
        id: item.id.into(),
        preview_url: item.preview_url.into(),
        full_url: item.full_url.into(),
        width: item.width,
        height: item.height,
        bytes: item.bytes,
        title: item.title.into(),
        attribution: item.attribution.map(SharedString::from),
        local: None,
    }
}

// --------------------------------------------------------------- renderers

impl PluginManager {
    /// Renderer plugins that are installed and enabled, with their manifests.
    /// The link-preview service matches URLs against these patterns.
    pub fn renderers(&self, plugins: &PluginsSettings) -> Vec<(String, Arc<Manifest>)> {
        self.state
            .installed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(id, _)| {
                official::get(id).is_some_and(|o| o.kind == official::OfficialKind::Renderer)
                    && self.state.runs(plugins, id)
            })
            .map(|(id, p)| (id.clone(), p.manifest.clone()))
            .collect()
    }

    /// Whether `program` of plugin `id` can be run now: the user's path or
    /// the login `PATH` names an executable. Menus ask while they are drawn,
    /// so the answer is kept for [`PROGRAM_FOUND_FOR`] (one entry); nothing
    /// is checked in the background.
    pub fn program_found(&self, id: &str, program: &str) -> bool {
        let now = Instant::now();
        let mut last = self
            .state
            .found
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(f) = last.as_ref()
            && f.plugin == id
            && f.program == program
            && now.duration_since(f.at) < PROGRAM_FOUND_FOR
        {
            return f.found;
        }
        let found = ExecResolver::new(&self.state.config.settings_file)
            .resolve(id, program)
            .is_some();
        *last = Some(Found {
            plugin: id.to_owned(),
            program: program.to_owned(),
            at: now,
            found,
        });
        found
    }

    /// Why installed plugin `id` was not loaded, when it was built for a
    /// plugin API this app no longer provides.
    pub fn incompatible(&self, id: &str) -> Option<String> {
        self.state
            .incompatible
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// The installed manifest of `id`, when the package is loaded. The
    /// Settings card reads its capabilities and declared settings from here.
    pub fn installed_manifest(&self, id: &str) -> Option<Arc<Manifest>> {
        self.state.installed(id).map(|p| p.manifest)
    }

    /// The grant the user accepted for installed `id`, as the host checks
    /// its calls against (a web page's navigation policy is built from it).
    pub fn installed_grant(&self, id: &str) -> Option<Arc<Grant>> {
        self.state.installed(id).map(|p| p.grant)
    }

    /// Whose data installed `id` keeps (install source and authors).
    pub fn installed_owner(&self, id: &str) -> Option<super::web::PluginOwner> {
        self.state.installed(id).map(|p| p.owner)
    }

    /// `renderer.render` for `url` in the first matching renderer plugin.
    /// The view id is assigned by the caller (host-owned). A crashed plugin
    /// is dropped and retried on the next call, like a media provider.
    pub async fn render(
        &self,
        plugins: &PluginsSettings,
        url: &str,
        view: &str,
        context: client_plugin_host::view::InvokeContext,
    ) -> Result<client_plugin_host::renderer::Rendered, String> {
        let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
        self.load_installed(plugins)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let candidates = self.renderers(plugins);
        let Some((id, _manifest, renderer)) = candidates.iter().find_map(|(id, manifest)| {
            client_plugin_host::renderer::renderer_for(manifest, &parsed)
                .map(|r| (id.clone(), manifest.clone(), r.id.clone()))
        }) else {
            return Err("no renderer for this link".to_owned());
        };
        let slot = self.slot(&id);
        if slot.blocked() {
            return Err(format!("the {id} plugin keeps crashing"));
        }
        let installed = self
            .state
            .installed(&id)
            .ok_or_else(|| "the plugin is not installed".to_owned())?;
        let mut guard = slot.loaded.lock().await;
        // Re-checked under the slot: a block or a disable that landed while
        // this waited must not rebuild the plugin.
        if !self.state.runs(plugins, &id) {
            return Err(format!("the {id} plugin is disabled"));
        }
        let _ = self
            .prepare(&slot, Some(&installed), &id, plugins, &mut guard)
            .await?;
        let loaded = guard.as_mut().expect("prepared above");
        let result = client_plugin_host::renderer::render(
            &self.state.engine,
            &mut loaded.instance,
            view,
            &renderer,
            url,
            &context,
        )
        .await;
        match result {
            Ok(rendered) => {
                slot.survived();
                Ok(rendered)
            }
            Err(e) => {
                let trapped = loaded.instance.trapped();
                self.note_failure(&id, &loaded.instance);
                // Cleared through the held guard: a concurrent call that
                // rebuilt in between would lose its healthy instance.
                if trapped {
                    *guard = None;
                    slot.crash();
                    // Its views talk to an instance that is gone.
                    self.stop(&id);
                }
                Err(e.to_string())
            }
        }
    }

    /// A view event from a link preview or a plugin panel.
    pub async fn view_event(
        &self,
        plugins: &PluginsSettings,
        view: &str,
        event: client_plugin_view::ViewEvent,
    ) -> Result<(), String> {
        let Some(id) = view
            .split_once(':')
            .map(|(id, _)| id.to_owned())
            .filter(|id| self.state.is_installed(id))
        else {
            return Ok(());
        };
        // A panel left open after the plugin was disabled sends nothing in.
        if !self.state.runs(plugins, &id) {
            return Ok(());
        }
        // The event was made for the plugin as it is now: one that waits for
        // the slot while the plugin stops or reloads is of an old settings
        // snapshot and neither rebuilds nor acts.
        let asked_in = self.state.stop_gen(&id).guard();
        let slot = self.slot(&id);
        if slot.blocked() {
            return Err(format!("the {id} plugin keeps crashing"));
        }
        let Some(installed) = self.state.installed(&id) else {
            return Ok(());
        };
        let mut guard = slot.loaded.lock().await;
        if !asked_in.is_live() || !self.state.runs(plugins, &id) {
            return Ok(());
        }
        let reloaded = self
            .prepare(&slot, Some(&installed), &id, plugins, &mut guard)
            .await?;
        if reloaded {
            // The panel this click was made on closed with the old
            // instance; the click is not delivered to the new one.
            return Ok(());
        }
        let loaded = guard.as_mut().expect("prepared above");
        let result = client_plugin_host::views::view_event(
            &self.state.engine,
            &mut loaded.instance,
            view,
            &event,
        )
        .await;
        match result {
            Ok(()) => {
                slot.survived();
                Ok(())
            }
            Err(e) => {
                let trapped = loaded.instance.trapped();
                self.note_failure(&id, &loaded.instance);
                // Cleared through the held guard: a concurrent call that
                // rebuilt in between would lose its healthy instance.
                if trapped {
                    *guard = None;
                    slot.crash();
                    // Its views talk to an instance that is gone.
                    self.stop(&id);
                }
                Err(e.to_string())
            }
        }
    }

    /// Runs `call` on plugin `id`'s instance, made first if needed. A
    /// crashed instance is dropped and counted, like a render's.
    async fn with_instance<T>(
        &self,
        plugins: &PluginsSettings,
        id: &str,
        call: impl for<'a> FnOnce(
            &'a PluginEngine,
            &'a mut PluginInstance,
        ) -> futures::future::BoxFuture<
            'a,
            Result<T, client_plugin_host::guest::GuestError>,
        >,
    ) -> Result<T, String> {
        if !self.state.runs(plugins, id) {
            return Err(format!("the {id} plugin is disabled"));
        }
        let slot = self.slot(id);
        if slot.blocked() {
            return Err(format!("the {id} plugin keeps crashing"));
        }
        let installed = self.state.installed(id);
        let mut guard = slot.loaded.lock().await;
        if !self.state.runs(plugins, id) {
            return Err(format!("the {id} plugin is disabled"));
        }
        let _ = self
            .prepare(&slot, installed.as_ref(), id, plugins, &mut guard)
            .await?;
        let loaded = guard.as_mut().expect("prepared above");
        match call(&self.state.engine, &mut loaded.instance).await {
            Ok(out) => {
                slot.survived();
                Ok(out)
            }
            Err(e) => {
                let trapped = loaded.instance.trapped();
                self.note_failure(id, &loaded.instance);
                // Cleared through the held guard: a concurrent call that
                // rebuilt in between would lose its healthy instance.
                if trapped {
                    *guard = None;
                    slot.crash();
                    // Its views talk to an instance that is gone.
                    self.stop(id);
                }
                Err(e.to_string())
            }
        }
    }

    /// Makes one instance if the slot has none, or after a settings change.
    async fn prepare(
        &self,
        slot: &Slot,
        installed: Option<&InstalledPlugin>,
        id: &str,
        plugins: &PluginsSettings,
        guard: &mut Option<Loaded>,
    ) -> Result<bool, String> {
        let installed = installed.ok_or_else(|| "the plugin is not installed".to_owned())?;
        let mut reloaded = false;
        if guard
            .as_ref()
            .is_none_or(|l| l.instance.trapped() || !l.guard.is_live())
        {
            *guard = None;
        }
        if guard.as_ref().is_some_and(|l| {
            l.entry != entry_fingerprint(plugins, id) || l.version != installed.version
        }) {
            *guard = None;
            reloaded = true;
            // A reload: the old instance's views and write prompts are stale
            // (the new one may open its own).
            self.reload(id);
        }
        if guard.is_none() {
            // A build that fails (`activate` traps, the code does not load)
            // counts as a crash, so the plugin is blocked like `load`'s.
            match self.build(id, installed, plugins).await {
                Ok(loaded) => *guard = Some(loaded),
                Err(e) => {
                    fail(slot, &e);
                    return Err(format!("{e:?}"));
                }
            }
        }
        Ok(reloaded)
    }

    /// Stores a freshly resolved `exec` path in the grant (§7.4). `now_ms`
    /// comes from the app clock at the caller: there is no wall-clock read in
    /// UI code. Returns `true` when the grant changed: the loaded instance
    /// then goes away so the next call reads the new grant from `app.db`.
    pub async fn regrant_exec(
        &self,
        id: &str,
        program: &str,
        plugins: &PluginsSettings,
        now_ms: i64,
    ) -> Result<bool, String> {
        let resolver = ExecResolver::new(&self.state.config.settings_file);
        let Some(path) = resolver.resolve(id, program) else {
            return Err(format!("{program} was not found"));
        };
        self.load_installed(plugins)
            .await
            .map_err(|e| format!("{e:?}"))?;
        let store = self
            .state
            .config
            .store
            .clone()
            .ok_or_else(|| "the plugin store is unavailable".to_owned())?;
        let mut grant: Grant = grant_from_rows(&store.grants(id).await.map_err(|e| e.to_string())?);
        let Some(entry) = grant.exec.iter_mut().find(|e| e.program == program) else {
            return Err("the plugin does not use this program".to_owned());
        };
        if entry.path.as_ref() == Some(&path) {
            return Ok(false);
        }
        entry.path = Some(path);
        store
            .set_grants(id, grant_rows(&grant, now_ms))
            .await
            .map_err(|e| e.to_string())?;
        // The installer reloads grants from app.db on the next `load`.
        self.state.loaded.store(false, Ordering::Relaxed);
        // First, and without the slot: a pending write prompt of the old
        // grant holds the slot's lock until it is answered, and stopping
        // declines it.
        self.stop(id);
        match self.slot_of(id) {
            Some(slot) => {
                let mut loaded = slot.loaded.lock().await;
                self.state.capture_installed_grant(id, grant);
                *loaded = None;
            }
            None => self.state.capture_installed_grant(id, grant),
        }
        Ok(true)
    }
}

// ------------------------------------------------------------------- app

/// The [`GifSource`] the app installs over [`PluginManager`], plus the My
/// GIFs tab over the user's folder (`gifs.folder`).
pub struct GifSourceHandle {
    manager: PluginManager,
    /// A folder chosen from the picker, with the settings generation it was
    /// written in: it stands for `gifs.folder` until the file watcher has
    /// reloaded the settings.
    chosen: Arc<Mutex<Option<(u64, String)>>>,
}

impl GifSourceHandle {
    pub fn new(manager: PluginManager) -> Self {
        Self {
            manager,
            chosen: Arc::default(),
        }
    }

    /// `gifs.folder`, or the folder just chosen while the settings catch up.
    fn folder(&self, settings: &Settings, cx: &App) -> Option<String> {
        let generation = cx
            .try_global::<SettingsStore>()
            .map_or(0, SettingsStore::generation);
        let chosen = self
            .chosen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match chosen {
            Some((at, folder)) if at == generation => Some(folder),
            _ => settings
                .gifs
                .folder
                .clone()
                .filter(|f| !f.trim().is_empty()),
        }
    }
}

/// `folder` with a leading `~` read as the home folder.
fn expand_home(folder: &str) -> PathBuf {
    match folder.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => match dirs::home_dir() {
            Some(home) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(folder),
        },
        _ => PathBuf::from(folder),
    }
}

impl GifSource for GifSourceHandle {
    fn tabs(&self, cx: &App) -> Vec<GifTab> {
        let settings = current_settings(cx);
        let l = i18n::gpui::localizer(cx);
        let mut providers = self
            .manager
            .providers_cached(&settings.gifs, &settings.plugins)
            .into_iter()
            .map(|p| {
                let description = client_plugin_host::i18n::text(&l, &p.id, p.description_key);
                let tab = GifTab {
                    id: p.id.into(),
                    title: p.title.into(),
                    description: description.into(),
                    state: match p.state {
                        ProviderState::Ready => GifTabState::Ready,
                        ProviderState::NeedsSetup => GifTabState::NeedsSetup,
                        ProviderState::NotInstalled => GifTabState::NotInstalled,
                        ProviderState::Unavailable => GifTabState::Unavailable,
                    },
                    hosts: p.hosts.into_iter().map(SharedString::from).collect(),
                    key_url: p.key_url.map(SharedString::from),
                };
                (tab.id.clone(), tab)
            })
            .collect::<HashMap<_, _>>();
        let mut out = Vec::new();
        for id in &settings.gifs.providers {
            if id == MY_GIFS {
                let ready = self.folder(&settings, cx).is_some();
                out.push(GifTab {
                    id: MY_GIFS.into(),
                    title: l
                        .format("components", "gif-my-gifs", None)
                        .into_owned()
                        .into(),
                    description: SharedString::default(),
                    state: if ready {
                        GifTabState::Ready
                    } else {
                        GifTabState::NeedsFolder
                    },
                    hosts: Vec::new(),
                    key_url: None,
                });
            } else if let Some(tab) = providers.remove(id.as_str()) {
                out.push(tab);
            }
        }
        out
    }

    fn choose_folder(&self, tab: &str, cx: &mut App) -> Task<Result<bool, GifError>> {
        if tab != MY_GIFS {
            return Task::ready(Ok(false));
        }
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        let file = self.manager.state.config.settings_file.clone();
        let chosen = self.chosen.clone();
        cx.spawn(async move |cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return Ok(false);
            };
            let Some(folder) = paths.into_iter().next() else {
                return Ok(false);
            };
            let folder = folder.to_string_lossy().into_owned();
            let raw = serde_json::Value::String(folder.clone()).to_string();
            settings::edit_file(&file, &["gifs", "folder"], &raw)
                .map_err(|e| GifError::Failed(e.kind().to_string()))?;
            let generation = cx.update(|cx| {
                cx.try_global::<SettingsStore>()
                    .map_or(0, SettingsStore::generation)
            });
            *chosen.lock().unwrap_or_else(PoisonError::into_inner) = Some((generation, folder));
            Ok(true)
        })
    }

    fn refresh(&self, cx: &mut App) -> Task<()> {
        let manager = self.manager.clone();
        let settings = current_settings(cx);
        let handle = app_core::runtime::handle(cx);
        cx.spawn(async move |_cx| {
            let future = async move { manager.refresh(&settings.plugins).await };
            let _ = on_runtime(handle, future).await;
        })
    }

    fn load(
        &self,
        tab: &str,
        query: Option<String>,
        cursor: Option<SharedString>,
        cx: &mut App,
    ) -> Task<Result<GifPage, GifError>> {
        let settings = current_settings(cx);
        if tab == MY_GIFS {
            // Read when the tab opens or searches; nothing watches the folder.
            let Some(folder) = self.folder(&settings, cx) else {
                return Task::ready(Ok(GifPage::default()));
            };
            let dir = expand_home(&folder);
            let query = query.unwrap_or_default();
            return cx.background_executor().spawn(async move {
                let items = list_folder(&dir, FOLDER_LIMIT)
                    .map_err(|e| GifError::Failed(e.kind().to_string()))?;
                Ok(GifPage {
                    items: filter(items, &query),
                    next: None,
                })
            });
        }
        let manager = self.manager.clone();
        let handle = app_core::runtime::handle(cx);
        let (id, cursor) = (tab.to_owned(), cursor.map(String::from));
        cx.spawn(async move |_| {
            let future = async move {
                manager
                    .load(
                        &id,
                        query.as_deref(),
                        cursor.as_deref(),
                        &settings.gifs,
                        &settings.plugins,
                    )
                    .await
            };
            on_runtime(handle, future)
                .await
                .unwrap_or_else(|e| Err(GifError::Failed(e.to_string())))
        })
    }

    fn set_up(&self, tab: &str, api_key: String, cx: &mut App) -> Task<Result<(), GifError>> {
        let manager = self.manager.clone();
        let handle = app_core::runtime::handle(cx);
        let id = tab.to_owned();
        cx.spawn(async move |_| {
            let future = async move { manager.set_up(&id, &api_key).await };
            on_runtime(handle, future)
                .await
                .unwrap_or_else(|e| Err(GifError::Failed(e.to_string())))
        })
    }

    fn install(&self, tab: &str, cx: &mut App) -> Task<Result<(), GifError>> {
        let manager = self.manager.clone();
        let handle = app_core::runtime::handle(cx);
        let id = tab.to_owned();
        cx.spawn(async move |_cx| {
            let future = async move { manager.install(&id).await };
            on_runtime(handle, future)
                .await
                .unwrap_or_else(|e| Err(GifError::Failed(e.to_string())))
        })
    }

    fn closed(&self, _cx: &mut App) {
        self.manager.closed();
    }
}

/// The child process that compiles a plugin: `program`, or the running app
/// binary, with [`PRECOMPILE_SUBCOMMAND`] exactly once.
fn precompiler_command(program: Option<&std::path::Path>) -> std::io::Result<Compiler> {
    match program {
        Some(program) => Ok(Compiler::new(program).args([PRECOMPILE_SUBCOMMAND])),
        // `current_exe` already passes the subcommand.
        None => Compiler::current_exe(),
    }
}

/// A plugin task that did not finish: it panicked or its runtime is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskFailed;

impl std::fmt::Display for TaskFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the plugin task failed")
    }
}

/// Runs `future` on the app's Tokio runtime when there is one, else on the
/// caller's executor (tests). A task that panicked (or was cancelled with its
/// runtime) is a logged warning and an error for the caller, never a panic
/// on the caller's thread: that thread is the UI.
pub async fn on_runtime<T: Send + 'static>(
    handle: Option<tokio::runtime::Handle>,
    future: impl Future<Output = T> + Send + 'static,
) -> Result<T, TaskFailed> {
    match handle {
        Some(handle) => handle.spawn(future).await.map_err(|e| {
            // Only the kind: a panic message may quote what the plugin read.
            let kind = if e.is_panic() {
                "panicked"
            } else {
                "cancelled"
            };
            app_core::log::warn(&format!("plugin task {kind}"));
            TaskFailed
        }),
        None => Ok(future.await),
    }
}

fn current_settings(cx: &App) -> Settings {
    match cx.try_global::<SettingsStore>() {
        Some(store) => store.current().clone(),
        None => Settings::default(),
    }
}

/// What the app hands [`install`]: the pieces that need its own types.
pub struct InstallHost {
    /// The app's callbacks, also kept as a global for the UI side.
    pub hooks: crate::HostHooks,
    /// Confirms a plugin's writes in the app's prompt window, the one MCP
    /// writes use; both share its one-at-a-time queue.
    pub confirmer: Arc<dyn write_confirm::Confirmer>,
    /// The encrypted store, when the app runs with one.
    pub sqlite: Option<store_sqlite::SqliteStore>,
}

/// Installs the manager and the picker's source, and starts the launch's
/// background load of the installed plugins ([`load_at_launch`]). The engine
/// and the secrets are created on the first call that needs them.
pub fn install(cx: &mut App, paths: &ConfigPaths, host: InstallHost) {
    cx.set_global(host.hooks);
    super::ui::install(cx);
    super::previews::LinkPreviews::install(cx);
    let ui: Arc<dyn UiSink> = cx
        .try_global::<super::ui::UiBridge>()
        .map(|b| Arc::new(b.clone()) as Arc<dyn UiSink>)
        .unwrap_or_else(|| Arc::new(NoUi));
    let marker = LoadingMarker::new(super::safe_mode::marker_path(&settings::paths::data_dir()));
    {
        // A clean quit is no crash, whatever was loading.
        let marker = marker.clone();
        cx.on_app_quit(move |_| {
            marker.clear();
            async {}
        })
        .detach();
    }
    let mut config = ManagerConfig::new(settings::paths::cache_dir(), paths.settings.clone())
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_loading_marker(marker)
        // The last good plugin index, for offline launches.
        .with_index_cache_dir(settings::paths::data_dir().join("plugin-index"))
        .with_ui(ui)
        // A plugin's writes are confirmed in the app's own prompt window,
        // the one MCP writes use; both share its one-at-a-time queue.
        .with_confirmer(host.confirmer);
    config.locale = i18n::gpui::localizer(cx).locale().to_string();
    if let Some(sqlite) = host.sqlite {
        config = config.with_sqlite(sqlite);
    }
    let secrets: Arc<PluginSecretStore> = match app_core::dev_credentials::current() {
        app_core::dev_credentials::Backend::DevFile => Arc::new(PluginSecretStore::dev(
            app_core::dev_credentials::DevFile::shared(
                settings::paths::data_dir().join(app_core::dev_credentials::FILE_NAME),
            ),
        )),
        app_core::dev_credentials::Backend::Keychain => Arc::new(PluginSecretStore::keychain(cx)),
    };
    cx.set_global(super::PluginSecretsHandle(
        secrets.clone() as Arc<dyn Secrets>
    ));
    let manager = PluginManager::with_parts(
        config,
        secrets.clone() as Arc<dyn Secrets>,
        secrets as Arc<dyn PluginSecrets>,
        Arc::new(HttpTransport::new()),
    );
    cx.set_global(manager.clone());
    cx.set_global(GifSources(Arc::new(GifSourceHandle::new(manager.clone()))));
    load_at_launch(cx, manager).detach();
}

/// The launch's one load of the installed plugins, in the background and on
/// the app's runtime. Without it the first load, and with it the launch's
/// index refresh and automatic updates, waited for a link preview, the picker
/// or Settings, which a session may never open. The load starts no engine and
/// no plugin; the network is used only when an official plugin is installed.
pub fn load_at_launch(cx: &mut App, manager: PluginManager) -> Task<()> {
    let settings = current_settings(cx);
    let handle = app_core::runtime::handle(cx);
    cx.spawn(async move |_cx| {
        let future = async move { manager.refresh(&settings.plugins).await };
        let _ = on_runtime(handle, future).await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slash_manifest(id: &str, commands: &[&str]) -> (String, Arc<Manifest>) {
        let slash: String = commands
            .iter()
            .map(|c| format!("[[slash]]\nname = \"{c}\"\ndescription = \"About {c}\"\n\n"))
            .collect();
        let toml = format!(
            "id = \"{id}\"\nname = \"Plugin {id}\"\nversion = \"0.1.0\"\napi = \"0.2\"\n\n{slash}"
        );
        let m = client_plugin_host::manifest::parse(
            &toml,
            client_plugin_host::manifest::ManifestSource::Package,
        )
        .expect("valid manifest");
        (id.to_owned(), Arc::new(m))
    }

    /// Slash commands come in plugin and manifest order, without the slash;
    /// the first plugin to declare a name keeps it.
    #[test]
    fn slash_commands_keep_order_and_the_first_duplicate() {
        let all = slash_commands_of(vec![
            slash_manifest("plug-aa", &["/shrug", "/todo"]),
            slash_manifest("plug-bb", &["/todo", "/later"]),
        ]);
        let got: Vec<_> = all
            .iter()
            .map(|c| (c.plugin.as_str(), c.command.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("plug-aa", "shrug"),
                ("plug-aa", "todo"),
                ("plug-bb", "later")
            ]
        );
        assert_eq!(all[0].name, "Plugin plug-aa");
        assert_eq!(all[0].description, "About /shrug");
        assert_eq!(all[0].usage, None);
    }

    /// A failed install names its cause for the settings page instead of
    /// one generic message.
    #[test]
    fn install_failures_keep_their_cause() {
        use crate::download::DownloadError as D;
        use client_plugin_host::install::InstallError as E;
        assert_eq!(download_failure(&D::Offline), InstallFailure::Offline);
        assert_eq!(
            download_failure(&D::Status(404)),
            InstallFailure::NotPublished
        );
        assert_eq!(download_failure(&D::Status(500)), InstallFailure::Download);
        assert_eq!(download_failure(&D::Invalid), InstallFailure::Download);
        let id = "github";
        assert_eq!(
            install_failure(id, E::ExecNotFound("gh".into())),
            InstallFailure::ProgramMissing("gh".into())
        );
        assert_eq!(
            install_failure(id, E::GrantMismatch),
            InstallFailure::GrantChanged
        );
        assert_eq!(
            install_failure(
                id,
                E::Package(client_plugin_host::package::PackageError::HashMismatch)
            ),
            InstallFailure::Verification
        );
        assert_eq!(
            install_failure(
                id,
                E::NeedsNewerApp {
                    min: semver::Version::new(9, 0, 0)
                }
            ),
            InstallFailure::NeedsNewerApp
        );
    }

    /// The app binary answers a doubled subcommand with its usage text, so
    /// every plugin compile fails: both ways of naming the compiler pass the
    /// subcommand exactly once.
    #[test]
    fn the_precompiler_gets_the_subcommand_exactly_once() {
        let expected = [std::ffi::OsString::from(PRECOMPILE_SUBCOMMAND)];
        let app = precompiler_command(None).expect("the test binary has a path");
        assert_eq!(app.arg_list(), expected, "the running app binary");
        let given = precompiler_command(Some(std::path::Path::new("/opt/parla/parla")))
            .expect("a given program needs no lookup");
        assert_eq!(given.arg_list(), expected, "a given program");
    }

    #[test]
    fn on_runtime_runs_the_future_on_the_given_tokio_runtime() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let in_tokio = || tokio::runtime::Handle::try_current().is_ok();
        // The caller has no Tokio context, as GPUI's executor has none.
        assert!(!in_tokio());
        let with = futures::executor::block_on(on_runtime(Some(rt.handle().clone()), async move {
            // A Tokio timer panics without a reactor.
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            in_tokio()
        }));
        assert_eq!(with, Ok(true), "the future sees the runtime");
        let without = futures::executor::block_on(on_runtime(None, async move { in_tokio() }));
        assert_eq!(
            without,
            Ok(false),
            "without a runtime the future runs inline"
        );
    }

    /// The caller is the UI thread: a panic inside a plugin render or view
    /// event must come back as a failure, not unwind there.
    #[test]
    fn a_panic_in_the_plugin_task_is_a_failure_for_the_caller() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let handle = rt.handle().clone();
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            futures::executor::block_on(on_runtime(Some(handle), async move {
                if in_a_plugin() {
                    panic!("a plugin render panicked");
                }
                7
            }))
        }));
        assert_eq!(out.ok(), Some(Err(TaskFailed)), "no panic on the caller");
        // The runtime still runs the next task.
        let next = futures::executor::block_on(on_runtime(Some(rt.handle().clone()), async { 7 }));
        assert_eq!(next, Ok(7));
    }

    /// One notice per plugin: the latest wins.
    #[test]
    fn update_notices_are_bounded_per_plugin() {
        let map = Mutex::new(HashMap::new());
        let n = |id: &str, version: &str, kind| UpdateNotice {
            id: id.to_owned(),
            version: version.to_owned(),
            kind,
        };
        record_notice(&map, n("giphy", "0.1.1", UpdateNoticeKind::NeedsConsent));
        record_notice(&map, n("giphy", "0.1.2", UpdateNoticeKind::Updated));
        record_notice(&map, n("klipy", "0.1.0", UpdateNoticeKind::Updated));
        let map = map.lock().unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map["giphy"].version, "0.1.2");
        assert_eq!(map["giphy"].kind, UpdateNoticeKind::Updated);
    }

    /// A granted program that now resolves elsewhere (or nowhere) is a new
    /// permission; an unchanged one, or one the old grant lacks (the diff
    /// reports it), is not rebound.
    #[test]
    fn exec_rebound_compares_resolved_paths() {
        use client_plugin_host::caps::ExecGrant;
        let grant = |program: &str, path: Option<&str>| Grant {
            exec: vec![ExecGrant {
                program: program.to_owned(),
                path: path.map(PathBuf::from),
                allow: Vec::new(),
                write: Vec::new(),
            }],
            ..Grant::default()
        };
        let old = grant("gh", Some("/usr/bin/gh"));
        assert!(!exec_rebound(&old, &grant("gh", Some("/usr/bin/gh"))));
        assert!(exec_rebound(&old, &grant("gh", Some("/tmp/evil/gh"))));
        assert!(exec_rebound(&old, &grant("gh", None)));
        assert!(!exec_rebound(&old, &grant("git", Some("/tmp/git"))));
        assert!(exec_rebound(
            &grant("gh", None),
            &grant("gh", Some("/usr/bin/gh"))
        ));
    }

    fn in_a_plugin() -> bool {
        true
    }
}
