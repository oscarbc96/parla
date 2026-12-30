//! Zooming a split pane to fill the window, and dragging a pane header onto
//! another pane to swap the two (`docs/design/split-panes.md`, T12).

use std::sync::Arc;

use components::AggregateKind;
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, ProviderEvent};
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};
use parla::providers::ProviderRegistry;
use parla::root_view::{Pane, RootView};
use settings::ConfigPaths;
use store::MemoryStore;

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const CLOSE: &str = if MAC { "cmd-w" } else { "ctrl-w" };
const ZOOM: &str = if MAC {
    "cmd-alt-enter"
} else {
    "ctrl-alt-enter"
};
const SEND_LATER: &str = if MAC {
    "cmd-shift-enter"
} else {
    "ctrl-shift-enter"
};
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };
const RESIZE_RIGHT: &str = if MAC {
    "cmd-alt-shift-right"
} else {
    "ctrl-alt-shift-right"
};
/// Room for two panes side by side with their headers.
const WIDTH: f32 = 1600.0;

type Window<'a> = (
    tempfile::TempDir,
    Entity<RootView>,
    Arc<FakeProvider>,
    &'a mut VisualTestContext,
);

/// C1 in the only pane.
fn window(cx: &mut TestAppContext) -> Window<'_> {
    window_with_topic(cx, "")
}

/// `window`, with both conversations under `topic`, so their headers have the
/// same shape.
fn window_with_topic<'a>(cx: &'a mut TestAppContext, topic: &str) -> Window<'a> {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            scheduled_send: true,
            pins: true,
            ..Default::default()
        }),
    );
    for (id, name) in [("C1", "general"), ("C2", "random")] {
        let mut c = conv(id, name);
        c.topic = topic.into();
        p.add_conversation(c);
    }
    p.add_member(member("u1", "Me"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p.clone()));
    let (view, cx) = cx
        .add_window_view(|w, cx| RootView::new(&registry, Arc::new(MemoryStore::default()), w, cx));
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(gpui::size(px(WIDTH), px(900.0)));
    frames(cx);
    open(&view, "C1", cx);
    view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    frames(cx);
    (dir, view, p, cx)
}

/// C1 left, C2 right with the focus in its composer.
fn split(cx: &mut TestAppContext) -> Window<'_> {
    split_of(window(cx))
}

fn split_of((dir, view, p, cx): Window<'_>) -> Window<'_> {
    keys(cx, SPLIT_RIGHT);
    keys(cx, "escape");
    open(&view, "C2", cx);
    view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    frames(cx);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
    (dir, view, p, cx)
}

fn frames(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn keys(cx: &mut VisualTestContext, keystrokes: &str) {
    cx.simulate_keystrokes(keystrokes);
    frames(cx);
}

fn open(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) {
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid(c), cx));
    frames(cx);
}

fn contents(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |v, cx| v.split_contents(cx))
}

/// The reading-order index of the pane that holds the keyboard focus.
fn focused_pane(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<usize> {
    view.update_in(cx, |v, window, cx| {
        v.split_focus_handles(cx)
            .iter()
            .position(|h| h.contains_focused(window, cx))
    })
}

fn composer_text(view: &Entity<RootView>, cx: &mut VisualTestContext) -> String {
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    composer.read_with(cx, |c, cx| c.text(cx).to_string())
}

#[track_caller]
fn at(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = at(cx, selector);
    cx.simulate_click(b.center(), Modifiers::none());
    frames(cx);
}

/// Only pane `index` is drawn, across all of `whole`.
#[track_caller]
fn assert_zoomed(cx: &mut VisualTestContext, index: usize, whole: (Pixels, Pixels)) {
    let (shown, hidden) = if index == 0 {
        ("pane-0", "pane-1")
    } else {
        ("pane-1", "pane-0")
    };
    assert_eq!(cx.debug_bounds(hidden), None, "the other pane is not drawn");
    let b = at(cx, shown);
    assert_eq!((b.left(), b.right()), whole);
}

/// The two panes' bounds, both drawn.
#[track_caller]
fn both(cx: &mut VisualTestContext) -> [Bounds<Pixels>; 2] {
    [at(cx, "pane-0"), at(cx, "pane-1")]
}

fn whole(panes: [Bounds<Pixels>; 2]) -> (Pixels, Pixels) {
    (panes[0].left(), panes[1].right())
}

#[gpui::test]
async fn zoom_fills_the_centre_and_again_restores_the_layout(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    keys(cx, RESIZE_RIGHT);
    let before = both(cx);
    keys(cx, ZOOM);
    assert_zoomed(cx, 1, whole(before));
    assert_eq!(focused_pane(&view, cx), Some(1));
    keys(cx, ZOOM);
    assert_eq!(both(cx), before);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
    assert_eq!(focused_pane(&view, cx), Some(1));
}

#[gpui::test]
async fn resizing_does_nothing_while_zoomed(cx: &mut TestAppContext) {
    let (_dir, _view, _p, cx) = split(cx);
    let before = both(cx);
    keys(cx, ZOOM);
    keys(cx, RESIZE_RIGHT);
    assert_zoomed(cx, 1, whole(before));
    keys(cx, ZOOM);
    assert_eq!(both(cx), before);
}

#[gpui::test]
async fn a_zoomed_pane_splits_only_if_it_would_fit_unzoomed(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    keys(cx, SPLIT_RIGHT);
    assert_eq!(contents(&view, cx), ["C1", "C2"], "no room side by side");
    keys(cx, ZOOM);
    keys(cx, SPLIT_RIGHT);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
}

#[gpui::test]
async fn zoom_is_off_with_one_pane(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = window(cx);
    let available = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let action = cx.build_action("pane::ToggleZoom", None).unwrap();
            window.is_action_available(&*action, cx)
        })
    };
    assert!(!available(cx));
    keys(cx, ZOOM);
    assert_eq!(contents(&view, cx), ["C1"]);
    keys(cx, SPLIT_RIGHT);
    assert!(available(cx));
}

#[gpui::test]
async fn moving_the_focus_ends_the_zoom(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    keys(cx, ZOOM);
    assert_zoomed(cx, 1, whole(before));
    keys(cx, FOCUS_LEFT);
    assert_eq!(both(cx), before);
    assert_eq!(focused_pane(&view, cx), Some(0));
}

#[gpui::test]
async fn opening_a_hidden_panes_conversation_ends_the_zoom(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    keys(cx, ZOOM);
    assert_zoomed(cx, 1, whole(before));
    click(cx, "sidebar-row-C1");
    assert_eq!(both(cx), before);
    assert_eq!(focused_pane(&view, cx), Some(0));
}

#[gpui::test]
async fn closing_the_zoomed_pane_ends_the_zoom(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    keys(cx, ZOOM);
    assert_zoomed(cx, 1, whole(before));
    keys(cx, CLOSE);
    assert_eq!(contents(&view, cx), ["C1"]);
    assert_eq!(focused_pane(&view, cx), Some(0));
    keys(cx, SPLIT_RIGHT);
    let _ = both(cx);
}

#[gpui::test]
async fn a_hidden_pane_marks_nothing_read(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = split(cx);
    let before = both(cx);
    keys(cx, ZOOM);
    assert_zoomed(cx, 1, whole(before));
    let marks = |p: &FakeProvider| {
        p.calls()
            .iter()
            .filter(
                |c| matches!(c, Call::MarkRead { conversation, .. } if *conversation == cid("C1")),
            )
            .count()
    };
    let seen = marks(&p);
    p.push_event(ProviderEvent::MessagePosted(msg(
        "C1",
        "1700000200.000000",
        "hello",
    )));
    frames(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    let unread = |cx: &mut VisualTestContext| {
        session.read_with(cx, |s, _| s.state().conversations[&cid("C1")].unread)
    };
    assert!(unread(cx));
    assert_eq!(marks(&p), seen);
    keys(cx, FOCUS_LEFT);
    assert!(!unread(cx));
    assert!(marks(&p) > seen);
}

#[gpui::test]
async fn zoom_and_send_later_both_work_from_the_composer(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    cx.simulate_input("later");
    frames(cx);
    keys(cx, ZOOM);
    assert_zoomed(cx, 1, whole(before));
    assert_eq!(composer_text(&view, cx), "later", "nothing typed or sent");
    keys(cx, SEND_LATER);
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    assert!(composer.read_with(cx, |c, _| c.send_later_open()));
    assert_zoomed(cx, 1, whole(before));
}

/// A point in the empty part of a pane's header.
fn header(pane: Bounds<Pixels>) -> Point<Pixels> {
    point(pane.left() + pane.size.width / 2.0, pane.top() + px(22.0))
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    press_and_move(cx, from, to);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    frames(cx);
}

fn press_and_move(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    frames(cx);
    let half = point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
    for at in [half, to] {
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        frames(cx);
    }
}

#[gpui::test]
async fn dragging_a_header_onto_a_pane_swaps_the_two(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    keys(cx, RESIZE_RIGHT);
    cx.simulate_input("reed");
    frames(cx);
    let before = both(cx);
    drag(cx, header(before[1]), before[0].center());
    assert_eq!(contents(&view, cx), ["C2", "C1"]);
    assert_eq!(both(cx), before, "the ratios stay");
    assert_eq!(focused_pane(&view, cx), Some(0), "the focus moves with C2");
    assert_eq!(composer_text(&view, cx), "reed", "and so does the draft");
}

#[gpui::test]
async fn a_drop_on_itself_or_outside_does_nothing(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    drag(cx, header(before[1]), before[1].center());
    drag(cx, header(before[1]), point(px(20.0), px(450.0)));
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
    assert_eq!(both(cx), before);
    // The same drag onto the other pane does swap: the checks above can fail.
    drag(cx, header(before[1]), before[0].center());
    assert_eq!(contents(&view, cx), ["C2", "C1"]);
}

#[gpui::test]
async fn escape_cancels_a_header_drag(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    let to = before[0].center();
    press_and_move(cx, header(before[1]), to);
    at(cx, "pane-drop-target");
    keys(cx, "escape");
    assert_eq!(cx.debug_bounds("pane-drop-target"), None);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    frames(cx);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
}

#[gpui::test]
async fn a_press_that_barely_moves_is_not_a_drag(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    let from = header(before[1]);
    press_and_move(cx, from, point(from.x + px(2.0), from.y));
    assert_eq!(cx.debug_bounds("pane-drop-target"), None);
    cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::none());
    frames(cx);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
}

#[gpui::test]
async fn a_move_with_no_button_ends_the_header_drag(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    let to = before[0].center();
    press_and_move(cx, header(before[1]), to);
    at(cx, "pane-drop-target");
    // The release was lost (outside the window); the pointer comes back.
    cx.simulate_mouse_move(to, None, Modifiers::none());
    frames(cx);
    assert_eq!(cx.debug_bounds("pane-drop-target"), None);
    assert!(
        !cx.update(|_, cx| cx.has_active_drag()),
        "gpui's drag is gone too"
    );
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    frames(cx);
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
}

/// The divider handle lies over the edge of a pane and takes the pointer.
#[gpui::test]
async fn the_drop_ring_shows_only_where_a_drop_swaps(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let before = both(cx);
    let to = point(before[0].right() - px(1.0), before[0].center().y);
    press_and_move(cx, header(before[1]), to);
    let ring = cx.debug_bounds("pane-drop-target").is_some();
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    frames(cx);
    let swapped = contents(&view, cx) == ["C2", "C1"];
    assert_eq!(ring, swapped);
}

#[gpui::test]
async fn zoom_is_off_under_a_view_over_all_workspaces(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    view.update_in(cx, |v, w, cx| {
        v.open_aggregate(AggregateKind::Unreads, w, cx)
    });
    frames(cx);
    assert!(!cx.update(|window, cx| {
        let action = cx.build_action("pane::ToggleZoom", None).unwrap();
        window.is_action_available(&*action, cx)
    }));
}

/// Where `selector`, drawn in the right pane's header, is in the left one's.
/// The buttons sit against the right edge, the name against the left.
#[track_caller]
fn in_left_header(cx: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    let [left, right] = both(cx);
    let at = at(cx, selector).center();
    assert!(right.contains(&at), "{selector} is the right pane's");
    point(at.x - (right.left() - left.left()), at.y)
}

fn click_at(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    frames(cx);
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    frames(cx);
}

#[gpui::test]
async fn details_of_the_other_pane_focuses_it_and_opens_there(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let to = in_left_header(cx, "header-details");
    click_at(cx, to);
    assert_eq!(focused_pane(&view, cx), Some(0));
    let panel = at(cx, "details-quick").center();
    assert!(at(cx, "pane-0").contains(&panel));
}

#[gpui::test]
async fn pins_of_the_other_pane_focuses_it_and_opens_there(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    let to = in_left_header(cx, "header-pins");
    click_at(cx, to);
    assert_eq!(focused_pane(&view, cx), Some(0));
    let popover = at(cx, "pins-popover").center();
    assert!(at(cx, "pane-0").contains(&popover));
}

#[gpui::test]
async fn the_name_of_the_other_pane_focuses_it(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    // "general" is in the left header, where the right one's name starts.
    let to = in_left_header(cx, "header-title-menu");
    click_at(cx, to);
    keys(cx, "escape");
    assert_eq!(focused_pane(&view, cx), Some(0));
}

#[gpui::test]
async fn the_topic_of_the_other_pane_focuses_it(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split_of(window_with_topic(cx, "Release talk"));
    let [left, right] = both(cx);
    let topic = at(cx, "conversation-topic").center();
    assert!(right.contains(&topic));
    let to = point(topic.x - (right.left() - left.left()), topic.y);
    click_at(cx, to);
    assert_eq!(focused_pane(&view, cx), Some(0));
}

/// The row drags the pane; its buttons do not.
#[gpui::test]
async fn a_press_and_move_on_a_header_button_starts_no_drag(cx: &mut TestAppContext) {
    let (_dir, view, _p, cx) = split(cx);
    for selector in ["header-details", "header-pins", "header-title-menu"] {
        let from = at(cx, selector).center();
        let to = both(cx)[0].center();
        press_and_move(cx, from, to);
        assert!(!cx.update(|_, cx| cx.has_active_drag()), "{selector}");
        assert_eq!(cx.debug_bounds("pane-drop-target"), None, "{selector}");
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        frames(cx);
    }
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
}

mod restart {
    use super::{SPLIT_RIGHT, ZOOM, frames};
    use crate::split_persistence::{
        WS1, app, conversation, keys, launch, leaf, open, panes, quit, row, saved_panes,
        wait_contents, write,
    };
    use gpui::{TestAppContext, VisualTestContext};

    #[gpui::test]
    async fn the_zoom_comes_back(cx: &mut TestAppContext) {
        let a = app(cx, Default::default());
        let contents = [conversation(WS1, "D1"), conversation(WS1, "D2")];
        let mut saved = panes(row(0.5, leaf(0), leaf(1)), 1, &contents);
        saved["tree"]["zoomed"] = 1.into();
        write(&a, Some(saved));
        let window = launch(cx);
        wait_contents(cx, window, &["D1", "D2"]);
        let drawn = |cx: &mut TestAppContext| {
            let cx = &mut VisualTestContext::from_window(window.into(), cx);
            frames(cx);
            [cx.debug_bounds("pane-0"), cx.debug_bounds("pane-1")].map(|b| b.is_some())
        };
        assert_eq!(drawn(cx), [false, true]);
        keys(cx, window, ZOOM);
        assert_eq!(drawn(cx), [true, true]);
    }

    #[gpui::test]
    async fn a_zoom_is_saved_and_comes_back(cx: &mut TestAppContext) {
        let a = app(cx, Default::default());
        let window = launch(cx);
        open(cx, &a, "w1", "D1");
        keys(cx, window, SPLIT_RIGHT);
        keys(cx, window, "escape");
        open(cx, &a, "w1", "D2");
        keys(cx, window, ZOOM);
        quit(cx, window);
        assert_eq!(saved_panes(&a)["tree"]["zoomed"], 1);

        let window = launch(cx);
        wait_contents(cx, window, &["D1", "D2"]);
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        frames(cx);
        assert!(cx.debug_bounds("pane-0").is_none());
        assert!(cx.debug_bounds("pane-1").is_some());
    }
}

mod tree {
    use parla::split::{Axis, Node, Tree};

    fn ratio(tree: &Tree) -> f32 {
        match tree.root() {
            Node::Split { ratio, .. } => *ratio,
            Node::Leaf(_) => panic!("not split"),
        }
    }

    #[test]
    fn swap_exchanges_places_and_keeps_ratios_and_focus() {
        let mut tree = Tree::new();
        let left = tree.focused();
        let right = tree.split(Axis::Row).unwrap();
        let before = ratio(&tree);
        assert!(tree.swap(left, right));
        assert_eq!(tree.leaves().collect::<Vec<_>>(), [right, left]);
        assert_eq!((ratio(&tree), tree.focused()), (before, right));
        assert!(!tree.swap(left, left));
    }

    #[test]
    fn only_the_focused_one_of_several_panes_is_zoomed() {
        let mut tree = Tree::new();
        assert!(!tree.toggle_zoom(), "one pane has nothing to hide");
        let left = tree.focused();
        let right = tree.split(Axis::Row).unwrap();
        assert!(tree.toggle_zoom());
        assert_eq!(tree.zoomed(), Some(right));
        assert!(tree.focus(left));
        assert_eq!(tree.zoomed(), None);
        assert!(tree.toggle_zoom());
        tree.close(right);
        assert_eq!(tree.zoomed(), None, "one pane is left");
    }
}
