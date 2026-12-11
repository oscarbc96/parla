use components::sidebar_resize::{DragPreview, STEP, SidebarWidth};
use gpui::px;
use themes::metrics::*;

fn w(v: f32) -> gpui::Pixels {
    px(v)
}

#[test]
fn default_is_the_token_width_and_open() {
    let s = SidebarWidth::default();
    assert_eq!(s.chosen(), LAYOUT_SIDEBAR);
    assert!(!s.collapsed());
}

#[test]
fn drag_changes_width() {
    let mut s = SidebarWidth::default();
    let p = s.drag_to(w(300.0));
    assert_eq!(p, DragPreview::Width(w(300.0)));
    s.end_drag(p);
    assert_eq!(s.chosen(), w(300.0));
    assert!(!s.collapsed());
}

#[test]
fn drag_clamps_at_min_and_max() {
    let s = SidebarWidth::default();
    assert_eq!(s.drag_to(w(130.0)), DragPreview::Width(LAYOUT_SIDEBAR_MIN));
    assert_eq!(s.drag_to(w(900.0)), DragPreview::Width(LAYOUT_SIDEBAR_MAX));
}

#[test]
fn drag_below_collapse_closes_and_reopen_restores_chosen() {
    let mut s = SidebarWidth::default();
    s.end_drag(s.drag_to(w(320.0)));
    let p = s.drag_to(w(80.0));
    assert_eq!(p, DragPreview::Collapsing);
    s.end_drag(p);
    assert!(s.collapsed());
    assert_eq!(s.chosen(), w(320.0));
    assert_eq!(s.shown(w(1600.0)), w(0.0));
    s.reopen();
    assert!(!s.collapsed());
    assert_eq!(s.shown(w(1600.0)), w(320.0));
}

#[test]
fn dragging_out_of_collapsed_uses_same_calls() {
    let mut s = SidebarWidth::default();
    s.collapse();
    assert_eq!(s.drag_to(w(60.0)), DragPreview::Collapsing);
    s.end_drag(s.drag_to(w(60.0)));
    assert!(s.collapsed());
    s.end_drag(s.drag_to(w(250.0)));
    assert!(!s.collapsed());
    assert_eq!(s.chosen(), w(250.0));
}

#[test]
fn reset_restores_default() {
    let mut s = SidebarWidth::default();
    s.end_drag(s.drag_to(w(400.0)));
    s.reset();
    assert_eq!(s.chosen(), LAYOUT_SIDEBAR);
}

#[test]
fn step_moves_and_clamps() {
    let mut s = SidebarWidth::default();
    s.step(1);
    assert_eq!(s.chosen(), LAYOUT_SIDEBAR + STEP);
    s.step(-2);
    assert_eq!(s.chosen(), LAYOUT_SIDEBAR - STEP);
    s.step(1000);
    assert_eq!(s.chosen(), LAYOUT_SIDEBAR_MAX);
    s.step(-1000);
    assert_eq!(s.chosen(), LAYOUT_SIDEBAR_MIN);
}

#[test]
fn toggle_flips_collapsed() {
    let mut s = SidebarWidth::default();
    s.toggle();
    assert!(s.collapsed());
    s.toggle();
    assert!(!s.collapsed());
}

#[test]
fn shown_caps_for_a_narrow_viewport_but_not_under_min() {
    let mut s = SidebarWidth::default();
    s.end_drag(s.drag_to(w(480.0)));
    let vp = w(800.0);
    assert_eq!(s.shown(vp), vp - LAYOUT_RAIL - LAYOUT_CENTER_MIN);
    assert_eq!(s.shown(w(300.0)), LAYOUT_SIDEBAR_MIN);
    assert_eq!(s.shown(w(2000.0)), LAYOUT_SIDEBAR_MAX);
}

#[test]
fn restore_clamps_garbage() {
    assert_eq!(
        SidebarWidth::restore(10.0, false).chosen(),
        LAYOUT_SIDEBAR_MIN
    );
    assert_eq!(
        SidebarWidth::restore(9999.0, true).chosen(),
        LAYOUT_SIDEBAR_MAX
    );
    assert!(SidebarWidth::restore(9999.0, true).collapsed());
    assert_eq!(
        SidebarWidth::restore(f32::NAN, false).chosen(),
        LAYOUT_SIDEBAR
    );
    assert_eq!(
        SidebarWidth::restore(f32::INFINITY, false).chosen(),
        LAYOUT_SIDEBAR
    );
}
