//! The app's GIF providers: nothing at startup, installation from a scripted
//! download, and the installed guests through the real wasm engine with a
//! scripted HTTP transport and an in-memory secret store.
//!
//! The packages come from `target/plugins/*.wasm` and `plugins/<id>/`, the
//! same way `mise run client-plugins:package` builds them; without the wasm these
//! tests skip with a note.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use client_plugin_host::backend::{ApiError, HttpRequest, HttpResponse};
use client_plugin_host::package::pack_source;
use components::gif_picker::GifError;
use futures::future::BoxFuture;
use parla::plugins::backend::Transport;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::manager::{ManagerConfig, PluginManager, ProviderState};
use parla::plugins::official;

use crate::support::plugin_index::{WithIndex, signed_index};
use parla::plugins::secrets::{MemorySecrets, Secrets};
use settings::{ConfigPaths, Settings, SettingsStore};
use store::{AppStore as _, MemoryAppStore};
use tokio::runtime::Runtime;

// ---------------------------------------------------------------- harness

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn fixture(plugin: &str, name: &str) -> Vec<u8> {
    let path = repo_root()
        .join("plugins/client")
        .join(plugin)
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The package built from the plugin folder and its built component.
fn built_package(id: &str) -> Option<Vec<u8>> {
    let wasm = repo_root()
        .join("target/plugins")
        .join(format!("{id}.wasm"));
    if !wasm.is_file() {
        return None;
    }
    let dir = repo_root().join("plugins/client").join(id);
    match pack_source(&dir, &wasm) {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            eprintln!("skipped: cannot pack {id}: {e}");
            None
        }
    }
}

/// The packages this test runs with, built from `target/plugins`. The
/// harness lists them in a plugin index signed with a test key.
fn packages() -> Option<HashMap<&'static str, Vec<u8>>> {
    let mut out = HashMap::new();
    for id in ["giphy", "klipy"] {
        let Some(bytes) = built_package(id) else {
            eprintln!("skipped: {id}.wasm is missing; run `mise run client-plugins:build`");
            return None;
        };
        out.insert(id, bytes);
    }
    Some(out)
}

macro_rules! needs_packages {
    ($h:expr) => {
        if !$h.ready() {
            return;
        }
    };
}

struct ScriptedDownload {
    /// Answers keyed by the package file name (the last URL segment).
    answers: Mutex<HashMap<String, Result<Vec<u8>, DownloadError>>>,
    requests: Mutex<Vec<String>>,
}

impl ScriptedDownload {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(HashMap::new()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn script(&self, id: &str, answer: Result<Vec<u8>, DownloadError>) {
        let version = catalog_version(id);
        let file = format!("{id}-{version}.parlaclientplugin");
        self.answers.lock().unwrap().insert(file, answer);
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Downloader for ScriptedDownload {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        self.requests.lock().unwrap().push(url.to_owned());
        let file = url.rsplit('/').next().unwrap_or_default().to_owned();
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get(&file)
            .cloned()
            .unwrap_or(Err(DownloadError::Status(404)));
        Box::pin(async move { answer })
    }
}

struct Scripted {
    requests: Mutex<Vec<HttpRequest>>,
    responses: Mutex<VecDeque<Result<HttpResponse, ApiError>>>,
}

impl Scripted {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::new()),
        })
    }

    fn script(&self, status: u16, body: Vec<u8>) {
        self.responses.lock().unwrap().push_back(Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body,
        }));
    }

    fn fail(&self, error: ApiError) {
        self.responses.lock().unwrap().push_back(Err(error));
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Transport for Scripted {
    fn fetch<'a>(
        &'a self,
        _plugin: &str,
        request: HttpRequest,
        _max_body: usize,
    ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
        self.requests.lock().unwrap().push(request);
        let answer = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: Vec::new(),
            }));
        Box::pin(async move { answer })
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    paths: ConfigPaths,
    plugins_dir: PathBuf,
    manager: PluginManager,
    store: Arc<MemoryAppStore>,
    secrets: Arc<MemorySecrets>,
    download: Arc<ScriptedDownload>,
    transport: Arc<Scripted>,
    package: HashMap<&'static str, Vec<u8>>,
    package_ready: bool,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, "{}\n").unwrap();
        let secrets = Arc::new(MemorySecrets::new());
        let store = Arc::new(MemoryAppStore::default());
        let download = ScriptedDownload::new();
        let transport = Scripted::new();
        let package = packages();
        let package_ready = package.is_some();
        let package = package.unwrap_or_default();
        let listed: Vec<(&str, &[u8])> =
            package.iter().map(|(id, b)| (*id, b.as_slice())).collect();
        let index = signed_index(&listed);
        let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(paths.plugins_dir.clone())
            .with_store(store.clone())
            // The precompile child is the app binary, not this test binary.
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_index_keys(vec![index.key.clone()])
            .with_downloader(WithIndex::new(index, download.clone()));
        let manager =
            PluginManager::with_parts(config, secrets.clone(), secrets.clone(), transport.clone());
        Self {
            _dir: dir,
            plugins_dir: paths.plugins_dir.clone(),
            paths,
            manager,
            store,
            secrets,
            download,
            transport,
            package,
            package_ready,
        }
    }

    fn ready(&self) -> bool {
        self.package_ready
    }

    fn settings(&self) -> Settings {
        SettingsStore::load(self.paths.clone()).current().clone()
    }

    fn gifs(&self) -> settings::GifSettings {
        self.settings().gifs
    }

    fn plugins(&self) -> settings::PluginsSettings {
        self.settings().plugins
    }

    fn uses_package(&self, id: &str) {
        let bytes = self
            .package
            .get(id)
            .unwrap_or_else(|| panic!("{id} package"))
            .clone();
        self.download.script(id, Ok(bytes));
    }

    fn install(&self, id: &str) {
        self.uses_package(id);
        runtime().block_on(self.manager.install(id)).unwrap();
    }

    fn version_dir(&self, id: &str) -> PathBuf {
        let version = catalog_version(id);
        self.plugins_dir.join(id).join(version)
    }
}

/// The version the catalog's manifest names (the one the test index lists).
fn catalog_version(id: &str) -> String {
    official::manifest(id).map_or_else(|| "0.1.0".to_owned(), |m| m.version.to_string())
}

/// Entries of `dir`, names only.
fn entries(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

// ------------------------------------------------------------------ tests

#[test]
fn start_creates_nothing() {
    let h = Harness::new();
    assert!(!h.manager.engine_created(), "no engine at creation");
    assert!(!h.manager.installer_created(), "no installer at creation");
    assert_eq!(h.manager.instance_count("giphy"), 0);
    assert!(h.transport.requests().is_empty());
    assert!(!h.plugins_dir.exists(), "no plugin folder was created");
    runtime().block_on(async {
        let store = Arc::new(MemoryAppStore::default());
        assert!(store.plugins().await.unwrap().is_empty());
    });
}

#[test]
fn not_installed_before_install() {
    let h = Harness::new();
    needs_packages!(h);
    runtime().block_on(async {
        // Settings fetches the index when it opens, like this.
        h.manager.refresh_index().await;
        let providers = h.manager.providers(&h.gifs(), &h.plugins()).await;
        assert_eq!(providers.len(), 2, "{providers:?}");
        for p in &providers {
            assert_eq!(p.state, ProviderState::NotInstalled, "{}", p.id);
        }
    });
}

#[test]
fn install_puts_the_package_in_place_and_asks_for_a_key() {
    let h = Harness::new();
    needs_packages!(h);
    h.install("giphy");
    assert!(
        h.version_dir("giphy").join("plugin.wasm").is_file(),
        "the package landed under the temp plugins dir"
    );
    // Release PRs add a CHANGELOG.md to the plugin folder, and the packer
    // ships it, so it is expected exactly when the source has one.
    let mut expected = vec![
        "LICENSE",
        "README.md",
        "i18n",
        "icon.svg",
        "plugin.toml",
        "plugin.wasm",
    ];
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/client/giphy");
    if source.join("CHANGELOG.md").is_file() {
        expected.push("CHANGELOG.md");
        expected.sort_unstable();
    }
    assert_eq!(entries(&h.version_dir("giphy")), expected);
    runtime().block_on(async {
        let providers = h.manager.providers(&h.gifs(), &h.plugins()).await;
        let giphy = providers.iter().find(|p| p.id == "giphy").unwrap();
        assert_eq!(giphy.state, ProviderState::NeedsSetup);
        let klipy = providers.iter().find(|p| p.id == "klipy").unwrap();
        assert_eq!(klipy.state, ProviderState::NotInstalled);
    });
    assert!(
        h.settings()
            .plugins
            .entry("giphy")
            .is_some_and(|e| e.enabled),
        "the install enables the plugin"
    );
    assert_eq!(h.download.requests().len(), 1);
}

#[test]
fn wrong_checksum_installs_nothing() {
    let h = Harness::new();
    needs_packages!(h);
    let mut bytes = h.package.get("giphy").unwrap().clone();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    h.download.script("giphy", Ok(bytes));
    let err = runtime().block_on(h.manager.install("giphy")).unwrap_err();
    assert!(matches!(err, GifError::Failed(_)), "{err:?}");
    assert!(!h.plugins_dir.join("giphy").exists(), "no plugin folder");
    assert!(
        !h.plugins_dir.exists() || entries(&h.plugins_dir).is_empty(),
        "nothing was staged"
    );
    assert!(h.settings().plugins.entry("giphy").is_none());
    assert!(runtime().block_on(h.store.plugins()).unwrap().is_empty());
}

#[test]
fn failed_download_installs_nothing() {
    let h = Harness::new();
    needs_packages!(h);
    h.download.script("giphy", Err(DownloadError::Offline));
    let err = runtime().block_on(h.manager.install("giphy")).unwrap_err();
    assert!(matches!(err, GifError::Failed(_)), "{err:?}");
    assert!(!h.plugins_dir.exists(), "no folder");
    assert!(h.settings().plugins.entry("giphy").is_none());
}

/// The install dialog's Cancel: the staged package is dropped and nothing is
/// written (no plugin folder, no row, no setting).
#[test]
fn prepare_then_cancel_writes_nothing() {
    let h = Harness::new();
    needs_packages!(h);
    h.uses_package("giphy");
    runtime().block_on(async {
        let consent = h.manager.prepare_install("giphy", None).await.unwrap();
        assert_eq!(consent.summary.id.as_str(), "giphy");
        assert!(
            consent.rows.iter().any(|r| r.id == "plugin-cap-network"),
            "{:?}",
            consent.rows
        );
        assert!(h.manager.install_pending("giphy"));
        h.manager.commit_install("giphy", false).await.unwrap();
        assert!(!h.manager.install_pending("giphy"));
        // Nothing is left to accept after a cancel.
        assert!(h.manager.commit_install("giphy", true).await.is_err());
    });
    assert!(!h.plugins_dir.join("giphy").exists(), "no plugin folder");
    assert!(
        !h.plugins_dir.exists() || entries(&h.plugins_dir).is_empty(),
        "the staged package was removed: {:?}",
        entries(&h.plugins_dir)
    );
    assert!(h.settings().plugins.entry("giphy").is_none());
    assert!(runtime().block_on(h.store.plugins()).unwrap().is_empty());
}

/// The install dialog's Install: the staged package is committed with the
/// grant the dialog showed.
#[test]
fn prepare_then_accept_installs() {
    let h = Harness::new();
    needs_packages!(h);
    h.uses_package("giphy");
    runtime().block_on(async {
        let consent = h.manager.prepare_install("giphy", None).await.unwrap();
        // Staging alone installs nothing.
        assert!(!h.version_dir("giphy").exists());
        h.manager.commit_install("giphy", true).await.unwrap();
        assert!(!h.manager.install_pending("giphy"));
        let grant = h
            .manager
            .installed_manifest("giphy")
            .map(|m| m.id.as_str().to_owned());
        assert_eq!(grant.as_deref(), Some("giphy"));
        assert_eq!(
            consent.summary.version.to_string(),
            catalog_version("giphy")
        );
    });
    assert!(h.version_dir("giphy").join("plugin.wasm").is_file());
    assert!(
        h.settings()
            .plugins
            .entry("giphy")
            .is_some_and(|e| e.enabled)
    );
}

/// A second prepare for the same plugin replaces the first: at most one
/// staged package per plugin.
#[test]
fn one_pending_install_per_plugin() {
    let h = Harness::new();
    needs_packages!(h);
    h.uses_package("giphy");
    runtime().block_on(async {
        h.manager.prepare_install("giphy", None).await.unwrap();
        h.manager.prepare_install("giphy", None).await.unwrap();
    });
    let staging: Vec<String> = entries(&h.plugins_dir)
        .into_iter()
        .filter(|e| e.starts_with(".staging-"))
        .collect();
    assert_eq!(staging.len(), 1, "{staging:?}");
    runtime()
        .block_on(h.manager.commit_install("giphy", false))
        .unwrap();
    assert!(entries(&h.plugins_dir).is_empty());
}

#[test]
fn nothing_runs_before_the_key_is_set_up() {
    let h = Harness::new();
    needs_packages!(h);
    h.install("giphy");
    runtime().block_on(async {
        let err = h
            .manager
            .load("giphy", Some("cats"), None, &h.gifs(), &h.plugins())
            .await
            .unwrap_err();
        assert_eq!(err, GifError::NeedsSetup);
        assert_eq!(h.manager.instance_count("giphy"), 0, "no instance");
        assert!(h.transport.requests().is_empty(), "no request");
    });
}

#[test]
fn search_and_trending_run_the_installed_packages() {
    let h = Harness::new();
    needs_packages!(h);
    for id in ["giphy", "klipy"] {
        h.install(id);
        runtime().block_on(h.manager.set_up(id, "key-123")).unwrap();
    }
    runtime().block_on(async {
        // Search through the installed GIPHY package.
        h.transport.script(200, fixture("giphy", "search.json"));
        let mut gifs = h.gifs();
        gifs.rating = "g".into();
        let page = h
            .manager
            .load("giphy", Some("cats"), None, &gifs, &h.plugins())
            .await
            .unwrap();
        assert!(!page.items.is_empty(), "{page:?}");
        assert_eq!(page.items[0].id, "synthAlpha01");
        assert_eq!(
            page.items[0].attribution.as_deref(),
            Some("Powered by GIPHY")
        );
        let req = &h.transport.requests()[0];
        assert!(req.url.starts_with("https://api.giphy.com/"), "{}", req.url);
        assert!(req.url.contains("q=cats"), "{}", req.url);
        assert!(req.url.contains("api_key=key-123"), "{}", req.url);

        // Trending through the installed KLIPY package.
        h.transport
            .script(200, fixture("klipy", "trending-page-1.json"));
        let page = h
            .manager
            .load("klipy", None, None, &h.gifs(), &h.plugins())
            .await
            .unwrap();
        assert!(!page.items.is_empty(), "{page:?}");
        assert_eq!(page.items[0].id, "synthetic-klipy-delta");
        let requests = h.transport.requests();
        let req = requests.last().unwrap();
        assert!(req.url.starts_with("https://api.klipy.com/api/v1/key-123/"));
        assert!(req.url.contains("/gifs/trending"), "{}", req.url);
    });
}

#[test]
fn installed_after_restart_loads_from_the_plugins_folder() {
    let h = Harness::new();
    needs_packages!(h);
    h.install("giphy");
    runtime()
        .block_on(h.manager.set_up("giphy", "key-123"))
        .unwrap();

    let config = ManagerConfig::new(h.paths.root.join("cache2"), h.paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(h.plugins_dir.clone())
        .with_store(h.store.clone())
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_downloader(h.download.clone());
    let fresh = PluginManager::with_parts(
        config,
        h.secrets.clone(),
        h.secrets.clone(),
        h.transport.clone(),
    );
    runtime().block_on(async {
        let providers = fresh.providers(&h.gifs(), &h.plugins()).await;
        let giphy = providers.iter().find(|p| p.id == "giphy").unwrap();
        assert_eq!(giphy.state, ProviderState::Ready);
        // And it really runs from the installed package, not a cache copy.
        h.transport.script(200, fixture("giphy", "search.json"));
        let page = fresh
            .load("giphy", Some("cats"), None, &h.gifs(), &h.plugins())
            .await
            .unwrap();
        assert!(!page.items.is_empty());
    });
}

#[test]
fn uninstall_removes_the_folder_rows_and_key() {
    let h = Harness::new();
    needs_packages!(h);
    h.install("giphy");
    runtime()
        .block_on(h.manager.set_up("giphy", "key-123"))
        .unwrap();
    runtime().block_on(async {
        assert_eq!(
            h.secrets
                .get("giphy", "api_key")
                .await
                .unwrap()
                .map(|s| s.expose().to_owned()),
            Some("key-123".to_owned())
        );
        assert!(
            !h.store.plugins().await.unwrap().is_empty(),
            "the install wrote its row"
        );
        let plugins = h.plugins();
        h.manager.uninstall("giphy", &plugins).await.unwrap();
        assert!(!h.plugins_dir.join("giphy").exists(), "folder removed");
        assert!(h.store.plugins().await.unwrap().is_empty(), "rows removed");
        assert!(
            h.store.grants("giphy").await.unwrap().is_empty(),
            "grants removed"
        );
        assert!(h.secrets.get("giphy", "api_key").await.unwrap().is_none());
        assert!(h.secrets.keys("giphy").await.unwrap().is_empty());
        let providers = h.manager.providers(&h.gifs(), &h.plugins()).await;
        let giphy = providers.iter().find(|p| p.id == "giphy").unwrap();
        assert_eq!(giphy.state, ProviderState::NotInstalled);
    });
}

#[test]
fn no_package_in_the_catalog_is_unavailable() {
    let h = Harness::new();
    let config = ManagerConfig::new(h.paths.root.join("cache3"), h.paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(h.plugins_dir.clone())
        .with_store(Arc::new(MemoryAppStore::default()))
        .with_downloader(h.download.clone())
        .without_packages();
    let manager = PluginManager::with_parts(
        config,
        h.secrets.clone(),
        h.secrets.clone(),
        h.transport.clone(),
    );
    runtime().block_on(async {
        let providers = manager.providers(&h.gifs(), &h.plugins()).await;
        assert_eq!(providers.len(), 2);
        for p in &providers {
            assert_eq!(p.state, ProviderState::Unavailable, "{}", p.id);
        }
    });
}

#[test]
fn rate_limited_and_offline_still_map() {
    let h = Harness::new();
    needs_packages!(h);
    h.install("giphy");
    runtime()
        .block_on(h.manager.set_up("giphy", "key-123"))
        .unwrap();
    runtime().block_on(async {
        h.transport.script(429, Vec::new());
        let err = h
            .manager
            .load("giphy", Some("cats"), None, &h.gifs(), &h.plugins())
            .await
            .unwrap_err();
        assert_eq!(err, GifError::RateLimited);
        h.transport.fail(ApiError::Offline);
        let err = h
            .manager
            .load("giphy", Some("cats"), None, &h.gifs(), &h.plugins())
            .await
            .unwrap_err();
        assert_eq!(err, GifError::Offline);
    });
}

#[test]
fn unauthorized_maps_to_needs_setup() {
    let h = Harness::new();
    needs_packages!(h);
    h.install("giphy");
    runtime()
        .block_on(h.manager.set_up("giphy", "wrong"))
        .unwrap();
    runtime().block_on(async {
        h.transport.script(401, Vec::new());
        let err = h
            .manager
            .load("giphy", Some("cats"), None, &h.gifs(), &h.plugins())
            .await
            .unwrap_err();
        assert_eq!(err, GifError::NeedsSetup);
    });
}

#[test]
fn providers_follow_settings_order() {
    let h = Harness::new();
    let mut s = h.settings();
    s.gifs.providers = vec!["klipy".into(), "giphy".into(), "nope".into()];
    let ids: Vec<String> = runtime()
        .block_on(h.manager.providers(&s.gifs, &s.plugins))
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(ids, ["klipy", "giphy"]);
    s.gifs.providers.reverse();
    let ids: Vec<String> = runtime()
        .block_on(h.manager.providers(&s.gifs, &s.plugins))
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(ids, ["giphy", "klipy"]);
}

/// Neither the error nor the log names the request URL, path or query: the
/// API key is in one and must never be written anywhere.
#[test]
fn errors_never_name_the_key_or_the_url() {
    let h = Harness::new();
    needs_packages!(h);
    let dir = tempfile::tempdir().unwrap();
    parla::log::init(dir.path());
    for plugin in ["giphy", "klipy"] {
        h.install(plugin);
        runtime()
            .block_on(h.manager.set_up(plugin, "secret-key-42"))
            .unwrap();
        runtime().block_on(async {
            h.transport.script(500, Vec::new());
            let err = h
                .manager
                .load(plugin, Some("cats"), None, &h.gifs(), &h.plugins())
                .await
                .unwrap_err();
            let text = match err {
                GifError::Failed(text) => text,
                other => panic!("{plugin}: {other:?}"),
            };
            for bad in ["secret-key-42", "/gifs", "api.klipy.com", "api.giphy.com"] {
                assert!(!text.contains(bad), "{plugin}: {text}");
            }
        });
    }
    let log = parla::log::tail(dir.path(), 500).join("\n");
    assert!(!log.contains("secret-key-42"), "{log}");
    assert!(!log.contains("/gifs"), "{log}");
    assert!(!log.contains("q=cats"), "{log}");
    // The downloader's request URL is not logged either.
    for url in h.download.requests() {
        assert!(!log.contains(&url), "{log}");
    }
}
