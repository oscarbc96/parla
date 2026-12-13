//! Official plugins follow a channel and can be pinned to a version: the
//! manager picks the package by the plugin's `channel` and `pin`, installs a
//! chosen version through the consent flow, and writes the pin back.
//!
//! The packages are dummy components with an official id, as in
//! `plugins_index`.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use client_plugin_host::backend::{ApiError, UiReply, UiRequest};
use client_plugin_host::package::pack;
use futures::future::BoxFuture;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::index::{INDEX_FILE, SIG_FILE, index_url, trusted_comment};
use parla::plugins::manager::{InstallFailure, ManagerConfig, PinDropped, PluginManager};
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::{NoUi, UiSink};
use semver::Version;
use settings::{ConfigPaths, PluginChannel, PluginEntry, PluginsSettings};
use sha2::{Digest, Sha256};
use store::MemoryAppStore;
use tokio::runtime::Runtime;

const WASM: &[u8] = b"\0asm\x0d\0\x01\0";
pub(crate) const RELEASES: &str = "https://github.com/oscarbc96/parla/releases/download/";

pub(crate) fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(crate) fn v(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn manifest(version: &str) -> String {
    format!(
        r#"id = "giphy"
name = "GIPHY"
version = "{version}"
api = "0.2"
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

fn package(version: &str) -> Vec<u8> {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("plugin.toml"), manifest(version)).unwrap();
    std::fs::write(src.path().join("plugin.wasm"), WASM).unwrap();
    std::fs::write(src.path().join("LICENSE"), "MIT").unwrap();
    std::fs::write(src.path().join("icon.svg"), "<svg/>").unwrap();
    pack(src.path()).unwrap()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) struct Keys {
    pub(crate) pk: String,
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

pub(crate) fn sign(k: &Keys, data: &[u8], comment: &str) -> String {
    minisign::sign(Some(&k.pkey), &k.sk, Cursor::new(data), Some(comment), None)
        .unwrap()
        .into_string()
}

fn package_url(version: &str) -> String {
    format!("{RELEASES}client-plugin-giphy-v{version}/giphy-{version}.parlaclientplugin")
}

fn row(version: &str, package: &[u8]) -> serde_json::Value {
    let sha: [u8; 32] = Sha256::digest(package).into();
    serde_json::json!({
        "version": version,
        "tag": format!("client-plugin-giphy-v{version}"),
        "file": format!("giphy-{version}.parlaclientplugin"),
        "sha256": hex(&sha),
        "size": package.len(),
        "api": "0.2",
        "min_app": null,
        "manifest": manifest(version),
    })
}

#[derive(Default)]
pub(crate) struct Net {
    pub(crate) answers: Mutex<HashMap<String, Vec<u8>>>,
    /// Every URL asked for, in order.
    pub(crate) fetched: Mutex<Vec<String>>,
}

impl Downloader for Net {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        self.fetched.lock().unwrap().push(url.to_owned());
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .ok_or(DownloadError::Status(404));
        Box::pin(async move { answer })
    }
}

/// Signs and serves an index with `stable` versions of giphy, the beta
/// `0.2.0-beta.3` and `blocked` versions.
fn publish(net: &Net, k: &Keys, sequence: u64, stable: &[&str], blocked: &[&str]) {
    let mut rows = Vec::new();
    let mut betas = Vec::new();
    for version in stable.iter().chain(["0.2.0-beta.3"].iter()) {
        let pkg = package(version);
        let target = if version.contains('-') {
            &mut betas
        } else {
            &mut rows
        };
        target.push(row(version, &pkg));
        net.answers
            .lock()
            .unwrap()
            .insert(package_url(version), pkg);
    }
    let blocked: Vec<_> = blocked
        .iter()
        .map(|b| serde_json::json!({ "id": "giphy", "version": b }))
        .collect();
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "schema": 1,
        "sequence": sequence,
        "generated_at": "2026-12-11T00:00:00Z",
        "plugins": { "giphy": rows },
        "prereleases": { "giphy": betas },
        "blocked": blocked,
    }))
    .unwrap();
    let sig = sign(k, &bytes, &trusted_comment(sequence));
    let mut answers = net.answers.lock().unwrap();
    answers.insert(index_url(INDEX_FILE), bytes);
    answers.insert(index_url(SIG_FILE), sig.into_bytes());
}

pub(crate) struct Harness {
    _dir: tempfile::TempDir,
    pub(crate) paths: ConfigPaths,
    pub(crate) data: PathBuf,
    pub(crate) net: Arc<Net>,
    pub(crate) store: Arc<MemoryAppStore>,
    pub(crate) keys: Keys,
}

impl Harness {
    /// An index with stable `0.1.0` and `0.1.1`, beta `0.2.0-beta.3`, and
    /// `blocked` versions of giphy.
    pub(crate) fn new(blocked: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path().join("config"));
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, "{}\n").unwrap();
        let net = Arc::new(Net::default());
        let k = keys();
        publish(&net, &k, 1, &["0.1.1", "0.1.0"], blocked);
        let data = dir.path().join("data");
        Self {
            _dir: dir,
            paths,
            data,
            net,
            store: Arc::new(MemoryAppStore::default()),
            keys: k,
        }
    }

    pub(crate) fn settings(&self, json: &str) {
        std::fs::write(&self.paths.settings, json).unwrap();
    }

    pub(crate) fn entry(&self) -> serde_json::Value {
        let text = std::fs::read_to_string(&self.paths.settings).unwrap();
        let all: serde_json::Value = serde_json::from_str(&text).unwrap();
        all["plugins"]["giphy"].clone()
    }

    pub(crate) fn manager(&self) -> PluginManager {
        self.manager_with(Arc::new(NoUi))
    }

    /// A manager over the same folders that cannot reach the index and has
    /// no cached copy of it: what an offline start looks like.
    pub(crate) fn offline_manager(&self) -> PluginManager {
        let config = ManagerConfig::new(self.paths.root.join("cache"), self.paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(self.paths.plugins_dir.clone())
            .with_store(self.store.clone())
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_downloader(Arc::new(Net::default()))
            .with_index_keys(vec![self.keys.pk.clone()])
            .with_index_cache_dir(self._dir.path().join("offline-data"))
            .with_ui(Arc::new(NoUi));
        let secrets = Arc::new(MemorySecrets::new());
        PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(parla::plugins::backend::HttpTransport::new()),
        )
    }

    pub(crate) fn manager_with(&self, ui: Arc<dyn UiSink>) -> PluginManager {
        self.manager_over(self.net.clone(), ui)
    }

    /// A manager over the same folders and index cache whose downloads
    /// come from `net`.
    pub(crate) fn manager_over(
        &self,
        net: Arc<dyn Downloader>,
        ui: Arc<dyn UiSink>,
    ) -> PluginManager {
        let config = ManagerConfig::new(self.paths.root.join("cache"), self.paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(self.paths.plugins_dir.clone())
            .with_store(self.store.clone())
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_downloader(net)
            .with_index_keys(vec![self.keys.pk.clone()])
            .with_index_cache_dir(self.data.clone())
            .with_ui(ui);
        let secrets = Arc::new(MemorySecrets::new());
        PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(parla::plugins::backend::HttpTransport::new()),
        )
    }
}

fn plugins(channel: PluginChannel, pin: Option<&str>) -> PluginsSettings {
    let mut p = PluginsSettings::default();
    p.entries.insert(
        "giphy".to_owned(),
        PluginEntry {
            channel,
            pin: pin.map(str::to_owned),
            ..PluginEntry::default()
        },
    );
    p
}

pub(crate) fn installed(m: &PluginManager) -> Option<Version> {
    m.installed_manifest("giphy").map(|m| m.version.clone())
}

pub(crate) fn install(m: &PluginManager, version: Option<&str>) {
    let rt = runtime();
    rt.block_on(m.prepare_install("giphy", version.map(v)))
        .unwrap();
    rt.block_on(m.commit_install("giphy", true)).unwrap();
}

#[test]
fn package_follows_beta_channel() {
    let h = Harness::new(&[]);
    let m = h.manager();
    runtime().block_on(m.refresh_index());
    let stable = m.package("giphy", &PluginsSettings::default()).unwrap();
    assert_eq!(stable.version, v("0.1.1"));
    let beta = m
        .package("giphy", &plugins(PluginChannel::Beta, None))
        .unwrap();
    assert_eq!(beta.version, v("0.2.0-beta.3"));
}

#[test]
fn package_honours_pin() {
    let h = Harness::new(&[]);
    let m = h.manager();
    runtime().block_on(m.refresh_index());
    let pinned = m
        .package("giphy", &plugins(PluginChannel::Stable, Some("0.1.0")))
        .unwrap();
    assert_eq!(pinned.version, v("0.1.0"));
    assert_eq!(pinned.dropped_pin, None);
}

#[test]
fn package_with_unrunnable_pin_falls_back_and_reports_dropped() {
    let h = Harness::new(&[]);
    let m = h.manager();
    runtime().block_on(m.refresh_index());
    let fell = m
        .package("giphy", &plugins(PluginChannel::Stable, Some("0.0.9")))
        .unwrap();
    assert_eq!(fell.version, v("0.1.1"));
    assert_eq!(fell.dropped_pin.as_deref(), Some("0.0.9"));
}

#[test]
fn prepare_install_with_version_stages_that_version() {
    let h = Harness::new(&[]);
    let m = h.manager();
    let consent = runtime()
        .block_on(m.prepare_install("giphy", Some(v("0.1.0"))))
        .unwrap();
    assert!(consent.toml.contains("version = \"0.1.0\""));
    assert!(m.install_pending("giphy"));
}

#[test]
fn prepare_install_unknown_version_is_version_unavailable() {
    let h = Harness::new(&[]);
    let m = h.manager();
    let err = runtime()
        .block_on(m.prepare_install("giphy", Some(v("0.9.9"))))
        .unwrap_err();
    assert_eq!(err, InstallFailure::VersionUnavailable);
    assert!(!m.install_pending("giphy"));
}

#[test]
fn commit_of_older_version_writes_pin() {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "config": { "k": 1 } } } }"#);
    let m = h.manager();
    install(&m, Some("0.1.0"));
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert_eq!(h.entry()["pin"], "0.1.0");
}

#[test]
fn commit_of_newest_clears_pin() {
    let h = Harness::new(&[]);
    let m = h.manager();
    install(&m, Some("0.1.0"));
    assert_eq!(h.entry()["pin"], "0.1.0");
    install(&m, None);
    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
}

#[test]
fn channel_switch_to_stable_downgrades_and_clears_pin() {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "channel": "beta" } } }"#);
    let m = h.manager();
    install(&m, None);
    assert_eq!(installed(&m), Some(v("0.2.0-beta.3")));
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
    m.set_channel("giphy", PluginChannel::Stable).unwrap();
    assert!(h.entry().get("channel").is_none(), "{}", h.entry());
    install(&m, None);
    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
}

#[test]
fn reinstall_with_blocked_pin_unpins_and_reports() {
    let h = Harness::new(&["0.1.0"]);
    h.settings(r#"{ "plugins": { "giphy": { "pin": "0.1.0" } } }"#);
    let m = h.manager();
    runtime().block_on(m.install("giphy")).unwrap();
    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
    assert_eq!(
        m.take_pin_notices(),
        vec![PinDropped {
            id: "giphy".to_owned(),
            pinned: "0.1.0".to_owned(),
            installed: "0.1.1".to_owned(),
        }]
    );
    assert!(m.take_pin_notices().is_empty());
}

#[test]
fn update_over_live_plugin_replaces_it() {
    let h = Harness::new(&[]);
    let m = h.manager();
    install(&m, Some("0.1.0"));
    install(&m, Some("0.1.1"));
    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert!(!h.paths.plugins_dir.join("giphy").join("0.1.0").exists());
}

/// Counts the "pin notices are waiting" hints and runs `on_stop` when a
/// plugin stops (a commit over a live plugin stops it first).
#[derive(Default)]
struct HintUi {
    hints: Mutex<u32>,
    on_stop: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl UiSink for HintUi {
    fn call(&self, _plugin: &str, _request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    fn pin_notices(&self) {
        *self.hints.lock().unwrap() += 1;
    }

    fn stopped(&self, _plugin: &str) {
        if let Some(f) = self.on_stop.lock().unwrap().as_ref() {
            f();
        }
    }
}

/// giphy `0.1.0` as an earlier app installed it: built for the old plugin
/// API, so the next load cannot run it.
fn install_old_api_giphy(h: &Harness) {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("plugin.toml"), manifest("0.1.0")).unwrap();
    std::fs::write(
        src.path().join("plugin.wasm"),
        crate::plugins_github::pre_rename_component(),
    )
    .unwrap();
    std::fs::write(src.path().join("LICENSE"), "MIT").unwrap();
    std::fs::write(src.path().join("icon.svg"), "<svg/>").unwrap();
    let package = pack(src.path()).unwrap();
    crate::plugins_github::install_as_before(
        &h.paths,
        &h.store,
        &package,
        std::path::Path::new("/nonexistent"),
    );
}

const PINNED_GONE: &str = r#"{ "plugins": { "giphy": { "pin": "0.0.9" } } }"#;

/// The first load reinstalls a plugin built for the old plugin API, drops a
/// pin that no longer resolves and tells the app to show the notice.
#[test]
fn reinstall_incompatible_drops_the_pin_and_hints_the_app() {
    let h = Harness::new(&[]);
    install_old_api_giphy(&h);
    h.settings(PINNED_GONE);
    let ui = Arc::new(HintUi::default());
    let m = h.manager_with(ui.clone());
    let settings = plugins(PluginChannel::Stable, Some("0.0.9"));

    runtime().block_on(m.refresh(&settings));

    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
    assert!(*ui.hints.lock().unwrap() >= 1, "the app was told");
    assert_eq!(
        m.take_pin_notices(),
        vec![PinDropped {
            id: "giphy".to_owned(),
            pinned: "0.0.9".to_owned(),
            installed: "0.1.1".to_owned(),
        }]
    );
}

/// A plugin that is uninstalled takes its queued notice with it.
#[test]
fn uninstall_drops_the_queued_notice() {
    let h = Harness::new(&[]);
    install_old_api_giphy(&h);
    h.settings(PINNED_GONE);
    let m = h.manager();
    let settings = plugins(PluginChannel::Stable, Some("0.0.9"));
    runtime().block_on(m.refresh(&settings));

    runtime()
        .block_on(m.uninstall("giphy", &PluginsSettings::default()))
        .unwrap();

    assert!(m.take_pin_notices().is_empty());
}

/// "Latest" is the user's choice at prepare time: an index that moved on
/// before the commit does not turn it into a pin.
#[test]
fn latest_install_stays_unpinned_when_the_index_moves_before_commit() {
    let h = Harness::new(&[]);
    let m = h.manager();
    let rt = runtime();
    rt.block_on(m.prepare_install("giphy", None)).unwrap();
    publish(&h.net, &h.keys, 2, &["0.1.2", "0.1.1", "0.1.0"], &[]);
    rt.block_on(m.refresh_index());
    rt.block_on(m.commit_install("giphy", true)).unwrap();
    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
}

/// A channel saved while the commit runs wins over the one it started with.
#[test]
fn set_channel_during_a_commit_is_kept() {
    let h = Harness::new(&[]);
    let ui = Arc::new(HintUi::default());
    let m = h.manager_with(ui.clone());
    install(&m, Some("0.1.0"));
    let later = m.clone();
    *ui.on_stop.lock().unwrap() = Some(Box::new(move || {
        later.set_channel("giphy", PluginChannel::Beta).unwrap();
    }));
    let rt = runtime();
    rt.block_on(m.prepare_install("giphy", None)).unwrap();
    rt.block_on(m.commit_install("giphy", true)).unwrap();
    assert_eq!(h.entry()["channel"], "beta", "{}", h.entry());
}
