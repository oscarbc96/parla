use std::sync::Arc;
use std::time::{Duration, Instant};

use domain::test_support::{cid, conv, uid};
use domain::{
    Bootstrap, Changed, ConversationKind, DndStatus, Effect, Input, LiveCall, LiveCallId, Load,
    Loaded, ProviderCall, ProviderEvent, RING_TIMEOUT, RingEnd, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> (WorkspaceState, Instant) {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    let mut dm = conv("D1", "dm");
    dm.kind = ConversationKind::Direct;
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("C1", "general"), dm],
            members: vec![],
        }),
    );
    s.caps.live_calls = true;
    let t0 = Instant::now();
    reduce(
        &mut s,
        Input::Clock {
            unix: 1000,
            mono: t0,
        },
    );
    (s, t0)
}

fn hid(s: &str) -> LiveCallId {
    LiveCallId(Arc::from(s))
}
fn live_call(c: &str, id: &str, who: &[&str]) -> LiveCall {
    LiveCall {
        id: hid(id),
        conversation: cid(c),
        participants: who.iter().map(|u| uid(u)).collect(),
        started: 900,
        created_by: Some(uid("other")),
        is_dm: c.starts_with('D'),
        webinar: None,
        thread: None,
        invited: Default::default(),
        declined: Default::default(),
    }
}
fn ev(s: &mut WorkspaceState, e: ProviderEvent) -> Vec<Effect> {
    reduce(s, Input::Provider(e))
}
fn ring_ev(c: &str) -> ProviderEvent {
    ProviderEvent::LiveCallRing {
        conversation: cid(c),
        live_call: hid("H1"),
        from: uid("other"),
    }
}
fn starts(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::StartRing(_)))
        .count()
}
fn stops(fx: &[Effect]) -> Vec<RingEnd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::StopRing { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect()
}

#[test]
fn channel_live_call_upserts_and_ends() {
    let (mut s, _) = state();
    let fx = ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a"])),
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::LiveCalls)))
    );
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a", "b"])),
    );
    assert_eq!(s.live_calls[&cid("C1")].participants.len(), 2);
    ev(
        &mut s,
        ProviderEvent::LiveCallEnded {
            conversation: cid("C1"),
            id: hid("H1"),
            ended: 1000,
        },
    );
    assert!(s.live_calls.is_empty());
}

#[test]
fn dm_ring_starts_once() {
    let (mut s, _) = state();
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 1);
    assert!(s.ring.is_some());
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
}

#[test]
fn channel_invite_never_rings() {
    let (mut s, _) = state();
    assert_eq!(starts(&ev(&mut s, ring_ev("C1"))), 0);
    assert!(s.ring.is_none());
}

#[test]
fn ring_stops_on_every_exit() {
    type Act = Box<dyn Fn(&mut WorkspaceState, Instant) -> Vec<Effect>>;
    let cases: Vec<(RingEnd, Act)> = vec![
        (
            RingEnd::Answered,
            Box::new(|s, _| reduce(s, Input::JoinLiveCall(cid("D1")))),
        ),
        (
            RingEnd::AnsweredElsewhere,
            Box::new(|s, _| {
                ev(
                    s,
                    ProviderEvent::LiveCallUpdated(live_call("D1", "H1", &["other", "me"])),
                )
            }),
        ),
        (
            RingEnd::Declined,
            Box::new(|s, _| reduce(s, Input::DeclineRing)),
        ),
        (
            RingEnd::Cancelled,
            Box::new(|s, _| {
                ev(
                    s,
                    ProviderEvent::LiveCallRingCancelled {
                        conversation: cid("D1"),
                    },
                )
            }),
        ),
        (
            RingEnd::Ended,
            Box::new(|s, _| {
                ev(
                    s,
                    ProviderEvent::LiveCallEnded {
                        conversation: cid("D1"),
                        id: hid("H1"),
                        ended: 1001,
                    },
                )
            }),
        ),
        (
            RingEnd::TimedOut,
            Box::new(|s, t0| {
                reduce(
                    s,
                    Input::RingTimeout {
                        now: t0 + RING_TIMEOUT,
                    },
                )
            }),
        ),
        (
            RingEnd::Dnd,
            Box::new(|s, _| {
                ev(
                    s,
                    ProviderEvent::DndChanged {
                        user: uid("me"),
                        status: DndStatus {
                            enabled: false,
                            next_start: None,
                            next_end: None,
                            snooze_until: Some(5000),
                        },
                    },
                )
            }),
        ),
    ];
    for (want, act) in cases {
        let (mut s, t0) = state();
        ev(&mut s, ring_ev("D1"));
        let fx = act(&mut s, t0);
        assert_eq!(stops(&fx), vec![want], "{want:?}");
        assert!(s.ring.is_none(), "{want:?}");
    }
}

#[test]
fn early_timeout_keeps_ring() {
    let (mut s, t0) = state();
    ev(&mut s, ring_ev("D1"));
    let fx = reduce(
        &mut s,
        Input::RingTimeout {
            now: t0 + RING_TIMEOUT - Duration::from_secs(1),
        },
    );
    assert!(stops(&fx).is_empty() && s.ring.is_some());
}

#[test]
fn ring_respects_setting_and_dnd() {
    let (mut s, _) = state();
    reduce(&mut s, Input::SetRingEnabled(false));
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
    reduce(&mut s, Input::SetRingEnabled(true));
    ev(
        &mut s,
        ProviderEvent::DndChanged {
            user: uid("me"),
            status: DndStatus {
                enabled: false,
                next_start: None,
                next_end: None,
                snooze_until: Some(5000),
            },
        },
    );
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
}

#[test]
fn ring_skips_live_call_self_is_in() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("D1", "H1", &["other", "me"])),
    );
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
}

#[test]
fn reconnect_never_rings() {
    let (mut s, t0) = state();
    ev(&mut s, ProviderEvent::Connected { reconnect: true });
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
    // Still inside the 5 s window.
    reduce(
        &mut s,
        Input::Clock {
            unix: 1004,
            mono: t0,
        },
    );
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
    // Past it: armed.
    reduce(
        &mut s,
        Input::Clock {
            unix: 1005,
            mono: t0,
        },
    );
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 1);
}

#[test]
fn reconnect_rearms_on_live_call_reload() {
    let (mut s, _) = state();
    ev(&mut s, ProviderEvent::Connected { reconnect: true });
    reduce(&mut s, Input::Loaded(Ok(Loaded::LiveCalls(vec![]))));
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 1);
}

#[test]
fn reload_ends_ring_of_vanished_live_call() {
    let (mut s, _) = state();
    ev(&mut s, ring_ev("D1"));
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::LiveCalls(vec![]))));
    assert_eq!(stops(&fx), vec![RingEnd::Ended]);
}

#[test]
fn connect_loads_live_calls_when_supported() {
    let (mut s, _) = state();
    s.caps.live_calls = false;
    let fx = ev(&mut s, ProviderEvent::Connected { reconnect: false });
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::LiveCalls)))
    );
    s.caps.live_calls = true;
    let fx = ev(&mut s, ProviderEvent::Connected { reconnect: false });
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::LiveCalls)))
    );
}

#[test]
fn start_without_live_call_opens_one() {
    // PAR-031: Start where no call runs must start one, not do nothing.
    let (mut s, _) = state();
    let fx = reduce(&mut s, Input::StartLiveCall(cid("C1")));
    assert!(
        fx.iter().any(
            |e| matches!(e, Effect::StartLiveCall { conversation } if *conversation == cid("C1"))
        ),
        "{fx:?}"
    );
}

#[test]
fn start_where_one_runs_or_rings_joins_it() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a"])),
    );
    let fx = reduce(&mut s, Input::StartLiveCall(cid("C1")));
    assert!(fx.iter().any(|e| matches!(e, Effect::OpenLiveCall { .. })));
    ev(&mut s, ring_ev("D1"));
    let fx = reduce(&mut s, Input::StartLiveCall(cid("D1")));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::StopRing {
            reason: RingEnd::Answered,
            ..
        }
    )));
    assert!(s.ring.is_none());
}

#[test]
fn start_without_the_capability_still_answers() {
    // The session shows the "could not start" notice when nothing can start it.
    let (mut s, _) = state();
    s.caps.live_calls = false;
    let fx = reduce(&mut s, Input::StartLiveCall(cid("C1")));
    assert!(fx.iter().any(|e| matches!(e, Effect::StartLiveCall { .. })));
}

#[test]
fn decline_sends_call() {
    let (mut s, _) = state();
    ev(&mut s, ring_ev("D1"));
    let fx = reduce(&mut s, Input::DeclineRing);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Call(ProviderCall::DeclineLiveCall { conversation, id })
            if *conversation == cid("D1") && *id == hid("H1")
    )));
}

#[test]
fn join_opens_live_call() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a"])),
    );
    let fx = reduce(&mut s, Input::JoinLiveCall(cid("C1")));
    assert!(
        fx.iter().any(
            |e| matches!(e, Effect::OpenLiveCall { conversation } if *conversation == cid("C1"))
        )
    );
    let fx = reduce(&mut s, Input::JoinLiveCall(cid("D1")));
    assert!(!fx.iter().any(|e| matches!(e, Effect::OpenLiveCall { .. })));
}

#[test]
fn in_live_call_set_tracks_users() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::InLiveCall {
            user: uid("a"),
            active: true,
        },
    );
    assert!(s.in_live_call.contains(&uid("a")));
    ev(
        &mut s,
        ProviderEvent::InLiveCall {
            user: uid("a"),
            active: false,
        },
    );
    assert!(s.in_live_call.is_empty());
}

#[test]
fn stale_end_leaves_live_ring() {
    let (mut s, _) = state();
    ev(&mut s, ring_ev("D1"));
    let fx = ev(
        &mut s,
        ProviderEvent::LiveCallEnded {
            conversation: cid("D1"),
            id: hid("OLD"),
            ended: 900,
        },
    );
    assert!(stops(&fx).is_empty() && s.ring.is_some());
}

#[test]
fn reload_drops_live_calls_missing_from_the_list() {
    let (mut s, _) = state();
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::LiveCalls(vec![
            live_call("C1", "H1", &["a"]),
            live_call("C2", "H2", &["c"]),
        ]))),
    );
    assert!(s.in_live_call.contains(&uid("c")));
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::LiveCalls(vec![live_call("C1", "H1", &["a"])]))),
    );
    assert!(!s.live_calls.contains_key(&cid("C2")));
    assert!(!s.in_live_call.contains(&uid("c")));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::LiveCalls)))
    );
}

#[test]
fn live_update_during_reload_survives_the_stale_answer() {
    let (mut s, _) = state();
    let fx = ev(&mut s, ProviderEvent::Connected { reconnect: true });
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::LiveCalls))),
        "connected must reload the live call list"
    );
    // The update lands after the provider took the snapshot the answer
    // carries, so the answer must not drop it.
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a", "b"])),
    );
    reduce(&mut s, Input::Loaded(Ok(Loaded::LiveCalls(vec![]))));
    assert_eq!(s.live_calls[&cid("C1")].participants.len(), 2);
    assert!(s.in_live_call.contains(&uid("b")));

    // Nor may it overwrite a newer live update with the stale listing.
    ev(&mut s, ProviderEvent::Connected { reconnect: true });
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a", "b", "c"])),
    );
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::LiveCalls(vec![live_call("C1", "H1", &["a"])]))),
    );
    assert_eq!(s.live_calls[&cid("C1")].participants.len(), 3);
    assert!(s.in_live_call.contains(&uid("b")) && s.in_live_call.contains(&uid("c")));

    // Once the answer is in, the live state is no longer protected: the
    // next full answer is the truth again.
    reduce(&mut s, Input::Loaded(Ok(Loaded::LiveCalls(vec![]))));
    assert!(s.live_calls.is_empty());
    assert!(!s.in_live_call.contains(&uid("b")));

    // A failed load is an answer too: it must not leave the tracker waiting
    // forever, which would make every later answer stale.
    ev(&mut s, ProviderEvent::Connected { reconnect: true });
    reduce(
        &mut s,
        Input::Loaded(Err((
            Load::LiveCalls,
            domain::ProviderError::Other("boom".into()),
        ))),
    );
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a"])),
    );
    reduce(&mut s, Input::Loaded(Ok(Loaded::LiveCalls(vec![]))));
    assert!(s.live_calls.is_empty());
}

#[test]
fn reload_rebuilds_in_live_call_from_participants() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::InLiveCall {
            user: uid("x"),
            active: true,
        },
    );
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a", "b"])),
    );
    assert!(s.in_live_call.contains(&uid("a")) && s.in_live_call.contains(&uid("x")));
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a"])),
    );
    assert!(!s.in_live_call.contains(&uid("b")) && s.in_live_call.contains(&uid("a")));
    // A reload lists only one live call: the other ended while the connection
    // was down, so its live call and participants go. A user tracked on its own
    // (`x`) stays.
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C2", "H2", &["c"])),
    );
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::LiveCalls(vec![live_call(
            "C1",
            "H1",
            &["a", "d"],
        )]))),
    );
    assert!(s.in_live_call.contains(&uid("a")) && s.in_live_call.contains(&uid("d")));
    assert!(!s.live_calls.contains_key(&cid("C2")));
    assert!(!s.in_live_call.contains(&uid("c")) && s.in_live_call.contains(&uid("x")));
    assert!(!s.in_live_call.contains(&uid("b")));
    ev(
        &mut s,
        ProviderEvent::LiveCallEnded {
            conversation: cid("C1"),
            id: hid("H1"),
            ended: 1,
        },
    );
    assert!(!s.in_live_call.contains(&uid("a")) && !s.in_live_call.contains(&uid("c")));
    assert!(s.in_live_call.contains(&uid("x")));
}

#[test]
fn unchanged_reload_does_not_signal() {
    let (mut s, _) = state();
    let l = || Input::Loaded(Ok(Loaded::LiveCalls(vec![live_call("C1", "H1", &["a"])])));
    assert!(
        reduce(&mut s, l())
            .iter()
            .any(|e| matches!(e, Effect::Changed(Changed::LiveCalls)))
    );
    assert!(
        !reduce(&mut s, l())
            .iter()
            .any(|e| matches!(e, Effect::Changed(Changed::LiveCalls)))
    );
}

#[test]
fn disabling_ring_setting_ends_ring() {
    let (mut s, _) = state();
    ev(&mut s, ring_ev("D1"));
    let fx = reduce(&mut s, Input::SetRingEnabled(false));
    assert_eq!(stops(&fx), vec![RingEnd::Cancelled]);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::Ring)))
    );
    assert!(s.ring.is_none());
}

#[test]
fn clock_past_dnd_start_ends_ring() {
    let (mut s, t0) = state();
    ev(
        &mut s,
        ProviderEvent::DndChanged {
            user: uid("me"),
            status: DndStatus {
                enabled: true,
                next_start: Some(1100),
                next_end: Some(2000),
                snooze_until: None,
            },
        },
    );
    ev(&mut s, ring_ev("D1"));
    assert!(s.ring.is_some());
    let fx = reduce(
        &mut s,
        Input::Clock {
            unix: 1100,
            mono: t0,
        },
    );
    assert_eq!(stops(&fx), vec![RingEnd::Dnd]);
}

#[test]
fn stale_timeout_leaves_newer_ring() {
    let (mut s, t0) = state();
    ev(&mut s, ring_ev("D1"));
    reduce(&mut s, Input::DeclineRing);
    let later = t0 + Duration::from_secs(100);
    reduce(
        &mut s,
        Input::Clock {
            unix: 1100,
            mono: later,
        },
    );
    // A new live call (the declined one would stay quiet).
    ev(
        &mut s,
        ProviderEvent::LiveCallRing {
            conversation: cid("D1"),
            live_call: hid("H2"),
            from: uid("other"),
        },
    );
    // The first ring's timer fires at t0 + RING_TIMEOUT: the new ring is 45 s from over.
    let fx = reduce(
        &mut s,
        Input::RingTimeout {
            now: t0 + RING_TIMEOUT,
        },
    );
    assert!(stops(&fx).is_empty() && s.ring.is_some());
}

#[test]
fn ring_from_self_is_ignored() {
    let (mut s, _) = state();
    let fx = ev(
        &mut s,
        ProviderEvent::LiveCallRing {
            conversation: cid("D1"),
            live_call: hid("H1"),
            from: uid("me"),
        },
    );
    assert_eq!(starts(&fx), 0);
}

#[test]
fn declined_live_call_does_not_ring_again() {
    let (mut s, _) = state();
    ev(&mut s, ring_ev("D1"));
    reduce(&mut s, Input::DeclineRing);
    // A later update, then a repeated invite frame for the same live call.
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("D1", "H1", &["other", "third"])),
    );
    let fx = ev(&mut s, ring_ev("D1"));
    assert_eq!(starts(&fx), 0);
    assert!(s.ring.is_none());
    // A different live call in the same conversation rings.
    let fx = ev(
        &mut s,
        ProviderEvent::LiveCallRing {
            conversation: cid("D1"),
            live_call: hid("H2"),
            from: uid("other"),
        },
    );
    assert_eq!(starts(&fx), 1);
}

#[test]
fn timed_out_live_call_does_not_ring_again() {
    let (mut s, t0) = state();
    ev(&mut s, ring_ev("D1"));
    reduce(
        &mut s,
        Input::RingTimeout {
            now: t0 + RING_TIMEOUT,
        },
    );
    assert!(s.ring.is_none());
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("D1", "H1", &["other", "third"])),
    );
    assert_eq!(starts(&ev(&mut s, ring_ev("D1"))), 0);
}

#[test]
fn dismissed_memory_is_bounded_and_cleared_by_the_end() {
    let (mut s, _) = state();
    for i in 0..40 {
        let id = format!("H{i}");
        ev(
            &mut s,
            ProviderEvent::LiveCallRing {
                conversation: cid("D1"),
                live_call: hid(&id),
                from: uid("other"),
            },
        );
        reduce(&mut s, Input::DeclineRing);
    }
    assert!(s.dismissed_rings() <= 16);
    ev(
        &mut s,
        ProviderEvent::LiveCallEnded {
            conversation: cid("D1"),
            id: hid("H39"),
            ended: 1001,
        },
    );
    let fx = ev(
        &mut s,
        ProviderEvent::LiveCallRing {
            conversation: cid("D1"),
            live_call: hid("H39"),
            from: uid("other"),
        },
    );
    assert_eq!(starts(&fx), 1, "an ended live call's memory is dropped");
}

#[test]
fn ring_needs_the_live_calls_capability() {
    let (mut s, _) = state();
    s.caps.live_calls = false;
    let fx = ev(&mut s, ring_ev("D1"));
    assert_eq!(starts(&fx), 0);
    assert!(s.ring.is_none());
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::Ring))),
        "no ring state is emitted"
    );
}

#[test]
fn in_live_call_event_is_advisory() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a"])),
    );
    ev(&mut s, ring_ev("D1"));
    for active in [true, false, true] {
        let fx = ev(
            &mut s,
            ProviderEvent::InLiveCall {
                user: uid("me"),
                active,
            },
        );
        assert_eq!(starts(&fx), 0);
        assert!(stops(&fx).is_empty());
    }
    assert!(s.ring.is_some(), "the ring is untouched");
    assert!(
        s.live_calls.contains_key(&cid("C1")),
        "the live call is untouched"
    );
    ev(
        &mut s,
        ProviderEvent::InLiveCall {
            user: uid("zed"),
            active: true,
        },
    );
    assert_eq!(s.live_calls.len(), 1, "no live call is created");
}

#[test]
fn an_update_without_a_thread_keeps_the_known_one() {
    let (mut s, _) = state();
    let ts = domain::MessageTs("100.000001".into());
    let mut first = live_call("C1", "H1", &["a"]);
    first.thread = Some(ts.clone());
    ev(&mut s, ProviderEvent::LiveCallUpdated(first));
    // The same call again, now without a thread: keep the known one.
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["a", "b"])),
    );
    let h = &s.live_calls[&cid("C1")];
    assert_eq!(h.participants.len(), 2);
    assert_eq!(h.thread, Some(ts.clone()));
    // A later list answer without one keeps it too.
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::LiveCalls(vec![live_call("C1", "H1", &["a"])]))),
    );
    assert_eq!(s.live_calls[&cid("C1")].thread, Some(ts.clone()));
    // A new thread replaces it.
    let mut moved = live_call("C1", "H1", &["a"]);
    moved.thread = Some(domain::MessageTs("200.000001".into()));
    ev(&mut s, ProviderEvent::LiveCallUpdated(moved.clone()));
    assert_eq!(s.live_calls[&cid("C1")].thread, moved.thread);
    // Another call in the conversation does not inherit it.
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H2", &["a"])),
    );
    assert_eq!(s.live_calls[&cid("C1")].thread, None);
}

#[test]
fn inviting_rings_the_people_into_the_running_call_once_each() {
    let (mut s, _) = state();
    s.caps.live_call_invite = true;
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["me"])),
    );
    let fx = reduce(
        &mut s,
        Input::InviteToLiveCall {
            conversation: cid("C1"),
            users: vec![uid("u2"), uid("u3"), uid("u2")],
        },
    );
    let calls: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Call(ProviderCall::InviteToLiveCall { id, users, .. }) => {
                Some((id.clone(), users.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(calls, [(hid("H1"), vec![uid("u2"), uid("u3")])]);
}

#[test]
fn inviting_needs_the_capability_a_running_call_and_someone_to_ring() {
    let (mut s, _) = state();
    ev(
        &mut s,
        ProviderEvent::LiveCallUpdated(live_call("C1", "H1", &["me"])),
    );
    let invite = |s: &mut WorkspaceState, c: &str, users: Vec<_>| {
        reduce(
            s,
            Input::InviteToLiveCall {
                conversation: cid(c),
                users,
            },
        )
        .iter()
        .any(|e| matches!(e, Effect::Call(ProviderCall::InviteToLiveCall { .. })))
    };
    assert!(
        !invite(&mut s, "C1", vec![uid("u2")]),
        "provider cannot ring"
    );
    s.caps.live_call_invite = true;
    assert!(!invite(&mut s, "C2", vec![uid("u2")]), "no call there");
    assert!(!invite(&mut s, "C1", vec![]), "nobody to ring");
    assert!(invite(&mut s, "C1", vec![uid("u2")]));
}
