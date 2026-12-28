//! The page's states: what each end state offers, what a tile says about
//! its person, and the promise made while the call is being secured.

use native_call_guest::e2ee::SenderState;
use native_call_guest::model::{
    EndAction, Event, Mic, Model, Outcome, PeerReports, Phase, Protection, initials, tile_state,
};
use native_call_guest::strings::{Strings, Text};
use protocol::{CallE2ee, CallGuestFrame, MediaTransport};

const OUTCOMES: [Outcome; 9] = [
    Outcome::Denied,
    Outcome::Removed,
    Outcome::Ended,
    Outcome::Left,
    Outcome::LinkInvalid,
    Outcome::Unavailable,
    Outcome::Failed,
    Outcome::NotSecured,
    Outcome::EncryptionUnsupported,
];

#[test]
fn every_end_state_has_a_title_and_something_to_do() {
    for o in OUTCOMES {
        assert_ne!(o.title().get(), o.text().get(), "{o:?}");
        assert!(o.action().is_some() || o.hint().is_some(), "{o:?}");
    }
    assert_eq!(Outcome::Left.action(), Some(EndAction::Rejoin));
    assert_eq!(Outcome::Failed.action(), Some(EndAction::Rejoin));
    assert_eq!(Outcome::Denied.action(), Some(EndAction::TryAgain));
    assert_eq!(Outcome::NotSecured.action(), Some(EndAction::TryAgain));
    assert_eq!(Outcome::Removed.action(), Some(EndAction::CopyLink));
    assert_eq!(Outcome::Unavailable.action(), Some(EndAction::CopyLink));
    assert_eq!(
        Outcome::EncryptionUnsupported.action(),
        Some(EndAction::CopyLink)
    );
    // Nothing the page can do helps with a dead link.
    assert_eq!(Outcome::LinkInvalid.action(), None);
    assert_eq!(Outcome::LinkInvalid.hint(), Some(Text::AskForNewLink));
    assert_eq!(Outcome::Ended.action(), None);
    assert_eq!(Outcome::Ended.hint(), Some(Text::AskForNewLink));
    assert_eq!(EndAction::Rejoin.text(), Text::Rejoin);
    assert_eq!(EndAction::TryAgain.text(), Text::TryAgain);
    assert_eq!(EndAction::CopyLink.text(), Text::CopyLink);
}

#[test]
fn a_tile_says_who_is_muted_and_stands_in_for_a_missing_picture() {
    let on = tile_state("Ada Lovelace", Mic::On, true, false);
    assert!(!on.muted);
    assert_eq!(on.initials, None);
    let off = tile_state("Ada Lovelace", Mic::Off, false, false);
    assert!(off.muted);
    assert_eq!(off.initials.as_deref(), Some("AL"));
    // Not known is not muted: no mark, so nothing is said about it.
    assert!(!tile_state("Ada", Mic::Unknown, false, false).muted);
    // A shared screen is a picture too.
    assert_eq!(tile_state("Ada", Mic::Off, false, true).initials, None);
}

/// The library's "off" before it has heard anything is only a default.
#[test]
fn a_microphone_is_unknown_until_a_heartbeat_says_so() {
    let mic = |r: &PeerReports, on| r.mic(on, Protection::Secured, SenderState::Ok);
    let mut r = PeerReports::default();
    assert_eq!(mic(&r, false), Mic::Unknown);
    // A first video frame, then a first screen frame: the library publishes
    // both with the microphone still at its default.
    r.note(false, true, false);
    assert_eq!(mic(&r, false), Mic::Unknown);
    r.note(false, true, true);
    assert_eq!(mic(&r, false), Mic::Unknown);
    // Those guesses never repeat; a heartbeat does.
    r.note(false, true, true);
    assert_eq!(mic(&r, false), Mic::Off);
    assert_eq!(mic(&r, true), Mic::On);
}

#[test]
fn a_report_with_everything_off_is_a_heartbeat() {
    let mut r = PeerReports::default();
    r.note(false, false, false);
    assert_eq!(r.mic(false, Protection::Plain, SenderState::Ok), Mic::Off);
}

#[test]
fn a_microphone_heard_on_is_on_before_any_heartbeat() {
    let r = PeerReports::default();
    assert_eq!(r.mic(true, Protection::Plain, SenderState::Ok), Mic::On);
}

#[test]
fn a_microphone_is_unknown_while_securing_and_for_a_sender_that_does_not_decrypt() {
    let mut r = PeerReports::default();
    r.note(false, false, false);
    for on in [false, true] {
        assert_eq!(
            r.mic(on, Protection::Securing, SenderState::Ok),
            Mic::Unknown
        );
        for s in [SenderState::WaitingForKeys, SenderState::CantDecrypt] {
            assert_eq!(r.mic(on, Protection::Secured, s), Mic::Unknown);
        }
    }
}

#[test]
fn initials_are_the_first_letters_of_the_first_and_last_word() {
    assert_eq!(initials("ada"), "A");
    assert_eq!(initials("  ada  king  lovelace "), "AL");
    assert_eq!(initials("Òscar Ñ"), "ÒÑ");
    assert_eq!(initials("(Ada) Byron"), "AB");
    assert_eq!(initials(""), "?");
}

fn admitted(encrypted: bool) -> Event {
    Event::Frame(CallGuestFrame::Admitted {
        call: "C1".into(),
        guest: "G1".into(),
        transports: vec![MediaTransport {
            kind: "websocket".into(),
            url: "wss://chat.example.org/v1/media/C1".into(),
            ticket: "t".into(),
        }],
        limits: None,
        expires: 0,
        e2ee: encrypted.then(|| CallE2ee {
            suite: call_crypto::SUITE_NAME.into(),
            group_id: "MDEyMzQ1Njc4OWFiY2RlZg".into(),
            epoch: 3,
        }),
        role: None,
        qa: None,
    })
}

fn waiting() -> Model {
    let mut m = Model::new(false);
    m.update(Event::Join { name: "Ada".into() });
    m.update(Event::JoinAccepted {
        guest_id: "G1".into(),
        guest_secret: "s".into(),
    });
    m
}

#[test]
fn nothing_is_sent_is_promised_only_while_the_call_is_being_secured() {
    let mut m = waiting();
    assert_eq!(m.securing_notice(), None);
    m.update(admitted(true));
    assert_eq!(m.protection, Protection::Securing);
    assert_eq!(m.securing_notice(), Some(Text::NothingSentYet));
    m.update(Event::Secured);
    assert_eq!(m.securing_notice(), None);

    let mut plain = waiting();
    plain.update(admitted(false));
    assert_eq!(plain.securing_notice(), None);
    plain.update(Event::Leave);
    assert_eq!(plain.securing_notice(), None);
}

#[test]
fn a_guest_can_leave_the_waiting_room() {
    let mut m = waiting();
    m.update(Event::Leave);
    assert_eq!(m.phase, Phase::Done(Outcome::Left));
}

#[test]
fn blocked_devices_turn_join_into_join_and_listen() {
    let mut m = Model::new(false);
    assert_eq!(m.join_text(), Text::Join);
    m.update(Event::Devices { ok: false });
    assert_eq!(m.join_text(), Text::JoinAndListen);
    m.update(Event::Devices { ok: true });
    assert_eq!(m.join_text(), Text::Join);
    m.update(Event::Join { name: "Ada".into() });
    assert_eq!(m.join_text(), Text::Joining);
}

#[test]
fn the_promise_is_translated() {
    for code in ["es", "ca"] {
        assert_ne!(
            Strings::new(code).get(Text::NothingSentYet),
            Strings::new("en").get(Text::NothingSentYet)
        );
    }
}
