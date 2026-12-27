//! Key distribution on the guest page, on the host (design doc
//! docs/specs/2026-11-27-call-e2ee-design.md, sections 5.3 to 5.5, 6.3, 7.5): a
//! real member device (`call_crypto`'s `CallGroup`) commits, the guest's session
//! takes the frames of its guest socket (P 9.5.3) and feeds its frame keys.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use call_crypto::{CallContext, CallGroup, DeviceKey, Identity, SUITE_NAME, key_fingerprint};
use native_call_guest::e2ee::{FrameKeys, Refusal};
use native_call_guest::group::{AUTO_REJOINS, Action, GuestE2ee, Security, b64, security, unb64};
use protobuf::{Message, MessageField};
use protocol::{CallE2ee, CallGuestFrame};
use videocall_types::protos::media_packet::media_packet::MediaType;
use videocall_types::protos::media_packet::{AudioMetadata, MediaPacket};
use videocall_types::protos::packet_wrapper::PacketWrapper;
use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

const GROUP: [u8; 16] = *b"0123456789abcdef";
const CALL: &str = "ca_1";
const SERVER: &str = "https://chat.example.org";
const GUEST: &str = "cg_kit";

fn ctx() -> CallContext {
    CallContext {
        // The guest never sees the organisation id; any value passes.
        org_id: "org_1".into(),
        call_id: CALL.into(),
        server_url: SERVER.into(),
    }
}

fn clock() -> (Rc<Cell<Duration>>, Rc<FrameKeys>) {
    let now = Rc::new(Cell::new(Duration::from_secs(50)));
    let c = now.clone();
    (now, Rc::new(FrameKeys::new(Box::new(move || c.get()))))
}

/// The member device that created the group (it is the committer).
fn member() -> CallGroup {
    let device = DeviceKey::generate().unwrap();
    CallGroup::create(
        &device,
        Identity::member("u_alice", "de_1").unwrap(),
        &GROUP,
        &ctx(),
    )
    .unwrap()
}

/// The key package a `Send` action carries, decoded.
fn sent_key_package(actions: &[Action]) -> Vec<u8> {
    let text = actions
        .iter()
        .find_map(|a| match a {
            Action::Send(t) => Some(t.clone()),
            _ => None,
        })
        .expect("a frame to send");
    match serde_json::from_str::<CallGuestFrame>(&text).unwrap() {
        CallGuestFrame::KeyPackage { key_package } => unb64(&key_package).unwrap(),
        other => panic!("not a key package: {other:?}"),
    }
}

fn started() -> (GuestE2ee, Vec<u8>, Rc<Cell<Duration>>) {
    let (now, keys) = clock();
    let (guest, actions) = GuestE2ee::start(GUEST, CALL, SERVER, &GROUP, keys).unwrap();
    let kp = sent_key_package(&actions);
    (guest, kp, now)
}

/// The member adds `kp` and the guest takes the Welcome.
fn welcome(alice: &mut CallGroup, guest: &mut GuestE2ee, kp: &[u8]) -> Vec<Action> {
    let commit = alice.commit_add(&[kp.to_vec()]).unwrap();
    alice.confirm_commit().unwrap();
    guest.welcome(commit.epoch, &b64(&commit.welcome.unwrap()))
}

fn secured(actions: &[Action]) -> bool {
    actions.iter().any(|a| matches!(a, Action::Secured))
}

fn audio(seq: u64, data: &[u8]) -> MediaPacket {
    MediaPacket {
        media_type: MediaType::AUDIO.into(),
        data: data.to_vec(),
        frame_type: "key".into(),
        timestamp: seq as f64 * 20.0,
        duration: 20.0,
        audio_metadata: MessageField::some(AudioMetadata {
            audio_format: "opus".into(),
            audio_number_of_channels: 1,
            audio_number_of_frames: 960,
            audio_sample_rate: 48_000.0,
            sequence: seq,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A packet sealed by `from` (stamped `sender`), as the relay forwards it.
fn sealed(from: &FrameKeys, sender: &[u8], seq: u64) -> (PacketWrapper, MediaPacket) {
    let mut m = audio(seq, b"opus frame");
    m.data = from.seal(sender, &m).expect("sealed");
    let w = PacketWrapper {
        packet_type: PacketType::MEDIA.into(),
        user_id: sender.to_vec(),
        data: m.write_to_bytes().unwrap(),
        session_id: 7,
        ..Default::default()
    };
    (w, m)
}

/// The member's own frame keys for its current epoch.
fn member_keys(alice: &CallGroup) -> FrameKeys {
    let k = FrameKeys::new(Box::new(|| Duration::from_secs(50)));
    k.install(alice.epoch_keys().unwrap()).unwrap();
    k
}

#[test]
fn the_admitted_frame_says_whether_and_how_the_call_is_encrypted() {
    assert_eq!(security(None), Security::Plain);
    let e = |suite: &str, group: &str| CallE2ee {
        suite: suite.into(),
        group_id: group.into(),
        epoch: 0,
    };
    assert_eq!(
        security(Some(&e(SUITE_NAME, &b64(&GROUP)))),
        Security::Encrypted {
            group_id: GROUP.to_vec()
        }
    );
    // An unknown suite is refused, never downgraded (D 11.4); so is a group
    // id that is not sixteen bytes of base64url.
    assert_eq!(
        security(Some(&e("mls1-0x0003+sframe-0x0005", &b64(&GROUP)))),
        Security::Unsupported
    );
    assert_eq!(
        security(Some(&e(SUITE_NAME, &b64(&GROUP[..8])))),
        Security::Unsupported
    );
    assert_eq!(
        security(Some(&e(SUITE_NAME, "not base64!"))),
        Security::Unsupported
    );
}

#[test]
fn base64url_has_no_padding_and_refuses_others() {
    assert_eq!(b64(b"\xfb\xff"), "-_8");
    assert_eq!(unb64("-_8").unwrap(), b"\xfb\xff");
    assert!(unb64("+/8=").is_none());
}

#[test]
fn a_fresh_guest_identity_sends_its_key_package_once_started() {
    let (guest, kp, _) = started();
    let (identity, signature_key) = CallGroup::validate_key_package(&kp).unwrap();
    assert_eq!(identity, Identity::guest(GUEST).unwrap());
    // The fingerprint the page shows is that of the key the members see on
    // the roster.
    assert_eq!(guest.fingerprint(), key_fingerprint(&signature_key));
    assert!(guest.epoch().is_none());
    assert!(guest.safety_code().is_none());
    // Each call (each start) has its own key.
    let (other, _, _) = started();
    assert_ne!(other.fingerprint(), guest.fingerprint());
}

/// The page says "Nothing you say is sent until the call is secured": the
/// media hook seals with these keys and drops what it cannot seal.
#[test]
fn nothing_can_be_sealed_for_sending_until_the_welcome() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    let me = format!("guest:{GUEST}");
    assert_eq!(
        guest.keys().seal(me.as_bytes(), &audio(1, b"hello")),
        Err(Refusal::Refused)
    );
    assert!(secured(&welcome(&mut alice, &mut guest, &kp)));
    assert!(
        guest
            .keys()
            .seal(me.as_bytes(), &audio(2, b"hello"))
            .is_ok()
    );
}

#[test]
fn the_welcome_secures_the_call_with_the_members_keys_and_code() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    let commit = alice.commit_add(&[kp]).unwrap();
    alice.confirm_commit().unwrap();
    let frame = b64(&commit.welcome.unwrap());
    let actions = guest.welcome(commit.epoch, &frame);
    assert!(secured(&actions), "{actions:?}");
    assert_eq!(guest.epoch(), Some(alice.epoch()));
    assert_eq!(guest.keys().epoch(), Some(alice.epoch()));
    assert_eq!(guest.safety_code(), Some(alice.safety_code()));

    // Media both ways.
    let ak = member_keys(&alice);
    let (w, m) = sealed(&ak, b"u_alice", 1);
    assert_eq!(guest.keys().open(&w, &m).unwrap(), b"opus frame");
    let me = format!("guest:{GUEST}");
    let (w, m) = sealed(guest.keys(), me.as_bytes(), 1);
    assert_eq!(ak.open(&w, &m).unwrap(), b"opus frame");

    // The same Welcome again changes nothing, and securing is told once.
    assert!(guest.welcome(commit.epoch, &frame).is_empty());
    assert_eq!(guest.epoch(), Some(alice.epoch()));
}

#[test]
fn frames_held_before_the_welcome_are_released_by_it() {
    let mut alice = member();
    let (mut guest, kp, now) = started();
    let commit = alice.commit_add(&[kp]).unwrap();
    alice.confirm_commit().unwrap();
    // Alice's media of the new epoch arrives before the Welcome.
    let ak = member_keys(&alice);
    let (w, m) = sealed(&ak, b"u_alice", 1);
    assert_eq!(guest.keys().open(&w, &m), Err(Refusal::Held));
    now.set(now.get() + Duration::from_millis(300));
    let actions = guest.welcome(commit.epoch, &b64(&commit.welcome.unwrap()));
    let released: Vec<PacketWrapper> = actions
        .iter()
        .filter_map(|a| match a {
            Action::Release(p) => Some(p.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(released, vec![w.clone()]);
    let m = MediaPacket::parse_from_bytes(&released[0].data).unwrap();
    assert_eq!(guest.keys().open(&released[0], &m).unwrap(), b"opus frame");
}

#[test]
fn commits_follow_in_order_and_older_ones_are_skipped() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    // The add commit itself reaches the guest's socket too (it is on the
    // roster once admitted), before or after its Welcome: it is older than
    // the epoch the Welcome starts in, and skipped.
    let add = alice.commit_add(&[kp]).unwrap();
    alice.confirm_commit().unwrap();
    assert!(guest.commit(add.epoch, &b64(&add.commit)).is_empty());
    // A later commit that overtakes the Welcome waits for it.
    let update = alice.commit_update().unwrap();
    alice.confirm_commit().unwrap();
    assert!(guest.commit(update.epoch, &b64(&update.commit)).is_empty());
    let actions = guest.welcome(add.epoch, &b64(&add.welcome.unwrap()));
    assert!(secured(&actions));
    assert_eq!(guest.epoch(), Some(2));
    assert_eq!(guest.keys().epoch(), Some(2));
    assert_eq!(guest.safety_code(), Some(alice.safety_code()));

    // In order after that; a repeat is skipped.
    let update = alice.commit_update().unwrap();
    alice.confirm_commit().unwrap();
    guest.commit(update.epoch, &b64(&update.commit));
    guest.commit(update.epoch, &b64(&update.commit));
    assert_eq!(guest.epoch(), Some(3));
    assert_eq!(guest.keys().epoch(), Some(3));
    assert_eq!(guest.safety_code(), Some(alice.safety_code()));
}

#[test]
fn a_missed_commit_rejoins_with_a_new_key_package_of_the_same_key() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    welcome(&mut alice, &mut guest, &kp);
    let fingerprint = guest.fingerprint();
    let old_leaf = alice
        .roster()
        .into_iter()
        .find(|l| l.identity.is_guest())
        .unwrap()
        .leaf;
    // Two commits; the guest sees only the second (its socket dropped).
    for _ in 0..2 {
        let c = alice.commit_update().unwrap();
        alice.confirm_commit().unwrap();
        if c.epoch == 2 {
            let actions = guest.commit(c.epoch, &b64(&c.commit));
            let kp2 = sent_key_package(&actions);
            assert_ne!(kp2, kp, "a fresh key package");
            let (id, key) = CallGroup::validate_key_package(&kp2).unwrap();
            assert_eq!(id, Identity::guest(GUEST).unwrap());
            assert_eq!(key_fingerprint(&key), fingerprint, "the same guest key");
            assert!(guest.epoch().is_none(), "waiting for a Welcome again");
            // The keys it had stay until new ones come (it can still send).
            assert_eq!(guest.keys().epoch(), Some(1));

            // The committer replaces the old leaf (D 6.2): remove, then add.
            let r = alice.commit_remove(&[old_leaf]).unwrap();
            alice.confirm_commit().unwrap();
            assert!(guest.commit(r.epoch, &b64(&r.commit)).is_empty());
            welcome(&mut alice, &mut guest, &kp2);
            assert_eq!(guest.epoch(), Some(alice.epoch()));
            assert_eq!(guest.keys().epoch(), Some(alice.epoch()));
            assert_eq!(guest.safety_code(), Some(alice.safety_code()));
        }
    }
}

#[test]
fn a_reopened_socket_rejoins_since_commits_may_have_been_missed() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    // Still waiting: a new key package for the new socket.
    let kp2 = sent_key_package(&guest.reconnected());
    assert_ne!(kp2, kp);
    // The Welcome for the first one is not for the waiting package: ignored.
    assert!(welcome(&mut alice, &mut guest, &kp).is_empty());
    assert!(guest.epoch().is_none());
    // openmls refuses a second leaf with the same signature key, so the
    // committer removes the old leaf first (D 6.2), then adds the new one.
    let old: Vec<u32> = alice
        .roster()
        .into_iter()
        .filter(|l| l.identity.is_guest())
        .map(|l| l.leaf)
        .collect();
    alice.commit_remove(&old).unwrap();
    alice.confirm_commit().unwrap();
    assert!(secured(&welcome(&mut alice, &mut guest, &kp2)));
    // Joined: a new key package too.
    let kp3 = sent_key_package(&guest.reconnected());
    assert!(CallGroup::validate_key_package(&kp3).is_ok());
    assert!(guest.epoch().is_none());
}

#[test]
fn automatic_rejoins_are_bounded_per_minute_and_a_retry_is_always_possible() {
    let mut alice = member();
    let (mut guest, kp, now) = started();
    welcome(&mut alice, &mut guest, &kp);
    let sends = |actions: &[Action]| {
        actions
            .iter()
            .filter(|a| matches!(a, Action::Send(_)))
            .count()
    };
    let mut n = 0;
    for _ in 0..(AUTO_REJOINS + 3) {
        n += if guest.epoch().is_some() {
            // A commit from far ahead: a gap.
            let c = alice.commit_update().unwrap();
            alice.discard_commit().unwrap();
            sends(&guest.commit(c.epoch + 5, &b64(&c.commit)))
        } else {
            sends(&guest.reconnected())
        };
    }
    // The server takes five key packages a minute (D 6.4); one stays for Retry.
    assert_eq!(n, usize::from(AUTO_REJOINS));
    const { assert!(AUTO_REJOINS < 5) };
    assert!(!sent_key_package(&guest.retry()).is_empty());
    now.set(now.get() + Duration::from_secs(61));
    assert_eq!(sends(&guest.reconnected()), 1);
}

#[test]
fn being_removed_from_the_group_drops_the_keys() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    welcome(&mut alice, &mut guest, &kp);
    let leaf = alice
        .roster()
        .into_iter()
        .find(|l| l.identity.is_guest())
        .unwrap()
        .leaf;
    let r = alice.commit_remove(&[leaf]).unwrap();
    alice.confirm_commit().unwrap();
    let actions = guest.commit(r.epoch, &b64(&r.commit));
    assert!(
        actions.iter().any(|a| matches!(a, Action::Removed)),
        "{actions:?}"
    );
    assert!(guest.keys().epoch().is_none());
    assert!(guest.safety_code().is_none());
    // Nothing is sealed any more.
    assert_eq!(
        guest
            .keys()
            .seal(format!("guest:{GUEST}").as_bytes(), &audio(1, b"x")),
        Err(Refusal::Refused)
    );
}

#[test]
fn a_welcome_for_another_call_or_server_is_refused() {
    for (call, server) in [("ca_2", SERVER), (CALL, "https://evil.example.org")] {
        let device = DeviceKey::generate().unwrap();
        let mut other = CallGroup::create(
            &device,
            Identity::member("u_alice", "de_1").unwrap(),
            &GROUP,
            &CallContext {
                org_id: "org_1".into(),
                call_id: call.into(),
                server_url: server.into(),
            },
        )
        .unwrap();
        let (mut guest, kp, _) = started();
        assert!(welcome(&mut other, &mut guest, &kp).is_empty());
        assert!(guest.epoch().is_none());
        assert!(guest.keys().epoch().is_none());
    }
}

#[test]
fn garbage_on_the_socket_is_ignored() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    assert!(guest.welcome(0, "%%%").is_empty());
    assert!(guest.welcome(0, &b64(b"not mls")).is_empty());
    assert!(secured(&welcome(&mut alice, &mut guest, &kp)));
    // A commit that does not parse at the current epoch means this device
    // can no longer follow: it rejoins.
    let e = guest.epoch().unwrap();
    assert!(!sent_key_package(&guest.commit(e, &b64(b"junk"))).is_empty());
}

/// A Welcome that names `kp` but does not open: the last byte flipped.
fn junk_welcome(alice: &mut CallGroup, kp: &[u8]) -> String {
    let commit = alice.commit_add(&[kp.to_vec()]).unwrap();
    alice.discard_commit().unwrap();
    let mut welcome = commit.welcome.unwrap();
    if let Some(last) = welcome.last_mut() {
        *last ^= 0xff;
    }
    b64(&welcome)
}

#[test]
fn a_junk_welcome_naming_the_key_package_is_taken_a_few_times_only() {
    let mut alice = member();
    let (mut guest, kp, _) = started();
    // One junk Welcome does not cost the key package: a real one still opens.
    assert!(guest.welcome(1, &junk_welcome(&mut alice, &kp)).is_empty());
    assert!(secured(&welcome(&mut alice, &mut guest, &kp)));
    // Repeated junk ends the wait: the guest is spent until Retry.
    let mut alice = member();
    let (mut guest, kp, _) = started();
    for _ in 0..native_call_guest::group::MAX_BAD_WELCOMES {
        assert!(guest.welcome(1, &junk_welcome(&mut alice, &kp)).is_empty());
    }
    assert!(welcome(&mut alice, &mut guest, &kp).is_empty());
    assert!(guest.epoch().is_none());
}
