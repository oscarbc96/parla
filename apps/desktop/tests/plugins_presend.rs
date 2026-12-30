//! Pre-send checks and plugin message actions through the plugin manager,
//! with real guests installed from file: `plugins/client/examples/todo-check` (a
//! `kind = "check"` composer transform) and the `views` test guest (a
//! `[[message_actions]]` entry that copies what it was handed).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use client_plugin_host::backend::{ApiError, UiReply, UiRequest};
use client_plugin_host::package::pack;
use client_plugin_host::view::{InvokeContext, MessageRef};
use futures::future::BoxFuture;
use parla::plugins::manager::{
    ManagerConfig, PRESEND_BUDGET, PluginManager, PluginMessageAction, PresendCheck, within_budget,
};
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::UiSink;
use settings::{ConfigPaths, PluginsSettings, SettingsStore};
use store::MemoryAppStore;
use tokio::runtime::Runtime;

pub(crate) const TODO_MANIFEST: &str =
    include_str!("../../../plugins/client/examples/todo-check/plugin.toml");

/// The `views` test guest's contributions, without `exec` (a file install
/// refuses programs).
const ACTIONS_MANIFEST: &str = r#"id = "views-test"
name = "Views"
version = "0.1.0"
api = "0.2"
license = "MIT"
activation = ["message_action:copy", "render:echo", "panel:main"]

[capabilities]
panel = true
clipboard_write = true

[[renderers]]
id = "echo"
patterns = ["code.example.test/*/*"]

[[message_actions]]
id = "copy"
title = "Copy reference"

[[panels]]
id = "main"
title = "Main"
icon = "plugin"
"#;

pub(crate) fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn wasm(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/plugins")
        .join(format!("{name}.wasm"));
    assert!(
        path.exists(),
        "{}: missing; run `mise run client-plugins:build`",
        path.display()
    );
    path
}

/// `manifest` with the built component `wasm`, packed into `dir`.
fn package(dir: &Path, manifest: &str, wasm: &Path) -> PathBuf {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("plugin.toml"), manifest).unwrap();
    std::fs::copy(wasm, src.path().join("plugin.wasm")).unwrap();
    std::fs::write(src.path().join("LICENSE"), "MIT").unwrap();
    let path = dir.join("plugin.parlaclientplugin");
    std::fs::write(&path, pack(src.path()).unwrap()).unwrap();
    path
}

#[derive(Default)]
struct RecordingUi {
    requests: Mutex<Vec<UiRequest>>,
}

impl UiSink for RecordingUi {
    fn call(&self, _: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        self.requests.lock().unwrap().push(request);
        Box::pin(async { Ok(UiReply::Done) })
    }
}

pub(crate) struct Harness {
    _dir: tempfile::TempDir,
    pub(crate) paths: ConfigPaths,
    ui: Arc<RecordingUi>,
    pub(crate) manager: PluginManager,
    /// The install dialog's rows, by id.
    consent: Vec<&'static str>,
}

impl Harness {
    /// A manager with `manifest` (built as `wasm_name`) installed from file.
    pub(crate) fn installed(rt: &Runtime, manifest: &str, wasm_name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path().join("config"));
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, "{}\n").unwrap();
        let ui = Arc::new(RecordingUi::default());
        let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
            .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
            .with_plugins_dir(paths.plugins_dir.clone())
            .with_store(Arc::new(MemoryAppStore::default()))
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_ui(ui.clone());
        let secrets = Arc::new(MemorySecrets::new());
        let manager = PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(parla::plugins::backend::HttpTransport::new()),
        );
        let file = package(dir.path(), manifest, &wasm(wasm_name));
        let consent = rt.block_on(async {
            let consent = manager.prepare_file_install(&file).await.unwrap();
            manager.commit_file_install(true).await.unwrap();
            consent.rows.iter().map(|r| r.id).collect()
        });
        Self {
            _dir: dir,
            paths,
            ui,
            manager,
            consent,
        }
    }

    /// Installs another package from file into the same manager.
    fn install_again(&self, rt: &Runtime, manifest: &str, wasm_name: &str) {
        let file = package(self._dir.path(), manifest, &wasm(wasm_name));
        rt.block_on(async {
            self.manager.prepare_file_install(&file).await.unwrap();
            self.manager.commit_file_install(true).await.unwrap();
        });
    }

    pub(crate) fn plugins(&self) -> PluginsSettings {
        SettingsStore::load(self.paths.clone())
            .current()
            .plugins
            .clone()
    }
}

#[test]
fn an_installed_check_finds_a_todo_and_offers_its_fix() {
    let rt = runtime();
    let h = Harness::installed(&rt, TODO_MANIFEST, "todo_check");
    // The install dialog said the plugin reads the draft before it is sent.
    assert_eq!(h.consent, ["plugin-cap-composer-check"]);
    let plugins = h.plugins();
    assert_eq!(
        h.manager.presend_checks(&plugins),
        [PresendCheck {
            plugin: "todo-check".to_owned(),
            name: "TODO check".to_owned(),
            check: "todo".to_owned(),
        }]
    );
    // The first call starts the plugin: give it time, as a later send would.
    let issues = rt.block_on(h.manager.run_presend_checks(
        &plugins,
        "Ship TODO: tests",
        Duration::from_secs(10),
    ));
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].name, "TODO check");
    assert_eq!(issues[0].issue.range, 5..11);
    assert_eq!(issues[0].issue.fix.as_deref(), Some(""));
    // Warm, it answers within the real budget; a clean draft has nothing.
    let clean = rt.block_on(h.manager.run_presend_checks(
        &plugins,
        "Ship the tests",
        PRESEND_BUDGET,
    ));
    assert!(clean.is_empty());
}

#[test]
fn a_disabled_plugin_checks_nothing() {
    let rt = runtime();
    let h = Harness::installed(&rt, TODO_MANIFEST, "todo_check");
    let mut plugins = h.plugins();
    plugins.entries.get_mut("todo-check").unwrap().enabled = false;
    assert!(h.manager.presend_checks(&plugins).is_empty());
    assert!(
        rt.block_on(
            h.manager
                .run_presend_checks(&plugins, "TODO", Duration::from_secs(10))
        )
        .is_empty()
    );
}

#[test]
fn a_late_check_is_skipped_at_the_budget() {
    let rt = runtime();
    let started = std::time::Instant::now();
    let out = rt.block_on(within_budget(
        [
            (
                "fast".to_owned(),
                Box::pin(async { Ok(1) }) as BoxFuture<'static, _>,
            ),
            (
                "slow".to_owned(),
                Box::pin(async {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(2)
                }),
            ),
            (
                "failing".to_owned(),
                Box::pin(async { Err("no".to_owned()) }),
            ),
        ],
        Duration::from_millis(50),
    ));
    assert_eq!(out, [1]);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "never waits for the slow one"
    );
}

#[test]
fn a_plugin_message_action_is_listed_and_runs_with_the_message() {
    let rt = runtime();
    let h = Harness::installed(&rt, ACTIONS_MANIFEST, "test_guest_views");
    assert!(
        h.consent.contains(&"plugin-cap-adds-message-actions"),
        "{:?}",
        h.consent
    );
    let plugins = h.plugins();
    assert_eq!(
        h.manager.message_actions(&plugins),
        [PluginMessageAction {
            plugin: "views-test".to_owned(),
            name: "Views".to_owned(),
            action: "copy".to_owned(),
            title: "Copy reference".to_owned(),
        }]
    );
    let message = MessageRef {
        conversation: "C1".to_owned(),
        message: "2000.000001".to_owned(),
    };
    let context = InvokeContext {
        workspace: Some("W1".to_owned()),
        conversation: Some("C1".to_owned()),
        thread: None,
        message: Some(message.clone()),
    };
    let handoff = parla::plugins::previews::message_handoff(
        parla::plugins::previews::MESSAGE_ACTION_FORM,
        "copy",
        "Ship it",
        Some("https://chat.example.test/C1/p2000"),
        &[],
    );
    let result = rt.block_on(h.manager.message_action(
        &plugins,
        "views-test",
        "copy",
        message,
        context,
        Some(("views-test:99".to_owned(), handoff)),
    ));
    // The hand-off reached the guest's views after the action: its form
    // submit tries a program this grant has none of, and that is the answer.
    assert_eq!(result, Err("denied: exec: echo".to_owned()));
    let requests = h.ui.requests.lock().unwrap().clone();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, UiRequest::Copy { text } if text == "copy:W1:C1/2000.000001")),
        "{requests:?}"
    );
}

/// The hand-off of `ACTIONS_MANIFEST`'s action with `read` as the manifest's
/// `workspace_read`, through the grant the install dialog gives.
fn scoped(read: &str) -> client_plugin_view::ViewEvent {
    let manifest = ACTIONS_MANIFEST.replace(
        "[capabilities]\n",
        &format!("[capabilities]\nworkspace_read = [{read}]\n"),
    );
    let manifest = client_plugin_host::manifest::parse(
        &manifest,
        client_plugin_host::manifest::ManifestSource::Package,
    )
    .unwrap();
    let grant = client_plugin_host::caps::Grant::from_manifest(&manifest);
    let full = parla::plugins::previews::message_handoff(
        parla::plugins::previews::MESSAGE_ACTION_FORM,
        "copy",
        "Ship it",
        Some("https://chat.example.test/C1/p2000"),
        &["https://code.example.test/o/r".into()],
    );
    parla::plugins::manager::scoped_handoff(&grant, full)
}

fn fields(event: &client_plugin_view::ViewEvent) -> Vec<(String, String)> {
    let client_plugin_view::ViewEvent::Submit { values, .. } = event else {
        panic!("a form submit, got {event:?}");
    };
    values
        .iter()
        .map(|(k, v)| match v {
            client_plugin_view::FieldValue::Text(t) => (k.clone(), t.clone()),
            other => panic!("text fields only, got {other:?}"),
        })
        .collect()
}

#[test]
fn without_messages_read_the_handoff_carries_only_the_action() {
    let event = scoped("");
    assert_eq!(fields(&event), [("action".to_owned(), "copy".to_owned())]);
}

#[test]
fn with_messages_read_the_handoff_carries_text_and_links() {
    let event = scoped("\"messages:read\"");
    assert_eq!(
        fields(&event),
        [
            ("action", "copy"),
            ("text", "Ship it"),
            ("link", "https://chat.example.test/C1/p2000"),
            ("url", "https://code.example.test/o/r"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
}

fn copy_action(rt: &Runtime, h: &Harness) -> Result<(), String> {
    run_action(rt, h, "copy")
}

fn run_action(rt: &Runtime, h: &Harness, action: &str) -> Result<(), String> {
    let message = MessageRef {
        conversation: "C1".to_owned(),
        message: "2000.000001".to_owned(),
    };
    let context = InvokeContext {
        workspace: Some("W1".to_owned()),
        conversation: Some("C1".to_owned()),
        thread: None,
        message: Some(message.clone()),
    };
    rt.block_on(h.manager.message_action(
        &h.plugins(),
        "views-test",
        action,
        message,
        context,
        None,
    ))
}

fn copies(h: &Harness) -> usize {
    h.ui.requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| matches!(r, UiRequest::Copy { .. }))
        .count()
}

/// Uninstalling drops the loaded instance, so a later install of the same
/// id runs its own code and grant, not the old version's.
#[test]
fn a_reinstalled_plugin_runs_its_new_version_and_grant() {
    let rt = runtime();
    let h = Harness::installed(&rt, ACTIONS_MANIFEST, "test_guest_views");
    assert_eq!(copy_action(&rt, &h), Ok(()));
    assert_eq!(copies(&h), 1);
    assert_eq!(h.manager.instance_count("views-test"), 1);

    rt.block_on(h.manager.uninstall("views-test", &h.plugins()))
        .unwrap();
    assert_eq!(h.manager.instance_count("views-test"), 0);

    // v2 asks for no clipboard.
    let v2 = ACTIONS_MANIFEST
        .replace("version = \"0.1.0\"", "version = \"0.2.0\"")
        .replace("clipboard_write = true\n", "");
    h.install_again(&rt, &v2, "test_guest_views");
    assert!(copy_action(&rt, &h).is_err(), "v2 has no clipboard grant");
    assert_eq!(copies(&h), 1, "the v1 instance did not answer");
}

/// A plugin that crashed three times is blocked; uninstalling and
/// installing it again starts clean.
#[test]
fn a_reinstalled_plugin_is_not_blocked_by_the_old_crashes() {
    let rt = runtime();
    let h = Harness::installed(&rt, ACTIONS_MANIFEST, "test_guest_views");
    for _ in 0..3 {
        assert!(run_action(&rt, &h, "trap").is_err());
    }
    let blocked = copy_action(&rt, &h).unwrap_err();
    assert!(blocked.contains("keeps crashing"), "{blocked}");

    rt.block_on(h.manager.uninstall("views-test", &h.plugins()))
        .unwrap();
    h.install_again(&rt, ACTIONS_MANIFEST, "test_guest_views");
    assert_eq!(copy_action(&rt, &h), Ok(()));
}

/// A view event from a panel that is still open after the plugin was
/// disabled builds no instance: the guest does not run.
#[test]
fn a_view_event_of_a_disabled_plugin_builds_no_instance() {
    let rt = runtime();
    let h = Harness::installed(&rt, ACTIONS_MANIFEST, "test_guest_views");
    let mut plugins = h.plugins();
    plugins.entries.get_mut("views-test").unwrap().enabled = false;
    let result = rt.block_on(h.manager.view_event(
        &plugins,
        "views-test:1",
        client_plugin_view::ViewEvent::Click("anything".to_owned()),
    ));
    assert_eq!(result, Ok(()));
    assert_eq!(h.manager.instance_count("views-test"), 0);
    assert_eq!(copies(&h), 0);
}

/// A plugin whose `activate` fails is counted like a crash: after the limit
/// every entry point refuses it without making another instance.
#[test]
fn a_plugin_whose_activate_fails_is_blocked_after_the_crash_limit() {
    let rt = runtime();
    let h = Harness::installed(&rt, ACTIONS_MANIFEST, "test_guest_views");
    // The installed code no longer loads: every build fails.
    let dir = h.paths.plugins_dir.join("views-test");
    for entry in walk(&dir) {
        if entry.file_name().is_some_and(|n| n == "plugin.wasm") {
            std::fs::write(&entry, b"not a component").unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(h.paths.root.join("cache"));
    let check = |h: &Harness| {
        rt.block_on(
            h.manager
                .check_draft(&h.plugins(), "views-test", "any", "draft"),
        )
        .map(|_| ())
    };
    for _ in 0..3 {
        let e = check(&h).unwrap_err();
        assert!(!e.contains("keeps crashing"), "{e}");
    }
    let blocked = check(&h).unwrap_err();
    assert!(blocked.contains("keeps crashing"), "{blocked}");
    let view = rt.block_on(h.manager.view_event(
        &h.plugins(),
        "views-test:1",
        client_plugin_view::ViewEvent::Click("x".to_owned()),
    ));
    assert!(view.unwrap_err().contains("keeps crashing"));
    assert_eq!(h.manager.instance_count("views-test"), 0);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}
