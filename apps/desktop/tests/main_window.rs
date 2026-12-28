//! The main window's saved size and position: clamped to a visible display,
//! written once after a move or resize ends.

use std::time::Duration;

use gpui::{Bounds, TestAppContext, VisualTestContext, point, px, size};
use parla::window_state::{
    DisplayInfo, MainWindow, SavedMain, SavedSidebar, clamp_to_display, load_main, load_mains,
    load_sidebar, main_path_in, restore_display, save_main, save_mains, set_sidebar, track_main,
};

fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui::Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

const MIN: gpui::Size<gpui::Pixels> = gpui::Size {
    width: px(400.0),
    height: px(300.0),
};

fn disp(uuid: &str, w: f32, h: f32) -> DisplayInfo {
    DisplayInfo {
        uuid: Some(uuid.into()),
        visible: b(0.0, 0.0, w, h),
    }
}

#[test]
fn bounds_on_the_display_are_kept() {
    let v = b(0.0, 0.0, 1920.0, 1080.0);
    let saved = b(100.0, 80.0, 1200.0, 800.0);
    assert_eq!(clamp_to_display(saved, v, MIN), Some(saved));
}

#[test]
fn reopens_on_the_saved_display_with_per_display_coordinates() {
    // Every display starts at 0,0: the saved bounds are relative to its own.
    let d = [disp("main", 1920.0, 1080.0), disp("side", 1440.0, 900.0)];
    let (i, picked) = restore_display(Some("side"), &d, 0).unwrap();
    assert_eq!(i, 1);
    let saved = b(200.0, 50.0, 1000.0, 700.0);
    assert_eq!(clamp_to_display(saved, picked.visible, MIN), Some(saved));
    // Clamped against that display only: too big for it, so it shrinks, even
    // though the primary would hold it.
    let big = b(100.0, 40.0, 1800.0, 1000.0);
    assert_eq!(
        clamp_to_display(big, picked.visible, MIN),
        Some(b(0.0, 0.0, 1440.0, 900.0))
    );
}

#[test]
fn a_gone_display_falls_back_to_the_primary() {
    let d = [disp("main", 1920.0, 1080.0), disp("side", 1440.0, 900.0)];
    assert_eq!(restore_display(Some("unplugged"), &d, 0).unwrap().0, 0);
    assert_eq!(restore_display(None, &d, 1).unwrap().0, 1);
    assert!(restore_display(Some("x"), &[], 0).is_none());
}

#[test]
fn partly_off_screen_is_moved_in_and_oversize_shrinks() {
    let v = b(0.0, 0.0, 1440.0, 900.0);
    let saved = b(1000.0, 700.0, 800.0, 600.0);
    assert_eq!(
        clamp_to_display(saved, v, MIN),
        Some(b(640.0, 300.0, 800.0, 600.0))
    );
    let saved = b(-50.0, -20.0, 3000.0, 2000.0);
    assert_eq!(clamp_to_display(saved, v, MIN), Some(v));
    // Only a sliver on the display: not reachable, so not restored.
    assert_eq!(
        clamp_to_display(b(1400.0, 100.0, 800.0, 600.0), v, MIN),
        None
    );
}

#[test]
fn saved_window_round_trips_and_garbage_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = main_path_in(dir.path());
    assert_eq!(load_main(&path), None);
    let saved = MainWindow {
        bounds: b(10.0, 20.0, 1100.0, 750.0),
        display: Some("side".into()),
    };
    save_main(&path, &saved).unwrap();
    assert_eq!(load_main(&path), Some(saved));
    std::fs::write(&path, b"not json").unwrap();
    assert_eq!(load_main(&path), None);
}

#[gpui::test]
async fn bounds_are_written_once_after_the_window_stops_moving(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = main_path_in(dir.path());
    let p = path.clone();
    let w = cx.add_window(move |window, cx| {
        track_main::<Probe>(p, window, cx);
        Probe
    });
    let vcx = VisualTestContext::from_window(w.into(), cx);
    for width in [900.0, 950.0, 1000.0] {
        vcx.simulate_resize(size(px(width), px(700.0)));
        vcx.executor().advance_clock(Duration::from_millis(100));
    }
    assert!(!path.exists(), "nothing is written while the drag goes on");
    vcx.executor().advance_clock(Duration::from_millis(600));
    vcx.run_until_parked();
    let saved = load_main(&path).expect("written after the window rested");
    assert_eq!(saved.bounds.size, size(px(1000.0), px(700.0)));
}

struct Probe;
impl gpui::Render for Probe {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::Empty
    }
}

#[gpui::test]
async fn a_pending_save_is_flushed_when_the_window_is_released(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = main_path_in(dir.path());
    let p = path.clone();
    let w = cx.add_window(move |window, cx| {
        track_main::<Probe>(p, window, cx);
        Probe
    });
    let mut vcx = VisualTestContext::from_window(w.into(), cx);
    vcx.simulate_resize(size(px(900.0), px(650.0)));
    assert!(!path.exists(), "still inside the quiet period");
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    let saved = load_main(&path).expect("flushed on close");
    assert_eq!(saved.bounds.size, size(px(900.0), px(650.0)));
}

// Every main window comes back after a restart (`windows.restore`): two app
// lifetimes over the same data dir, with `FakeProvider` accounts.

mod restore_all {
    use super::b;
    use crate::support::*;
    use gpui::{
        AnyWindowHandle, Bounds, Pixels, TestAppContext, VisualTestContext, WindowHandle, px, size,
    };
    use parla::root_view::RootView;
    use parla::window_state::{MainWindow, SavedMain, load_mains, main_path_in, save_mains};
    use parla::workspaces::{Workspaces, WorkspacesHandle};
    use settings::{ConfigPaths, WorkspaceKey};

    /// One app lifetime: settings from `settings_json`, the env's data dir.
    fn launch(cx: &mut TestAppContext, e: &Env, settings_json: &str) -> gpui::Entity<Workspaces> {
        let config = e.dir.path().join("config-launch");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("settings.json"), settings_json).unwrap();
        let (data, cache) = (e.data.clone(), e.cache.clone());
        cx.update(|cx| {
            parla::init_without_watcher(cx, ConfigPaths::at(&config));
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
            cx.set_global(parla::removal::AppDirs { data, cache });
        });
        let w = workspaces(cx, e);
        let h = w.clone();
        cx.update(|cx| cx.set_global(WorkspacesHandle(h)));
        w
    }

    /// What the app does at start: opens the saved main windows.
    fn start(cx: &mut TestAppContext) -> Option<WindowHandle<RootView>> {
        let front = std::rc::Rc::new(std::cell::Cell::new(None));
        let sink = front.clone();
        cx.update(|cx| parla::main_window::open_saved(true, cx, move |w, _| sink.set(w)));
        settle(cx);
        front.get()
    }

    /// The main windows, front first, with the workspace each shows.
    fn mains(
        cx: &mut TestAppContext,
        w: &gpui::Entity<Workspaces>,
    ) -> Vec<(AnyWindowHandle, String)> {
        let handles: Vec<AnyWindowHandle> = cx.update(|cx| cx.windows());
        let mut out = Vec::new();
        let order: Vec<gpui::WindowId> =
            w.read_with(cx, |w, _| w.main_window_order().map(|(id, _)| id).collect());
        for id in order {
            let h = *handles.iter().find(|h| h.window_id() == id).unwrap();
            let ws = w.read_with(cx, |w, _| w.shown_in(id).cloned()).unwrap();
            out.push((h, ws.id.0));
        }
        out
    }

    fn bounds_of(cx: &mut TestAppContext, h: AnyWindowHandle) -> Bounds<Pixels> {
        cx.update(|cx| h.update(cx, |_, window, _| window.bounds()).unwrap())
    }

    fn saved(ws: Option<WorkspaceKey>, bounds: Bounds<Pixels>) -> SavedMain {
        SavedMain {
            workspace: ws,
            window: MainWindow {
                bounds,
                display: None,
            },
        }
    }

    #[gpui::test]
    async fn two_new_windows_for_one_workspace_in_one_turn_open_one(cx: &mut TestAppContext) {
        let e = env(cx, "{}");
        let w = launch(cx, &e, "{}");
        start(cx).expect("a first launch opens one window");
        cx.update(|cx| {
            parla::main_window::open_new(Some(key("w2")), cx);
            parla::main_window::open_new(Some(key("w2")), cx);
        });
        settle(cx);
        assert_eq!(mains(cx, &w).len(), 2, "the first plus one for w2");
    }

    #[gpui::test]
    async fn two_main_windows_come_back_on_their_workspaces_and_bounds(cx: &mut TestAppContext) {
        let e = env(cx, "{}");
        let w = launch(cx, &e, "{}");
        start(cx).expect("a first launch opens one window");
        cx.update(|cx| parla::main_window::open_new(Some(key("w2")), cx));
        settle(cx);
        let before = mains(cx, &w);
        assert_eq!(before.len(), 2);
        for (h, width) in before.iter().map(|(h, _)| *h).zip([1000.0, 900.0]) {
            let vcx = VisualTestContext::from_window(h, cx);
            vcx.simulate_resize(size(px(width), px(700.0)));
        }
        settle(cx);
        let before: Vec<(String, Bounds<Pixels>)> = before
            .into_iter()
            .map(|(h, ws)| (ws, bounds_of(cx, h)))
            .collect();
        assert_eq!(before[0].0, "w2", "the newer window is in front");
        // Quit: the windows close after the quit hooks ran.
        cx.quit();
        let file = load_mains(&main_path_in(&e.data));
        assert_eq!(file.len(), 2, "both windows saved at quit");

        let mut cx2 = cx.new_app();
        let w = launch(&mut cx2, &e, "{}");
        let front = start(&mut cx2).expect("windows restored");
        let after: Vec<(String, Bounds<Pixels>)> = mains(&mut cx2, &w)
            .into_iter()
            .map(|(h, ws)| (ws, bounds_of(&mut cx2, h)))
            .collect();
        assert_eq!(after, before, "same workspaces, bounds and front order");
        assert_eq!(
            Some(front.window_id()),
            w.read_with(&cx2, |w, _| w.front_window().map(|h| h.window_id()))
        );
        cx2.quit();
    }

    #[gpui::test]
    async fn a_removed_workspace_and_a_duplicate_are_skipped(cx: &mut TestAppContext) {
        let e = env(cx, "{}");
        save_mains(
            &main_path_in(&e.data),
            &[
                saved(
                    Some(WorkspaceKey::new("fake", "gone")),
                    b(10.0, 10.0, 900.0, 600.0),
                ),
                saved(Some(key("w2")), b(20.0, 20.0, 1000.0, 700.0)),
                saved(Some(key("w2")), b(40.0, 40.0, 1000.0, 700.0)),
            ],
        )
        .unwrap();
        let w = launch(cx, &e, "{}");
        start(cx).unwrap();
        let open = mains(cx, &w);
        assert_eq!(open.len(), 1, "one window: gone skipped, w2 once");
        assert_eq!(open[0].1, "w2");
        assert_eq!(bounds_of(cx, open[0].0), b(20.0, 20.0, 1000.0, 700.0));
    }

    #[gpui::test]
    async fn the_single_window_file_still_restores_the_first_window(cx: &mut TestAppContext) {
        let e = env(cx, "{}");
        // The file as earlier versions wrote it.
        std::fs::write(
            main_path_in(&e.data),
            br#"{"bounds":{"x":30.0,"y":40.0,"width":1100.0,"height":750.0},"display":null}"#,
        )
        .unwrap();
        let w = launch(cx, &e, "{}");
        start(cx).unwrap();
        let open = mains(cx, &w);
        assert_eq!(open.len(), 1);
        assert_eq!(bounds_of(cx, open[0].0), b(30.0, 40.0, 1100.0, 750.0));
    }

    #[gpui::test]
    async fn restore_off_opens_one_default_window(cx: &mut TestAppContext) {
        let e = env(cx, "{}");
        save_mains(
            &main_path_in(&e.data),
            &[
                saved(Some(key("w1")), b(20.0, 20.0, 1000.0, 700.0)),
                saved(Some(key("w2")), b(40.0, 40.0, 1000.0, 700.0)),
            ],
        )
        .unwrap();
        let off = r#"{ "windows": { "restore": false } }"#;
        let w = launch(cx, &e, off);
        start(cx).unwrap();
        let open = mains(cx, &w);
        assert_eq!(open.len(), 1, "only one main window");
        assert_eq!(
            bounds_of(cx, open[0].0).size,
            size(
                themes::metrics::LAYOUT_WINDOW_WIDTH,
                themes::metrics::LAYOUT_WINDOW_HEIGHT
            ),
            "the default size, not a saved one"
        );
    }

    #[test]
    fn the_list_round_trips_and_keeps_the_first_window_for_older_versions() {
        let dir = tempfile::tempdir().unwrap();
        let path = main_path_in(dir.path());
        let list = vec![
            saved(Some(key("w2")), b(20.0, 20.0, 1000.0, 700.0)),
            saved(Some(key("w1")), b(40.0, 40.0, 900.0, 600.0)),
        ];
        save_mains(&path, &list).unwrap();
        assert_eq!(load_mains(&path), list);
        // An older version reads the front window from the same file.
        assert_eq!(
            parla::window_state::load_main(&path).map(|m| m.bounds),
            Some(b(20.0, 20.0, 1000.0, 700.0))
        );
    }
}

mod sidebar_file {
    use super::*;

    fn main_at(x: f32) -> SavedMain {
        SavedMain {
            workspace: None,
            window: MainWindow {
                bounds: b(x, 10.0, 900.0, 600.0),
                display: None,
            },
        }
    }

    fn sb(width: f32, collapsed: bool) -> SavedSidebar {
        SavedSidebar {
            width: Some(width),
            collapsed,
        }
    }

    #[gpui::test]
    async fn sidebar_width_and_collapsed_round_trip(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = main_path_in(dir.path());
        let p = path.clone();
        let w = cx.add_window(move |window, cx| {
            track_main::<Probe>(p, window, cx);
            Probe
        });
        let mut vcx = VisualTestContext::from_window(w.into(), cx);
        vcx.simulate_resize(size(px(900.0), px(650.0)));
        vcx.update(|_, cx| set_sidebar(sb(312.0, true), cx));
        let got = load_sidebar(&path).expect("written at once");
        assert_eq!((got.width, got.collapsed), (Some(312.0), true));
        assert_eq!(load_mains(&path).len(), 1, "the windows list stays");
    }

    #[test]
    fn a_file_without_sidebar_loads_none_and_keeps_its_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = main_path_in(dir.path());
        std::fs::write(
            &path,
            r#"{"bounds":{"x":1,"y":2,"width":900,"height":600},"display":null}"#,
        )
        .unwrap();
        assert!(load_sidebar(&path).is_none());
        assert_eq!(load_mains(&path).len(), 1);
    }

    #[test]
    fn a_malformed_sidebar_keeps_the_windows_and_a_partial_one_gets_the_default_width() {
        let dir = tempfile::tempdir().unwrap();
        let path = main_path_in(dir.path());
        let file = |sidebar: &str| {
            format!(
                r#"{{"bounds":{{"x":1,"y":2,"width":900,"height":600}},"display":null,"sidebar":{sidebar}}}"#
            )
        };
        for bad in [
            r#"{"width":"wide"}"#,
            "42",
            r#"[1,2]"#,
            r#"{"width":1,"collapsed":"yes"}"#,
        ] {
            std::fs::write(&path, file(bad)).unwrap();
            assert!(load_sidebar(&path).is_none(), "{bad}");
            assert_eq!(load_mains(&path).len(), 1, "{bad}: the window list stays");
        }
        std::fs::write(&path, file(r#"{"collapsed":true}"#)).unwrap();
        let got = load_sidebar(&path).expect("a missing width is the default");
        assert_eq!((got.width, got.collapsed), (None, true));
        assert_eq!(load_mains(&path).len(), 1);
    }

    #[gpui::test]
    async fn save_mains_after_a_sidebar_was_set_keeps_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = main_path_in(dir.path());
        let p = path.clone();
        let w = cx.add_window(move |window, cx| {
            track_main::<Probe>(p, window, cx);
            Probe
        });
        let mut vcx = VisualTestContext::from_window(w.into(), cx);
        vcx.simulate_resize(size(px(900.0), px(650.0)));
        vcx.update(|_, cx| set_sidebar(sb(280.0, false), cx));
        save_mains(&path, &[main_at(5.0), main_at(50.0)]).unwrap();
        let got = load_sidebar(&path).expect("kept");
        assert_eq!((got.width, got.collapsed), (Some(280.0), false));
        assert_eq!(load_mains(&path).len(), 2);
    }

    #[gpui::test]
    async fn a_later_window_write_keeps_the_sidebar_and_a_new_tracker_loads_it(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = main_path_in(dir.path());
        save_mains(&path, &[main_at(5.0)]).unwrap();
        let p = path.clone();
        let w = cx.add_window(move |window, cx| {
            track_main::<Probe>(p, window, cx);
            Probe
        });
        let mut vcx = VisualTestContext::from_window(w.into(), cx);
        vcx.update(|_, cx| set_sidebar(sb(400.0, true), cx));
        vcx.simulate_resize(size(px(1000.0), px(700.0)));
        vcx.executor().advance_clock(Duration::from_millis(700));
        vcx.run_until_parked();
        assert_eq!(load_sidebar(&path).and_then(|s| s.width), Some(400.0));
    }
}
