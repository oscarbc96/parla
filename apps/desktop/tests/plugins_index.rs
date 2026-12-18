//! Official plugins install from the signed plugin index: the app fetches
//! `index.json` and its minisign signature from the `client-plugins-index`
//! release, verifies them with the baked-in key, keeps the last good copy for
//! offline use and downloads the selected package from its own plugin
//! release. A build without a key has no index and no official package.
//!
//! The packages here are dummy components with an official id: staging only
//! reads the manifest, so nothing has to run.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use client_plugin_host::package::pack;
use futures::future::BoxFuture;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::index::{INDEX_FILE, SIG_FILE, index_url, trusted_comment};
use parla::plugins::manager::{InstallFailure, ManagerConfig, PluginManager, ProviderState};
use parla::plugins::secrets::MemorySecrets;
use settings::ConfigPaths;
use sha2::{Digest, Sha256};
use store::MemoryAppStore;
use tokio::runtime::Runtime;

const WASM: &[u8] = b"\0asm\x0d\0\x01\0";
const PACKAGE_URL: &str = "https://github.com/oscarbc96/parla/releases/download/client-plugin-giphy-v0.2.0/giphy-0.2.0.parlaclientplugin";

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn manifest(version: &str) -> String {
    manifest_for_api(version, "0.2")
}

fn manifest_for_api(version: &str, api: &str) -> String {
    format!(
        r#"id = "giphy"
name = "GIPHY"
version = "{version}"
api = "{api}"
license = "MIT"
authors = ["Parla"]
activation = ["command:giphy::open"]

[capabilities]
network = ["api.giphy.com"]

[[commands]]
id = "open"
title = "Open"
"#
    )
}

fn package(manifest: &str) -> Vec<u8> {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("plugin.toml"), manifest).unwrap();
    std::fs::write(src.path().join("plugin.wasm"), WASM).unwrap();
    std::fs::write(src.path().join("LICENSE"), "MIT").unwrap();
    std::fs::write(src.path().join("icon.svg"), "<svg/>").unwrap();
    pack(src.path()).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Keys {
    pk: String,
    sk: minisign::SecretKey,
    pkey: minisign::PublicKey,
}

fn keys() -> Keys {
    let kp =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap();
    Keys {
        pk: kp.pk.to_base64(),
        sk: kp.sk,
        pkey: kp.pk,
    }
}

fn sign(k: &Keys, data: &[u8], comment: &str) -> String {
    minisign::sign(Some(&k.pkey), &k.sk, Cursor::new(data), Some(comment), None)
        .unwrap()
        .into_string()
}

/// An index of one giphy 0.2.0 entry whose checksum is `package`'s.
fn index(sequence: u64, package: &[u8], version: &str) -> Vec<u8> {
    index_for_api(sequence, package, version, "0.2")
}

/// [`index`] for a package built for plugin API `api`.
fn index_for_api(sequence: u64, package: &[u8], version: &str, api: &str) -> Vec<u8> {
    let sha: [u8; 32] = Sha256::digest(package).into();
    serde_json::to_vec_pretty(&serde_json::json!({
        "schema": 1,
        "sequence": sequence,
        "generated_at": "2026-12-04T00:00:00Z",
        "plugins": {
            "giphy": [{
                "version": version,
                "tag": format!("client-plugin-giphy-v{version}"),
                "file": format!("giphy-{version}.parlaclientplugin"),
                "sha256": hex(&sha),
                "size": package.len(),
                "api": api,
                "min_app": null,
                "manifest": manifest_for_api(version, api),
            }],
        },
        "blocked": [],
    }))
    .unwrap()
}

/// Answers by full URL; anything else is a 404.
#[derive(Default)]
struct Net {
    answers: Mutex<HashMap<String, Result<Vec<u8>, DownloadError>>>,
    requests: Mutex<Vec<String>>,
    /// The index requests never answer (a slow or stuck network).
    hang: std::sync::atomic::AtomicBool,
}

impl Net {
    fn serve(&self, url: &str, answer: Result<Vec<u8>, DownloadError>) {
        self.answers.lock().unwrap().insert(url.to_owned(), answer);
    }

    fn serve_index(&self, k: &Keys, bytes: Vec<u8>, sequence: u64) {
        let sig = sign(k, &bytes, &trusted_comment(sequence));
        self.serve(&index_url(INDEX_FILE), Ok(bytes));
        self.serve(&index_url(SIG_FILE), Ok(sig.into_bytes()));
    }

    fn offline(&self) {
        let mut answers = self.answers.lock().unwrap();
        answers.clear();
        for url in [
            index_url(INDEX_FILE),
            index_url(SIG_FILE),
            PACKAGE_URL.to_owned(),
        ] {
            answers.insert(url, Err(DownloadError::Offline));
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Downloader for Net {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        self.requests.lock().unwrap().push(url.to_owned());
        if self.hang.load(std::sync::atomic::Ordering::Relaxed)
            && (url == index_url(INDEX_FILE) || url == index_url(SIG_FILE))
        {
            return Box::pin(futures::future::pending());
        }
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or(Err(DownloadError::Status(404)));
        Box::pin(async move { answer })
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    paths: ConfigPaths,
    data: PathBuf,
    net: Arc<Net>,
    /// Shared by every manager, like the app's store across launches.
    store: Arc<MemoryAppStore>,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path().join("config"));
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, "{}\n").unwrap();
        let data = dir.path().join("data");
        Self {
            _dir: dir,
            paths,
            data,
            net: Arc::new(Net::default()),
            store: Arc::new(MemoryAppStore::default()),
        }
    }

    fn manager(&self, keys: &[&Keys]) -> PluginManager {
        let config = ManagerConfig::new(self.paths.root.join("cache"), self.paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(self.paths.plugins_dir.clone())
            .with_store(self.store.clone())
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_downloader(self.net.clone())
            .with_index_keys(keys.iter().map(|k| k.pk.clone()).collect())
            .with_index_cache_dir(self.data.clone());
        let secrets = Arc::new(MemorySecrets::new());
        PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(parla::plugins::backend::HttpTransport::new()),
        )
    }

    fn cached(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.data) else {
            return Vec::new();
        };
        let mut v: Vec<String> = rd
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

fn version_of(m: &PluginManager) -> Option<String> {
    m.package("giphy", &settings::PluginsSettings::default())
        .map(|p| p.version.to_string())
}

/// A build without a key has no index: nothing is fetched and the plugin is
/// not available.
#[test]
fn without_a_key_there_is_no_index_and_no_request() {
    let h = Harness::new();
    let m = h.manager(&[]);
    runtime().block_on(m.refresh_index());
    assert_eq!(version_of(&m), None);
    let err = runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap_err();
    assert_eq!(err, InstallFailure::NotInBuild);
    assert!(h.net.requests().is_empty(), "{:?}", h.net.requests());
}

/// A verified index names the package; install downloads it from the
/// plugin's own release and stages it.
#[test]
fn a_signed_index_installs_from_the_plugin_release() {
    let h = Harness::new();
    let k = keys();
    let pkg = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(3, &pkg, "0.2.0"), 3);
    h.net.serve(PACKAGE_URL, Ok(pkg));
    let m = h.manager(&[&k]);
    runtime().block_on(m.refresh_index());
    assert_eq!(version_of(&m).as_deref(), Some("0.2.0"));
    let consent = runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap();
    assert!(consent.toml.contains("version = \"0.2.0\""));
    assert!(m.install_pending("giphy"));
    assert!(h.net.requests().contains(&PACKAGE_URL.to_owned()));
    assert_eq!(h.cached(), vec![INDEX_FILE.to_owned(), SIG_FILE.to_owned()]);
}

/// An install fetches the index itself when nothing opened it yet.
#[test]
fn an_install_fetches_the_index_first() {
    let h = Harness::new();
    let k = keys();
    let pkg = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(1, &pkg, "0.2.0"), 1);
    h.net.serve(PACKAGE_URL, Ok(pkg));
    let m = h.manager(&[&k]);
    runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap();
}

/// An index signed with another key is ignored and not cached.
#[test]
fn an_index_signed_with_another_key_is_ignored() {
    let h = Harness::new();
    let k = keys();
    let other = keys();
    let pkg = package(&manifest("0.2.0"));
    h.net.serve_index(&other, index(1, &pkg, "0.2.0"), 1);
    let m = h.manager(&[&k]);
    runtime().block_on(m.refresh_index());
    assert_eq!(version_of(&m), None);
    assert!(h.cached().is_empty(), "{:?}", h.cached());
}

/// The last good index is kept on disk and used offline by a new launch.
#[test]
fn the_cached_index_works_offline() {
    let h = Harness::new();
    let k = keys();
    let pkg = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(2, &pkg, "0.2.0"), 2);
    runtime().block_on(h.manager(&[&k]).refresh_index());
    h.net.offline();
    let relaunched = h.manager(&[&k]);
    runtime().block_on(relaunched.refresh_index());
    assert_eq!(version_of(&relaunched).as_deref(), Some("0.2.0"));
}

/// A validly signed index with a lower sequence than the cached one is a
/// rollback: the cached index stays.
#[test]
fn a_lower_sequence_does_not_replace_the_cache() {
    let h = Harness::new();
    let k = keys();
    let new = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(5, &new, "0.2.0"), 5);
    runtime().block_on(h.manager(&[&k]).refresh_index());
    let old = package(&manifest("0.1.0"));
    h.net.serve_index(&k, index(4, &old, "0.1.0"), 4);
    let m = h.manager(&[&k]);
    runtime().block_on(m.refresh_index());
    assert_eq!(version_of(&m).as_deref(), Some("0.2.0"));
    let cached = std::fs::read(h.data.join(INDEX_FILE)).unwrap();
    assert!(String::from_utf8_lossy(&cached).contains("\"sequence\": 5"));
}

/// The staged package must be the one the index describes: same id, version
/// and plugin API, not only the same bytes.
#[test]
fn a_package_that_differs_from_its_entry_is_refused() {
    let h = Harness::new();
    let k = keys();
    // The index says 0.2.0 and lists this package's checksum, but the
    // package's own plugin.toml says 0.3.0.
    let pkg = package(&manifest("0.3.0"));
    h.net.serve_index(&k, index(1, &pkg, "0.2.0"), 1);
    h.net.serve(PACKAGE_URL, Ok(pkg));
    let m = h.manager(&[&k]);
    runtime().block_on(m.refresh_index());
    let err = runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap_err();
    assert_eq!(err, InstallFailure::Verification);
    assert!(!m.install_pending("giphy"));
}

/// A package whose bytes differ from the entry's checksum is refused.
#[test]
fn a_package_with_another_checksum_is_refused() {
    let h = Harness::new();
    let k = keys();
    let listed = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(1, &listed, "0.2.0"), 1);
    let mut served = listed.clone();
    served.extend_from_slice(b"tampered");
    h.net.serve(PACKAGE_URL, Ok(served));
    let m = h.manager(&[&k]);
    runtime().block_on(m.refresh_index());
    assert!(
        runtime()
            .block_on(m.prepare_install("giphy", None))
            .is_err()
    );
    assert!(!m.install_pending("giphy"));
}

/// Launch fetches nothing when no official plugin is installed.
#[test]
fn launch_without_official_plugins_fetches_nothing() {
    let h = Harness::new();
    let k = keys();
    let m = h.manager(&[&k]);
    let plugins = settings::PluginsSettings::default();
    runtime().block_on(m.refresh(&plugins));
    assert!(h.net.requests().is_empty(), "{:?}", h.net.requests());
}

/// Launch with an official plugin installed does not wait for the plugin
/// index: a stuck network must not hold the plugins back.
#[test]
fn launch_with_an_official_plugin_does_not_wait_for_the_index() {
    let h = Harness::new();
    let k = keys();
    let pkg = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(1, &pkg, "0.2.0"), 1);
    h.net.serve(PACKAGE_URL, Ok(pkg));
    let first = h.manager(&[&k]);
    let rt = runtime();
    rt.block_on(first.prepare_install("giphy", None)).unwrap();
    rt.block_on(first.commit_install("giphy", true)).unwrap();
    h.net.hang.store(true, std::sync::atomic::Ordering::Relaxed);
    let before = h.net.requests().len();
    let relaunched = h.manager(&[&k]);
    let plugins = settings::PluginsSettings::default();
    let loaded = rt.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            relaunched.refresh(&plugins),
        )
        .await
    });
    assert!(loaded.is_ok(), "launch waited for the plugin index");
    // It did start the fetch (an official plugin is installed).
    let index = index_url(INDEX_FILE);
    rt.block_on(tokio::task::yield_now());
    assert!(
        h.net.requests()[before..].contains(&index),
        "{:?}",
        h.net.requests()
    );
    // The cached index is there right away.
    assert_eq!(version_of(&relaunched).as_deref(), Some("0.2.0"));
}

/// A cached index from before this build's plugin API offers nothing it can
/// run. With an official plugin turned on but not installed (its install
/// record lost), launch fetches the newer index so the plugin can be
/// installed again instead of showing as missing from this build.
#[test]
fn launch_with_a_wanted_plugin_replaces_a_stale_cached_index() {
    let h = Harness::new();
    let k = keys();
    let old = package(&manifest_for_api("0.1.1", "0.1"));
    h.net
        .serve_index(&k, index_for_api(2, &old, "0.1.1", "0.1"), 2);
    let rt = runtime();
    rt.block_on(h.manager(&[&k]).refresh_index());
    let new = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(5, &new, "0.2.0"), 5);
    let plugins: settings::PluginsSettings =
        serde_json::from_str(r#"{"giphy":{"enabled":true}}"#).unwrap();
    let relaunched = h.manager(&[&k]);
    rt.block_on(relaunched.refresh(&plugins));
    let gifs = settings::GifSettings {
        providers: vec!["giphy".into()],
        ..Default::default()
    };
    let state = relaunched.providers_cached(&gifs, &plugins)[0].state;
    assert_eq!(state, ProviderState::NotInstalled);
    assert_eq!(version_of(&relaunched).as_deref(), Some("0.2.0"));
}

/// With a key but no index (offline, nothing cached) the install says the
/// index could not be loaded, not that the build lacks the plugin.
#[test]
fn an_install_without_any_index_says_the_index_is_unavailable() {
    let h = Harness::new();
    let k = keys();
    h.net.offline();
    let m = h.manager(&[&k]);
    let err = runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap_err();
    assert_eq!(err, InstallFailure::IndexUnavailable);
}

/// Debug builds read the packer's local, unsigned index from a folder.
#[test]
fn a_local_package_folder_needs_no_key() {
    let h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    let pkg = package(&manifest("0.2.0"));
    write_local(dir.path(), &pkg);
    let config = ManagerConfig::new(h.paths.root.join("cache"), h.paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(h.paths.plugins_dir.clone())
        .with_store(Arc::new(MemoryAppStore::default()))
        .with_downloader(h.net.clone())
        .with_index_keys(Vec::new())
        .with_local_packages(dir.path().to_path_buf());
    let secrets = Arc::new(MemorySecrets::new());
    let m = PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    );
    runtime().block_on(m.refresh_index());
    assert_eq!(version_of(&m).as_deref(), Some("0.2.0"));
    runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap();
    assert!(h.net.requests().is_empty(), "{:?}", h.net.requests());
}

fn write_local(dir: &Path, pkg: &[u8]) {
    let sha: [u8; 32] = Sha256::digest(pkg).into();
    std::fs::write(dir.join("giphy-0.2.0.parlaclientplugin"), pkg).unwrap();
    let rows = serde_json::json!([{
        "id": "giphy",
        "version": "0.2.0",
        "file": "giphy-0.2.0.parlaclientplugin",
        "sha256": hex(&sha),
    }]);
    std::fs::write(dir.join("index.json"), rows.to_string()).unwrap();
}

/// The app's launch loads the plugins by itself, so a cached older index is
/// replaced by the newer signed one fetched once at launch, even when no link
/// preview, picker or Settings page asks for the plugins (PAR-124).
#[gpui::test]
async fn launch_replaces_an_older_cached_index(cx: &mut gpui::TestAppContext) {
    let h = Harness::new();
    let k = keys();
    let pkg = package(&manifest("0.2.0"));
    h.net.serve_index(&k, index(1, &pkg, "0.2.0"), 1);
    h.net.serve(PACKAGE_URL, Ok(pkg.clone()));
    let first = h.manager(&[&k]);
    let rt = runtime();
    rt.block_on(first.prepare_install("giphy", None)).unwrap();
    rt.block_on(first.commit_install("giphy", true)).unwrap();
    drop(first);
    drop(rt);
    // A newer index is published after the cache was written.
    h.net.serve_index(&k, index(2, &pkg, "0.2.0"), 2);
    let relaunched = h.manager(&[&k]);
    let before = h.net.requests().len();
    cx.executor().allow_parking();
    let launch = cx.update(|cx| {
        parla::runtime::init_runtime(cx);
        parla::plugins::manager::load_at_launch(cx, relaunched.clone())
    });
    launch.await;
    relaunched.wait_launch_tasks().await;
    let index = index_url(INDEX_FILE);
    let fetched = h.net.requests()[before..]
        .iter()
        .filter(|u| **u == index)
        .count();
    assert_eq!(fetched, 1, "{:?}", h.net.requests());
    let cached: serde_json::Value =
        serde_json::from_slice(&std::fs::read(h.data.join(INDEX_FILE)).unwrap()).unwrap();
    assert_eq!(cached["sequence"], 2);
}
