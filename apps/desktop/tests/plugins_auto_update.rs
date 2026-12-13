//! Official plugins update themselves at launch when the newer version asks
//! for no new permissions: the index entry's manifest is compared with the
//! stored grant before anything is downloaded, and the staged package's own
//! manifest is checked again before the commit.
//!
//! The packages are dummy components with an official id, as in
//! `plugins_versions`.

use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use parla::plugins::download::{DownloadError, Downloader};

use client_plugin_host::package::pack;
use parla::plugins::index::{INDEX_FILE, SIG_FILE, index_url, trusted_comment};
use parla::plugins::manager::{PluginManager, UpdateNotice, UpdateNoticeKind};
use parla::plugins::ui::NoUi;
use semver::Version;
use settings::{PluginEntry, PluginsSettings};
use sha2::{Digest, Sha256};

use crate::plugins_versions::{Harness, Net, RELEASES, hex, installed, runtime, sign, v};

const WASM: &[u8] = b"\0asm\x0d\0\x01\0";

fn manifest(version: &str, hosts: &[&str]) -> String {
    let hosts = hosts
        .iter()
        .map(|h| format!("\"{h}\""))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"id = "giphy"
name = "GIPHY"
version = "{version}"
api = "0.2"
license = "MIT"
authors = ["Parla"]
activation = ["command:giphy::open"]

[capabilities]
network = [{hosts}]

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

fn package_url(version: &str) -> String {
    format!("{RELEASES}client-plugin-giphy-v{version}/giphy-{version}.parlaclientplugin")
}

const NARROW: &[&str] = &["api.giphy.com"];
const WIDE: &[&str] = &["api.giphy.com", "evil.example.com"];

/// One release: the manifest the index carries and the one inside the
/// package (they differ only in the staged-widening test).
struct Release {
    version: &'static str,
    index_hosts: &'static [&'static str],
    package_hosts: &'static [&'static str],
}

fn release(version: &'static str, hosts: &'static [&'static str]) -> Release {
    Release {
        version,
        index_hosts: hosts,
        package_hosts: hosts,
    }
}

/// Signs and serves an index of stable `releases`.
fn publish(h: &Harness, sequence: u64, releases: &[Release]) {
    let mut rows = Vec::new();
    for r in releases {
        let pkg = package(&manifest(r.version, r.package_hosts));
        let sha: [u8; 32] = Sha256::digest(&pkg).into();
        rows.push(serde_json::json!({
            "version": r.version,
            "tag": format!("client-plugin-giphy-v{}", r.version),
            "file": format!("giphy-{}.parlaclientplugin", r.version),
            "sha256": hex(&sha),
            "size": pkg.len(),
            "api": "0.2",
            "min_app": null,
            "manifest": manifest(r.version, r.index_hosts),
        }));
        h.net
            .answers
            .lock()
            .unwrap()
            .insert(package_url(r.version), pkg);
    }
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "schema": 1,
        "sequence": sequence,
        "generated_at": "2026-12-11T00:00:00Z",
        "plugins": { "giphy": rows },
        "prereleases": {},
        "blocked": [],
    }))
    .unwrap();
    let sig = sign(&h.keys, &bytes, &trusted_comment(sequence));
    let mut answers = h.net.answers.lock().unwrap();
    answers.insert(index_url(INDEX_FILE), bytes);
    answers.insert(index_url(SIG_FILE), sig.into_bytes());
}

/// A harness with giphy `0.1.0` installed (granted `api.giphy.com`) and an
/// index that then also offers `newer`.
fn installed_then_published(newer: Release) -> Harness {
    let h = Harness::new(&[]);
    publish(&h, 1, &[release("0.1.0", NARROW)]);
    let m = h.manager();
    let rt = runtime();
    rt.block_on(m.prepare_install("giphy", None)).unwrap();
    rt.block_on(m.commit_install("giphy", true)).unwrap();
    assert_eq!(installed(&m), Some(v("0.1.0")));
    drop(m);
    publish(&h, 2, &[release("0.1.0", NARROW), newer]);
    h
}

/// The first load of a fresh manager, and the launch's background work.
fn launch(m: &PluginManager, plugins: &PluginsSettings) {
    let rt = runtime();
    rt.block_on(m.refresh(plugins));
    rt.block_on(m.wait_launch_tasks());
}

fn notice(version: &str, kind: UpdateNoticeKind) -> UpdateNotice {
    UpdateNotice {
        id: "giphy".to_owned(),
        version: version.to_owned(),
        kind,
    }
}

fn downloaded(h: &Harness, version: &str) -> bool {
    h.net
        .fetched
        .lock()
        .unwrap()
        .contains(&package_url(version))
}

#[test]
fn auto_update_installs_newer_version_when_grant_fits() {
    let h = installed_then_published(release("0.1.1", NARROW));
    h.settings(r#"{ "plugins": { "giphy": { "config": { "k": 1 } } } }"#);
    let before = h.entry();
    let m = h.manager();
    launch(&m, &PluginsSettings::default());
    assert_eq!(installed(&m), Some(v("0.1.1")));
    assert_eq!(
        m.take_update_notices(),
        vec![notice("0.1.1", UpdateNoticeKind::Updated)]
    );
    assert!(m.take_update_notices().is_empty());
    assert_eq!(h.entry(), before, "the user's entry is untouched");
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
}

#[test]
fn auto_update_waits_when_new_version_asks_for_more() {
    let h = installed_then_published(release("0.1.1", WIDE));
    let m = h.manager();
    launch(&m, &PluginsSettings::default());
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert_eq!(
        m.take_update_notices(),
        vec![notice("0.1.1", UpdateNoticeKind::NeedsConsent)]
    );
    assert!(!downloaded(&h, "0.1.1"), "the package was not downloaded");
    assert!(!m.install_pending("giphy"));
}

#[test]
fn auto_update_off_does_nothing() {
    let h = installed_then_published(release("0.1.1", NARROW));
    let m = h.manager();
    let off = PluginsSettings {
        auto_update: false,
        ..PluginsSettings::default()
    };
    launch(&m, &off);
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert!(m.take_update_notices().is_empty());
    assert!(!downloaded(&h, "0.1.1"));
}

#[test]
fn auto_update_skips_pinned_and_disabled() {
    for entry in [
        PluginEntry {
            pin: Some("0.1.0".to_owned()),
            ..PluginEntry::default()
        },
        PluginEntry {
            enabled: false,
            ..PluginEntry::default()
        },
    ] {
        let h = installed_then_published(release("0.1.1", NARROW));
        let m = h.manager();
        let mut plugins = PluginsSettings::default();
        plugins.entries.insert("giphy".to_owned(), entry.clone());
        launch(&m, &plugins);
        assert_eq!(installed(&m), Some(v("0.1.0")), "{entry:?}");
        assert!(m.take_update_notices().is_empty(), "{entry:?}");
        assert!(!downloaded(&h, "0.1.1"), "{entry:?}");
    }
}

#[test]
fn auto_update_offline_keeps_installed() {
    let h = installed_then_published(release("0.1.1", NARROW));
    // The cache holds the index from the install (only 0.1.0); the network
    // answers nothing.
    let offline = Arc::new(Net::default());
    let m = h.manager_over(offline.clone(), Arc::new(NoUi));
    launch(&m, &PluginsSettings::default());
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert!(m.take_update_notices().is_empty());
}

#[test]
fn auto_update_staged_manifest_widening_is_refused() {
    let h = installed_then_published(Release {
        version: "0.1.1",
        index_hosts: NARROW,
        package_hosts: WIDE,
    });
    let m = h.manager();
    launch(&m, &PluginsSettings::default());
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert_eq!(
        m.take_update_notices(),
        vec![notice("0.1.1", UpdateNoticeKind::NeedsConsent)]
    );
    assert!(
        downloaded(&h, "0.1.1"),
        "the check is on the staged package"
    );
    assert!(!m.install_pending("giphy"), "the staged package is dropped");
}

#[test]
fn package_meta_carries_the_index_manifest() {
    let h = Harness::new(&[]);
    let m = h.manager();
    runtime().block_on(m.refresh_index());
    let meta = m.package("giphy", &PluginsSettings::default()).unwrap();
    let text = meta.manifest.expect("a signed index entry has a manifest");
    assert!(
        text.contains(&format!("version = \"{}\"", meta.version)),
        "{text}"
    );
    assert!(Version::parse("0.1.1").is_ok());
}

/// A downloader that runs `hook` once, when the package of `version` is
/// asked for: what the user does while auto-update downloads.
struct Hooked {
    net: Arc<Net>,
    version: &'static str,
    hook: Mutex<Option<BoxFuture<'static, ()>>>,
}

impl Downloader for Hooked {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        let hook = if url == package_url(self.version) {
            self.hook.lock().unwrap().take()
        } else {
            None
        };
        Box::pin(async move {
            if let Some(hook) = hook {
                hook.await;
            }
            self.net.fetch(url).await
        })
    }
}

/// A manager whose first download of `version` first runs `hook(manager)`.
fn hooked_manager<F>(h: &Harness, version: &'static str, hook: F) -> PluginManager
where
    F: FnOnce(PluginManager) -> BoxFuture<'static, ()> + Send + 'static,
{
    let slot: Arc<Mutex<Option<PluginManager>>> = Arc::default();
    let seen = slot.clone();
    let lazy: BoxFuture<'static, ()> = Box::pin(async move {
        let m = seen.lock().unwrap().clone().expect("the manager is set");
        hook(m).await;
    });
    let net = Arc::new(Hooked {
        net: h.net.clone(),
        version,
        hook: Mutex::new(Some(lazy)),
    });
    let m = h.manager_over(net, Arc::new(NoUi));
    *slot.lock().unwrap() = Some(m.clone());
    m
}

/// The plugin is uninstalled while auto-update downloads: it is not
/// installed again.
#[test]
fn auto_update_does_not_reinstall_a_plugin_uninstalled_meanwhile() {
    let h = installed_then_published(release("0.1.1", NARROW));
    let m = hooked_manager(&h, "0.1.1", |m| {
        Box::pin(async move {
            m.uninstall("giphy", &PluginsSettings::default())
                .await
                .unwrap();
        })
    });
    launch(&m, &PluginsSettings::default());
    assert_eq!(installed(&m), None, "not reinstalled");
    assert!(m.take_update_notices().is_empty());
    assert!(
        h.entry().get("pin").is_none(),
        "no pin written: {}",
        h.entry()
    );
}

/// The user's install dialog stages the same newest version while
/// auto-update downloads: the user's entry stays and nothing is committed.
#[test]
fn auto_update_leaves_the_users_pending_install_alone() {
    let h = installed_then_published(release("0.1.1", NARROW));
    let m = hooked_manager(&h, "0.1.1", |m| {
        Box::pin(async move {
            m.prepare_install("giphy", Some(v("0.1.1"))).await.unwrap();
        })
    });
    launch(&m, &PluginsSettings::default());
    assert!(
        m.install_pending("giphy"),
        "the user's staged package stays"
    );
    assert_eq!(installed(&m), Some(v("0.1.0")));
    assert!(m.take_update_notices().is_empty());
}

/// A user's older pending pick is never replaced or committed either.
#[test]
fn auto_update_never_replaces_a_users_downgrade_pending() {
    let h = installed_then_published(release("0.1.1", NARROW));
    publish(
        &h,
        3,
        &[
            release("0.1.0", NARROW),
            release("0.1.1", NARROW),
            release("0.1.2", NARROW),
        ],
    );
    let m = hooked_manager(&h, "0.1.2", |m| {
        Box::pin(async move {
            m.prepare_install("giphy", Some(v("0.1.1"))).await.unwrap();
        })
    });
    launch(&m, &PluginsSettings::default());
    assert!(m.install_pending("giphy"));
    assert_eq!(installed(&m), Some(v("0.1.0")));
    // The user's dialog still commits what it showed.
    runtime().block_on(m.commit_install("giphy", true)).unwrap();
    assert_eq!(installed(&m), Some(v("0.1.1")));
}
