//! A theme's `layout.*` sizes reach the drawn main window, and a width the
//! user set wins over the theme's.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, uid};
use gpui::{TestAppContext, VisualTestContext, px, size};
use parla::providers::ProviderRegistry;
use parla::removal::AppDirs;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

const THEME: &str = r#"{ "name": "Sized", "themes": [ { "name": "Sized", "appearance": "dark",
    "style": { "layout.rail": 80, "layout.sidebar": 320 } } ] }"#;

fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) =
        cx.add_window_view(move |window, cx| RootView::new(&registry, store, window, cx));
    cx.simulate_resize(size(px(1400.0), px(700.0)));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    cx
}

#[gpui::test]
async fn the_main_window_takes_the_themes_widths(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::create_dir_all(&paths.themes_dir).unwrap();
    std::fs::write(paths.themes_dir.join("sized.json"), THEME).unwrap();
    std::fs::write(
        &paths.settings,
        r#"{ "theme": { "mode": "dark", "dark": "Sized" } }"#,
    )
    .unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths.clone());
        cx.set_global(AppDirs {
            cache: data.path().join("cache"),
            data: data.path().to_path_buf(),
        });
    });
    let cx = open(cx);
    let side = cx.debug_bounds("workspace-sidebar").expect("sidebar");
    assert_eq!(side.left(), px(80.0), "the rail");
    assert_eq!(side.size.width, px(320.0));

    // The file changes: the open window follows it.
    std::fs::write(
        paths.themes_dir.join("sized.json"),
        THEME.replace("320", "360"),
    )
    .unwrap();
    cx.update(|_, cx| {
        parla::handle_change(
            cx,
            settings::ChangedFile::Theme(paths.themes_dir.join("sized.json")),
        )
    });
    cx.run_until_parked();
    let side = cx.debug_bounds("workspace-sidebar").expect("sidebar");
    assert_eq!(side.size.width, px(360.0));
}
