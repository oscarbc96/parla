use std::sync::Arc;

use domain::test_support::{cid, conv, member, mid, uid};
use domain::{Bootstrap, Effect, Input, ProviderCall, WorkspaceState, reduce};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("C1", "ops"), conv("C2", "dev")],
            members: vec![member("U1", "Ana")],
        }),
    );
    s
}

fn forward(note: &str, to: &str) -> Input {
    Input::Forward {
        message: mid("C1", "1.000000"),
        to: cid(to),
        note: Arc::from(note),
    }
}

#[test]
fn forward_is_only_requested_when_the_provider_has_it() {
    let mut s = state();
    let fx = reduce(&mut s, forward("fyi", "C2"));
    assert!(fx.iter().all(|e| !matches!(e, Effect::Call(_))));
    s.caps.forward = true;
    let fx = reduce(&mut s, forward("fyi", "C2"));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Call(ProviderCall::Forward { to, note, .. }) if *to == cid("C2") && &**note == "fyi"
    )));
}

#[test]
fn forward_trims_the_note_and_allows_the_same_conversation() {
    let mut s = state();
    s.caps.forward = true;
    for (raw, want) in [("  look  ", "look"), ("   ", "")] {
        let fx = reduce(&mut s, forward(raw, "C1"));
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::Call(ProviderCall::Forward { to, note, .. }) if *to == cid("C1") && &**note == want
        )));
    }
}
