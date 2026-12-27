use components::sidebar_resize::{DragPreview, STEP, SidebarWidth};
use gpui::px;
use themes::metrics::*;

fn w(v: f32) -> gpui::Pixels {
    px(v)
}

#[test]
fn default_is_the_token_width_and_open() {
    let s = SidebarWidth::default();
    assert_eq!(s.chosen(), layout_sidebar());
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
    assert_eq!(s.shown(w(1600.0), layout_rail()), w(0.0));
    s.reopen();
    assert!(!s.collapsed());
    assert_eq!(s.shown(w(1600.0), layout_rail()), w(320.0));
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
    assert_eq!(s.chosen(), layout_sidebar());
}

#[test]
fn step_moves_and_clamps() {
    let mut s = SidebarWidth::default();
    s.step(1);
    assert_eq!(s.chosen(), layout_sidebar() + STEP);
    s.step(-2);
    assert_eq!(s.chosen(), layout_sidebar() - STEP);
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
    assert_eq!(
        s.shown(vp, layout_rail()),
        vp - layout_rail() - LAYOUT_CENTER_MIN
    );
    assert_eq!(s.shown(w(300.0), layout_rail()), LAYOUT_SIDEBAR_MIN);
    assert_eq!(s.shown(w(2000.0), layout_rail()), LAYOUT_SIDEBAR_MAX);
}

#[test]
fn shown_gives_way_for_an_open_panel_down_to_the_minimum() {
    let mut s = SidebarWidth::default();
    s.end_drag(s.drag_to(w(480.0)));
    let reserved = layout_rail() + layout_detail_panel();
    // 1000 - 68 - 400 - 400 = 132: under the minimum, so the minimum.
    assert_eq!(s.shown(w(1000.0), reserved), LAYOUT_SIDEBAR_MIN);
    // 1200: 1200 - 68 - 400 - 400 = 332.
    assert_eq!(s.shown(w(1200.0), reserved), w(332.0));
    // No panel open: the full 480 fits.
    assert_eq!(s.shown(w(1200.0), layout_rail()), w(480.0));
}

#[test]
fn shown_without_a_rail_reserves_no_rail() {
    let mut s = SidebarWidth::default();
    s.end_drag(s.drag_to(w(480.0)));
    // 880 - 400 = 480 fits when nothing else is reserved.
    assert_eq!(s.shown(w(880.0), w(0.0)), w(480.0));
}

#[test]
fn commit_shown_makes_the_shown_width_the_chosen_one() {
    let mut s = SidebarWidth::default();
    s.end_drag(s.drag_to(w(480.0)));
    s.commit_shown(w(332.0));
    assert_eq!(s.chosen(), w(332.0));
    s.step(1);
    assert_eq!(s.chosen(), w(332.0) + STEP);
    // Closed: nothing to commit, the chosen width stays.
    let mut c = SidebarWidth::default();
    c.collapse();
    c.commit_shown(w(0.0));
    assert_eq!(c.chosen(), layout_sidebar());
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
        layout_sidebar()
    );
    assert_eq!(
        SidebarWidth::restore(f32::INFINITY, false).chosen(),
        layout_sidebar()
    );
}

#[test]
fn a_closed_handle_reports_no_width() {
    use components::sidebar_handle::SidebarHandle;
    let open = SidebarHandle {
        width: w(300.0),
        collapsed: false,
        dragging: false,
    };
    assert_eq!(open.accessible_value(), Some(w(300.0)));
    let closed = SidebarHandle {
        width: w(0.0),
        collapsed: true,
        dragging: false,
    };
    assert_eq!(closed.accessible_value(), None);
}
