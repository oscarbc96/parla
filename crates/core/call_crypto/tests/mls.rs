//! The MLS wrapper (design doc section 5): a group of member devices adding and removing
//! a device, with every member's exporter key agreeing, plus the committer choice of 5.3
//! and the roster check of 7.2.

use std::time::Duration;

use call_crypto::{
    CallContext, CallGroup, DeviceKey, Identity, KeyStore, MediaKind, OpenError, PendingJoin,
    RosterEntry, Stream, committer, safety_code,
};

fn ctx() -> CallContext {
    CallContext {
        org_id: "O1".into(),
        call_id: "C1".into(),
        server_url: "https://chat.example.org".into(),
    }
}

const GROUP_ID: [u8; 16] = *b"0123456789abcdef";

fn member(user: &str, device: &str) -> Identity {
    Identity::member(user, device).unwrap()
}

/// A device that has sent its key package and waits for a Welcome.
fn pending(identity: Identity) -> (PendingJoin, Vec<u8>, DeviceKey) {
    let device = DeviceKey::generate().unwrap();
    let (join, key_package) = PendingJoin::new(&device, identity).unwrap();
    (join, key_package, device)
}

fn add(committer: &mut CallGroup, others: &mut [&mut CallGroup], kps: &[Vec<u8>]) -> Vec<u8> {
    let commit = committer.commit_add(kps).unwrap();
    assert_eq!(commit.epoch, committer.epoch(), "made in the current epoch");
    for other in others.iter_mut() {
        other.process_commit(&commit.commit).unwrap();
    }
    committer.confirm_commit().unwrap();
    commit.welcome.expect("a Welcome for the added devices")
}

fn assert_agree(groups: &[&CallGroup]) {
    let first = groups[0];
    for g in groups {
        assert_eq!(g.epoch(), first.epoch());
        assert_eq!(*g.base_key().unwrap(), *first.base_key().unwrap());
        assert_eq!(g.epoch_authenticator(), first.epoch_authenticator());
        assert_eq!(g.safety_code(), first.safety_code());
    }
}

#[test]
fn three_members_add_and_remove() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    assert_eq!(alice.epoch(), 0);
    assert_eq!(alice.group_id(), GROUP_ID);

    let (bob_join, bob_kp, _bob_device) = pending(member("UB", "D1"));
    let (identity, key) = CallGroup::validate_key_package(&bob_kp).unwrap();
    assert_eq!(identity, member("UB", "D1"));
    assert_eq!(key.len(), 32);
    let welcome = add(&mut alice, &mut [], &[bob_kp]);
    let mut bob = bob_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    assert_agree(&[&alice, &bob]);
    assert_eq!(bob.epoch(), 1);

    let (carol_join, carol_kp, _) = pending(member("UC", "D9"));
    let welcome = add(&mut alice, &mut [&mut bob], &[carol_kp]);
    let mut carol = carol_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    assert_agree(&[&alice, &bob, &carol]);
    let epoch2_key = alice.base_key().unwrap();

    let roster: Vec<Identity> = alice.roster().into_iter().map(|l| l.identity).collect();
    assert_eq!(
        roster,
        vec![member("UA", "D1"), member("UB", "D1"), member("UC", "D9")]
    );

    // Dan joins; then Bob leaves. Carol commits the removal (any member may).
    let (dan_join, dan_kp, _) = pending(member("UD", "D1"));
    let welcome = add(&mut alice, &mut [&mut bob, &mut carol], &[dan_kp]);
    let mut dan = dan_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    assert_agree(&[&alice, &bob, &carol, &dan]);
    assert_ne!(
        *alice.base_key().unwrap(),
        *epoch2_key,
        "a join is a new key"
    );
    let bob_last_key = bob.base_key().unwrap();

    let bob_leaf = bob.own_leaf();
    let removal = carol.commit_remove(&[bob_leaf]).unwrap();
    assert!(removal.welcome.is_none());
    alice.process_commit(&removal.commit).unwrap();
    dan.process_commit(&removal.commit).unwrap();
    let outcome = bob.process_commit(&removal.commit).unwrap();
    assert!(outcome.removed_self);
    carol.confirm_commit().unwrap();
    assert_agree(&[&alice, &carol, &dan]);
    assert_ne!(*alice.base_key().unwrap(), *bob_last_key);
    // The removed device cannot derive the new key or follow the group.
    assert!(!bob.is_active());
    assert!(bob.base_key().is_err());
    let update = alice.commit_update().unwrap();
    assert!(bob.process_commit(&update.commit).is_err());
    carol.process_commit(&update.commit).unwrap();
    dan.process_commit(&update.commit).unwrap();
    alice.confirm_commit().unwrap();
    assert_agree(&[&alice, &carol, &dan]);
}

#[test]
fn media_flows_between_members_and_not_to_a_removed_one() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let (bob_join, bob_kp, _) = pending(member("UB", "D1"));
    let (carol_join, carol_kp, _) = pending(member("UC", "D1"));
    let welcome = add(&mut alice, &mut [], &[bob_kp, carol_kp]);
    let mut bob = bob_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    let mut carol = carol_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();

    let mut bob_store = KeyStore::new();
    bob_store
        .install(bob.epoch_keys().unwrap(), Duration::ZERO)
        .unwrap();
    let mut carol_store = KeyStore::new();
    carol_store
        .install(carol.epoch_keys().unwrap(), Duration::ZERO)
        .unwrap();
    let mut alice_keys = alice.epoch_keys().unwrap();
    let mut sender = alice_keys.take_sender(Stream::Audio).unwrap();

    let fields = call_crypto::ClearFields {
        media_type: MediaKind::Audio,
        key_frame: false,
        timestamp: 0.0,
        duration: 20.0,
        sequence: 1,
        video_codec: 0,
        audio_format: "opus",
        audio_channels: 1,
        audio_frames: 960,
        user_id: b"UA",
        heartbeat: Default::default(),
    };
    let frame = sender.seal(&fields, b"hello").unwrap();
    assert_eq!(
        bob_store.open(&fields, &frame, Duration::ZERO).unwrap(),
        b"hello"
    );
    assert_eq!(
        carol_store.open(&fields, &frame, Duration::ZERO).unwrap(),
        b"hello"
    );

    // Alice removes Carol; Bob moves on; the new frame is unreadable to Carol.
    let removal = alice.commit_remove(&[carol.own_leaf()]).unwrap();
    bob.process_commit(&removal.commit).unwrap();
    assert!(carol.process_commit(&removal.commit).unwrap().removed_self);
    alice.confirm_commit().unwrap();
    bob_store
        .install(bob.epoch_keys().unwrap(), Duration::from_secs(1))
        .unwrap();
    let mut alice_keys = alice.epoch_keys().unwrap();
    let mut sender = alice_keys.take_sender(Stream::Audio).unwrap();
    let mut fields2 = fields;
    fields2.sequence = 2;
    let frame = sender.seal(&fields2, b"after").unwrap();
    assert_eq!(
        bob_store
            .open(&fields2, &frame, Duration::from_secs(1))
            .unwrap(),
        b"after"
    );
    assert_eq!(
        carol_store.open(&fields2, &frame, Duration::from_secs(1)),
        Err(OpenError::NoKey)
    );
    assert!(carol.epoch_keys().is_err());
}

#[test]
fn a_lost_race_discards_the_pending_commit() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let (bob_join, bob_kp, _) = pending(member("UB", "D1"));
    let welcome = add(&mut alice, &mut [], &[bob_kp]);
    let mut bob = bob_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();

    // Both commit in epoch 1; the server takes Bob's and answers Alice 409.
    let (_carol_join, carol_kp, _) = pending(member("UC", "D1"));
    let _alice_commit = alice.commit_add(&[carol_kp]).unwrap();
    let bob_commit = bob.commit_update().unwrap();
    bob.confirm_commit().unwrap();
    alice.discard_commit().unwrap();
    alice.process_commit(&bob_commit.commit).unwrap();
    assert_agree(&[&alice, &bob]);
    assert_eq!(alice.epoch(), 2);
}

#[test]
fn welcome_for_another_call_is_refused() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let (bob_join, bob_kp, _) = pending(member("UB", "D1"));
    let welcome = add(&mut alice, &mut [], &[bob_kp]);
    let mut other = ctx();
    other.call_id = "C2".into();
    assert!(bob_join.join(&welcome, &GROUP_ID, &other).is_err());

    let (bob_join, bob_kp, _) = pending(member("UB", "D2"));
    let welcome = add(&mut alice, &mut [], &[bob_kp]);
    assert!(
        bob_join
            .join(&welcome, b"another-group-id", &ctx())
            .is_err()
    );
}

#[test]
fn guests_never_commit_and_their_commits_are_refused() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let (guest_join, guest_kp, _) = pending(Identity::guest("G1").unwrap());
    let welcome = add(&mut alice, &mut [], &[guest_kp]);
    let mut guest = guest_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    assert!(guest.commit_update().is_err());
    let (_, kp, _) = pending(member("UC", "D1"));
    assert!(guest.commit_add(&[kp]).is_err());
    assert!(guest.commit_remove(&[0]).is_err());
    assert_agree(&[&alice, &guest]);
}

#[test]
fn a_guest_cannot_create_a_group() {
    let device = DeviceKey::generate().unwrap();
    assert!(CallGroup::create(&device, Identity::guest("G1").unwrap(), &GROUP_ID, &ctx()).is_err());
}

#[test]
fn device_key_round_trips_through_its_private_bytes() {
    let key = DeviceKey::generate().unwrap();
    let again = DeviceKey::from_private_bytes(&key.private_bytes()).unwrap();
    assert_eq!(key.public_key(), again.public_key());
    // The key package carries the device's call identity key.
    let (_, kp) = PendingJoin::new(&again, member("UA", "D1")).unwrap();
    let (_, signature_key) = CallGroup::validate_key_package(&kp).unwrap();
    assert_eq!(signature_key, key.public_key().to_vec());
}

#[test]
fn stored_seed_derives_the_same_public_key() {
    // RFC 8032 section 7.1 test 1: a persisted seed must keep yielding this public key, so a
    // key stored by an older build still registers the same call identity.
    let seed: [u8; 32] =
        hex::decode("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
            .unwrap()
            .try_into()
            .unwrap();
    let key = DeviceKey::from_private_bytes(&seed).unwrap();
    assert_eq!(
        hex::encode(key.public_key()),
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    );
    assert_eq!(*key.private_bytes(), seed);
}

#[test]
fn garbage_key_packages_are_refused() {
    assert!(CallGroup::validate_key_package(b"not a key package").is_err());
    let (_, mut kp, _) = pending(member("UA", "D1"));
    let last = kp.len() - 1;
    kp[last] ^= 1; // breaks the signature
    assert!(CallGroup::validate_key_package(&kp).is_err());
}

#[test]
fn identities() {
    let m = member("U1", "D7");
    assert_eq!(m.to_string(), "U1/D7");
    assert_eq!(Identity::parse(b"U1/D7").unwrap(), m);
    assert_eq!(m.media_user_id(), b"U1");
    let g = Identity::guest("abc").unwrap();
    assert_eq!(g.to_string(), "guest:abc");
    assert_eq!(Identity::parse(b"guest:abc").unwrap(), g);
    assert!(g.is_guest());
    for bad in [
        &b"U1"[..],
        b"/D1",
        b"U1/",
        b"U1/D1/X",
        b"guest:",
        b"guest:a/b",
        b"",
        b"guest:x/y",
    ] {
        assert!(
            Identity::parse(bad).is_err(),
            "{:?}",
            String::from_utf8_lossy(bad)
        );
    }
    assert!(Identity::member("guest:x", "D1").is_err());
}

#[test]
fn committer_is_the_lowest_member_leaf_on_the_roster() {
    let leaves = vec![
        (0, Identity::guest("G1").unwrap()),
        (1, member("UA", "D1")),
        (2, member("UB", "D1")),
        (4, member("UC", "D1")),
    ];
    let roster = vec![
        Identity::guest("G1").unwrap(),
        member("UB", "D1"),
        member("UC", "D1"),
    ];
    // Leaf 0 is a guest, leaf 1 left the roster: leaf 2 commits.
    assert_eq!(committer::order(&leaves, &roster), vec![2, 4]);
    assert_eq!(committer::committer(&leaves, &roster), Some(2));
    let order = committer::order(&leaves, &roster);
    assert_eq!(committer::FAILOVER, Duration::from_secs(3));
    assert_eq!(committer::at(&order, Duration::ZERO), Some(2));
    assert_eq!(committer::at(&order, Duration::from_millis(2_999)), Some(2));
    assert_eq!(committer::at(&order, Duration::from_secs(3)), Some(4));
    assert_eq!(
        committer::at(&order, Duration::from_secs(6)),
        Some(2),
        "wraps around"
    );
    assert_eq!(committer::at(&[], Duration::ZERO), None);
    let only_guests = vec![(0, Identity::guest("G1").unwrap())];
    assert_eq!(committer::committer(&only_guests, &roster), None);
}

#[test]
fn roster_check_finds_unknown_and_joining_devices() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let (bob_join, bob_kp, bob_device) = pending(member("UB", "D1"));
    let welcome = add(&mut alice, &mut [], &[bob_kp]);
    let bob = bob_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    let roster = vec![
        RosterEntry {
            identity: member("UA", "D1"),
            identity_key: alice_device.public_key().to_vec(),
        },
        // The server says Bob's key is something else: his leaf is unknown.
        RosterEntry {
            identity: member("UB", "D1"),
            identity_key: vec![0; 32],
        },
        RosterEntry {
            identity: member("UC", "D1"),
            identity_key: vec![1; 32],
        },
    ];
    let check = committer::roster_check(&bob.roster(), &roster);
    assert_eq!(check.unknown.len(), 1);
    assert_eq!(check.unknown[0].identity, member("UB", "D1"));
    assert_eq!(check.joining.len(), 2);
    let good = vec![
        RosterEntry {
            identity: member("UA", "D1"),
            identity_key: alice_device.public_key().to_vec(),
        },
        RosterEntry {
            identity: member("UB", "D1"),
            identity_key: bob_device.public_key().to_vec(),
        },
    ];
    let check = committer::roster_check(&alice.roster(), &good);
    assert!(check.unknown.is_empty() && check.joining.is_empty());
}

#[test]
fn safety_code_forms() {
    let code = safety_code(&[0xff; 32]).unwrap();
    assert_eq!(code.emoji.len(), 8);
    assert!(code.emoji.iter().all(|e| e.index == 31));
    // 2^40 - 1 = 1_099_511_627_775, mod 10^12.
    assert_eq!(code.digits, "099 511 627 775");
    let code = safety_code(&[0; 32]).unwrap();
    assert_eq!(code.digits, "000 000 000 000");
    assert!(code.emoji.iter().all(|e| e.index == 0));
    assert!(safety_code(&[1, 2, 3]).is_err());
    // The 32 symbols are distinct.
    let mut symbols: Vec<&str> = call_crypto::safety::EMOJI.iter().map(|e| e.0).collect();
    symbols.sort();
    symbols.dedup();
    assert_eq!(symbols.len(), 32);
}

/// A guest cannot know the organisation id (design doc section 7.5; the guest page has
/// only the call id and its own server), so it checks the two fields it can.
#[test]
fn a_guest_joins_checking_the_call_and_the_server() {
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let url = "https://chat.example.org";
    let welcome_for = |alice: &mut CallGroup| {
        let (join, kp, _) = pending(Identity::guest("cg_1").unwrap());
        let commit = alice.commit_add(&[kp]).unwrap();
        alice.discard_commit().unwrap();
        (join, commit.welcome.unwrap())
    };
    let refused = |r: Result<CallGroup, Box<call_crypto::WelcomeRefused>>| {
        let e = r.expect_err("refused");
        assert!(
            matches!(e.error, call_crypto::MlsError::WrongGroup(_)),
            "{e:?}"
        );
        // The Welcome named this package, whose keys are now spent.
        assert!(e.pending.is_none());
    };
    let (join, welcome) = welcome_for(&mut alice);
    refused(join.join_as_guest(&welcome, &GROUP_ID, "C2", url));
    let (join, welcome) = welcome_for(&mut alice);
    refused(join.join_as_guest(&welcome, &GROUP_ID, "C1", "https://other.example.org"));
    let (join, welcome) = welcome_for(&mut alice);
    refused(join.join_as_guest(&welcome, b"another-group-id", "C1", url));

    // A Welcome for another device, or garbage, leaves the package usable.
    let (join, kp, _) = pending(Identity::guest("cg_1").unwrap());
    let (_, someone_else) = welcome_for(&mut alice);
    let e = join
        .join_as_guest(&someone_else, &GROUP_ID, "C1", url)
        .expect_err("not ours");
    let join = e.pending.expect("still waiting");
    let e = join
        .join_as_guest(b"junk", &GROUP_ID, "C1", url)
        .expect_err("junk");
    let join = e.pending.expect("still waiting");
    let welcome = add(&mut alice, &mut [], &[kp]);
    let guest = join.join_as_guest(&welcome, &GROUP_ID, "C1", url).unwrap();
    assert_agree(&[&alice, &guest]);
    assert!(guest.identity().is_guest());
}

#[test]
fn key_fingerprints_are_short_and_stable() {
    use call_crypto::key_fingerprint;
    // SHA-256 of 32 zero bytes starts 66687aadf862bd776c8f.
    assert_eq!(key_fingerprint(&[0u8; 32]), "6668 7aad f862 bd77 6c8f");
    let a = DeviceKey::generate().unwrap();
    let b = DeviceKey::generate().unwrap();
    assert_eq!(
        key_fingerprint(&a.public_key()),
        key_fingerprint(&a.public_key())
    );
    assert_ne!(
        key_fingerprint(&a.public_key()),
        key_fingerprint(&b.public_key())
    );
    assert_eq!(key_fingerprint(&a.public_key()).len(), 24);
}

#[test]
fn one_commit_removes_a_stale_leaf_and_adds_its_device_again() {
    // Bob's device fell behind (`410`) and joins again with a new key package:
    // the committer removes its old leaf and adds the new package in one
    // commit, so the epoch moves once (design doc sections 5.3 and 11.5).
    let alice_device = DeviceKey::generate().unwrap();
    let mut alice =
        CallGroup::create(&alice_device, member("UA", "D1"), &GROUP_ID, &ctx()).unwrap();
    let bob_device = DeviceKey::generate().unwrap();
    let (bob_join, bob_kp) = PendingJoin::new(&bob_device, member("UB", "D1")).unwrap();
    let (carol_join, carol_kp, _) = pending(member("UC", "D1"));
    let welcome = add(&mut alice, &mut [], &[bob_kp, carol_kp]);
    let old_bob = bob_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    let mut carol = carol_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    let stale = old_bob.own_leaf();
    drop(old_bob);

    let (bob_join, bob_kp) = PendingJoin::new(&bob_device, member("UB", "D1")).unwrap();
    let before = alice.epoch();
    assert!(!alice.contains_key_package(&bob_kp).unwrap());
    let commit = alice
        .commit_changes(&[stale], std::slice::from_ref(&bob_kp))
        .unwrap();
    assert_eq!(commit.epoch, before);
    let welcome = commit.welcome.clone().expect("a Welcome for the new leaf");
    carol.process_commit(&commit.commit).unwrap();
    alice.confirm_commit().unwrap();
    assert_eq!(alice.epoch(), before + 1, "one epoch for both changes");
    assert!(
        alice.contains_key_package(&bob_kp).unwrap(),
        "the package became a leaf"
    );
    assert!(carol.contains_key_package(&bob_kp).unwrap());
    let bob = bob_join.join(&welcome, &GROUP_ID, &ctx()).unwrap();
    assert_agree(&[&alice, &bob, &carol]);
    let bobs: Vec<u32> = alice
        .roster()
        .into_iter()
        .filter(|l| l.identity == member("UB", "D1"))
        .map(|l| l.leaf)
        .collect();
    assert_eq!(bobs, vec![bob.own_leaf()], "only the new leaf is left");

    // Nothing to change is refused; a removal alone has no Welcome.
    assert!(alice.commit_changes(&[], &[]).is_err());
    let removal = alice.commit_changes(&[carol.own_leaf()], &[]).unwrap();
    assert!(removal.welcome.is_none());
    alice.discard_commit().unwrap();
}
