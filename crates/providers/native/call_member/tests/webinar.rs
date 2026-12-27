//! A webinar's roles in the engine and the driver (protocol section 9.5.5): an attendee is a
//! passive member that is handed no sending key, the stage keeps the leaves the attendee list
//! names, and the keys and the media follow a promotion and a demotion.

use std::time::Duration;

use call_crypto::DeviceKey;
use native_call_guest::e2ee::Refusal;
use native_call_member::driver::{Cmd, Driver, Notify};
use native_call_member::port::{Port, Request};
use native_call_member::{Config, Phase, RosterDevice, Seat};

use crate::support::{Hub, audio, context, opens, secs, status};

const HOST: usize = 0;
const PANELIST: usize = 1;
const ATTENDEE: usize = 2;

/// A host, a panelist and an attendee, all in the group.
fn webinar() -> Hub {
    let mut hub = Hub::new();
    hub.join_with("u_host", "de_h", true, true);
    hub.join_with("u_pan", "de_p", false, true);
    hub.advance(secs(1));
    hub.join_attendee("u_att", "de_t");
    hub.advance(secs(1));
    assert_eq!(hub.members[HOST].state.members(), 3);
    assert_eq!(hub.members[ATTENDEE].state.phase(), Phase::Active);
    hub
}

fn can_seal(hub: &Hub, i: usize) -> bool {
    let m = &hub.members[i];
    m.keys.seal(m.user.as_bytes(), &audio(9, b"opus")).is_ok()
}

fn hears(hub: &Hub, to: usize, from: usize, seq: u64) -> bool {
    let (f, t) = (&hub.members[from], &hub.members[to]);
    opens(&f.keys, f.user.as_bytes(), &t.keys, seq).is_ok()
}

#[test]
fn an_attendee_hears_the_stage_and_holds_no_sending_key() {
    let hub = webinar();
    assert!(hears(&hub, ATTENDEE, HOST, 1));
    assert!(hears(&hub, ATTENDEE, PANELIST, 1));
    let att = &hub.members[ATTENDEE];
    assert_eq!(
        att.keys.seal(b"u_att", &audio(1, b"opus")),
        Err(Refusal::Refused),
        "an attendee seals nothing"
    );
}

#[test]
fn an_attendees_leaf_stays_while_the_list_names_them() {
    let mut hub = webinar();
    hub.advance(secs(60));
    assert_eq!(hub.members[HOST].state.members(), 3);
    assert!(hears(&hub, ATTENDEE, HOST, 1));
}

#[test]
fn a_device_that_joined_the_stage_later_keeps_the_audience_too() {
    let mut hub = webinar();
    let late = hub.join_with("u_late", "de_l", false, true);
    hub.advance(secs(30));
    assert_eq!(hub.members[late].state.members(), 4);
    // The others go quiet: the late one commits alone and still removes nobody.
    hub.members[HOST].silent = true;
    hub.members[PANELIST].silent = true;
    hub.advance(secs(30));
    assert_eq!(hub.members[late].state.members(), 4);
}

#[test]
fn an_attendee_who_left_is_removed_half_a_second_after_the_list() {
    let mut hub = webinar();
    hub.attendee_leaves(ATTENDEE);
    hub.advance(Duration::from_millis(400));
    assert_eq!(hub.members[HOST].state.members(), 3);
    hub.advance(Duration::from_millis(200));
    assert_eq!(hub.members[HOST].state.members(), 2);
    assert_eq!(hub.members[PANELIST].state.members(), 2);
}

#[test]
fn a_panelist_who_left_is_removed_though_the_audience_did_not_change() {
    let mut hub = webinar();
    hub.leave(PANELIST);
    hub.advance(secs(1));
    assert_eq!(hub.members[HOST].state.members(), 2);
    assert!(hears(&hub, ATTENDEE, HOST, 1));
}

#[test]
fn a_list_that_cannot_be_fetched_removes_nobody_and_is_asked_again() {
    let mut hub = webinar();
    hub.audience_faults
        .extend([status(503), status(403), status(500), status(403)]);
    hub.audience_changed();
    hub.settle();
    let asked = hub.audience_fetches;
    hub.advance(secs(1));
    assert_eq!(hub.members[HOST].state.members(), 3);
    hub.advance(secs(60));
    assert!(hub.audience_fetches > asked, "asked again after a wait");
    assert_eq!(hub.members[HOST].state.members(), 3);
}

#[test]
fn nobodys_status_lists_the_audience() {
    let mut hub = webinar();
    hub.join_attendee("u_two", "de_2");
    hub.advance(secs(10));
    for m in &hub.members {
        assert!(m.unknown.is_empty(), "{} warns: {:?}", m.user, m.unknown);
    }
}

#[test]
fn an_attendee_never_commits_re_keys_or_resets() {
    let mut hub = webinar();
    hub.members[HOST].silent = true;
    hub.members[PANELIST].silent = true;
    let posted = hub.posted.len();
    let asked = hub.audience_fetches;
    hub.join_attendee("u_two", "de_2");
    // Past the failover, the reset wait and the hourly re-key.
    hub.advance(secs(2 * 3600));
    assert_eq!(hub.posted.len(), posted, "no attendee posted a commit");
    assert!(hub.reset_statuses.is_empty(), "nor claimed a new group");
    assert_eq!(
        hub.audience_fetches, asked,
        "nor asked for the attendee list"
    );
}

#[test]
fn a_promoted_attendee_sends_with_the_keys_of_a_new_epoch() {
    let mut hub = webinar();
    let before = hub.members[ATTENDEE].state.epoch().unwrap();
    hub.set_seat(ATTENDEE, Seat::Stage);
    hub.advance(secs(1));
    assert!(hub.assert_one_epoch() > before, "the keys follow the role");
    assert_eq!(hub.assert_keys_match(), 3, "everyone hears everyone");
    assert_eq!(hub.members[HOST].state.members(), 3);
}

#[test]
fn a_demoted_member_stops_sending_at_once_and_still_hears() {
    let mut hub = webinar();
    assert!(can_seal(&hub, PANELIST));
    hub.set_seat(PANELIST, Seat::Audience);
    assert!(!can_seal(&hub, PANELIST), "the sending key is gone at once");
    hub.advance(secs(30));
    assert!(!can_seal(&hub, PANELIST));
    assert_eq!(hub.members[HOST].state.members(), 3, "their leaf stays");
    assert_eq!(hub.members[PANELIST].state.phase(), Phase::Active);
    assert!(hears(&hub, PANELIST, HOST, 1));
    // A new epoch brings the attendee keys to listen with, none to send with.
    hub.join_attendee("u_two", "de_2");
    hub.advance(secs(1));
    assert!(!can_seal(&hub, PANELIST));
    assert!(hears(&hub, PANELIST, HOST, 1));
}

#[test]
fn a_commit_refused_because_of_a_demotion_does_not_end_the_call() {
    let mut hub = webinar();
    // The committer's commit reaches the server just after it was demoted.
    hub.hold = true;
    hub.join_attendee("u_two", "de_2");
    hub.advance(secs(1));
    assert_eq!(hub.held_by(), vec![HOST]);
    // The panelist, now first in the order, commits at once; the host's reaches the server first.
    hub.set_seat(HOST, Seat::Audience);
    assert_eq!(hub.held_by(), vec![HOST, PANELIST]);
    hub.release(&[HOST, PANELIST]);
    assert!(
        hub.commit_statuses.ends_with(&[403, 204]),
        "the host's refused, the panelist's taken: {:?}",
        hub.commit_statuses
    );
    hub.advance(secs(10));
    assert!(hub.members[HOST].failed.is_empty());
    assert_eq!(hub.members[HOST].state.phase(), Phase::Active);
    assert_eq!(
        hub.members[PANELIST].state.members(),
        4,
        "the panelist took over"
    );
    assert!(hears(&hub, HOST, PANELIST, 1));
}

// ---------------------------------------------------------------- driver

fn driver(seat: Option<Seat>) -> (Driver, Vec<Cmd>) {
    let key = DeviceKey::generate().unwrap();
    let roster = vec![RosterDevice {
        user: "u_ana".into(),
        device: "de_a".into(),
        identity_key: Some(key.public_key().to_vec()),
    }];
    let mut d = Driver::new(
        Port::new(Config {
            device: key,
            user_id: "u_ana".into(),
            device_id: "de_a".into(),
            context: context(),
            group_id: vec![7; 16],
            claim_group: seat != Some(Seat::Audience),
            rekey_every: None,
            webinar: seat,
        })
        .unwrap(),
    );
    let cmds = d.start(secs(0), roster);
    d.start_media(secs(0), 1);
    d.connected(secs(0));
    d.take_notifications();
    (d, cmds)
}

#[test]
fn an_attendee_opens_no_microphone_or_camera() {
    let (mut d, _) = driver(Some(Seat::Audience));
    assert!(d.view().attendee);
    assert!(!d.set_mic(true));
    assert!(!d.set_camera(true));
    let v = d.view();
    assert!(!v.mic && !v.camera);
    assert!(
        d.take_notifications().contains(&Notify::Media),
        "the host learns that both stayed off"
    );
}

#[test]
fn a_promotion_allows_the_devices_muted_and_a_demotion_stops_them() {
    let (mut d, _) = driver(Some(Seat::Audience));
    let cmds = d.set_seat(secs(1), Seat::Stage);
    assert!(cmds.iter().any(|c| matches!(c, Cmd::Seat(Seat::Stage))));
    let v = d.view();
    assert!(
        !v.attendee && !v.mic && !v.camera,
        "muted until they unmute"
    );
    assert!(d.set_mic(true));
    assert!(d.set_camera(true));
    d.take_notifications();

    let cmds = d.set_seat(secs(2), Seat::Audience);
    assert!(cmds.iter().any(|c| matches!(c, Cmd::Seat(Seat::Audience))));
    let v = d.view();
    assert!(v.attendee && !v.mic && !v.camera);
    assert!(d.take_notifications().contains(&Notify::Media));
    assert!(
        d.set_seat(secs(3), Seat::Audience).is_empty(),
        "the same role again changes nothing"
    );
}

#[test]
fn a_meeting_has_no_seat_to_change() {
    let (mut d, _) = driver(None);
    assert!(d.set_mic(true));
    assert!(d.set_seat(secs(1), Seat::Audience).is_empty());
    let v = d.view();
    assert!(v.mic && !v.attendee);
}

#[test]
fn an_attendee_asks_to_be_added_and_claims_no_group() {
    let (_, cmds) = driver(Some(Seat::Audience));
    assert!(cmds.iter().any(|c| matches!(
        c,
        Cmd::Ask {
            req: Request::SendKeyPackage(_),
            ..
        }
    )));
}
