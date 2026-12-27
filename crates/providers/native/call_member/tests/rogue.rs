//! A member device that is not an engine: a raw MLS group, for what `call_crypto`
//! never makes (a leaf with a credential that is not a Parla identity, a key package without
//! the group's capability, a Welcome of another group) and for commits the server accepts
//! but no member can apply.

use call_crypto::{CallGroup, DeviceKey, Identity, MLS_CIPHERSUITE, PARLA_CALL_EXTENSION};
use native_call_member::{Failure, JOIN_RESEND, MAX_BAD_WELCOMES, Phase, RESET_AFTER};
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;

use crate::support::*;

/// A raw MLS device.
pub struct Raw {
    pub provider: OpenMlsRustCrypto,
    pub signer: SignatureKeyPair,
    pub group: Option<MlsGroup>,
}

fn signer(key: &DeviceKey) -> SignatureKeyPair {
    let private = key.private_bytes();
    SignatureKeyPair::from_raw(
        MLS_CIPHERSUITE.signature_algorithm(),
        private.to_vec(),
        key.public_key().to_vec(),
    )
}

fn caps(with_parla_extension: bool) -> Capabilities {
    let ext = [ExtensionType::Unknown(PARLA_CALL_EXTENSION)];
    Capabilities::new(
        None,
        Some(&[MLS_CIPHERSUITE]),
        with_parla_extension.then_some(&ext[..]),
        None,
        Some(&[CredentialType::Basic]),
    )
}

fn join_config() -> MlsGroupJoinConfig {
    MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .build()
}

impl Raw {
    /// A device with a key package for `credential` (any bytes), `with_extension` saying
    /// whether it lists the `parla_call` capability.
    pub fn with_key_package(
        key: &DeviceKey,
        credential: &[u8],
        with_extension: bool,
    ) -> (Raw, Vec<u8>) {
        let provider = OpenMlsRustCrypto::default();
        let signer = signer(key);
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(caps(with_extension))
            .build(
                MLS_CIPHERSUITE,
                &provider,
                &signer,
                CredentialWithKey {
                    credential: BasicCredential::new(credential.to_vec()).into(),
                    signature_key: key.public_key().to_vec().into(),
                },
            )
            .unwrap();
        let bytes = MlsMessageOut::from(bundle.key_package().clone())
            .to_bytes()
            .unwrap();
        (
            Raw {
                provider,
                signer,
                group: None,
            },
            bytes,
        )
    }

    /// A group of its own (another group id than the call's), this device alone in it.
    pub fn own_group(key: &DeviceKey, identity: &Identity, group_id: &[u8]) -> Raw {
        let provider = OpenMlsRustCrypto::default();
        let signer = signer(key);
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(MLS_CIPHERSUITE)
            .use_ratchet_tree_extension(true)
            .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .capabilities(caps(true))
            .build();
        let group = MlsGroup::new_with_group_id(
            &provider,
            &signer,
            &config,
            GroupId::from_slice(group_id),
            CredentialWithKey {
                credential: BasicCredential::new(identity.to_bytes()).into(),
                signature_key: key.public_key().to_vec().into(),
            },
        )
        .unwrap();
        Raw {
            provider,
            signer,
            group: Some(group),
        }
    }

    /// Joins the call's group from the Welcome made for this device's key package.
    pub fn join(&mut self, welcome: &[u8]) {
        let message = MlsMessageIn::tls_deserialize_exact(welcome).unwrap();
        let MlsMessageBodyIn::Welcome(w) = message.extract() else {
            panic!("not a Welcome");
        };
        let staged =
            StagedWelcome::new_from_welcome(&self.provider, &join_config(), w, None).unwrap();
        self.group = Some(staged.into_group(&self.provider).unwrap());
    }

    /// Commits the add of `key_packages` and merges it: `(commit, welcome)`.
    pub fn commit_add(&mut self, key_packages: &[Vec<u8>]) -> (Vec<u8>, Vec<u8>) {
        let kps: Vec<KeyPackage> = key_packages
            .iter()
            .map(|b| {
                let m = MlsMessageIn::tls_deserialize_exact(b).unwrap();
                let MlsMessageBodyIn::KeyPackage(kp) = m.extract() else {
                    panic!("not a key package");
                };
                kp.validate(self.provider.crypto(), ProtocolVersion::Mls10)
                    .unwrap()
            })
            .collect();
        let group = self.group.as_mut().unwrap();
        let bundle = group
            .commit_builder()
            .propose_adds(kps)
            .force_self_update(true)
            .load_psks(self.provider.storage())
            .unwrap()
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.signer,
                |_| true,
            )
            .unwrap()
            .stage_commit(&self.provider)
            .unwrap();
        let welcome = bundle.to_welcome_msg().map(|w| w.to_bytes().unwrap());
        let (commit, _, _) = bundle.into_contents();
        let commit = commit.to_bytes().unwrap();
        group.merge_pending_commit(&self.provider).unwrap();
        (commit, welcome.expect("a Welcome"))
    }
}

/// A call of alice with a rogue device, `u_bob/de_b`, that has joined from her Welcome.
fn alice_and_a_raw_bob() -> (Hub, Raw, DeviceKey) {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    let bob_key = DeviceKey::generate().unwrap();
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_bob".into(),
        device: "de_b".into(),
        identity_key: Some(bob_key.public_key().to_vec()),
    });
    hub.push_roster();
    hub.settle();
    let (mut bob, kp) = Raw::with_key_package(&bob_key, b"u_bob/de_b", true);
    hub.deliver_key_package(0, "u_bob", "de_b", kp, None);
    hub.advance(secs(1));
    let welcome = hub.posted[0].1.welcome.clone().unwrap();
    bob.join(&welcome);
    (hub, bob, bob_key)
}

#[test]
fn a_leaf_with_no_parla_identity_is_reported_and_removed() {
    let (mut hub, mut bob, _) = alice_and_a_raw_bob();
    // Bob (a roster device) commits the add of a leaf whose credential is not a Parla
    // identity; the server and `process_commit` let it through.
    let ghost_key = DeviceKey::generate().unwrap();
    let (_ghost, kp) = Raw::with_key_package(&ghost_key, b"not a parla identity", true);
    let (commit, _welcome) = bob.commit_add(&[kp]);
    let epoch = hub.members[0].state.epoch().unwrap();
    hub.accept_foreign(commit, epoch);
    assert_eq!(
        hub.members[0].state.members(),
        3,
        "the ghost is in the group"
    );
    assert_eq!(hub.members[0].unknown.len(), 1, "and reported at once");
    assert_eq!(hub.members[0].unknown[0].identity, None);
    assert_eq!(
        hub.members[0].unknown[0].signature_key,
        ghost_key.public_key().to_vec()
    );
    // Removed after the grace, with a commit of its own.
    hub.advance(secs(6));
    assert_eq!(hub.members[0].state.members(), 2, "the ghost is removed");
    assert!(hub.members[0].unknown.is_empty());
}

#[test]
fn a_key_package_without_the_groups_capability_is_never_added_and_does_not_block_others() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    // Carol's package lacks the `parla_call` capability: the group requires it.
    let carol_key = DeviceKey::generate().unwrap();
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_carol".into(),
        device: "de_c".into(),
        identity_key: Some(carol_key.public_key().to_vec()),
    });
    hub.push_roster();
    hub.settle();
    let (_c, bad) = Raw::with_key_package(&carol_key, b"u_carol/de_c", false);
    assert!(CallGroup::validate_key_package(&bad).is_err());
    hub.deliver_key_package(0, "u_carol", "de_c", bad, None);
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    assert_eq!(hub.members[0].state.members(), 2, "bob alone was added");
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
}

#[test]
fn one_package_that_will_not_add_does_not_sink_the_batch() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    // Two devices registered the same call identity key: the second leaf repeats the
    // first's signature key, which the group refuses, so the batch of both cannot commit.
    let shared = DeviceKey::generate().unwrap();
    for (user, device) in [("u_carol", "de_c"), ("u_dave", "de_d")] {
        hub.roster.push(native_call_member::RosterDevice {
            user: user.into(),
            device: device.into(),
            identity_key: Some(shared.public_key().to_vec()),
        });
    }
    hub.push_roster();
    hub.settle();
    for (user, device) in [("u_carol", "de_c"), ("u_dave", "de_d")] {
        let (_p, kp) = Raw::with_key_package(&shared, format!("{user}/{device}").as_bytes(), true);
        hub.deliver_key_package(0, user, device, kp, None);
    }
    hub.join("u_bob", "de_b");
    hub.advance(secs(10));
    // Bob (a good package) is in, and so is one of the two that share a key.
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert!(hub.members[0].state.members() >= 3);
    assert_eq!(
        hub.members[0].state.pending_len(),
        0,
        "nothing left waiting"
    );
    assert_eq!(
        hub.assert_one_epoch(),
        hub.members[0].state.epoch().unwrap()
    );
}

#[test]
fn a_welcome_naming_our_key_package_but_refused_fails_the_join() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    // A device builds a group of its own and welcomes Bob's key package into it: the
    // Welcome names Bob's key package, but it is another group.
    let eve_key = DeviceKey::generate().unwrap();
    let mut eve = Raw::own_group(
        &eve_key,
        &Identity::member("u_eve", "de_e").unwrap(),
        &[7; 16],
    );
    let kp = hub.members[1].sent_key_packages[0].clone();
    let (_commit, welcome) = eve.commit_add(&[kp]);
    hub.deliver_welcome(1, 1, welcome);
    assert_eq!(hub.members[1].failed, vec![Failure::WelcomeRefused]);
    assert_eq!(hub.members[1].state.phase(), Phase::Failed);
}

#[test]
fn a_welcome_that_names_none_of_our_key_packages_is_ignored() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    // A Welcome for some other key package (a stale one, or another device's).
    let eve_key = DeviceKey::generate().unwrap();
    let mut eve = Raw::own_group(
        &eve_key,
        &Identity::member("u_eve", "de_e").unwrap(),
        &[7; 16],
    );
    let other_key = DeviceKey::generate().unwrap();
    let (_other, kp) = Raw::with_key_package(&other_key, b"u_zed/de_z", true);
    let (_commit, welcome) = eve.commit_add(&[kp]);
    hub.deliver_welcome(1, 1, welcome);
    assert!(
        hub.members[1].failed.is_empty(),
        "a stranger's Welcome is not ours"
    );
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    // The real one still opens.
    hub.release(&[0]);
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
}

/// A real commit's bytes with another epoch in the header: the server takes it (it checks
/// only the header), no member can apply it.
fn junk_commit(real: &[u8], epoch: u64) -> Vec<u8> {
    let mut out = real.to_vec();
    // version u16, wire format u16, group id as <V>, then the epoch.
    let len = usize::from(out[4] & 0x3f);
    out[5 + len..5 + len + 8].copy_from_slice(&epoch.to_be_bytes());
    out
}

/// Two members in epoch 1 and a commit the server took that no member can apply.
fn orphaned_pair() -> Hub {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    let junk = junk_commit(&hub.history[0].1, epoch);
    hub.accept_foreign(junk, epoch);
    for m in &hub.members {
        assert_eq!(m.rejoining, 1, "each device says it joins again");
        assert_eq!(m.state.phase(), Phase::Joining);
    }
    hub
}

fn assert_recovered_on_a_new_group(hub: &mut Hub, old_group: &[u8], members: usize) {
    assert_ne!(hub.group_id, old_group, "the group has a new id");
    assert_eq!(hub.reset_statuses.iter().filter(|s| **s == 204).count(), 1);
    for m in &hub.members {
        assert_eq!(m.state.phase(), Phase::Active, "{}", m.device);
        assert!(m.failed.is_empty(), "{:?}", m.failed);
        assert!(m.sent_key_packages.len() <= 4);
    }
    assert_eq!(hub.assert_keys_match(), members);
    hub.assert_one_epoch();
}

#[test]
fn a_commit_the_server_took_and_nobody_can_apply_is_recovered_on_a_new_group() {
    let mut hub = orphaned_pair();
    let old_group = hub.group_id.clone();
    // Nobody can Welcome (the server's epoch is one no member's group has): after
    // RESET_AFTER the first device claims a fresh group, the other joins it, all within
    // the join deadline.
    hub.advance(secs(20));
    assert_recovered_on_a_new_group(&mut hub, &old_group, 2);
    assert!(hub.members.iter().all(|m| m.state.epoch().unwrap() >= 1));
}

#[test]
fn a_reset_works_with_a_rogue_roster_device_that_posted_the_commit() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    let mallory = DeviceKey::generate().unwrap();
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_mal".into(),
        device: "de_m".into(),
        identity_key: Some(mallory.public_key().to_vec()),
    });
    hub.push_roster();
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    let junk = junk_commit(&hub.history[0].1, epoch);
    // The head author is a device with no engine, so it never has a key package.
    hub.accept_foreign_by("de_m", junk, epoch);
    let old_group = hub.group_id.clone();
    hub.advance(secs(20));
    assert_recovered_on_a_new_group(&mut hub, &old_group, 2);
}

#[test]
fn a_live_member_blocks_the_reset_and_the_devices_time_out_as_before() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    // Carol is still in the group (she never saw the commit): the group is not orphaned.
    hub.members[2].silent = true;
    let junk = junk_commit(&hub.history[0].1, epoch);
    hub.accept_foreign(junk, epoch);
    let old_group = hub.group_id.clone();
    hub.advance(secs(40));
    assert_eq!(hub.group_id, old_group);
    assert!(!hub.reset_statuses.is_empty(), "they tried");
    assert!(hub.reset_statuses.iter().all(|s| *s == 409));
    for m in &hub.members[..2] {
        assert_eq!(m.state.phase(), Phase::Failed);
        assert_eq!(m.failed, vec![Failure::JoinTimedOut]);
        assert!(m.sent_key_packages.len() <= 4);
    }
}

#[test]
fn a_device_active_on_the_old_group_that_hears_of_a_reset_joins_the_new_one() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    assert_eq!(hub.assert_keys_match(), 2);
    let new_group = vec![9u8; 16];
    hub.send(
        1,
        native_call_member::Input::GroupReset {
            group_id: new_group.clone(),
        },
    );
    let bob = &hub.members[1];
    assert_eq!(bob.state.phase(), Phase::Joining);
    assert_eq!(bob.rejoining, 1);
    assert_eq!(bob.keys.epoch(), None, "the old group's keys are gone");
    assert_eq!(
        bob.sent_key_packages.len(),
        2,
        "a key package for the new group"
    );
    // The same id again changes nothing.
    hub.send(
        1,
        native_call_member::Input::GroupReset {
            group_id: new_group,
        },
    );
    assert_eq!(hub.members[1].sent_key_packages.len(), 2);
    assert_eq!(hub.members[1].rejoining, 1);
}

fn attendee_package(hub: &mut Hub) -> (Vec<u8>, Vec<u8>) {
    let key = DeviceKey::generate().unwrap();
    let (_raw, kp) = Raw::with_key_package(&key, b"u_att/de_att", true);
    let key = key.public_key().to_vec();
    let _ = hub;
    (kp, key)
}

#[test]
fn a_vouched_key_package_is_refused_unless_the_call_is_a_webinar() {
    let mut hub = Hub::new();
    hub.join_with("u_alice", "de_a", true, false);
    let (kp, key) = attendee_package(&mut hub);
    hub.deliver_key_package(0, "u_att", "de_att", kp, Some(key));
    hub.advance(secs(2));
    assert_eq!(
        hub.members[0].state.members(),
        1,
        "a meeting adds no stranger"
    );
}

#[test]
fn in_a_webinar_a_package_whose_key_the_server_did_not_vouch_for_is_refused() {
    let mut hub = Hub::new();
    hub.join_with("u_alice", "de_a", true, true);
    let (kp, _) = attendee_package(&mut hub);
    let other = DeviceKey::generate().unwrap().public_key().to_vec();
    hub.deliver_key_package(0, "u_att", "de_att", kp.clone(), Some(other));
    hub.deliver_key_package(0, "u_att", "de_att", kp, None);
    hub.advance(secs(2));
    assert_eq!(hub.members[0].state.members(), 1);
}

#[test]
fn a_vouched_device_the_attendee_list_does_not_name_is_removed_after_it() {
    let mut hub = Hub::new();
    hub.join_with("u_alice", "de_a", true, true);
    let (kp, key) = attendee_package(&mut hub);
    hub.deliver_key_package(0, "u_att", "de_att", kp, Some(key));
    hub.advance(secs(1));
    assert_eq!(
        hub.members[0].state.members(),
        2,
        "the server vouched for it"
    );
    hub.audience_changed();
    hub.settle();
    hub.advance(secs(1));
    assert_eq!(
        hub.members[0].state.members(),
        1,
        "the list does not name it"
    );
}

#[test]
fn an_honest_rejoin_lands_in_a_batch_with_a_package_that_cannot_be_added() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    let carol_key = DeviceKey::generate().unwrap();
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_carol".into(),
        device: "de_c".into(),
        identity_key: Some(carol_key.public_key().to_vec()),
    });
    // Mallory's package, signed with Carol's key, is made before the key moves into Carol.
    let (_m, bad) = Raw::with_key_package(&carol_key, b"u_mal/de_m", true);
    let carol_public = carol_key.public_key().to_vec();
    hub.add_member("u_carol", "de_c", carol_key, false, false);
    hub.join("u_bob", "de_b");
    hub.advance(secs(2));
    assert_eq!(hub.assert_keys_match(), 3);
    // Mallory registered Carol's key: her package repeats a signature key the group
    // already holds, so it never stages, alone or in a batch.
    hub.roster.push(native_call_member::RosterDevice {
        user: "u_mal".into(),
        device: "de_m".into(),
        identity_key: Some(carol_public),
    });
    hub.push_roster();
    hub.settle();
    hub.deliver_key_package(0, "u_mal", "de_m", bad, None);
    // Bob joins again (his old leaf is still in the group) in the same batch.
    hub.retry(1);
    hub.advance(secs(3));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 3);
    assert_eq!(hub.assert_one_epoch(), hub.epoch);
    let bobs = hub.members[0]
        .state
        .leaves()
        .iter()
        .filter(|l| l.identity.to_string() == "u_bob/de_b")
        .count();
    assert_eq!(bobs, 1, "the rejoin replaced his old leaf");
    assert_eq!(hub.members[0].state.pending_len(), 0);
}

/// A Welcome that parses and names the key packages but does not open.
fn junk_welcome_for(kps: &[Vec<u8>]) -> Vec<u8> {
    let eve_key = DeviceKey::generate().unwrap();
    let mut eve = Raw::own_group(
        &eve_key,
        &Identity::member("u_eve", "de_e").unwrap(),
        &[7; 16],
    );
    let (_commit, mut welcome) = eve.commit_add(kps);
    if let Some(last) = welcome.last_mut() {
        *last ^= 0xff;
    }
    welcome
}

#[test]
fn a_junk_welcome_naming_our_key_package_does_not_spend_it() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    let kp = hub.members[1].sent_key_packages[0].clone();
    hub.deliver_welcome(1, 1, junk_welcome_for(&[kp]));
    assert!(
        hub.members[1].failed.is_empty(),
        "{:?}",
        hub.members[1].failed
    );
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    assert_eq!(hub.members[1].state.joins_len(), 1);
    hub.release(&[0]);
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn a_junk_welcome_naming_every_key_package_leaves_the_join_able_to_take_a_real_one() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.advance(JOIN_RESEND + secs(1));
    let kps = hub.members[1].sent_key_packages.clone();
    assert_eq!(kps.len(), 2);
    // One junk Welcome per package (a single Welcome cannot add two leaves with one key).
    for kp in &kps {
        hub.deliver_welcome(1, 1, junk_welcome_for(std::slice::from_ref(kp)));
    }
    assert!(
        hub.members[1].failed.is_empty(),
        "{:?}",
        hub.members[1].failed
    );
    assert_eq!(hub.members[1].state.joins_len(), 2);
    hub.release(&[0]);
    hub.advance(secs(5));
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn junk_welcomes_are_bounded() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.hold = true;
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    let kp = hub.members[1].sent_key_packages[0].clone();
    for _ in 0..MAX_BAD_WELCOMES {
        hub.deliver_welcome(1, 1, junk_welcome_for(std::slice::from_ref(&kp)));
    }
    assert_eq!(hub.members[1].failed, vec![Failure::WelcomeRefused]);
    assert_eq!(hub.members[1].state.phase(), Phase::Failed);
}

#[test]
fn a_joining_device_that_missed_the_reset_event_learns_the_group_from_the_commits_page() {
    let mut hub = orphaned_pair();
    let old_group = hub.group_id.clone();
    // Bob's socket is down: the reset event, the kept key package and the Welcome of the
    // new group never reach him.
    hub.members[1].silent = true;
    hub.advance(secs(20));
    assert_ne!(hub.group_id, old_group);
    assert_eq!(hub.members[0].state.phase(), Phase::Active);
    assert_eq!(hub.members[1].state.phase(), Phase::Joining);
    // The socket is back: a Resync fetches a page that names the new group.
    hub.members[1].silent = false;
    hub.resync(1);
    hub.advance(secs(5));
    assert_eq!(hub.members[1].fetches.last(), Some(&u64::MAX), "one fetch");
    assert_eq!(hub.members[1].state.phase(), Phase::Active);
    assert!(
        hub.members[1].failed.is_empty(),
        "{:?}",
        hub.members[1].failed
    );
    assert_eq!(hub.assert_keys_match(), 2);
}

#[test]
fn an_active_device_that_missed_the_reset_event_joins_the_new_group_from_the_commits_page() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.advance(secs(1));
    assert_eq!(hub.assert_keys_match(), 2);
    // The server's group was replaced and bob never heard.
    hub.group_id = vec![9u8; 16];
    hub.epoch = 0;
    hub.history.clear();
    hub.resync(1);
    let bob = &hub.members[1];
    assert_eq!(bob.state.phase(), Phase::Joining);
    assert_eq!(bob.rejoining, 1);
    assert_eq!(bob.keys.epoch(), None, "the old group's keys are gone");
}

#[test]
fn a_reset_claim_whose_answer_was_lost_is_posted_again_until_it_is_answered() {
    let mut hub = orphaned_pair();
    let old_group = hub.group_id.clone();
    // Bob is down, so only alice can recover. The server resets, then the `204` is lost:
    // alice never learns she is the creator unless she posts the claim again.
    hub.members[1].silent = true;
    hub.lose_reset_answer = true;
    hub.advance(secs(25));
    assert_ne!(hub.group_id, old_group, "the group has a new id");
    assert_eq!(
        hub.reset_statuses.iter().filter(|s| **s == 204).count(),
        2,
        "the claim and its repeat"
    );
    let alice = &hub.members[0];
    assert_eq!(alice.state.phase(), Phase::Active);
    assert!(alice.failed.is_empty(), "{:?}", alice.failed);
}

#[test]
fn a_refused_reset_claim_drops_the_key_packages_kept_meanwhile() {
    let mut hub = Hub::new();
    hub.join("u_alice", "de_a");
    hub.join("u_bob", "de_b");
    hub.join("u_carol", "de_c");
    hub.advance(secs(1));
    let epoch = hub.assert_one_epoch();
    // Carol never saw the commit and is still in the group: the claim is refused.
    hub.members[2].silent = true;
    let junk = junk_commit(&hub.history[0].1, epoch);
    hub.accept_foreign(junk, epoch);
    hub.hold_answers = true;
    hub.advance(RESET_AFTER + secs(1));
    let key = DeviceKey::generate().unwrap();
    let (_raw, kp) = Raw::with_key_package(&key, b"u_x/de_x", true);
    hub.deliver_key_package(0, "u_x", "de_x", kp, None);
    assert_eq!(
        hub.members[0].state.pending_len(),
        1,
        "kept while the claim is out"
    );
    hub.release_answers();
    assert!(hub.reset_statuses.iter().all(|s| *s == 409));
    assert_eq!(
        hub.members[0].state.pending_len(),
        0,
        "the claim was refused"
    );
}
