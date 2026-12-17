//! Add people to a live call: who the picker offers and which declines are news.

use domain::test_support::{cid, member, uid};
use domain::{LiveCall, LiveCallId, WorkspaceState};
use parla::call_invite::{
    call_invite_rows, can_invite, declines_of_rung, new_declines, note_rung, rung_for,
};
use settings::WorkspaceKey;
use std::sync::Arc;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    for (id, n) in [("me", "Me"), ("a", "Ada"), ("b", "bob"), ("c", "Cleo")] {
        let m = member(id, n);
        s.members.insert(m.id.clone(), m);
    }
    let mut bot = member("bot", "Robot");
    bot.is_bot = true;
    s.members.insert(bot.id.clone(), bot);
    s
}

fn call(participants: &[&str], invited: &[&str], declined: &[&str]) -> LiveCall {
    LiveCall {
        id: LiveCallId(Arc::from("H1")),
        conversation: cid("C1"),
        participants: participants.iter().map(|u| uid(u)).collect(),
        started: 0,
        created_by: None,
        is_dm: false,
        webinar: None,
        thread: None,
        invited: invited.iter().map(|u| uid(u)).collect(),
        declined: declined.iter().map(|u| uid(u)).collect(),
    }
}

#[test]
fn add_people_needs_the_capability_and_a_running_call() {
    let mut s = state();
    assert!(!can_invite(&s, &cid("C1")));
    s.caps.live_call_invite = true;
    assert!(!can_invite(&s, &cid("C1")), "no call there");
    s.live_calls.insert(cid("C1"), call(&["a"], &[], &[]));
    assert!(can_invite(&s, &cid("C1")));
    assert!(!can_invite(&s, &cid("C2")));
    s.caps.live_call_invite = false;
    assert!(!can_invite(&s, &cid("C1")));
}

#[test]
fn the_picker_offers_people_not_in_the_call_and_not_still_ringing() {
    let s = state();
    let names = |c: &LiveCall| -> Vec<String> {
        call_invite_rows(&s, c)
            .into_iter()
            .map(|r| r.name.to_string())
            .collect()
    };
    // Not the user, not bots, not the people in the call; sorted by name.
    assert_eq!(names(&call(&["a"], &[], &[])), ["bob", "Cleo"]);
    // Ringing: not offered again.
    assert_eq!(names(&call(&["a"], &["b"], &[])), ["Cleo"]);
    // Declined: can be rung again.
    assert_eq!(names(&call(&["a"], &["b"], &["b"])), ["bob", "Cleo"]);
}

#[test]
fn only_new_declines_are_told_and_the_first_sight_is_not_news() {
    let mut seen = None;
    let (b, c) = (uid("b"), uid("c"));
    // First sight of the call records what it already says.
    assert!(new_declines(&mut seen, &1, std::slice::from_ref(&b)).is_empty());
    assert!(new_declines(&mut seen, &1, std::slice::from_ref(&b)).is_empty());
    assert_eq!(
        new_declines(&mut seen, &1, &[b.clone(), c.clone()]),
        std::slice::from_ref(&c)
    );
    // Told once.
    assert!(new_declines(&mut seen, &1, &[b.clone(), c.clone()]).is_empty());
    // Someone declined, was rung again and declines again: news again.
    assert!(new_declines(&mut seen, &1, std::slice::from_ref(&b)).is_empty());
    assert_eq!(new_declines(&mut seen, &1, &[b.clone(), c.clone()]), [c]);
    // Another call starts over.
    assert!(new_declines(&mut seen, &2, &[b]).is_empty());
}

#[test]
fn only_people_this_client_rang_count_for_declines_and_the_row() {
    let mut rung: Option<(&str, Vec<domain::UserId>)> = None;
    assert!(rung_for(&rung, &"C1").is_empty());
    note_rung(&mut rung, &"C1", &[uid("a")]);
    note_rung(&mut rung, &"C1", &[uid("a"), uid("b")]);
    assert_eq!(rung_for(&rung, &"C1"), [uid("a"), uid("b")]);
    assert!(rung_for(&rung, &"C2").is_empty(), "another call: nobody");
    // A decline of someone another participant rang is not this caller's news.
    assert_eq!(
        declines_of_rung(&[uid("a"), uid("c")], rung_for(&rung, &"C1")),
        [uid("a")]
    );
    // Another call replaces the record: one call at a time.
    note_rung(&mut rung, &"C2", &[uid("c")]);
    assert!(rung_for(&rung, &"C1").is_empty());
    assert_eq!(rung_for(&rung, &"C2"), [uid("c")]);
}
