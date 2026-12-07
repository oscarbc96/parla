//! A join that outlives its first key package, a rejoin that goes wrong, and the retries a
//! person asks for: every path ends in a coherent phase, a clear effect and no stale keys.

use native_call_member::{
    CommitsAfter, Config, Effect, Failure, Input, JOIN_RESEND, JOIN_TIMEOUT, MemberState, Phase,
    RequestFailure, step,
};
use parla_call_crypto::DeviceKey;
use serde_json::json;

use crate::support::*;

fn pair() -> Hub {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    hub
}

/// Bob has a Welcome for his first key package while a second is out: the committer then
/// adds the second one too and replaces Bob's leaf, which must not remove him.
fn welcome_for_the_first_of_two(hub: &mut Hub) {
    hub.release(&[0]);
    hub.advance(secs(5));
}

#[test]
fn a_welcome_slower_than_the_resend_does_not_remove_the_joiner_when_the_resent_package_is_added() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.advance(JOIN_RESEND + secs(1));
    assert_eq!(hub.members[1].sent_key_packages.len(), 2, "sent again");
    welcome_for_the_first_of_two(&mut hub);
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert!(hub.members[1].failed.is_empty());
    assert_eq!(hub.assert_keys_match(), 2);
    assert_eq!(hub.assert_one_epoch(), hub.epoch);
    let bobs = hub.members[0]
        .state
        .leaves()
        .iter()
        .filter(|l| l.identity.to_string() == "u_bob/de_b")
        .count();
    assert_eq!(bobs, 1, "one leaf for Bob");
}

#[test]
fn a_socket_reconnect_during_the_join_does_not_remove_the_joiner_either() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.resync(1);
    assert_eq!(hub.members[1].sent_key_packages.len(), 2);
    welcome_for_the_first_of_two(&mut hub);
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert!(hub.members[1].failed.is_empty());
    assert_eq!(hub.assert_keys_match(), 2);
    assert_eq!(hub.assert_one_epoch(), hub.epoch);
}

#[test]
fn unused_key_packages_are_dropped_once_they_can_no_longer_be_used() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.resync(1);
    // Alice never hears of the second package: nothing will ever use it.
    hub.members[0].silent = true;
    hub.release(&[0]);
    hub.members[0].silent = false;
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.members[1].state.joins_len(), 1, "kept for a moment");
    hub.advance(secs(61));
    assert_eq!(hub.members[1].state.joins_len(), 0, "then dropped");
}

#[test]
fn a_removal_with_a_key_package_out_waits_for_its_welcome_then_ends_removed() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.resync(1);
    hub.release(&[0]);
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.members[1].state.joins_len(), 1);
    // Bob leaves the roster for good: Alice removes him and no Welcome follows.
    hub.deliver_to_removed = true;
    hub.roster.remove(1);
    hub.push_roster();
    hub.settle();
    hub.advance(secs(2));
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    assert!(!hub.members[1].removed, "not yet: a Welcome may still come");
    assert_eq!(hub.members[1].keys.epoch(), None, "no keys meanwhile");
    let sent = hub.members[1].sent_key_packages.len();
    hub.advance(JOIN_TIMEOUT + secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Removed);
    assert!(hub.members[1].removed);
    assert!(hub.members[1].failed.is_empty());
    assert_eq!(
        hub.members[1].sent_key_packages.len(),
        sent,
        "no new key package"
    );
}

#[test]
fn the_frame_keys_are_cleared_on_rejoining_and_on_failed() {
    // Rejoining: the commits are gone, the device joins again and holds no keys meanwhile.
    let mut hub = pair();
    assert_eq!(hub.members[1].keys.epoch(), Some(1));
    hub.hold = true;
    hub.send(1, Input::Commits(CommitsAfter::Gone));
    assert_eq!(hub.members[1].rejoining, 1);
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    assert_eq!(hub.members[1].keys.epoch(), None);
    // And a new epoch's keys install again afterwards.
    hub.release(&[0]);
    hub.advance(secs(2));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
    // Failed: the server refuses the committer's commit for good.
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    assert_eq!(hub.members[0].keys.epoch(), Some(0));
    hub.commit_faults.push_back(status(413));
    hub.join("u_bob", "de_b");
    hub.advance(secs(5));
    assert_eq!(hub.members[0].state.phase(), Phase::Failed);
    assert_eq!(hub.members[0].keys.epoch(), None);
}

#[test]
fn leaving_clears_the_keys_once() {
    let mut hub = pair();
    let now = hub.now();
    let fx = step(&mut hub.members[1].state, now, Input::Leave);
    assert!(fx.iter().any(|e| matches!(e, Effect::ClearKeys)));
    let now = hub.now();
    let fx = step(&mut hub.members[1].state, now, Input::Leave);
    assert!(!fx.iter().any(|e| matches!(e, Effect::ClearKeys)), "once");
}

/// A device with no group yet, driven by hand.
fn solo(claim: bool) -> MemberState {
    MemberState::new(Config {
        device: DeviceKey::generate().unwrap(),
        user_id: "u_solo".into(),
        device_id: "de_s".into(),
        context: context(),
        group_id: vec![3; 16],
        claim_group: claim,
        rekey_every: None,
        webinar: false,
    })
    .unwrap()
}

fn sends(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::SendKeyPackage(_)))
        .count()
}

#[test]
fn retry_after_a_claim_timeout_claims_again() {
    let mut hub = Hub::new();
    for _ in 0..10 {
        hub.claim_faults.push_back(status(503));
    }
    hub.join("u_alice", "de_a");
    hub.advance(JOIN_TIMEOUT + secs(5));
    assert_eq!(hub.members[0].state.phase(), Phase::Failed);
    hub.claim_faults.clear();
    hub.retry(0);
    hub.advance(secs(2));
    assert_eq!(hub.members[0].state.phase(), Phase::Active);
    assert_eq!(hub.members[0].state.epoch(), Some(0));
    assert!(
        hub.members[0].sent_key_packages.is_empty(),
        "it claimed, it did not join"
    );
}

#[test]
fn retry_with_no_key_package_budget_says_when_it_can_try_and_a_live_join_is_left_alone() {
    let mut s = solo(false);
    let t0 = secs(100);
    assert_eq!(sends(&step(&mut s, t0, Input::Begin)), 1);
    // The burst of five is spent by four more.
    for _ in 0..4 {
        assert_eq!(sends(&step(&mut s, t0, Input::Retry)), 1);
    }
    assert_eq!(s.joins_len(), 4, "the newest four are kept");
    // A Retry or a Resync now must not kill the join that is waiting.
    for input in [Input::Retry, Input::Resync] {
        let fx = step(&mut s, t0, input);
        assert_eq!(sends(&fx), 0);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Failed(_))), "{fx:?}");
        assert_eq!(s.phase(), Phase::Joining);
        assert_eq!(s.joins_len(), 4);
    }
    // The join fails for good; Retry has to say when the budget allows another.
    let fx = step(
        &mut s,
        t0,
        Input::KeyPackageFailed(RequestFailure::Permanent),
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Failed(Failure::Rejected)))
    );
    let fx = step(&mut s, t0 + secs(3), Input::Retry);
    let retry_at = fx.iter().find_map(|e| match e {
        Effect::Failed(Failure::TooManyRejoins { retry_at }) => Some(*retry_at),
        _ => None,
    });
    assert_eq!(retry_at, Some(t0 + secs(12)), "{fx:?}");
    assert_eq!(s.phase(), Phase::Failed);
    let fx = step(&mut s, t0 + secs(12), Input::Retry);
    assert_eq!(sends(&fx), 1);
    assert_eq!(s.phase(), Phase::Joining);
}

fn moved_to(hub: &mut Hub, epoch: u64) {
    hub.commit_faults.push_back(Fault::Status(
        409,
        error_body("conflict", json!({ "epoch": epoch })),
    ));
}

#[test]
fn a_moved_answer_followed_by_an_empty_page_rejoins() {
    let mut hub = pair();
    // The server says the group is ahead, and has no commit to show for it.
    let ahead = hub.epoch + 3;
    moved_to(&mut hub, ahead);
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    assert_eq!(hub.members[0].rejoining, 1);
    assert_eq!(hub.members[0].state.phase(), Phase::Joining);
    assert!(
        hub.members[0].fetches.len() <= 2,
        "{:?}",
        hub.members[0].fetches
    );
}

#[test]
fn an_empty_page_asked_before_a_moved_answer_does_not_make_the_device_rejoin() {
    let mut hub = pair();
    hub.hold = true;
    hub.join("u_carol", "de_c");
    // Alice commits at 200 ms; Bob's failover turn is 3 s later.
    hub.advance(secs(1));
    hub.advance(secs(3));
    assert_eq!(hub.held_by(), vec![0, 1]);
    // Alice asks for the commits (an empty page, nothing is accepted yet) and then her
    // post meets `409`: the server took Bob's commit. The answers arrive in the other order.
    hub.hold_answers = true;
    hub.resync(0);
    hub.members[0].silent = true;
    hub.release(&[1, 0]);
    hub.members[0].silent = false;
    hub.release_answers_reversed();
    hub.advance(secs(3));
    assert_eq!(hub.members[0].rejoining, 0, "Alice did not join again");
    assert_eq!(hub.members[0].state.phase(), Phase::Active);
    assert_eq!(hub.assert_one_epoch(), hub.epoch);
    assert_eq!(hub.assert_keys_match(), 3);
}

fn old_page(n: usize) -> Fault {
    let commits: Vec<_> = (0..n)
        .map(|_| json!({ "epoch": 0, "commit": native_call_member::wire::b64(&[1, 2, 3]) }))
        .collect();
    Fault::Status(
        200,
        serde_json::to_vec(&json!({ "commits": commits })).unwrap(),
    )
}

#[test]
fn pages_of_old_commits_while_the_server_is_ahead_back_off_then_rejoin() {
    let mut hub = pair();
    let ahead = hub.epoch + 3;
    moved_to(&mut hub, ahead);
    for _ in 0..200 {
        hub.fetch_faults.push_back(old_page(2));
    }
    hub.join("u_carol", "de_c");
    hub.advance(secs(120));
    assert_eq!(
        hub.members[0].rejoining, 1,
        "after a few pages, it joins again"
    );
    assert!(
        hub.members[0].fetches.len() <= 6,
        "bounded: {:?}",
        hub.members[0].fetches
    );
    assert!(hub.members[0].fetches.len() >= 2);
}

#[test]
fn a_leftover_join_expires_on_its_own_birth_under_repeated_forced_rejoins() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.resync(1);
    hub.members[0].silent = true;
    hub.release(&[0]);
    hub.members[0].silent = false;
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    let oldest = hub.members[1].state.join_births();
    assert_eq!(oldest.len(), 1);
    let born = oldest[0];
    // A hostile committer forces a rejoin every 13 s; each sends a new key package.
    for _ in 0..6 {
        hub.advance(secs(13));
        if hub.members[1].state.phase() == Phase::Active {
            hub.send(1, Input::Commits(CommitsAfter::Gone));
        } else {
            hub.resync(1);
        }
    }
    assert!(hub.now() > born + secs(60));
    let births = hub.members[1].state.join_births();
    assert!(!births.is_empty());
    assert!(
        births.iter().all(|b| *b > born),
        "the old join is gone: {births:?} vs {born:?}"
    );
}

#[test]
fn a_stray_key_package_failure_during_a_removal_wait_changes_nothing() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.resync(1);
    hub.release(&[0]);
    hub.advance(secs(1));
    hub.deliver_to_removed = true;
    hub.roster.remove(1);
    hub.push_roster();
    hub.settle();
    hub.advance(secs(2));
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    let sent = hub.members[1].sent_key_packages.len();
    let now = hub.now();
    let fx = step(
        &mut hub.members[1].state,
        now,
        Input::KeyPackageFailed(RequestFailure::Transient),
    );
    assert_eq!(sends(&fx), 0);
    let fx = step(
        &mut hub.members[1].state,
        now + secs(60),
        Input::KeyPackageFailed(RequestFailure::Permanent),
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Failed(Failure::Rejected)))
    );
    hub.advance(JOIN_TIMEOUT + secs(1));
    assert_eq!(hub.members[1].sent_key_packages.len(), sent);
    assert_eq!(hub.members[1].state.phase(), Phase::Removed);
}
