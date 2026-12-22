//! The pickers draw their own query, so their caret bar blinks like a
//! `TextInput`'s: restart on typing, idle stop, no blink when inactive,
//! reduced motion or frozen, and no re-render of the picker on a tick.

use std::time::Duration;

use components::caret::set_caret_blink;
use components::{
    EmojiPicker, Motion, QuickSwitcher, SwitchDelegate, SwitchGroup, SwitchItem, SwitchKind,
    SwitchTarget, set_motion,
};
use domain::test_support::cid;
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;

const MS: fn(u64) -> Duration = Duration::from_millis;

/// What both pickers expose for the caret.
trait Probe: 'static + Sized {
    fn opacity(&self, cx: &gpui::App) -> f32;
    fn armed(&self, cx: &gpui::App) -> bool;
    fn caret_renders(&self, cx: &gpui::App) -> usize;
    fn renders(&self) -> usize;
}

macro_rules! probe {
    ($t:ty) => {
        impl Probe for $t {
            fn opacity(&self, cx: &gpui::App) -> f32 {
                self.caret_opacity_for_test(cx)
            }
            fn armed(&self, cx: &gpui::App) -> bool {
                self.caret_timer_armed_for_test(cx)
            }
            fn caret_renders(&self, cx: &gpui::App) -> usize {
                self.caret_renders_for_test(cx)
            }
            fn renders(&self) -> usize {
                self.renders_for_test()
            }
        }
    };
}
probe!(QuickSwitcher);
probe!(EmojiPicker);

fn switch_item() -> SwitchItem {
    SwitchItem {
        workspace: WorkspaceKey::new("fake", "w1"),
        target: SwitchTarget::Conversation(cid("C1")),
        label: "general".into(),
        workspace_name: "w1".into(),
        unread: false,
        mentions: 0,
        joined: true,
        kind: SwitchKind::Channel,
        initials: Default::default(),
        avatar: None,
        presence: None,
        context: None,
        group: SwitchGroup::default(),
        meta: Default::default(),
        highlights: Vec::new(),
        keywords: Default::default(),
    }
}

fn setup_quick(
    cx: &mut TestAppContext,
    configure: impl FnOnce(&mut gpui::App),
) -> (Entity<QuickSwitcher>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        configure(cx);
    });
    let (view, vcx) = cx.add_window_view(|_, cx| {
        QuickSwitcher::new(SwitchDelegate::new(vec![switch_item()], vec![]), cx)
    });
    finish(&view, vcx, |v, cx| v.focus_handle(cx));
    // The caret shows once there is a query.
    vcx.simulate_input("g");
    vcx.run_until_parked();
    (view, vcx)
}

fn setup_emoji(
    cx: &mut TestAppContext,
    configure: impl FnOnce(&mut gpui::App),
) -> (Entity<EmojiPicker>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        configure(cx);
    });
    let (view, vcx) = cx.add_window_view(|_, cx| EmojiPicker::new(vec![], false, cx));
    finish(&view, vcx, |v, cx| v.focus_handle(cx));
    vcx.simulate_input("t");
    vcx.run_until_parked();
    (view, vcx)
}

fn finish<T: 'static>(
    view: &Entity<T>,
    vcx: &mut VisualTestContext,
    handle: impl FnOnce(&T, &gpui::App) -> gpui::FocusHandle,
) {
    vcx.update(|w, cx| {
        let h = handle(view.read(cx), cx);
        w.focus(&h, cx);
    });
    vcx.run_until_parked();
    // The test window starts inactive.
    vcx.update(|w, _| w.activate_window());
    vcx.run_until_parked();
}

fn advance(vcx: &mut VisualTestContext, ms: u64) {
    vcx.executor().advance_clock(MS(ms));
    vcx.run_until_parked();
}

fn opacity<T: Probe>(v: &Entity<T>, vcx: &mut VisualTestContext) -> f32 {
    v.read_with(vcx, |t, cx| t.opacity(cx))
}

fn armed<T: Probe>(v: &Entity<T>, vcx: &mut VisualTestContext) -> bool {
    v.read_with(vcx, |t, cx| t.armed(cx))
}

fn blinks<T: Probe>(v: Entity<T>, vcx: &mut VisualTestContext) {
    assert_eq!(opacity(&v, vcx), 1.0);
    assert!(armed(&v, vcx));
    advance(vcx, 420);
    let mid = opacity(&v, vcx);
    assert!(mid > 0.0 && mid < 1.0, "{mid}");
    advance(vcx, 180);
    assert_eq!(opacity(&v, vcx), 0.0);
}

fn typing_restarts<T: Probe>(v: Entity<T>, vcx: &mut VisualTestContext) {
    advance(vcx, 600);
    assert_eq!(opacity(&v, vcx), 0.0);
    vcx.simulate_input("a");
    vcx.run_until_parked();
    assert_eq!(opacity(&v, vcx), 1.0);
    advance(vcx, 300);
    assert_eq!(opacity(&v, vcx), 1.0);
}

fn stops_when_idle<T: Probe>(v: Entity<T>, vcx: &mut VisualTestContext) {
    for _ in 0..110 {
        advance(vcx, 100);
    }
    assert_eq!(opacity(&v, vcx), 1.0);
    assert!(!armed(&v, vcx));
    let before = v.read_with(vcx, |t, cx| t.caret_renders(cx));
    advance(vcx, 30_000);
    assert_eq!(v.read_with(vcx, |t, cx| t.caret_renders(cx)), before);
}

fn stays_solid<T: Probe>(v: Entity<T>, vcx: &mut VisualTestContext) {
    advance(vcx, 600);
    assert_eq!(opacity(&v, vcx), 1.0);
    assert!(!armed(&v, vcx));
}

fn inactive_window<T: Probe>(v: Entity<T>, vcx: &mut VisualTestContext) {
    advance(vcx, 600);
    assert_eq!(opacity(&v, vcx), 0.0);
    vcx.deactivate_window();
    advance(vcx, 10);
    assert_eq!(opacity(&v, vcx), 1.0);
    assert!(!armed(&v, vcx));
    advance(vcx, 5_000);
    assert_eq!(opacity(&v, vcx), 1.0);
    vcx.update(|w, _| w.activate_window());
    vcx.run_until_parked();
    assert!(armed(&v, vcx));
    advance(vcx, 600);
    assert_eq!(opacity(&v, vcx), 0.0);
}

fn tick_rebuilds_only_the_caret<T: Probe>(v: Entity<T>, vcx: &mut VisualTestContext) {
    let picker_before = v.read_with(vcx, |t, _| t.renders());
    let caret_before = v.read_with(vcx, |t, cx| t.caret_renders(cx));
    for _ in 0..8 {
        advance(vcx, 130);
    }
    assert!(v.read_with(vcx, |t, cx| t.caret_renders(cx)) > caret_before + 3);
    assert_eq!(v.read_with(vcx, |t, _| t.renders()), picker_before);
}

macro_rules! suite {
    ($name:ident, $setup:ident) => {
        mod $name {
            use super::*;

            #[gpui::test]
            fn blinks_with_a_fade(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |_| {});
                blinks(v, vcx);
            }

            #[gpui::test]
            fn typing_restarts_the_blink_solid(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |_| {});
                typing_restarts(v, vcx);
            }

            #[gpui::test]
            fn stops_solid_when_idle_and_schedules_nothing(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |_| {});
                stops_when_idle(v, vcx);
            }

            #[gpui::test]
            fn frozen_motion_keeps_it_solid(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |cx| set_motion(cx, Motion::Frozen));
                stays_solid(v, vcx);
            }

            #[gpui::test]
            fn reduced_motion_keeps_it_solid(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |cx| cx.set_reduce_motion(true));
                stays_solid(v, vcx);
            }

            #[gpui::test]
            fn system_blink_off_keeps_it_solid(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |cx| set_caret_blink(cx, None));
                stays_solid(v, vcx);
            }

            #[gpui::test]
            fn an_inactive_window_does_not_blink(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |_| {});
                inactive_window(v, vcx);
            }

            #[gpui::test]
            fn a_tick_rebuilds_the_caret_and_not_the_picker(cx: &mut TestAppContext) {
                let (v, vcx) = $setup(cx, |_| {});
                tick_rebuilds_only_the_caret(v, vcx);
            }
        }
    };
}

suite!(quick_switcher, setup_quick);
suite!(emoji_picker, setup_emoji);
