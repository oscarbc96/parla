//! The protocol mapping of the engine's inputs and effects (P§9.5.3).

use native_call_member::wire::{
    b64, commit_body, commits_input, group_body, group_id, input_of, key_package_body, roster,
    unb64,
};
use native_call_member::{CommitsAfter, Input, OutgoingCommit, RosterDevice};
use parla_call_crypto::SUITE_NAME;
use parla_protocol as p;
use serde_json::json;

fn frame(v: serde_json::Value) -> p::Ephemeral {
    serde_json::from_value(v).unwrap()
}

#[test]
fn key_frames_become_inputs_with_their_call() {
    let kp = frame(
        json!({ "type": "call_e2ee_key_package", "call": "ca_1", "device": "de_b",
        "user": "u_bob", "key_package": b64(&[1, 2, 3]), "identity_key": b64(&[9; 32]) }),
    );
    let (call, input) = input_of(&kp).unwrap();
    assert_eq!(call, "ca_1");
    assert_eq!(
        input,
        Input::KeyPackage {
            user: "u_bob".into(),
            device: "de_b".into(),
            key_package: vec![1, 2, 3],
            identity_key: Some(vec![9; 32]),
        }
    );
    let c = frame(
        json!({ "type": "call_e2ee_commit", "call": "ca_1", "epoch": 4,
        "commit": b64(b"commit") }),
    );
    assert_eq!(
        input_of(&c).unwrap().1,
        Input::Commit {
            epoch: 4,
            commit: b"commit".to_vec()
        }
    );
    let w = frame(
        json!({ "type": "call_e2ee_welcome", "call": "ca_1", "epoch": 4,
        "welcome": b64(b"welcome") }),
    );
    assert_eq!(
        input_of(&w).unwrap().1,
        Input::Welcome {
            epoch: 4,
            welcome: b"welcome".to_vec()
        }
    );
}

#[test]
fn other_frames_and_undecodable_bytes_make_no_input() {
    let reaction = frame(
        json!({ "type": "call_reaction", "call": "ca_1", "user": "u", "emoji": "x", "ts": 1 }),
    );
    assert!(input_of(&reaction).is_none());
    let bad = frame(
        json!({ "type": "call_e2ee_commit", "call": "ca_1", "epoch": 4,
        "commit": "not base64!" }),
    );
    assert!(input_of(&bad).is_none());
    // Padding is not base64url without padding.
    assert!(unb64("AQI=").is_none());
    assert_eq!(unb64("AQI"), Some(vec![1, 2]));
}

#[test]
fn bodies_carry_the_bytes_as_base64url() {
    let c = OutgoingCommit {
        epoch: 7,
        commit: vec![0xfb, 0xff],
        welcome: Some(vec![0xfe]),
        welcome_to: vec!["de_b".into(), "guest:cg_kit".into()],
    };
    let body = commit_body(&c);
    assert_eq!(body.epoch, 7);
    assert_eq!(body.commit, "-_8");
    assert_eq!(body.welcome.as_deref(), Some("_g"));
    assert_eq!(body.welcome_to, vec!["de_b", "guest:cg_kit"]);
    let none = commit_body(&OutgoingCommit {
        welcome: None,
        welcome_to: vec![],
        ..c
    });
    let json = serde_json::to_value(&none).unwrap();
    assert!(json.get("welcome").is_none() && json.get("welcome_to").is_none());
    assert_eq!(group_body(&[1; 16]).group_id, b64(&[1; 16]));
    assert_eq!(key_package_body(&[2, 3]).key_package, "AgM");
}

#[test]
fn the_join_answers_group_is_checked_for_suite_and_length() {
    let e = |suite: &str, group: &str| p::CallE2ee {
        suite: suite.into(),
        group_id: group.into(),
        epoch: 0,
    };
    assert_eq!(group_id(&e(SUITE_NAME, &b64(&[5; 16]))), Some(vec![5; 16]));
    assert_eq!(
        group_id(&e("mls1-0x0002+sframe-0x0004", &b64(&[5; 16]))),
        None
    );
    assert_eq!(group_id(&e(SUITE_NAME, &b64(&[5; 15]))), None);
}

#[test]
fn the_call_objects_roster_keeps_guests_and_missing_keys() {
    let call: p::Call = serde_json::from_value(json!({
        "id": "ca_1", "conversation": "c", "kind": "meeting",
        "roster": [
            { "user": "u_alice", "device": "de_a", "identity_key": b64(&[1; 32]) },
            { "user": "guest:cg_kit", "device": "guest:cg_kit", "identity_key": b64(&[2; 32]) },
            { "user": "u_bob", "device": "de_b" }
        ]
    }))
    .unwrap();
    assert_eq!(
        roster(&call),
        vec![
            RosterDevice {
                user: "u_alice".into(),
                device: "de_a".into(),
                identity_key: Some(vec![1; 32])
            },
            RosterDevice {
                user: "guest:cg_kit".into(),
                device: "guest:cg_kit".into(),
                identity_key: Some(vec![2; 32])
            },
            RosterDevice {
                user: "u_bob".into(),
                device: "de_b".into(),
                identity_key: None
            },
        ]
    );
}

#[test]
fn a_page_of_commits_is_an_input_and_a_broken_one_is_a_gap() {
    let page = |commit: &str| p::CallE2eeCommits {
        commits: vec![p::CallE2eeCommitEntry {
            epoch: 3,
            commit: commit.into(),
        }],
    };
    assert_eq!(
        commits_input(&page(&b64(b"x"))),
        Input::Commits(CommitsAfter::Commits(vec![(3, b"x".to_vec())]))
    );
    assert_eq!(
        commits_input(&page("***")),
        Input::Commits(CommitsAfter::Gone)
    );
}
