//! The "new messages" marker of the open conversation: captured once when a
//! conversation is opened unread, so the divider stays while it is read.

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{Bootstrap, HistoryPage, Input, OpenMarker, WorkspaceState, reduce};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut unread = conv("c1", "general");
    unread.unread = true;
    unread.last_read = Some(ts("2.000000"));
    unread.latest = Some(ts("4.000000"));
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![unread, conv("c2", "random"), conv("c3", "more")],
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
fn another_conversation_replaces_the_slot() {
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
fn a_pop_out_open_replaces_the_slot() {
    // `open_unfocused` of a pop-out is the same `Input::Open`: the main
    // timeline cached its marker already, so only the slot moves.
    let mut s = state();
    reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(
        s.open_marker,
        Some(OpenMarker {
            conversation: cid("c1"),
            marker: Some(ts("2.000000")),
        })
    );
    reduce(&mut s, Input::Open(cid("c3")));
    assert_eq!(
        s.open_marker,
        Some(OpenMarker {
            conversation: cid("c3"),
            marker: None,
        })
    );
}

#[test]
fn jumping_into_an_unread_conversation_captures_it_too() {
    let mut s = state();
    reduce(&mut s, Input::JumpTo(mid("c1", "3.000000")));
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
