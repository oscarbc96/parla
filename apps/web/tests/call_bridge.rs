//! The call module's seam, in the parts that need no browser: module state to
//! reports, the late callbacks of an old call, what a request answers, the
//! frames of the key events, the join as the module's config, the video
//! layout and the fallback ladder.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use domain::{
    CallE2eeJoin, CallKeyDelivery, CallKeyEvent, CallRole, CallRosterDevice, CommitAnswer,
    CommitsAfter, GroupClaim, KeyFailure, OutgoingCommit, RelayCallJoin, RelayTransport,
    RelayTransportKind, SecretText,
};
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use native_call_member::wire;
use parla_web::call_bridge::{
    self, Fallback, ModuleState, StateRelay, Tracker, claim_answer, commit_answer, commits_answer,
    event_frame, fallback, key_package_answer, layout_json, module_config, parse_commit,
    parse_key_package, rejoin_body,
};
use parla_web::{CallId, CallReport, VideoTile};
use zeroize::Zeroizing;

fn state(e2ee: &str, media: &str, mic: bool, camera: bool) -> String {
    format!(
        r#"{{"e2ee":"{e2ee}","epoch":1,"media":"{media}","mic":{mic},"camera":{camera},
        "rejoining":false,"failure":null,"retry_at_ms":null,"unknown_devices":0,
        "key_changed":[],"peers":[],"safety":null}}"#
    )
}

fn reports(tracker: &mut Tracker, json: &str) -> Vec<CallReport> {
    tracker.step(&ModuleState::parse(json).expect("state"))
}

#[test]
fn module_state_maps_to_reports() {
    // (state sequence, reports each step makes)
    let mut t = Tracker::new();
    let step = |t: &mut Tracker, e: &str, m: &str, mic, cam| reports(t, &state(e, m, mic, cam));
    assert_eq!(step(&mut t, "claiming", "connecting", true, false), vec![]);
    assert_eq!(step(&mut t, "joining", "up", true, false), vec![]);
    // Media flows and the group is entered: the call is up, once.
    assert_eq!(
        step(&mut t, "active", "up", true, false),
        vec![CallReport::Connected]
    );
    assert_eq!(step(&mut t, "active", "up", true, false), vec![]);
    // The module turned the camera on, then the microphone off.
    assert_eq!(
        step(&mut t, "active", "up", true, true),
        vec![CallReport::Media {
            mic: true,
            camera: true
        }]
    );
    assert_eq!(
        step(&mut t, "active", "up", false, true),
        vec![CallReport::Media {
            mic: false,
            camera: true
        }]
    );
    // The link was lost: the module rejoins on its own, nothing to say.
    assert_eq!(step(&mut t, "active", "lost", false, true), vec![]);
    assert_eq!(step(&mut t, "active", "up", false, true), vec![]);
    // It could not: the call failed, once.
    let failed = step(&mut t, "active", "failed", false, true);
    assert!(
        matches!(failed.as_slice(), [CallReport::Failed(_)]),
        "{failed:?}"
    );
    assert_eq!(step(&mut t, "active", "failed", false, true), vec![]);
    assert_eq!(
        step(&mut t, "active", "up", true, true),
        vec![],
        "nothing after the end"
    );
}

#[test]
fn an_engine_failure_a_removal_and_a_leave_end_the_call() {
    let one = |e: &str, m: &str| reports(&mut Tracker::new(), &state(e, m, true, false));
    assert!(matches!(
        one("failed", "up").as_slice(),
        [CallReport::Failed(_)]
    ));
    assert!(matches!(
        one("claiming", "failed").as_slice(),
        [CallReport::Failed(_)]
    ));
    assert_eq!(one("removed", "up"), vec![CallReport::Ended]);
    assert_eq!(one("left", "up"), vec![CallReport::Ended]);
    // A device that joins already muted says so right after connecting.
    let mut t = Tracker::new();
    assert_eq!(
        reports(&mut t, &state("active", "up", false, false)),
        vec![
            CallReport::Connected,
            CallReport::Media {
                mic: false,
                camera: false
            }
        ]
    );
}

#[test]
fn a_state_that_is_not_ours_is_dropped() {
    assert!(ModuleState::parse("not json").is_none());
    assert!(ModuleState::parse("{}").is_none(), "no phase, no state");
    // Unknown fields are the module's to add.
    let s = ModuleState::parse(
        r#"{"e2ee":"active","media":"up","mic":true,"camera":false,"new_thing":1}"#,
    );
    assert!(s.is_some());
}

#[test]
fn old_call_callbacks_are_ignored() {
    let seen: Rc<RefCell<Vec<(CallId, CallReport)>>> = Rc::default();
    let sink = {
        let seen = seen.clone();
        Box::new(move |c, r| seen.borrow_mut().push((c, r))) as Box<dyn Fn(CallId, CallReport)>
    };
    let old = StateRelay::new(CallId::new(1), sink);
    assert!(old.on_state(&state("active", "up", true, false)).is_some());
    assert_eq!(
        *seen.borrow(),
        vec![(CallId::new(1), CallReport::Connected)]
    );
    // The call is left: whatever the module says late is for nobody.
    old.close();
    assert!(
        old.on_state(&state("active", "failed", true, false))
            .is_none()
    );
    old.on_state(&state("removed", "up", true, false));
    assert_eq!(seen.borrow().len(), 1);
}

#[test]
fn a_relay_may_be_called_back_from_its_own_sink() {
    // The module may call back synchronously: nothing is borrowed while the
    // sink runs, so the sink can close the relay.
    let relay: Rc<RefCell<Option<Rc<StateRelay>>>> = Rc::default();
    let sink = {
        let relay = relay.clone();
        Box::new(move |_, r: CallReport| {
            if matches!(r, CallReport::Connected)
                && let Some(re) = relay.borrow().as_ref()
            {
                re.close();
                re.on_state(&state("active", "up", true, true));
            }
        }) as Box<dyn Fn(CallId, CallReport)>
    };
    let r = Rc::new(StateRelay::new(CallId::new(2), sink));
    *relay.borrow_mut() = Some(r.clone());
    r.on_state(&state("active", "up", true, false));
}

#[test]
fn the_fallback_ladder() {
    assert_eq!(
        fallback(Some("https://h.example.test/live-call/c1".into())),
        Fallback::Tab("https://h.example.test/live-call/c1".into())
    );
    assert_eq!(fallback(None), Fallback::Failed);
    // Only a web address is opened: never a script or an app's own scheme.
    assert_eq!(
        fallback(Some("javascript:alert(1)".into())),
        Fallback::Failed
    );
    assert_eq!(
        fallback(Some("fake-app://open/c1".into())),
        Fallback::Failed
    );
    assert_eq!(fallback(Some("".into())), Fallback::Failed);
}

fn status(a: &call_bridge::Answer) -> u16 {
    a.status
}

#[test]
fn answers_decode_in_the_modules_own_wire_mapping() {
    use native_call_member::engine::{CommitAnswer as C, GroupClaim as G, Input};
    // claim
    let a = claim_answer(Ok(GroupClaim::Created));
    assert!(matches!(
        wire::claim_result(status(&a), a.body.as_bytes()),
        Input::GroupClaimed(G::Created)
    ));
    let a = claim_answer(Ok(GroupClaim::Taken { epoch: 7 }));
    assert!(matches!(
        wire::claim_result(status(&a), a.body.as_bytes()),
        Input::GroupClaimed(G::Taken { epoch: 7 })
    ));
    // commit
    let a = commit_answer(Ok(CommitAnswer::Accepted));
    assert!(matches!(
        wire::commit_result(status(&a), a.body.as_bytes()),
        Input::CommitAnswer(C::Accepted)
    ));
    let a = commit_answer(Ok(CommitAnswer::Moved { epoch: 3 }));
    assert!(matches!(
        wire::commit_result(status(&a), a.body.as_bytes()),
        Input::CommitAnswer(C::Moved { epoch: 3 })
    ));
    // key package
    let a = key_package_answer(Ok(()));
    assert!(wire::key_package_result(status(&a), a.body.as_bytes()).is_none());
    // commits
    let a = commits_answer(Ok(CommitsAfter::Commits(vec![(2, vec![1, 2, 3])])));
    assert_eq!(a.status, 200);
    assert!(matches!(
        wire::fetch_result(a.status, a.body.as_bytes()),
        Input::Commits(native_call_member::engine::CommitsAfter::Commits(c)) if c == vec![(2, vec![1, 2, 3])]
    ));
    let a = commits_answer(Ok(CommitsAfter::Page {
        group_id: vec![7; 16],
        commits: vec![(2, vec![1, 2, 3])],
    }));
    assert!(matches!(
        wire::fetch_result(a.status, a.body.as_bytes()),
        Input::Commits(native_call_member::engine::CommitsAfter::Page { group_id, commits })
            if group_id == vec![7; 16] && commits == vec![(2, vec![1, 2, 3])]
    ));
    let a = commits_answer(Ok(CommitsAfter::Gone));
    assert!(matches!(
        wire::fetch_result(a.status, a.body.as_bytes()),
        Input::Commits(native_call_member::engine::CommitsAfter::Gone)
    ));
}

#[test]
fn failures_keep_their_class() {
    use native_call_member::engine::RequestFailure as F;
    let a = claim_answer(Err(KeyFailure::Transient));
    assert!(matches!(
        wire::failure_of(a.status, a.body.as_bytes()),
        F::Transient
    ));
    let a = commit_answer(Err(KeyFailure::Permanent));
    assert!(matches!(
        wire::failure_of(a.status, a.body.as_bytes()),
        F::Permanent
    ));
    let a = commits_answer(Err(KeyFailure::RateLimited {
        retry_after: std::time::Duration::from_secs(4),
    }));
    assert_eq!(a.status, 429);
    assert!(matches!(
        wire::failure_of(a.status, a.body.as_bytes()),
        F::RateLimited { retry_after } if retry_after == std::time::Duration::from_secs(4)
    ));
    // Not a conflict without the epoch: a refusal for good.
    let a = key_package_answer(Err(KeyFailure::Permanent));
    assert!(wire::key_package_result(a.status, a.body.as_bytes()).is_some());
}

fn engine_commit(c: &OutgoingCommit) -> native_call_member::OutgoingCommit {
    native_call_member::OutgoingCommit {
        epoch: c.epoch,
        commit: c.commit.clone(),
        welcome: c.welcome.clone(),
        welcome_to: c.welcome_to.iter().map(|d| d.to_string()).collect(),
    }
}

#[test]
fn request_bodies_are_read_back_into_what_the_delivery_takes() {
    let kp = wire::key_package_body(&[9, 8, 7]);
    let body = serde_json::to_string(&kp).unwrap();
    assert_eq!(parse_key_package(&body), Some(vec![9, 8, 7]));
    assert_eq!(parse_key_package("{}"), None);
    assert_eq!(parse_key_package(r#"{"key_package":"***"}"#), None);

    let c = OutgoingCommit {
        epoch: 4,
        commit: vec![1, 2],
        welcome: Some(vec![3]),
        welcome_to: vec![Arc::from("de_1"), Arc::from("guest:g")],
    };
    let body = serde_json::to_string(&wire::commit_body(&engine_commit(&c))).unwrap();
    assert_eq!(parse_commit(&body), Some(c));
    let none = OutgoingCommit {
        epoch: 0,
        commit: vec![5],
        welcome: None,
        welcome_to: vec![],
    };
    let body = serde_json::to_string(&wire::commit_body(&engine_commit(&none))).unwrap();
    assert_eq!(parse_commit(&body), Some(none));
    assert_eq!(parse_commit("[]"), None);
}

#[test]
fn key_events_become_the_frames_the_module_reads() {
    use protocol::Ephemeral;
    let ev = CallKeyEvent::Commit {
        epoch: 5,
        commit: vec![1, 2, 3],
    };
    let call_bridge::Frame::Commit(json) = event_frame("k1", &ev) else {
        panic!("a commit frame")
    };
    let f: Ephemeral = serde_json::from_str(&json).unwrap();
    let (call, input) = wire::input_of(&f).expect("a frame the module reads");
    assert_eq!(call, "k1");
    assert!(matches!(
        input,
        native_call_member::engine::Input::Commit { epoch: 5, commit } if commit == vec![1, 2, 3]
    ));

    let ev = CallKeyEvent::Welcome {
        epoch: 6,
        welcome: vec![4],
    };
    let call_bridge::Frame::Welcome(json) = event_frame("k1", &ev) else {
        panic!("a welcome frame")
    };
    let f: Ephemeral = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        wire::input_of(&f),
        Some((
            "k1",
            native_call_member::engine::Input::Welcome { epoch: 6, .. }
        ))
    ));

    let ev = CallKeyEvent::KeyPackage {
        user: "u2".into(),
        device: "de_2".into(),
        key_package: vec![7, 7],
        identity_key: Some(vec![1; 32]),
    };
    let call_bridge::Frame::KeyPackage(json) = event_frame("k1", &ev) else {
        panic!("a key package frame")
    };
    let f: Ephemeral = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        wire::input_of(&f),
        Some(("k1", native_call_member::engine::Input::KeyPackage { identity_key: Some(k), .. })) if k == vec![1; 32]
    ));

    let ev = CallKeyEvent::Roster(vec![CallRosterDevice {
        user: "u2".into(),
        device: "de_2".into(),
        identity_key: Some(vec![2; 32]),
    }]);
    let call_bridge::Frame::Roster(json) = event_frame("k1", &ev) else {
        panic!("a roster")
    };
    let entries: Vec<protocol::CallRosterEntry> = serde_json::from_str(&json).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].device, "de_2");
    assert_eq!(
        wire::unb64(entries[0].identity_key.as_deref().unwrap()),
        Some(vec![2; 32])
    );

    let ev = CallKeyEvent::GroupReset {
        group_id: vec![3; 16],
    };
    let call_bridge::Frame::GroupReset(json) = event_frame("k1", &ev) else {
        panic!("a group reset frame")
    };
    let f: Ephemeral = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        wire::input_of(&f),
        Some(("k1", native_call_member::engine::Input::GroupReset { group_id })) if group_id == vec![3; 16]
    ));

    assert!(matches!(
        event_frame("k1", &CallKeyEvent::Resync),
        call_bridge::Frame::Resync
    ));
    // A webinar's attendee list changed: the module asks for it again.
    assert!(matches!(
        event_frame("k1", &CallKeyEvent::Audience),
        call_bridge::Frame::Audience
    ));
}

#[test]
fn the_attendee_list_is_answered_as_the_module_reads_it() {
    let a = call_bridge::audience_answer(Ok(vec!["u5".into(), "guest:g1".into()]));
    assert_eq!(a.status, 200);
    let ids: Vec<String> = serde_json::from_str(&a.body).unwrap();
    assert_eq!(ids, ["u5", "guest:g1"]);
    // No list is no answer: the module removes nobody and asks again.
    let a = call_bridge::audience_answer(Err(domain::ProviderError::Unsupported));
    assert_eq!(a.status, 503);
}

#[test]
fn the_config_names_the_webinar_role() {
    // A meeting has none.
    assert!(module_config(&join(3, true)).unwrap()["role"].is_null());
    for (role, name) in [
        (CallRole::Host, "host"),
        (CallRole::Panelist, "panelist"),
        (CallRole::Attendee, "attendee"),
    ] {
        let mut j = join(3, true);
        j.e2ee.as_mut().unwrap().webinar = Some(role);
        assert_eq!(module_config(&j).unwrap()["role"], name);
    }
}

struct Delivery;

impl CallKeyDelivery for Delivery {
    fn create_group(
        &self,
        _: Vec<u8>,
        _: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GroupClaim, KeyFailure>> {
        Box::pin(async { Ok(GroupClaim::Created) })
    }
    fn send_key_package(&self, _: Vec<u8>) -> BoxFuture<'static, Result<(), KeyFailure>> {
        Box::pin(async { Ok(()) })
    }
    fn send_commit(
        &self,
        _: OutgoingCommit,
    ) -> BoxFuture<'static, Result<CommitAnswer, KeyFailure>> {
        Box::pin(async { Ok(CommitAnswer::Accepted) })
    }
    fn commits_after(&self, _: u64) -> BoxFuture<'static, Result<CommitsAfter, KeyFailure>> {
        Box::pin(async { Ok(CommitsAfter::Gone) })
    }
    fn events(&self) -> BoxStream<'static, CallKeyEvent> {
        Box::pin(futures::stream::empty())
    }
}

fn join(epoch: u64, with_e2ee: bool) -> RelayCallJoin {
    RelayCallJoin {
        call_id: "k1".into(),
        user_id: "u1".into(),
        transports: vec![
            RelayTransport {
                kind: RelayTransportKind::WebTransport,
                url: "https://m.example.test/v1/media/k1".into(),
                ticket: SecretText::new("t1"),
            },
            RelayTransport {
                kind: RelayTransportKind::WebSocket,
                url: "wss://m.example.test/v1/media/k1".into(),
                ticket: SecretText::new("t2"),
            },
        ],
        max_bitrate_kbps: 900,
        reconnect_close_codes: vec![],
        e2ee: with_e2ee.then(|| CallE2eeJoin {
            group_id: vec![0xAB; 16],
            epoch,
            org_id: "o1".into(),
            server_url: "https://m.example.test".into(),
            user_id: "u1".into(),
            device_id: "de_1".into(),
            device_key: Zeroizing::new([7; 32]),
            roster: vec![CallRosterDevice {
                user: "u2".into(),
                device: "de_2".into(),
                identity_key: Some(vec![2; 32]),
            }],
            pins: vec![],
            delivery: Arc::new(Delivery),
            webinar: None,
        }),
        role: CallRole::Panelist,
        signals: None,
    }
}

#[test]
fn the_join_becomes_the_modules_config_without_the_key() {
    let cfg = module_config(&join(0, true)).expect("a config");
    assert_eq!(cfg["call"], "k1");
    assert_eq!(cfg["user"], "u1");
    assert_eq!(cfg["device"], "de_1");
    assert_eq!(cfg["org"], "o1");
    assert_eq!(cfg["serverUrl"], "https://m.example.test");
    assert_eq!(cfg["groupId"], wire::b64(&[0xAB; 16]));
    assert_eq!(cfg["relayUser"], "u1");
    assert_eq!(cfg["bitrateKbps"], 900);
    // A new group: this device asks to create it.
    assert_eq!(cfg["claim"], true);
    assert_eq!(cfg["transports"][0]["kind"], "webtransport");
    assert_eq!(cfg["transports"][1]["kind"], "websocket");
    assert_eq!(cfg["transports"][0]["ticket"], "t1");
    assert_eq!(cfg["roster"][0]["device"], "de_2");
    // The key never goes through JSON: the glue hands it over as bytes.
    let text = cfg.to_string();
    assert!(!text.contains("deviceKey") && !text.contains("device_key"));
    // The module reads it.
    let json = serde_json::to_string(&cfg).unwrap();
    assert!(json.contains("groupId"));
    // An existing group is joined, not claimed.
    assert_eq!(module_config(&join(3, true)).unwrap()["claim"], false);
    // No end-to-end encryption: never joined in the clear.
    assert!(module_config(&join(0, false)).is_none());
}

#[test]
fn a_rejoin_answers_fresh_transports() {
    let b = rejoin_body(&join(2, true));
    assert_eq!(b["bitrateKbps"], 900);
    assert_eq!(b["transports"].as_array().unwrap().len(), 2);
    assert_eq!(b["transports"][1]["ticket"], "t2");
}

#[test]
fn the_stage_lays_out_tiles_in_one_row_with_a_gap() {
    let rects = |ids: &[&str], w, h, gap, max| -> Vec<(String, f64, f64, f64, f64)> {
        let v: serde_json::Value = serde_json::from_str(&layout_json(ids, w, h, gap, max)).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["x"].as_f64().unwrap(),
                    r["y"].as_f64().unwrap(),
                    r["width"].as_f64().unwrap(),
                    r["height"].as_f64().unwrap(),
                )
            })
            .collect()
    };
    assert!(rects(&[], 400.0, 160.0, 8.0, 284.0).is_empty());
    // One tile never grows past the tile width.
    assert_eq!(
        rects(&["a"], 400.0, 160.0, 8.0, 284.0),
        vec![("a".into(), 0.0, 0.0, 284.0, 160.0)]
    );
    // Two share the row, a gap apart, up to the tile width each.
    let two = rects(&["a", "b"], 400.0, 160.0, 8.0, 284.0);
    assert_eq!(two[0], ("a".into(), 0.0, 0.0, 196.0, 160.0));
    assert_eq!(two[1], ("b".into(), 204.0, 0.0, 196.0, 160.0));
    // Many shrink to fit the row: the last one ends at the edge.
    let four = rects(&["a", "b", "c", "d"], 400.0, 160.0, 8.0, 284.0);
    assert_eq!(four[3], ("d".into(), 306.0, 0.0, 94.0, 160.0));
    // No room (or not even a gap's worth), nothing to lay out.
    assert!(rects(&["a"], 0.0, 0.0, 8.0, 284.0).is_empty());
    assert!(rects(&["a"], 400.0, -3.0, 8.0, 284.0).is_empty());
    assert!(rects(&["a", "b", "c"], 10.0, 160.0, 8.0, 284.0).is_empty());
}

#[test]
fn the_tiles_name_whose_camera_they_are() {
    let json = r#"{"e2ee":"active","epoch":1,"media":"up","mic":true,"camera":true,
        "peers":[{"id":"s1","keys":"ok","video":true,"user":"u2"},
                 {"id":"s2","keys":"ok","video":false,"user":"u3"},
                 {"id":"s3","keys":"ok","video":true}]}"#;
    let s = ModuleState::parse(json).unwrap();
    assert_eq!(s.video_ids(), vec!["self", "s1", "s3"]);
    assert_eq!(
        s.video_tiles(),
        vec![
            VideoTile {
                id: "self".into(),
                user: None
            },
            VideoTile {
                id: "s1".into(),
                user: Some("u2".into())
            },
            VideoTile {
                id: "s3".into(),
                user: None
            },
        ]
    );
}

#[test]
fn the_claim_body_carries_the_id_and_the_one_it_replaces() {
    use call_bridge::parse_claim;
    let first = serde_json::to_string(&wire::group_body(&[1; 16], None)).unwrap();
    assert_eq!(parse_claim(&first), Some((vec![1; 16], None)));
    let reset = serde_json::to_string(&wire::group_body(&[2; 16], Some(&[1; 16]))).unwrap();
    assert_eq!(parse_claim(&reset), Some((vec![2; 16], Some(vec![1; 16]))));
    assert_eq!(parse_claim("{}"), None);
    assert_eq!(parse_claim(r#"{"group_id":"AQ","replaces":7}"#), None);
}
