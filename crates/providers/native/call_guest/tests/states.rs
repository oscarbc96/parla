//! The page's states: what each end state offers, what a tile says about
//! its person, and the promise made while the call is being secured.

use native_call_guest::model::{
    EndAction, Event, Model, Outcome, Phase, Protection, initials, tile_state,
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
    let on = tile_state("Ada Lovelace", true, true, false);
    assert!(!on.muted);
    assert_eq!(on.initials, None);
    let off = tile_state("Ada Lovelace", false, false, false);
    assert!(off.muted);
    assert_eq!(off.initials.as_deref(), Some("AL"));
    // A shared screen is a picture too.
    assert_eq!(tile_state("Ada", false, false, true).initials, None);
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
