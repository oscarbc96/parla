//! The region selection overlay (PAR-053): the pure model and the view.

use std::cell::RefCell;
use std::rc::Rc;

use components::{
    ArrowDir, Handle, MIN_REGION_POINTS, RegionCursor, RegionInput as I, RegionOutcome as O,
    RegionOverlay, RegionOverlayEvent, RegionSelection, ShareRect,
};
use gpui::{Modifiers, TestAppContext};

fn r(x: u32, y: u32, width: u32, height: u32) -> ShareRect {
    ShareRect {
        x,
        y,
        width,
        height,
    }
}

fn sel(initial: Option<ShareRect>) -> RegionSelection {
    RegionSelection::new(1000, 600, initial)
}

fn drag(s: &mut RegionSelection, from: (f32, f32), to: (f32, f32)) {
    s.apply(I::Down(from.0, from.1));
    s.apply(I::Move(to.0, to.1));
    s.apply(I::Up);
}

#[test]
fn a_drag_from_nothing_makes_a_rect_in_every_direction() {
    for (from, to) in [
        ((100.0, 100.0), (300.0, 250.0)),
        ((300.0, 250.0), (100.0, 100.0)),
        ((300.0, 100.0), (100.0, 250.0)),
        ((100.0, 250.0), (300.0, 100.0)),
    ] {
        let mut s = sel(None);
        assert_eq!(s.apply(I::Down(from.0, from.1)), O::None);
        assert_eq!(s.apply(I::Move(to.0, to.1)), O::Changed);
        // The release ends the drag, which brings the toolbar back.
        assert_eq!(s.apply(I::Up), O::Changed);
        assert_eq!(s.apply(I::Up), O::None, "no drag is on");
        assert_eq!(s.rect(), Some(r(100, 100, 200, 150)), "{from:?} to {to:?}");
    }
}

#[test]
fn a_drag_is_clamped_to_the_display() {
    let mut s = sel(None);
    drag(&mut s, (900.0, 500.0), (5000.0, 5000.0));
    assert_eq!(s.rect(), Some(r(900, 500, 100, 100)));
    let mut s = sel(None);
    drag(&mut s, (100.0, 100.0), (-50.0, -50.0));
    assert_eq!(s.rect(), Some(r(0, 0, 100, 100)));
    let mut s = sel(None);
    drag(&mut s, (-20.0, 700.0), (1200.0, -20.0));
    assert_eq!(s.rect(), Some(r(0, 0, 1000, 600)));
}

#[test]
fn a_drag_keeps_the_minimum_side() {
    let mut s = sel(None);
    drag(&mut s, (100.0, 100.0), (105.0, 102.0));
    assert_eq!(
        s.rect(),
        Some(r(100, 100, MIN_REGION_POINTS, MIN_REGION_POINTS))
    );
    // Up-left of the anchor grows up-left.
    let mut s = sel(None);
    drag(&mut s, (100.0, 100.0), (95.0, 98.0));
    assert_eq!(
        s.rect(),
        Some(r(
            100 - MIN_REGION_POINTS,
            100 - MIN_REGION_POINTS,
            MIN_REGION_POINTS,
            MIN_REGION_POINTS
        ))
    );
    // At the display's corner the minimum side still holds.
    let mut s = sel(None);
    drag(&mut s, (999.0, 599.0), (1000.0, 600.0));
    assert_eq!(
        s.rect(),
        Some(r(
            1000 - MIN_REGION_POINTS,
            600 - MIN_REGION_POINTS,
            MIN_REGION_POINTS,
            MIN_REGION_POINTS
        ))
    );
}

#[test]
fn a_press_inside_moves_the_rect_and_clamps_it() {
    let mut s = sel(Some(r(100, 100, 200, 100)));
    s.apply(I::Down(200.0, 150.0));
    assert_eq!(s.apply(I::Move(250.0, 180.0)), O::Changed);
    assert_eq!(s.rect(), Some(r(150, 130, 200, 100)));
    s.apply(I::Move(5000.0, 5000.0));
    assert_eq!(s.rect(), Some(r(800, 500, 200, 100)));
    s.apply(I::Move(-5000.0, -5000.0));
    assert_eq!(s.rect(), Some(r(0, 0, 200, 100)));
    s.apply(I::Up);
    // After Up a move does nothing.
    assert_eq!(s.apply(I::Move(400.0, 400.0)), O::None);
    assert_eq!(s.rect(), Some(r(0, 0, 200, 100)));
}

#[test]
fn a_press_outside_starts_a_new_rect() {
    let mut s = sel(Some(r(100, 100, 200, 100)));
    drag(&mut s, (600.0, 300.0), (700.0, 400.0));
    assert_eq!(s.rect(), Some(r(600, 300, 100, 100)));
}

#[test]
fn every_handle_resizes_its_edges() {
    let start = r(300, 200, 400, 200);
    let cases = [
        (
            Handle::NorthWest,
            (300.0, 200.0),
            (250.0, 150.0),
            r(250, 150, 450, 250),
        ),
        (
            Handle::North,
            (500.0, 200.0),
            (500.0, 100.0),
            r(300, 100, 400, 300),
        ),
        (
            Handle::NorthEast,
            (700.0, 200.0),
            (750.0, 150.0),
            r(300, 150, 450, 250),
        ),
        (
            Handle::East,
            (700.0, 300.0),
            (800.0, 300.0),
            r(300, 200, 500, 200),
        ),
        (
            Handle::SouthEast,
            (700.0, 400.0),
            (750.0, 450.0),
            r(300, 200, 450, 250),
        ),
        (
            Handle::South,
            (500.0, 400.0),
            (500.0, 500.0),
            r(300, 200, 400, 300),
        ),
        (
            Handle::SouthWest,
            (300.0, 400.0),
            (250.0, 450.0),
            r(250, 200, 450, 250),
        ),
        (
            Handle::West,
            (300.0, 300.0),
            (200.0, 300.0),
            r(200, 200, 500, 200),
        ),
    ];
    for (handle, down, to, want) in cases {
        let mut s = sel(Some(start));
        assert_eq!(s.handle_at(down.0, down.1), Some(handle));
        s.apply(I::Down(down.0, down.1));
        assert_eq!(s.apply(I::Move(to.0, to.1)), O::Changed, "{handle:?}");
        assert_eq!(s.rect(), Some(want), "{handle:?}");
    }
}

#[test]
fn a_handle_hit_has_a_slop_and_a_resize_clamps_and_keeps_the_minimum() {
    let mut s = sel(Some(r(300, 200, 400, 200)));
    // 10 points off the right edge's midpoint still grabs it.
    assert_eq!(s.handle_at(710.0, 305.0), Some(Handle::East));
    assert_eq!(s.handle_at(740.0, 300.0), None);
    s.apply(I::Down(700.0, 300.0));
    s.apply(I::Move(-100.0, 300.0));
    assert_eq!(s.rect(), Some(r(300, 200, MIN_REGION_POINTS, 200)));
    s.apply(I::Up);
    let mut s = sel(Some(r(300, 200, 400, 200)));
    s.apply(I::Down(300.0, 200.0));
    s.apply(I::Move(-500.0, -500.0));
    assert_eq!(s.rect(), Some(r(0, 0, 700, 400)));
    s.apply(I::Move(5000.0, 5000.0));
    assert_eq!(
        s.rect(),
        Some(r(
            700 - MIN_REGION_POINTS,
            400 - MIN_REGION_POINTS,
            MIN_REGION_POINTS,
            MIN_REGION_POINTS
        ))
    );
}

#[test]
fn arrows_move_and_shift_arrows_resize() {
    let mut s = sel(Some(r(100, 100, 200, 100)));
    let a = |dir, shift| I::Arrow { dir, shift };
    assert_eq!(s.apply(a(ArrowDir::Right, false)), O::Changed);
    assert_eq!(s.apply(a(ArrowDir::Down, false)), O::Changed);
    assert_eq!(s.rect(), Some(r(101, 101, 200, 100)));
    s.apply(a(ArrowDir::Left, false));
    s.apply(a(ArrowDir::Up, false));
    assert_eq!(s.rect(), Some(r(100, 100, 200, 100)));
    // Shift: the right and bottom edges.
    s.apply(a(ArrowDir::Right, true));
    s.apply(a(ArrowDir::Down, true));
    assert_eq!(s.rect(), Some(r(100, 100, 201, 101)));
    s.apply(a(ArrowDir::Left, true));
    s.apply(a(ArrowDir::Up, true));
    assert_eq!(s.rect(), Some(r(100, 100, 200, 100)));
}

#[test]
fn arrows_clamp_and_report_no_change_at_the_limit() {
    let a = |dir, shift| I::Arrow { dir, shift };
    let mut s = sel(Some(r(0, 0, 100, 100)));
    assert_eq!(s.apply(a(ArrowDir::Left, false)), O::None);
    assert_eq!(s.apply(a(ArrowDir::Up, false)), O::None);
    let mut s = sel(Some(r(900, 500, 100, 100)));
    assert_eq!(s.apply(a(ArrowDir::Right, false)), O::None);
    assert_eq!(s.apply(a(ArrowDir::Down, false)), O::None);
    assert_eq!(s.apply(a(ArrowDir::Right, true)), O::None);
    assert_eq!(s.apply(a(ArrowDir::Down, true)), O::None);
    let mut s = sel(Some(r(10, 10, MIN_REGION_POINTS, MIN_REGION_POINTS)));
    assert_eq!(s.apply(a(ArrowDir::Left, true)), O::None);
    assert_eq!(s.apply(a(ArrowDir::Up, true)), O::None);
}

#[test]
fn an_arrow_without_a_rect_makes_a_centred_half_display() {
    let mut s = sel(None);
    assert_eq!(
        s.apply(I::Arrow {
            dir: ArrowDir::Left,
            shift: false
        }),
        O::Changed
    );
    assert_eq!(s.rect(), Some(r(250, 150, 500, 300)));
}

#[test]
fn confirm_needs_a_rect_and_cancel_always_cancels() {
    let mut s = sel(None);
    assert_eq!(s.apply(I::Confirm), O::None, "nothing selected");
    assert_eq!(s.apply(I::Cancel), O::Cancel);
    let mut s = sel(Some(r(10, 20, 300, 200)));
    assert_eq!(s.apply(I::Confirm), O::Confirm(r(10, 20, 300, 200)));
    assert_eq!(s.apply(I::Cancel), O::Cancel);
    // Mid drag too.
    s.apply(I::Down(500.0, 300.0));
    assert_eq!(s.apply(I::Cancel), O::Cancel);
}

#[test]
fn the_initial_rect_is_clamped_to_the_display() {
    let s = sel(Some(r(900, 500, 400, 400)));
    assert_eq!(s.rect(), Some(r(600, 200, 400, 400)));
    let s = sel(Some(r(0, 0, 5000, 5000)));
    assert_eq!(s.rect(), Some(r(0, 0, 1000, 600)));
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn open(
    cx: &mut TestAppContext,
    initial: Option<ShareRect>,
) -> (
    gpui::Entity<RegionOverlay>,
    &mut gpui::VisualTestContext,
    Rc<RefCell<Vec<RegionOverlayEvent>>>,
) {
    setup(cx);
    let events = Rc::new(RefCell::new(Vec::new()));
    let (view, vcx) = cx.add_window_view(move |window, cx| {
        let size = window.viewport_size();
        RegionOverlay::new(
            (f32::from(size.width) as u32, f32::from(size.height) as u32),
            initial,
            cx,
        )
    });
    let e = events.clone();
    vcx.update(|window, cx| {
        cx.subscribe(&view, move |_, ev: &RegionOverlayEvent, _| {
            e.borrow_mut().push(*ev)
        })
        .detach();
        view.update(cx, |v, cx| v.focus(window, cx));
    });
    vcx.run_until_parked();
    (view, vcx, events)
}

#[gpui::test]
fn a_drag_in_the_view_makes_a_rect_and_enter_confirms(cx: &mut TestAppContext) {
    let (view, vcx, events) = open(cx, None);
    assert!(vcx.debug_bounds("region-hint").is_some(), "the hint");
    assert!(vcx.debug_bounds("region-selection").is_none());
    vcx.simulate_mouse_down(
        gpui::point(gpui::px(100.0), gpui::px(100.0)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(
        gpui::point(gpui::px(300.0), gpui::px(220.0)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_up(
        gpui::point(gpui::px(300.0), gpui::px(220.0)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let want = r(100, 100, 200, 120);
    assert_eq!(view.read_with(vcx, |v, _| v.rect()), Some(want));
    assert!(vcx.debug_bounds("region-selection").is_some());
    assert!(vcx.debug_bounds("region-hint").is_none());
    assert!(vcx.debug_bounds("region-size").is_some());
    assert!(vcx.debug_bounds("region-share").is_some());
    assert!(vcx.debug_bounds("region-cancel").is_some());
    vcx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), [RegionOverlayEvent::Confirm(want)]);
}

#[gpui::test]
fn escape_cancels_and_enter_without_a_rect_does_nothing(cx: &mut TestAppContext) {
    let (_view, vcx, events) = open(cx, None);
    vcx.simulate_keystrokes("enter");
    assert!(events.borrow().is_empty());
    vcx.simulate_keystrokes("escape");
    assert_eq!(*events.borrow(), [RegionOverlayEvent::Cancel]);
}

#[gpui::test]
fn arrows_move_and_the_buttons_confirm_and_cancel(cx: &mut TestAppContext) {
    let (view, vcx, events) = open(cx, Some(r(100, 100, 200, 100)));
    vcx.simulate_keystrokes("right down");
    vcx.simulate_keystrokes("shift-right");
    assert_eq!(
        view.read_with(vcx, |v, _| v.rect()),
        Some(r(101, 101, 201, 100))
    );
    let b = vcx.debug_bounds("region-share").unwrap();
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
    let b = vcx.debug_bounds("region-cancel").unwrap();
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [
            RegionOverlayEvent::Confirm(r(101, 101, 201, 100)),
            RegionOverlayEvent::Cancel
        ]
    );
}

#[test]
fn a_small_rect_can_be_moved_from_its_centre() {
    let mut s = sel(Some(r(100, 100, MIN_REGION_POINTS, MIN_REGION_POINTS)));
    assert_eq!(s.handle_at(116.0, 116.0), None, "the centre is no handle");
    s.apply(I::Down(116.0, 116.0));
    assert_eq!(s.apply(I::Move(136.0, 126.0)), O::Changed);
    assert_eq!(
        s.rect(),
        Some(r(120, 110, MIN_REGION_POINTS, MIN_REGION_POINTS))
    );
    // Its corners still resize.
    let s = sel(Some(r(100, 100, MIN_REGION_POINTS, MIN_REGION_POINTS)));
    assert_eq!(s.handle_at(100.0, 100.0), Some(Handle::NorthWest));
    assert_eq!(s.handle_at(132.0, 132.0), Some(Handle::SouthEast));
}

#[test]
fn a_selection_says_when_a_drag_is_on() {
    let mut s = sel(Some(r(100, 100, 200, 100)));
    assert!(!s.dragging());
    s.apply(I::Down(200.0, 150.0));
    assert!(s.dragging());
    s.apply(I::Up);
    assert!(!s.dragging());
}

fn viewport(vcx: &mut gpui::VisualTestContext) -> (u32, u32) {
    let size = vcx.update(|window, _| window.viewport_size());
    (f32::from(size.width) as u32, f32::from(size.height) as u32)
}

#[gpui::test]
fn a_resize_drag_over_the_toolbar_keeps_going_and_the_toolbar_waits(cx: &mut TestAppContext) {
    // A rect as tall as the display: the toolbar sits inside, at the bottom.
    let (view, vcx, _) = open(cx, Some(r(100, 0, 600, 100_000)));
    let (_, dh) = viewport(vcx);
    assert!(vcx.debug_bounds("region-toolbar").is_some());
    let at = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
    // The south-east handle, pressed just inside the corner.
    vcx.simulate_mouse_down(
        at(699.0, dh as f32 - 1.0),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    for (x, y) in [(680.0, dh as f32 - 20.0), (650.0, dh as f32 - 50.0)] {
        vcx.simulate_mouse_move(at(x, y), gpui::MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
    }
    assert_eq!(
        view.read_with(vcx, |v, _| v.rect()),
        Some(r(100, 0, 551, dh - 49))
    );
    assert!(
        vcx.debug_bounds("region-toolbar").is_none(),
        "the toolbar is hidden while dragging"
    );
    vcx.simulate_mouse_up(
        at(650.0, dh as f32 - 50.0),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("region-toolbar").is_some());
}

#[gpui::test]
fn the_toolbar_stays_on_the_display_wherever_the_rect_is(cx: &mut TestAppContext) {
    for rect in [
        r(0, 0, 40, 40),
        r(100_000, 100_000, 40, 40),
        r(0, 100_000, 40, 40),
        r(100_000, 0, 40, 40),
        r(0, 0, 100_000, 100_000),
        r(0, 0, 100_000, 40),
        r(100_000, 100_000, 100_000, 40),
    ] {
        let (_, vcx, _) = open(cx, Some(rect));
        let (dw, dh) = viewport(vcx);
        let b = vcx.debug_bounds("region-toolbar").expect("a toolbar");
        let (l, t) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (rr, bb) = (f32::from(b.right()), f32::from(b.bottom()));
        assert!(
            l >= 0.0 && t >= 0.0 && rr <= dw as f32 + 0.5 && bb <= dh as f32 + 0.5,
            "{rect:?}: toolbar {l},{t}..{rr},{bb} on {dw}x{dh}"
        );
    }
}

#[test]
fn each_handle_gives_its_resize_cursor_at_its_centre() {
    let s = sel(Some(r(100, 100, 400, 300)));
    let cases = [
        ((100.0, 100.0), RegionCursor::ResizeUpLeftDownRight),
        ((500.0, 400.0), RegionCursor::ResizeUpLeftDownRight),
        ((500.0, 100.0), RegionCursor::ResizeUpRightDownLeft),
        ((100.0, 400.0), RegionCursor::ResizeUpRightDownLeft),
        ((300.0, 100.0), RegionCursor::ResizeUpDown),
        ((300.0, 400.0), RegionCursor::ResizeUpDown),
        ((500.0, 250.0), RegionCursor::ResizeLeftRight),
        ((100.0, 250.0), RegionCursor::ResizeLeftRight),
    ];
    for ((x, y), want) in cases {
        assert_eq!(s.cursor_at(x, y), want, "at {x},{y}");
    }
    assert_eq!(Handle::North.cursor(), RegionCursor::ResizeUpDown);
    assert_eq!(Handle::West.cursor(), RegionCursor::ResizeLeftRight);
}

#[test]
fn the_cursor_is_move_inside_and_crosshair_outside_or_without_a_rect() {
    let s = sel(Some(r(100, 100, 400, 300)));
    assert_eq!(s.cursor_at(300.0, 250.0), RegionCursor::Move);
    assert_eq!(s.cursor_at(10.0, 10.0), RegionCursor::Crosshair);
    assert_eq!(sel(None).cursor_at(10.0, 10.0), RegionCursor::Crosshair);
}

#[test]
fn a_drag_holds_its_cursor_wherever_the_pointer_goes() {
    let mut s = sel(Some(r(100, 100, 400, 300)));
    s.apply(I::Down(300.0, 250.0));
    assert_eq!(s.cursor_at(900.0, 500.0), RegionCursor::Moving);
    s.apply(I::Up);
    s.apply(I::Down(500.0, 250.0));
    assert_eq!(s.cursor_at(10.0, 10.0), RegionCursor::ResizeLeftRight);
    s.apply(I::Up);
    assert_eq!(s.cursor_at(10.0, 10.0), RegionCursor::Crosshair);
    s.apply(I::Down(10.0, 10.0));
    assert_eq!(s.cursor_at(300.0, 250.0), RegionCursor::Crosshair);
}

#[gpui::test]
fn the_handle_dots_sit_on_the_rounded_outline(cx: &mut TestAppContext) {
    let (_, vcx, _) = open(cx, Some(r(100, 100, 200, 100)));
    // Where the 45 degree point of a corner's arc is, in from each edge.
    let i = f32::from(themes::metrics::radius_lg()) * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    for (dot, x, y) in [
        ("region-dot-NorthWest", 100.0 + i, 100.0 + i),
        ("region-dot-NorthEast", 300.0 - i, 100.0 + i),
        ("region-dot-SouthEast", 300.0 - i, 200.0 - i),
        ("region-dot-SouthWest", 100.0 + i, 200.0 - i),
        ("region-dot-North", 200.0, 100.0),
        ("region-dot-East", 300.0, 150.0),
        ("region-dot-South", 200.0, 200.0),
        ("region-dot-West", 100.0, 150.0),
    ] {
        let c = vcx.debug_bounds(dot).expect(dot).center();
        let (px, cy) = (f32::from(c.x), f32::from(c.y));
        assert!(
            (px - x).abs() < 0.6 && (cy - y).abs() < 0.6,
            "{dot}: centre {px},{cy}, want {x},{y}"
        );
    }
}
