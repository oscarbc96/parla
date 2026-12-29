//! Install, disable and uninstall pipeline. In-memory `AppStore`, temp directories and fakes
//! for settings, secrets and the precompile queue.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures::future::BoxFuture;

use client_plugin_host::caps::Grant;
use client_plugin_host::install::{
    Blocklist, InstallError, InstallSource, Installer, InstallerConfig, LoadOutcome, PluginSecrets,
    PrecompileQueue, SettingsWriter, SourceChip, grant_from_rows, grant_rows,
};
// Only the Unix-only PATH tests below use it.
#[cfg(unix)]
use client_plugin_host::install::resolve_on_path;
use client_plugin_host::lifecycle::{BlockEntry, Event, FailureReason, PluginState};
use client_plugin_host::manifest::{ManifestSource, PluginId, parse};
use client_plugin_host::package::{Package, PackageError, PackageSource, pack, pack_source};
use client_plugin_host::registry::ContributionKind;
use semver::Version;
use sha2::{Digest, Sha256};
use store::{
    AppStore, AuditEntry, AuditQuery, AuditRow, CwasmKey, GrantRow, KvScope, KvUsage,
    MemoryAppStore, PluginRow, StoreError, WriteAllow,
};

const MANIFEST: &str = r#"id = "hello-plugin"
name = "Hello"
version = "0.1.0"
api = "0.2"
license = "MIT"
authors = ["Ada"]
activation = ["command:hello_plugin::greet"]

[capabilities]
network = ["api.example.com"]
storage = true

[[capabilities.exec]]
program = "gh"
allow = [["pr", "view", "*"]]

[[commands]]
id = "greet"
title = "Say hello"
"#;

const WASM: &[u8] = b"\0asm\x0d\0\x01\0";

/// An absolute path on this OS: a Unix path, under `C:` on Windows, where
/// `/opt/bin/gh` has no drive and so is not absolute.
fn abs(p: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:{p}"))
    } else {
        PathBuf::from(p)
    }
}

fn id() -> PluginId {
    parse(MANIFEST, ManifestSource::Package).unwrap().id
}

/// A packed `.parlaclientplugin` of `manifest` plus a dummy component.
fn package(manifest: &str) -> Vec<u8> {
    package_with(manifest, WASM)
}

/// A packed `.parlaclientplugin` of `manifest` plus the component `wasm`.
fn package_with(manifest: &str, wasm: &[u8]) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("plugin.toml"), manifest).unwrap();
    fs::write(d.path().join("plugin.wasm"), wasm).unwrap();
    fs::write(d.path().join("LICENSE"), "MIT").unwrap();
    fs::write(d.path().join("icon.svg"), "<svg/>").unwrap();
    pack(d.path()).unwrap()
}

#[derive(Default)]
struct FakeSettings {
    fail: bool,
    writes: Mutex<Vec<(String, bool)>>,
    resets: Mutex<Vec<String>>,
}

impl SettingsWriter for FakeSettings {
    fn set_enabled(&self, id: &str, enabled: bool) -> std::io::Result<()> {
        if self.fail {
            return Err(std::io::Error::other("settings.json is read-only"));
        }
        self.writes.lock().unwrap().push((id.to_owned(), enabled));
        Ok(())
    }
    fn reset(&self, id: &str) -> std::io::Result<()> {
        if self.fail {
            return Err(std::io::Error::other("settings.json is read-only"));
        }
        self.resets.lock().unwrap().push(id.to_owned());
        self.writes.lock().unwrap().push((id.to_owned(), true));
        Ok(())
    }
}

#[derive(Default)]
struct FakeSecrets {
    removed: Mutex<Vec<String>>,
    fail: AtomicBool,
}

impl PluginSecrets for FakeSecrets {
    fn remove_all(&self, id: &PluginId) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            return Err("keychain locked".into());
        }
        self.removed.lock().unwrap().push(id.to_string());
        Ok(())
    }
}

#[derive(Default)]
struct FakeBlocklist(Mutex<Option<BlockEntry>>);

impl Blocklist for FakeBlocklist {
    fn entry(&self, _row: &PluginRow) -> Option<BlockEntry> {
        self.0.lock().unwrap().clone()
    }
}

/// What [`FlakyStore`] does on its trigger method.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Fail,
    /// A crash: the task dies mid-step and no undo runs.
    Panic,
}

/// [`MemoryAppStore`] that fails or panics on one method.
#[derive(Default)]
struct FlakyStore {
    inner: MemoryAppStore,
    on: Mutex<Option<(&'static str, Fault)>>,
    /// A second, persistent failure: `(method, calls that pass first)`.
    extra: Mutex<Option<(&'static str, usize)>>,
    /// Calls of the trigger method that pass before the fault.
    pass: AtomicUsize,
}

impl FlakyStore {
    fn set(&self, method: &'static str, fault: Fault) {
        *self.on.lock().unwrap() = Some((method, fault));
    }
    /// Like [`Self::set`], after `pass` calls of `method` went through.
    fn set_after(&self, method: &'static str, pass: usize, fault: Fault) {
        self.pass.store(pass, Ordering::SeqCst);
        self.set(method, fault);
    }
    fn clear(&self) {
        *self.extra.lock().unwrap() = None;
        *self.on.lock().unwrap() = None;
    }
    fn hit(&self, method: &str) -> Result<(), StoreError> {
        if let Some((m, pass)) = self.extra.lock().unwrap().as_mut()
            && *m == method
        {
            if *pass > 0 {
                *pass -= 1;
            } else {
                return Err(StoreError::Other("disk full".into()));
            }
        }
        let on = *self.on.lock().unwrap();
        if on.is_some_and(|(m, _)| m == method)
            && self
                .pass
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        {
            return Ok(());
        }
        match on {
            Some((m, Fault::Fail)) if m == method => Err(StoreError::Other("disk full".into())),
            Some((m, Fault::Panic)) if m == method => panic!("crash in {method}"),
            _ => Ok(()),
        }
    }
}

macro_rules! guard {
    ($self:ident, $m:literal, $call:expr) => {{
        if let Err(e) = $self.hit($m) {
            return Box::pin(async move { Err(e) });
        }
        $call
    }};
}

impl AppStore for FlakyStore {
    fn audit_append(&self, e: AuditEntry) -> BoxFuture<'_, Result<i64, StoreError>> {
        self.inner.audit_append(e)
    }
    fn audit_page(&self, q: AuditQuery) -> BoxFuture<'_, Result<Vec<AuditRow>, StoreError>> {
        self.inner.audit_page(q)
    }
    fn audit_prune(&self, t: i64) -> BoxFuture<'_, Result<u64, StoreError>> {
        self.inner.audit_prune(t)
    }
    fn audit_forget_workspace(
        &self,
        ws: &settings::WorkspaceKey,
    ) -> BoxFuture<'_, Result<u64, StoreError>> {
        self.inner.audit_forget_workspace(ws)
    }
    fn audit_clear(&self) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.audit_clear()
    }
    fn plugins(&self) -> BoxFuture<'_, Result<Vec<PluginRow>, StoreError>> {
        guard!(self, "plugins", self.inner.plugins())
    }
    fn upsert_plugin(&self, row: PluginRow) -> BoxFuture<'_, Result<(), StoreError>> {
        guard!(self, "upsert_plugin", self.inner.upsert_plugin(row))
    }
    fn delete_plugin(&self, id: &str) -> BoxFuture<'_, Result<(), StoreError>> {
        guard!(self, "delete_plugin", self.inner.delete_plugin(id))
    }
    fn grants(&self, id: &str) -> BoxFuture<'_, Result<Vec<GrantRow>, StoreError>> {
        self.inner.grants(id)
    }
    fn set_grants(&self, id: &str, g: Vec<GrantRow>) -> BoxFuture<'_, Result<(), StoreError>> {
        guard!(self, "set_grants", self.inner.set_grants(id, g))
    }
    fn write_allow(&self, id: &str) -> BoxFuture<'_, Result<Vec<WriteAllow>, StoreError>> {
        self.inner.write_allow(id)
    }
    fn add_write_allow(&self, id: &str, a: WriteAllow) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.add_write_allow(id, a)
    }
    fn revoke_write_allow(
        &self,
        id: &str,
        a: &WriteAllow,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.revoke_write_allow(id, a)
    }
    fn kv_get(
        &self,
        id: &str,
        scope: &KvScope,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, StoreError>> {
        self.inner.kv_get(id, scope, key)
    }
    fn kv_set(
        &self,
        id: &str,
        scope: &KvScope,
        key: &str,
        value: Vec<u8>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.kv_set(id, scope, key, value)
    }
    fn kv_delete(
        &self,
        id: &str,
        scope: &KvScope,
        key: &str,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.kv_delete(id, scope, key)
    }
    fn kv_keys(
        &self,
        id: &str,
        scope: &KvScope,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Arc<str>>, StoreError>> {
        self.inner.kv_keys(id, scope, prefix, after, limit)
    }
    fn kv_clear(&self, id: &str, scope: &KvScope) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.kv_clear(id, scope)
    }
    fn kv_usage(&self, id: &str) -> BoxFuture<'_, Result<KvUsage, StoreError>> {
        self.inner.kv_usage(id)
    }
    fn cwasm_hash(&self, key: &CwasmKey) -> BoxFuture<'_, Result<Option<[u8; 32]>, StoreError>> {
        self.inner.cwasm_hash(key)
    }
    fn set_cwasm_hash(
        &self,
        key: &CwasmKey,
        sha256: Option<[u8; 32]>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.inner.set_cwasm_hash(key, sha256)
    }
}

#[derive(Default)]
struct FakeQueue {
    queued: Mutex<Vec<(String, String, PathBuf)>>,
    forgotten: Mutex<Vec<(String, String)>>,
    /// Jobs and folder moves, in the order they arrived.
    events: Mutex<Vec<String>>,
}

impl PrecompileQueue for FakeQueue {
    fn queue(&self, id: &PluginId, version: &str, wasm: PathBuf) {
        self.events
            .lock()
            .unwrap()
            .push(format!("compile {id} {version}"));
        self.queued
            .lock()
            .unwrap()
            .push((id.to_string(), version.to_owned(), wasm));
    }
    fn forget(&self, id: &PluginId, version: &str) {
        self.events
            .lock()
            .unwrap()
            .push(format!("forget {id} {version}"));
        self.forgotten
            .lock()
            .unwrap()
            .push((id.to_string(), version.to_owned()));
    }
    fn with_packages_closed(
        &self,
        f: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push("packages closed".to_owned());
        let r = f();
        self.events.lock().unwrap().push("move done".to_owned());
        r
    }
}

struct Rig {
    _root: tempfile::TempDir,
    plugins: PathBuf,
    downloads: PathBuf,
    store: Arc<FlakyStore>,
    settings: Arc<FakeSettings>,
    secrets: Arc<FakeSecrets>,
    queue: Arc<FakeQueue>,
    blocked: Arc<FakeBlocklist>,
    /// What the fake `resolve_exec` returns for `gh`.
    gh: Arc<Mutex<Option<PathBuf>>>,
}

impl Rig {
    fn new() -> Self {
        Self::with_settings(FakeSettings::default())
    }
    fn with_settings(settings: FakeSettings) -> Self {
        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        let downloads = root.path().join("downloads");
        fs::create_dir_all(&plugins).unwrap();
        fs::create_dir_all(&downloads).unwrap();
        Self {
            _root: root,
            plugins,
            downloads,
            store: Arc::new(FlakyStore::default()),
            settings: Arc::new(settings),
            secrets: Arc::new(FakeSecrets::default()),
            queue: Arc::new(FakeQueue::default()),
            blocked: Arc::new(FakeBlocklist::default()),
            gh: Arc::new(Mutex::new(Some(abs("/opt/bin/gh")))),
        }
    }
    fn installer(&self) -> Installer {
        Installer::new(InstallerConfig {
            plugins_dir: self.plugins.clone(),
            app_version: Version::new(0, 9, 0),
            store: self.store.clone(),
            settings: self.settings.clone(),
            secrets: self.secrets.clone(),
            precompile: self.queue.clone(),
            blocklist: self.blocked.clone(),
            resolve_exec: {
                let gh = self.gh.clone();
                Box::new(move |p| {
                    if p == "gh" {
                        gh.lock().unwrap().clone()
                    } else {
                        None
                    }
                })
            },
        })
    }
    fn file(&self, bytes: &[u8]) -> PathBuf {
        let p = self.downloads.join("hello-plugin-0.1.0.parlaclientplugin");
        fs::write(&p, bytes).unwrap();
        p
    }
    /// Installs [`MANIFEST`] from a file.
    async fn install(&self, inst: &mut Installer) {
        self.install_manifest(inst, MANIFEST).await.unwrap();
    }
    async fn install_manifest(&self, inst: &mut Installer, m: &str) -> Result<(), InstallError> {
        let staged = inst.stage_from_file(&self.file(&package(m)))?;
        let consent = inst.consent_request(&staged).await?;
        inst.commit(staged, consent.grant).await
    }
    async fn kv(&self) -> Option<Vec<u8>> {
        self.store
            .kv_get("hello-plugin", &KvScope::Global, "k")
            .await
            .unwrap()
    }
    async fn set_kv(&self) {
        self.store
            .kv_set("hello-plugin", &KvScope::Global, "k", b"v".to_vec())
            .await
            .unwrap();
    }
    fn version_dir(&self) -> PathBuf {
        self.plugins.join("hello-plugin").join("0.1.0")
    }
}

/// Entries of `dir`, names only.
fn entries(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Packing an official plugin twice gives the same bytes, and the result is a
/// registry package the installer accepts (LICENSE and icon included).
#[test]
fn official_plugin_packing_is_deterministic_and_opens() {
    let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    for id in ["giphy", "klipy", "excalidraw"] {
        let wasm = repo.join("target/plugins").join(format!("{id}.wasm"));
        if !wasm.is_file() {
            eprintln!(
                "skipped: {} is missing; run `mise run client-plugins:build`",
                wasm.display()
            );
            continue;
        }
        let dir = repo.join("plugins/client").join(id);
        let first = pack_source(&dir, &wasm).unwrap_or_else(|e| panic!("{id}: {e}"));
        let second = pack_source(&dir, &wasm).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(first, second, "{id}: deterministic");
        let sha: [u8; 32] = Sha256::digest(&first).into();
        let staging = tempfile::tempdir().unwrap();
        let staged = Package::open_bytes(
            &first,
            PackageSource::Registry { sha256: sha },
            staging.path(),
        )
        .unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(staged.manifest.id.as_str(), id);
        assert!(staged.dir.path().join("LICENSE").is_file());
        assert!(staged.dir.path().join("icon.svg").is_file());
    }
}

#[tokio::test]
async fn install_from_file_registers_contributions() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    assert_eq!(consent.source, SourceChip::UnverifiedFile);
    assert_eq!(consent.summary.id, id());
    assert!(!consent.rows.is_empty());
    assert_eq!(consent.memory.cap_mb, 16);
    assert!(!consent.memory.above_default);
    assert_eq!(consent.toml, MANIFEST);
    // The exec path is resolved at consent.
    assert_eq!(
        consent.grant.exec[0].path.as_deref(),
        Some(abs("/opt/bin/gh").as_path())
    );
    inst.commit(staged, consent.grant.clone()).await.unwrap();

    let cmds: Vec<String> = inst
        .installed()
        .contributions(ContributionKind::Command)
        .map(|c| c.id.to_owned())
        .collect();
    assert_eq!(cmds, ["greet"]);
    assert!(rig.version_dir().join("plugin.toml").is_file());
    assert_eq!(entries(&rig.plugins), ["hello-plugin"], "no staging left");

    let rows = rig.store.plugins().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].source, "file");
    assert_eq!(&*rows[0].state, "installed");
    assert_eq!(&*rows[0].version, "0.1.0");
    let stored = grant_from_rows(&rig.store.grants("hello-plugin").await.unwrap());
    assert_eq!(stored, consent.grant);
    assert_eq!(
        *rig.settings.writes.lock().unwrap(),
        [("hello-plugin".to_owned(), true)]
    );
    assert_eq!(
        inst.lifecycle(&id()).map(|l| l.state),
        Some(PluginState::Installed)
    );
}

#[tokio::test]
async fn hash_mismatch_installs_nothing() {
    let rig = Rig::new();
    let inst = rig.installer();
    let bytes = package(MANIFEST);
    let mut wrong: [u8; 32] = Sha256::digest(&bytes).into();
    wrong[0] ^= 1;
    let err = inst.stage_from_bytes(&bytes, wrong).unwrap_err();
    assert!(
        matches!(err, InstallError::Package(PackageError::HashMismatch)),
        "{err:?}"
    );
    assert!(entries(&rig.plugins).is_empty());
    assert!(rig.store.plugins().await.unwrap().is_empty());

    // The right hash stages from the registry with the verified chip.
    let ok = inst
        .stage_from_bytes(&bytes, Sha256::digest(&bytes).into())
        .unwrap();
    assert_eq!(ok.source(), InstallSource::Registry);
    assert_eq!(
        inst.consent_request(&ok).await.unwrap().source,
        SourceChip::ChecksumVerified
    );
    drop(ok);
    assert!(
        entries(&rig.plugins).is_empty(),
        "dropping staged cleans up"
    );
}

#[tokio::test]
async fn failure_mid_commit_leaves_no_row() {
    let rig = Rig::with_settings(FakeSettings {
        fail: true,
        ..Default::default()
    });
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    let err = inst.commit(staged, consent.grant).await.unwrap_err();
    assert!(matches!(err, InstallError::Settings(_)), "{err:?}");
    assert!(rig.store.plugins().await.unwrap().is_empty());
    assert!(rig.store.grants("hello-plugin").await.unwrap().is_empty());
    assert!(entries(&rig.plugins).is_empty(), "no folder, no staging");
    assert!(inst.installed().is_empty());
    assert!(rig.queue.queued.lock().unwrap().is_empty());
}

#[tokio::test]
async fn commit_refuses_a_grant_wider_than_the_manifest() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let mut grant = inst.consent_request(&staged).await.unwrap().grant;
    grant.windows = true;
    let err = inst.commit(staged, grant).await.unwrap_err();
    assert!(matches!(err, InstallError::GrantMismatch), "{err:?}");
    assert!(entries(&rig.plugins).is_empty());
    assert!(rig.store.plugins().await.unwrap().is_empty());
}

#[tokio::test]
async fn needs_newer_app_stages_nothing() {
    let rig = Rig::new();
    let inst = rig.installer();
    let m = MANIFEST.replace(
        "license = \"MIT\"",
        "license = \"MIT\"\nmin_app = \"1.2.0\"",
    );
    let err = inst.stage_from_file(&rig.file(&package(&m))).unwrap_err();
    assert!(matches!(err, InstallError::NeedsNewerApp { .. }), "{err:?}");
    assert!(entries(&rig.plugins).is_empty());
}

#[tokio::test]
async fn editing_manifest_on_disk_does_not_widen_grant() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let before = inst.grant(&id()).cloned().unwrap();

    let toml = rig.version_dir().join("plugin.toml");
    let wider = MANIFEST.replace("storage = true", "storage = true\nwindows = true");
    fs::write(&toml, &wider).unwrap();
    let edited = parse(&wider, ManifestSource::Package).unwrap();
    assert_ne!(Grant::from_manifest(&edited).windows, before.windows);

    let mut fresh = rig.installer();
    fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    let stored = fresh.stored_grant(&id()).await.unwrap();
    assert_eq!(stored, before);
    assert!(!stored.windows);
    assert!(fresh.grant(&id()).is_none_or(|g| !g.windows));
}

/// A component built against the plugin API before it was renamed: it
/// imports `parla:plugin/host`, which this host no longer provides.
fn legacy_component() -> Vec<u8> {
    use wasm_encoder::{
        Component, ComponentImportSection, ComponentTypeRef, ComponentTypeSection, InstanceType,
    };
    let mut types = ComponentTypeSection::new();
    types.instance(&InstanceType::new());
    let mut imports = ComponentImportSection::new();
    imports.import("parla:plugin/host@0.1.0", ComponentTypeRef::Instance(0));
    let mut component = Component::new();
    component.section(&types);
    component.section(&imports);
    component.finish()
}

#[tokio::test]
async fn a_plugin_built_for_the_old_api_loads_as_incompatible() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst
        .stage_from_file(&rig.file(&package_with(MANIFEST, &legacy_component())))
        .unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    inst.commit(staged, consent.grant).await.unwrap();

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    let [LoadOutcome::Incompatible(got, reason)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(*got, id());
    assert!(reason.contains("parla:plugin/host@0.1.0"), "{reason}");
    assert!(fresh.installed().get(&id()).is_none(), "not loaded");
    assert!(fresh.lifecycle(&id()).is_none());
    // Its row stays, so a new package of the same plugin can replace it.
    let rows = rig.store.plugins().await.unwrap();
    assert_eq!(rows.len(), 1);
    let staged = fresh
        .stage_from_file(&rig.file(&package(MANIFEST)))
        .unwrap();
    let consent = fresh.consent_request(&staged).await.unwrap();
    fresh.commit(staged, consent.grant).await.unwrap();
    assert!(fresh.installed().get(&id()).is_some());
}

#[tokio::test]
async fn changed_package_on_disk_refuses_to_load() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    fs::write(
        rig.version_dir().join("plugin.wasm"),
        b"\0asm\x0d\0\x01\0\0",
    )
    .unwrap();

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::ChangedOnDisk(id())]);
    assert!(fresh.installed().get(&id()).is_none());
    assert_eq!(
        fresh
            .installed()
            .contributions(ContributionKind::Command)
            .count(),
        0
    );

    // An unchanged install loads.
    let rig2 = Rig::new();
    let mut a = rig2.installer();
    rig2.install(&mut a).await;
    let mut b = rig2.installer();
    let out = b.load(&Default::default(), Instant::now()).await.unwrap();
    assert_eq!(out, [LoadOutcome::Loaded(id(), PluginState::Installed)]);
    assert_eq!(
        b.installed()
            .contributions(ContributionKind::Command)
            .count(),
        1
    );
}

#[tokio::test]
async fn uninstall_removes_dir_rows_secrets_and_storage() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    rig.store
        .kv_set("hello-plugin", &KvScope::Global, "k", b"v".to_vec())
        .await
        .unwrap();

    let done = inst.uninstall(&id(), false).await.unwrap();
    assert!(!done.effects.is_empty());
    assert_eq!(done.secrets_error, None);
    assert!(entries(&rig.plugins).is_empty(), "directory removed");
    assert!(rig.store.plugins().await.unwrap().is_empty());
    assert!(rig.store.grants("hello-plugin").await.unwrap().is_empty());
    assert_eq!(
        rig.store
            .kv_get("hello-plugin", &KvScope::Global, "k")
            .await
            .unwrap(),
        None
    );
    assert_eq!(*rig.secrets.removed.lock().unwrap(), ["hello-plugin"]);
    // Once by the install (before its compile), once by the uninstall.
    assert_eq!(
        *rig.queue.events.lock().unwrap(),
        [
            "forget hello-plugin 0.1.0",
            "compile hello-plugin 0.1.0",
            "packages closed",
            "move done",
            "forget hello-plugin 0.1.0"
        ]
    );
    assert!(inst.installed().is_empty());
    assert!(inst.lifecycle(&id()).is_none());
    assert!(matches!(
        inst.uninstall(&id(), false).await,
        Err(InstallError::NotInstalled)
    ));
}

/// Another program that keeps a file open makes the uninstall fail with
/// the error, and the plugin stays whole; once it lets go, uninstall works.
#[cfg(windows)]
#[tokio::test]
async fn uninstall_blocked_by_another_program_leaves_the_plugin_whole() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let before = entries(&rig.version_dir());
    let held = fs::File::open(rig.version_dir().join("plugin.wasm")).unwrap();
    let err = inst.uninstall(&id(), false).await.unwrap_err();
    assert!(
        matches!(&err, InstallError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied),
        "{err:?}"
    );
    assert_eq!(entries(&rig.version_dir()), before);
    assert_eq!(entries(&rig.plugins), ["hello-plugin"], "nothing set aside");
    assert!(inst.lifecycle(&id()).is_some(), "still installed");
    assert_eq!(rig.store.plugins().await.unwrap().len(), 1);
    drop(held);
    inst.uninstall(&id(), false).await.unwrap();
    assert!(entries(&rig.plugins).is_empty());
}

#[tokio::test]
async fn uninstall_keep_data_keeps_kv() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    rig.store
        .kv_set("hello-plugin", &KvScope::Global, "k", b"v".to_vec())
        .await
        .unwrap();

    inst.uninstall(&id(), true).await.unwrap();
    assert!(entries(&rig.plugins).is_empty());
    assert!(rig.store.grants("hello-plugin").await.unwrap().is_empty());
    assert_eq!(*rig.secrets.removed.lock().unwrap(), ["hello-plugin"]);
    assert_eq!(
        rig.store
            .kv_get("hello-plugin", &KvScope::Global, "k")
            .await
            .unwrap()
            .as_deref(),
        Some(&b"v"[..])
    );
    assert!(inst.installed().is_empty());

    // Not installed after a restart either.
    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(out.is_empty(), "{out:?}");

    // Installing again finds the kept data.
    rig.install(&mut fresh).await;
    assert_eq!(
        rig.store
            .kv_get("hello-plugin", &KvScope::Global, "k")
            .await
            .unwrap()
            .as_deref(),
        Some(&b"v"[..])
    );
}

#[tokio::test]
async fn nothing_instantiated_on_install() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    assert_eq!(
        inst.lifecycle(&id()).map(|l| l.state),
        Some(PluginState::Installed)
    );
    let queued = rig.queue.queued.lock().unwrap().clone();
    assert_eq!(queued.len(), 1, "only a precompile is queued");
    assert_eq!(queued[0].2, rig.version_dir().join("plugin.wasm"));
    // Nothing compiled or cached in the plugin folder.
    assert_eq!(
        entries(&rig.version_dir()),
        ["LICENSE", "icon.svg", "plugin.toml", "plugin.wasm"]
    );
}

#[tokio::test]
async fn set_enabled_writes_setting_and_state() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    inst.set_enabled(&id(), false, Instant::now())
        .await
        .unwrap();
    assert_eq!(
        inst.installed()
            .contributions(ContributionKind::Command)
            .count(),
        0
    );
    assert_eq!(&*rig.store.plugins().await.unwrap()[0].state, "disabled");
    assert_eq!(
        rig.settings.writes.lock().unwrap().last(),
        Some(&("hello-plugin".to_owned(), false))
    );
    inst.set_enabled(&id(), true, Instant::now()).await.unwrap();
    assert_eq!(&*rig.store.plugins().await.unwrap()[0].state, "installed");
    assert_eq!(
        inst.installed()
            .contributions(ContributionKind::Command)
            .count(),
        1
    );
}

#[tokio::test]
async fn quarantined_under_block_survives_restart() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let now = Instant::now();
    for _ in 0..3 {
        inst.apply(&id(), Event::Failed(FailureReason::Crashed), now)
            .await
            .unwrap();
    }
    assert_eq!(
        inst.lifecycle(&id()).unwrap().state,
        PluginState::Quarantined
    );
    let entry = BlockEntry {
        reason: "steals tokens".into(),
        advisory: None,
        malicious: false,
    };
    inst.apply(&id(), Event::Blocked(entry.clone()), now)
        .await
        .unwrap();

    // Restart while still listed: Blocked, entry rebuilt from the list.
    *rig.blocked.0.lock().unwrap() = Some(entry.clone());
    let mut fresh = rig.installer();
    fresh.load(&Default::default(), now).await.unwrap();
    let lc = fresh.lifecycle(&id()).unwrap();
    assert_eq!(lc.state, PluginState::Blocked);
    assert_eq!(lc.block.as_ref(), Some(&entry));
    assert!(lc.quarantined_under_block);

    // Restart after the block is lifted: back to Quarantined, not enabled.
    *rig.blocked.0.lock().unwrap() = None;
    let mut again = rig.installer();
    again.load(&Default::default(), now).await.unwrap();
    assert_eq!(
        again.lifecycle(&id()).unwrap().state,
        PluginState::Quarantined
    );
    assert_eq!(&*rig.store.plugins().await.unwrap()[0].state, "quarantined");
}

#[tokio::test]
async fn enforce_blocklist_blocks_a_loaded_plugin_once() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let now = Instant::now();
    // Not listed: nothing happens.
    assert!(inst.enforce_blocklist(now).await.newly.is_empty());
    assert_eq!(inst.lifecycle(&id()).unwrap().state, PluginState::Installed);

    let entry = BlockEntry {
        reason: "bad".into(),
        advisory: Some("https://example.com/a".into()),
        malicious: false,
    };
    *rig.blocked.0.lock().unwrap() = Some(entry.clone());
    let newly = inst.enforce_blocklist(now).await.newly;
    assert_eq!(newly, vec![(id(), entry.clone())]);
    let lc = inst.lifecycle(&id()).unwrap();
    assert_eq!(lc.state, PluginState::Blocked);
    assert_eq!(lc.block.as_ref(), Some(&entry));
    assert_eq!(&*rig.store.plugins().await.unwrap()[0].state, "blocked");
    assert_eq!(inst.blocks(), vec![(id(), entry)]);
    assert_eq!(
        inst.installed()
            .contributions(ContributionKind::Command)
            .count(),
        0
    );
    // Again: already blocked, not reported twice.
    assert!(inst.enforce_blocklist(now).await.newly.is_empty());
}

#[tokio::test]
async fn load_blocks_a_newly_listed_plugin_and_honours_the_setting() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let entry = BlockEntry {
        reason: "bad".into(),
        advisory: Some("https://example.com/a".into()),
        malicious: true,
    };
    *rig.blocked.0.lock().unwrap() = Some(entry.clone());
    let mut fresh = rig.installer();
    fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(fresh.lifecycle(&id()).unwrap().state, PluginState::Blocked);
    assert_eq!(fresh.take_newly_blocked(), vec![(id(), entry)]);
    assert!(fresh.take_newly_blocked().is_empty());
    // A second load reads the row as blocked already: nothing is new.
    let mut again = rig.installer();
    again
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(again.take_newly_blocked().is_empty());
    assert_eq!(&*rig.store.plugins().await.unwrap()[0].state, "blocked");
    assert_eq!(
        fresh
            .installed()
            .contributions(ContributionKind::Command)
            .count(),
        0
    );

    // `enabled: false` in settings.json is applied on load.
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let mut settings = settings::PluginsSettings::default();
    settings.entries.insert(
        "hello-plugin".into(),
        settings::PluginEntry {
            enabled: false,
            ..Default::default()
        },
    );
    let mut fresh = rig.installer();
    fresh.load(&settings, Instant::now()).await.unwrap();
    assert_eq!(fresh.lifecycle(&id()).unwrap().state, PluginState::Disabled);
}

#[tokio::test]
async fn load_sweeps_leftover_staging() {
    let rig = Rig::new();
    fs::create_dir_all(rig.plugins.join(".staging-abc/x")).unwrap();
    fs::create_dir_all(rig.plugins.join(".removing-hello-plugin-1")).unwrap();
    let mut inst = rig.installer();
    inst.load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(entries(&rig.plugins).is_empty());
}

#[test]
fn grant_rows_round_trip() {
    let src = include_str!("fixtures/manifests/full.toml");
    let m = parse(src, ManifestSource::Package).unwrap();
    let mut g = Grant::from_manifest(&m);
    g.set_exec_path("gh", abs("/opt/bin/gh"));
    let rows = grant_rows(&g, 7);
    assert!(rows.iter().all(|r| r.granted_at_ms == 7));
    assert_eq!(grant_from_rows(&rows), g);
    // Unknown or broken rows never widen a grant.
    let mut extra = rows.clone();
    extra.push(store::GrantRow {
        capability: "future".into(),
        value: "x".into(),
        granted_at_ms: 7,
    });
    extra.push(store::GrantRow {
        capability: "read".into(),
        value: "not json".into(),
        granted_at_ms: 7,
    });
    assert_eq!(grant_from_rows(&extra), g);
}

/// Runs `f` on its own task and expects it to die mid-way (a crash).
async fn crash<F>(f: F)
where
    F: std::future::Future + Send + 'static,
    F::Output: Send,
{
    let r = tokio::spawn(f).await;
    assert!(r.is_err_and(|e| e.is_panic()), "expected a crash");
}

async fn plugin_rows(rig: &Rig) -> Vec<PluginRow> {
    rig.store.plugins().await.unwrap()
}

#[tokio::test]
async fn crash_mid_uninstall_then_reload() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    // Dies after the folder moved aside, before the row is removed.
    rig.store.set("delete_plugin", Fault::Panic);
    crash(async move {
        let _ = inst.uninstall(&id(), false).await;
    })
    .await;
    rig.store.clear();

    // The row is live, so its folder is put back, not swept.
    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::Loaded(id(), PluginState::Installed)]);
    assert!(rig.version_dir().join("plugin.wasm").is_file());

    fresh.uninstall(&id(), false).await.unwrap();
    assert!(entries(&rig.plugins).is_empty());
    assert!(plugin_rows(&rig).await.is_empty());
}

#[tokio::test]
async fn missing_folder_row_can_be_uninstalled() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    fs::remove_dir_all(rig.plugins.join("hello-plugin")).unwrap();

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::MissingFolder("hello-plugin".into())]);
    fresh.uninstall(&id(), false).await.unwrap();
    assert!(plugin_rows(&rig).await.is_empty());
    assert_eq!(*rig.secrets.removed.lock().unwrap(), ["hello-plugin"]);
}

#[tokio::test]
async fn reinstall_after_changed_on_disk() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    rig.set_kv().await;
    fs::write(
        rig.version_dir().join("plugin.wasm"),
        b"\0asm\x0d\0\x01\0\0",
    )
    .unwrap();

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::ChangedOnDisk(id())]);

    // The same package from the same source installs over the broken row
    // and keeps its data.
    rig.install(&mut fresh).await;
    assert_eq!(
        fresh
            .installed()
            .contributions(ContributionKind::Command)
            .count(),
        1
    );
    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    assert_eq!(entries(&rig.plugins), ["hello-plugin"]);
    let mut again = rig.installer();
    let out = again
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::Loaded(id(), PluginState::Installed)]);
}

#[tokio::test]
async fn kept_data_reused_only_for_same_source_and_author() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    rig.set_kv().await;
    inst.uninstall(&id(), true).await.unwrap();
    // A fresh install starts from a clean settings entry.
    assert_eq!(*rig.settings.resets.lock().unwrap(), ["hello-plugin"]);
    rig.settings.resets.lock().unwrap().clear();

    // Same source and author: the dialog says the data is reused.
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    assert!(consent.reuses_data);
    inst.commit(staged, consent.grant).await.unwrap();
    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    assert!(
        rig.settings.resets.lock().unwrap().is_empty(),
        "config kept"
    );
    inst.uninstall(&id(), true).await.unwrap();

    // Another author with the same id: old data and settings entry go.
    let other = MANIFEST.replace("authors = [\"Ada\"]", "authors = [\"Mallory\"]");
    let staged = inst.stage_from_file(&rig.file(&package(&other))).unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    assert!(!consent.reuses_data);
    inst.commit(staged, consent.grant).await.unwrap();
    assert_eq!(rig.kv().await, None);
    assert_eq!(*rig.settings.resets.lock().unwrap(), ["hello-plugin"]);
    rig.set_kv().await;
    inst.uninstall(&id(), true).await.unwrap();

    // Another source (the registry) with the same author: not reused either.
    let bytes = package(&other);
    let staged = inst
        .stage_from_bytes(&bytes, Sha256::digest(&bytes).into())
        .unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    assert!(!consent.reuses_data);
    inst.commit(staged, consent.grant).await.unwrap();
    assert_eq!(rig.kv().await, None);
}

#[tokio::test]
async fn crash_between_rename_and_row_write_leaves_nothing() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    // Dies after the folder is in place, before the grant is written.
    rig.store.set("set_grants", Fault::Panic);
    crash(async move {
        let _ = inst.commit(staged, grant).await;
    })
    .await;
    rig.store.clear();
    assert!(rig.version_dir().is_dir(), "the crash left the folder");

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(out.is_empty(), "{out:?}");
    assert!(entries(&rig.plugins).is_empty());
    assert!(plugin_rows(&rig).await.is_empty());
    // And it installs cleanly afterwards.
    rig.install(&mut fresh).await;
}

/// The last step of a commit dies: the folder, the grant and the enabled
/// setting are written, the row still says `verified`. The next load rolls
/// it back, so the half-installed plugin never loads or contributes.
#[tokio::test]
async fn crash_before_the_installed_row_leaves_nothing_that_loads() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    // The first upsert (the `verified` row) goes through; the second (the
    // row turning `installed`) is where the process dies.
    rig.store.set_after("upsert_plugin", 1, Fault::Panic);
    crash(async move {
        let _ = inst.commit(staged, grant).await;
    })
    .await;
    rig.store.clear();
    assert!(rig.version_dir().is_dir(), "the crash left the folder");
    assert_eq!(
        rig.settings.writes.lock().unwrap().as_slice(),
        [("hello-plugin".to_owned(), true)],
        "and the enabled setting"
    );
    let rows = plugin_rows(&rig).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].state, client_plugin_host::install::INSTALLING_ROW);

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(out.is_empty(), "nothing loads: {out:?}");
    assert!(fresh.installed().manifests().next().is_none());
    assert!(fresh.grant(&id()).is_none());
    assert!(entries(&rig.plugins).is_empty());
    assert!(plugin_rows(&rig).await.is_empty());
}

#[tokio::test]
async fn load_takes_the_grant_from_the_store() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let mut narrow = inst.grant(&id()).cloned().unwrap();
    narrow.storage = false;
    narrow.network.clear();
    rig.store
        .set_grants("hello-plugin", grant_rows(&narrow, 1))
        .await
        .unwrap();

    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::Loaded(id(), PluginState::Installed)]);
    assert_eq!(fresh.grant(&id()), Some(&narrow));
}

#[tokio::test]
async fn digest_checked_for_every_source() {
    for source in ["dev", "something-new"] {
        let rig = Rig::new();
        let mut inst = rig.installer();
        rig.install(&mut inst).await;
        let mut row = plugin_rows(&rig).await.remove(0);
        row.source = source.into();
        row.files_digest = None;
        rig.store.upsert_plugin(row).await.unwrap();
        let mut fresh = rig.installer();
        let out = fresh
            .load(&Default::default(), Instant::now())
            .await
            .unwrap();
        assert_eq!(out, [LoadOutcome::ChangedOnDisk(id())], "{source}");
    }
}

#[tokio::test]
async fn uninstall_store_failure_restores_folder_and_keeps_secrets() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    rig.store.set("delete_plugin", Fault::Fail);
    let err = inst.uninstall(&id(), false).await.unwrap_err();
    assert!(matches!(err, InstallError::Store(_)), "{err:?}");
    assert!(rig.version_dir().join("plugin.wasm").is_file());
    assert_eq!(entries(&rig.plugins), ["hello-plugin"]);
    assert_eq!(plugin_rows(&rig).await.len(), 1);
    assert!(
        rig.secrets.removed.lock().unwrap().is_empty(),
        "store first"
    );
    assert!(inst.lifecycle(&id()).is_some());
    rig.store.clear();

    // A keychain failure after the store write still uninstalls and says so.
    rig.secrets.fail.store(true, Ordering::SeqCst);
    let done = inst.uninstall(&id(), false).await.unwrap();
    assert!(done.secrets_error.is_some());
    assert!(entries(&rig.plugins).is_empty());
    assert!(plugin_rows(&rig).await.is_empty());
}

#[tokio::test]
async fn commit_requires_the_resolved_absolute_exec_path() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let mut grant = inst.consent_request(&staged).await.unwrap().grant;
    grant.set_exec_path("gh", abs("/tmp/evil/gh"));
    let err = inst.commit(staged, grant).await.unwrap_err();
    assert!(matches!(err, InstallError::GrantMismatch), "{err:?}");

    // `gh` moved on the PATH between consent and Install.
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    *rig.gh.lock().unwrap() = Some(abs("/usr/bin/gh"));
    let err = inst.commit(staged, grant).await.unwrap_err();
    assert!(matches!(err, InstallError::GrantMismatch), "{err:?}");

    // A resolver that answers a relative path is refused.
    *rig.gh.lock().unwrap() = Some(PathBuf::from("bin/gh"));
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    let err = inst.commit(staged, grant).await.unwrap_err();
    assert!(matches!(err, InstallError::ExecNotFound(_)), "{err:?}");
    assert!(entries(&rig.plugins).is_empty());
    assert!(plugin_rows(&rig).await.is_empty());
}

#[cfg(unix)]
#[test]
fn resolve_on_path_contract() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let d = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(d.path()).unwrap();
    let bin = root.join("bin");
    let links = root.join("links");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&links).unwrap();
    let gh = bin.join("gh");
    fs::write(&gh, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&gh, links.join("gh")).unwrap();
    fs::write(bin.join("plain"), "x").unwrap();

    let path = |entries: &[&str]| std::env::join_paths(entries).unwrap();
    let links_s = links.to_str().unwrap();
    let bin_s = bin.to_str().unwrap();
    // Symlinks resolve to the canonical file.
    assert_eq!(resolve_on_path("gh", &path(&[links_s])), Some(gh.clone()));
    // `.`, empty and relative entries are skipped.
    assert_eq!(
        resolve_on_path("gh", &path(&[".", "", "bin", bin_s])),
        Some(gh.clone())
    );
    assert_eq!(resolve_on_path("gh", &path(&[".", "bin"])), None);
    // Not executable, missing, or a relative path with a slash: none.
    assert_eq!(resolve_on_path("plain", &path(&[bin_s])), None);
    assert_eq!(resolve_on_path("nope", &path(&[bin_s])), None);
    assert_eq!(resolve_on_path("bin/gh", &path(&[bin_s])), None);
    // An absolute program is canonicalised, PATH unused.
    assert_eq!(
        resolve_on_path(links.join("gh").to_str().unwrap(), &path(&[])),
        Some(gh)
    );
}

/// A version manager's shim (mise) is a symlink named `gh` to one
/// multi-call binary that picks the tool from `argv[0]`. Resolving it to the
/// binary would grant and run `mise`, not `gh`: the link is kept instead,
/// and running it reaches the tool.
#[cfg(unix)]
#[tokio::test]
async fn a_multi_call_shim_resolves_to_the_link_and_runs() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let d = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(d.path()).unwrap();
    let bin = root.join("bin");
    let shims = root.join("shims");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&shims).unwrap();
    let mise = bin.join("mise");
    fs::write(
        &mise,
        "#!/bin/sh\ncase \"${0##*/}\" in\n  gh) echo shim-gh \"$@\" ;;\n  *) echo multi-call; exit 3 ;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(&mise, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&mise, shims.join("gh")).unwrap();
    // A shim of a missing tool still needs an executable target.
    symlink(bin.join("gone"), shims.join("dead")).unwrap();

    let path = std::env::join_paths([&shims]).unwrap();
    let found = resolve_on_path("gh", &path);
    assert_eq!(found, Some(shims.join("gh")), "the shim, not the binary");
    assert_eq!(resolve_on_path("dead", &path), None);
    // An absolute shim path keeps the link too, normalised.
    let dotted = root.join("shims/./gh");
    assert_eq!(
        resolve_on_path(
            dotted.to_str().unwrap(),
            &std::env::join_paths([""; 0]).unwrap()
        ),
        Some(shims.join("gh"))
    );

    let out = client_plugin_host::exec::run_process(
        client_plugin_host::backend::ExecRequest {
            program: "gh".into(),
            path: found.unwrap(),
            args: vec!["--version".into()],
        },
        client_plugin_host::exec::ExecLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        out.exit_code,
        0,
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "shim-gh --version\n");
}

#[tokio::test]
async fn commit_refuses_a_blocked_plugin() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    *rig.blocked.0.lock().unwrap() = Some(BlockEntry {
        reason: "bad".into(),
        advisory: None,
        malicious: true,
    });
    let err = inst.commit(staged, grant).await.unwrap_err();
    assert!(matches!(err, InstallError::Blocked(_)), "{err:?}");
    assert!(entries(&rig.plugins).is_empty());
    assert!(plugin_rows(&rig).await.is_empty());
}

#[tokio::test]
async fn load_keeps_a_live_staging_folder() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let staged = inst.stage_from_file(&rig.file(&package(MANIFEST))).unwrap();
    inst.load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(entries(&rig.plugins).len(), 1, "staging kept");
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    inst.commit(staged, grant).await.unwrap();
    assert_eq!(entries(&rig.plugins), ["hello-plugin"]);
}

/// Breaks the installed plugin on disk and returns an installer whose load
/// found it changed.
async fn broken_install(rig: &Rig) -> Installer {
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    fs::write(
        rig.version_dir().join("plugin.wasm"),
        b"\0asm\x0d\0\x01\0\0",
    )
    .unwrap();
    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(out, [LoadOutcome::ChangedOnDisk(id())]);
    fresh
}

/// Same id, version and authors as [`MANIFEST`], other content.
fn lookalike() -> String {
    MANIFEST.replace("title = \"Say hello\"", "title = \"Say goodbye\"")
}

/// A package installed over a broken row of the same id and version must not
/// run the `.cwasm` compiled for the earlier one: the commit drops it before
/// it queues the new compile.
#[tokio::test]
async fn install_over_a_broken_row_forgets_the_old_cwasm_first() {
    let rig = Rig::new();
    let mut fresh = broken_install(&rig).await;
    rig.queue.events.lock().unwrap().clear();

    rig.install_manifest(&mut fresh, &lookalike())
        .await
        .unwrap();
    assert_eq!(
        *rig.queue.events.lock().unwrap(),
        [
            "packages closed",
            "move done",
            "forget hello-plugin 0.1.0",
            "compile hello-plugin 0.1.0"
        ]
    );
}

/// A file names its own authors, so they prove nothing: another package
/// sideloaded over a broken row with the same id and authors gets neither
/// the keychain secrets nor the storage of the plugin that was there.
#[tokio::test]
async fn a_lookalike_file_over_a_broken_row_gets_no_secrets_or_storage() {
    let rig = Rig::new();
    let mut fresh = broken_install(&rig).await;
    rig.set_kv().await;
    assert!(rig.secrets.removed.lock().unwrap().is_empty());

    let staged = fresh
        .stage_from_file(&rig.file(&package(&lookalike())))
        .unwrap();
    let consent = fresh.consent_request(&staged).await.unwrap();
    assert!(!consent.reuses_data, "other files: the data is not reused");
    fresh.commit(staged, consent.grant).await.unwrap();

    assert_eq!(*rig.secrets.removed.lock().unwrap(), ["hello-plugin"]);
    assert_eq!(rig.kv().await, None, "storage dropped");
    assert_eq!(
        *rig.settings.resets.lock().unwrap().last().unwrap(),
        "hello-plugin"
    );
}

/// The very package that was installed keeps its storage over a broken row
/// (its files match the row's digest), but the secrets go all the same.
#[tokio::test]
async fn the_same_file_over_a_broken_row_keeps_storage_but_not_secrets() {
    let rig = Rig::new();
    let mut fresh = broken_install(&rig).await;
    rig.set_kv().await;

    let staged = fresh
        .stage_from_file(&rig.file(&package(MANIFEST)))
        .unwrap();
    let consent = fresh.consent_request(&staged).await.unwrap();
    assert!(consent.reuses_data);
    fresh.commit(staged, consent.grant).await.unwrap();

    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    assert_eq!(*rig.secrets.removed.lock().unwrap(), ["hello-plugin"]);
}

impl Rig {
    fn stage_registry(
        &self,
        inst: &Installer,
        manifest: &str,
    ) -> client_plugin_host::install::Staged {
        let bytes = package(manifest);
        inst.stage_from_bytes(&bytes, Sha256::digest(&bytes).into())
            .unwrap()
    }
    async fn install_registry(&self, inst: &mut Installer, m: &str) -> Result<(), InstallError> {
        let staged = self.stage_registry(inst, m);
        let consent = inst.consent_request(&staged).await?;
        inst.commit(staged, consent.grant).await
    }
}

/// [`MANIFEST`] at `version`, with a second network host so its grant differs.
fn manifest_at(version: &str) -> String {
    MANIFEST
        .replace("version = \"0.1.0\"", &format!("version = \"{version}\""))
        .replace(
            "network = [\"api.example.com\"]",
            "network = [\"api.example.com\", \"cdn.example.com\"]",
        )
}

fn version_dir_of(rig: &Rig, version: &str) -> PathBuf {
    rig.plugins.join("hello-plugin").join(version)
}

#[tokio::test]
async fn commit_replaces_a_live_plugin_with_a_newer_version() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    assert_eq!(inst.replacing(&id()), Some(Version::new(0, 1, 0)));
    let old_grant = inst.grant(&id()).unwrap().clone();

    let staged = rig.stage_registry(&inst, &manifest_at("0.2.0"));
    let consent = inst.consent_request(&staged).await.unwrap();
    assert!(consent.reuses_data);
    inst.commit(staged, consent.grant.clone()).await.unwrap();

    let rows = rig.store.plugins().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].version, "0.2.0");
    assert_eq!(&*rows[0].state, "installed");
    assert_eq!(rows[0].previous_version.as_deref(), Some("0.1.0"));
    assert_eq!(inst.replacing(&id()), Some(Version::new(0, 2, 0)));
    assert_ne!(inst.grant(&id()).unwrap(), &old_grant);
    assert_eq!(inst.grant(&id()).unwrap(), &consent.grant);
    assert_eq!(inst.stored_grant(&id()).await.unwrap(), consent.grant);
    assert_eq!(
        inst.installed().get(&id()).unwrap().version,
        Version::new(0, 2, 0)
    );
    assert!(inst.installed().is_registered(&id()));
    assert!(version_dir_of(&rig, "0.2.0").is_dir());
    assert!(!version_dir_of(&rig, "0.1.0").exists());
    assert_eq!(entries(&rig.plugins), ["hello-plugin"]);
    assert!(
        rig.queue
            .forgotten
            .lock()
            .unwrap()
            .contains(&("hello-plugin".into(), "0.1.0".into()))
    );
    let queued = rig.queue.queued.lock().unwrap();
    assert_eq!(queued.last().unwrap().1, "0.2.0");
}

#[tokio::test]
async fn commit_replaces_a_live_plugin_with_an_older_version() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();

    let rows = rig.store.plugins().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].version, "0.1.0");
    assert_eq!(rows[0].previous_version.as_deref(), Some("0.2.0"));
    assert_eq!(inst.replacing(&id()), Some(Version::new(0, 1, 0)));
    assert!(rig.version_dir().is_dir());
    assert!(!version_dir_of(&rig, "0.2.0").exists());
}

#[tokio::test]
async fn replace_keeps_storage_secrets_and_settings_entry() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    rig.set_kv().await;
    inst.set_enabled(&id(), false, Instant::now())
        .await
        .unwrap();
    let writes = rig.settings.writes.lock().unwrap().len();
    let resets = rig.settings.resets.lock().unwrap().len();

    rig.install_registry(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap();

    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    assert!(rig.secrets.removed.lock().unwrap().is_empty());
    assert_eq!(rig.settings.writes.lock().unwrap().len(), writes);
    assert_eq!(rig.settings.resets.lock().unwrap().len(), resets);
    assert!(!inst.lifecycle(&id()).unwrap().enabled);
    assert_eq!(inst.lifecycle(&id()).unwrap().state, PluginState::Disabled);
    assert_eq!(&*plugin_rows(&rig).await[0].state, "disabled");
}

#[tokio::test]
async fn failed_replace_keeps_the_old_version() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    rig.set_kv().await;
    let jobs = rig.queue.events.lock().unwrap().len();
    let old_row = rig.store.plugins().await.unwrap().remove(0);
    let old_grants = rig.store.grants("hello-plugin").await.unwrap();
    let old_grant = inst.grant(&id()).unwrap().clone();
    let unchanged = |inst: &Installer| {
        assert_eq!(inst.replacing(&id()), Some(Version::new(0, 1, 0)));
        assert_eq!(inst.grant(&id()), Some(&old_grant));
        assert_eq!(
            inst.installed().get(&id()).unwrap().version,
            Version::new(0, 1, 0)
        );
        assert!(inst.installed().is_registered(&id()));
        assert!(rig.version_dir().is_dir());
        assert_eq!(entries(&rig.plugins), ["hello-plugin"]);
        // The recovery note may stay when the restore itself failed.
        let versions: Vec<String> = entries(&rig.plugins.join("hello-plugin"))
            .into_iter()
            .filter(|n| !n.starts_with('.'))
            .collect();
        assert_eq!(versions, ["0.1.0"]);
    };

    // A leftover folder at the destination.
    fs::create_dir_all(version_dir_of(&rig, "0.2.0")).unwrap();
    let err = rig
        .install_registry(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap_err();
    assert!(matches!(err, InstallError::FolderExists(_)), "{err:?}");
    fs::remove_dir(version_dir_of(&rig, "0.2.0")).unwrap();
    unchanged(&inst);
    assert_eq!(
        rig.store.plugins().await.unwrap(),
        std::slice::from_ref(&old_row)
    );

    // The grant write fails after the folder moved and the row says 0.2.0.
    for method in ["set_grants"] {
        rig.store.set(method, Fault::Fail);
        let err = rig
            .install_registry(&mut inst, &manifest_at("0.2.0"))
            .await
            .unwrap_err();
        rig.store.clear();
        assert!(matches!(err, InstallError::Store(_)), "{method}: {err:?}");
        unchanged(&inst);
        assert_eq!(rig.store.grants("hello-plugin").await.unwrap(), old_grants);
        assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    }
    assert_eq!(
        rig.queue.events.lock().unwrap().len(),
        jobs,
        "no precompile job for a failed replace"
    );
    // The store was down for the restore too: the row stays `verified` with
    // its note, and the next start puts the old version back.
    assert_old_version_back(&rig, &old_row, &old_grants, &old_grant).await;
}

#[tokio::test]
async fn same_version_is_still_already_installed() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    assert_eq!(inst.replacing(&id()), Some(Version::new(0, 1, 0)));
    let err = rig.install_registry(&mut inst, MANIFEST).await.unwrap_err();
    assert!(
        matches!(err, InstallError::AlreadyInstalled { .. }),
        "{err:?}"
    );
    assert!(rig.version_dir().is_dir());
}

#[tokio::test]
async fn replace_from_a_file_over_registry_is_refused() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    let bytes = package(MANIFEST);
    let staged = inst
        .stage_from_bytes(&bytes, Sha256::digest(&bytes).into())
        .unwrap();
    let consent = inst.consent_request(&staged).await.unwrap();
    inst.commit(staged, consent.grant).await.unwrap();

    let err = rig
        .install_manifest(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, InstallError::AlreadyInstalled { .. }),
        "{err:?}"
    );
    let rows = rig.store.plugins().await.unwrap();
    assert_eq!(&*rows[0].version, "0.1.0");
    assert_eq!(entries(&rig.plugins.join("hello-plugin")), ["0.1.0"]);
}

/// Installs 0.1.0, then starts a replace by 0.2.0 whose process dies where
/// `rig.store` is told to. Returns the old row, grants and accepted grant.
async fn crashed_replace(
    rig: &Rig,
    method: &'static str,
    pass: usize,
) -> (PluginRow, Vec<GrantRow>, Grant) {
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    rig.set_kv().await;
    let old_row = plugin_rows(rig).await.remove(0);
    let old_grants = rig.store.grants("hello-plugin").await.unwrap();
    let old_grant = inst.grant(&id()).unwrap().clone();
    let staged = rig.stage_registry(&inst, &manifest_at("0.2.0"));
    let grant = inst.consent_request(&staged).await.unwrap().grant;
    rig.store.set_after(method, pass, Fault::Panic);
    crash(async move {
        let _ = inst.commit(staged, grant).await;
    })
    .await;
    rig.store.clear();
    (old_row, old_grants, old_grant)
}

async fn assert_old_version_back(
    rig: &Rig,
    old_row: &PluginRow,
    old_grants: &[GrantRow],
    old_grant: &Grant,
) {
    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(
        matches!(
            out.as_slice(),
            [LoadOutcome::Loaded(_, PluginState::Installed)]
        ),
        "{out:?}"
    );
    assert_eq!(plugin_rows(rig).await, std::slice::from_ref(old_row));
    assert_eq!(rig.store.grants("hello-plugin").await.unwrap(), old_grants);
    assert_eq!(fresh.grant(&id()), Some(old_grant));
    assert_eq!(
        fresh.installed().get(&id()).unwrap().version,
        Version::new(0, 1, 0)
    );
    assert_eq!(entries(&rig.plugins), ["hello-plugin"]);
    assert_eq!(entries(&rig.plugins.join("hello-plugin")), ["0.1.0"]);
    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    assert!(rig.secrets.removed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn crash_after_row_before_folder_move_restores_old_on_load() {
    let rig = Rig::new();
    // Dies at the grant write: the `verified` row is written, the folder moved.
    let (old_row, old_grants, old_grant) = crashed_replace(&rig, "set_grants", 0).await;
    let rows = plugin_rows(&rig).await;
    assert_eq!(&*rows[0].state, client_plugin_host::install::INSTALLING_ROW);
    assert_eq!(rows[0].previous_version.as_deref(), Some("0.1.0"));
    // The state of a process that died before the rename: no new folder.
    fs::remove_dir_all(version_dir_of(&rig, "0.2.0")).unwrap();
    assert_old_version_back(&rig, &old_row, &old_grants, &old_grant).await;
}

#[tokio::test]
async fn crash_after_set_grants_restores_old_version_and_grants_on_load() {
    let rig = Rig::new();
    // `verified` row, then the grant write goes through; dies on the final row.
    let (old_row, old_grants, old_grant) = crashed_replace(&rig, "upsert_plugin", 1).await;
    assert_ne!(rig.store.grants("hello-plugin").await.unwrap(), old_grants);
    assert!(version_dir_of(&rig, "0.2.0").is_dir());
    assert_old_version_back(&rig, &old_row, &old_grants, &old_grant).await;
}

#[tokio::test]
async fn crash_with_a_lost_note_loads_the_old_version_as_broken() {
    let rig = Rig::new();
    crashed_replace(&rig, "upsert_plugin", 1).await;
    fs::remove_file(rig.plugins.join("hello-plugin/.replacing.json")).unwrap();
    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(
        matches!(out.as_slice(), [LoadOutcome::ChangedOnDisk(_)]),
        "{out:?}"
    );
    assert!(rig.version_dir().is_dir());
    assert!(!version_dir_of(&rig, "0.2.0").exists());
    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
    // It can be installed over.
    rig.install_registry(&mut fresh, &manifest_at("0.3.0"))
        .await
        .unwrap();
}

#[tokio::test]
async fn file_over_live_file_plugin_is_still_already_installed() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install(&mut inst).await;
    let other = manifest_at("0.2.0").replace("authors = [\"Ada\"]", "authors = [\"Mallory\"]");
    let err = rig.install_manifest(&mut inst, &other).await.unwrap_err();
    assert!(
        matches!(err, InstallError::AlreadyInstalled { .. }),
        "{err:?}"
    );
    assert_eq!(inst.replacing(&id()), Some(Version::new(0, 1, 0)));
    assert!(rig.version_dir().is_dir());
    assert_eq!(entries(&rig.plugins.join("hello-plugin")), ["0.1.0"]);
}

#[tokio::test]
async fn failed_replace_with_failed_restore_keeps_note_and_recovers_on_load() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    rig.set_kv().await;
    let old_row = plugin_rows(&rig).await.remove(0);
    let old_grants = rig.store.grants("hello-plugin").await.unwrap();
    let old_grant = inst.grant(&id()).unwrap().clone();
    // The final row write fails, and so does the restore of the old row.
    rig.store.set_after("upsert_plugin", 1, Fault::Fail);
    let err = rig
        .install_registry(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap_err();
    rig.store.clear();
    assert!(matches!(err, InstallError::Store(_)), "{err:?}");
    assert!(rig.plugins.join("hello-plugin/.replacing.json").is_file());
    assert_ne!(plugin_rows(&rig).await, std::slice::from_ref(&old_row));
    assert_old_version_back(&rig, &old_row, &old_grants, &old_grant).await;
}

#[tokio::test]
async fn stray_old_version_folder_is_swept_on_load_and_downgrade_works() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    rig.install_registry(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap();
    // What a crash after the final row write, or a failed delete, leaves.
    fs::create_dir_all(rig.version_dir()).unwrap();
    fs::write(rig.version_dir().join("plugin.toml"), "x").unwrap();

    let mut fresh = rig.installer();
    fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert_eq!(entries(&rig.plugins.join("hello-plugin")), ["0.2.0"]);
    assert!(
        rig.queue
            .forgotten
            .lock()
            .unwrap()
            .iter()
            .any(|(i, v)| i == "hello-plugin" && v == "0.1.0")
    );
    rig.install_registry(&mut fresh, MANIFEST).await.unwrap();
    assert_eq!(entries(&rig.plugins.join("hello-plugin")), ["0.1.0"]);
}

#[tokio::test]
async fn tampered_note_loads_old_version_as_broken() {
    let rig = Rig::new();
    crashed_replace(&rig, "upsert_plugin", 1).await;
    let note = rig.plugins.join("hello-plugin/.replacing.json");
    let text = fs::read_to_string(&note).unwrap();
    assert!(text.contains("api.example.com"));
    fs::write(&note, text.replace("api.example.com", "evil.example.com")).unwrap();
    let mut fresh = rig.installer();
    let out = fresh
        .load(&Default::default(), Instant::now())
        .await
        .unwrap();
    assert!(
        matches!(out.as_slice(), [LoadOutcome::ChangedOnDisk(_)]),
        "{out:?}"
    );
    assert!(fresh.grant(&id()).is_none());
    assert!(rig.version_dir().is_dir());
    assert_eq!(rig.kv().await.as_deref(), Some(&b"v"[..]));
}

#[tokio::test]
async fn failed_replace_where_only_grant_restore_fails_recovers_old_grants_on_load() {
    let rig = Rig::new();
    let mut inst = rig.installer();
    rig.install_registry(&mut inst, MANIFEST).await.unwrap();
    let old_row = plugin_rows(&rig).await.remove(0);
    let old_grants = rig.store.grants("hello-plugin").await.unwrap();
    let old_grant = inst.grant(&id()).unwrap().clone();
    rig.set_kv().await;
    // The new grants are written, the final row write fails, the restore of
    // the row would work but the restore of the grants fails.
    rig.store.set_after("upsert_plugin", 1, Fault::Fail);
    *rig.store.extra.lock().unwrap() = Some(("set_grants", 1));
    let err = rig
        .install_registry(&mut inst, &manifest_at("0.2.0"))
        .await
        .unwrap_err();
    assert!(matches!(err, InstallError::Store(_)), "{err:?}");
    // The store is healthy again, but this session still has the note.
    rig.store.clear();
    let again = rig
        .install_registry(&mut inst, &manifest_at("0.3.0"))
        .await
        .unwrap_err();
    assert!(matches!(again, InstallError::Io(_)), "{again:?}");
    assert_ne!(rig.store.grants("hello-plugin").await.unwrap(), old_grants);
    assert_old_version_back(&rig, &old_row, &old_grants, &old_grant).await;
}
