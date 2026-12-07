//! The driver's decisions with no IO: deadlines of the host's requests, the media link and its
//! rejoins, where a Retry goes, what happens after a leave, and the notifications that wait for
//! the glue to flush them.

use std::time::Duration;

use native_call_member::driver::{
    Cmd, Driver, Link, MAX_REJOINS, Notify, REJOIN_TIMEOUT, REQUEST_TIMEOUT, STABLE_UP, delay_ms,
};
use native_call_member::port::{Host, Port, Request};
use native_call_member::{Config, Phase, RosterDevice};
use parla_call_crypto::{CallContext, DeviceKey};

use crate::support::{CALL, ORG, SERVER, secs};

fn config(key: DeviceKey, user: &str, device: &str, claim: bool) -> Config {
    Config {
        device: key,
        user_id: user.into(),
        device_id: device.into(),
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

fn roster_of(keys: &[(&str, &str, &DeviceKey)]) -> Vec<RosterDevice> {
    keys.iter()
        .map(|(u, d, k)| RosterDevice {
            user: (*u).into(),
            device: (*d).into(),
            identity_key: Some(k.public_key().to_vec()),
        })
        .collect()
}

/// A device that claimed the group alone and has the answer pending.
fn claiming() -> (Driver, Vec<Cmd>) {
    let key = DeviceKey::generate().unwrap();
    let roster = roster_of(&[("u_ana", "de_a", &key)]);
    let mut d = Driver::new(Port::new(config(key, "u_ana", "de_a", true)).unwrap());
    let cmds = d.start(secs(0), roster);
    (d, cmds)
}

fn asks(cmds: &[Cmd]) -> Vec<(u64, &Request)> {
    cmds.iter()
        .filter_map(|c| match c {
            Cmd::Ask { id, req } => Some((*id, req)),
            _ => None,
        })
        .collect()
}

fn rejoin_id(cmds: &[Cmd]) -> Option<u64> {
    cmds.iter().find_map(|c| match c {
        Cmd::AskRejoin { id } => Some(*id),
        _ => None,
    })
}

fn is_try(cmds: &[Cmd], i: usize) -> bool {
    cmds.iter()
        .any(|c| matches!(c, Cmd::TryTransport(n) if *n == i))
}

/// An active device alone in the group, media up.
fn active() -> Driver {
    let (mut d, cmds) = claiming();
    let id = asks(&cmds)[0].0;
    let out = d.answer(secs(0), id, 204, b"");
    assert!(out.iter().any(|c| matches!(c, Cmd::InstallKeys(_))));
    assert_eq!(d.view().phase, Phase::Active);
    d.start_media(secs(0), 2);
    d.connected(secs(0));
    d
}

/// Runs the driver's own wake-ups up to `until`, collecting what it asks for.
fn run_to(d: &mut Driver, until: Duration) -> Vec<Cmd> {
    let mut all = Vec::new();
    let mut guard = 0;
    while let Some(at) = d.next_wake().filter(|at| *at <= until) {
        all.extend(d.on_wake(at));
        guard += 1;
        assert!(guard < 200, "the wake-ups do not end");
    }
    all
}

// ------------------------------------------------------------ host requests

#[test]
fn a_commit_post_that_never_settles_times_out_and_is_posted_again() {
    // Alice is the committer; Bob asks to be added.
    let (ka, kb) = (
        DeviceKey::generate().unwrap(),
        DeviceKey::generate().unwrap(),
    );
    let roster = roster_of(&[("u_ana", "de_a", &ka), ("u_bob", "de_b", &kb)]);
    let mut bob = Driver::new(Port::new(config(kb, "u_bob", "de_b", false)).unwrap());
    let bob_cmds = bob.start(secs(0), roster.clone());
    let kp = match asks(&bob_cmds).first().map(|(_, r)| *r) {
        Some(Request::SendKeyPackage(kp)) => kp.clone(),
        other => panic!("{other:?}"),
    };
    let mut alice = Driver::new(Port::new(config(ka, "u_ana", "de_a", true)).unwrap());
    let cmds = alice.start(secs(0), roster);
    alice.answer(secs(0), asks(&cmds)[0].0, 204, b"");
    alice.host(
        secs(1),
        Host::KeyPackage {
            user: "u_bob".into(),
            device: "de_b".into(),
            key_package: kp,
            identity_key: None,
        },
    );
    let post = |cmds: &[Cmd]| {
        asks(cmds)
            .into_iter()
            .find(|(_, r)| matches!(r, Request::PostCommit(_)))
            .map(|(id, _)| id)
    };
    let first = run_to(&mut alice, secs(30));
    let first_id = post(&first).expect("the commit is posted");
    // The host's promise never settles: past the deadline the request fails as a transient
    // one and the engine posts the same commit again with a new id.
    let again = run_to(&mut alice, secs(1) + REQUEST_TIMEOUT + secs(60));
    let second_id = post(&again).expect("posted again after the timeout");
    assert_ne!(first_id, second_id);
    // The answer of the first one, arriving late, is for nobody.
    let late = alice.answer(secs(200), first_id, 204, b"");
    assert!(late.is_empty(), "{}", late.len());
    assert_eq!(alice.view().phase, Phase::Active);
}

#[test]
fn every_request_has_a_deadline_on_the_one_timer() {
    let (mut d, cmds) = claiming();
    assert_eq!(asks(&cmds).len(), 1);
    // The engine has no wake yet; the request's deadline is the timer.
    assert_eq!(d.next_wake(), Some(REQUEST_TIMEOUT));
    // At the deadline the claim counts as a dropped connection: the engine backs off and
    // claims again later, never leaving the request open for good.
    let out = d.on_wake(REQUEST_TIMEOUT);
    assert!(asks(&out).is_empty(), "backs off first");
    let later = run_to(&mut d, REQUEST_TIMEOUT + secs(60));
    assert!(
        asks(&later)
            .iter()
            .any(|(_, r)| matches!(r, Request::ClaimGroup { .. })),
        "claims again"
    );
}

#[test]
fn an_answer_in_time_clears_the_deadline() {
    let (mut d, cmds) = claiming();
    d.answer(secs(1), asks(&cmds)[0].0, 204, b"");
    assert_eq!(d.view().phase, Phase::Active);
    assert!(
        d.next_wake().is_none_or(|at| at > REQUEST_TIMEOUT),
        "{:?}",
        d.next_wake()
    );
}

#[test]
fn an_answer_for_an_unknown_request_is_ignored() {
    let (mut d, _) = claiming();
    assert!(d.answer(secs(1), 999, 204, b"").is_empty());
    assert_eq!(d.view().phase, Phase::Claiming);
}

// -------------------------------------------------------------- media link

#[test]
fn a_rejoin_the_host_never_answers_fails_the_link_and_retry_works() {
    let mut d = active();
    let cmds = d.lost(secs(5));
    assert!(cmds.iter().any(|c| matches!(c, Cmd::DropMedia)));
    let id = rejoin_id(&cmds).expect("asks the host for fresh transports");
    assert_eq!(d.view().link, Link::Lost);
    let out = d.on_wake(secs(5) + REJOIN_TIMEOUT);
    assert!(rejoin_id(&out).is_none());
    assert_eq!(d.view().link, Link::Failed);
    // The answer, late, is ignored.
    assert!(d.rejoin_answer(secs(100), id, Some(2)).is_empty());
    assert_eq!(d.view().link, Link::Failed);
    let again = d.retry(secs(101));
    assert!(rejoin_id(&again).is_some(), "retry asks again");
}

#[test]
fn a_rejoin_answer_with_nothing_fails_the_link() {
    let mut d = active();
    let id = rejoin_id(&d.lost(secs(5))).unwrap();
    d.rejoin_answer(secs(6), id, None);
    assert_eq!(d.view().link, Link::Failed);
}

#[test]
fn a_rejoin_answer_starts_the_media_with_the_first_transport() {
    let mut d = active();
    let id = rejoin_id(&d.lost(secs(5))).unwrap();
    let out = d.rejoin_answer(secs(6), id, Some(2));
    assert!(is_try(&out, 0));
    assert_eq!(d.view().link, Link::Connecting);
    // The first transport fails: the next, then nothing is left and fresh tickets are asked.
    assert!(is_try(&d.lost(secs(7)), 1));
    let out = d.lost(secs(8));
    assert!(out.iter().any(|c| matches!(c, Cmd::DropMedia)));
    assert_eq!(d.view().link, Link::Lost);
}

#[test]
fn a_flapping_relay_backs_off_and_then_fails_the_link() {
    let mut d = active();
    let mut t = secs(10);
    let mut waits = Vec::new();
    for round in 1..=MAX_REJOINS {
        let lost = d.lost(t);
        let id = match rejoin_id(&lost) {
            Some(id) => {
                waits.push(Duration::ZERO);
                id
            }
            None => {
                // Backing off: the timer says when.
                let at = d.next_wake().expect("a back-off timer");
                waits.push(at - t);
                t = at;
                rejoin_id(&d.on_wake(t)).expect("asks when the back-off ends")
            }
        };
        t += secs(1);
        d.rejoin_answer(t, id, Some(1));
        t += secs(1);
        d.connected(t);
        t += secs(1);
        assert_eq!(d.view().link, Link::Up, "round {round}");
    }
    assert_eq!(waits[0], Duration::ZERO, "the first rejoin is at once");
    assert!(
        waits[1] > Duration::ZERO && waits[2] > waits[1],
        "{waits:?}"
    );
    // The link never stayed up long enough to forget: the next drop fails it.
    let lost = d.lost(t);
    assert!(rejoin_id(&lost).is_none());
    assert_eq!(d.view().link, Link::Failed);
    assert!(run_to(&mut d, t + secs(120)).is_empty());
}

#[test]
fn a_link_that_stayed_up_forgets_its_rejoins() {
    let mut d = active();
    let mut t = secs(10);
    for _ in 0..MAX_REJOINS - 1 {
        let id = match rejoin_id(&d.lost(t)) {
            Some(id) => id,
            None => {
                t = d.next_wake().unwrap();
                rejoin_id(&d.on_wake(t)).unwrap()
            }
        };
        d.rejoin_answer(t, id, Some(1));
        d.connected(t);
    }
    // Up for the stable period: the count starts over.
    assert!(run_to(&mut d, t + STABLE_UP + secs(1)).is_empty());
    t += STABLE_UP + secs(1);
    for _ in 0..MAX_REJOINS {
        let lost = d.lost(t);
        let id = match rejoin_id(&lost) {
            Some(id) => id,
            None => {
                t = d.next_wake().unwrap();
                rejoin_id(&d.on_wake(t)).expect("not failed yet")
            }
        };
        d.rejoin_answer(t, id, Some(1));
        d.connected(t);
        t += secs(1);
    }
    assert_eq!(d.view().link, Link::Up);
}

#[test]
fn a_drop_after_the_stable_period_counts_even_when_the_wake_was_throttled() {
    let mut d = active();
    let mut t = secs(10);
    for _ in 0..MAX_REJOINS {
        let id = match rejoin_id(&d.lost(t)) {
            Some(id) => id,
            None => {
                t = d.next_wake().unwrap();
                rejoin_id(&d.on_wake(t)).unwrap()
            }
        };
        d.rejoin_answer(t, id, Some(1));
        d.connected(t);
    }
    // Up past the stable period, but the page's timer has not fired yet.
    t += STABLE_UP + secs(5);
    d.lost(t);
    assert_ne!(d.view().link, Link::Failed, "the count started over");
}

#[test]
fn a_late_stale_event_does_not_move_the_link() {
    let mut d = active();
    assert!(d.connected(secs(1)).is_empty(), "already up");
    d.lost(secs(2));
    assert!(d.connected(secs(3)).is_empty(), "not connecting");
    assert_eq!(d.view().link, Link::Lost);
}

// ----------------------------------------------------------------- retry

#[test]
fn a_media_failure_retries_the_media_and_leaves_the_keys_alone() {
    let mut d = active();
    let epoch = d.view().epoch;
    d.lost(secs(5));
    d.on_wake(secs(5) + REJOIN_TIMEOUT);
    assert_eq!(d.view().link, Link::Failed);
    let cmds = d.retry(secs(100));
    assert!(rejoin_id(&cmds).is_some());
    assert!(
        asks(&cmds).is_empty(),
        "no key package, no rejoin of the group"
    );
    assert!(!cmds.iter().any(|c| matches!(c, Cmd::ResetKeys)));
    assert_eq!(d.view().phase, Phase::Active);
    assert_eq!(d.view().epoch, epoch);
}

#[test]
fn an_engine_failure_retries_the_engine_and_not_the_media() {
    let (mut d, cmds) = claiming();
    d.answer(secs(1), asks(&cmds)[0].0, 403, b"");
    assert_eq!(d.view().phase, Phase::Failed);
    d.start_media(secs(1), 1);
    d.connected(secs(2));
    let cmds = d.retry(secs(3));
    assert!(
        asks(&cmds)
            .iter()
            .any(|(_, r)| matches!(r, Request::ClaimGroup { .. })),
        "claims again"
    );
    assert!(rejoin_id(&cmds).is_none());
    assert_eq!(d.view().link, Link::Up);
}

#[test]
fn retry_after_keys_that_did_not_install_joins_the_group_again() {
    let mut d = active();
    d.keys_installed(false);
    assert_eq!(d.view().e2ee, "failed");
    let cmds = d.retry(secs(20));
    assert!(
        cmds.iter().any(|c| matches!(c, Cmd::ResetKeys)),
        "keys reset"
    );
    assert!(
        asks(&cmds)
            .iter()
            .any(|(_, r)| matches!(r, Request::SendKeyPackage(_))),
        "a new key package for a new Welcome"
    );
    assert_ne!(d.view().e2ee, "failed");
    assert_ne!(d.view().failure, Some("keys_not_installed"));
}

#[test]
fn a_healthy_call_has_nothing_to_retry() {
    let mut d = active();
    assert!(d.retry(secs(5)).is_empty());
    assert_eq!(d.view().phase, Phase::Active);
}

#[test]
fn the_retry_time_is_absolute() {
    // Four manual joins spend the key package burst; a failed join then Retry says when
    // the next one is allowed.
    let key = DeviceKey::generate().unwrap();
    let roster = roster_of(&[("u_ana", "de_a", &key)]);
    let mut d = Driver::new(Port::new(config(key, "u_ana", "de_a", false)).unwrap());
    let t0 = secs(100);
    let first = d.start(t0, roster);
    let id = asks(&first)[0].0;
    for _ in 0..4 {
        d.host(t0, Host::Retry);
    }
    d.answer(t0, id, 403, b"");
    assert_eq!(d.view().phase, Phase::Failed);
    d.retry(t0 + secs(3));
    assert_eq!(d.view().failure, Some("too_many_rejoins"));
    assert_eq!(d.view().retry_at, Some(t0 + secs(12)));
    // Time passing changes nothing the host was told.
    d.on_wake(t0 + secs(9));
    assert_eq!(d.view().retry_at, Some(t0 + secs(12)));
}

// ----------------------------------------------------------------- leave

#[test]
fn after_a_leave_every_call_is_a_no_op() {
    let mut d = active();
    let out = d.leave(secs(5));
    assert!(out.iter().any(|c| matches!(c, Cmd::ResetKeys)));
    assert!(d.is_left());
    assert!(d.take_notifications().contains(&Notify::State));
    assert!(!d.set_mic(true));
    assert!(!d.set_camera(true));
    assert!(!d.view().mic && !d.view().camera);
    assert!(d.retry(secs(6)).is_empty());
    assert!(d.host(secs(6), Host::Resync).is_empty());
    assert!(d.start_media(secs(6), 2).is_empty());
    assert!(d.lost(secs(7)).is_empty());
    assert!(d.connected(secs(7)).is_empty());
    assert!(d.on_wake(secs(1000)).is_empty());
    assert!(d.next_wake().is_none());
    assert!(!d.has_notifications());
    assert!(d.leave(secs(8)).is_empty(), "twice");
}

#[test]
fn a_leave_while_a_rejoin_is_asked_ends_it() {
    let mut d = active();
    let id = rejoin_id(&d.lost(secs(5))).unwrap();
    d.leave(secs(6));
    assert!(d.rejoin_answer(secs(7), id, Some(1)).is_empty());
}

// ---------------------------------------------------------------- keys

#[test]
fn keys_that_did_not_install_are_not_reported_as_active() {
    let mut d = active();
    assert_eq!(d.view().e2ee, "active");
    d.keys_installed(false);
    assert_eq!(d.view().e2ee, "failed");
    assert_eq!(d.view().failure, Some("keys_not_installed"));
    assert!(d.take_notifications().contains(&Notify::State));
    // A good install later says active again.
    d.keys_installed(true);
    assert_eq!(d.view().e2ee, "active");
    assert_eq!(d.view().failure, None);
}

// --------------------------------------------------------- notifications

#[test]
fn notifications_wait_and_collapse() {
    let mut d = active();
    assert!(d.has_notifications());
    d.take_notifications();
    assert!(!d.has_notifications());
    assert!(d.set_mic(true));
    assert!(d.set_camera(true));
    d.changed();
    assert_eq!(d.take_notifications(), vec![Notify::State]);
    d.media_refused();
    assert_eq!(d.take_notifications(), vec![Notify::Media, Notify::State]);
    assert!(!d.view().mic && !d.view().camera);
    // A call made while the host handles a notification queues the next one.
    d.set_mic(true);
    assert_eq!(d.take_notifications(), vec![Notify::State]);
}

#[test]
fn a_state_change_queues_a_state_and_nothing_reaches_the_host_by_itself() {
    let mut d = active();
    d.take_notifications();
    d.lost(secs(5));
    assert_eq!(d.take_notifications(), vec![Notify::State]);
}

// ----------------------------------------------------------------- timers

#[test]
fn timer_delays_are_clamped() {
    assert_eq!(delay_ms(secs(10), secs(10)), 1);
    assert_eq!(delay_ms(secs(10), secs(9)), 1, "a deadline in the past");
    assert_eq!(delay_ms(secs(0), Duration::from_millis(250)), 251);
    assert_eq!(
        delay_ms(secs(0), Duration::from_secs(u64::MAX / 4)),
        i32::MAX
    );
    assert_eq!(delay_ms(secs(0), Duration::from_secs(3_000_000)), i32::MAX);
}
