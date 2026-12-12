//! "Install from file…": a local `.parlaclientplugin` is staged without a
//! checksum, shown as an unverified file with every capability, and only
//! installed on Install. Malformed, oversized and official-id packages are
//! refused before anything is written.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use client_plugin_host::install::SourceChip;
use client_plugin_host::package::pack;
use parla::plugins::manager::{FileInstallError, ManagerConfig, PluginManager};
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::UiSink;
use settings::{ConfigPaths, SettingsStore};
use store::{AppStore as _, MemoryAppStore};
use tokio::runtime::Runtime;

/// A local plugin with network and storage and one command.
pub const LOCAL_MANIFEST: &str = r#"id = "standup-notes"
name = "Standup notes"
version = "0.3.1"
api = "0.2"
license = "MIT"
authors = ["Ada Example"]
activation = ["command:standup_notes::open"]

[capabilities]
network = ["api.example.com"]
storage = true

[[commands]]
id = "open"
title = "Open standup notes"
"#;

const WASM: &[u8] = b"\0asm\x0d\0\x01\0";

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// `manifest` packed with a dummy component, written to `<dir>/<name>`.
pub fn write_package(dir: &Path, name: &str, manifest: &str) -> PathBuf {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("plugin.toml"), manifest).unwrap();
    std::fs::write(src.path().join("plugin.wasm"), WASM).unwrap();
    std::fs::write(src.path().join("LICENSE"), "MIT").unwrap();
    std::fs::write(src.path().join("icon.svg"), "<svg/>").unwrap();
    let bytes = pack(src.path()).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

struct Harness {
    dir: tempfile::TempDir,
    paths: ConfigPaths,
    store: Arc<MemoryAppStore>,
    manager: PluginManager,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path().join("config"));
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, "{}\n").unwrap();
        let store = Arc::new(MemoryAppStore::default());
        let manager = Self::manager(&paths, &store, "cache");
        Self {
            dir,
            paths,
            store,
            manager,
        }
    }

    fn manager(paths: &ConfigPaths, store: &Arc<MemoryAppStore>, cache: &str) -> PluginManager {
        let config = ManagerConfig::new(paths.root.join(cache), paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(paths.plugins_dir.clone())
            .with_store(store.clone())
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")));
        let secrets = Arc::new(MemorySecrets::new());
        PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(parla::plugins::backend::HttpTransport::new()),
        )
    }

    fn package(&self, name: &str, manifest: &str) -> PathBuf {
        write_package(self.dir.path(), name, manifest)
    }

    fn plugins_entries(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.paths.plugins_dir) else {
            return Vec::new();
        };
        let mut v: Vec<String> = rd
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn nothing_written(&self) {
        assert!(
            self.plugins_entries().is_empty(),
            "the plugins folder is empty: {:?}",
            self.plugins_entries()
        );
        assert!(runtime().block_on(self.store.plugins()).unwrap().is_empty());
        let settings = SettingsStore::load(self.paths.clone()).current().clone();
        assert!(settings.plugins.entry("standup-notes").is_none());
        assert!(self.manager.local_plugins().is_empty());
    }
}

/// Staging shows the dialog as an unverified file with every capability;
/// Cancel drops the staged package and writes nothing.
#[test]
fn stage_unverified_then_cancel_writes_nothing() {
    let h = Harness::new();
    let file = h.package("standup-notes-0.3.1.parlaclientplugin", LOCAL_MANIFEST);
    runtime().block_on(async {
        let consent = h.manager.prepare_file_install(&file).await.unwrap();
        assert_eq!(consent.source, SourceChip::UnverifiedFile);
        assert_eq!(consent.summary.id.as_str(), "standup-notes");
        let ids: Vec<&str> = consent.rows.iter().map(|r| r.id).collect();
        assert!(ids.contains(&"plugin-cap-network"), "{ids:?}");
        assert!(ids.contains(&"plugin-cap-storage"), "{ids:?}");
        assert!(h.manager.file_install_pending());
        h.manager.commit_file_install(false).await.unwrap();
        assert!(!h.manager.file_install_pending());
        // Nothing is left to accept after a cancel.
        assert!(h.manager.commit_file_install(true).await.is_err());
    });
    h.nothing_written();
}

/// A local plugin built for the old plugin API (`parla:plugin`) is not
/// loaded after an update: it is marked incompatible with the reason, and its
/// install stays so a rebuilt package can replace it.
#[test]
fn a_local_plugin_built_for_the_old_api_is_marked_incompatible() {
    let h = Harness::new();
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("plugin.toml"), LOCAL_MANIFEST).unwrap();
    std::fs::write(
        src.path().join("plugin.wasm"),
        crate::plugins_github::pre_rename_component(),
    )
    .unwrap();
    std::fs::write(src.path().join("LICENSE"), "MIT").unwrap();
    std::fs::write(src.path().join("icon.svg"), "<svg/>").unwrap();
    let file = h.dir.path().join("standup-notes-0.3.1.parlaclientplugin");
    std::fs::write(&file, pack(src.path()).unwrap()).unwrap();
    runtime().block_on(async {
        h.manager.prepare_file_install(&file).await.unwrap();
        h.manager.commit_file_install(true).await.unwrap();
    });

    let fresh = Harness::manager(&h.paths, &h.store, "cache2");
    let settings = SettingsStore::load(h.paths.clone()).current().clone();
    runtime().block_on(fresh.refresh(&settings.plugins));

    assert!(fresh.local_plugins().is_empty(), "not loaded");
    let reason = fresh
        .incompatible("standup-notes")
        .expect("marked incompatible");
    assert!(reason.contains("parla:plugin/host@0.1.0"), "{reason}");
    assert!(
        h.paths
            .plugins_dir
            .join("standup-notes/0.3.1/plugin.toml")
            .is_file(),
        "the install stays"
    );
    assert_eq!(runtime().block_on(h.store.plugins()).unwrap().len(), 1);
}

/// Install commits the staged package with the grant the dialog showed;
/// the plugin is listed as local and loads again after a restart.
#[test]
fn accept_installs_and_the_plugin_loads() {
    let h = Harness::new();
    let file = h.package("standup-notes-0.3.1.parlaclientplugin", LOCAL_MANIFEST);
    runtime().block_on(async {
        h.manager.prepare_file_install(&file).await.unwrap();
        h.manager.commit_file_install(true).await.unwrap();
    });
    let local = h.manager.local_plugins();
    assert_eq!(local.len(), 1);
    assert_eq!(local[0].id, "standup-notes");
    assert_eq!(local[0].name, "Standup notes");
    assert_eq!(local[0].version, "0.3.1");
    assert!(
        h.paths
            .plugins_dir
            .join("standup-notes/0.3.1/plugin.toml")
            .is_file()
    );
    let rows = runtime().block_on(h.store.plugins()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].source, "file");

    // A new app session loads it from the plugins folder.
    let fresh = Harness::manager(&h.paths, &h.store, "cache2");
    let settings = SettingsStore::load(h.paths.clone()).current().clone();
    runtime().block_on(fresh.refresh(&settings.plugins));
    let local = fresh.local_plugins();
    assert_eq!(local.len(), 1, "the local plugin loads");
    assert!(fresh.installed_manifest("standup-notes").is_some());

    // And Uninstall removes it.
    runtime()
        .block_on(fresh.uninstall("standup-notes", &settings.plugins))
        .unwrap();
    assert!(fresh.local_plugins().is_empty());
    assert!(!h.paths.plugins_dir.join("standup-notes").exists());
}

/// A file that is not a package, is malformed or is over the size limit
/// is refused with its own error, and nothing is written.
#[test]
fn malformed_and_oversized_packages_are_refused() {
    let h = Harness::new();
    let junk = h.dir.path().join("junk.parlaclientplugin");
    std::fs::write(&junk, b"not a gzip tarball").unwrap();
    let big = h.dir.path().join("big.parlaclientplugin");
    std::fs::write(&big, vec![0u8; 6 * 1024 * 1024]).unwrap();
    let wrong = h.dir.path().join("plugin.zip");
    std::fs::write(&wrong, b"zip").unwrap();
    runtime().block_on(async {
        assert_eq!(
            h.manager.prepare_file_install(&junk).await.unwrap_err(),
            FileInstallError::Invalid
        );
        assert_eq!(
            h.manager.prepare_file_install(&big).await.unwrap_err(),
            FileInstallError::TooLarge
        );
        assert_eq!(
            h.manager.prepare_file_install(&wrong).await.unwrap_err(),
            FileInstallError::NotAPackage
        );
    });
    assert!(!h.manager.file_install_pending());
    h.nothing_written();
}

/// A package that claims an official plugin's id is refused: official
/// plugins install only from the catalog, checksum verified.
#[test]
fn a_package_with_an_official_id_is_refused() {
    let h = Harness::new();
    let manifest = LOCAL_MANIFEST
        .replace("standup-notes", "giphy")
        .replace("standup_notes", "giphy");
    let file = h.package("giphy-9.0.0.parlaclientplugin", &manifest);
    let err = runtime()
        .block_on(h.manager.prepare_file_install(&file))
        .unwrap_err();
    assert_eq!(err, FileInstallError::OfficialId);
    assert!(!h.manager.file_install_pending());
    assert!(h.plugins_entries().is_empty(), "{:?}", h.plugins_entries());
    assert!(runtime().block_on(h.store.plugins()).unwrap().is_empty());
}

/// Installing the same local plugin twice is refused the second time.
#[test]
fn an_installed_id_is_refused() {
    let h = Harness::new();
    let file = h.package("standup-notes-0.3.1.parlaclientplugin", LOCAL_MANIFEST);
    runtime().block_on(async {
        h.manager.prepare_file_install(&file).await.unwrap();
        h.manager.commit_file_install(true).await.unwrap();
        assert_eq!(
            h.manager.prepare_file_install(&file).await.unwrap_err(),
            FileInstallError::AlreadyInstalled
        );
    });
    assert!(!h.manager.file_install_pending());
}

/// A local package that asks to run programs (`exec`) is refused: only
/// official plugins may run programs. Nothing is written.
#[test]
fn a_package_that_runs_programs_is_refused() {
    let h = Harness::new();
    let manifest = LOCAL_MANIFEST.replace(
        "storage = true\n",
        "storage = true\n\n[[capabilities.exec]]\nprogram = \"gh\"\nallow = [[\"pr\", \"view\", \"*\"]]\n",
    );
    let file = h.package("standup-notes-0.3.1.parlaclientplugin", &manifest);
    let err = runtime()
        .block_on(h.manager.prepare_file_install(&file))
        .unwrap_err();
    assert_eq!(err, FileInstallError::RunsPrograms);
    assert!(!h.manager.file_install_pending());
    h.nothing_written();
}

/// Records which plugins the manager says stopped.
#[derive(Default)]
struct Stops(std::sync::Mutex<Vec<String>>);

impl UiSink for Stops {
    fn call(
        &self,
        _: &str,
        _: client_plugin_host::backend::UiRequest,
    ) -> futures::future::BoxFuture<
        '_,
        Result<client_plugin_host::backend::UiReply, client_plugin_host::backend::ApiError>,
    > {
        Box::pin(async { Err(client_plugin_host::backend::ApiError::Unsupported) })
    }

    fn stopped(&self, plugin: &str) {
        self.0.lock().unwrap().push(plugin.to_owned());
    }
}

/// Uninstalling a plugin tells the app, which closes the panels it left
/// open and declines its pending write prompts. Other plugins are not named.
#[test]
fn uninstall_tells_the_app_the_plugin_stopped() {
    let h = Harness::new();
    let stops = Arc::new(Stops::default());
    let config = ManagerConfig::new(h.paths.root.join("cache-stops"), h.paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(h.paths.plugins_dir.clone())
        .with_store(h.store.clone())
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_ui(stops.clone());
    let secrets = Arc::new(MemorySecrets::new());
    let manager = PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    );
    let file = h.package("standup-notes-0.3.1.parlaclientplugin", LOCAL_MANIFEST);
    let settings = SettingsStore::load(h.paths.clone()).current().clone();
    runtime().block_on(async {
        manager.prepare_file_install(&file).await.unwrap();
        manager.commit_file_install(true).await.unwrap();
        assert!(
            stops.0.lock().unwrap().is_empty(),
            "an install stops nothing"
        );
        manager
            .uninstall("standup-notes", &settings.plugins)
            .await
            .unwrap();
    });
    assert_eq!(*stops.0.lock().unwrap(), vec!["standup-notes".to_owned()]);
}
