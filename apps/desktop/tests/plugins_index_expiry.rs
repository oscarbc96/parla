//! A signed index past its `expires` stops installs, version picks and
//! updates (by hand and automatic) with `IndexExpired`; installed plugins
//! keep running, the index's block list still applies, and a fresh index
//! clears the state. The clock is injected; nothing waits for a timer.
//!
//! The packages are dummy components with an official id, as in
//! `plugins_versions`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use parla::plugins::index::{INDEX_FILE, SIG_FILE, index_url, trusted_comment};
use parla::plugins::manager::{InstallFailure, ManagerConfig, PluginManager};
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::NoUi;
use settings::PluginsSettings;
use store::AppStore;

use crate::plugins_versions::{Harness, RELEASES, install, installed, runtime, sign, v};

const PAST: &str = "2026-12-01T00:00:00Z";
const FUTURE: &str = "2027-02-01T00:00:00Z";
const NOW: &str = "2026-12-13T00:00:00Z";

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

/// Serves the current index again as `sequence` with `expires` (absent for
/// `None`) and `blocked`.
fn republish(h: &Harness, sequence: u64, expires: Option<&str>, blocked: serde_json::Value) {
    let mut answers = h.net.answers.lock().unwrap();
    let mut index: serde_json::Value =
        serde_json::from_slice(&answers[&index_url(INDEX_FILE)]).unwrap();
    index["sequence"] = sequence.into();
    index["blocked"] = blocked;
    match expires {
        Some(e) => index["expires"] = e.into(),
        None => {
            index.as_object_mut().unwrap().remove("expires");
        }
    }
    let bytes = serde_json::to_vec_pretty(&index).unwrap();
    let sig = sign(&h.keys, &bytes, &trusted_comment(sequence));
    answers.insert(index_url(INDEX_FILE), bytes);
    answers.insert(index_url(SIG_FILE), sig.into_bytes());
}

/// A manager over the harness's folders and index cache whose clock reads
/// `now`.
fn manager_at(h: &Harness, now: &Arc<Mutex<Timestamp>>) -> PluginManager {
    let clock = now.clone();
    let config = ManagerConfig::new(h.paths.root.join("cache"), h.paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(h.paths.plugins_dir.clone())
        .with_store(h.store.clone())
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_downloader(h.net.clone())
        .with_index_keys(vec![h.keys.pk.clone()])
        .with_index_cache_dir(h.data.clone())
        .with_ui(Arc::new(NoUi))
        .with_clock(Arc::new(move || *clock.lock().unwrap()));
    let secrets = Arc::new(MemorySecrets::new());
    PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    )
}

fn clock(at: &str) -> Arc<Mutex<Timestamp>> {
    Arc::new(Mutex::new(ts(at)))
}

fn launch(m: &PluginManager) {
    let rt = runtime();
    rt.block_on(m.refresh(&PluginsSettings::default()));
    rt.block_on(m.wait_launch_tasks());
}

fn downloaded(h: &Harness, version: &str) -> bool {
    h.net.fetched.lock().unwrap().contains(&format!(
        "{RELEASES}client-plugin-giphy-v{version}/giphy-{version}.parlaclientplugin"
    ))
}

fn row_state(h: &Harness) -> String {
    runtime()
        .block_on(h.store.plugins())
        .unwrap()
        .iter()
        .find(|r| &*r.id == "giphy")
        .map(|r| r.state.to_string())
        .unwrap()
}

/// A harness with giphy `0.1.0` installed from the first (unexpiring) index.
fn with_installed() -> Harness {
    let h = Harness::new(&[]);
    let m = h.manager();
    install(&m, Some("0.1.0"));
    assert_eq!(installed(&m), Some(v("0.1.0")));
    h
}

#[test]
fn an_expired_index_refuses_an_install() {
    let h = Harness::new(&[]);
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    let err = runtime()
        .block_on(m.prepare_install("giphy", None))
        .unwrap_err();
    assert_eq!(err, InstallFailure::IndexExpired);
    assert!(m.index_expired());
    assert!(!m.install_pending("giphy"));
    assert!(!downloaded(&h, "0.1.1"), "nothing was downloaded");
}

#[test]
fn an_expired_index_refuses_a_version_pick() {
    let h = Harness::new(&[]);
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    let err = runtime()
        .block_on(m.prepare_install("giphy", Some(v("0.1.0"))))
        .unwrap_err();
    assert_eq!(err, InstallFailure::IndexExpired);
    assert!(!downloaded(&h, "0.1.0"));
    assert_eq!(installed(&m), None);
}

#[test]
fn an_index_without_expires_never_expires() {
    let h = Harness::new(&[]);
    republish(&h, 2, None, serde_json::json!([]));
    let m = manager_at(&h, &clock("2999-01-01T00:00:00Z"));
    install(&m, Some("0.1.0"));
    assert_eq!(installed(&m), Some(v("0.1.0")));
}

#[test]
fn an_unexpired_index_installs_until_the_clock_passes_expires() {
    let h = Harness::new(&[]);
    republish(&h, 2, Some(FUTURE), serde_json::json!([]));
    let now = clock(NOW);
    let m = manager_at(&h, &now);
    let rt = runtime();
    rt.block_on(m.prepare_install("giphy", Some(v("0.1.0"))))
        .unwrap();
    assert!(m.install_pending("giphy"));
    // The dialog stays open past the expiry: Install is refused.
    *now.lock().unwrap() = ts("2027-02-02T00:00:00Z");
    let err = rt.block_on(m.commit_install("giphy", true)).unwrap_err();
    assert_eq!(err, InstallFailure::IndexExpired);
    assert_eq!(installed(&m), None);
    assert!(!m.install_pending("giphy"));
}

#[test]
fn auto_update_skips_an_expired_index_without_downloading() {
    let h = with_installed();
    h.settings(r#"{ "plugins": { "giphy": { "config": { "k": 1 } } } }"#);
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    launch(&m);
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert!(m.index_expired());
    assert!(m.take_update_notices().is_empty());
    assert!(
        !downloaded(&h, "0.1.1"),
        "the newer package was not fetched"
    );
}

#[test]
fn auto_update_runs_again_once_the_index_is_fresh() {
    let h = with_installed();
    // As in `plugins_auto_update`: the settings file names the plugin.
    h.settings(r#"{ "plugins": { "giphy": { "config": { "k": 1 } } } }"#);
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    launch(&m);
    assert_eq!(installed(&m), Some(v("0.1.0")));
    drop(m);

    republish(&h, 3, Some(FUTURE), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    launch(&m);
    assert_eq!(installed(&m), Some(v("0.1.1")));
}

#[test]
fn an_installed_plugin_keeps_running_under_an_expired_index() {
    let h = with_installed();
    let before = {
        let m = manager_at(&h, &clock(NOW));
        launch(&m);
        row_state(&h)
    };
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    launch(&m);
    assert!(m.index_expired());
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert_eq!(m.block_of("giphy"), None);
    assert_eq!(row_state(&h), before, "it was not turned off");
    assert_ne!(row_state(&h), "blocked");
}

#[test]
fn the_block_list_of_an_expired_index_still_applies() {
    let h = with_installed();
    republish(
        &h,
        2,
        Some(PAST),
        serde_json::json!([{ "id": "giphy", "version": "0.1.0", "reason": "it leaks API keys" }]),
    );
    let m = manager_at(&h, &clock(NOW));
    launch(&m);
    assert!(m.index_expired());
    assert!(m.block_of("giphy").is_some());
    assert_eq!(row_state(&h), "blocked");
    assert_eq!(installed(&m), Some(v("0.1.0")), "it stays installed");
}

#[test]
fn a_fresh_index_clears_the_expired_state() {
    let h = Harness::new(&[]);
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    let m = manager_at(&h, &clock(NOW));
    let rt = runtime();
    rt.block_on(m.refresh_index());
    assert!(m.index_expired());
    assert_eq!(
        rt.block_on(m.prepare_install("giphy", None)).unwrap_err(),
        InstallFailure::IndexExpired
    );

    republish(&h, 3, Some(FUTURE), serde_json::json!([]));
    rt.block_on(m.refresh_index());
    rt.block_on(m.prepare_install("giphy", None)).unwrap();
    rt.block_on(m.commit_install("giphy", true)).unwrap();
    assert_eq!(installed(&m), Some(v("0.1.1")));
}

#[test]
fn an_expired_cached_index_refuses_offline() {
    let h = Harness::new(&[]);
    republish(&h, 2, Some(PAST), serde_json::json!([]));
    // The first start caches the expired index, then the network is gone.
    let first = manager_at(&h, &clock(NOW));
    runtime().block_on(first.refresh_index());
    h.net.answers.lock().unwrap().clear();
    let offline = manager_at(&h, &clock(NOW));
    let err = runtime()
        .block_on(offline.prepare_install("giphy", None))
        .unwrap_err();
    assert_eq!(err, InstallFailure::IndexExpired);
}
