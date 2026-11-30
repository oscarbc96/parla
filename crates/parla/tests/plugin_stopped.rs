//! A plugin that stops (memory cap, deadline, crash) is remembered for its
//! Settings card until Restart; a refused call shows one permission toast in
//! the main window per plugin and capability.

use std::path::PathBuf;
use std::sync::Arc;

use components::Toasts;
use domain::test_support::{FakeFactory, FakeProvider, conv, member, uid};
use gpui::{TestAppContext, VisualTestContext};
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::secrets::MemorySecrets;
use parla::plugins::ui::{UiBridge, UiSink as _};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use plugin_host::lifecycle::FailureReason;
use settings::ConfigPaths;
use store::{MemoryAppStore, MemoryStore, Store};

fn manager(dir: &std::path::Path) -> PluginManager {
    let paths = ConfigPaths::at(dir);
    let config = ManagerConfig::new(dir.join("cache"), paths.settings.clone())
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(Arc::new(MemoryAppStore::default()))
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")));
    let secrets = Arc::new(MemorySecrets::new());
    PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    )
}

#[test]
fn a_memory_limit_stop_is_recorded_and_restart_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path());
    assert_eq!(m.last_stop("github-previewer"), None);

    m.record_stop("github-previewer", FailureReason::MemoryLimit, 16);
    let stop = m.last_stop("github-previewer").expect("recorded");
    assert_eq!(stop.reason, FailureReason::MemoryLimit);
    assert_eq!(stop.memory_mb, 16);

    // One entry per plugin: a later stop replaces the earlier one.
    m.record_stop("github-previewer", FailureReason::Deadline, 16);
    assert_eq!(
        m.last_stop("github-previewer").map(|s| s.reason),
        Some(FailureReason::Deadline)
    );
    // Only catalog plugins are kept, so the record stays bounded.
    m.record_stop("not-a-catalog-plugin", FailureReason::Crashed, 16);
    assert_eq!(m.last_stop("not-a-catalog-plugin"), None);

    m.restart("github-previewer");
    assert_eq!(m.last_stop("github-previewer"), None);
}

fn window(cx: &mut TestAppContext) -> (tempfile::TempDir, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        parla::plugins::ui::install(cx);
    });
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (_view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    (dir, vcx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn titles(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        Toasts::target(cx)
            .map(|s| {
                s.read(cx)
                    .visible()
                    .iter()
                    .map(|t| t.title.to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
}

#[gpui::test]
async fn a_refused_call_shows_one_permission_toast_until_dismissed(cx: &mut TestAppContext) {
    let (_dir, cx) = window(cx);
    draw(cx);
    // The plugin's backend reports the refusal off the UI thread.
    let bridge = cx.update(|_, cx| cx.global::<UiBridge>().clone());
    bridge.denied("github-previewer", "network: api.example.com");
    draw(cx);
    assert_eq!(
        titles(cx),
        ["GitHub previewer tried to use network: api.example.com (not allowed)"]
    );
    assert!(
        cx.debug_bounds("toast-action-0").is_some(),
        "Review is drawn"
    );

    // The plugin keeps trying: no second toast while the first is up.
    bridge.denied("github-previewer", "network: api.example.com");
    bridge.denied("github-previewer", "network: other.example.com");
    draw(cx);
    assert_eq!(titles(cx).len(), 1);

    let close = cx.debug_bounds("toast-dismiss-0").expect("close drawn");
    cx.simulate_click(close.center(), gpui::Modifiers::none());
    draw(cx);
    assert!(titles(cx).is_empty());

    // Dismissed: the next refusal is shown again.
    bridge.denied("github-previewer", "network: api.example.com");
    draw(cx);
    assert_eq!(titles(cx).len(), 1);
}
