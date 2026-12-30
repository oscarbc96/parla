//! The sidebar's edge: dragging, clamping, double click, keys, closing and
//! reopening, and surviving a restart. Everything is driven through what is
//! drawn (the handle's bounds) and the real events.

use std::path::Path;
use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, uid};
use gpui::{
    Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, TestAppContext,
    VisualTestContext, point, px, size,
};
use parla::providers::ProviderRegistry;
use parla::removal::AppDirs;
use parla::root_view::RootView;
use parla::window_state::{SavedSidebar, load_panel_width, load_sidebar, main_path_in, track_main};
use settings::ConfigPaths;
use store::{MemoryStore, Store};
use themes::metrics::{
    LAYOUT_DETAIL_PANEL_MAX, LAYOUT_DETAIL_PANEL_MIN, LAYOUT_SIDEBAR_COLLAPSE, LAYOUT_SIDEBAR_MAX,
    LAYOUT_SIDEBAR_MIN, SPACE_6, layout_detail_panel, layout_rail, layout_sidebar,
};

fn init(cx: &mut TestAppContext, data: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let data = data.to_path_buf();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        // Panels and the sidebar move at once here; motion_panels tests them.
        cx.set_reduce_motion(true);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(AppDirs {
            cache: data.join("cache"),
            data,
        });
    });
    dir
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    data: &Path,
) -> (Entity<RootView>, &'a mut VisualTestContext) {
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let path = main_path_in(data);
    let (view, cx) = cx.add_window_view(move |window, cx| {
        track_main::<RootView>(path, window, cx);
        RootView::new(&registry, store, window, cx)
    });
    cx.simulate_resize(size(px(1200.0), px(700.0)));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    (view, cx)
}

fn sidebar_width(cx: &mut VisualTestContext) -> Option<Pixels> {
    cx.debug_bounds("workspace-sidebar").map(|b| b.size.width)
}

fn handle_center(cx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    cx.debug_bounds("sidebar-resize-handle")
        .expect("the handle is drawn")
        .center()
}

/// Presses the handle, moves the pointer to window x `x` in two steps and
/// releases there.
fn drag_to(cx: &mut VisualTestContext, x: f32) {
    let from = handle_center(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let to = point(px(x), from.y);
    for p in [point(from.x + px(6.0), from.y), to] {
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}

fn near(a: Pixels, b: Pixels) -> bool {
    (f32::from(a) - f32::from(b)).abs() <= 1.0
}

fn width_after_drag_to(cx: &mut VisualTestContext, x: f32) -> Pixels {
    drag_to(cx, x);
    sidebar_width(cx).expect("open")
}

#[gpui::test]
async fn dragging_the_handle_changes_the_width(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    assert!(near(sidebar_width(cx).unwrap(), layout_sidebar()));
    let w = width_after_drag_to(cx, 68.0 + 320.0);
    assert!(near(w, px(320.0)), "{w:?}");
    assert!(near(
        view.read_with(cx, |v, cx| v.sidebar_width(cx).chosen()),
        px(320.0)
    ));
}

#[gpui::test]
async fn the_preview_follows_the_pointer_before_release(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    let from = handle_center(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(from.x + px(6.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(
        point(px(68.0 + 300.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(
        near(sidebar_width(cx).unwrap(), px(300.0)),
        "live while held"
    );
    cx.simulate_mouse_up(
        point(px(68.0 + 300.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
}

#[gpui::test]
async fn the_width_clamps_at_min_and_max(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    let wide = width_after_drag_to(cx, 1100.0);
    assert!(near(wide, LAYOUT_SIDEBAR_MAX), "{wide:?}");
    // Between the collapse threshold and the minimum: the minimum.
    let x = f32::from(layout_rail() + LAYOUT_SIDEBAR_COLLAPSE) + 10.0;
    let narrow = width_after_drag_to(cx, x);
    assert!(near(narrow, LAYOUT_SIDEBAR_MIN), "{narrow:?}");
}

#[gpui::test]
async fn a_double_click_resets_to_the_default(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    width_after_drag_to(cx, 68.0 + 400.0);
    let at = handle_center(cx);
    for count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
        });
    }
    assert!(near(sidebar_width(cx).unwrap(), layout_sidebar()));
}

#[gpui::test]
async fn dragging_under_the_threshold_previews_then_closes_and_toggle_reopens(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    width_after_drag_to(cx, 68.0 + 330.0);
    let from = handle_center(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(from.x - px(6.0), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    let low = point(layout_rail() + LAYOUT_SIDEBAR_COLLAPSE - px(20.0), from.y);
    cx.simulate_mouse_move(low, MouseButton::Left, Modifiers::none());
    assert!(sidebar_width(cx).is_none(), "the drag previews the close");
    assert!(
        !view.read_with(cx, |v, cx| v.sidebar_width(cx).collapsed()),
        "not yet"
    );
    cx.simulate_mouse_up(low, MouseButton::Left, Modifiers::none());
    assert!(sidebar_width(cx).is_none());
    assert!(view.read_with(cx, |v, cx| v.sidebar_width(cx).collapsed()));
    // Back above the threshold during the preview shows it again.
    cx.dispatch_action(parla::actions::ToggleSidebar);
    assert!(
        near(sidebar_width(cx).unwrap(), px(330.0)),
        "the last width"
    );
}

#[gpui::test]
async fn dragging_the_rail_edge_out_reopens_a_closed_sidebar(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    cx.dispatch_action(parla::actions::ToggleSidebar);
    assert!(sidebar_width(cx).is_none());
    let w = width_after_drag_to(cx, 68.0 + 300.0);
    assert!(near(w, px(300.0)), "{w:?}");
}

#[gpui::test]
async fn arrow_keys_on_the_focused_handle_step_the_width(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    let at = handle_center(cx);
    cx.simulate_click(at, Modifiers::none());
    cx.simulate_keystrokes("right");
    assert!(near(sidebar_width(cx).unwrap(), layout_sidebar() + SPACE_6));
    cx.simulate_keystrokes("left left");
    assert!(near(sidebar_width(cx).unwrap(), layout_sidebar() - SPACE_6));
    cx.simulate_keystrokes("end");
    assert!(near(sidebar_width(cx).unwrap(), LAYOUT_SIDEBAR_MAX));
    cx.simulate_keystrokes("home");
    assert!(near(sidebar_width(cx).unwrap(), LAYOUT_SIDEBAR_MIN));
}

#[gpui::test]
async fn the_rail_control_closes_and_reopens(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    let b = cx.debug_bounds("sidebar-toggle").expect("in the rail");
    assert!(b.right() <= layout_rail(), "inside the rail");
    cx.simulate_click(b.center(), Modifiers::none());
    assert!(sidebar_width(cx).is_none());
    let b = cx.debug_bounds("sidebar-toggle").expect("still there");
    cx.simulate_click(b.center(), Modifiers::none());
    assert!(near(sidebar_width(cx).unwrap(), layout_sidebar()));
}

#[gpui::test]
async fn width_and_closed_state_survive_a_restart(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let path = main_path_in(data.path());
    {
        let _d = init(cx, data.path());
        let (_view, vcx) = open(cx, data.path());
        width_after_drag_to(vcx, 68.0 + 350.0);
        let saved = load_sidebar(&path).expect("written when the drag ended");
        assert_eq!(
            saved,
            SavedSidebar {
                width: Some(350.0),
                collapsed: false
            }
        );
        vcx.dispatch_action(parla::actions::ToggleSidebar);
        let saved = load_sidebar(&path).unwrap();
        assert_eq!(
            saved,
            SavedSidebar {
                width: Some(350.0),
                collapsed: true
            }
        );
    }
}

#[gpui::test]
async fn a_new_window_starts_from_the_saved_sidebar(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    // Saved by an earlier run.
    {
        let (_view, vcx) = open(cx, data.path());
        width_after_drag_to(vcx, 68.0 + 410.0);
    }
    let (view, vcx) = open(cx, data.path());
    assert!(near(
        view.read_with(vcx, |v, cx| v.sidebar_width(cx).chosen()),
        px(410.0)
    ));
    assert!(near(sidebar_width(vcx).unwrap(), px(410.0)));
}

#[gpui::test]
async fn the_handle_is_a_labelled_splitter(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    let handle = cx.debug_bounds("sidebar-resize-handle").unwrap();
    let side = cx.debug_bounds("workspace-sidebar").unwrap();
    // It straddles the sidebar's right border.
    assert!(handle.left() < side.right() && handle.right() > side.right());
    assert!(cx.debug_bounds("sidebar-announcement").is_some());
}

#[gpui::test]
async fn closing_and_opening_are_announced_not_dragging(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    assert_eq!(view.read_with(cx, |v, _| v.sidebar_announcement()), None);
    width_after_drag_to(cx, 68.0 + 300.0);
    assert_eq!(view.read_with(cx, |v, _| v.sidebar_announcement()), None);
    cx.dispatch_action(parla::actions::ToggleSidebar);
    assert_eq!(
        view.read_with(cx, |v, _| v.sidebar_announcement()),
        Some(false)
    );
    cx.dispatch_action(parla::actions::ToggleSidebar);
    assert_eq!(
        view.read_with(cx, |v, _| v.sidebar_announcement()),
        Some(true)
    );
}

/// Presses the handle and moves to window x `x` (held), without releasing.
fn hold_at(cx: &mut VisualTestContext, x: f32) -> gpui::Point<Pixels> {
    let from = handle_center(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let to = point(px(x), from.y);
    for p in [point(from.x + px(6.0), from.y), to] {
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    to
}

#[gpui::test]
async fn a_release_outside_the_window_ends_the_drag_and_commits_once(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    hold_at(cx, 68.0 + 320.0);
    assert!(view.read_with(cx, |v, _| v.sidebar_drag().is_some()));
    cx.simulate_mouse_up(
        point(px(-40.0), px(10.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(
        view.read_with(cx, |v, _| v.sidebar_drag().is_none()),
        "the drag ended"
    );
    assert!(near(
        view.read_with(cx, |v, cx| v.sidebar_width(cx).chosen()),
        px(320.0)
    ));
    assert!(
        !cx.update(|_, cx| cx.has_active_drag()),
        "no drag left in gpui"
    );
    // Moving on does not resize: the drag is over.
    cx.simulate_mouse_move(point(px(500.0), px(300.0)), None, Modifiers::none());
    assert!(near(sidebar_width(cx).unwrap(), px(320.0)));
}

#[gpui::test]
async fn a_release_over_an_overlay_ends_the_drag(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    hold_at(cx, 68.0 + 300.0);
    // A modal opens under the pointer while the button is held.
    cx.update(|window, cx| view.update(cx, |v, cx| v.open_quick_switcher(window, cx)));
    let at = point(px(600.0), px(200.0));
    cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert!(view.read_with(cx, |v, _| v.sidebar_drag().is_none()));
    assert!(!cx.update(|_, cx| cx.has_active_drag()));
}

#[gpui::test]
async fn a_move_with_no_button_clears_the_drag_so_a_later_press_does_not_resize(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    hold_at(cx, 68.0 + 320.0);
    // The release was lost (outside the window); the pointer comes back.
    cx.simulate_mouse_move(point(px(700.0), px(300.0)), None, Modifiers::none());
    assert!(view.read_with(cx, |v, _| v.sidebar_drag().is_none()));
    assert!(
        !cx.update(|_, cx| cx.has_active_drag()),
        "gpui's drag is gone too"
    );
    // A press and move anywhere else leaves the width alone.
    let before = sidebar_width(cx).unwrap();
    cx.simulate_mouse_down(
        point(px(900.0), px(300.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(
        point(px(950.0), px(300.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_up(
        point(px(950.0), px(300.0)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(near(sidebar_width(cx).unwrap(), before));
}

#[gpui::test]
async fn the_edge_keeps_the_grab_offset_inside_the_handle(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (_view, cx) = open(cx, data.path());
    let start = sidebar_width(cx).unwrap();
    let grab = handle_center(cx);
    // Grab 3 px right of the edge, move 40 px: the edge moves 40 px.
    let down = point(grab.x + px(3.0), grab.y);
    cx.simulate_mouse_down(down, MouseButton::Left, Modifiers::none());
    for dx in [6.0, 40.0] {
        cx.simulate_mouse_move(
            point(down.x + px(dx), down.y),
            MouseButton::Left,
            Modifiers::none(),
        );
    }
    let live = sidebar_width(cx).unwrap();
    cx.simulate_mouse_up(
        point(down.x + px(40.0), down.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(near(live, start + px(40.0)), "{live:?} from {start:?}");
}

#[gpui::test]
async fn a_double_click_on_a_closed_sidebar_reopens_it_at_the_default(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    width_after_drag_to(cx, 68.0 + 400.0);
    cx.dispatch_action(parla::actions::ToggleSidebar);
    assert!(sidebar_width(cx).is_none());
    let at = handle_center(cx);
    for count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
        });
    }
    assert!(!view.read_with(cx, |v, cx| v.sidebar_width(cx).collapsed()));
    assert!(near(sidebar_width(cx).unwrap(), layout_sidebar()));
}

#[gpui::test]
async fn an_open_panel_takes_room_but_neither_edge_freezes(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    open_details(cx, &view, 1000.0);
    // 1000 - 68 - 320 (panel minimum) - 320 (timeline) is the sidebar's room.
    let w = width_after_drag_to(cx, 1000.0);
    assert!(near(w, px(292.0)), "{w:?}");
    assert!(near(panel_width(cx), LAYOUT_DETAIL_PANEL_MIN));
    let w = width_after_drag_to(cx, 68.0 + 220.0);
    assert!(near(w, px(220.0)), "{w:?}");
    // 1000 - 68 - 220 - 320: the panel takes what the sidebar gave back.
    assert!(near(panel_width(cx), px(392.0)), "{:?}", panel_width(cx));
}

/// PAR-153: in a 960 px window with a thread or details open the sidebar was
/// stuck at its minimum, so dragging its edge did nothing.
#[gpui::test]
async fn the_sidebar_resizes_in_a_narrow_window_with_a_panel_open(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    open_details(cx, &view, 960.0);
    let w = width_after_drag_to(cx, 68.0 + 210.0);
    assert!(near(w, px(210.0)), "{w:?}");
    let w = width_after_drag_to(cx, 68.0 + 240.0);
    assert!(near(w, px(240.0)), "{w:?}");
}

#[gpui::test]
async fn dragging_the_panel_edge_resizes_it_clamped_and_persisted(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    open_details(cx, &view, 1600.0);
    assert!(near(panel_width(cx), layout_detail_panel()));
    drag_panel_to(cx, 1600.0 - 500.0);
    assert!(near(panel_width(cx), px(500.0)), "{:?}", panel_width(cx));
    drag_panel_to(cx, 100.0);
    assert!(near(panel_width(cx), LAYOUT_DETAIL_PANEL_MAX));
    drag_panel_to(cx, 1590.0);
    assert!(near(panel_width(cx), LAYOUT_DETAIL_PANEL_MIN));
    drag_panel_to(cx, 1600.0 - 450.0);
    let saved = load_panel_width(&main_path_in(data.path()));
    assert_eq!(saved, Some(450.0));

    // A restart reads it back.
    let (view, cx) = open(cx, data.path());
    open_details(cx, &view, 1600.0);
    assert!(near(panel_width(cx), px(450.0)), "{:?}", panel_width(cx));
}

#[gpui::test]
async fn the_panel_handle_takes_keys_and_a_double_click(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    open_details(cx, &view, 1600.0);
    let at = panel_handle_center(cx);
    cx.simulate_click(at, Modifiers::none());
    // The edge is on the panel's left: left widens it.
    cx.simulate_keystrokes("left");
    assert!(near(panel_width(cx), layout_detail_panel() + SPACE_6));
    cx.simulate_keystrokes("right right");
    assert!(near(panel_width(cx), layout_detail_panel() - SPACE_6));
    let at = panel_handle_center(cx);
    for count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: count,
        });
    }
    assert!(near(panel_width(cx), layout_detail_panel()));
}

fn open_details(cx: &mut VisualTestContext, view: &Entity<RootView>, window_width: f32) {
    cx.simulate_resize(size(px(window_width), px(700.0)));
    cx.update(|window, cx| view.update(cx, |v, cx| v.toggle_details(window, cx)));
    cx.run_until_parked();
}

fn panel_width(cx: &mut VisualTestContext) -> Pixels {
    cx.debug_bounds("side-panel")
        .expect("the panel is open")
        .size
        .width
}

fn panel_handle_center(cx: &mut VisualTestContext) -> gpui::Point<Pixels> {
    cx.debug_bounds("side-panel-resize-handle")
        .expect("the panel's handle is drawn")
        .center()
}

fn drag_panel_to(cx: &mut VisualTestContext, x: f32) {
    let from = panel_handle_center(cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let to = point(px(x), from.y);
    for p in [point(from.x - px(6.0), from.y), to] {
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}

#[gpui::test]
async fn stepping_starts_from_the_shown_width_when_the_window_limits_it(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (view, cx) = open(cx, data.path());
    view.update(cx, |v, cx| {
        v.set_sidebar_for_test(
            components::sidebar_resize::SidebarWidth::restore(480.0, false),
            cx,
        );
    });
    cx.simulate_resize(size(px(900.0), px(700.0)));
    cx.run_until_parked();
    // 900 - 68 - 400 = 432 shown of the 480 chosen.
    let shown = sidebar_width(cx).unwrap();
    assert!(near(shown, px(432.0)), "{shown:?}");
    let at = handle_center(cx);
    cx.simulate_click(at, Modifiers::none());
    cx.simulate_keystrokes("left");
    assert!(near(sidebar_width(cx).unwrap(), shown - SPACE_6));
}

#[gpui::test]
async fn windows_share_one_sidebar(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let _d = init(cx, data.path());
    let (first, _) = open(cx, data.path());
    let (second, cx) = open(cx, data.path());
    assert!(sidebar_width(cx).is_some());
    first.update(cx, |v, cx| v.toggle_sidebar(cx));
    cx.run_until_parked();
    assert!(second.read_with(cx, |v, cx| v.sidebar_width(cx).collapsed()));
    assert!(
        sidebar_width(cx).is_none(),
        "the other window repaints closed"
    );
    second.update(cx, |v, cx| v.toggle_sidebar(cx));
    cx.run_until_parked();
    assert!(!first.read_with(cx, |v, cx| v.sidebar_width(cx).collapsed()));
}
