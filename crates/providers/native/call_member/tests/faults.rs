//! The server failing, answering late or refusing: every request has an exit and no retry
//! loop runs forever (design doc section 6, the guest's own deadline is 30 s).

use native_call_member::{
    CommitsAfter, Failure, Input, JOIN_TIMEOUT, MAX_BUFFERED, MAX_PENDING, Phase,
};

use parla_call_crypto::{DeviceKey, Identity, PendingJoin};

use crate::support::*;

fn pair() -> Hub {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    hub
}

#[test]
fn a_commit_that_fails_for_now_is_tried_again_with_a_growing_wait() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    for _ in 0..2 {
        hub.commit_faults.push_back(status(503));
    }
    hub.join("u_bob", "de_b");
    hub.advance(std::time::Duration::from_millis(9500));
    assert_eq!(hub.commit_statuses, vec![503, 503, 204]);
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    let times: Vec<_> = hub.post_times.clone();
    let gaps: Vec<_> = times.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps[1] > gaps[0], "gaps grow: {gaps:?}");
}

#[test]
fn a_rate_limited_commit_waits_for_the_retry_after() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.commit_faults.push_back(rate_limited(8));
    hub.join("u_bob", "de_b");
    hub.advance(secs(5));
    assert_eq!(hub.commit_statuses, vec![429], "nothing before the 8 s");
    hub.advance(secs(5));
    assert_eq!(hub.commit_statuses, vec![429, 204]);
}

#[test]
fn a_refused_commit_ends_in_failed_and_is_not_posted_again() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.commit_faults.push_back(status(413));
    hub.join("u_bob", "de_b");
    hub.advance(secs(300));
    assert_eq!(hub.commit_statuses, vec![413]);
    assert_eq!(hub.members[0].failed, vec![Failure::Rejected]);
    assert_eq!(hub.members[0].state.phase(), Phase::Failed);
    assert_eq!(hub.members[0].wake, None, "no timer is left running");
}

#[test]
fn a_commit_whose_answer_was_lost_is_not_applied_twice() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.commit_faults.push_back(Fault::LostAnswer);
    hub.join("u_bob", "de_b");
    hub.advance(secs(60));
    // The server took the commit; the retry meets 409, and the staged commit comes back
    // from the fetch as the engine's own: it is merged once, not applied as a stranger's.
    assert_eq!(hub.assert_keys_match(), 2);
    assert_eq!(hub.assert_one_epoch(), hub.epoch);
    assert_eq!(hub.members[0].state.phase(), Phase::Active);
}

#[test]
fn a_fetch_that_fails_is_retried_with_a_cap_and_a_refused_fetch_fails() {
    let mut hub = pair();
    for _ in 0..4 {
        hub.fetch_faults.push_back(status(503));
    }
    hub.resync(1);
    hub.advance(secs(600));
    assert!(
        hub.members[1].fetches.len() <= 8,
        "bounded: {:?}",
        hub.members[1].fetches
    );
    hub.fetch_faults.push_back(status(403));
    hub.resync(0);
    hub.advance(secs(600));
    assert_eq!(hub.members[0].failed.last(), Some(&Failure::Rejected));
}

#[test]
fn a_moved_answer_followed_by_an_empty_page_does_not_spin() {
    let mut hub = pair();
    // The server's `409` says the group is three epochs ahead and the page that follows has
    // nothing: one rejoin, not a fetch loop.
    let ahead = hub.epoch + 3;
    hub.commit_faults.push_back(Fault::Status(
        409,
        error_body("conflict", serde_json::json!({ "epoch": ahead })),
    ));
    hub.join("u_carol", "de_c");
    hub.advance(secs(120));
    assert!(hub.commit_statuses.contains(&409), "Moved was sent");
    assert_eq!(hub.members[0].rejoining, 1);
    assert!(
        hub.members[0].fetches.len() < 12,
        "{:?}",
        hub.members[0].fetches
    );
}

#[test]
fn rejoining_too_often_stops_with_one_failure_and_a_coherent_phase() {
    let mut hub = pair();
    // The server keeps answering "gone": every device that asks is told to join again.
    for _ in 0..12 {
        hub.send(1, Input::Commits(CommitsAfter::Gone));
        hub.advance(secs(1));
    }
    let n = hub.members[1]
        .failed
        .iter()
        .filter(|f| matches!(f, Failure::TooManyRejoins { .. }))
        .count();
    assert_eq!(n, 1, "said once: {:?}", hub.members[1].failed);
    // A later gap does not say it again, and the phase is one a Retry can leave.
    hub.send(1, Input::Commits(CommitsAfter::Gone));
    hub.send(1, Input::Resync);
    let n = hub.members[1]
        .failed
        .iter()
        .filter(|f| matches!(f, Failure::TooManyRejoins { .. }))
        .count();
    assert_eq!(n, 1);
    assert_ne!(hub.members[1].state.phase(), Phase::Idle);
}

#[test]
fn a_join_with_no_welcome_gives_up_after_the_deadline_and_retry_starts_again() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    let sent = hub.members[1].sent_key_packages.len();
    hub.advance(JOIN_TIMEOUT + secs(5));
    assert_eq!(hub.members[1].failed, vec![Failure::JoinTimedOut]);
    assert_eq!(hub.members[1].state.phase(), Phase::Failed);
    assert!(
        hub.members[1].sent_key_packages.len() <= sent + 4,
        "resends are bounded"
    );
    assert_eq!(hub.members[1].wake, None);
    hub.hold = false;
    hub.retry(1);
    hub.release(&[0]);
    hub.advance(secs(2));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
}

#[test]
fn a_key_package_that_fails_to_post_is_sent_again_then_given_up() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.key_package_faults.push_back(status(503));
    hub.join("u_bob", "de_b");
    hub.advance(secs(20));
    assert_eq!(hub.members[1].sent_key_packages.len(), 2, "sent again once");
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.key_package_faults.push_back(status(403));
    hub.join("u_bob", "de_b");
    assert_eq!(hub.members[1].failed, vec![Failure::Rejected]);
}

#[test]
fn a_claim_that_fails_is_not_waited_for_forever() {
    let mut hub = Hub::new();
    for _ in 0..10 {
        hub.claim_faults.push_back(status(503));
    }
    hub.join("u_alice", "de_a");
    hub.advance(JOIN_TIMEOUT + secs(5));
    assert_eq!(hub.members[0].failed.last(), Some(&Failure::JoinTimedOut));
    assert_eq!(hub.members[0].state.phase(), Phase::Failed);
}

#[test]
fn key_packages_that_arrive_while_claiming_are_kept() {
    let mut hub = Hub::new();
    hub.hold_answers = true;
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    assert_eq!(hub.members[0].state.phase(), Phase::Claiming);
    hub.release_answers();
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn a_gap_seen_while_fetching_is_fetched_after() {
    let mut hub = pair();
    hub.hold_answers = true;
    hub.resync(1);
    // While the fetch is out, a commit far ahead arrives.
    let epoch = hub.epoch + 3;
    hub.deliver(1, epoch, vec![0; 40]);
    hub.release_answers();
    hub.advance(secs(5));
    assert!(
        hub.members[1].fetches.len() >= 2,
        "{:?}",
        hub.members[1].fetches
    );
}

#[test]
fn the_waiting_queues_are_bounded() {
    let mut hub = pair();
    // Many valid key packages for devices that are not on the roster: kept up to a limit.
    for n in 0..(MAX_PENDING + 20) {
        let user = format!("u_{n}");
        let key = DeviceKey::generate().unwrap();
        let device = format!("de_{n}");
        let (_p, kp) = PendingJoin::new(&key, Identity::member(&user, &device).unwrap()).unwrap();
        hub.deliver_key_package(0, &user, &device, kp, None);
    }
    assert_eq!(hub.members[0].state.pending_len(), MAX_PENDING);
    // Commits ahead of a Welcome are buffered, up to a limit.
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    for n in 0..(MAX_BUFFERED + 10) as u64 {
        hub.deliver(1, 1 + n, vec![0; 40]);
    }
    assert_eq!(hub.members[1].state.buffered_len(), MAX_BUFFERED);
}

#[test]
fn a_clock_that_goes_back_does_not_break_the_engine() {
    let mut hub = pair();
    hub.clock.set(hub.clock.get().saturating_sub(secs(50)));
    hub.send(0, Input::Wake);
    hub.send(1, Input::Resync);
    hub.advance(secs(10));
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn a_rekey_that_loses_the_race_is_tried_again_not_skipped_for_an_hour() {
    let mut hub = pair();
    // The committer's hourly re-key meets a moved epoch.
    let epoch = hub.epoch;
    hub.commit_faults.push_back(Fault::Status(
        409,
        error_body("conflict", serde_json::json!({ "epoch": epoch })),
    ));
    hub.advance(secs(3600));
    hub.advance(secs(30));
    let epoch = hub.assert_one_epoch();
    assert!(epoch >= 2, "the re-key committed in the end: epoch {epoch}");
}

#[test]
fn a_removed_member_can_retry_and_a_changed_roster_key_is_reported() {
    let mut hub = pair();
    hub.deliver_to_removed = true;
    let entry = hub.roster.remove(1);
    hub.push_roster();
    hub.settle();
    hub.advance(secs(2));
    assert!(hub.members[1].removed);
    assert_eq!(hub.members[1].state.phase(), Phase::Removed);
    hub.roster.push(entry);
    hub.push_roster();
    hub.settle();
    hub.retry(1);
    hub.advance(secs(2));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
    // Bob registers another key: his old leaf goes and Alice says so.
    let new_key = parla_call_crypto::DeviceKey::generate().unwrap();
    hub.roster[1].identity_key = Some(new_key.public_key().to_vec());
    hub.push_roster();
    hub.settle();
    hub.advance(secs(1));
    assert_eq!(
        hub.members[0].key_changed,
        vec![("u_bob".to_string(), "de_b".to_string())]
    );
}

#[test]
fn a_key_package_that_beats_the_roster_waits_for_it() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.roster_late = true;
    hub.join("u_bob", "de_b");
    hub.advance(secs(2));
    assert_eq!(
        hub.members[0].state.members(),
        1,
        "not on Alice's roster yet"
    );
    assert_eq!(hub.members[0].state.pending_len(), 1);
    hub.deliver_rosters();
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
}
