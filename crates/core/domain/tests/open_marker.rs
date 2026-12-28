//! The "new messages" markers of the open conversations: captured once when a
//! conversation is opened unread, so the divider stays while it is read. One
//! for the main view and one per conversation held unfocused (pop-outs).

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{Bootstrap, HistoryPage, Input, ProviderEvent, WorkspaceState, reduce};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut unread = conv("c1", "general");
    unread.unread = true;
    unread.last_read = Some(ts("2.000000"));
    unread.latest = Some(ts("4.000000"));
    let mut other = conv("c3", "more");
    other.unread = true;
    other.last_read = Some(ts("1.000000"));
    other.latest = Some(ts("5.000000"));
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![unread, conv("c2", "random"), other],
            members: vec![],
        }),
    );
    s
}

fn load(s: &mut WorkspaceState, c: &str, tss: &[&str]) {
    reduce(
        s,
        Input::HistoryLoaded {
            conversation: cid(c),
            page: HistoryPage {
                messages: tss.iter().map(|t| msg(c, t, "m")).collect(),
                has_more: false,
                thread_read: None,
            },
        },
    );
}

#[test]
fn opening_an_unread_conversation_keeps_where_it_was_read_to() {
    let mut s = state();
    assert_eq!(s.opened_marker(&cid("c1")), None);
    reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
    // Reading it does not move the marker.
    assert!(!s.conversations[&cid("c1")].unread);
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
    // Only the open conversation has one.
    assert_eq!(s.opened_marker(&cid("c2")), None);
}

#[test]
fn a_second_open_of_the_same_conversation_does_not_recapture() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    // New posts arrive and it is read again: the marker stays.
    s.conversations.get_mut(&cid("c1")).unwrap().unread = true;
    s.conversations.get_mut(&cid("c1")).unwrap().last_read = Some(ts("9.000000"));
    reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
}

#[test]
fn a_read_conversation_opens_with_no_marker() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c2")));
    assert_eq!(s.opened_marker(&cid("c2")), Some(None));
}

#[test]
fn another_conversation_replaces_the_main_marker() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::Open(cid("c2")));
    assert_eq!(s.opened_marker(&cid("c1")), None);
    assert_eq!(s.opened_marker(&cid("c2")), Some(None));
    // Coming back to c1 (read by now) captures afresh.
    reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(None));
}

#[test]
fn a_pop_out_open_keeps_both_markers() {
    // Main opens unread c1 (no rows yet, and it is read at once); a pop-out
    // of c3 opens before c1's rows land. Both timelines ask for theirs later.
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::OpenUnfocused(cid("c3")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
    assert_eq!(s.opened_marker(&cid("c3")), Some(Some(ts("1.000000"))));
    // The pop-out is still opened: its window is asked for.
    assert_eq!(s.opened, Some(cid("c3")));
}

#[test]
fn only_the_main_view_and_pop_outs_hold_a_marker() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::OpenUnfocused(cid("c3")));
    reduce(&mut s, Input::Open(cid("c2")));
    assert_eq!(s.opened_marker(&cid("c1")), None);
    assert_eq!(s.opened_marker(&cid("c2")), Some(None));
    assert_eq!(s.opened_marker(&cid("c3")), Some(Some(ts("1.000000"))));
    reduce(&mut s, Input::CloseUnfocused(cid("c3")));
    assert_eq!(s.opened_marker(&cid("c3")), None);
}

#[test]
fn a_marker_outlives_whichever_holder_leaves_first() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::OpenUnfocused(cid("c1")));
    // The main view moves on: the pop-out still holds c1.
    reduce(&mut s, Input::Open(cid("c2")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
    // Back in the main view, then the pop-out closes: the main view holds it.
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::CloseUnfocused(cid("c1")));
    // It arrived from c2 and c1 was read by then: no divider.
    assert_eq!(s.opened_marker(&cid("c1")), Some(None));
    assert_eq!(s.opened_marker(&cid("c2")), None);
}

#[test]
fn a_post_in_a_popped_out_conversation_gets_the_divider_in_the_main_view() {
    let mut s = state();
    reduce(&mut s, Input::OpenUnfocused(cid("c1")));
    reduce(&mut s, Input::Open(cid("c2")));
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "6.000000", "new"))),
    );
    assert!(s.conversations[&cid("c1")].unread);
    reduce(&mut s, Input::Open(cid("c1")));
    // Above the new post: where it had been read to before this open.
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("4.000000"))));
    // The pop-out keeps the one it opened with, for rows still to land.
    assert_eq!(s.popout_marker(&cid("c1")), Some(Some(ts("2.000000"))));
}

#[test]
fn returning_to_a_conversation_read_in_its_pop_out_shows_no_divider() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::OpenUnfocused(cid("c1")));
    reduce(&mut s, Input::Open(cid("c2")));
    reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(None));
}

#[test]
fn a_jump_in_the_open_conversation_while_loading_keeps_its_marker() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::OpenUnfocused(cid("c3")));
    reduce(&mut s, Input::OpenAt(mid("c1", "3.000000")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
}

#[test]
fn a_plain_jump_elsewhere_leaves_the_slot() {
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, Input::JumpTo(mid("c3", "1.000000")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
    assert_eq!(s.opened_marker(&cid("c3")), None);
}

#[test]
fn opening_at_a_message_of_an_unread_conversation_captures_it() {
    let mut s = state();
    reduce(&mut s, Input::OpenAt(mid("c1", "3.000000")));
    assert_eq!(s.opened_marker(&cid("c1")), Some(Some(ts("2.000000"))));
}

#[test]
fn mark_unread_moves_the_marker_to_the_row_before() {
    let mut s = state();
    load(&mut s, "c2", &["1.000000", "2.000000", "3.000000"]);
    reduce(&mut s, Input::Open(cid("c2")));
    assert_eq!(s.opened_marker(&cid("c2")), Some(None));
    reduce(&mut s, Input::MarkUnread(mid("c2", "3.000000")));
    assert_eq!(s.opened_marker(&cid("c2")), Some(Some(ts("2.000000"))));
    // The first message: just before it.
    reduce(&mut s, Input::MarkUnread(mid("c2", "1.000000")));
    assert_eq!(s.opened_marker(&cid("c2")), Some(Some(ts("0.999999"))));
}

#[test]
fn mark_unread_of_another_conversation_leaves_the_slot() {
    let mut s = state();
    load(&mut s, "c3", &["1.000000", "2.000000"]);
    reduce(&mut s, Input::Open(cid("c2")));
    reduce(&mut s, Input::MarkUnread(mid("c3", "2.000000")));
    assert_eq!(s.opened_marker(&cid("c2")), Some(None));
    assert_eq!(s.opened_marker(&cid("c3")), None);
}
