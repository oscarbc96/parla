//! A member device that is not an engine: a raw MLS group, for what `parla_call_crypto`
//! never makes (a leaf with a credential that is not a Parla identity, a key package without
//! the group's capability, a Welcome of another group) and for commits the server accepts
//! but no member can apply.

use native_call_member::{Failure, JOIN_RESEND, MAX_BAD_WELCOMES, Phase};
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use parla_call_crypto::{CallGroup, DeviceKey, Identity, MLS_CIPHERSUITE, PARLA_CALL_EXTENSION};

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

#[test]
fn a_commit_the_server_took_and_nobody_can_apply_ends_in_failed_not_in_joining_forever() {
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
    // Nobody can Welcome (the server's epoch is one no member's group has): after the
    // deadline each device gives up and says so, with a bounded number of key packages.
    hub.advance(secs(40));
    for m in &hub.members {
        assert_eq!(m.state.phase(), Phase::Failed);
        assert_eq!(m.failed, vec![Failure::JoinTimedOut]);
        assert!(m.sent_key_packages.len() <= 4);
    }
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
fn in_a_webinar_a_vouched_attendee_is_added_but_webinars_are_not_covered_yet() {
    let mut hub = Hub::new();
    hub.join_with("u_alice", "de_a", true, true);
    let (kp, key) = attendee_package(&mut hub);
    hub.deliver_key_package(0, "u_att", "de_att", kp, Some(key));
    hub.advance(secs(1));
    assert_eq!(hub.members[0].state.members(), 2);
    // No roster entry stands for it, so the roster check removes it after the grace.
    hub.advance(secs(6));
    assert_eq!(hub.members[0].state.members(), 1);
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
