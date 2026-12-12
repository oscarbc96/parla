//! The host-facing adapter: what a host's answers become for the engine, and what the engine's
//! effects become for the host.

use std::time::Duration;

use call_crypto::{CallContext, DeviceKey};
use native_call_member::port::{Action, Host, Notice, Port, Request, input_of_host};
use native_call_member::{
    CommitAnswer, CommitsAfter, Config, Effect, GroupClaim, Input, RequestFailure,
};
use serde_json::json;

use crate::support::{CALL, ORG, SERVER, error_body, secs};

fn config(claim: bool) -> Config {
    Config {
        device: DeviceKey::generate().unwrap(),
        user_id: "u_ana".into(),
        device_id: "de_a".into(),
        context: CallContext {
            org_id: ORG.into(),
            call_id: CALL.into(),
            server_url: SERVER.into(),
        },
        group_id: vec![7; 16],
        claim_group: claim,
        rekey_every: Some(secs(3600)),
        webinar: false,
    }
}

fn epoch_body(epoch: u64) -> Vec<u8> {
    error_body("conflict", json!({ "epoch": epoch }))
}

#[test]
fn host_answers_map_to_inputs() {
    let claim = |status, body: &[u8]| input_of_host(&Host::Claim { status, body });
    assert_eq!(
        claim(204, b""),
        Some(Input::GroupClaimed(GroupClaim::Created))
    );
    assert_eq!(
        claim(409, &epoch_body(3)),
        Some(Input::GroupClaimed(GroupClaim::Taken { epoch: 3 }))
    );
    assert_eq!(
        claim(409, b""),
        Some(Input::ClaimFailed(RequestFailure::Permanent))
    );
    assert_eq!(
        claim(0, b""),
        Some(Input::ClaimFailed(RequestFailure::Transient))
    );

    let kp = |status, body: &[u8]| input_of_host(&Host::KeyPackageSent { status, body });
    assert_eq!(kp(202, b""), None);
    assert_eq!(
        kp(503, b""),
        Some(Input::KeyPackageFailed(RequestFailure::Transient))
    );
    assert_eq!(
        kp(403, b""),
        Some(Input::KeyPackageFailed(RequestFailure::Permanent))
    );

    let commit = |status, body: &[u8]| input_of_host(&Host::CommitPosted { status, body });
    assert_eq!(
        commit(204, b""),
        Some(Input::CommitAnswer(CommitAnswer::Accepted))
    );
    assert_eq!(
        commit(409, &epoch_body(5)),
        Some(Input::CommitAnswer(CommitAnswer::Moved { epoch: 5 }))
    );
    assert_eq!(
        commit(
            429,
            &error_body("rate_limited", json!({ "retry_after_s": 2 }))
        ),
        Some(Input::CommitFailed(RequestFailure::RateLimited {
            retry_after: Duration::from_secs(2)
        }))
    );

    let fetch = |status, body: &[u8]| input_of_host(&Host::CommitsAfter { status, body });
    assert_eq!(fetch(410, b""), Some(Input::Commits(CommitsAfter::Gone)));
    let page = json!({ "commits": [{ "epoch": 1, "commit": "AQID" }] }).to_string();
    assert_eq!(
        fetch(200, page.as_bytes()),
        Some(Input::Commits(CommitsAfter::Commits(vec![(
            1,
            vec![1, 2, 3]
        )])))
    );
    assert_eq!(
        fetch(200, b"not json"),
        Some(Input::FetchFailed(RequestFailure::Transient))
    );

    assert_eq!(input_of_host(&Host::Resync), Some(Input::Resync));
    assert_eq!(input_of_host(&Host::Wake), Some(Input::Wake));
    assert_eq!(input_of_host(&Host::Retry), Some(Input::Retry));
    assert_eq!(input_of_host(&Host::Leave), Some(Input::Leave));
    assert_eq!(
        input_of_host(&Host::Commit {
            epoch: 2,
            commit: vec![9]
        }),
        Some(Input::Commit {
            epoch: 2,
            commit: vec![9]
        })
    );
    assert_eq!(
        input_of_host(&Host::Welcome {
            epoch: 2,
            welcome: vec![8]
        }),
        Some(Input::Welcome {
            epoch: 2,
            welcome: vec![8]
        })
    );
}

#[test]
fn a_taken_claim_carries_the_servers_epoch_and_the_device_asks_to_be_added() {
    let mut port = Port::new(config(true)).unwrap();
    let first = port.begin(secs(0));
    assert!(first.iter().any(|a| matches!(
        a,
        Action::Request(Request::ClaimGroup { group_id, replaces: None }) if group_id == &vec![7u8; 16]
    )));
    // Another device was faster; the server says the group is at epoch 4. The input the
    // engine gets names that epoch, and this device asks to be added with a key package.
    let taken = Host::Claim {
        status: 409,
        body: &epoch_body(4),
    };
    assert_eq!(
        input_of_host(&taken),
        Some(Input::GroupClaimed(GroupClaim::Taken { epoch: 4 }))
    );
    let next = port.handle(secs(1), taken);
    assert!(
        next.iter()
            .any(|a| matches!(a, Action::Request(Request::SendKeyPackage(_)))),
        "{next:?}"
    );
}

#[test]
fn clear_keys_resets_before_new_keys_install() {
    // Two engines make two epochs' keys; the effects are the engine's order, with stale keys
    // in front of a ClearKeys.
    fn keys() -> Box<call_crypto::EpochKeys> {
        let mut s = native_call_member::MemberState::new(config(true)).unwrap();
        native_call_member::step(&mut s, secs(0), Input::Begin);
        for e in native_call_member::step(&mut s, secs(0), Input::GroupClaimed(GroupClaim::Created))
        {
            if let Effect::Keys(k) = e {
                return k;
            }
        }
        panic!("a created group gives keys");
    }
    let (stale, fresh) = (keys(), keys());
    let actions = Port::actions(vec![
        Effect::Keys(stale),
        Effect::ClearKeys,
        Effect::Rejoining,
        Effect::Keys(fresh),
    ]);
    let order: Vec<&str> = actions
        .iter()
        .map(|a| match a {
            Action::ResetKeys => "reset",
            Action::InstallKeys(_) => "install",
            Action::Notice(Notice::Rejoining) => "rejoining",
            _ => "other",
        })
        .collect();
    // The stale keys are never installed; the reset comes first.
    assert_eq!(order, ["reset", "rejoining", "install"]);
}
