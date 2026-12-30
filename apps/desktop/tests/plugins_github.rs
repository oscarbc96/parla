//! The GitHub plugin end to end: the real packaged guest, a scripted
//! `gh` executable and a scripted UI sink. No network and no real GitHub CLI
//! is used. The package is packed from `target/plugins/github.wasm` and
//! listed in a plugin index signed with a test key, the way the app finds a
//! released plugin.
//!
//! The tests skip with a note when the guest is not built (run
//! `mise run client-plugins:build`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use client_plugin_host::backend::{ApiError, HttpRequest, HttpResponse, UiReply, UiRequest};
use futures::future::BoxFuture;
use parla::plugins::backend::Transport;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::official;

use crate::support::plugin_index::{WithIndex, signed_index};
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::{OpenUrlHosts, ScopedUi, UiSink};
use settings::{ConfigPaths, SettingsStore};
use sha2::{Digest, Sha256};
use store::{AppStore as _, MemoryAppStore};
use tokio::runtime::Runtime;

const ID: &str = "github";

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

/// The package packed from the built guest and the catalog's plugin folder.
fn packaged() -> Option<Vec<u8>> {
    let wasm = repo_root().join("target/plugins/github.wasm");
    if !wasm.is_file() {
        eprintln!("skipped: github.wasm is missing; run `mise run client-plugins:build`");
        return None;
    }
    client_plugin_host::package::pack_source(&repo_root().join("plugins/client").join(ID), &wasm)
        .map_err(|e| eprintln!("skipped: cannot pack {ID}: {e}"))
        .ok()
}

fn fixture_path(name: &str) -> PathBuf {
    repo_root()
        .join("plugins/client")
        .join(ID)
        .join("tests/fixtures")
        .join(name)
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.display())
}

/// Writes an executable script. A script another process may be running
/// (a relaunched manager rewrites its compiler while the first one still
/// runs it) is replaced by a rename, never rewritten in place: opening a
/// file for writing while the kernel execs it fails with ETXTBSY on Linux.
fn write_executable(path: &Path, body: &str) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path.file_name().unwrap().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::rename(&tmp, path).unwrap();
}

#[cfg(unix)]
#[test]
fn a_rewritten_script_is_a_new_file_not_the_running_one() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir();
    let script = dir.path().join("tool.sh");
    write_executable(&script, "#!/bin/sh\nexit 0\n");
    let first = std::fs::metadata(&script).unwrap().ino();
    write_executable(&script, "#!/bin/sh\nexit 1\n");
    let second = std::fs::metadata(&script).unwrap();
    assert_ne!(first, second.ino(), "the script was rewritten in place");
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        "#!/bin/sh\nexit 1\n"
    );
    assert_eq!(second.mode() & 0o777, 0o755);
}

/// A real executable file the host may run: it records its arguments and
/// answers with a fixture instead of calling GitHub.
fn scripted_gh(dir: &Path, fixture: &str) -> PathBuf {
    let bin = dir.join("gh");
    let log = dir.join("gh-args.log");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\ncat {}\n",
        quote(&log),
        quote(&fixture_path(fixture))
    );
    write_executable(&bin, &body);
    bin
}

struct ScriptedDownload {
    bytes: Mutex<Option<Vec<u8>>>,
}

impl Downloader for ScriptedDownload {
    fn fetch<'a>(&'a self, _url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        let answer = self
            .bytes
            .lock()
            .unwrap()
            .clone()
            .ok_or(DownloadError::Status(404));
        Box::pin(async move { answer })
    }
}

struct NoHttp;

impl Transport for NoHttp {
    fn fetch<'a>(
        &'a self,
        _plugin: &str,
        _request: HttpRequest,
        _max_body: usize,
    ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
        Box::pin(async { Err(ApiError::Offline) })
    }
}

/// Records the guest's UI calls and hands back host-assigned view ids.
#[derive(Default)]
struct RecordingUi {
    requests: Mutex<Vec<UiRequest>>,
    opened: Mutex<u32>,
    /// The plugins whose cached previews the app was told to drop.
    wrote: Mutex<Vec<String>>,
    /// The plugins the manager said stopped (panels closed, prompts declined).
    stopped: Mutex<Vec<String>>,
    /// The plugins whose instance was rebuilt for a settings change (panels
    /// closed, prompts of the old instance declined).
    reloaded: Mutex<Vec<String>>,
}

impl RecordingUi {
    fn requests(&self) -> Vec<UiRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl UiSink for RecordingUi {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        let answer = match &request {
            UiRequest::OpenPanel { .. } => {
                let mut n = self.opened.lock().unwrap();
                *n += 1;
                UiReply::View(format!("{plugin}:{n}"))
            }
            _ => UiReply::Done,
        };
        self.requests.lock().unwrap().push(request);
        Box::pin(async move { Ok(answer) })
    }

    fn wrote(&self, plugin: &str) {
        self.wrote.lock().unwrap().push(plugin.to_owned());
    }

    fn stopped(&self, plugin: &str) {
        self.stopped.lock().unwrap().push(plugin.to_owned());
    }

    fn reloaded(&self, plugin: &str) {
        self.reloaded.lock().unwrap().push(plugin.to_owned());
    }
}

/// The app's confirmation window, scripted: it records what it was asked
/// and answers from a queue (yes when the queue is empty).
#[derive(Default)]
struct ScriptedConfirmer {
    asked: Mutex<Vec<write_confirm::WriteRequest>>,
    answers: Mutex<std::collections::VecDeque<write_confirm::Confirmation>>,
}

impl write_confirm::Confirmer for ScriptedConfirmer {
    fn confirm(
        &self,
        req: write_confirm::WriteRequest,
    ) -> BoxFuture<'static, write_confirm::Confirmation> {
        self.asked.lock().unwrap().push(req);
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(write_confirm::Confirmation::Approved { remember: false });
        Box::pin(async move { answer })
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    paths: ConfigPaths,
    manager: PluginManager,
    store: Arc<MemoryAppStore>,
    ui: Arc<RecordingUi>,
    secrets: Arc<MemorySecrets>,
    package: Vec<u8>,
    confirmer: Arc<ScriptedConfirmer>,
}

/// A compiler program that serves the `.cwasm` of a wasm it already built
/// from a directory shared by every test process, and otherwise runs the
/// app's precompile child once and keeps its output. Each test has its own
/// plugin cache, and a debug build takes 10 s or more to compile the guest,
/// so without this every test paid for it and a loaded run reached its
/// timeouts. The key holds the wasm and the app binary (its length and
/// mtime), so a rebuilt engine never reuses an old file.
fn shared_compiler(dir: &Path) -> PathBuf {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_parla"));
    let meta = std::fs::metadata(&exe).expect("the app binary");
    let stamp = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let shared = repo_root().join("target/plugins/test-cwasm");
    std::fs::create_dir_all(&shared).expect("shared cwasm dir");
    std::fs::create_dir_all(dir).unwrap();
    let script = dir.join("precompile.sh");
    // $1 is the subcommand, $2 the wasm, $3 the output.
    let body = format!(
        r#"#!/bin/sh
key="$(cksum < "$2" | tr ' ' -)-{len}-{stamp}"
hit={shared}/"$key".cwasm
# One process compiles; the others wait for its file instead of loading
# the machine with the same compile.
until [ -f "$hit" ]; do
  if mkdir "$hit.lock" 2>/dev/null; then
    {exe} "$@" || {{ rmdir "$hit.lock"; exit 1; }}
    cp "$3" "$hit.$$" && mv "$hit.$$" "$hit"
    rmdir "$hit.lock"
  elif [ -n "$(find "$hit.lock" -maxdepth 0 -mmin +2 2>/dev/null)" ]; then
    rmdir "$hit.lock"
  else
    sleep 0.2
  fi
done
cp "$hit" "$3"
"#,
        len = meta.len(),
        shared = quote(&shared),
        exe = quote(&exe),
    );
    write_executable(&script, &body);
    script
}

fn build_manager(
    paths: &ConfigPaths,
    store: &Arc<MemoryAppStore>,
    ui: &Arc<RecordingUi>,
    secrets: &Arc<MemorySecrets>,
    package: &[u8],
    confirmer: Option<&Arc<ScriptedConfirmer>>,
) -> PluginManager {
    build_manager_with(
        paths,
        store,
        ui,
        secrets,
        secrets.clone(),
        package,
        confirmer,
    )
}

fn build_manager_with(
    paths: &ConfigPaths,
    store: &Arc<MemoryAppStore>,
    ui: &Arc<RecordingUi>,
    secrets: &Arc<MemorySecrets>,
    remover: Arc<dyn client_plugin_host::install::PluginSecrets>,
    package: &[u8],
    confirmer: Option<&Arc<ScriptedConfirmer>>,
) -> PluginManager {
    let index = signed_index(&[(ID, package)]);
    let mut config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(store.clone())
        .with_compiler_program(shared_compiler(&paths.root))
        .with_index_keys(vec![index.key.clone()])
        .with_downloader(WithIndex::new(
            index,
            Arc::new(ScriptedDownload {
                bytes: Mutex::new(Some(package.to_vec())),
            }),
        ))
        .with_ui(ui.clone());
    if let Some(confirmer) = confirmer {
        config = config.with_confirmer(confirmer.clone());
    }
    PluginManager::with_parts(config, secrets.clone(), remover, Arc::new(NoHttp))
}

impl Harness {
    fn new(package: Vec<u8>, gh: &Path) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        std::fs::create_dir_all(&paths.root).unwrap();
        // The resolver reads the user's override straight from this file.
        let settings = serde_json::json!({
            "plugins": { ID: { "exec": { "gh": gh.to_string_lossy() } } }
        });
        std::fs::write(&paths.settings, settings.to_string()).unwrap();
        let secrets = Arc::new(MemorySecrets::new());
        let store = Arc::new(MemoryAppStore::default());
        let ui = Arc::new(RecordingUi::default());
        let confirmer = Arc::new(ScriptedConfirmer::default());
        let manager = build_manager(&paths, &store, &ui, &secrets, &package, Some(&confirmer));
        Self {
            _dir: dir,
            paths,
            manager,
            store,
            ui,
            secrets,
            package,
            confirmer,
        }
    }

    /// A manager as a new launch of the app makes it: over the same files,
    /// with nothing loaded yet.
    fn relaunched(&self) -> PluginManager {
        build_manager(
            &self.paths,
            &self.store,
            &self.ui,
            &self.secrets,
            &self.package,
            Some(&self.confirmer),
        )
    }

    fn settings(&self) -> settings::Settings {
        SettingsStore::load(self.paths.clone()).current().clone()
    }

    fn plugins(&self) -> settings::PluginsSettings {
        self.settings().plugins
    }

    fn check_package(&self) {
        runtime().block_on(self.manager.refresh_index());
        let meta = self
            .manager
            .package(ID, &settings::PluginsSettings::default())
            .expect("the index lists the plugin");
        let digest: [u8; 32] = Sha256::digest(&self.package).into();
        assert_eq!(digest, meta.sha256);
        assert_eq!(meta.version, official::manifest(ID).unwrap().version);
    }
}

#[test]
fn open_url_only_reaches_the_plugin_manifest_hosts() {
    let inner = Arc::new(RecordingUi::default());
    let ui = ScopedUi::new(
        inner.clone(),
        OpenUrlHosts::from_manifest(&official::manifest(ID).expect("catalog manifest")),
    );
    let call = |url: &str| {
        runtime().block_on(ui.call(
            ID,
            UiRequest::OpenUrl {
                url: url.to_owned(),
            },
        ))
    };

    for url in [
        "https://github.com/northwind/parla/pull/385",
        "https://GIST.github.com/abc",
    ] {
        assert_eq!(call(url).unwrap(), UiReply::Done, "{url}");
    }
    for (url, host) in [
        ("https://example.org/", "example.org"),
        (
            "https://github.com.evil.example/",
            "github.com.evil.example",
        ),
        ("https://github.com@evil.example/", "evil.example"),
        ("https://github.com:8443/", "github.com"),
        ("http://github.com/", "github.com"),
    ] {
        assert_eq!(
            call(url).unwrap_err(),
            ApiError::Denied(host.into()),
            "{url}"
        );
    }
    // A network grant is an allowed host too, matched exactly.
    let giphy = official::manifest("giphy").expect("catalog manifest");
    assert!(
        OpenUrlHosts::from_manifest(&giphy)
            .check("https://api.giphy.com/x")
            .is_ok()
    );

    let opened: Vec<String> = inner
        .requests()
        .into_iter()
        .filter_map(|request| match request {
            UiRequest::OpenUrl { url } => Some(url),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        [
            "https://github.com/northwind/parla/pull/385",
            "https://GIST.github.com/abc"
        ]
    );
}

#[test]
fn packaged_catalog_entry_matches_the_release_file() {
    let package = match packaged() {
        Some(p) => p,
        None => {
            eprintln!("skipped: build or package first");
            return;
        }
    };
    let h = Harness::new(package, &scripted_gh(temp_dir().path(), "pr-rest.json"));
    h.check_package();
}

fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// the same component and manifest under the id `github-previewer`.
fn legacy_package() -> Option<Vec<u8>> {
    let wasm = repo_root().join("target/plugins/github.wasm");
    if !wasm.is_file() {
        eprintln!("skipped: github.wasm is missing; run `mise run client-plugins:package`");
        return None;
    }
    let src = repo_root().join("plugins/client").join(ID);
    let dir = tempfile::tempdir().unwrap();
    for name in ["README.md", "LICENSE-APACHE", "LICENSE-MIT", "icon.svg"] {
        std::fs::copy(src.join(name), dir.path().join(name)).unwrap();
    }
    let manifest = std::fs::read_to_string(src.join("plugin.toml"))
        .unwrap()
        .replacen(r#"id = "github""#, r#"id = "github-previewer""#, 1);
    std::fs::write(dir.path().join("plugin.toml"), manifest).unwrap();
    Some(client_plugin_host::package::pack_source(dir.path(), &wasm).unwrap())
}

/// A component built against the plugin API before it was renamed: it
/// imports `parla:plugin/host`, which this app no longer provides.
pub fn pre_rename_component() -> Vec<u8> {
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

/// The github package as an app before the rename installed it: the same
/// manifest, with a component that targets `parla:plugin`.
fn pre_rename_package() -> Vec<u8> {
    let src = repo_root().join("plugins/client").join(ID);
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "README.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "icon.svg",
        "plugin.toml",
    ] {
        std::fs::copy(src.join(name), dir.path().join(name)).unwrap();
    }
    let wasm_dir = tempfile::tempdir().unwrap();
    let wasm = wasm_dir.path().join("github.wasm");
    std::fs::write(&wasm, pre_rename_component()).unwrap();
    client_plugin_host::package::pack_source(dir.path(), &wasm).unwrap()
}

/// An install of the official plugin built for the old plugin API is
/// reinstalled from this build's package on launch, keeping the user's
/// choices and its grant.
#[test]
fn an_official_plugin_built_for_the_old_api_is_reinstalled() {
    let Some(package) = packaged() else {
        return;
    };
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr-rest.json");
    let h = Harness::new(package, &gh);
    install_as_before(&h.paths, &h.store, &pre_rename_package(), &gh);
    let before = serde_json::json!({
        "plugins": {
            ID: {
                "enabled": false,
                "config": { "max_lines": 12 },
                "exec": { "gh": gh.to_string_lossy() }
            }
        }
    });
    std::fs::write(&h.paths.settings, before.to_string()).unwrap();
    let rt = runtime();
    let version = |h: &Harness| {
        rt.block_on(h.store.plugins())
            .unwrap()
            .into_iter()
            .find(|r| &*r.id == ID)
            .map(|r| r.version.to_string())
            .unwrap()
    };
    let wasm = |h: &Harness| {
        std::fs::read(
            h.paths
                .plugins_dir
                .join(ID)
                .join(version(h))
                .join("plugin.wasm"),
        )
        .unwrap()
    };
    let targets_old_api = |w: &[u8]| w.windows(13).any(|s| s == b"parla:plugin/");
    assert!(targets_old_api(&wasm(&h)));

    rt.block_on(h.manager.refresh(&h.plugins()));

    assert!(h.manager.installed_manifest(ID).is_some(), "reinstalled");
    assert!(h.manager.incompatible(ID).is_none());
    assert!(!targets_old_api(&wasm(&h)), "this build's component");
    assert_eq!(row_ids(&h), [ID]);
    assert!(!rt.block_on(h.store.grants(ID)).unwrap().is_empty());
    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&h.paths.settings).unwrap()).unwrap();
    assert_eq!(after["plugins"][ID]["enabled"], false, "{after}");
    assert_eq!(after["plugins"][ID]["config"]["max_lines"], 12);
    assert_eq!(
        after["plugins"][ID]["exec"]["gh"],
        gh.to_string_lossy().as_ref()
    );
    assert!(h.manager.renderers(&h.plugins()).is_empty(), "it stays off");

    // A new launch loads it as it is.
    let again = h.relaunched();
    rt.block_on(again.refresh(&h.plugins()));
    assert!(again.installed_manifest(ID).is_some());
    assert!(again.incompatible(ID).is_none());
}

struct NoSecrets;

impl client_plugin_host::install::PluginSecrets for NoSecrets {
    fn remove_all(&self, _id: &client_plugin_host::manifest::PluginId) -> Result<(), String> {
        Ok(())
    }
}

struct NoPrecompile;

impl client_plugin_host::install::PrecompileQueue for NoPrecompile {
    fn queue(&self, _id: &client_plugin_host::manifest::PluginId, _version: &str, _wasm: PathBuf) {}
    fn forget(&self, _id: &client_plugin_host::manifest::PluginId, _version: &str) {}
    fn with_packages_closed(
        &self,
        f: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        f()
    }
}

/// Installs `package` as an earlier app did, under its own id, with `gh`.
pub fn install_as_before(
    paths: &ConfigPaths,
    store: &Arc<MemoryAppStore>,
    package: &[u8],
    gh: &Path,
) {
    use client_plugin_host::install::{Installer, InstallerConfig, NoBlocklist, SettingsFile};
    let gh = gh.to_path_buf();
    let mut installer = Installer::new(InstallerConfig {
        plugins_dir: paths.plugins_dir.clone(),
        app_version: semver::Version::new(0, 0, 7),
        store: store.clone(),
        settings: Arc::new(SettingsFile(paths.settings.clone())),
        secrets: Arc::new(NoSecrets),
        precompile: Arc::new(NoPrecompile),
        blocklist: Arc::new(NoBlocklist),
        resolve_exec: Box::new(move |_| Some(gh.clone())),
    });
    std::fs::create_dir_all(&paths.plugins_dir).unwrap();
    let sha: [u8; 32] = Sha256::digest(package).into();
    let staged = installer.stage_from_bytes(package, sha).unwrap();
    let consent = runtime()
        .block_on(installer.consent_request(&staged))
        .unwrap();
    runtime()
        .block_on(installer.commit(staged, consent.grant))
        .unwrap();
}

#[test]
fn an_install_under_the_old_id_carries_over_to_github() {
    const OLD: &str = "github-previewer";
    let Some(package) = packaged() else {
        return;
    };
    let Some(legacy) = legacy_package() else {
        return;
    };
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr-rest.json");
    let h = Harness::new(package, &gh);
    install_as_before(&h.paths, &h.store, &legacy, &gh);
    // The user's choices under the old id: switched off, a setting changed
    // and their own gh.
    let before = serde_json::json!({
        "plugins": {
            OLD: {
                "enabled": false,
                "config": { "max_lines": 12 },
                "exec": { "gh": gh.to_string_lossy() }
            }
        }
    });
    std::fs::write(&h.paths.settings, before.to_string()).unwrap();
    let rt = runtime();
    assert!(
        rt.block_on(h.store.plugins())
            .unwrap()
            .iter()
            .any(|r| &*r.id == OLD)
    );

    rt.block_on(h.manager.refresh(&h.plugins()));

    let rows = rt.block_on(h.store.plugins()).unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| &*r.id).collect();
    assert_eq!(ids, [ID], "the old row is gone, the new one installed");
    assert!(h.manager.installed_manifest(ID).is_some());
    assert!(h.manager.installed_manifest(OLD).is_none());
    assert!(!h.paths.plugins_dir.join(OLD).exists());
    assert!(rt.block_on(h.store.grants(OLD)).unwrap().is_empty());
    let grant = rt.block_on(h.store.grants(ID)).unwrap();
    assert!(!grant.is_empty(), "the new install has its grant");

    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&h.paths.settings).unwrap()).unwrap();
    assert_eq!(after["plugins"][ID]["enabled"], false);
    assert_eq!(after["plugins"][ID]["config"]["max_lines"], 12);
    assert_eq!(
        after["plugins"][ID]["exec"]["gh"],
        gh.to_string_lossy().as_ref()
    );
    assert!(after["plugins"].get(OLD).is_none(), "{after}");
    let plugins = h.plugins();
    assert!(
        h.manager.renderers(&plugins).is_empty(),
        "it stays off as it was"
    );

    // A new launch finds it as it left it and migrates nothing again.
    let again = h.relaunched();
    rt.block_on(again.refresh(&plugins));
    assert!(again.installed_manifest(ID).is_some());
    let ids: Vec<String> = rt
        .block_on(h.store.plugins())
        .unwrap()
        .iter()
        .map(|r| r.id.to_string())
        .collect();
    assert_eq!(ids, [ID]);
}

const OLD_ID: &str = "github-previewer";

/// Both packages installed, as a migration that stopped after the new
/// install committed leaves them, or as a user who installed `github` by hand.
fn both_installed(settings: serde_json::Value) -> Option<(Harness, PathBuf, tempfile::TempDir)> {
    let package = packaged()?;
    let legacy = legacy_package()?;
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr-rest.json");
    let h = Harness::new(package.clone(), &gh);
    install_as_before(&h.paths, &h.store, &legacy, &gh);
    install_as_before(&h.paths, &h.store, &package, &gh);
    let mut settings = settings;
    for id in [OLD_ID, ID] {
        if let Some(entry) = settings["plugins"].get_mut(id) {
            entry["exec"] = serde_json::json!({ "gh": gh.to_string_lossy() });
        }
    }
    std::fs::write(&h.paths.settings, settings.to_string()).unwrap();
    Some((h, gh, dir))
}

fn row_ids(h: &Harness) -> Vec<String> {
    runtime()
        .block_on(h.store.plugins())
        .unwrap()
        .iter()
        .map(|r| r.id.to_string())
        .collect()
}

fn settings_json(h: &Harness) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(&h.paths.settings).unwrap()).unwrap()
}

#[test]
fn a_left_over_old_id_goes_and_its_settings_fill_a_default_new_entry() {
    let Some((h, _gh, _dir)) = both_installed(serde_json::json!({
        "plugins": { OLD_ID: { "enabled": false, "config": { "max_lines": 12 } } }
    })) else {
        return;
    };
    assert_eq!(row_ids(&h), [ID, OLD_ID]);

    runtime().block_on(h.manager.refresh(&h.plugins()));

    assert_eq!(row_ids(&h), [ID], "the old row is gone");
    assert!(h.manager.installed_manifest(OLD_ID).is_none());
    assert!(!h.paths.plugins_dir.join(OLD_ID).exists());
    let after = settings_json(&h);
    assert!(after["plugins"].get(OLD_ID).is_none(), "{after}");
    assert_eq!(after["plugins"][ID]["config"]["max_lines"], 12, "{after}");
    assert_eq!(after["plugins"][ID]["enabled"], false, "{after}");
}

#[test]
fn a_left_over_old_id_goes_and_the_new_entry_keeps_its_own_settings() {
    let Some((h, _gh, _dir)) = both_installed(serde_json::json!({
        "plugins": {
            OLD_ID: { "config": { "max_lines": 12 } },
            ID: { "config": { "max_lines": 30 } }
        }
    })) else {
        return;
    };

    runtime().block_on(h.manager.refresh(&h.plugins()));

    assert_eq!(row_ids(&h), [ID]);
    let after = settings_json(&h);
    assert!(after["plugins"].get(OLD_ID).is_none(), "{after}");
    assert_eq!(after["plugins"][ID]["config"]["max_lines"], 30, "{after}");
}

/// Fails to clear the keychain of one plugin id.
struct FailingRemover(Arc<MemorySecrets>, &'static str);

impl client_plugin_host::install::PluginSecrets for FailingRemover {
    fn remove_all(&self, id: &client_plugin_host::manifest::PluginId) -> Result<(), String> {
        if id.as_str() == self.1 {
            return Err("keychain locked".to_owned());
        }
        client_plugin_host::install::PluginSecrets::remove_all(&*self.0, id)
    }
}

#[test]
fn a_keychain_error_for_the_old_id_does_not_stop_the_move() {
    let Some((h, _gh, _dir)) = both_installed(serde_json::json!({
        "plugins": { OLD_ID: { "config": { "max_lines": 12 } } }
    })) else {
        return;
    };
    let manager = build_manager_with(
        &h.paths,
        &h.store,
        &h.ui,
        &h.secrets,
        Arc::new(FailingRemover(h.secrets.clone(), OLD_ID)),
        &h.package,
        Some(&h.confirmer),
    );

    runtime().block_on(manager.refresh(&h.plugins()));

    assert_eq!(row_ids(&h), [ID]);
    let after = settings_json(&h);
    assert!(after["plugins"].get(OLD_ID).is_none(), "{after}");
    assert_eq!(after["plugins"][ID]["config"]["max_lines"], 12, "{after}");
}

#[test]
fn a_quarantined_old_install_is_left_as_is() {
    let Some(package) = packaged() else {
        return;
    };
    let Some(legacy) = legacy_package() else {
        return;
    };
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr-rest.json");
    let h = Harness::new(package, &gh);
    install_as_before(&h.paths, &h.store, &legacy, &gh);
    let rt = runtime();
    let mut row = rt
        .block_on(h.store.plugins())
        .unwrap()
        .into_iter()
        .find(|r| &*r.id == OLD_ID)
        .unwrap();
    row.state = "quarantined".into();
    rt.block_on(h.store.upsert_plugin(row)).unwrap();
    let before = serde_json::json!({
        "plugins": { OLD_ID: { "config": { "max_lines": 12 }, "exec": { "gh": gh.to_string_lossy() } } }
    });
    std::fs::write(&h.paths.settings, before.to_string()).unwrap();

    rt.block_on(h.manager.refresh(&h.plugins()));

    assert_eq!(row_ids(&h), [OLD_ID], "nothing is installed or removed");
    assert!(h.manager.installed_manifest(ID).is_none());
    assert_eq!(settings_json(&h), before);
}

/// A pin that no longer resolves is dropped when an install under the old id
/// moves to the new one, and the move says so.
#[test]
fn a_move_from_the_old_id_drops_a_pin_that_no_longer_resolves() {
    let (Some(package), Some(legacy)) = (packaged(), legacy_package()) else {
        return;
    };
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr-rest.json");
    let h = Harness::new(package, &gh);
    install_as_before(&h.paths, &h.store, &legacy, &gh);
    let before = serde_json::json!({
        "plugins": {
            OLD_ID: { "pin": "0.0.1", "exec": { "gh": gh.to_string_lossy() } }
        }
    });
    std::fs::write(&h.paths.settings, before.to_string()).unwrap();

    runtime().block_on(h.manager.refresh(&h.plugins()));

    assert!(h.manager.installed_manifest(ID).is_some());
    assert!(settings_json(&h)["plugins"][ID].get("pin").is_none());
    let notices = h.manager.take_pin_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(
        (notices[0].id.as_str(), notices[0].pinned.as_str()),
        (ID, "0.0.1")
    );
}
