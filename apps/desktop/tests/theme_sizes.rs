//! A theme's `layout.*` sizes reach the drawn main window, and a width the
//! user set wins over the theme's.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, uid};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext,
    Window, point, px, size,
};
use parla::providers::ProviderRegistry;
use parla::removal::AppDirs;
use parla::root_view::RootView;
use parla::{ConfigBanner, titlebar};
use settings::{ChangedFile, ConfigPaths};
use store::{MemoryStore, Store};

const THEME: &str = r#"{ "name": "Sized", "themes": [ { "name": "Sized", "appearance": "dark",
    "style": { "layout.rail": 80, "layout.sidebar": 320 } } ] }"#;

fn open(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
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
    (view, cx)
}

/// Starts the app with `theme` as the selected dark theme.
fn start(cx: &mut TestAppContext, theme: &str) -> (tempfile::TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::create_dir_all(&paths.themes_dir).unwrap();
    std::fs::write(paths.themes_dir.join("sized.json"), theme).unwrap();
    std::fs::write(
        &paths.settings,
        r#"{ "theme": { "mode": "dark", "dark": "Sized" } }"#,
    )
    .unwrap();
    let data = dir.path().join("data");
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths.clone());
        cx.set_global(AppDirs {
            cache: data.join("cache"),
            data,
        });
    });
    (dir, paths)
}

/// Rewrites the theme file and reloads it, as the watcher does.
fn change_theme(cx: &mut TestAppContext, paths: &ConfigPaths, theme: &str) {
    let file = paths.themes_dir.join("sized.json");
    std::fs::write(&file, theme).unwrap();
    cx.update(|cx| parla::handle_change(cx, ChangedFile::Theme(file)));
    cx.run_until_parked();
}

fn warnings(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| cx.global::<ConfigBanner>().warnings.clone())
}

#[gpui::test]
async fn a_bad_size_reaches_the_warning_banner(cx: &mut TestAppContext) {
    let (_dir, paths) = start(cx, &THEME.replace("80", "500"));
    let bad = "theme Sized: layout.rail: 500 is outside 56 to 96, using 96";
    assert!(warnings(cx).iter().any(|w| w == bad), "{:?}", warnings(cx));

    // Another source's warning stays beside it, and after the theme is fixed.
    std::fs::write(&paths.keymap, "{").unwrap();
    cx.update(|cx| parla::handle_change(cx, ChangedFile::Keymap));
    let both = warnings(cx);
    assert_eq!(both.len(), 2, "{both:?}");
    change_theme(cx, &paths, THEME);
    let left = warnings(cx);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(!left.iter().any(|w| w == bad), "{left:?}");
}

/// The title bar is drawn on macOS only, so this view draws it everywhere.
struct Bar(Entity<RootView>);

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.0.update(cx, |v, cx| v.titlebar_actions(cx));
        titlebar::bar(actions, None, titlebar::WindowControls::MAC, px(1400.0), cx)
    }
}

/// [`THEME`] with a 56 px title bar.
fn tall_titlebar() -> String {
    THEME.replace(
        r#""layout.rail""#,
        r#""layout.titlebar": 56, "layout.rail""#,
    )
}

#[gpui::test]
async fn the_title_bar_takes_the_themes_height(cx: &mut TestAppContext) {
    let (_dir, paths) = start(cx, THEME);
    change_theme(cx, &paths, &tall_titlebar());
    let (view, cx) = open(cx);
    cx.draw(
        point(px(0.0), px(0.0)),
        size(px(1400.0), px(700.0)),
        |_, cx| cx.new(|_| Bar(view)).into_any_element(),
    );
    let bar = cx.debug_bounds("titlebar").expect("title bar");
    assert_eq!(bar.size.height, px(56.0));
}

#[gpui::test]
async fn the_window_buttons_follow_the_title_bar_height(cx: &mut TestAppContext) {
    let (_dir, paths) = start(cx, THEME);
    let mut lights = titlebar::Lights::default();
    assert_eq!(lights.moved(), None, "placed when the window opened");
    change_theme(cx, &paths, &tall_titlebar());
    // Centred in the taller bar, and moved once.
    assert_eq!(lights.moved().map(|at| at.y), Some(px(21.0)));
    assert_eq!(lights.moved(), None);
}
