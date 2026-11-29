//! The GitHub previewer end to end: the real packaged guest, a scripted
//! `gh` executable and a scripted UI sink. No network and no real GitHub CLI
//! is used. The package comes from `target/plugins/packages`, the same one
//! the app downloads at runtime.
//!
//! The tests skip with a note when the package is missing or its checksum no
//! longer matches the build's catalog (run `mise run plugins:package` and
//! rebuild).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use parla::plugins::backend::Transport;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::official;
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::{OpenUrlHosts, ScopedUi, UiSink};
use plugin_host::backend::{ApiError, HttpRequest, HttpResponse, UiReply, UiRequest};
use settings::{ConfigPaths, SettingsStore};
use sha2::{Digest, Sha256};
use store::{AppStore as _, MemoryAppStore};
use tokio::runtime::Runtime;

const ID: &str = "github-previewer";
const PR_URL: &str = "https://github.com/northwind/parla/pull/385";
const VIEW: &str = "github-previewer:test";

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

/// The bytes of the release package, checked against the catalog digest.
fn packaged() -> Option<Vec<u8>> {
    let meta = official::get(ID)?.package?;
    let path = repo_root().join("target/plugins/packages").join(meta.file);
    let bytes = std::fs::read(&path).ok()?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    if digest != meta.sha256 {
        eprintln!(
            "skipped: {} differs from the catalog checksum",
            path.display()
        );
        return None;
    }
    Some(bytes)
}

fn fixture_path(name: &str) -> PathBuf {
    repo_root()
        .join("plugins")
        .join(ID)
        .join("tests/fixtures")
        .join(name)
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.display())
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
    std::fs::write(&bin, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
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
}

impl RecordingUi {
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
}

struct Harness {
    _dir: tempfile::TempDir,
    paths: ConfigPaths,
    manager: PluginManager,
    store: Arc<MemoryAppStore>,
    ui: Arc<RecordingUi>,
    package: Vec<u8>,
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
        let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
            .with_plugins_dir(paths.plugins_dir.clone())
            .with_store(store.clone())
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_downloader(Arc::new(ScriptedDownload {
                bytes: Mutex::new(Some(package.clone())),
            }));
        let ui = Arc::new(RecordingUi::default());
        let config = config.with_ui(ui.clone());
        let manager = PluginManager::with_parts(config, secrets.clone(), secrets, Arc::new(NoHttp));
        Self {
            _dir: dir,
            paths,
            manager,
            store,
            ui,
            package,
        }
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
        let meta = official::get(ID).unwrap().package.unwrap();
        let digest: [u8; 32] = Sha256::digest(&self.package).into();
        assert_eq!(digest, meta.sha256);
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
    assert!(official::get(ID).unwrap().package.is_some());
}

fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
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
            plugin_host::view::InvokeContext::default(),
        ))
        .unwrap_or_else(|e| panic!("render: {e}"));
    assert!(rendered.cache_seconds >= 30);
    assert!(
        rendered
            .tree
            .nodes
            .iter()
            .any(|n| plugin_view::kind_name(&n.kind) == "button"),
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
            plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    runtime()
        .block_on(h.manager.view_event(
            &plugins,
            VIEW,
            plugin_view::ViewEvent::Click("open-panel|northwind/parla|385".to_owned()),
        ))
        .unwrap();
    let calls = h.ui.requests();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(matches!(calls[0], UiRequest::OpenPanel { .. }));
}

#[test]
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
    std::fs::write(&moved, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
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
            plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    assert!(!rendered.tree.nodes.is_empty());
}

// Replies and reviews from the panel.

const SLUG: &str = "northwind/parla";
const REPLY_FORM: &str = "post-reply|northwind/parla|385";
const APPROVE_FORM: &str = "post-approve|northwind/parla|385";
const REQUEST_FORM: &str = "post-request-changes|northwind/parla|385";
/// What a `*` of a read shape would refuse: only free text carries it.
const REPLY_TEXT: &str = "Looks good? See #12 and https://example.test/a/b?c=1#d (100%)";

/// A `gh` for the panel: `pr view` and `pr diff` answer with the fixtures,
/// `pr comment` and `pr review` succeed silently, or print the line in the
/// file `refuse` and exit 1 while that file exists. Every run appends one
/// line to the log, its arguments separated by the unit separator, so an
/// argument with spaces stays one argument.
fn scripted_gh_for_writes(dir: &Path) -> PathBuf {
    let bin = dir.join("gh");
    let body = format!(
        r#"#!/bin/sh
for a in "$@"; do printf '%s\037' "$a" >> {log}; done
printf '\n' >> {log}
case "$1 $2" in
  "pr view") case "$7" in *files*) cat {panel} ;; *) cat {card} ;; esac ;;
  "pr diff") cat {diff} ;;
  "pr comment"|"pr review")
    if [ -f {refuse} ]; then cat {refuse} >&2; exit 1; fi ;;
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
    std::fs::write(&bin, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

/// Every run of the scripted `gh`, as its argument list.
fn gh_calls(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("gh-calls.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| line.split_terminator('\u{1f}').map(str::to_owned).collect())
        .collect()
}

/// The runs that post something.
fn gh_writes(dir: &Path) -> Vec<Vec<String>> {
    gh_calls(dir)
        .into_iter()
        .filter(|call| matches!(call[1].as_str(), "comment" | "review"))
        .collect()
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// Every text a tree shows.
fn tree_texts(tree: &plugin_view::ViewTree) -> Vec<String> {
    use plugin_view::NodeKind;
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

fn has_node(tree: &plugin_view::ViewTree, id: &str) -> bool {
    tree.nodes.iter().any(|n| n.id.as_deref() == Some(id))
}

fn toasts(ui: &RecordingUi) -> Vec<String> {
    ui.requests()
        .into_iter()
        .filter_map(|request| match request {
            UiRequest::Toast { text, kind } => {
                assert_eq!(kind, plugin_host::backend::ToastKind::Success);
                Some(text)
            }
            _ => None,
        })
        .collect()
}

/// The last tree the plugin drew in the reply area of the panel.
fn last_compose(ui: &RecordingUi) -> plugin_view::ViewTree {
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
                plugin_host::view::InvokeContext::default(),
            ))
            .unwrap_or_else(|e| panic!("render: {e}"));
        let panel = Self {
            h,
            dir,
            view: format!("{ID}:1"),
        };
        panel.event_in(
            VIEW,
            plugin_view::ViewEvent::Click("open-panel|northwind/parla|385".to_owned()),
        );
        let opened = panel.h.ui.requests();
        let Some(UiRequest::OpenPanel { tree, .. }) = opened.last() else {
            panic!("no panel: {opened:?}");
        };
        // The Conversation tab ends with the reply form.
        assert!(has_node(tree, REPLY_FORM), "{tree:?}");
        assert!(has_node(tree, "body") && has_node(tree, "compose"));
        panel.event(plugin_view::ViewEvent::Tab {
            node: "tab|northwind/parla|385".to_owned(),
            index: 3,
        });
        assert!(gh_writes(panel.dir.path()).is_empty());
        Some(panel)
    }

    fn event_in(&self, view: &str, event: plugin_view::ViewEvent) {
        runtime()
            .block_on(self.h.manager.view_event(&self.h.plugins(), view, event))
            .unwrap_or_else(|e| panic!("view event: {e}"));
    }

    fn event(&self, event: plugin_view::ViewEvent) {
        self.event_in(&self.view, event);
    }

    fn click(&self, node: &str) {
        self.event(plugin_view::ViewEvent::Click(node.to_owned()));
    }

    fn submit(&self, form: &str, text: &str) {
        self.event(plugin_view::ViewEvent::Submit {
            form: form.to_owned(),
            values: vec![(
                "body".to_owned(),
                plugin_view::FieldValue::Text(text.to_owned()),
            )],
        });
    }
}

#[test]
fn a_reply_from_the_panel_runs_gh_pr_comment_with_the_text() {
    let Some(panel) = Panel::open() else {
        return;
    };
    let before = gh_calls(panel.dir.path()).len();
    panel.submit(REPLY_FORM, REPLY_TEXT);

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
    assert!(has_node(tree, REPLY_FORM));

    // An empty reply runs nothing.
    panel.submit(REPLY_FORM, "  ");
    assert_eq!(gh_calls(panel.dir.path()).len(), before + 3);
}

#[test]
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
    panel.submit(REPLY_FORM, REPLY_TEXT);
    assert_eq!(panel.h.ui.wrote(), [ID]);

    // That next render runs gh again instead of showing the old card.
    let before = gh_calls(panel.dir.path()).len();
    runtime()
        .block_on(panel.h.manager.render(
            &panel.h.plugins(),
            PR_URL,
            VIEW,
            plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    let calls = gh_calls(panel.dir.path());
    assert_eq!(calls.len(), before + 1);
    assert_eq!(calls[before][..3], strings(&["pr", "view", "385"]));

    // A refused write changed nothing on GitHub: nothing is dropped.
    std::fs::write(panel.dir.path().join("refuse"), "nope\n").unwrap();
    panel.submit(REPLY_FORM, REPLY_TEXT);
    assert_eq!(panel.h.ui.wrote(), [ID]);
}

#[test]
fn approve_runs_nothing_until_it_is_confirmed() {
    let Some(panel) = Panel::open() else {
        return;
    };
    let before = gh_calls(panel.dir.path()).len();
    panel.click("ask-approve|northwind/parla|385");
    assert_eq!(
        gh_calls(panel.dir.path()).len(),
        before,
        "pressing Approve runs no command"
    );
    let asked = last_compose(&panel.h.ui);
    let texts = tree_texts(&asked);
    assert!(
        texts.contains(&"Approve #385 as you?".to_owned()),
        "{texts:?}"
    );
    assert!(texts.contains(&"Confirm".to_owned()) && texts.contains(&"Cancel".to_owned()));
    assert!(has_node(&asked, APPROVE_FORM) && has_node(&asked, "body"));
    assert!(toasts(&panel.h.ui).is_empty());

    // Cancel goes back, still without a command.
    panel.click("cancel-review|northwind/parla|385");
    assert!(has_node(&last_compose(&panel.h.ui), REPLY_FORM));
    assert_eq!(gh_calls(panel.dir.path()).len(), before);

    panel.click("ask-approve|northwind/parla|385");
    panel.submit(APPROVE_FORM, "");
    assert_eq!(
        gh_writes(panel.dir.path()),
        [strings(&["pr", "review", "385", "-R", SLUG, "--approve"])]
    );
    assert_eq!(toasts(&panel.h.ui), ["Pull request approved"]);
    assert_eq!(panel.h.ui.wrote(), [ID]);
}

#[test]
fn request_changes_needs_a_text_and_posts_it() {
    let Some(panel) = Panel::open() else {
        return;
    };
    panel.click("ask-request-changes|northwind/parla|385");
    let asked = last_compose(&panel.h.ui);
    assert!(tree_texts(&asked).contains(&"Request changes on #385 as you?".to_owned()));
    assert!(has_node(&asked, REQUEST_FORM));

    panel.submit(REQUEST_FORM, " ");
    assert!(gh_writes(panel.dir.path()).is_empty());
    assert!(
        tree_texts(&last_compose(&panel.h.ui))
            .contains(&"Write what should change first.".to_owned())
    );

    panel.submit(REQUEST_FORM, REPLY_TEXT);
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
fn a_refusal_by_gh_is_shown_in_the_panel() {
    let Some(panel) = Panel::open() else {
        return;
    };
    let reason = "failed to create review: GraphQL: Can not approve your own pull request";
    std::fs::write(panel.dir.path().join("refuse"), format!("{reason}\n")).unwrap();
    panel.click("ask-approve|northwind/parla|385");
    let before = gh_calls(panel.dir.path()).len();
    panel.submit(APPROVE_FORM, "Ship it");

    // The one command ran and failed; nothing was read again.
    assert_eq!(gh_calls(panel.dir.path()).len(), before + 1);
    assert_eq!(gh_writes(panel.dir.path()).len(), 1);
    assert!(toasts(&panel.h.ui).is_empty());
    assert!(panel.h.ui.wrote().is_empty());
    let shown = last_compose(&panel.h.ui);
    let texts = tree_texts(&shown);
    assert!(texts.contains(&reason.to_owned()), "{texts:?}");
    // Back on the reply form, with the same text field: the host keeps
    // what was typed in it.
    assert!(has_node(&shown, REPLY_FORM) && has_node(&shown, "body"));
}

#[test]
fn a_write_never_runs_outside_a_user_action() {
    let Some(panel) = Panel::open() else {
        return;
    };
    // The panel's own refresh timer is no user action; rendering a link and
    // refreshing the panel never post, whatever was drawn before.
    panel.click("ask-approve|northwind/parla|385");
    panel.event(plugin_view::ViewEvent::Refresh);
    runtime()
        .block_on(panel.h.manager.render(
            &panel.h.plugins(),
            PR_URL,
            VIEW,
            plugin_host::view::InvokeContext::default(),
        ))
        .unwrap();
    // A click that names a form posts nothing either.
    panel.click(APPROVE_FORM);
    panel.click(REPLY_FORM);
    assert!(gh_writes(panel.dir.path()).is_empty());
    assert!(panel.h.ui.wrote().is_empty());
}
