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
const PR_URL: &str = "https://github.com/northwind/parla/pull/385";
const VIEW: &str = "github:test";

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

fn args_log(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("gh-args.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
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
    fn stopped(&self) -> Vec<String> {
        self.stopped.lock().unwrap().clone()
    }

    fn reloaded(&self) -> Vec<String> {
        self.reloaded.lock().unwrap().clone()
    }

    fn requests(&self) -> Vec<UiRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn wrote(&self) -> Vec<String> {
        self.wrote.lock().unwrap().clone()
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

impl ScriptedConfirmer {
    fn asked(&self) -> Vec<write_confirm::WriteRequest> {
        self.asked.lock().unwrap().clone()
    }

    fn answer_next(&self, answer: write_confirm::Confirmation) {
        self.answers.lock().unwrap().push_back(answer);
    }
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

    /// The same app with nobody to confirm a write (no confirmation window).
    fn without_confirmer(&self) -> PluginManager {
        build_manager(
            &self.paths,
            &self.store,
            &self.ui,
            &self.secrets,
            &self.package,
            None,
        )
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

    fn install(&self) {
        runtime().block_on(self.manager.install(ID)).unwrap();
    }

    /// Installing writes the `enabled` setting back; keep the test's exec
    /// override through that write so the host never resolves the real gh.
    fn set_exec(&self, gh: &Path) {
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&self.paths.settings).unwrap()).unwrap();
        value["plugins"][ID]["exec"]["gh"] =
            serde_json::Value::String(gh.to_string_lossy().into_owned());
        std::fs::write(&self.paths.settings, value.to_string()).unwrap();
    }

    fn check_package(&self) {
        runtime().block_on(self.manager.refresh_index());
        let meta = self
            .manager
            .package(ID)
            .expect("the index lists the plugin");
        let digest: [u8; 32] = Sha256::digest(&self.package).into();
        assert_eq!(digest, meta.sha256);
        assert_eq!(meta.version, official::manifest(ID).unwrap().version);
    }
}

macro_rules! needs_package {
    () => {
        let Some(package) = packaged() else {
            return;
        };
        let _ = package;
    };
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
    let h = Harness::new(package, &scripted_gh(temp_dir().path(), "pr.json"));
    h.check_package();
}

fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn install_grants_the_resolved_exec_path() {
    needs_package!();
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &gh);
    h.install();
    h.set_exec(&gh);
    let plugins = h.plugins();
    assert!(plugins.entry(ID).is_some_and(|e| e.enabled));
    runtime().block_on(async {
        let rows = h.store.grants(ID).await.unwrap();
        let text = format!("{rows:?}");
        assert!(
            text.contains(gh.to_string_lossy().as_ref()),
            "the grant holds the resolved gh path: {text}"
        );
    });
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn renderer_runs_the_scripted_gh_under_the_granted_shapes() {
    needs_package!();
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &gh);
    h.install();
    h.set_exec(&gh);
    let plugins = h.plugins();
    let rendered = runtime()
        .block_on(h.manager.render(
            &plugins,
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap_or_else(|e| panic!("render: {e}"));
    assert!(rendered.cache_seconds >= 30);
    assert!(
        rendered
            .tree
            .nodes
            .iter()
            .any(|n| client_plugin_view::kind_name(&n.kind) == "button"),
        "the card has an action: {:?}",
        rendered.tree
    );
    let args = args_log(dir.path());
    assert_eq!(
        args,
        [
            "pr",
            "view",
            "385",
            "-R",
            "northwind/parla",
            "--json",
            "number,title,state,isDraft,author,baseRefName,headRefName,commits,additions,deletions,changedFiles,labels,reviewDecision,statusCheckRollup,url",
        ]
        .map(str::to_owned),
        "one read-only gh call in a granted shape"
    );
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_view_event_opens_a_panel_through_the_ui_sink() {
    needs_package!();
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &gh);
    h.install();
    h.set_exec(&gh);
    let plugins = h.plugins();
    runtime()
        .block_on(h.manager.render(
            &plugins,
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    runtime()
        .block_on(h.manager.view_event(
            &plugins,
            VIEW,
            client_plugin_view::ViewEvent::Click("open-panel|northwind/parla|385".to_owned()),
        ))
        .unwrap();
    let calls = h.ui.requests();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(matches!(calls[0], UiRequest::OpenPanel { .. }));
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn moving_the_grant_updates_the_exec_path_and_the_child_path() {
    needs_package!();
    let dir = temp_dir();
    let first = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &first);
    h.install();
    h.set_exec(&first);
    assert!(
        !runtime()
            .block_on(
                h.manager
                    .regrant_exec(ID, "gh", &h.plugins(), 1_700_000_000_000)
            )
            .unwrap()
    );

    let moved = dir.path().join("moved-gh");
    let body = format!(
        "#!/bin/sh\ncat {}\n",
        quote(&fixture_path("pr-merged.json"))
    );
    write_executable(&moved, &body);
    h.set_exec(&moved);

    assert!(
        runtime()
            .block_on(
                h.manager
                    .regrant_exec(ID, "gh", &h.plugins(), 1_700_000_000_000)
            )
            .unwrap()
    );
    runtime().block_on(async {
        let rows = h.store.grants(ID).await.unwrap();
        let text = format!("{rows:?}");
        assert!(
            text.contains(moved.to_string_lossy().as_ref()),
            "the grant follows the moved file: {text}"
        );
    });
    let rendered = runtime()
        .block_on(h.manager.render(
            &h.plugins(),
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    assert!(!rendered.tree.nodes.is_empty());
}

/// A regrant that moves the grant stops the plugin (its panels and prompts
/// belong to the old grant); one that changes nothing does not.
#[test]
fn a_moved_grant_stops_the_plugin_once() {
    needs_package!();
    let dir = temp_dir();
    let first = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &first);
    h.install();
    h.set_exec(&first);
    let regrant = || {
        runtime()
            .block_on(
                h.manager
                    .regrant_exec(ID, "gh", &h.plugins(), 1_700_000_000_000),
            )
            .unwrap()
    };
    assert!(!regrant());
    assert!(h.ui.stopped().is_empty(), "nothing moved, nothing stops");
    let moved = dir.path().join("moved-gh");
    std::fs::copy(&first, &moved).unwrap();
    h.set_exec(&moved);
    assert!(regrant());
    assert_eq!(h.ui.stopped(), vec![ID.to_owned()], "stopped once");
    assert!(h.ui.reloaded().is_empty());
}

/// The picker closing drops the instances as it always did: it is not a stop,
/// so no panel closes and no prompt is declined, for any loaded plugin.
#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn closing_the_picker_stops_nothing() {
    needs_package!();
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &gh);
    h.install();
    h.set_exec(&gh);
    runtime()
        .block_on(h.manager.render(
            &h.plugins(),
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    h.manager.closed();
    assert!(h.ui.stopped().is_empty(), "no panel closes, no prompt goes");
    assert!(h.ui.reloaded().is_empty());
}

/// A click that finds the instance made for older settings rebuilds it,
/// closes the panels and the old instance's prompts, and is not delivered to
/// the new instance; the next click is.
#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_settings_change_reloads_closes_panels_and_drops_the_click() {
    needs_package!();
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &gh);
    h.install();
    h.set_exec(&gh);
    let before = h.plugins();
    runtime()
        .block_on(h.manager.render(
            &before,
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&h.paths.settings).unwrap()).unwrap();
    value["plugins"][ID]["config"]["auto_expand"] = serde_json::Value::Bool(false);
    std::fs::write(&h.paths.settings, value.to_string()).unwrap();
    let after = h.plugins();
    let click =
        || client_plugin_view::ViewEvent::Click("open-panel|northwind/parla|385".to_owned());
    runtime()
        .block_on(h.manager.view_event(&after, VIEW, click()))
        .unwrap();
    assert!(h.ui.requests().is_empty(), "the click was not delivered");
    assert_eq!(h.ui.reloaded(), vec![ID.to_owned()]);
    assert!(h.ui.stopped().is_empty(), "a reload is not a stop");
    runtime()
        .block_on(h.manager.view_event(&after, VIEW, click()))
        .unwrap();
    assert!(matches!(
        h.ui.requests().as_slice(),
        [UiRequest::OpenPanel { .. }]
    ));
}

// Replies and reviews from the panel.

const SLUG: &str = "northwind/parla";
/// The one form of the Conversation tab; its buttons say what to post.
const FORM: &str = "compose-form|northwind/parla|385";
const REPLY: &str = "reply";
const APPROVE: &str = "approve";
const REQUEST: &str = "request-changes";
/// What a `*` of a read shape would refuse: only free text carries it.
const REPLY_TEXT: &str = "Looks good? See #12 and https://example.test/a/b?c=1#d (100%)";

/// A `gh` for the panel: `pr view` and `pr diff` answer with the fixtures,
/// `pr comment` and `pr review` succeed silently, or print the line in the
/// file `refuse` and exit 1 while that file exists. Every run appends one
/// record to the log, its arguments separated by the unit separator and runs
/// by the record separator, so an argument with spaces or line breaks stays
/// one argument.
fn scripted_gh_for_writes(dir: &Path) -> PathBuf {
    let bin = dir.join("gh");
    let body = format!(
        r#"#!/bin/sh
for a in "$@"; do printf '%s\037' "$a" >> {log}; done
printf '\036' >> {log}
case "$1 $2" in
  "pr view") case "$7" in *files*) cat {panel} ;; *) cat {card} ;; esac ;;
  "pr diff") cat {diff} ;;
  "pr comment"|"pr review")
    if [ -f {refuse} ]; then cat {refuse} >&2; exit 1; fi ;;
  "issue create")
    if [ -f {refuse} ]; then cat {refuse} >&2; exit 1; fi
    printf 'Creating issue in %s\n\nhttps://github.com/%s/issues/392\n' "$4" "$4" ;;
  "auth status") ;;
  *) exit 2 ;;
esac
"#,
        log = quote(&dir.join("gh-calls.log")),
        panel = quote(&fixture_path("pr-panel.json")),
        card = quote(&fixture_path("pr.json")),
        diff = quote(&fixture_path("pr.diff")),
        refuse = quote(&dir.join("refuse")),
    );
    write_executable(&bin, &body);
    bin
}

/// Every run of the scripted `gh`, as its argument list.
fn gh_calls(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("gh-calls.log"))
        .unwrap_or_default()
        .split_terminator('\u{1e}')
        .map(|run| run.split_terminator('\u{1f}').map(str::to_owned).collect())
        .collect()
}

/// The runs that post something.
fn gh_writes(dir: &Path) -> Vec<Vec<String>> {
    gh_calls(dir)
        .into_iter()
        .filter(|call| matches!(call[1].as_str(), "comment" | "review" | "create"))
        .collect()
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// Every text a tree shows.
fn tree_texts(tree: &client_plugin_view::ViewTree) -> Vec<String> {
    use client_plugin_view::NodeKind;
    let mut out = Vec::new();
    for node in &tree.nodes {
        match &node.kind {
            NodeKind::Heading(s) | NodeKind::Label(s) | NodeKind::Caption(s) => out.push(s.clone()),
            NodeKind::Text(spans) => out.push(spans.iter().map(|s| s.text.as_str()).collect()),
            NodeKind::Button(b) => out.push(b.label.clone()),
            NodeKind::Callout(c) => {
                out.extend(c.title.clone());
                out.push(c.text.clone());
            }
            _ => {}
        }
    }
    out
}

fn has_node(tree: &client_plugin_view::ViewTree, id: &str) -> bool {
    tree.nodes.iter().any(|n| n.id.as_deref() == Some(id))
}

fn toasts(ui: &RecordingUi) -> Vec<String> {
    ui.requests()
        .into_iter()
        .filter_map(|request| match request {
            UiRequest::Toast { text, kind } => {
                assert_eq!(kind, client_plugin_host::backend::ToastKind::Success);
                Some(text)
            }
            _ => None,
        })
        .collect()
}

/// The last tree the plugin drew in the reply area of the panel.
fn last_compose(ui: &RecordingUi) -> client_plugin_view::ViewTree {
    ui.requests()
        .into_iter()
        .rev()
        .find_map(|request| match request {
            UiRequest::Patch { node, tree, .. } if node == "compose" => Some(tree),
            _ => None,
        })
        .expect("the reply area was drawn again")
}

struct Panel {
    h: Harness,
    dir: tempfile::TempDir,
    view: String,
}

impl Panel {
    /// Installs the packaged plugin, renders the link and opens the panel on
    /// its Conversation tab.
    fn open() -> Option<Self> {
        let package = packaged()?;
        let dir = temp_dir();
        let gh = scripted_gh_for_writes(dir.path());
        let h = Harness::new(package, &gh);
        h.install();
        h.set_exec(&gh);
        let plugins = h.plugins();
        runtime()
            .block_on(h.manager.render(
                &plugins,
                PR_URL,
                VIEW,
                client_plugin_host::view::InvokeContext::default(),
            ))
            .unwrap_or_else(|e| panic!("render: {e}"));
        let panel = Self {
            h,
            dir,
            view: format!("{ID}:1"),
        };
        panel.event_in(
            VIEW,
            client_plugin_view::ViewEvent::Click("open-panel|northwind/parla|385".to_owned()),
        );
        let opened = panel.h.ui.requests();
        let Some(UiRequest::OpenPanel { tree, .. }) = opened.last() else {
            panic!("no panel: {opened:?}");
        };
        // The Conversation tab ends with the reply form.
        assert!(has_node(tree, FORM), "{tree:?}");
        for button in [REPLY, APPROVE, REQUEST] {
            assert!(has_node(tree, button), "{button}");
        }
        assert!(has_node(tree, "body") && has_node(tree, "compose"));
        panel.event(client_plugin_view::ViewEvent::Tab {
            node: "tab|northwind/parla|385".to_owned(),
            index: 3,
        });
        assert!(gh_writes(panel.dir.path()).is_empty());
        Some(panel)
    }

    fn event_in(&self, view: &str, event: client_plugin_view::ViewEvent) {
        runtime()
            .block_on(self.h.manager.view_event(&self.h.plugins(), view, event))
            .unwrap_or_else(|e| panic!("view event: {e}"));
    }

    fn event(&self, event: client_plugin_view::ViewEvent) {
        self.event_in(&self.view, event);
    }

    fn click(&self, node: &str) {
        self.event(client_plugin_view::ViewEvent::Click(node.to_owned()));
    }

    /// A press of `button` in the reply form with `text` in its field, as
    /// the window sends it: the field, then the pressed button.
    fn submit(&self, button: &str, text: &str) {
        self.event(client_plugin_view::ViewEvent::Submit {
            form: FORM.to_owned(),
            values: vec![
                (
                    "body".to_owned(),
                    client_plugin_view::FieldValue::Text(text.to_owned()),
                ),
                (
                    button.to_owned(),
                    client_plugin_view::FieldValue::Toggle(true),
                ),
            ],
        });
    }

    /// What the confirmation window was asked, as (command line, text).
    fn asked(&self) -> Vec<(String, Option<String>)> {
        self.h
            .confirmer
            .asked()
            .iter()
            .map(|req| {
                let write_confirm::WriteAction::RunCommand { text, .. } = &req.action else {
                    panic!("not a command: {:?}", req.action);
                };
                assert_eq!(req.requester.name(), "GitHub");
                assert!(req.requester.is_plugin());
                // Every write asks: nothing is offered to be remembered.
                assert_eq!(*req.remember_offer(), write_confirm::AllowOffer::None);
                (
                    req.action.command_line().unwrap(),
                    text.as_deref().map(str::to_owned),
                )
            })
            .collect()
    }
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn an_allowed_reply_runs_gh_pr_comment_with_the_text() {
    let Some(panel) = Panel::open() else {
        return;
    };
    assert!(panel.asked().is_empty(), "reading asks nothing");
    let before = gh_calls(panel.dir.path()).len();
    panel.submit(REPLY, REPLY_TEXT);

    // The window was asked once, before gh ran: the command without the
    // text, and the text by itself, exactly.
    assert_eq!(
        panel.asked(),
        [(
            "gh pr comment 385 -R northwind/parla --body=\u{2026}".to_owned(),
            Some(REPLY_TEXT.to_owned())
        )]
    );
    let calls = gh_calls(panel.dir.path());
    assert_eq!(
        calls[before],
        strings(&[
            "pr",
            "comment",
            "385",
            "-R",
            SLUG,
            &format!("--body={REPLY_TEXT}")
        ]),
        "the text is one argument, unchanged"
    );
    assert_eq!(gh_writes(panel.dir.path()).len(), 1);
    // Then the pull request is read again and the panel drawn with it.
    assert_eq!(calls[before + 1][..2], strings(&["pr", "view"]));
    assert_eq!(calls[before + 2][..2], strings(&["pr", "diff"]));
    assert_eq!(calls.len(), before + 3);
    assert_eq!(toasts(&panel.h.ui), ["Reply posted"]);
    let requests = panel.h.ui.requests();
    let Some(UiRequest::Update { view, tree }) = requests.last() else {
        panic!("the panel was not updated: {requests:?}");
    };
    assert_eq!(view, &panel.view);
    assert!(has_node(tree, FORM));

    // An empty reply runs nothing and asks nothing.
    panel.submit(REPLY, "  ");
    assert_eq!(gh_calls(panel.dir.path()).len(), before + 3);
    assert_eq!(panel.asked().len(), 1);
}

/// No in the window (or no answer in time): gh never runs, nothing is read
/// again, and the panel says so beside the untouched text field.
#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_declined_post_never_runs_gh() {
    use write_confirm::Confirmation;
    for (answer, button, text, command) in [
        (
            Confirmation::Declined,
            REPLY,
            REPLY_TEXT,
            "gh pr comment 385 -R northwind/parla --body=\u{2026}",
        ),
        (
            Confirmation::TimedOut,
            APPROVE,
            "",
            "gh pr review 385 -R northwind/parla --approve",
        ),
        (
            Confirmation::Declined,
            REQUEST,
            "Docs first",
            "gh pr review 385 -R northwind/parla --request-changes --body=\u{2026}",
        ),
    ] {
        let Some(panel) = Panel::open() else {
            return;
        };
        let before = gh_calls(panel.dir.path()).len();
        panel.h.confirmer.answer_next(answer);
        panel.submit(button, text);

        let wanted_text = (!text.is_empty()).then(|| text.to_owned());
        assert_eq!(panel.asked(), [(command.to_owned(), wanted_text)]);
        assert_eq!(
            gh_calls(panel.dir.path()).len(),
            before,
            "{button}: gh ran after a no"
        );
        assert!(toasts(&panel.h.ui).is_empty());
        assert!(panel.h.ui.wrote().is_empty());
        let shown = last_compose(&panel.h.ui);
        let texts = tree_texts(&shown);
        assert!(texts.contains(&"Not posted.".to_owned()), "{texts:?}");
        // The same form with the same text field: the window keeps what
        // was typed in it.
        assert!(has_node(&shown, FORM) && has_node(&shown, "body"));

        // The same press again, allowed this time, posts.
        panel.submit(button, text);
        assert_eq!(gh_writes(panel.dir.path()).len(), 1, "{button}");
        assert_eq!(panel.asked().len(), 2, "every write asks");
    }
}

/// An app with no confirmation window refuses every write.
#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn without_a_confirmer_nothing_is_posted() {
    let Some(panel) = Panel::open() else {
        return;
    };
    let manager = panel.h.without_confirmer();
    // A new manager reads the installed set on its first render.
    runtime()
        .block_on(manager.render(
            &panel.h.plugins(),
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    let before = gh_calls(panel.dir.path()).len();
    runtime()
        .block_on(manager.view_event(
            &panel.h.plugins(),
            &panel.view,
            client_plugin_view::ViewEvent::Submit {
                form: FORM.to_owned(),
                values: vec![
                    (
                        "body".to_owned(),
                        client_plugin_view::FieldValue::Text("Hello".to_owned()),
                    ),
                    (
                        REPLY.to_owned(),
                        client_plugin_view::FieldValue::Toggle(true),
                    ),
                ],
            },
        ))
        .unwrap();
    assert_eq!(gh_calls(panel.dir.path()).len(), before);
    assert!(panel.asked().is_empty());
    assert!(tree_texts(&last_compose(&panel.h.ui)).contains(&"Not posted.".to_owned()));
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_write_drops_the_cached_previews_and_a_read_does_not() {
    let Some(panel) = Panel::open() else {
        return;
    };
    // Rendering the card, opening the panel and changing tab only read.
    assert!(panel.h.ui.wrote().is_empty());
    panel.click("refresh-panel|northwind/parla|385");
    assert!(panel.h.ui.wrote().is_empty());

    // A posted reply tells the app once: it drops this plugin's previews,
    // so the card under the message is rendered again when next drawn
    // (`previews::tests::a_plugins_write_drops_its_cached_previews`).
    panel.submit(REPLY, REPLY_TEXT);
    assert_eq!(panel.h.ui.wrote(), [ID]);

    // That next render runs gh again instead of showing the old card.
    let before = gh_calls(panel.dir.path()).len();
    runtime()
        .block_on(panel.h.manager.render(
            &panel.h.plugins(),
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    let calls = gh_calls(panel.dir.path());
    assert_eq!(calls.len(), before + 1);
    assert_eq!(calls[before][..3], strings(&["pr", "view", "385"]));

    // A refused write changed nothing on GitHub: nothing is dropped.
    std::fs::write(panel.dir.path().join("refuse"), "nope\n").unwrap();
    panel.submit(REPLY, REPLY_TEXT);
    assert_eq!(panel.h.ui.wrote(), [ID]);
    // Nor does a declined one.
    panel
        .h
        .confirmer
        .answer_next(write_confirm::Confirmation::Declined);
    panel.submit(REPLY, REPLY_TEXT);
    assert_eq!(panel.h.ui.wrote(), [ID]);
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn approve_asks_in_the_window_and_runs_with_or_without_a_text() {
    let Some(panel) = Panel::open() else {
        return;
    };
    panel.submit(APPROVE, "");
    assert_eq!(
        panel.asked(),
        [(
            "gh pr review 385 -R northwind/parla --approve".to_owned(),
            None
        )]
    );
    assert_eq!(
        gh_writes(panel.dir.path()),
        [strings(&["pr", "review", "385", "-R", SLUG, "--approve"])]
    );
    assert_eq!(toasts(&panel.h.ui), ["Pull request approved"]);
    assert_eq!(panel.h.ui.wrote(), [ID]);

    panel.submit(APPROVE, "Ship it");
    assert_eq!(
        panel.asked()[1],
        (
            "gh pr review 385 -R northwind/parla --approve --body=\u{2026}".to_owned(),
            Some("Ship it".to_owned())
        )
    );
    assert_eq!(
        gh_writes(panel.dir.path())[1],
        strings(&[
            "pr",
            "review",
            "385",
            "-R",
            SLUG,
            "--approve",
            "--body=Ship it"
        ])
    );
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn request_changes_needs_a_text_and_posts_it() {
    let Some(panel) = Panel::open() else {
        return;
    };
    panel.submit(REQUEST, " ");
    assert!(gh_writes(panel.dir.path()).is_empty());
    assert!(panel.asked().is_empty(), "nothing to ask about yet");
    assert!(
        tree_texts(&last_compose(&panel.h.ui))
            .contains(&"Write what should change first.".to_owned())
    );

    panel.submit(REQUEST, REPLY_TEXT);
    assert_eq!(
        panel.asked(),
        [(
            "gh pr review 385 -R northwind/parla --request-changes --body=\u{2026}".to_owned(),
            Some(REPLY_TEXT.to_owned())
        )]
    );
    assert_eq!(
        gh_writes(panel.dir.path()),
        [strings(&[
            "pr",
            "review",
            "385",
            "-R",
            SLUG,
            "--request-changes",
            &format!("--body={REPLY_TEXT}")
        ])]
    );
    assert_eq!(toasts(&panel.h.ui), ["Changes requested"]);
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_refusal_by_gh_is_shown_in_the_panel() {
    let Some(panel) = Panel::open() else {
        return;
    };
    let reason = "failed to create review: GraphQL: Can not approve your own pull request";
    std::fs::write(panel.dir.path().join("refuse"), format!("{reason}\n")).unwrap();
    let before = gh_calls(panel.dir.path()).len();
    panel.submit(APPROVE, "Ship it");

    // The one command ran and failed; nothing was read again.
    assert_eq!(gh_calls(panel.dir.path()).len(), before + 1);
    assert_eq!(gh_writes(panel.dir.path()).len(), 1);
    assert!(toasts(&panel.h.ui).is_empty());
    assert!(panel.h.ui.wrote().is_empty());
    let shown = last_compose(&panel.h.ui);
    let texts = tree_texts(&shown);
    assert!(texts.contains(&reason.to_owned()), "{texts:?}");
    // The same form with the same text field: the host keeps what was
    // typed in it.
    assert!(has_node(&shown, FORM) && has_node(&shown, "body"));
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_write_never_runs_outside_a_user_action() {
    let Some(panel) = Panel::open() else {
        return;
    };
    // The panel's own refresh timer is no user action; rendering a link and
    // refreshing the panel never post, whatever was drawn before.
    panel.event(client_plugin_view::ViewEvent::Refresh);
    runtime()
        .block_on(panel.h.manager.render(
            &panel.h.plugins(),
            PR_URL,
            VIEW,
            client_plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    // A click that names the form or one of its buttons posts nothing.
    for id in [FORM, REPLY, APPROVE, REQUEST] {
        panel.click(id);
    }
    assert!(gh_writes(panel.dir.path()).is_empty());
    assert!(panel.asked().is_empty());
    assert!(panel.h.ui.wrote().is_empty());
}

/// A tab change draws from what the panel already holds: gh is not run.
#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn a_tab_change_runs_no_gh() {
    let Some(panel) = Panel::open() else {
        return;
    };
    let before = gh_calls(panel.dir.path()).len();
    let drawn = panel.h.ui.requests().len();
    for index in [0, 1, 2, 3] {
        panel.event(client_plugin_view::ViewEvent::Tab {
            node: "tab|northwind/parla|385".to_owned(),
            index,
        });
    }
    assert_eq!(gh_calls(panel.dir.path()).len(), before);
    assert_eq!(panel.h.ui.requests().len(), drawn);
    // Refresh still loads the pull request again.
    panel.click("refresh-panel|northwind/parla|385");
    assert_eq!(gh_calls(panel.dir.path()).len(), before + 2);
}

// The preview service on the app's executors.

/// Every message is one link: its text.
struct LinkParser;

impl domain::ContentParser for LinkParser {
    fn parse(&self, m: &domain::Message) -> domain::RichText {
        domain::RichText {
            blocks: Arc::from(vec![domain::Block::Paragraph(vec![domain::Inline::Link {
                url: m.text.clone(),
                label: None,
                style: domain::Style::default(),
            }])]),
        }
    }
}

/// Runs GPUI's executor until `done` holds. The renders answer from the
/// Tokio runtime's threads and a child process, so wait for the answer.
fn settle_until(cx: &mut gpui::TestAppContext, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        cx.run_until_parked();
        if done() {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The app has a Tokio runtime and GPUI's executor has no reactor: the
/// preview service must run the plugin on the runtime, or the first render
/// panics ("there is no reactor running"). The manager is a relaunched one,
/// so the installed set is read, the link rendered and a click delivered the
/// way the app does all three.
#[gpui::test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn the_preview_service_runs_the_plugin_on_the_tokio_runtime(cx: &mut gpui::TestAppContext) {
    use components::timeline::{LinkPreview, LinkPreviewState};
    use parla::plugins::previews::LinkPreviews;

    needs_package!();
    let dir = temp_dir();
    let gh = scripted_gh(dir.path(), "pr.json");
    let h = Harness::new(packaged().unwrap(), &gh);
    h.install();
    h.set_exec(&gh);
    let manager = h.relaunched();
    let plugins = h.plugins();

    cx.executor().allow_parking();
    cx.update(|cx| {
        parla::runtime::init_runtime(cx);
        cx.set_global(SettingsStore::load(h.paths.clone()));
        cx.set_global(manager.clone());
        LinkPreviews::install(cx);
    });
    let previews = cx.update(|cx| cx.global::<LinkPreviews>().clone());
    let message = domain::test_support::msg("C1", "1000.000001", PR_URL);
    let collect = |cx: &mut gpui::TestAppContext| -> Vec<LinkPreview> {
        cx.update(|cx| {
            previews.collect(
                &manager,
                &plugins,
                &message,
                &LinkParser,
                domain::test_support::cid("C1"),
                gpui::WeakEntity::new_invalid(),
                cx,
            )
        })
    };

    // Nothing is loaded yet: the first draw reads the installed set.
    assert!(manager.renderers(&plugins).is_empty());
    assert!(collect(cx).is_empty());
    settle_until(cx, "the installed set is read", || {
        !manager.renderers(&plugins).is_empty()
    });

    // The next draw starts the render and shows the card as loading, under
    // the plugin's own name, not the workspace provider's.
    let first = collect(cx);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].url, PR_URL);
    assert_eq!(first[0].plugin, "GitHub");
    assert!(matches!(first[0].state, LinkPreviewState::Loading));
    let mut last = first[0].clone();
    for _ in 0..24_000 {
        cx.run_until_parked();
        last = collect(cx).remove(0);
        if !matches!(last.state, LinkPreviewState::Loading) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let LinkPreviewState::Ready(tree) = &last.state else {
        panic!("the card was not rendered: {:?}", last.state);
    };
    assert!(
        tree_texts(tree).iter().any(|t| t.contains("385")),
        "{tree:?}"
    );
    assert_eq!(last.view, first[0].view, "the card keeps its view id");
    assert_eq!(last.plugin, "GitHub");
    assert_eq!(args_log(dir.path())[..3], strings(&["pr", "view", "385"]));

    // A click in the card reaches the plugin the same way.
    cx.update(|cx| {
        previews.event(
            &manager,
            &plugins,
            &last.view,
            client_plugin_view::ViewEvent::Click("open-panel|northwind/parla|385".to_owned()),
            gpui::WeakEntity::new_invalid(),
            cx,
        )
    });
    settle_until(cx, "the click opens the panel", || {
        h.ui.requests()
            .iter()
            .any(|r| matches!(r, UiRequest::OpenPanel { .. }))
    });
}

/// The message the timeline hands over for "Create issue from message".
fn issue_draft_event() -> client_plugin_view::ViewEvent {
    let text = |s: &str| client_plugin_view::FieldValue::Text(s.to_owned());
    client_plugin_view::ViewEvent::Submit {
        form: parla::plugins::previews::ISSUE_DRAFT_FORM.to_owned(),
        values: vec![
            (
                "text".to_owned(),
                text("Crash? #12 on start\nSee https://github.com/northwind/parla/pull/385"),
            ),
            (
                "link".to_owned(),
                text("https://example.test/archives/C1/p1700000000000100"),
            ),
            ("url".to_owned(), text(PR_URL)),
        ],
    }
}

/// A press in the issue form, as the window sends it.
fn issue_submit(title: &str, body: &str, button: &str) -> client_plugin_view::ViewEvent {
    use client_plugin_view::FieldValue::{Choice, Text, Toggle};
    client_plugin_view::ViewEvent::Submit {
        form: "issue-form".to_owned(),
        values: vec![
            ("issue-repo".to_owned(), Choice(SLUG.to_owned())),
            ("issue-repo-typed".to_owned(), Text(String::new())),
            ("issue-title".to_owned(), Text(title.to_owned())),
            ("issue-body".to_owned(), Text(body.to_owned())),
            (button.to_owned(), Toggle(true)),
        ],
    }
}

#[test]
fn the_menu_offers_create_issue_only_with_the_plugin_on_and_gh_found() {
    let Some(package) = packaged() else {
        return;
    };
    let dir = temp_dir();
    let gh = scripted_gh_for_writes(dir.path());
    let h = Harness::new(package, &gh);
    let previews = parla::plugins::previews::LinkPreviews::default();
    // Not installed: no entry.
    assert_eq!(previews.issue_offer(&h.manager, &h.plugins()), None);
    h.install();
    h.set_exec(&gh);
    runtime().block_on(h.manager.refresh(&h.plugins()));
    assert_eq!(
        previews.issue_offer(&h.manager, &h.plugins()).as_deref(),
        Some("GitHub")
    );
    // Turned off: no entry.
    let mut off = h.plugins();
    off.entries.get_mut(ID).unwrap().enabled = false;
    assert_eq!(previews.issue_offer(&h.manager, &off), None);

    // No gh: no entry (a fresh launch reads the path again).
    let missing = dir.path().join("no-such-gh");
    h.set_exec(&missing);
    let relaunched = h.relaunched();
    runtime().block_on(relaunched.refresh(&h.plugins()));
    assert_eq!(previews.issue_offer(&relaunched, &h.plugins()), None);
}

#[test]
#[cfg_attr(windows, ignore = "the fake gh and compiler are #!/bin/sh scripts")]
fn an_issue_from_a_message_runs_gh_issue_create_only_after_a_yes() {
    let Some(package) = packaged() else {
        return;
    };
    let dir = temp_dir();
    let gh = scripted_gh_for_writes(dir.path());
    let h = Harness::new(package, &gh);
    h.install();
    h.set_exec(&gh);
    let run = |view: &str, event| {
        runtime()
            .block_on(h.manager.view_event(&h.plugins(), view, event))
            .unwrap_or_else(|e| panic!("view event: {e}"))
    };
    // The menu's entry opens the form; nothing runs and nothing is asked.
    run(&format!("{ID}:90"), issue_draft_event());
    let requests = h.ui.requests();
    let Some(UiRequest::OpenPanel { panel_id, tree }) = requests.last() else {
        panic!("no panel: {requests:?}");
    };
    assert_eq!(panel_id, "issue");
    assert!(has_node(tree, "issue-form") && has_node(tree, "issue-create"));
    assert!(gh_calls(dir.path()).is_empty());
    assert!(h.confirmer.asked().is_empty());
    let panel = format!("{ID}:1");

    // A no in the window: gh never runs.
    h.confirmer
        .answer_next(write_confirm::Confirmation::Declined);
    let body = "Steps:\n1. open\n\nhttps://example.test/archives/C1/p1700000000000100";
    run(
        &panel,
        issue_submit("Crash? #12 on start", body, "issue-create"),
    );
    assert!(gh_calls(dir.path()).is_empty());
    // Cancel closes the form and asks nothing.
    run(
        &panel,
        issue_submit("Crash? #12 on start", body, "issue-cancel"),
    );
    assert!(gh_calls(dir.path()).is_empty());
    assert_eq!(h.confirmer.asked().len(), 1);
    assert!(
        h.ui.requests()
            .iter()
            .any(|r| matches!(r, UiRequest::Close { view } if view == &panel))
    );

    // A yes: the window showed the title whole and the body as the exact
    // text; gh got each as one argument.
    run(
        &panel,
        issue_submit("Crash? #12 on start", body, "issue-create"),
    );
    let asked = h.confirmer.asked();
    assert_eq!(asked.len(), 2);
    let write_confirm::WriteAction::RunCommand { text, .. } = &asked[1].action else {
        panic!("not a command");
    };
    assert_eq!(
        asked[1].action.command_line().unwrap(),
        "gh issue create -R northwind/parla '--title=Crash? #12 on start' --body=\u{2026}"
    );
    assert_eq!(text.as_deref(), Some(body));
    assert_eq!(
        gh_calls(dir.path()),
        [strings(&[
            "issue",
            "create",
            "-R",
            SLUG,
            "--title=Crash? #12 on start",
            &format!("--body={body}"),
        ])]
    );
    assert_eq!(toasts(&h.ui), ["Issue created"]);
    let requests = h.ui.requests();
    let Some(UiRequest::Update { tree, .. }) = requests.last() else {
        panic!("the panel was not updated: {requests:?}");
    };
    assert!(
        tree_texts(tree).contains(&"https://github.com/northwind/parla/issues/392".to_owned()),
        "{:?}",
        tree_texts(tree)
    );
    assert_eq!(h.ui.wrote(), [ID]);

    // A refusal by gh is shown in the form.
    std::fs::write(
        dir.path().join("refuse"),
        "issues are disabled for this repository\n",
    )
    .unwrap();
    run(&panel, issue_submit("Again", "Body", "issue-create"));
    let requests = h.ui.requests();
    let Some(UiRequest::Update { tree, .. }) = requests.last() else {
        panic!("the panel was not updated: {requests:?}");
    };
    let texts = tree_texts(tree);
    assert!(
        texts.contains(&"issues are disabled for this repository".to_owned()),
        "{texts:?}"
    );
    assert!(has_node(tree, "issue-form"));
}

/// The package of the plugin as it was named before it became `github`:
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
    let gh = scripted_gh(dir.path(), "pr.json");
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
}

/// Installs `package` as an earlier app did, under its own id, with `gh`.
fn install_as_before(paths: &ConfigPaths, store: &Arc<MemoryAppStore>, package: &[u8], gh: &Path) {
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
    let gh = scripted_gh(dir.path(), "pr.json");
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
    let gh = scripted_gh(dir.path(), "pr.json");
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
    let gh = scripted_gh(dir.path(), "pr.json");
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
