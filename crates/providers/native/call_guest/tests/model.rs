//! The join page's logic on the host: the guest flow as a state machine, the
//! addresses it talks to, the support check and the strings.

use call_crypto::SUITE_NAME;
use native_call_guest::model::{
    Attempt, Effect, Event, Model, NameError, Outcome, Phase, Protection, Refusal, Transport,
    check_name, entry_url, label, parse_frame, parse_place, plan, refusal, socket_url, with_ticket,
};
use native_call_guest::strings::Text;
use native_call_guest::support::{Missing, Support, verdict};
use protocol::{CallE2ee, CallGuestFrame, CallGuestParticipant, MediaTransport};

fn transports(wt: bool) -> Vec<MediaTransport> {
    let mut v = vec![];
    if wt {
        v.push(MediaTransport {
            kind: "webtransport".into(),
            url: "https://chat.example.org:4433/v1/media/C1".into(),
            ticket: "wt-ticket".into(),
        });
    }
    v.push(MediaTransport {
        kind: "websocket".into(),
        url: "wss://chat.example.org/v1/media/C1".into(),
        ticket: "ws-ticket".into(),
    });
    v
}

fn admitted(wt: bool) -> Event {
    Event::Frame(CallGuestFrame::Admitted {
        call: "C1".into(),
        guest: "G1".into(),
        transports: transports(wt),
        limits: None,
        expires: 0,
        e2ee: None,
        role: None,
        qa: None,
    })
}

const GROUP_B64: &str = "MDEyMzQ1Njc4OWFiY2RlZg"; // b"0123456789abcdef"

fn admitted_e2ee(suite: &str, group: &str) -> Event {
    Event::Frame(CallGuestFrame::Admitted {
        call: "C1".into(),
        guest: "G1".into(),
        transports: transports(false),
        limits: None,
        expires: 0,
        e2ee: Some(CallE2ee {
            suite: suite.into(),
            group_id: group.into(),
            epoch: 3,
        }),
        role: None,
        qa: None,
    })
}

/// A model that joined and is waiting for a member.
fn waiting(webtransport: bool) -> Model {
    let mut m = Model::new(webtransport);
    m.update(Event::Join {
        name: "  Ada  ".into(),
    });
    m.update(Event::JoinAccepted {
        guest_id: "G1".into(),
        guest_secret: "s3cret".into(),
    });
    m.update(Event::Frame(CallGuestFrame::Waiting {
        call: "C1".into(),
        guest: "G1".into(),
        display_name: "Ada".into(),
    }));
    m
}

fn in_call() -> Model {
    let mut m = waiting(false);
    m.update(admitted(false));
    m.update(Event::MediaConnected);
    m
}

#[test]
fn names_are_one_to_eighty_characters_after_trimming() {
    assert_eq!(check_name("  Ada "), Ok("Ada".to_owned()));
    assert_eq!(check_name("   "), Err(NameError::Empty));
    assert_eq!(check_name(&"é".repeat(80)), Ok("é".repeat(80)));
    assert_eq!(check_name(&"é".repeat(81)), Err(NameError::TooLong));
    assert_eq!(check_name("A\u{7}da"), Err(NameError::Control));
}

#[test]
fn the_address_gives_the_prefix_and_the_code() {
    let p = parse_place("/call/AbC-_123").expect("plain");
    assert_eq!((p.base.as_str(), p.code.as_str()), ("", "AbC-_123"));
    let p = parse_place("/parla/call/xyz").expect("prefixed");
    assert_eq!((p.base.as_str(), p.code.as_str()), ("/parla", "xyz"));
    assert!(parse_place("/call/").is_none());
    assert!(parse_place("/call/a/b").is_none());
    assert!(parse_place("/call/a%20b").is_none());
    assert!(parse_place("/somewhere/else").is_none());
}

#[test]
fn entry_and_socket_addresses_stay_on_this_server() {
    let p = parse_place("/parla/call/xyz").unwrap();
    assert_eq!(
        entry_url("https://chat.example.org", &p),
        "https://chat.example.org/parla/v1/call-guests/xyz"
    );
    assert_eq!(
        socket_url("https://chat.example.org", &p).as_deref(),
        Some("wss://chat.example.org/parla/v1/call-guests/socket")
    );
    assert_eq!(
        socket_url("http://127.0.0.1:8085", &p).as_deref(),
        Some("ws://127.0.0.1:8085/parla/v1/call-guests/socket")
    );
    assert_eq!(socket_url("ftp://x", &p), None);
}

#[test]
fn the_ticket_travels_in_the_address() {
    assert_eq!(
        with_ticket("wss://h/v1/media/C", "t-1"),
        "wss://h/v1/media/C?ticket=t-1"
    );
    assert_eq!(with_ticket("wss://h/m?x=1", "t"), "wss://h/m?x=1&ticket=t");
}

#[test]
fn webtransport_goes_first_only_when_the_browser_has_it() {
    let both = plan(&transports(true), true);
    assert_eq!(
        both,
        vec![
            Attempt {
                kind: Transport::WebTransport,
                url: "https://chat.example.org:4433/v1/media/C1?ticket=wt-ticket".into()
            },
            Attempt {
                kind: Transport::WebSocket,
                url: "wss://chat.example.org/v1/media/C1?ticket=ws-ticket".into()
            },
        ]
    );
    let no_wt = plan(&transports(true), false);
    assert_eq!(no_wt.len(), 1);
    assert_eq!(no_wt[0].kind, Transport::WebSocket);
    let odd = vec![MediaTransport {
        kind: "carrier-pigeon".into(),
        url: "x".into(),
        ticket: "y".into(),
    }];
    assert!(plan(&odd, true).is_empty());
}

#[test]
fn http_answers_map_to_refusals() {
    assert_eq!(refusal(404, ""), Refusal::NotFound);
    assert_eq!(refusal(400, "{}"), Refusal::BadName);
    assert_eq!(
        refusal(
            429,
            r#"{"error":"rate_limited","detail":{"retry_after_s":42}}"#
        ),
        Refusal::RateLimited(42)
    );
    assert_eq!(refusal(429, "nonsense"), Refusal::RateLimited(0));
    assert_eq!(refusal(422, ""), Refusal::Unavailable);
    assert_eq!(refusal(503, ""), Refusal::Network);
}

#[test]
fn frames_parse_from_the_socket() {
    let f = parse_frame(r#"{"type":"denied","call":"C1","guest":"G1"}"#);
    assert_eq!(
        f,
        Some(CallGuestFrame::Denied {
            call: "C1".into(),
            guest: "G1".into()
        })
    );
    assert_eq!(parse_frame("not json"), None);
}

#[test]
fn a_bad_name_stays_on_the_form() {
    let mut m = Model::new(true);
    let fx = m.update(Event::Join { name: " ".into() });
    assert!(fx.is_empty());
    assert_eq!(m.phase, Phase::Setup);
    assert_eq!(m.name_error, Some(NameError::Empty));
}

#[test]
fn joining_posts_the_name_then_opens_the_socket() {
    let mut m = Model::new(true);
    let fx = m.update(Event::Join {
        name: "  Ada  ".into(),
    });
    assert_eq!(fx, vec![Effect::PostEntry { name: "Ada".into() }]);
    assert_eq!(m.phase, Phase::Joining);
    // A second click while the request runs does nothing.
    assert!(m.update(Event::Join { name: "Ada".into() }).is_empty());
    let fx = m.update(Event::JoinAccepted {
        guest_id: "G1".into(),
        guest_secret: "s3cret".into(),
    });
    assert_eq!(
        fx,
        vec![Effect::OpenSocket {
            secret: "s3cret".into()
        }]
    );
    assert_eq!(m.phase, Phase::Waiting);
}

#[test]
fn refusals_of_the_entry() {
    let mut m = Model::new(true);
    m.update(Event::Join { name: "Ada".into() });
    m.update(Event::JoinRefused(Refusal::NotFound));
    assert_eq!(m.phase, Phase::Done(Outcome::LinkInvalid));

    let mut m = Model::new(true);
    m.update(Event::Join { name: "Ada".into() });
    m.update(Event::JoinRefused(Refusal::RateLimited(30)));
    assert_eq!(m.phase, Phase::Setup);
    assert_eq!(m.join_error, Some(Refusal::RateLimited(30)));
    // The form works again.
    assert_eq!(
        m.update(Event::Join { name: "Ada".into() }),
        vec![Effect::PostEntry { name: "Ada".into() }]
    );
    assert_eq!(m.join_error, None);

    let mut m = Model::new(true);
    m.update(Event::Join { name: "Ada".into() });
    m.update(Event::JoinRefused(Refusal::Unavailable));
    assert_eq!(m.phase, Phase::Done(Outcome::Unavailable));
}

#[test]
fn admitted_connects_the_media_as_the_guest() {
    let mut m = waiting(true);
    m.mic = true;
    let fx = m.update(admitted(true));
    assert_eq!(m.phase, Phase::Connecting);
    assert_eq!(
        fx,
        vec![Effect::ConnectMedia {
            user_id: "guest:G1".into(),
            meeting_id: "C1".into(),
            attempt: Attempt {
                kind: Transport::WebTransport,
                url: "https://chat.example.org:4433/v1/media/C1?ticket=wt-ticket".into()
            },
        }]
    );
    let fx = m.update(Event::MediaConnected);
    assert_eq!(m.phase, Phase::InCall);
    assert_eq!(fx, vec![Effect::SetMic(true), Effect::SetCamera(false)]);
}

#[test]
fn a_failed_transport_falls_back_to_the_next() {
    let mut m = waiting(true);
    m.update(admitted(true));
    let fx = m.update(Event::MediaLost);
    assert_eq!(
        fx,
        vec![
            Effect::DisconnectMedia,
            Effect::ConnectMedia {
                user_id: "guest:G1".into(),
                meeting_id: "C1".into(),
                attempt: Attempt {
                    kind: Transport::WebSocket,
                    url: "wss://chat.example.org/v1/media/C1?ticket=ws-ticket".into()
                },
            }
        ]
    );
    assert_eq!(m.phase, Phase::Connecting);
}

#[test]
fn lost_media_asks_for_fresh_tickets_a_few_times_then_gives_up() {
    let mut m = in_call();
    for _ in 0..3 {
        let fx = m.update(Event::MediaLost);
        assert_eq!(
            fx,
            vec![
                Effect::DisconnectMedia,
                Effect::CloseSocket,
                Effect::OpenSocket {
                    secret: "s3cret".into()
                }
            ]
        );
        assert_eq!(m.phase, Phase::Connecting);
    }
    let fx = m.update(Event::MediaLost);
    assert_eq!(fx, vec![Effect::DisconnectMedia, Effect::CloseSocket]);
    assert_eq!(m.phase, Phase::Done(Outcome::Failed));
}

#[test]
fn fresh_tickets_while_in_the_call_change_nothing() {
    let mut m = in_call();
    assert!(m.update(admitted(false)).is_empty());
    assert_eq!(m.phase, Phase::InCall);
}

#[test]
fn decisions_end_the_page() {
    for (frame, outcome) in [
        (
            CallGuestFrame::Denied {
                call: "C1".into(),
                guest: "G1".into(),
            },
            Outcome::Denied,
        ),
        (
            CallGuestFrame::Removed {
                call: "C1".into(),
                guest: "G1".into(),
            },
            Outcome::Removed,
        ),
        (
            CallGuestFrame::Ended {
                call: "C1".into(),
                guest: "G1".into(),
            },
            Outcome::Ended,
        ),
    ] {
        let mut m = in_call();
        let fx = m.update(Event::Frame(frame));
        assert_eq!(fx, vec![Effect::DisconnectMedia, Effect::CloseSocket]);
        assert_eq!(m.phase, Phase::Done(outcome));
        // The close that follows changes nothing.
        assert!(m.update(Event::SocketClosed { code: 4023 }).is_empty());
        assert_eq!(m.phase, Phase::Done(outcome));
    }
}

#[test]
fn close_codes_without_a_frame() {
    let mut m = waiting(false);
    m.update(Event::SocketClosed { code: 4003 });
    assert_eq!(m.phase, Phase::Done(Outcome::Denied));

    let mut m = in_call();
    m.update(Event::SocketClosed { code: 4023 });
    assert_eq!(m.phase, Phase::Done(Outcome::Removed));

    // A dropped network connection reopens the socket a few times.
    let mut m = waiting(false);
    for _ in 0..3 {
        assert_eq!(
            m.update(Event::SocketClosed { code: 1006 }),
            vec![Effect::OpenSocket {
                secret: "s3cret".into()
            }]
        );
        assert_eq!(m.phase, Phase::Waiting);
    }
    m.update(Event::SocketClosed { code: 1006 });
    assert_eq!(m.phase, Phase::Done(Outcome::Failed));
}

#[test]
fn toggles_reach_the_media_only_in_the_call() {
    let mut m = Model::new(true);
    assert!(m.update(Event::ToggleMic).is_empty());
    assert!(m.mic);
    let mut m = in_call();
    assert_eq!(m.update(Event::ToggleCamera), vec![Effect::SetCamera(true)]);
    assert_eq!(
        m.update(Event::ToggleCamera),
        vec![Effect::SetCamera(false)]
    );
    assert_eq!(m.update(Event::ToggleMic), vec![Effect::SetMic(true)]);
}

#[test]
fn leaving_closes_everything() {
    let mut m = in_call();
    assert_eq!(
        m.update(Event::Leave),
        vec![Effect::DisconnectMedia, Effect::CloseSocket]
    );
    assert_eq!(m.phase, Phase::Done(Outcome::Left));
    assert!(m.update(Event::Leave).is_empty());
}

#[test]
fn participants_are_kept_and_labelled() {
    let mut m = waiting(false);
    m.update(Event::Frame(CallGuestFrame::Participants {
        call: "C1".into(),
        participants: vec![
            CallGuestParticipant {
                user: "U1".into(),
                display_name: "Grace".into(),
                guest: false,
            },
            CallGuestParticipant {
                user: "guest:G2".into(),
                display_name: "Linus".into(),
                guest: true,
            },
        ],
    }));
    assert_eq!(m.participants.len(), 2);
    assert_eq!(label(&m.participants[0]), "Grace");
    assert_eq!(label(&m.participants[1]), "Linus (guest)");
    assert_eq!(m.name_of("guest:G2").as_deref(), Some("Linus (guest)"));
    assert_eq!(m.name_of("U9"), None);
}

fn chrome() -> Support {
    Support {
        webassembly: true,
        websocket: true,
        get_user_media: true,
        video_encoder: true,
        video_decoder: true,
        audio_worklet: true,
        track_processor_window: true,
        track_processor_worker: true,
        webtransport: true,
    }
}

#[test]
fn chrome_and_safari_are_supported() {
    assert_eq!(verdict(&chrome()), Ok(()));
    // Safari: the track processor only in workers.
    let safari = Support {
        track_processor_window: false,
        webtransport: false,
        ..chrome()
    };
    assert_eq!(verdict(&safari), Ok(()));
}

#[test]
fn a_browser_without_track_processors_or_webcodecs_is_not() {
    // Firefox: WebCodecs and WebTransport, but no MediaStreamTrackProcessor
    // anywhere.
    let firefox = Support {
        track_processor_window: false,
        track_processor_worker: false,
        ..chrome()
    };
    assert_eq!(verdict(&firefox), Err(vec![Missing::TrackProcessor]));
    let old = Support {
        video_encoder: false,
        audio_worklet: false,
        ..chrome()
    };
    assert_eq!(
        verdict(&old),
        Err(vec![Missing::WebCodecs, Missing::AudioWorklet])
    );
}

#[test]
fn every_string_is_written_and_the_browser_advice_names_the_browsers() {
    for t in Text::ALL {
        assert!(!t.get().trim().is_empty(), "{t:?}");
    }
    let advice = Text::UseAnotherBrowser.get();
    for b in ["Chrome", "Edge", "Brave", "Safari"] {
        assert!(advice.contains(b), "{advice}");
    }
}

// ------------------------------------------------------------- encryption

fn group() -> Vec<u8> {
    b"0123456789abcdef".to_vec()
}

#[test]
fn a_plain_call_stays_plain_as_before() {
    let mut m = waiting(false);
    let fx = m.update(admitted(false));
    assert!(
        matches!(fx.as_slice(), [Effect::ConnectMedia { .. }]),
        "{fx:?}"
    );
    assert_eq!(m.protection, Protection::Plain);
}

#[test]
fn an_encrypted_call_starts_key_distribution_before_the_media() {
    let mut m = waiting(false);
    assert_eq!(m.protection, Protection::Unknown);
    let fx = m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    match fx.as_slice() {
        [
            Effect::StartE2ee { call, group_id },
            Effect::WaitForKeys,
            Effect::ConnectMedia { .. },
        ] => {
            assert_eq!(call, "C1");
            assert_eq!(*group_id, group());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(m.protection, Protection::Securing);
    // The socket's MLS frames go to the session.
    let commit = CallGuestFrame::E2eeCommit {
        call: "C1".into(),
        epoch: 3,
        commit: "AAAA".into(),
    };
    assert_eq!(
        m.update(Event::Frame(commit.clone())),
        vec![Effect::E2ee(commit)]
    );
    let welcome = CallGuestFrame::E2eeWelcome {
        call: "C1".into(),
        epoch: 3,
        welcome: "AAAA".into(),
    };
    assert_eq!(
        m.update(Event::Frame(welcome.clone())),
        vec![Effect::E2ee(welcome)]
    );
    // Keys in: secured; a late timeout changes nothing.
    assert!(m.update(Event::Secured).is_empty());
    assert_eq!(m.protection, Protection::Secured);
    assert!(m.update(Event::KeysTimeout).is_empty());
    assert_eq!(m.phase, Phase::Connecting);
}

#[test]
fn keys_that_never_come_end_the_page_without_sending_anything() {
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::MediaConnected);
    let fx = m.update(Event::KeysTimeout);
    assert_eq!(m.phase, Phase::Done(Outcome::NotSecured));
    assert!(fx.contains(&Effect::DisconnectMedia), "{fx:?}");
    assert!(fx.contains(&Effect::CloseSocket));
    assert_ne!(Outcome::NotSecured.text().get(), "");
}

#[test]
fn an_unknown_suite_is_refused_not_downgraded() {
    for (suite, group) in [
        ("mls1-0x0003+sframe-0x0005", GROUP_B64),
        (SUITE_NAME, "short"),
    ] {
        let mut m = waiting(false);
        let fx = m.update(admitted_e2ee(suite, group));
        assert_eq!(m.phase, Phase::Done(Outcome::EncryptionUnsupported));
        assert!(!fx.iter().any(|e| matches!(e, Effect::ConnectMedia { .. })));
    }
}

#[test]
fn fresh_tickets_for_the_same_group_rejoin_the_group_only() {
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::MediaConnected);
    m.update(Event::Secured);
    // The socket dropped and was reopened: commits may have been missed.
    let fx = m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    assert_eq!(fx, vec![Effect::E2eeReconnected]);
    assert_eq!(m.protection, Protection::Secured);
}

#[test]
fn a_call_that_was_encrypted_never_continues_in_the_clear() {
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::MediaConnected);
    m.update(admitted(false));
    assert_eq!(m.phase, Phase::Done(Outcome::NotSecured));
}

#[test]
fn a_new_group_starts_a_new_session() {
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::MediaConnected);
    m.update(Event::Secured);
    let fx = m.update(admitted_e2ee(SUITE_NAME, "ZmVkY2JhOTg3NjU0MzIxMA"));
    assert!(
        matches!(
            fx.as_slice(),
            [Effect::StartE2ee { .. }, Effect::WaitForKeys]
        ),
        "{fx:?}"
    );
    assert_eq!(m.protection, Protection::Securing);
}

#[test]
fn retry_and_removal_from_the_group() {
    let mut m = in_call();
    assert!(
        m.update(Event::RetryKeys).is_empty(),
        "nothing to retry in a plain call"
    );
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::MediaConnected);
    assert_eq!(m.update(Event::RetryKeys), vec![Effect::RejoinGroup]);
    m.update(Event::GroupRemoved);
    assert_eq!(m.phase, Phase::Done(Outcome::Removed));
}

#[test]
fn mls_frames_of_a_plain_call_or_after_the_end_are_ignored() {
    let commit = CallGuestFrame::E2eeCommit {
        call: "C1".into(),
        epoch: 0,
        commit: "AAAA".into(),
    };
    let mut m = in_call();
    assert!(m.update(Event::Frame(commit.clone())).is_empty());
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::Leave);
    assert!(m.update(Event::Frame(commit)).is_empty());
}

#[test]
fn a_plain_call_that_becomes_encrypted_restarts_its_media_with_the_hook() {
    let mut m = in_call();
    assert_eq!(m.protection, Protection::Plain);
    let fx = m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    match fx.as_slice() {
        [
            Effect::StartE2ee { .. },
            Effect::WaitForKeys,
            Effect::DisconnectMedia,
            Effect::ConnectMedia { .. },
        ] => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(m.phase, Phase::Connecting);
    assert_eq!(m.protection, Protection::Securing);
}

#[test]
fn a_new_group_id_mid_call_keeps_the_media_and_secures_again() {
    // The server reset an orphaned group: a fresh Admitted names the new id at epoch 0.
    let mut m = waiting(false);
    m.update(admitted_e2ee(SUITE_NAME, GROUP_B64));
    m.update(Event::MediaConnected);
    m.update(Event::Secured);
    let phase = m.phase;
    let fx = m.update(admitted_e2ee(SUITE_NAME, "ZmVkY2JhOTg3NjU0MzIxMA"));
    assert!(
        matches!(
            fx.as_slice(),
            [Effect::StartE2ee { group_id, .. }, Effect::WaitForKeys] if group_id == b"fedcba9876543210"
        ),
        "{fx:?}"
    );
    assert_eq!(m.phase, phase, "the media stays up while the keys come");
    m.update(Event::Secured);
    assert_eq!(m.protection, Protection::Secured);
}
