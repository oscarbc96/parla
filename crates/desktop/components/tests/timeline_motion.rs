//! Motion of the timeline: your sent row, its confirmation and failure, a
//! live message, the "New" divider and the jump-to-latest pill. Each one ends,
//! draws no more frames and holds still under reduced motion; history, a
//! channel switch, scrollback and a reload animate nothing.

use std::sync::Arc;
use std::time::Duration;

use components::{RowPart, Timeline};
use domain::test_support::{cid, uid};
use domain::{
    ClientMsgId, ConversationId, DeliveryState, HistoryPage, Input, Message, MessageId,
    ProviderEvent, reduce,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use themes::metrics::{self, DURATION_BASE, DURATION_FAST};

use crate::common::{assert_no_frames, frames_requested};
use crate::timeline::{Src, all_caps, m, n_msgs, setup_with};

type View = Entity<Timeline<Src>>;

fn setup(cx: &mut TestAppContext) -> (Entity<Src>, View, &mut VisualTestContext) {
    let (src, view, vcx) = setup_with(cx, all_caps(), None, |s| s.load(n_msgs(3), false));
    assert_no_frames(vcx);
    (src, view, vcx)
}

/// A message by `author` at `t`, sent by this client as `client`.
fn sent(t: &str, author: &str, client: &str, state: DeliveryState) -> Message {
    let mut x = m(t, author);
    x.client_msg_id = Some(ClientMsgId(Arc::from(client)));
    x.state = state;
    x
}

/// The message arrives by a live event.
fn post(src: &Entity<Src>, msg: Message, vcx: &mut VisualTestContext) -> MessageId {
    let id = msg.id.clone();
    src.update(vcx, |s, cx| {
        s.live.insert(msg.id.clone());
        reduce(
            &mut s.state,
            Input::Provider(ProviderEvent::MessagePosted(msg)),
        );
        cx.notify();
    });
    vcx.run_until_parked();
    id
}

fn arrive(src: &Entity<Src>, vcx: &mut VisualTestContext) -> MessageId {
    post(src, m("2000000.000001", "u2"), vcx)
}

/// Time passes and the platform delivers the frame that was asked for.
fn run_for(by: Duration, vcx: &mut VisualTestContext) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
}

fn finish(vcx: &mut VisualTestContext) {
    run_for(DURATION_BASE + Duration::from_millis(1), vcx);
}

fn progress(
    view: &View,
    id: &MessageId,
    part: RowPart,
    vcx: &mut VisualTestContext,
) -> Option<f32> {
    view.read_with(vcx, |t, _| t.motion_progress(id, part))
}

fn row_top(vcx: &mut VisualTestContext) -> gpui::Pixels {
    vcx.debug_bounds("timeline-motion-row")
        .expect("animated row")
        .origin
        .y
}

fn assert_still(view: &View, vcx: &mut VisualTestContext) {
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_no_frames(vcx);
}

/// Enters over `base` with a 4 px rise, then draws no more frames.
fn assert_enters(view: &View, id: &MessageId, vcx: &mut VisualTestContext) {
    assert_eq!(progress(view, id, RowPart::Enter, vcx), Some(0.0));
    // The list lays the row out in its final place; only the paint is lower.
    let slot = vcx
        .debug_bounds("timeline-motion-slot")
        .expect("slot")
        .origin
        .y;
    assert_eq!(row_top(vcx) - slot, metrics::SPACE_2);
    assert!(frames_requested(vcx) > 0);
    finish(vcx);
    assert_eq!(progress(view, id, RowPart::Enter, vcx), None);
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_live_message_fades_and_rises_in(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    let id = arrive(&src, vcx);
    assert_enters(&view, &id, vcx);
}

#[gpui::test]
fn your_pending_row_fades_and_rises_in(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    let id = post(
        &src,
        sent("2000000.000001", "u1", "c1", DeliveryState::Pending),
        vcx,
    );
    assert_enters(&view, &id, vcx);
}

#[gpui::test]
fn a_confirmed_send_fades_to_full(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    post(
        &src,
        sent("2000000.000001", "u1", "c1", DeliveryState::Pending),
        vcx,
    );
    finish(vcx);
    let id = post(
        &src,
        sent("2000001.000001", "u1", "c1", DeliveryState::Delivered),
        vcx,
    );
    assert_eq!(progress(&view, &id, RowPart::Confirm, vcx), Some(0.0));
    assert_eq!(progress(&view, &id, RowPart::Enter, vcx), None, "no replay");
    assert!(frames_requested(vcx) > 0);
    run_for(DURATION_FAST + Duration::from_millis(1), vcx);
    assert_eq!(progress(&view, &id, RowPart::Confirm, vcx), None);
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_failed_send_fades_its_error_line_in(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    post(
        &src,
        sent("2000000.000001", "u1", "c1", DeliveryState::Pending),
        vcx,
    );
    finish(vcx);
    let failed = DeliveryState::Failed("nope".into());
    let id = post(&src, sent("2000000.000001", "u1", "c1", failed), vcx);
    assert_eq!(progress(&view, &id, RowPart::Failed, vcx), Some(0.0));
    assert!(vcx.debug_bounds("message-not-sent-mark").is_some());
    assert!(frames_requested(vcx) > 0);
    run_for(DURATION_FAST + Duration::from_millis(1), vcx);
    assert_eq!(progress(&view, &id, RowPart::Failed, vcx), None);
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_new_divider_fades_in_when_a_message_is_marked_unread(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx);
    let id = n_msgs(3)[1].id.clone();
    view.update(vcx, |t, cx| t.mark_unread(id.clone(), cx));
    vcx.run_until_parked();
    assert_eq!(progress(&view, &id, RowPart::Divider, vcx), Some(0.0));
    assert!(vcx.debug_bounds("timeline-new-divider").is_some());
    assert!(frames_requested(vcx) > 0);
    finish(vcx);
    assert_eq!(progress(&view, &id, RowPart::Divider, vcx), None);
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_no_frames(vcx);
}

/// The window is detached from the live tail, as after a jump.
fn detach(src: &Entity<Src>, vcx: &mut VisualTestContext) {
    src.update(vcx, |s, cx| {
        let w = s.state.windows.get_mut(&cid("C1")).expect("window");
        w.set_has_more_after(true);
        // Any change of the window's revision mirrors it again.
        reduce(
            &mut s.state,
            Input::Provider(ProviderEvent::MessagePosted(m("1000000.000001", "u2"))),
        );
        cx.notify();
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn the_jump_to_latest_pill_slides_up(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    detach(&src, vcx);
    assert_eq!(view.read_with(vcx, |t, _| t.pill_progress()), Some(0.0));
    let top = |vcx: &mut VisualTestContext| {
        vcx.debug_bounds("timeline-jump-to-latest")
            .expect("pill")
            .origin
            .y
    };
    let start = top(vcx);
    assert!(frames_requested(vcx) > 0);
    finish(vcx);
    assert_eq!(view.read_with(vcx, |t, _| t.pill_progress()), None);
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_eq!(start - top(vcx), metrics::SPACE_4);
    assert_no_frames(vcx);
}

fn everything_appears_at_once(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    arrive(&src, vcx);
    assert_still(&view, vcx);
    post(
        &src,
        sent("2000001.000001", "u1", "c1", DeliveryState::Pending),
        vcx,
    );
    assert_still(&view, vcx);
    post(
        &src,
        sent("2000002.000001", "u1", "c1", DeliveryState::Delivered),
        vcx,
    );
    assert_still(&view, vcx);
    post(
        &src,
        sent("2000003.000001", "u1", "c2", DeliveryState::Pending),
        vcx,
    );
    let failed = DeliveryState::Failed("nope".into());
    post(&src, sent("2000003.000001", "u1", "c2", failed), vcx);
    assert!(vcx.debug_bounds("message-not-sent-mark").is_some());
    assert_still(&view, vcx);
    let id = n_msgs(3)[1].id.clone();
    view.update(vcx, |t, cx| t.mark_unread(id, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("timeline-new-divider").is_some());
    assert_still(&view, vcx);
    detach(&src, vcx);
    assert!(vcx.debug_bounds("timeline-jump-to-latest").is_some());
    assert_eq!(view.read_with(vcx, |t, _| t.pill_progress()), None);
    assert_still(&view, vcx);
}

#[gpui::test]
fn reduced_motion_draws_the_end_state_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    everything_appears_at_once(cx);
}

#[gpui::test]
fn a_frozen_harness_draws_the_end_state_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    everything_appears_at_once(cx);
}

fn page(src: &Entity<Src>, c: &ConversationId, msgs: Vec<Message>, vcx: &mut VisualTestContext) {
    let c = c.clone();
    src.update(vcx, |s, cx| {
        reduce(
            &mut s.state,
            Input::HistoryLoaded {
                conversation: c,
                page: HistoryPage {
                    messages: msgs,
                    has_more: false,
                    thread_read: None,
                },
            },
        );
        cx.notify();
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn history_a_channel_switch_and_a_reload_animate_nothing(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    // A page of history, older and newer than what is shown.
    let mut older = m("900000.000001", "u2");
    older.author = Some(uid("u2"));
    page(&src, &cid("C1"), vec![older], vcx);
    assert_still(&view, vcx);
    page(&src, &cid("C1"), vec![m("3000000.000001", "u2")], vcx);
    assert_still(&view, vcx);
    let mut other = m("500.000001", "u2");
    other.id.conversation = cid("C2");
    page(&src, &cid("C2"), vec![other], vcx);
    view.update(vcx, |t, cx| t.set_conversation(cid("C2"), cx));
    vcx.run_until_parked();
    assert_still(&view, vcx);
    view.update(vcx, |t, cx| t.set_conversation(cid("C1"), cx));
    vcx.run_until_parked();
    assert_still(&view, vcx);
}

#[gpui::test]
fn a_message_arriving_while_you_read_older_ones_does_not_animate(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup_with(cx, all_caps(), None, |s| s.load(n_msgs(80), false));
    crate::timeline::wheel(vcx, 4000.0);
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |t, _| t.is_at_bottom()));
    arrive(&src, vcx);
    assert_still(&view, vcx);
}

/// The window is dropped, as "Jump to latest", a send from a detached window
/// and lean mode do, the timeline sees it missing, then it loads again.
fn reload(src: &Entity<Src>, msgs: Vec<Message>, vcx: &mut VisualTestContext) {
    src.update(vcx, |s, cx| {
        reduce(&mut s.state, Input::JumpToLatest(cid("C1")));
        cx.notify();
    });
    vcx.run_until_parked();
    page(src, &cid("C1"), msgs, vcx);
}

/// A reload starts no row motion. The pane's own fade over its skeleton
/// (`motion::handoff`) may run; once it ends no frames are asked for.
fn assert_reload_still(view: &View, vcx: &mut VisualTestContext) {
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    finish(vcx);
    assert_still(view, vcx);
}

#[gpui::test]
fn a_reload_does_not_replay_a_live_message(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    arrive(&src, vcx);
    finish(vcx);
    let mut msgs = n_msgs(3);
    msgs.push(m("2000000.000001", "u2"));
    reload(&src, msgs, vcx);
    assert_reload_still(&view, vcx);
}

#[gpui::test]
fn a_reload_does_not_replay_your_pending_row(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    let pending = sent("2000000.000001", "u1", "c1", DeliveryState::Pending);
    post(&src, pending.clone(), vcx);
    finish(vcx);
    let mut msgs = n_msgs(3);
    msgs.push(pending);
    reload(&src, msgs, vcx);
    assert_reload_still(&view, vcx);
}

#[gpui::test]
fn a_page_that_brings_a_live_message_animates_nothing(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    let msg = m("2000000.000001", "u2");
    src.update(vcx, |s, _| {
        s.live.insert(msg.id.clone());
    });
    page(&src, &cid("C1"), vec![msg], vcx);
    assert_still(&view, vcx);
}

#[gpui::test]
fn a_live_message_right_after_a_load_animates(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    reload(&src, n_msgs(3), vcx);
    assert_reload_still(&view, vcx);
    let id = arrive(&src, vcx);
    assert_enters(&view, &id, vcx);
}

#[gpui::test]
fn the_new_divider_fades_in_with_an_arriving_message(cx: &mut TestAppContext) {
    let mut c = domain::test_support::conv("C1", "general");
    c.unread = true;
    c.last_read = Some(n_msgs(3)[2].id.ts.clone());
    let (src, view, vcx) = setup_with(cx, all_caps(), Some(c), |s| s.load(n_msgs(3), false));
    assert!(vcx.debug_bounds("timeline-new-divider").is_none());
    let id = arrive(&src, vcx);
    assert_eq!(progress(&view, &id, RowPart::Divider, vcx), Some(0.0));
    assert!(vcx.debug_bounds("timeline-new-divider").is_some());
    assert!(frames_requested(vcx) > 0);
    finish(vcx);
    assert_eq!(progress(&view, &id, RowPart::Divider, vcx), None);
    assert_eq!(view.read_with(vcx, |t, _| t.motions()), 0);
    assert_no_frames(vcx);
}
