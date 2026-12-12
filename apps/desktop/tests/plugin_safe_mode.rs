//! Plugin safe mode: a plugin whose load never returned (the process died
//! while loading it) is turned off at the next launch, before anything can
//! load it again, and the main window says so.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, conv, member, uid};
use gpui::{TestAppContext, VisualTestContext};
use parla::ConfigBanner;
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::safe_mode::{self, LoadingMarker, TurnedOff, marker_path};
use parla::plugins::secrets::MemorySecrets;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::{ConfigPaths, SettingsStore};
use store::{MemoryAppStore, MemoryStore, Store};

use crate::plugins_local::{LOCAL_MANIFEST, write_package};

const ID: &str = "standup-notes";
const NAME: &str = "Standup notes";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct Dirs {
    _dir: tempfile::TempDir,
    root: PathBuf,
    paths: ConfigPaths,
    data: PathBuf,
}

fn dirs() -> Dirs {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let paths = ConfigPaths::at(root.join("config"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, "{}\n").unwrap();
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    Dirs {
        _dir: dir,
        root,
        paths,
        data,
    }
}

fn enabled(paths: &ConfigPaths) -> Option<bool> {
    SettingsStore::load(paths.clone())
        .current()
        .plugins
        .entry(ID)
        .map(|e| e.enabled)
}

/// A manager over `d` with the loading marker, compiling with `compiler`.
fn manager(d: &Dirs, store: &Arc<MemoryAppStore>, compiler: &Path) -> PluginManager {
    let config = ManagerConfig::new(d.root.join("cache"), d.paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(d.paths.plugins_dir.clone())
        .with_store(store.clone())
        .with_compiler_program(compiler.to_path_buf())
        .with_loading_marker(LoadingMarker::new(marker_path(&d.data)));
    let secrets = Arc::new(MemorySecrets::new());
    PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    )
}

/// A compiler that records what the loading marker says while it runs,
/// then fails (the plugin does not load).
fn spy_compiler(d: &Dirs) -> (PathBuf, PathBuf) {
    let seen = d.root.join("seen");
    let script = d.root.join("spy-compiler.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n(cat '{}' 2>/dev/null || echo none) >> '{}'\nexit 1\n",
            marker_path(&d.data).display(),
            seen.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (script, seen)
}

/// Installs the local plugin (enabled) through a manager whose compiler does
/// nothing that the test looks at.
fn install(d: &Dirs, store: &Arc<MemoryAppStore>) {
    let installer = manager(d, store, Path::new("/usr/bin/false"));
    let file = write_package(
        &d.root,
        "standup-notes-0.3.1.parlaclientplugin",
        LOCAL_MANIFEST,
    );
    runtime().block_on(async {
        installer.prepare_file_install(&file).await.unwrap();
        installer.commit_file_install(true).await.unwrap();
    });
    assert_eq!(enabled(&d.paths), Some(true));
    assert!(
        !marker_path(&d.data).exists(),
        "the commit returned: nothing is listed"
    );
}

/// The plugin is listed while it loads and taken off when the load returns
/// (here with an error).
#[test]
#[cfg_attr(windows, ignore = "the spy compiler is a #!/bin/sh script")]
fn a_load_is_listed_while_it_runs_and_cleared_when_it_returns() {
    let d = dirs();
    let store = Arc::new(MemoryAppStore::default());
    install(&d, &store);
    let (compiler, seen) = spy_compiler(&d);
    let app = manager(&d, &store, &compiler);
    let plugins = SettingsStore::load(d.paths.clone())
        .current()
        .plugins
        .clone();
    let out = runtime().block_on(async {
        app.refresh(&plugins).await;
        app.check_draft(&plugins, ID, "check", "a draft").await
    });
    assert!(out.is_err(), "the component does not compile: {out:?}");
    let seen = std::fs::read_to_string(&seen).expect("the load compiled");
    assert_eq!(seen, format!("{ID}\t{NAME}\n"), "listed while it loaded");
    assert!(!marker_path(&d.data).exists(), "cleared when it returned");
}

/// The previous run died while loading the plugin (its marker line is
/// left): the launch turns it off before anything loads, so nothing
/// compiles or runs it, and the marker is gone.
#[test]
fn an_interrupted_load_turns_the_plugin_off_at_the_next_launch() {
    let d = dirs();
    let store = Arc::new(MemoryAppStore::default());
    install(&d, &store);
    // The load that never returned.
    std::mem::forget(LoadingMarker::new(marker_path(&d.data)).begin(ID, NAME));

    let recovered = safe_mode::recover(&d.data, &d.paths.settings);
    assert_eq!(
        recovered.plugins,
        [TurnedOff {
            id: ID.into(),
            name: NAME.into()
        }]
    );
    assert_eq!(enabled(&d.paths), Some(false), "turned off on disk");
    assert!(!marker_path(&d.data).exists(), "the marker is removed");

    // The next launch reads the settings after `recover`.
    let (compiler, seen) = spy_compiler(&d);
    let app = manager(&d, &store, &compiler);
    let plugins = SettingsStore::load(d.paths.clone())
        .current()
        .plugins
        .clone();
    let out = runtime().block_on(async {
        app.refresh(&plugins).await;
        app.check_draft(&plugins, ID, "check", "a draft").await
    });
    assert!(out.is_err(), "a disabled plugin does not run");
    assert!(!seen.exists(), "nothing loaded it");
    assert!(app.presend_checks(&plugins).is_empty());
    assert!(app.message_actions(&plugins).is_empty());
    assert!(!marker_path(&d.data).exists());
}

fn window<'a>(cx: &'a mut TestAppContext, paths: &ConfigPaths) -> &'a mut VisualTestContext {
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let _ = paths;
    let (_view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    vcx
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// Marker present at launch: the plugin is turned off, the notice is queued
/// and the main window shows it; Turn it back on writes the switch on and
/// closes it.
#[gpui::test]
fn the_notice_names_the_plugin_and_turns_it_back_on(cx: &mut TestAppContext) {
    let d = dirs();
    std::fs::write(
        &d.paths.settings,
        "{ \"plugins\": { \"standup-notes\": { \"enabled\": true } } }\n",
    )
    .unwrap();
    std::mem::forget(LoadingMarker::new(marker_path(&d.data)).begin(ID, NAME));
    let recovered = safe_mode::recover(&d.data, &d.paths.settings);
    assert_eq!(enabled(&d.paths), Some(false));

    let paths = d.paths.clone();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        safe_mode::show_notice(recovered, cx);
    });
    let queued = cx.update(|cx| cx.global::<ConfigBanner>().plugins_off.clone());
    assert_eq!(
        queued,
        [TurnedOff {
            id: ID.into(),
            name: NAME.into()
        }]
    );

    let vcx = window(cx, &d.paths);
    draw(vcx);
    assert!(
        vcx.debug_bounds("plugin-off-dialog").is_some(),
        "the notice is drawn"
    );
    let on = vcx
        .debug_bounds("plugin-off-turn-on")
        .expect("Turn it back on is drawn");
    vcx.simulate_click(on.center(), gpui::Modifiers::none());
    draw(vcx);
    assert_eq!(enabled(&d.paths), Some(true), "turned back on");
    assert!(
        vcx.debug_bounds("plugin-off-dialog").is_none(),
        "the notice closed"
    );
    assert!(vcx.update(|_, cx| cx.global::<ConfigBanner>().plugins_off.is_empty()));
}

/// Open plugin settings closes the notice and leaves the plugin off.
#[gpui::test]
fn open_plugin_settings_keeps_it_off(cx: &mut TestAppContext) {
    let d = dirs();
    std::mem::forget(LoadingMarker::new(marker_path(&d.data)).begin(ID, NAME));
    let recovered = safe_mode::recover(&d.data, &d.paths.settings);
    let paths = d.paths.clone();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        safe_mode::show_notice(recovered, cx);
    });
    let vcx = window(cx, &d.paths);
    draw(vcx);
    let open = vcx
        .debug_bounds("plugin-off-settings")
        .expect("Open plugin settings is drawn");
    vcx.simulate_click(open.center(), gpui::Modifiers::none());
    draw(vcx);
    assert!(vcx.debug_bounds("plugin-off-dialog").is_none());
    assert_eq!(enabled(&d.paths), Some(false), "still off");
}
