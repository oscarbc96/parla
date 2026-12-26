//! Reaction pills move only when a reaction changes: a new pill pops, a count
//! crossfades, your own toggle presses, an emptied pill narrows out. Each ends,
//! asks for no more frames and holds still under reduced motion (PAR-189).

use std::sync::Arc;
use std::time::Duration;

use components::{Timeline, TimelineSource};
use domain::test_support::{cid, member, mid, msg, uid};
use domain::{
    Capabilities, ConversationId, CustomEmoji, EmojiRef, HistoryPage, Input, Member, Message,
    MessageId, MessageWindow, ProviderEvent, Reaction, UserId, WorkspaceState, reduce,
};
use gpui::{App, AppContext as _, Entity, Pixels, TestAppContext, VisualTestContext, px};
use settings::{Clock, WorkspaceKey};
use themes::metrics::{DURATION_BASE, DURATION_FAST, SPACE_8};

use crate::common::{assert_no_frames, frames_requested};

fn emoji(code: &str, glyph: &str) -> EmojiRef {
    EmojiRef {
        shortcode: code.into(),
        unicode: Some(glyph.into()),
        skin_tone: None,
    }
}

fn thumbs() -> EmojiRef {
    emoji("thumbsup", "\u{1F44D}")
}

fn eyes() -> EmojiRef {
    emoji("eyes", "\u{1F440}")
}

struct Src {
    state: WorkspaceState,
    caps: Capabilities,
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        Vec::new()
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: EmojiRef, _: bool, _: &mut App) {}
}

struct Rig<'a> {
    src: Entity<Src>,
    view: Entity<Timeline<Src>>,
    vcx: &'a mut VisualTestContext,
}

const FIRST: &str = "1000.000001";
const SECOND: &str = "1000.000002";

fn with_thumbs(ts: &str) -> Message {
    let mut m = msg("C1", ts, "hi");
    m.reactions = Arc::from(vec![Reaction {
        emoji: thumbs(),
        count: 1,
        users: Arc::from(vec![uid("u2")]),
        me: false,
    }]);
    m
}

/// Two messages, each already carrying one thumbs-up by someone else.
fn setup(cx: &mut TestAppContext) -> Rig<'_> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u1"), member("u1", "Alice"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![with_thumbs(FIRST), with_thumbs(SECOND)],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        caps: Capabilities::default(),
    });
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    Rig { src, view, vcx }
}

impl Rig<'_> {
    fn event(&mut self, ev: ProviderEvent) {
        self.src.update(self.vcx, |s, cx| {
            reduce(&mut s.state, Input::Provider(ev));
            cx.notify();
        });
        self.vcx.run_until_parked();
        self.draw();
    }

    fn react(&mut self, ts: &str, emoji: EmojiRef, user: &str, added: bool) {
        self.event(ProviderEvent::ReactionChanged {
            id: mid("C1", ts),
            emoji,
            user: uid(user),
            added,
        });
    }

    fn draw(&mut self) {
        self.vcx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }

    fn advance(&mut self, by: Duration) {
        self.vcx.executor().advance_clock(by);
        self.vcx.run_until_parked();
        self.draw();
    }

    fn settle(&mut self, after: Duration) {
        self.advance(after + Duration::from_millis(1));
    }

    fn height(&mut self, selector: &'static str) -> Pixels {
        self.vcx.debug_bounds(selector).expect(selector).size.height
    }

    fn width(&mut self, selector: &'static str) -> Pixels {
        self.vcx.debug_bounds(selector).expect(selector).size.width
    }

    fn drawn(&mut self, selector: &'static str) -> bool {
        self.vcx.debug_bounds(selector).is_some()
    }

    fn animating(&mut self) -> Vec<(MessageId, String)> {
        self.view
            .read_with(self.vcx, |v, cx| v.animating_reactions(cx))
    }
}

fn close_to(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(1.0)
}

fn reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
}

fn frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
}

#[gpui::test]
fn loading_existing_reactions_animates_nothing(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    assert_eq!(r.animating(), vec![]);
    assert_no_frames(r.vcx);
}

#[gpui::test]
fn messages_that_arrive_with_reactions_are_not_new_pills(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    for ts in ["999.000001", "1000.000003"] {
        r.event(ProviderEvent::MessagePosted(with_thumbs(ts)));
        assert_eq!(r.animating(), vec![]);
        assert_no_frames(r.vcx);
    }
}

#[gpui::test]
fn a_new_pill_pops_then_stops(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, eyes(), "u2", true);
    assert!(close_to(r.height("reaction-eyes"), SPACE_8 * 0.6));
    assert!(frames_requested(r.vcx) > 0);
    r.settle(DURATION_BASE);
    assert!(close_to(r.height("reaction-eyes"), SPACE_8));
    assert_eq!(r.animating(), vec![]);
    assert_no_frames(r.vcx);
}

#[gpui::test]
fn redraws_do_not_restart_a_pop(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, eyes(), "u2", true);
    r.advance(DURATION_BASE / 2);
    r.view.update(r.vcx, |_, cx| cx.notify());
    r.vcx.run_until_parked();
    r.settle(DURATION_BASE / 2);
    assert!(close_to(r.height("reaction-eyes"), SPACE_8));
    assert_no_frames(r.vcx);
}

fn a_new_pill_appears_at_once(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, eyes(), "u2", true);
    assert!(close_to(r.height("reaction-eyes"), SPACE_8));
    assert_no_frames(r.vcx);
}

#[gpui::test]
fn a_new_pill_appears_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    reduce_motion(cx);
    a_new_pill_appears_at_once(cx);
}

#[gpui::test]
fn a_new_pill_appears_at_once_when_frozen(cx: &mut TestAppContext) {
    frozen(cx);
    a_new_pill_appears_at_once(cx);
}

#[gpui::test]
fn a_count_change_crossfades_then_stops(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, thumbs(), "u3", true);
    assert!(r.drawn("reaction-count-old-thumbsup"));
    assert!(close_to(r.height("reaction-thumbsup"), SPACE_8));
    r.settle(DURATION_FAST);
    assert!(!r.drawn("reaction-count-old-thumbsup"));
    assert_no_frames(r.vcx);
}

fn a_count_changes_at_once(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, thumbs(), "u3", true);
    assert!(!r.drawn("reaction-count-old-thumbsup"));
    assert_no_frames(r.vcx);
}

#[gpui::test]
fn a_count_changes_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    reduce_motion(cx);
    a_count_changes_at_once(cx);
}

#[gpui::test]
fn a_count_changes_at_once_when_frozen(cx: &mut TestAppContext) {
    frozen(cx);
    a_count_changes_at_once(cx);
}

/// Leaves only the second row's thumbs-up, then toggles mine on it.
#[gpui::test]
fn my_toggle_presses_then_stops(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, thumbs(), "u1", true);
    assert!(close_to(r.height("reaction-thumbsup"), SPACE_8 * 0.9));
    r.settle(DURATION_FAST);
    assert!(close_to(r.height("reaction-thumbsup"), SPACE_8));
    assert_no_frames(r.vcx);
    r.react(SECOND, thumbs(), "u1", false);
    assert!(close_to(r.height("reaction-thumbsup"), SPACE_8 * 0.9));
    r.settle(DURATION_FAST);
    assert_no_frames(r.vcx);
}

fn my_toggle_changes_at_once(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, thumbs(), "u1", true);
    assert!(close_to(r.height("reaction-thumbsup"), SPACE_8));
    assert_no_frames(r.vcx);
}

#[gpui::test]
fn my_toggle_changes_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    reduce_motion(cx);
    my_toggle_changes_at_once(cx);
}

#[gpui::test]
fn my_toggle_changes_at_once_when_frozen(cx: &mut TestAppContext) {
    frozen(cx);
    my_toggle_changes_at_once(cx);
}

#[gpui::test]
fn an_emptied_pill_narrows_out_then_stops(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    let full = r.width("reaction-thumbsup");
    r.react(SECOND, thumbs(), "u2", false);
    assert!(
        r.drawn("reaction-out-thumbsup"),
        "still drawn while leaving"
    );
    r.advance(DURATION_FAST / 2);
    assert!(r.width("reaction-out-thumbsup") < full);
    r.settle(DURATION_FAST / 2);
    assert!(!r.drawn("reaction-out-thumbsup"));
    assert_eq!(r.animating(), vec![]);
    assert_no_frames(r.vcx);
}

fn an_emptied_pill_leaves_at_once(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, thumbs(), "u2", false);
    assert!(!r.drawn("reaction-out-thumbsup"));
    assert_no_frames(r.vcx);
}

#[gpui::test]
fn an_emptied_pill_leaves_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    reduce_motion(cx);
    an_emptied_pill_leaves_at_once(cx);
}

#[gpui::test]
fn an_emptied_pill_leaves_at_once_when_frozen(cx: &mut TestAppContext) {
    frozen(cx);
    an_emptied_pill_leaves_at_once(cx);
}

#[gpui::test]
fn only_the_changed_row_animates_and_no_row_is_measured_again(cx: &mut TestAppContext) {
    let mut r = setup(cx);
    r.react(SECOND, eyes(), "u2", true);
    assert_eq!(r.animating(), vec![(mid("C1", SECOND), "eyes".to_string())]);
    let measured = r.view.read_with(r.vcx, |v, _| v.remeasured_rows());
    r.advance(DURATION_BASE / 2);
    r.settle(DURATION_BASE / 2);
    assert_eq!(
        r.view.read_with(r.vcx, |v, _| v.remeasured_rows()),
        measured
    );
    assert_no_frames(r.vcx);
}
