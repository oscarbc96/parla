//! Call motion: the bar slides in and the pill fades in, people pop in and fade
//! out, the ring banner slides in and its rings pulse, the mute and camera icons crossfade.
//! Each ends, draws no more frames, and is at its end state at once under
//! reduced motion, a frozen harness or an inactive window.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use components::call_bar::MAX_CALL_AVATARS;
use components::live_call_bar::MAX_AVATARS;
use components::{
    CallBar, CallBarEvent, CallBarModel, CallBarPhase, CallMini, CallPerson, CallPill, LiveCallBar,
    LiveCallSource, MediaState, RingBannerData, VideoControl, VideoControls, ring_banner,
    ring_pulse_renders,
};
use domain::test_support::{cid, member, uid};
use domain::{ConversationId, LiveCall, LiveCallId, Member, UserId, WorkspaceState};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Pixels, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, px,
};
use settings::WorkspaceKey;
use themes::metrics::{self, DURATION_BASE, DURATION_FAST, DURATION_TYPING_PULSE};

use crate::common::{assert_no_frames, frames_requested};

const MS: Duration = Duration::from_millis(1);

/// What makes motion hold still.
#[derive(Clone, Copy)]
enum Mode {
    Live,
    Reduced,
    Frozen,
    Inactive,
}

fn init(cx: &mut TestAppContext, mode: Mode) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        match mode {
            Mode::Reduced => cx.set_reduce_motion(true),
            Mode::Frozen => components::set_motion(cx, components::Motion::Frozen),
            Mode::Live | Mode::Inactive => {}
        }
    });
}

/// A window that draws `child` once it is given one.
struct Host<V> {
    child: Option<Entity<V>>,
}

impl<V: Render> Render for Host<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.child.clone())
    }
}

fn host<V: Render>(
    cx: &mut TestAppContext,
    mode: Mode,
) -> (Entity<Host<V>>, &mut VisualTestContext) {
    let (host, vcx) = cx.add_window_view(|_, _| Host::<V> { child: None });
    // The test platform only reports a change of the active window, so start
    // from none.
    vcx.deactivate_window();
    vcx.run_until_parked();
    if !matches!(mode, Mode::Inactive) {
        vcx.update(|w, _| w.activate_window());
    }
    vcx.run_until_parked();
    let active = vcx.update(|w, _| w.is_window_active());
    assert_eq!(active, !matches!(mode, Mode::Inactive), "window activity");
    (host, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    draw(vcx);
}

fn show<V: Render>(host: &Entity<Host<V>>, child: Entity<V>, vcx: &mut VisualTestContext) {
    host.update(vcx, |h, cx| {
        h.child = Some(child);
        cx.notify();
    });
    draw(vcx);
}

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    vcx.debug_bounds(selector)
}

/// How wide the avatar at `selector` is painted: the widest fill about its
/// middle that is no wider than it is laid out.
fn painted_width(vcx: &mut VisualTestContext, selector: &'static str) -> Pixels {
    let b = bounds(vcx, selector).expect(selector);
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    quads
        .into_iter()
        .map(|q| q.bounds.map(|v| px(v.0 / scale)))
        .filter(|q| {
            (q.center().x - b.center().x).abs() < px(0.5)
                && (q.center().y - b.center().y).abs() < px(0.5)
                && q.size.width < b.size.width + px(0.1)
        })
        .map(|q| q.size.width)
        .max_by(|a, b| a.partial_cmp(b).expect("a width"))
        .unwrap_or_else(|| panic!("{selector} is not painted"))
}

/// The avatar at `selector` is laid out at `size` and painted smaller: it pops
/// by scale.
#[track_caller]
fn assert_popping(vcx: &mut VisualTestContext, selector: &'static str, size: Pixels) {
    let laid_out = bounds(vcx, selector).expect(selector).size.width;
    assert_eq!(laid_out, size, "the layout does not scale");
    let painted = painted_width(vcx, selector);
    assert!(painted < size * 0.9, "painted {painted:?} of {size:?}");
}

/// The pop curve goes above 1, so near the end of the pop the avatar at
/// `selector` is painted wider than it is laid out.
#[track_caller]
fn assert_overshooting(vcx: &mut VisualTestContext, selector: &'static str, size: Pixels) {
    let b = bounds(vcx, selector).expect(selector);
    assert_eq!(b.size.width, size, "the layout does not scale");
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let widest = quads
        .into_iter()
        .map(|q| q.bounds.map(|v| px(v.0 / scale)))
        .filter(|q| {
            (q.center().x - b.center().x).abs() < px(0.5)
                && (q.center().y - b.center().y).abs() < px(0.5)
                && q.size.width < size * 1.1
        })
        .map(|q| q.size.width)
        .max_by(|a, b| a.partial_cmp(b).expect("a width"))
        .unwrap_or_else(|| panic!("{selector} is not painted"));
    assert!(widest > size * 1.01, "painted {widest:?} of {size:?}");
}

fn person(name: &str) -> CallPerson {
    CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking: false,
        muted: false,
    }
}

fn model(people: &[&str]) -> CallBarModel {
    CallBarModel {
        title: "general".into(),
        phase: CallBarPhase::Live,
        mic: MediaState::Active,
        camera: MediaState::Inactive,
        participants: people.len() as u32,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: true,
        people: people.iter().map(|n| person(n)).collect(),
        devices: None,
        video: Some(VideoControls {
            camera: VideoControl::Off,
            screen: VideoControl::Off,
            latest: None,
        }),
        started: None,
        channel: true,
        in_window: false,
        mic_lost: None,
        speaker_lost: None,
    }
}

/// A call bar shown in an already open window.
fn call_bar(
    cx: &mut TestAppContext,
    mode: Mode,
    m: CallBarModel,
) -> (Entity<CallBar>, &mut VisualTestContext) {
    init(cx, mode);
    let (h, vcx) = host::<CallBar>(cx, mode);
    let bar = vcx.update(|_, cx| cx.new(|cx| CallBar::new(m, cx)));
    show(&h, bar.clone(), vcx);
    (bar, vcx)
}

fn set(bar: &Entity<CallBar>, m: CallBarModel, vcx: &mut VisualTestContext) {
    bar.update(vcx, |b, cx| b.set_model(m, cx));
    draw(vcx);
}

// The call bar.

#[gpui::test]
fn the_call_bar_slides_down_then_stops(cx: &mut TestAppContext) {
    let (_bar, vcx) = call_bar(cx, Mode::Live, model(&["Ada"]));
    let first = bounds(vcx, "call-bar").expect("bar");
    assert!(frames_requested(vcx) > 0, "it is sliding");
    advance(vcx, DURATION_BASE + MS);
    let end = bounds(vcx, "call-bar").expect("bar");
    assert!(first.origin.y < end.origin.y, "{first:?} {end:?}");
    assert!(end.origin.y - first.origin.y <= metrics::SPACE_4);
    assert_no_frames(vcx);
}

fn the_call_bar_is_in_place_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (_bar, vcx) = call_bar(cx, mode, model(&["Ada"]));
    let first = bounds(vcx, "call-bar").expect("bar");
    assert_no_frames(vcx);
    advance(vcx, DURATION_BASE + MS);
    assert_eq!(bounds(vcx, "call-bar"), Some(first));
}

#[gpui::test]
fn the_call_bar_does_not_slide_under_reduce_motion(cx: &mut TestAppContext) {
    the_call_bar_is_in_place_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn the_call_bar_does_not_slide_when_frozen(cx: &mut TestAppContext) {
    the_call_bar_is_in_place_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn the_call_bar_draws_nothing_moving_in_an_inactive_window(cx: &mut TestAppContext) {
    the_call_bar_is_in_place_at_once(cx, Mode::Inactive);
}

// Participants.

#[gpui::test]
fn someone_joining_pops_in_then_stops(cx: &mut TestAppContext) {
    let (bar, vcx) = call_bar(cx, Mode::Live, model(&["Ada"]));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, model(&["Ada", "Bob"]), vcx);
    assert_popping(vcx, "call-bar-avatar-1", metrics::LAYOUT_AVATAR_SM);
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_BASE + MS);
    assert_eq!(
        painted_width(vcx, "call-bar-avatar-1"),
        metrics::LAYOUT_AVATAR_SM
    );
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_joining_avatar_overshoots_before_it_settles(cx: &mut TestAppContext) {
    let (bar, vcx) = call_bar(cx, Mode::Live, model(&["Ada"]));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, model(&["Ada", "Bob"]), vcx);
    advance(vcx, 105 * MS);
    assert_overshooting(vcx, "call-bar-avatar-1", metrics::LAYOUT_AVATAR_SM);
}

#[gpui::test]
fn the_first_other_person_to_join_pops(cx: &mut TestAppContext) {
    // The call bar lists everyone but you, so an empty list is you alone.
    let (bar, vcx) = call_bar(cx, Mode::Live, model(&[]));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, model(&["Bob"]), vcx);
    assert_popping(vcx, "call-bar-avatar-0", metrics::LAYOUT_AVATAR_SM);
    advance(vcx, DURATION_BASE + MS);
    assert_no_frames(vcx);
}

/// A model of people given as `(id, name)`.
fn roster(people: &[(&str, &str)]) -> CallBarModel {
    let mut m = model(&[]);
    m.participants = people.len() as u32;
    m.people = people
        .iter()
        .map(|(id, name)| CallPerson {
            id: id.to_string().into(),
            ..person(name)
        })
        .collect();
    m
}

#[gpui::test]
fn a_name_that_resolves_late_animates_nothing(cx: &mut TestAppContext) {
    let (bar, vcx) = call_bar(cx, Mode::Live, roster(&[("p1", "unknown person")]));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, roster(&[("p1", "Bob")]), vcx);
    let bob = bounds(vcx, "call-bar-avatar-0").expect("Bob");
    assert_eq!(bob.size.width, metrics::LAYOUT_AVATAR_SM);
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn two_people_with_one_name_each_pop_and_fade(cx: &mut TestAppContext) {
    let (bar, vcx) = call_bar(cx, Mode::Live, roster(&[("p1", "Bob")]));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, roster(&[("p1", "Bob"), ("p2", "Bob")]), vcx);
    assert_popping(vcx, "call-bar-avatar-1", metrics::LAYOUT_AVATAR_SM);
    advance(vcx, DURATION_BASE + MS);
    set(&bar, roster(&[("p2", "Bob")]), vcx);
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_some());
    advance(vcx, DURATION_FAST + MS);
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn someone_coming_in_from_the_overflow_does_not_pop(cx: &mut TestAppContext) {
    let names: Vec<String> = (0..=MAX_CALL_AVATARS).map(|i| format!("p{i}")).collect();
    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    let (bar, vcx) = call_bar(cx, Mode::Live, model(&all));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, model(&all[1..]), vcx);
    let came_in: &'static str = format!("call-bar-avatar-{}", MAX_CALL_AVATARS - 1).leak();
    let b = bounds(vcx, came_in).expect("came in");
    assert_eq!(b.size.width, metrics::LAYOUT_AVATAR_SM);
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_some());
    advance(vcx, DURATION_FAST + MS);
    assert_no_frames(vcx);
}

#[gpui::test]
fn someone_leaving_fades_out_then_is_gone(cx: &mut TestAppContext) {
    let (bar, vcx) = call_bar(cx, Mode::Live, model(&["Ada", "Bob"]));
    advance(vcx, DURATION_BASE + MS);
    set(&bar, model(&["Ada"]), vcx);
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_some());
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_FAST + MS);
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

fn people_change_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (bar, vcx) = call_bar(cx, mode, model(&["Ada"]));
    set(&bar, model(&["Ada", "Bob"]), vcx);
    let bob = bounds(vcx, "call-bar-avatar-1").expect("Bob");
    assert_eq!(bob.size.width, metrics::LAYOUT_AVATAR_SM);
    assert_no_frames(vcx);
    set(&bar, model(&["Ada"]), vcx);
    assert!(bounds(vcx, "call-bar-avatar-1").is_none());
    assert!(bounds(vcx, "call-bar-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn people_change_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    people_change_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn people_change_at_once_when_frozen(cx: &mut TestAppContext) {
    people_change_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn people_change_at_once_in_an_inactive_window(cx: &mut TestAppContext) {
    people_change_at_once(cx, Mode::Inactive);
}

// Mute and camera.

fn muted_and_filming() -> CallBarModel {
    let mut m = model(&["Ada"]);
    m.mic = MediaState::Muted;
    m.video.as_mut().unwrap().camera = VideoControl::On;
    m
}

const FADING: [&str; 2] = ["call-bar-mute-fading", "call-bar-camera-toggle-fading"];

#[gpui::test]
fn mute_and_camera_icons_crossfade_then_stop(cx: &mut TestAppContext) {
    let (bar, vcx) = call_bar(cx, Mode::Live, model(&["Ada"]));
    advance(vcx, DURATION_BASE + MS);
    for id in FADING {
        assert!(bounds(vcx, id).is_none(), "{id}");
    }
    set(&bar, muted_and_filming(), vcx);
    for id in FADING {
        assert!(bounds(vcx, id).is_some(), "{id}");
    }
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_FAST + MS);
    for id in FADING {
        assert!(bounds(vcx, id).is_none(), "{id}");
    }
    assert_no_frames(vcx);
}

fn icons_swap_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (bar, vcx) = call_bar(cx, mode, model(&["Ada"]));
    set(&bar, muted_and_filming(), vcx);
    for id in FADING {
        assert!(bounds(vcx, id).is_none(), "{id}");
    }
    assert_no_frames(vcx);
}

#[gpui::test]
fn icons_swap_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    icons_swap_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn icons_swap_at_once_when_frozen(cx: &mut TestAppContext) {
    icons_swap_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn icons_swap_at_once_in_an_inactive_window(cx: &mut TestAppContext) {
    icons_swap_at_once(cx, Mode::Inactive);
}

#[gpui::test]
fn the_mini_window_icons_crossfade_then_stop(cx: &mut TestAppContext) {
    init(cx, Mode::Live);
    let (h, vcx) = host::<CallMini>(cx, Mode::Live);
    let mini = vcx.update(|_, cx| cx.new(|_| CallMini::new(model(&["Ada"]), None)));
    show(&h, mini.clone(), vcx);
    mini.update(vcx, |m, cx| m.set_model(muted_and_filming(), false, cx));
    draw(vcx);
    assert!(bounds(vcx, "call-mini-mute-fading").is_some());
    assert!(bounds(vcx, "call-mini-camera-fading").is_some());
    advance(vcx, DURATION_FAST + MS);
    assert!(bounds(vcx, "call-mini-mute-fading").is_none());
    assert_no_frames(vcx);
}

fn mini_icons_swap_at_once(cx: &mut TestAppContext, mode: Mode) {
    init(cx, mode);
    let (h, vcx) = host::<CallMini>(cx, mode);
    let mini = vcx.update(|_, cx| cx.new(|_| CallMini::new(model(&["Ada"]), None)));
    show(&h, mini.clone(), vcx);
    mini.update(vcx, |m, cx| m.set_model(muted_and_filming(), false, cx));
    draw(vcx);
    assert!(bounds(vcx, "call-mini-mute-fading").is_none());
    assert!(bounds(vcx, "call-mini-camera-fading").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_mini_window_icons_swap_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    mini_icons_swap_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn the_mini_window_icons_swap_at_once_when_frozen(cx: &mut TestAppContext) {
    mini_icons_swap_at_once(cx, Mode::Frozen);
}

// The call pill.

/// A call pill, with this user in it, shown in an already open window.
fn call_pill(
    cx: &mut TestAppContext,
    mode: Mode,
    m: CallBarModel,
) -> (Entity<CallPill>, &mut VisualTestContext) {
    init(cx, mode);
    let (h, vcx) = host::<CallPill>(cx, mode);
    let pill = vcx.update(|_, cx| cx.new(|cx| CallPill::new(m, Some(person("Me")), cx)));
    show(&h, pill.clone(), vcx);
    (pill, vcx)
}

fn set_pill(pill: &Entity<CallPill>, m: CallBarModel, vcx: &mut VisualTestContext) {
    pill.update(vcx, |p, cx| p.set_call(m, Some(person("Me")), cx));
    draw(vcx);
}

#[gpui::test]
fn the_call_pill_fades_in_then_stops(cx: &mut TestAppContext) {
    let (_pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada"]));
    assert!(bounds(vcx, "call-pill-fading").is_some());
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_BASE + MS);
    assert!(bounds(vcx, "call-pill-fading").is_none());
    assert_no_frames(vcx);
}

fn the_call_pill_is_there_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (_pill, vcx) = call_pill(cx, mode, model(&["Ada"]));
    assert!(bounds(vcx, "call-pill").is_some());
    assert!(bounds(vcx, "call-pill-fading").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_call_pill_does_not_fade_under_reduce_motion(cx: &mut TestAppContext) {
    the_call_pill_is_there_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn the_call_pill_does_not_fade_when_frozen(cx: &mut TestAppContext) {
    the_call_pill_is_there_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn the_call_pill_does_not_fade_in_an_inactive_window(cx: &mut TestAppContext) {
    the_call_pill_is_there_at_once(cx, Mode::Inactive);
}

#[gpui::test]
fn someone_joining_the_pill_pops_in_then_stops(cx: &mut TestAppContext) {
    let (pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada"]));
    advance(vcx, DURATION_BASE + MS);
    set_pill(&pill, model(&["Ada", "Bob"]), vcx);
    assert_popping(vcx, "call-pill-avatar-1", metrics::LAYOUT_AVATAR_2XS);
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_BASE + MS);
    assert_eq!(
        painted_width(vcx, "call-pill-avatar-1"),
        metrics::LAYOUT_AVATAR_2XS
    );
    assert_no_frames(vcx);
}

#[gpui::test]
fn someone_leaving_the_pill_fades_out_then_is_gone(cx: &mut TestAppContext) {
    let (pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada", "Bob"]));
    advance(vcx, DURATION_BASE + MS);
    set_pill(&pill, model(&["Ada"]), vcx);
    assert!(bounds(vcx, "call-pill-avatar-leaving-0").is_some());
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_FAST + MS);
    assert!(bounds(vcx, "call-pill-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_pill_name_that_resolves_late_animates_nothing(cx: &mut TestAppContext) {
    let (pill, vcx) = call_pill(cx, Mode::Live, roster(&[("p1", "unknown person")]));
    advance(vcx, DURATION_BASE + MS);
    set_pill(&pill, roster(&[("p1", "Bob")]), vcx);
    let bob = bounds(vcx, "call-pill-avatar-0").expect("Bob");
    assert_eq!(bob.size.width, metrics::LAYOUT_AVATAR_2XS);
    assert!(bounds(vcx, "call-pill-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn someone_coming_into_the_pill_from_the_overflow_does_not_pop(cx: &mut TestAppContext) {
    // Three avatars with you in them: the third other is behind the "+N".
    let (pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada", "Bob", "Cleo"]));
    advance(vcx, DURATION_BASE + MS);
    set_pill(&pill, model(&["Bob", "Cleo"]), vcx);
    let cleo = bounds(vcx, "call-pill-avatar-1").expect("Cleo");
    assert_eq!(cleo.size.width, metrics::LAYOUT_AVATAR_2XS);
    assert!(bounds(vcx, "call-pill-avatar-leaving-0").is_some());
    advance(vcx, DURATION_FAST + MS);
    assert_no_frames(vcx);
}

fn pill_people_change_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (pill, vcx) = call_pill(cx, mode, model(&["Ada"]));
    set_pill(&pill, model(&["Ada", "Bob"]), vcx);
    let bob = bounds(vcx, "call-pill-avatar-1").expect("Bob");
    assert_eq!(bob.size.width, metrics::LAYOUT_AVATAR_2XS);
    assert_no_frames(vcx);
    set_pill(&pill, model(&["Ada"]), vcx);
    assert!(bounds(vcx, "call-pill-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn pill_people_change_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    pill_people_change_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn pill_people_change_at_once_when_frozen(cx: &mut TestAppContext) {
    pill_people_change_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn pill_people_change_at_once_in_an_inactive_window(cx: &mut TestAppContext) {
    pill_people_change_at_once(cx, Mode::Inactive);
}

const PILL_FADING: [&str; 3] = [
    "call-pill-mute-fading",
    "call-pill-panel-mute-fading",
    "call-pill-camera-fading",
];

/// An open pill after mute and camera were both toggled.
fn pill_toggled(cx: &mut TestAppContext, mode: Mode) -> &mut VisualTestContext {
    let (pill, vcx) = call_pill(cx, mode, model(&["Ada"]));
    pill.update(vcx, |p, cx| p.set_open(true, cx));
    draw(vcx);
    advance(vcx, DURATION_BASE + MS);
    for id in PILL_FADING {
        assert!(bounds(vcx, id).is_none(), "{id}");
    }
    set_pill(&pill, muted_and_filming(), vcx);
    vcx
}

/// A lost microphone already draws the muted icon, so a mute changes nothing.
#[gpui::test]
fn muting_a_lost_microphone_does_not_fade_the_icon(cx: &mut TestAppContext) {
    let lost = |mic| {
        let mut m = model(&["Ada"]);
        m.mic = mic;
        m.mic_lost = Some("The microphone is blocked".into());
        m
    };
    let (pill, vcx) = call_pill(cx, Mode::Live, lost(MediaState::Active));
    advance(vcx, DURATION_BASE + MS);
    set_pill(&pill, lost(MediaState::Muted), vcx);
    assert!(bounds(vcx, "call-pill-mute-fading").is_none());
    set_pill(&pill, model(&["Ada"]), vcx);
    assert!(bounds(vcx, "call-pill-mute-fading").is_some());
}

#[gpui::test]
fn the_pill_icons_crossfade_then_stop(cx: &mut TestAppContext) {
    let vcx = pill_toggled(cx, Mode::Live);
    for id in PILL_FADING {
        assert!(bounds(vcx, id).is_some(), "{id}");
    }
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_FAST + MS);
    for id in PILL_FADING {
        assert!(bounds(vcx, id).is_none(), "{id}");
    }
    assert_no_frames(vcx);
}

fn pill_icons_swap_at_once(cx: &mut TestAppContext, mode: Mode) {
    let vcx = pill_toggled(cx, mode);
    for id in PILL_FADING {
        assert!(bounds(vcx, id).is_none(), "{id}");
    }
    assert_no_frames(vcx);
}

#[gpui::test]
fn pill_icons_swap_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    pill_icons_swap_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn pill_icons_swap_at_once_when_frozen(cx: &mut TestAppContext) {
    pill_icons_swap_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn pill_icons_swap_at_once_in_an_inactive_window(cx: &mut TestAppContext) {
    pill_icons_swap_at_once(cx, Mode::Inactive);
}

// The bar above the timeline.

struct Src(WorkspaceState);

impl LiveCallSource for Src {
    fn live_call(&self, c: &ConversationId) -> Option<&LiveCall> {
        self.0.live_calls.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.0.self_user.as_ref()
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.0.members.get(u)
    }
    fn join_live_call(&mut self, _: ConversationId, _: &mut App) {
        JOINS.with(|j| j.set(j.get() + 1));
    }
}

thread_local! {
    static JOINS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn live(who: &[&str]) -> LiveCall {
    LiveCall {
        id: LiveCallId(Arc::from("H-C1")),
        conversation: cid("C1"),
        participants: who.iter().map(|u| uid(u)).collect::<Vec<_>>().into(),
        started: 0,
        created_by: None,
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Vec::new().into(),
        declined: Vec::new().into(),
    }
}

fn live_bar<'a>(
    cx: &'a mut TestAppContext,
    mode: Mode,
    who: Option<&[&str]>,
) -> (Entity<Src>, &'a mut VisualTestContext) {
    init(cx, mode);
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    s.self_user = Some(uid("u1"));
    for (id, name) in [("u1", "Ada"), ("u2", "Bob")] {
        s.members.insert(uid(id), member(id, name));
    }
    if let Some(who) = who {
        s.live_calls.insert(cid("C1"), live(who));
    }
    let src = cx.new(|_| Src(s));
    let (h, vcx) = host::<LiveCallBar<Src>>(cx, mode);
    let s2 = src.clone();
    let bar = vcx.update(|_, cx| cx.new(|cx| LiveCallBar::new(s2, cid("C1"), cx)));
    show(&h, bar, vcx);
    (src, vcx)
}

fn call_is(src: &Entity<Src>, who: &[&str], vcx: &mut VisualTestContext) {
    src.update(vcx, |s, cx| {
        s.0.live_calls.insert(cid("C1"), live(who));
        cx.notify();
    });
    draw(vcx);
}

#[gpui::test]
fn a_call_that_starts_here_slides_in_then_stops(cx: &mut TestAppContext) {
    let (src, vcx) = live_bar(cx, Mode::Live, None);
    call_is(&src, &["u1"], vcx);
    let first = bounds(vcx, "live-call-bar").expect("bar");
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_BASE + MS);
    let end = bounds(vcx, "live-call-bar").expect("bar");
    assert!(first.origin.y < end.origin.y);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_call_already_running_is_just_there(cx: &mut TestAppContext) {
    let (_src, vcx) = live_bar(cx, Mode::Live, Some(&["u1"]));
    assert_no_frames(vcx);
}

#[gpui::test]
fn live_bar_people_pop_in_and_fade_out(cx: &mut TestAppContext) {
    let (src, vcx) = live_bar(cx, Mode::Live, Some(&["u1"]));
    call_is(&src, &["u1", "u2"], vcx);
    assert_popping(vcx, "live-call-avatar-1", metrics::LAYOUT_AVATAR_SM);
    advance(vcx, DURATION_BASE + MS);
    assert_eq!(
        painted_width(vcx, "live-call-avatar-1"),
        metrics::LAYOUT_AVATAR_SM
    );
    assert_no_frames(vcx);
    call_is(&src, &["u1"], vcx);
    assert!(bounds(vcx, "live-call-avatar-leaving-0").is_some());
    advance(vcx, DURATION_FAST + MS);
    assert!(bounds(vcx, "live-call-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

fn live_bar_changes_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (src, vcx) = live_bar(cx, mode, None);
    call_is(&src, &["u1"], vcx);
    let first = bounds(vcx, "live-call-bar").expect("bar");
    assert_no_frames(vcx);
    call_is(&src, &["u1", "u2"], vcx);
    let bob = bounds(vcx, "live-call-avatar-1").expect("Bob");
    assert_eq!(bob.size.width, metrics::LAYOUT_AVATAR_SM);
    assert_eq!(bounds(vcx, "live-call-bar").unwrap().origin, first.origin);
    assert_no_frames(vcx);
    call_is(&src, &["u1"], vcx);
    assert!(bounds(vcx, "live-call-avatar-1").is_none());
    assert!(bounds(vcx, "live-call-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_live_bar_changes_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    live_bar_changes_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn the_live_bar_changes_at_once_when_frozen(cx: &mut TestAppContext) {
    live_bar_changes_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn your_tile_fades_in_when_you_join(cx: &mut TestAppContext) {
    let (src, vcx) = live_bar(cx, Mode::Live, Some(&["u2"]));
    call_is(&src, &["u2", "u1"], vcx);
    let you = bounds(vcx, "live-call-avatar-1").expect("you");
    // A fade, not a pop.
    assert_eq!(you.size.width, metrics::LAYOUT_AVATAR_SM);
    assert!(bounds(vcx, "live-call-avatar-1-fading").is_some());
    assert!(frames_requested(vcx) > 0);
    advance(vcx, DURATION_BASE + MS);
    assert!(bounds(vcx, "live-call-avatar-1-fading").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn your_tile_fades_in_in_a_call_you_start(cx: &mut TestAppContext) {
    let (src, vcx) = live_bar(cx, Mode::Live, None);
    call_is(&src, &["u1"], vcx);
    assert!(bounds(vcx, "live-call-avatar-0-fading").is_some());
    advance(vcx, DURATION_BASE + MS);
    assert!(bounds(vcx, "live-call-avatar-0-fading").is_none());
    assert_no_frames(vcx);
}

fn your_tile_is_there_at_once(cx: &mut TestAppContext, mode: Mode) {
    let (src, vcx) = live_bar(cx, mode, Some(&["u2"]));
    call_is(&src, &["u2", "u1"], vcx);
    assert!(bounds(vcx, "live-call-avatar-1").is_some());
    assert!(bounds(vcx, "live-call-avatar-1-fading").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn your_tile_does_not_fade_under_reduce_motion(cx: &mut TestAppContext) {
    your_tile_is_there_at_once(cx, Mode::Reduced);
}

#[gpui::test]
fn your_tile_does_not_fade_when_frozen(cx: &mut TestAppContext) {
    your_tile_is_there_at_once(cx, Mode::Frozen);
}

#[gpui::test]
fn a_live_bar_name_that_resolves_late_animates_nothing(cx: &mut TestAppContext) {
    let (src, vcx) = live_bar(cx, Mode::Live, Some(&["u3"]));
    src.update(vcx, |s, cx| {
        s.0.members.insert(uid("u3"), member("u3", "Cleo"));
        cx.notify();
    });
    draw(vcx);
    let cleo = bounds(vcx, "live-call-avatar-0").expect("Cleo");
    assert_eq!(cleo.size.width, metrics::LAYOUT_AVATAR_SM);
    assert!(bounds(vcx, "live-call-avatar-leaving-0").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_live_bar_person_from_the_overflow_does_not_pop(cx: &mut TestAppContext) {
    let ids: Vec<String> = (0..=MAX_AVATARS).map(|i| format!("p{i}")).collect();
    let all: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (src, vcx) = live_bar(cx, Mode::Live, Some(&all));
    call_is(&src, &all[1..], vcx);
    let came_in: &'static str = format!("live-call-avatar-{}", MAX_AVATARS - 1).leak();
    let b = bounds(vcx, came_in).expect("came in");
    assert_eq!(b.size.width, metrics::LAYOUT_AVATAR_SM);
    assert!(bounds(vcx, "live-call-avatar-leaving-0").is_some());
    advance(vcx, DURATION_FAST + MS);
    assert_no_frames(vcx);
}

// The incoming ring.

struct Ring {
    ringing: bool,
}

impl Render for Ring {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = RingBannerData {
            caller: "Ada".into(),
        };
        div().size_full().relative().children(
            self.ringing
                .then(|| ring_banner(&data, |_, _, _| {}, |_, _, _| {}, cx)),
        )
    }
}

fn ring(cx: &mut TestAppContext, mode: Mode) -> (Entity<Ring>, &mut VisualTestContext) {
    init(cx, mode);
    let (h, vcx) = host::<Ring>(cx, mode);
    let view = vcx.update(|_, cx| cx.new(|_| Ring { ringing: true }));
    show(&h, view.clone(), vcx);
    (view, vcx)
}

/// How many times the pulse renders over one cycle and a half.
fn pulses(vcx: &mut VisualTestContext) -> usize {
    let before = ring_pulse_renders();
    for _ in 0..18 {
        vcx.executor().advance_clock(DURATION_TYPING_PULSE / 12);
        vcx.run_until_parked();
    }
    ring_pulse_renders() - before
}

fn stop_ringing(view: &Entity<Ring>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| {
        v.ringing = false;
        cx.notify();
    });
    draw(vcx);
}

#[gpui::test]
fn the_ring_banner_slides_in_and_pulses_while_it_rings(cx: &mut TestAppContext) {
    let (view, vcx) = ring(cx, Mode::Live);
    let first = bounds(vcx, "ring-join").expect("banner");
    advance(vcx, DURATION_BASE + MS);
    let end = bounds(vcx, "ring-join").expect("banner");
    assert!(first.origin.y < end.origin.y, "{first:?} {end:?}");
    assert!(pulses(vcx) > 5, "the rings pulse");
    stop_ringing(&view, vcx);
    assert!(bounds(vcx, "ring-join").is_none());
    assert_eq!(pulses(vcx), 0, "the loop ends with the ring");
    assert_no_frames(vcx);
}

fn the_ring_is_still(cx: &mut TestAppContext, mode: Mode) {
    let (view, vcx) = ring(cx, mode);
    let first = bounds(vcx, "ring-join").expect("banner");
    assert_no_frames(vcx);
    assert_eq!(pulses(vcx), 0, "no pulse");
    advance(vcx, DURATION_BASE + MS);
    assert_eq!(bounds(vcx, "ring-join"), Some(first));
    stop_ringing(&view, vcx);
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_ring_is_still_under_reduce_motion(cx: &mut TestAppContext) {
    the_ring_is_still(cx, Mode::Reduced);
}

#[gpui::test]
fn the_ring_is_still_when_frozen(cx: &mut TestAppContext) {
    the_ring_is_still(cx, Mode::Frozen);
}

#[gpui::test]
fn the_ring_is_still_in_an_inactive_window(cx: &mut TestAppContext) {
    the_ring_is_still(cx, Mode::Inactive);
}

// What is inside something that fades or slides in keeps its press and focus
// when the motion ends.

fn events(pill: &Entity<CallPill>, vcx: &mut VisualTestContext) -> Rc<RefCell<Vec<CallBarEvent>>> {
    let got = Rc::<RefCell<Vec<CallBarEvent>>>::default();
    let into = got.clone();
    vcx.update(|_, cx| {
        cx.subscribe(pill, move |_, e: &CallBarEvent, _| {
            into.borrow_mut().push(e.clone())
        })
        .detach();
    });
    got
}

#[gpui::test]
fn a_press_on_mute_that_spans_the_end_of_the_fade_clicks(cx: &mut TestAppContext) {
    let (pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada"]));
    let got = events(&pill, vcx);
    let at = bounds(vcx, "call-pill-mute").expect("mute").center();
    let none = gpui::Modifiers::none();
    vcx.simulate_mouse_down(at, gpui::MouseButton::Left, none);
    advance(vcx, DURATION_BASE + MS);
    vcx.simulate_mouse_up(at, gpui::MouseButton::Left, none);
    vcx.run_until_parked();
    assert_eq!(*got.borrow(), [CallBarEvent::ToggleMute]);
}

/// Focuses the `tabs`th stop of the pill while it fades in, then presses Enter
/// once the fade is over.
fn focus_outlives_the_fade(cx: &mut TestAppContext, tabs: usize, want: CallBarEvent) {
    let (pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada"]));
    let got = events(&pill, vcx);
    for _ in 0..tabs {
        vcx.update(|w, cx| w.focus_next(cx));
        draw(vcx);
    }
    advance(vcx, DURATION_BASE + MS);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(*got.borrow(), [want]);
}

#[gpui::test]
fn mute_stays_focused_when_the_fade_ends(cx: &mut TestAppContext) {
    focus_outlives_the_fade(cx, 2, CallBarEvent::ToggleMute);
}

#[gpui::test]
fn leave_stays_focused_when_the_fade_ends(cx: &mut TestAppContext) {
    focus_outlives_the_fade(cx, 3, CallBarEvent::Leave);
}

#[gpui::test]
fn a_press_on_join_that_spans_the_end_of_the_slide_joins(cx: &mut TestAppContext) {
    let (src, vcx) = live_bar(cx, Mode::Live, None);
    call_is(&src, &["u2"], vcx);
    let at = bounds(vcx, "live-call-join").expect("Join").center();
    let none = gpui::Modifiers::none();
    let before = JOINS.with(std::cell::Cell::get);
    vcx.simulate_mouse_down(at, gpui::MouseButton::Left, none);
    advance(vcx, DURATION_BASE + MS);
    vcx.simulate_mouse_up(at, gpui::MouseButton::Left, none);
    vcx.run_until_parked();
    assert_eq!(JOINS.with(std::cell::Cell::get), before + 1);
    assert_no_frames(vcx);
}

// A call with a "+N": the pill never draws one avatar more than it has places.

#[gpui::test]
fn the_pill_does_not_widen_while_someone_leaves_a_call_with_more(cx: &mut TestAppContext) {
    let (pill, vcx) = call_pill(cx, Mode::Live, model(&["Ada", "Bob", "Cleo", "Dan", "Eve"]));
    advance(vcx, DURATION_BASE + MS);
    let before = bounds(vcx, "call-pill-main").expect("pill");
    let time = bounds(vcx, "call-pill-time").expect("time");
    set_pill(&pill, model(&["Bob", "Cleo", "Dan", "Eve"]), vcx);
    assert!(bounds(vcx, "call-pill-avatar-leaving-0").is_some());
    for by in [Duration::ZERO, DURATION_FAST / 2, DURATION_FAST] {
        advance(vcx, by);
        let now = bounds(vcx, "call-pill-main").expect("pill");
        assert!(now.size.width <= before.size.width, "{before:?} {now:?}");
        assert_eq!(bounds(vcx, "call-pill-time"), Some(time));
    }
    assert_no_frames(vcx);
}
