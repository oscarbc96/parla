//! A plugin that is working shows a loading spinner: an Install or Update
//! button while the package is fetched and staged (and while an accepted
//! install is committed), and the plugin browser while the index is fetched.

use crate::support;
use crate::support::plugin_index::{WithIndex, signed_index};

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Waker;
use std::time::Duration;

use futures::future::BoxFuture;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use i18n::LocalePref;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::official;
use parla::plugins::secrets::MemorySecrets;
use parla::settings_window::{Page, SettingsView};
use settings::{ConfigPaths, SettingsStore};
use store::MemoryAppStore;
use themes::metrics;

/// Network answers that wait until the test opens the gate.
struct Gate {
    state: Mutex<(bool, Vec<Waker>)>,
    index_requests: AtomicUsize,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new((true, Vec::new())),
            index_requests: AtomicUsize::new(0),
        })
    }

    fn close(&self) {
        self.state.lock().unwrap().0 = false;
    }

    fn open(&self) {
        let mut s = self.state.lock().unwrap();
        s.0 = true;
        for w in s.1.drain(..) {
            w.wake();
        }
    }

    async fn wait(&self) {
        futures::future::poll_fn(|cx| {
            let mut s = self.state.lock().unwrap();
            if s.0 {
                std::task::Poll::Ready(())
            } else {
                s.1.push(cx.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

struct Gated {
    gate: Arc<Gate>,
    inner: Arc<dyn Downloader>,
}

impl Downloader for Gated {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        if url.ends_with("index.json") {
            self.gate.index_requests.fetch_add(1, Ordering::Relaxed);
        }
        let gate = self.gate.clone();
        let inner = self.inner.fetch(url);
        Box::pin(async move {
            gate.wait().await;
            inner.await
        })
    }
}

struct Package(Vec<u8>);

impl Downloader for Package {
    fn fetch<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        let bytes = self.0.clone();
        Box::pin(async move { Ok(bytes) })
    }
}

/// A manager whose network waits on `gate`. `bytes` is every package; the
/// index is fetched at once (gate open) when `with_index`.
fn manager(
    paths: &ConfigPaths,
    gate: &Arc<Gate>,
    bytes: Vec<u8>,
    with_index: bool,
) -> PluginManager {
    let listed: Vec<(&str, &[u8])> = official::all().map(|o| (o.id, bytes.as_slice())).collect();
    let index = signed_index(&listed);
    let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(Arc::new(MemoryAppStore::default()))
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_index_keys(vec![index.key.clone()])
        .with_downloader(Arc::new(Gated {
            gate: gate.clone(),
            inner: WithIndex::new(index, Arc::new(Package(bytes.clone()))),
        }));
    let secrets = Arc::new(MemorySecrets::new());
    let manager = PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    );
    if with_index {
        futures::executor::block_on(manager.refresh_index());
    }
    manager
}

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let p = paths.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
        parla::settings_window::install_host(cx);
    });
    (dir, paths)
}

fn open_on<'a>(
    cx: &'a mut TestAppContext,
    paths: &ConfigPaths,
    page: Page,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let path = paths.settings.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, _| parla::settings_window::view_on(path, "1.2.3".into(), page));
    vcx.run_until_parked();
    (view, vcx)
}

fn click(vcx: &mut VisualTestContext, id: &'static str) {
    let b = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

fn past_delay(vcx: &mut VisualTestContext) {
    vcx.executor()
        .advance_clock(metrics::DURATION_SPINNER_DELAY + Duration::from_millis(1));
    vcx.run_until_parked();
}

fn drawn(vcx: &mut VisualTestContext, id: &'static str) -> bool {
    vcx.debug_bounds(id).is_some()
}

/// The package every plugin downloads is not a plugin: the install fails
/// once the gate opens.
const NOT_A_PACKAGE: &[u8] = b"not a plugin package";

#[gpui::test]
fn a_browser_card_spins_and_every_install_button_is_disabled_while_it_prepares(
    cx: &mut TestAppContext,
) {
    let (_dir, paths) = setup(cx);
    let gate = Gate::new();
    let m = manager(&paths, &gate, NOT_A_PACKAGE.to_vec(), true);
    cx.update(|cx| cx.set_global(m));
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    click(vcx, "settings-plugins-browse");
    assert!(drawn(vcx, "plugin-browser-giphy-install"));
    assert!(drawn(vcx, "plugin-browser-klipy-install"));
    gate.close();

    click(vcx, "plugin-browser-giphy-install");
    assert!(drawn(vcx, "plugin-browser-giphy-install-busy"), "busy card");
    assert!(
        drawn(vcx, "plugin-browser-klipy-install-disabled"),
        "the other cards wait"
    );
    assert!(!drawn(vcx, "spinner-glyph"), "not before the delay");
    past_delay(vcx);
    assert!(drawn(vcx, "spinner-glyph"), "after the delay");

    // The install fails (the package is not one): the spinner goes and the
    // buttons come back with the error.
    gate.open();
    vcx.run_until_parked();
    assert!(!drawn(vcx, "spinner-glyph"));
    assert!(drawn(vcx, "plugin-browser-giphy-install"));
    assert!(drawn(vcx, "plugin-browser-klipy-install"));
    assert!(drawn(vcx, "plugin-browser-error"));
}

#[gpui::test]
fn a_page_card_spins_while_it_prepares(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let gate = Gate::new();
    let m = manager(&paths, &gate, NOT_A_PACKAGE.to_vec(), true);
    cx.update(|cx| cx.set_global(m));
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    assert!(drawn(vcx, "settings-gif-giphy-install"));
    gate.close();
    click(vcx, "settings-gif-giphy-install");
    assert!(drawn(vcx, "settings-gif-giphy-install-busy"));
    assert!(drawn(vcx, "settings-gif-klipy-install-disabled"));
    past_delay(vcx);
    assert!(drawn(vcx, "spinner-glyph"));
    gate.open();
    vcx.run_until_parked();
    assert!(!drawn(vcx, "spinner-glyph"));
    assert!(drawn(vcx, "settings-gif-giphy-install"));
    assert!(drawn(vcx, "settings-gif-klipy-install"));
}

#[gpui::test]
fn a_fast_install_never_draws_the_spinner(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let gate = Gate::new();
    let m = manager(&paths, &gate, NOT_A_PACKAGE.to_vec(), true);
    cx.update(|cx| cx.set_global(m));
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    click(vcx, "settings-gif-giphy-install");
    assert!(!drawn(vcx, "spinner-glyph"));
    assert!(drawn(vcx, "settings-gif-giphy-install"), "idle again");
    past_delay(vcx);
    assert!(!drawn(vcx, "spinner-glyph"), "no timer is left behind");
}

#[gpui::test]
fn the_browser_fetches_a_missing_index_once_and_shows_a_spinner_meanwhile(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let gate = Gate::new();
    let m = manager(&paths, &gate, NOT_A_PACKAGE.to_vec(), false);
    cx.update(|cx| cx.set_global(m));
    gate.close();
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    click(vcx, "settings-plugins-browse");
    assert!(drawn(vcx, "plugin-browser-index-loading"));
    assert!(!drawn(vcx, "plugin-browser-card-giphy"));
    assert!(!drawn(vcx, "spinner-glyph"), "not before the delay");
    past_delay(vcx);
    assert!(drawn(vcx, "spinner-glyph"));

    gate.open();
    vcx.run_until_parked();
    assert!(!drawn(vcx, "plugin-browser-index-loading"));
    assert!(drawn(vcx, "plugin-browser-card-giphy"));
    assert!(drawn(vcx, "plugin-browser-giphy-install"));
    assert_eq!(gate.index_requests.load(Ordering::Relaxed), 1);
    past_delay(vcx);
    assert_eq!(gate.index_requests.load(Ordering::Relaxed), 1, "no polling");
}

#[gpui::test]
fn the_browser_does_not_fetch_when_the_index_is_held(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let gate = Gate::new();
    let m = manager(&paths, &gate, NOT_A_PACKAGE.to_vec(), true);
    let before = gate.index_requests.load(Ordering::Relaxed);
    cx.update(|cx| cx.set_global(m));
    gate.close();
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    click(vcx, "settings-plugins-browse");
    assert!(!drawn(vcx, "plugin-browser-index-loading"));
    assert!(drawn(vcx, "plugin-browser-card-giphy"));
    assert_eq!(gate.index_requests.load(Ordering::Relaxed), before);
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

/// With a real package the consent dialog replaces the spinner.
#[gpui::test]
fn the_spinner_goes_when_the_consent_dialog_shows(cx: &mut TestAppContext) {
    let wasm = repo_root().join("target/plugins/giphy.wasm");
    if !wasm.is_file() {
        eprintln!("skipped: giphy.wasm is missing; run `mise run client-plugins:build`");
        return;
    }
    let Ok(bytes) =
        client_plugin_host::package::pack_source(&repo_root().join("plugins/client/giphy"), &wasm)
    else {
        eprintln!("skipped: cannot pack giphy");
        return;
    };
    let (_dir, paths) = setup(cx);
    let gate = Gate::new();
    let m = manager(&paths, &gate, bytes, true);
    cx.update(|cx| cx.set_global(m));
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    gate.close();
    click(vcx, "settings-gif-giphy-install");
    past_delay(vcx);
    assert!(drawn(vcx, "spinner-glyph"));
    gate.open();
    let v = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| v.read(cx).install_dialog().is_some())
    });
    assert!(!drawn(vcx, "spinner-glyph"));
    assert!(drawn(vcx, "settings-gif-giphy-install"));
}
