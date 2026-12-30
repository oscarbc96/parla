//! Unread badges and sidebar rows move (docs/design/motion.md): a badge
//! fades in, a count crossfades, a cleared badge fades out and a row that
//! becomes unread fades its text. A new badge also pops and a cleared one
//! shrinks, in paint only. Each ends, asks for no more frames, holds still
//! under reduced motion and repaints only itself.

use std::sync::Arc;
use std::time::Duration;

use components::badge_motion::{BadgeChange, BadgeMotion, RailMotion};
use components::rail::{RailActions, RailItem, RailWorkspace, render_rail_moving};
use components::{SelectNext, Sidebar, SidebarRow, SidebarSource};
use domain::{ConversationId, ConversationKind, NotifyLevel};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, Hsla, InteractiveElement as _,
    IntoElement, Modifiers, ParentElement as _, Pixels, Render, Styled as _, TestAppContext,
    VisualTestContext, Window, div, px,
};
use settings::WorkspaceKey;
use themes::ActiveTheme as _;
use themes::metrics::{DURATION_BASE, DURATION_FAST};

use crate::common::{assert_no_frames, frames_requested};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn id(n: usize) -> ConversationId {
    ConversationId(Arc::from(format!("C{n}")))
}

fn row(n: usize, unread: bool, mentions: u32) -> SidebarRow {
    SidebarRow::Conversation {
        id: id(n),
        label: format!("chan{n}").into(),
        kind: ConversationKind::Channel,
        unread,
        mentions,
        selected: false,
        muted: false,
        draft: false,
        level: NotifyLevel::default(),
        presence: None,
        members: 0,
        live_call: None,
        status: None,
        external: false,
    }
}

/// The rows, whether they are synced and the conversations opened.
struct Src(Vec<SidebarRow>, bool, Vec<ConversationId>);

impl SidebarSource for Src {
    fn rows(&self, _: &App) -> Vec<SidebarRow> {
        self.0.clone()
    }
    fn synced(&self) -> bool {
        self.1
    }
    fn open(&mut self, id: ConversationId, _: &mut App) {
        self.2.push(id);
    }
}

type Side<'a> = (Entity<Src>, Entity<Sidebar<Src>>, &'a mut VisualTestContext);

fn sidebar(cx: &mut TestAppContext, rows: Vec<SidebarRow>) -> Side<'_> {
    sidebar_at(cx, rows, true)
}

fn sidebar_at(cx: &mut TestAppContext, rows: Vec<SidebarRow>, synced: bool) -> Side<'_> {
    let src = cx.new(|_| Src(rows, synced, Vec::new()));
    let src2 = src.clone();
    let (view, vcx) = cx.add_window_view(move |_, cx| Sidebar::new(src2, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

fn set(src: &Entity<Src>, rows: Vec<SidebarRow>, vcx: &mut VisualTestContext) {
    src.update(vcx, |s, cx| {
        s.0 = rows;
        cx.notify();
    });
    vcx.run_until_parked();
}

/// New rows and a new sync state in one notification, as the last counts of a
/// sync arrive.
fn sync_to(src: &Entity<Src>, rows: Vec<SidebarRow>, synced: bool, vcx: &mut VisualTestContext) {
    src.update(vcx, |s, cx| {
        (s.0, s.1) = (rows, synced);
        cx.notify();
    });
    vcx.run_until_parked();
}

fn assert_still(view: &Entity<Sidebar<Src>>, rows: usize, vcx: &mut VisualTestContext) {
    for i in 0..rows {
        assert!(badge(view, i, vcx).is_none(), "row {i} badge moves");
        assert!(
            view.read_with(vcx, |v, _| v.label_motion(&id(i))).is_none(),
            "row {i} label moves"
        );
    }
    assert_no_frames(vcx);
}

fn many(mentions: impl Fn(usize) -> u32) -> Vec<SidebarRow> {
    (0..20)
        .map(|i| row(i, mentions(i) > 0, mentions(i)))
        .collect()
}

/// Lets `by` pass frame by frame, as a platform delivers them: no forced
/// redraw, so only what asked for a frame is built again.
fn play(vcx: &mut VisualTestContext, by: Duration) {
    let frame = Duration::from_millis(16);
    let mut left = by;
    while !left.is_zero() {
        let step = left.min(frame);
        left -= step;
        vcx.executor().advance_clock(step);
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
        });
        vcx.run_until_parked();
    }
}

fn past(d: Duration) -> Duration {
    d + Duration::from_millis(20)
}

fn badge(
    view: &Entity<Sidebar<Src>>,
    n: usize,
    vcx: &mut VisualTestContext,
) -> Option<Entity<BadgeMotion>> {
    view.read_with(vcx, |v, _| v.badge_motion(&id(n)))
}

fn state(b: &Entity<BadgeMotion>, vcx: &mut VisualTestContext) -> (BadgeChange, f32) {
    b.read_with(vcx, |b, _| (b.change(), b.progress()))
}

/// Changes row 1 from `from` to `to` mentions and plays the badge to its end.
fn badge_runs(cx: &mut TestAppContext, from: u32, to: u32, change: BadgeChange, d: Duration) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, vec![row(1, from > 0, from), row(2, false, 0)]);
    set(&src, vec![row(1, true, to), row(2, false, 0)], vcx);
    let b = badge(&view, 1, vcx).expect("the badge moves");
    let (kind, progress) = state(&b, vcx);
    assert_eq!(kind, change);
    assert!(progress < 1.0, "starts short of the end: {progress}");
    assert!(frames_requested(vcx) > 0);
    play(vcx, past(d));
    assert_eq!(state(&b, vcx), (change, 1.0));
    assert_eq!(vcx.debug_bounds("sidebar-mentions").is_some(), to > 0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_new_badge_fades_in_and_stops(cx: &mut TestAppContext) {
    badge_runs(cx, 0, 2, BadgeChange::Appear, DURATION_BASE);
}

#[gpui::test]
fn a_count_increase_crossfades_and_stops(cx: &mut TestAppContext) {
    badge_runs(cx, 2, 3, BadgeChange::Count, DURATION_FAST);
}

#[gpui::test]
fn a_cleared_badge_fades_out_and_stops(cx: &mut TestAppContext) {
    badge_runs(cx, 2, 0, BadgeChange::Clear, DURATION_FAST);
}

#[gpui::test]
fn a_row_becoming_unread_fades_its_text(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, vec![row(1, false, 0)]);
    set(&src, vec![row(1, true, 0)], vcx);
    let l = view
        .read_with(vcx, |v, _| v.label_motion(&id(1)))
        .expect("the label fades");
    assert!(l.read_with(vcx, |l, _| l.progress()) < 1.0);
    play(vcx, past(DURATION_FAST));
    assert_eq!(l.read_with(vcx, |l, _| l.progress()), 1.0);
    assert!(vcx.debug_bounds("sidebar-label-0").is_some());
    assert_no_frames(vcx);
}

/// Appear, count, clear and the text fade are all drawn at their end at once.
fn holds_still(cx: &mut TestAppContext) {
    let (src, view, vcx) = sidebar(cx, vec![row(1, false, 0)]);
    // The resting pill has no selector: it takes its width from the label.
    let label = |vcx: &mut VisualTestContext| {
        let bounds = vcx.debug_bounds("sidebar-label-0").expect("the label");
        bounds.size.width
    };
    let bare = label(vcx);
    for (unread, mentions) in [(true, 2), (true, 3), (false, 0)] {
        set(&src, vec![row(1, unread, mentions)], vcx);
        assert!(badge(&view, 1, vcx).is_none());
        assert!(view.read_with(vcx, |v, _| v.label_motion(&id(1))).is_none());
        assert_eq!(label(vcx) < bare, mentions > 0, "the pill is drawn");
        assert_no_frames(vcx);
    }
}

#[gpui::test]
fn sidebar_holds_still_under_reduce_motion(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    holds_still(cx);
}

#[gpui::test]
fn sidebar_holds_still_when_frozen(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    holds_still(cx);
}

/// Plays the motions `ids` run to their end, and asserts that the sidebar
/// around them is not drawn again for any frame of them.
fn assert_only_the_rows_repaint(
    view: &Entity<Sidebar<Src>>,
    ids: &[usize],
    vcx: &mut VisualTestContext,
) {
    let moving: Vec<_> = ids
        .iter()
        .map(|n| badge(view, *n, vcx).expect("the badge moves"))
        .collect();
    let before = view.read_with(vcx, |v, _| v.renders());
    play(vcx, past(DURATION_BASE));
    for b in &moving {
        assert!(b.read_with(vcx, |b, _| b.renders()) > 2, "it animated");
    }
    let after = view.read_with(vcx, |v, _| v.renders());
    assert_eq!(after, before, "the sidebar was drawn again for a row");
}

// The first row is also the one the list measures its rows by.
#[gpui::test]
fn a_badge_change_repaints_only_its_row(cx: &mut TestAppContext) {
    init(cx);
    for changed in [1, 2] {
        let rows = |m| {
            (1..=3)
                .map(|n| match n {
                    _ if n == changed => row(n, m > 0, m),
                    3 => row(3, true, 4),
                    _ => row(n, false, 0),
                })
                .collect()
        };
        let (src, view, vcx) = sidebar(cx, rows(0));
        set(&src, rows(2), vcx);
        for other in (1..=3).filter(|n| *n != changed) {
            assert!(
                badge(&view, other, vcx).is_none(),
                "unchanged rows stay put"
            );
            assert!(
                view.read_with(vcx, |v, _| v.label_motion(&id(other)))
                    .is_none()
            );
        }
        assert_only_the_rows_repaint(&view, &[changed], vcx);
        assert_no_frames(vcx);
    }
}

#[gpui::test]
fn two_badges_that_change_at_once_repaint_only_their_rows(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, many(|_| 0));
    set(&src, many(|i| if i == 2 || i == 5 { 3 } else { 0 }), vcx);
    assert_only_the_rows_repaint(&view, &[2, 5], vcx);
    assert_no_frames(vcx);
}

#[gpui::test]
fn startup_with_many_unread_channels_starts_no_animation(cx: &mut TestAppContext) {
    init(cx);
    let rows = (0..200).map(|i| row(i, true, 1 + i as u32 % 5)).collect();
    let (_src, view, vcx) = sidebar(cx, rows);
    for i in 0..200 {
        assert!(badge(&view, i, vcx).is_none());
        assert!(view.read_with(vcx, |v, _| v.label_motion(&id(i))).is_none());
    }
    assert_no_frames(vcx);
}

#[gpui::test]
fn rows_arriving_after_an_empty_sidebar_do_not_animate(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, vec![]);
    set(&src, vec![row(1, true, 3)], vcx);
    assert!(badge(&view, 1, vcx).is_none());
    assert_no_frames(vcx);
}

// Acceptance check 3 on a real startup: read rows from the cache, then the
// bootstrap with unreads, then the counts that end the first sync.
#[gpui::test]
fn the_first_sync_after_a_cache_paint_does_not_animate(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar_at(cx, many(|_| 0), false);
    sync_to(&src, many(|i| (i % 2) as u32), false, vcx);
    assert_still(&view, 20, vcx);
    sync_to(&src, many(|i| (i % 3) as u32), true, vcx);
    assert_still(&view, 20, vcx);
    sync_to(
        &src,
        many(|i| (i % 3) as u32 + u32::from(i == 0)),
        true,
        vcx,
    );
    assert!(badge(&view, 0, vcx).is_some(), "a live unread moves");
    assert!(view.read_with(vcx, |v, _| v.label_motion(&id(0))).is_some());
}

#[gpui::test]
fn a_sync_ending_with_no_row_change_still_opens_motion(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar_at(cx, vec![row(1, false, 0)], false);
    sync_to(&src, vec![row(1, false, 0)], true, vcx);
    set(&src, vec![row(1, true, 1)], vcx);
    assert!(badge(&view, 1, vcx).is_some());
}

#[gpui::test]
fn a_reconnect_catching_up_many_rows_does_not_animate(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, many(|_| 0));
    sync_to(&src, many(|_| 0), false, vcx);
    sync_to(&src, many(|_| 2), false, vcx);
    assert_still(&view, 20, vcx);
    sync_to(&src, many(|_| 3), true, vcx);
    assert_still(&view, 20, vcx);
    set(&src, many(|i| 3 + u32::from(i == 4)), vcx);
    assert!(badge(&view, 4, vcx).is_some());
}

// A cleared badge leaves the layout of a row that never had one: no empty
// child holds the row's gap.
#[gpui::test]
fn a_cleared_badge_leaves_no_gap(cx: &mut TestAppContext) {
    init(cx);
    let drafted = |n: usize, mentions: u32| {
        let mut r = row(n, true, mentions);
        if let SidebarRow::Conversation { draft, .. } = &mut r {
            *draft = true;
        }
        r
    };
    let (src, view, vcx) = sidebar(cx, vec![drafted(1, 2), drafted(2, 0)]);
    set(&src, vec![drafted(1, 0), drafted(2, 0)], vcx);
    assert!(badge(&view, 1, vcx).is_some());
    play(vcx, past(DURATION_FAST));
    let mut at = |s: &'static str| vcx.debug_bounds(s).expect(s);
    let (cleared, plain) = (at("sidebar-label-0"), at("sidebar-label-1"));
    assert_eq!(cleared.left(), plain.left());
    assert_eq!(cleared.size.width, plain.size.width, "the name");
    assert_eq!(
        at("sidebar-draft-icon-0").left(),
        at("sidebar-draft-icon-1").left(),
        "the trailing mark"
    );
}

struct RailHost {
    items: Vec<RailItem>,
    loaded: bool,
    motion: RailMotion,
}

impl Render for RailHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.loaded;
        self.motion.sync(&self.items, &|_, _| loaded, cx);
        let actions = RailActions {
            scroll: Default::default(),
            a11y: false,
            activate: std::rc::Rc::new(|_, _, _| {}),
            context: std::rc::Rc::new(|_, _, _, _| {}),
            add: std::rc::Rc::new(|_, _| {}),
            aggregate: std::rc::Rc::new(|_, _, _| {}),
            aggregate_open: None,
            settings: None,
            me: None,
            live_call: None,
        };
        div().id("host").size_full().children(render_rail_moving(
            &self.items,
            &actions,
            Some(&self.motion),
            cx,
        ))
    }
}

fn key() -> WorkspaceKey {
    WorkspaceKey::new("fake", "a")
}

fn items(mentions: u32, unread: bool) -> Vec<RailItem> {
    vec![RailItem::Workspace(RailWorkspace {
        key: key(),
        name: "Alpha".into(),
        icon: None,
        initials: "A".into(),
        mentions,
        unread,
        active: false,
        expired: false,
        lean: false,
        paused: false,
        accent: None,
        elsewhere: false,
        pinned: false,
    })]
}

fn rail(
    cx: &mut TestAppContext,
    start: Vec<RailItem>,
) -> (Entity<RailHost>, &mut VisualTestContext) {
    let (view, vcx) = cx.add_window_view(move |_, _| RailHost {
        items: start,
        loaded: true,
        motion: RailMotion::default(),
    });
    vcx.run_until_parked();
    (view, vcx)
}

fn set_rail(view: &Entity<RailHost>, to: Vec<RailItem>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| {
        v.items = to;
        cx.notify();
    });
    vcx.run_until_parked();
}

fn rail_badge(view: &Entity<RailHost>, vcx: &mut VisualTestContext) -> Option<Entity<BadgeMotion>> {
    view.read_with(vcx, |v, _| v.motion.badge(&key()))
}

#[gpui::test]
fn rail_badges_move_and_stop(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    for (mentions, change, d) in [
        (1, BadgeChange::Appear, DURATION_BASE),
        (2, BadgeChange::Count, DURATION_FAST),
        (0, BadgeChange::Clear, DURATION_FAST),
    ] {
        set_rail(&view, items(mentions, mentions > 0), vcx);
        let b = rail_badge(&view, vcx).expect("the badge moves");
        let (kind, progress) = state(&b, vcx);
        assert_eq!(kind, change);
        assert!(progress < 1.0);
        play(vcx, past(d));
        assert_eq!(state(&b, vcx), (change, 1.0));
        assert_no_frames(vcx);
    }
}

#[gpui::test]
fn the_rail_unread_bar_fades_in_and_out(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    for (unread, change, d) in [
        (true, BadgeChange::Appear, DURATION_BASE),
        (false, BadgeChange::Clear, DURATION_FAST),
    ] {
        set_rail(&view, items(0, unread), vcx);
        let b = view
            .read_with(vcx, |v, _| v.motion.unread_bar(&key()))
            .expect("the bar moves");
        assert_eq!(b.read_with(vcx, |b, _| b.change()), change);
        play(vcx, past(d));
        assert_eq!(b.read_with(vcx, |b, _| b.progress()), 1.0);
        assert_no_frames(vcx);
    }
}

fn rail_holds_still(cx: &mut TestAppContext) {
    let (view, vcx) = rail(cx, items(0, false));
    for mentions in [1, 2, 0] {
        set_rail(&view, items(mentions, mentions > 0), vcx);
        assert!(rail_badge(&view, vcx).is_none());
        assert_eq!(vcx.debug_bounds("rail-mentions").is_some(), mentions > 0);
        assert_eq!(vcx.debug_bounds("rail-unread").is_some(), mentions > 0);
        assert_no_frames(vcx);
    }
}

#[gpui::test]
fn rail_holds_still_under_reduce_motion(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    rail_holds_still(cx);
}

#[gpui::test]
fn rail_holds_still_when_frozen(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    rail_holds_still(cx);
}

#[gpui::test]
fn a_rail_that_starts_with_unreads_does_not_animate(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(7, true));
    assert!(rail_badge(&view, vcx).is_none());
    assert_no_frames(vcx);
}

fn sync_rail(
    view: &Entity<RailHost>,
    to: Vec<RailItem>,
    loaded: bool,
    vcx: &mut VisualTestContext,
) {
    view.update(vcx, |v, cx| {
        (v.items, v.loaded) = (to, loaded);
        cx.notify();
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn the_rail_holds_still_until_the_sync_ends(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    for (mentions, loaded) in [(0, false), (4, false), (6, true)] {
        sync_rail(&view, items(mentions, mentions > 0), loaded, vcx);
        assert!(rail_badge(&view, vcx).is_none());
        assert_no_frames(vcx);
    }
    sync_rail(&view, items(7, true), true, vcx);
    assert!(rail_badge(&view, vcx).is_some(), "a live mention moves");
}

#[gpui::test]
fn a_rail_badge_does_not_outlive_its_workspace(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    set_rail(&view, items(2, true), vcx);
    assert!(rail_badge(&view, vcx).is_some());
    sync_rail(&view, items(2, true), false, vcx);
    assert!(rail_badge(&view, vcx).is_none(), "not loaded");
    sync_rail(&view, items(2, true), true, vcx);
    set_rail(&view, items(3, true), vcx);
    assert!(rail_badge(&view, vcx).is_some());
    set_rail(&view, vec![], vcx);
    assert!(rail_badge(&view, vcx).is_none(), "removed");
}

/// How wide the pill (or bar) laid out at `at` is painted in `ground`, as a
/// share of that width: the scale it is painted at.
fn painted_scale(vcx: &mut VisualTestContext, at: Bounds<Pixels>, ground: Hsla) -> f32 {
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let centre = at.center();
    let widest = quads
        .iter()
        .filter(|q| {
            q.background
                .as_solid()
                .is_some_and(|c| (c.h, c.s, c.l) == (ground.h, ground.s, ground.l))
        })
        .map(|q| q.bounds.map(|v| px(v.0 / scale)))
        .filter(|b| b.contains(&centre))
        .map(|b| b.size.width)
        .min_by(|a, b| a.partial_cmp(b).expect("a width"))
        .unwrap_or_else(|| panic!("nothing painted at {centre:?}"));
    f32::from(widest) / f32::from(at.size.width)
}

fn badge_ground(vcx: &mut VisualTestContext) -> Hsla {
    vcx.update(|_, cx| cx.theme().status().error)
}

fn assert_near(got: f32, want: f32, what: &str) {
    assert!((got - want).abs() < 0.04, "{what}: {got}, not {want}");
}

/// Plays a badge that just appeared (laid out at `selector`) to its end: it
/// pops from 0.6, overshoots 1 and rests at 1, its layout the same throughout.
fn assert_pops(selector: &'static str, vcx: &mut VisualTestContext) {
    let ground = badge_ground(vcx);
    // At 0 it is not painted at all: look just after.
    play(vcx, Duration::from_millis(1));
    let at = vcx.debug_bounds(selector).expect("the badge");
    assert_near(painted_scale(vcx, at, ground), 0.6, "start");
    let mut peak: f32 = 0.0;
    for _ in 0..11 {
        play(vcx, Duration::from_millis(16));
        peak = peak.max(painted_scale(vcx, at, ground));
    }
    assert!(peak > 1.02 && peak < 1.08, "the peak: {peak}");
    play(vcx, past(DURATION_BASE));
    assert_eq!(vcx.debug_bounds(selector), Some(at), "layout");
    assert_near(painted_scale(vcx, at, ground), 1.0, "end");
    assert_no_frames(vcx);
}

/// Plays a badge that was just cleared to its end: it shrinks to 0.8.
fn assert_shrinks(selector: &'static str, vcx: &mut VisualTestContext) {
    let ground = badge_ground(vcx);
    play(vcx, Duration::from_millis(1));
    let at = vcx.debug_bounds(selector).expect("the badge");
    assert_near(painted_scale(vcx, at, ground), 1.0, "start");
    play(vcx, DURATION_FAST - Duration::from_millis(2));
    assert_near(painted_scale(vcx, at, ground), 0.8, "end");
    play(vcx, past(DURATION_FAST));
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_new_badge_pops_and_a_cleared_one_shrinks(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, vec![row(1, false, 0), row(2, false, 0)]);
    set(&src, vec![row(1, true, 2), row(2, false, 0)], vcx);
    assert!(badge(&view, 1, vcx).is_some());
    assert_pops("sidebar-mentions", vcx);
    set(&src, vec![row(1, false, 0), row(2, false, 0)], vcx);
    assert_shrinks("sidebar-mentions", vcx);
}

#[gpui::test]
fn a_rail_badge_pops_and_shrinks(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    set_rail(&view, items(2, false), vcx);
    assert_pops("rail-mentions", vcx);
    set_rail(&view, items(0, false), vcx);
    assert_shrinks("rail-mentions", vcx);
}

#[gpui::test]
fn the_rail_unread_bar_does_not_scale(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    set_rail(&view, items(0, true), vcx);
    let ground = vcx.update(|_, cx| themes::parla_tokens(cx.theme()).sidebar_muted);
    play(vcx, Duration::from_millis(16));
    let at = vcx.debug_bounds("rail-unread").expect("the bar");
    assert_near(painted_scale(vcx, at, ground), 1.0, "appearing");
}

#[gpui::test]
fn a_popping_badge_draws_only_its_row(cx: &mut TestAppContext) {
    init(cx);
    let (src, view, vcx) = sidebar(cx, vec![row(1, false, 0), row(2, false, 0)]);
    set(&src, vec![row(1, false, 0), row(2, true, 2)], vcx);
    let ground = badge_ground(vcx);
    let before = view.read_with(vcx, |v, _| v.renders());
    play(vcx, Duration::from_millis(16));
    let at = vcx.debug_bounds("sidebar-mentions").expect("the badge");
    let scale = painted_scale(vcx, at, ground);
    assert!(scale < 0.95, "it is popping: {scale}");
    assert_only_the_rows_repaint(&view, &[2], vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), before);
}

/// Hit area, tooltip and keyboard focus of a row whose badge is popping, once
/// frames have drawn that row alone.
#[gpui::test]
fn a_row_drawn_alone_still_takes_clicks_hover_and_focus(cx: &mut TestAppContext) {
    init(cx);
    let shared = |mentions: u32| {
        let mut r = row(1, mentions > 0, mentions);
        if let SidebarRow::Conversation { external, .. } = &mut r {
            *external = true;
        }
        r
    };
    let (src, view, vcx) = sidebar(cx, vec![shared(0), row(2, false, 0)]);
    set(&src, vec![shared(2), row(2, false, 0)], vcx);
    let before = view.read_with(vcx, |v, _| v.renders());
    play(vcx, Duration::from_millis(48));
    let b = badge(&view, 1, vcx).expect("the badge moves");
    assert!(b.read_with(vcx, |b, _| b.renders()) > 2, "drawn alone");
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), before);

    let at = vcx.debug_bounds("sidebar-row-C1").expect("the row");
    vcx.simulate_click(at.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(src.read_with(vcx, |s, _| s.2.clone()), vec![id(1)]);

    let mark = vcx.debug_bounds("sidebar-external-0").expect("the globe");
    vcx.simulate_mouse_move(mark.center(), None, Modifiers::none());
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("tooltip-Shared with other organisations")
            .is_some(),
        "the tooltip"
    );

    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    // The first stop is the section header, the next the row.
    vcx.dispatch_action(SelectNext);
    vcx.dispatch_action(SelectNext);
    let ring = vcx.update(|w, cx| view.read(cx).ring_row(w).cloned());
    assert_eq!(ring, Some(id(1)));
}

#[gpui::test]
fn a_rail_count_that_reads_the_same_does_not_move(cx: &mut TestAppContext) {
    init(cx);
    let (view, vcx) = rail(cx, items(0, false));
    set_rail(&view, items(100, false), vcx);
    let b = rail_badge(&view, vcx).expect("the badge moves");
    play(vcx, past(DURATION_BASE));
    set_rail(&view, items(101, false), vcx);
    let now = rail_badge(&view, vcx).expect("the badge stays");
    assert_eq!(now.entity_id(), b.entity_id(), "a new run started");
    assert_no_frames(vcx);
}
