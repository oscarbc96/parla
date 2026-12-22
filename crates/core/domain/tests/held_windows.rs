use std::sync::Arc;

use domain::test_support::{cid, conv, uid};
use domain::{Bootstrap, Effect, Input, MAX_HELD_WINDOWS, WorkspaceState, reduce};
use settings::WorkspaceKey;

fn state(n: usize) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: (0..n)
                .map(|i| conv(&format!("C{i}"), &format!("c{i}")))
                .collect(),
            members: vec![],
        }),
    );
    s
}

fn fetches(fx: &[Effect], c: &str) -> bool {
    fx.iter().any(|e| {
        matches!(e, Effect::FetchHistory { conversation, before: None } if *conversation == cid(c))
    })
}

#[test]
fn browsing_holds_at_most_the_recent_windows() {
    let n = MAX_HELD_WINDOWS * 3;
    let mut s = state(n);
    for i in 0..n {
        reduce(&mut s, Input::Open(cid(&format!("C{i}"))));
    }
    assert_eq!(s.windows.len(), MAX_HELD_WINDOWS);
    let newest = format!("C{}", n - 1);
    assert!(s.windows.contains_key(&cid(&newest)));
    assert!(!s.windows.contains_key(&cid("C0")));
    // A conversation let go is fetched again when it opens.
    assert!(fetches(&reduce(&mut s, Input::Open(cid("C0"))), "C0"));
    assert_eq!(s.windows.len(), MAX_HELD_WINDOWS);
}

#[test]
fn reopening_keeps_a_conversation_recent() {
    let mut s = state(MAX_HELD_WINDOWS * 2);
    reduce(&mut s, Input::Open(cid("C0")));
    for i in 1..MAX_HELD_WINDOWS * 2 {
        reduce(&mut s, Input::Open(cid(&format!("C{i}"))));
        reduce(&mut s, Input::Open(cid("C0")));
    }
    assert!(s.windows.contains_key(&cid("C0")));
    assert!(s.windows.len() <= MAX_HELD_WINDOWS);
}

#[test]
fn a_popped_out_conversation_stays_held_until_closed() {
    let n = MAX_HELD_WINDOWS * 2;
    let mut s = state(n + 1);
    reduce(&mut s, Input::OpenUnfocused(cid("C0")));
    for i in 1..=n {
        reduce(&mut s, Input::Open(cid(&format!("C{i}"))));
    }
    assert!(s.windows.contains_key(&cid("C0")));
    reduce(&mut s, Input::CloseUnfocused(cid("C0")));
    reduce(&mut s, Input::Open(cid("C1")));
    assert!(!s.windows.contains_key(&cid("C0")));
    assert!(s.windows.len() <= MAX_HELD_WINDOWS);
}
