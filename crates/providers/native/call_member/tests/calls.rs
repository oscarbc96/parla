//! Two members and a guest through a call on the host: join, commit, rekey on a change of
//! the roster, leave (design doc sections 5.3 to 5.5 and 7.2). The hub in `support` plays
//! the server; the members are `native_call_member` engines, the guest is `native_call_guest`.

use native_call_member::{Failure, Phase};
use parla_call_crypto::{CallGroup, DeviceKey, Identity, PendingJoin};

use crate::support::*;

/// Alice creates the group, Bob joins with a key package and a Welcome.
fn two_members() -> Hub {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    assert_eq!(hub.members[0].state.phase(), Phase::Active);
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    hub
}

#[test]
fn the_first_member_creates_the_group_and_gets_its_keys() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    let alice = &hub.members[0];
    assert_eq!(alice.state.phase(), Phase::Active);
    assert_eq!(alice.state.epoch(), Some(0));
    assert_eq!(alice.key_epochs, vec![0]);
}

#[test]
fn a_second_member_joins_after_the_batch_wait_and_both_hold_matching_keys() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    // The committer waits 200 ms after the first key package, to batch joins.
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    assert!(hub.posted.is_empty());
    hub.advance(secs(1));
    assert_eq!(hub.posted.len(), 1, "one commit");
    assert_eq!(hub.posted[0].0, 0, "alice is the committer");
    assert_eq!(hub.posted[0].1.welcome_to, vec!["de_b".to_string()]);
    assert_eq!(hub.assert_one_epoch(), 1);
    assert_eq!(hub.assert_keys_match(), 2);
    assert_eq!(hub.members[0].key_epochs, vec![0, 1]);
    assert_eq!(hub.members[1].key_epochs, vec![1]);
}

#[test]
fn two_members_and_a_guest_agree_on_every_epoch() {
    let mut hub = two_members();
    hub.join_guest("cg_kit");
    hub.advance(secs(1));
    assert_eq!(hub.assert_one_epoch(), 2);
    assert_eq!(hub.assert_keys_match(), 3);
    let guest = hub.guest.as_ref().unwrap();
    assert!(guest.secured);
    // The guest never commits: every commit came from a member.
    assert!(hub.posted.iter().all(|(i, _)| *i < 2));
}

#[test]
fn a_batch_of_joins_is_one_commit() {
    let mut hub = two_members();
    let before = hub.posted.len();
    hub.join("u_carol", "de_c");
    hub.join("u_dave", "de_d");
    hub.advance(secs(1));
    assert_eq!(hub.posted.len(), before + 1);
    assert_eq!(hub.assert_keys_match(), 4);
}

#[test]
fn a_guest_leaving_is_removed_at_once_and_the_epoch_changes() {
    let mut hub = two_members();
    hub.join_guest("cg_kit");
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    let g = hub.guest.as_ref().unwrap().keys.clone();
    hub.guest_leaves();
    // A removal is not batched: it is posted in the same instant.
    let after = hub.assert_one_epoch();
    assert_eq!(after, epoch + 1);
    assert_eq!(hub.assert_keys_match(), 2);
    // The guest keeps the old epoch only: it cannot open the next one.
    let (alice, bob) = (&hub.members[0], &hub.members[1]);
    assert!(opens(&alice.keys, b"u_alice", &g, 5).is_err());
    assert!(opens(&bob.keys, b"u_bob", &g, 5).is_err());
}

#[test]
fn a_member_leaving_rekeys_and_the_removed_one_cannot_derive_the_next_key() {
    let mut hub = two_members();
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    assert_eq!(hub.assert_keys_match(), 3);
    hub.leave(2);
    // Carol's device left; the committer removes her leaf at once.
    let next = hub.assert_one_epoch();
    assert_eq!(next, epoch + 1);
    assert_eq!(hub.assert_keys_match(), 2);
    assert_eq!(hub.members[2].state.phase(), Phase::Left);
    assert_eq!(hub.members[2].key_epochs.last(), Some(&epoch));
    // A further change: Carol is gone and gets no keys.
    hub.join("u_dave", "de_d");
    hub.advance(secs(1));
    assert!(hub.assert_one_epoch() > next);
    assert_eq!(hub.assert_keys_match(), 3);
    let carol = &hub.members[2];
    assert_eq!(
        carol.key_epochs.last(),
        Some(&epoch),
        "no key after she left"
    );
    let alice = &hub.members[0];
    assert!(opens(&alice.keys, b"u_alice", &carol.keys, 9).is_err());
}

#[test]
fn a_member_removed_by_the_others_ends_with_no_keys_for_the_next_epoch() {
    let mut hub = two_members();
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    hub.deliver_to_removed = true;
    // Carol falls off the roster while her device stays connected (a moderator removed
    // her); a dishonest server goes on sending her commits.
    hub.roster.retain(|r| r.device != "de_c");
    hub.push_roster();
    hub.settle();
    assert!(hub.members[2].removed, "carol learns she was removed");
    assert_eq!(hub.members[2].state.phase(), Phase::Removed);
    let last = *hub.members[2].key_epochs.last().unwrap();
    hub.join("u_dave", "de_d");
    hub.advance(secs(1));
    let now = hub.assert_one_epoch();
    assert!(now > last);
    assert_eq!(hub.members[2].key_epochs.last(), Some(&last));
    assert!(opens(&hub.members[0].keys, b"u_alice", &hub.members[2].keys, 3).is_err());
}

#[test]
fn the_committer_leaving_is_removed_by_the_next_device_at_once() {
    let mut hub = two_members();
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    hub.leave(0);
    assert_eq!(hub.posted.last().unwrap().0, 1, "bob commits the removal");
    assert_eq!(hub.assert_one_epoch(), epoch + 1);
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn the_next_device_in_order_commits_when_the_committer_is_silent() {
    let mut hub = two_members();
    // Alice (the committer) goes quiet; Carol joins.
    hub.members[0].silent = true;
    hub.join("u_carol", "de_c");
    hub.advance(secs(2));
    assert!(
        hub.posted.len() == 1,
        "nobody committed in the first two seconds"
    );
    // Alice stays on the roster, so Bob (next in leaf order) commits after the failover.
    hub.advance(secs(2));
    assert_eq!(hub.posted.len(), 2);
    assert_eq!(hub.posted[1].0, 1, "bob committed");
    assert_eq!(hub.members[2].state.phase(), Phase::Active);
    assert_eq!(hub.members[1].state.epoch(), hub.members[2].state.epoch());
}

#[test]
fn a_commit_that_loses_the_race_is_dropped_and_the_winner_applied() {
    let mut hub = two_members();
    hub.members[1].state.phase();
    hub.hold = true;
    hub.join("u_carol", "de_c");
    // Alice commits at 200 ms; her post is held. Bob's failover turn is 3 s later.
    hub.advance(secs(1));
    assert_eq!(hub.held_by(), vec![0]);
    hub.advance(secs(3));
    assert_eq!(
        hub.held_by(),
        vec![0, 1],
        "bob posts the same epoch when his turn comes"
    );
    // The server takes Bob's first; Alice's answer is `Moved`.
    hub.release(&[1, 0]);
    hub.advance(secs(1));
    assert_eq!(hub.assert_one_epoch(), 2, "one epoch won, no fork");
    assert_eq!(hub.assert_keys_match(), 3);
}

#[test]
fn a_member_that_missed_commits_catches_up_when_the_connection_returns() {
    let mut hub = two_members();
    hub.members[1].silent = true;
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    assert_eq!(hub.members[0].state.epoch(), Some(2));
    assert_eq!(hub.members[1].state.epoch(), Some(1));
    hub.members[1].silent = false;
    hub.resync(1);
    assert_eq!(hub.assert_one_epoch(), 2);
    assert_eq!(hub.assert_keys_match(), 3);
}

#[test]
fn a_commit_far_ahead_is_fetched_not_guessed() {
    let mut hub = two_members();
    hub.members[1].silent = true;
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    hub.join("u_dave", "de_d");
    hub.advance(secs(1));
    hub.members[1].silent = false;
    // Bob sees the latest commit only, made two epochs after his own.
    let last = hub.history.last().unwrap().clone();
    hub.deliver(1, last.0, last.1);
    assert_eq!(hub.assert_one_epoch(), 3);
    assert_eq!(hub.assert_keys_match(), 4);
}

#[test]
fn a_member_whose_commits_are_gone_joins_again_and_replaces_its_old_leaf() {
    let mut hub = two_members();
    hub.retain = 0;
    hub.members[1].silent = true;
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    hub.members[1].silent = false;
    hub.resync(1);
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    let epoch = hub.assert_one_epoch();
    assert!(epoch >= 3);
    assert_eq!(hub.assert_keys_match(), 3);
    // Bob has one leaf, not two.
    let leaves = hub.members[0].state.leaves();
    assert_eq!(
        leaves
            .iter()
            .filter(|l| l.identity.to_string() == "u_bob/de_b")
            .count(),
        1
    );
}

#[test]
fn a_key_package_whose_key_is_not_the_rosters_is_never_added() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    // Mallory's device is on the roster with one key and sends a package signed with another.
    let registered = DeviceKey::generate().unwrap();
    let forged = DeviceKey::generate().unwrap();
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_mal".into(),
        device: "de_m".into(),
        identity_key: Some(registered.public_key().to_vec()),
    });
    hub.push_roster();
    let (_pending, kp) =
        PendingJoin::new(&forged, Identity::member("u_mal", "de_m").unwrap()).unwrap();
    hub.deliver_key_package(0, "u_mal", "de_m", kp, None);
    hub.advance(secs(10));
    assert!(hub.posted.is_empty());
    assert_eq!(hub.members[0].state.epoch(), Some(0));
}

#[test]
fn an_unknown_device_is_reported_and_removed_after_five_seconds() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    // A device on the roster joins; it then adds a leaf nobody has a roster entry for.
    let key = DeviceKey::generate().unwrap();
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_bob".into(),
        device: "de_b".into(),
        identity_key: Some(key.public_key().to_vec()),
    });
    hub.push_roster();
    hub.settle();
    let (pending, kp) = PendingJoin::new(&key, Identity::member("u_bob", "de_b").unwrap()).unwrap();
    hub.deliver_key_package(0, "u_bob", "de_b", kp, None);
    hub.advance(secs(1));
    let welcome = hub.posted[0].1.welcome.clone().unwrap();
    let mut bob = pending.join(&welcome, &GROUP, &context()).unwrap();
    // Bob (on the roster) commits the add of a stranger: the server does not stop him.
    let stranger = DeviceKey::generate().unwrap();
    let (_p, skp) =
        PendingJoin::new(&stranger, Identity::member("u_eve", "de_e").unwrap()).unwrap();
    let c = bob.commit_add(&[skp]).unwrap();
    bob.confirm_commit().unwrap();
    hub.accept_foreign(c.commit, c.epoch);
    assert_eq!(hub.members[0].unknown.len(), 1, "reported at once");
    assert_eq!(hub.members[0].unknown[0].identity.to_string(), "u_eve/de_e");
    let epoch = hub.members[0].state.epoch().unwrap();
    hub.advance(secs(4));
    assert_eq!(hub.members[0].state.epoch(), Some(epoch), "not yet");
    hub.advance(secs(2));
    assert_eq!(
        hub.members[0].state.epoch(),
        Some(epoch + 1),
        "removed after the grace"
    );
    assert!(hub.members[0].unknown.is_empty());
    let _ = CallGroup::validate_key_package;
}

#[test]
fn the_committer_rekeys_its_own_leaf_every_hour() {
    let mut hub = two_members();
    let epoch = hub.assert_one_epoch();
    hub.advance(secs(3599));
    assert_eq!(hub.assert_one_epoch(), epoch);
    hub.advance(secs(2));
    assert!(hub.assert_one_epoch() > epoch);
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn a_refused_welcome_fails_and_retry_asks_again() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    // A Welcome of another call: the engine refuses it and says so.
    hub.deliver_welcome(1, 0, vec![1, 2, 3]);
    assert_eq!(hub.members[1].failed, vec![Failure::WelcomeRefused]);
    assert_eq!(hub.members[1].state.phase(), Phase::Failed);
    hub.retry(1);
    hub.advance(secs(1));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn nothing_is_asked_while_the_engine_idles() {
    let mut hub = two_members();
    let posted = hub.posted.len();
    hub.advance(secs(600));
    assert_eq!(hub.posted.len(), posted);
    // Only the hourly re-key is armed: the one deadline, no polling.
    let next = hub.members.iter().filter_map(|m| m.wake).min().unwrap();
    assert!(next >= hub.now() + secs(2900));
}
