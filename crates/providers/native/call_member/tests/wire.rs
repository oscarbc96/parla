//! The protocol mapping of the engine's inputs and effects (P§9.5.3).

use call_crypto::SUITE_NAME;
use native_call_member::wire::{
    b64, commit_body, commits_input, group_body, group_id, input_of, key_package_body, roster_of,
    unb64,
};
use native_call_member::{CommitsAfter, Input, OutgoingCommit, RosterDevice};
use protocol as p;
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
fn the_group_reset_event_becomes_an_input() {
    let f = frame(json!({ "type": "call_e2ee_group", "call": "ca_1", "group_id": b64(&[4; 16]) }));
    let (call, input) = input_of(&f).unwrap();
    assert_eq!(call, "ca_1");
    assert_eq!(
        input,
        Input::GroupReset {
            group_id: vec![4; 16]
        }
    );
    // An id that is not sixteen bytes, or not base64url, makes nothing.
    let short =
        frame(json!({ "type": "call_e2ee_group", "call": "ca_1", "group_id": b64(&[4; 8]) }));
    assert!(input_of(&short).is_none());
    let bad = frame(json!({ "type": "call_e2ee_group", "call": "ca_1", "group_id": "no pad=" }));
    assert!(input_of(&bad).is_none());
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
    assert_eq!(group_body(&[1; 16], None).group_id, b64(&[1; 16]));
    assert_eq!(group_body(&[1; 16], None).replaces, None);
    let reset = group_body(&[2; 16], Some(&[1; 16]));
    assert_eq!(reset.group_id, b64(&[2; 16]));
    assert_eq!(reset.replaces, Some(b64(&[1; 16])));
    // The first claim leaves `replaces` off the wire.
    let json = serde_json::to_value(group_body(&[1; 16], None)).unwrap();
    assert!(json.get("replaces").is_none(), "{json}");
    let json = serde_json::to_value(&reset).unwrap();
    assert_eq!(json["replaces"], b64(&[1; 16]));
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
        roster_of(&call.roster),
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
        group_id: String::new(),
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

#[test]
fn a_page_that_names_the_group_carries_its_id() {
    let named = |id: String| p::CallE2eeCommits {
        commits: vec![],
        group_id: id,
    };
    assert_eq!(
        commits_input(&named(b64(&[5; 16]))),
        Input::Commits(CommitsAfter::Page {
            group_id: vec![5; 16],
            commits: vec![]
        })
    );
    // An older server names none; a malformed id is none.
    for id in ["", "***", &b64(&[5; 4])] {
        assert_eq!(
            commits_input(&named(id.to_owned())),
            Input::Commits(CommitsAfter::Commits(vec![]))
        );
    }
    let body = serde_json::to_vec(&json!({ "commits": [], "group_id": b64(&[6; 16]) })).unwrap();
    assert!(matches!(
        native_call_member::wire::fetch_result(200, &body),
        Input::Commits(CommitsAfter::Page { .. })
    ));
    let old = serde_json::to_vec(&json!({ "commits": [] })).unwrap();
    assert_eq!(
        native_call_member::wire::fetch_result(200, &old),
        Input::Commits(CommitsAfter::Commits(vec![]))
    );
}

fn err(code: &str, detail: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({ "error": { "code": code, "message": "m", "detail": detail } }))
        .unwrap()
}

#[test]
fn http_answers_map_to_inputs() {
    use native_call_member::wire::{
        claim_result, commit_result, failure_of, fetch_result, key_package_result,
    };
    use native_call_member::{CommitAnswer, CommitsAfter, GroupClaim, RequestFailure};
    use std::time::Duration;
    assert_eq!(
        commit_result(204, &[]),
        Input::CommitAnswer(CommitAnswer::Accepted)
    );
    assert_eq!(
        commit_result(409, &err("conflict", json!({ "epoch": 7 }))),
        Input::CommitAnswer(CommitAnswer::Moved { epoch: 7 })
    );
    // A 409 with no epoch is not a lost race: nothing to fetch, nothing to retry.
    assert_eq!(
        commit_result(409, &err("conflict", json!({}))),
        Input::CommitFailed(RequestFailure::Permanent)
    );
    for code in [400, 403, 404, 413] {
        assert_eq!(failure_of(code, &[]), RequestFailure::Permanent, "{code}");
    }
    for code in [500, 502, 503, 504] {
        assert_eq!(failure_of(code, &[]), RequestFailure::Transient, "{code}");
    }
    assert_eq!(
        failure_of(429, &err("rate_limited", json!({ "retry_after_s": 7 }))),
        RequestFailure::RateLimited {
            retry_after: Duration::from_secs(7)
        }
    );
    // No hint, or a silly one: one second, at most a minute.
    assert_eq!(
        failure_of(429, &[]),
        RequestFailure::RateLimited {
            retry_after: Duration::from_secs(1)
        }
    );
    assert_eq!(
        failure_of(429, &err("rate_limited", json!({ "retry_after_s": 1e12 }))),
        RequestFailure::RateLimited {
            retry_after: Duration::from_secs(60)
        }
    );
    assert_eq!(fetch_result(410, &[]), Input::Commits(CommitsAfter::Gone));
    assert_eq!(
        fetch_result(200, b"not json"),
        Input::FetchFailed(RequestFailure::Transient)
    );
    assert_eq!(
        fetch_result(403, &[]),
        Input::FetchFailed(RequestFailure::Permanent)
    );
    assert_eq!(
        claim_result(204, &[]),
        Input::GroupClaimed(GroupClaim::Created)
    );
    assert_eq!(
        claim_result(409, &err("conflict", json!({ "epoch": 2 }))),
        Input::GroupClaimed(GroupClaim::Taken { epoch: 2 })
    );
    assert_eq!(
        claim_result(503, &[]),
        Input::ClaimFailed(RequestFailure::Transient)
    );
    assert_eq!(key_package_result(202, &[]), None);
    assert_eq!(
        key_package_result(403, &[]),
        Some(Input::KeyPackageFailed(RequestFailure::Permanent))
    );
}

#[test]
fn base64_is_strict_like_the_servers() {
    assert_eq!(unb64("AQID"), Some(vec![1, 2, 3]));
    assert_eq!(unb64(" AQID"), None, "no whitespace");
    assert_eq!(unb64("AQID\n"), None);
    assert_eq!(unb64("AQI="), None, "no padding");
    assert_eq!(unb64("AQ+/"), None, "the url alphabet");
}

#[test]
fn a_zero_rekey_interval_is_refused() {
    use call_crypto::{CallContext, DeviceKey};
    use native_call_member::{Config, ConfigError, MemberState};
    use std::time::Duration;
    let cfg = |rekey_every| Config {
        device: DeviceKey::generate().unwrap(),
        user_id: "u_a".into(),
        device_id: "de_a".into(),
        context: CallContext {
            org_id: "o".into(),
            call_id: "c".into(),
            server_url: "https://x".into(),
        },
        group_id: vec![0; 16],
        claim_group: true,
        rekey_every,
        webinar: None,
    };
    assert!(matches!(
        MemberState::new(cfg(Some(Duration::ZERO))),
        Err(ConfigError::ZeroRekey)
    ));
    assert!(MemberState::new(cfg(Some(Duration::from_secs(1)))).is_ok());
    assert!(MemberState::new(cfg(None)).is_ok());
}

#[test]
fn the_attendee_list_is_a_json_array_of_user_ids() {
    use native_call_member::RequestFailure as F;
    use native_call_member::wire::audience_result;
    assert_eq!(
        audience_result(200, br#"["u_a","guest:g_1"]"#),
        Input::Audience(vec!["u_a".into(), "guest:g_1".into()])
    );
    assert_eq!(audience_result(200, b"[]"), Input::Audience(vec![]));
    for bad in [&b""[..], b"{}", b"[1]"] {
        assert_eq!(
            audience_result(200, bad),
            Input::AudienceFailed(F::Transient)
        );
    }
    assert_eq!(audience_result(0, b""), Input::AudienceFailed(F::Transient));
    assert_eq!(
        audience_result(403, b"{}"),
        Input::AudienceFailed(F::Permanent)
    );
}
