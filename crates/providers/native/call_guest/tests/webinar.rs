//! The guest page in a webinar (design doc
//! docs/specs/2026-11-29-call-webinars-design.md, sections 3.6 and 8): the
//! new guest socket frames, the attendee mode (no capture), promotion to the
//! stage and back, hands, reactions and Q&A.

use std::collections::{BTreeMap, HashMap};

use native_call_guest::model::{Effect, Event, Model, Phase, parse_events};
use native_call_guest::strings::Text;
use native_call_guest::webinar::{
    ASK_INTERVAL_MS, MAX_QUESTION_CHARS, Notice, Outgoing, Question, QuestionError, QuestionState,
    REACTIONS, Role, WebinarFrame, check_question, sorted,
};
use protocol::{CallGuestFrame, MediaTransport};

fn admitted() -> Event {
    Event::Frame(CallGuestFrame::Admitted {
        call: "C1".into(),
        guest: "G1".into(),
        transports: vec![MediaTransport {
            kind: "websocket".into(),
            url: "wss://chat.example.org/v1/media/C1".into(),
            ticket: "ws-ticket".into(),
        }],
        limits: None,
        expires: 0,
        e2ee: None,
        role: None,
        qa: None,
    })
}

fn joined() -> Model {
    let mut m = Model::new(false);
    m.update(Event::Join { name: "Ada".into() });
    m.update(Event::JoinAccepted {
        guest_id: "G1".into(),
        guest_secret: "s".into(),
    });
    m
}

fn role(r: Role) -> Event {
    Event::Webinar(WebinarFrame::Role { role: r })
}

/// A guest admitted straight into a webinar's audience, media up.
fn attendee() -> Model {
    let mut m = joined();
    m.update(role(Role::Attendee));
    m.update(admitted());
    m.update(Event::MediaConnected);
    m
}

fn question(id: &str, votes: u32, ts: i64, state: QuestionState) -> Question {
    Question {
        id: id.into(),
        text: format!("question {id}"),
        author: Some("U1".into()),
        anonymous: false,
        ts,
        votes,
        voted: false,
        mine: false,
        state,
        deleted: false,
    }
}

fn sent(fx: &[Effect]) -> Vec<Outgoing> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(o) => Some(o.clone()),
            _ => None,
        })
        .collect()
}

// ----------------------------------------------------------------- frames

#[test]
fn the_new_server_frames_parse() {
    let ev = parse_events(r#"{"type":"role","call":"C1","role":"panelist"}"#);
    assert_eq!(ev, vec![role(Role::Panelist)]);
    let ev = parse_events(r#"{"type":"audience","call":"C1","attendees":42}"#);
    assert_eq!(
        ev,
        vec![Event::Webinar(WebinarFrame::Audience { attendees: 42 })]
    );
    let ev = parse_events(
        r#"{"type":"question","question":{"id":"Q1","text":"Why?","anonymous":true,"ts":5,"votes":2,"state":"open"}}"#,
    );
    let Event::Webinar(WebinarFrame::Question { question: q }) = &ev[0] else {
        panic!("{ev:?}")
    };
    assert_eq!(
        (q.id.as_str(), q.author.as_deref(), q.anonymous, q.votes),
        ("Q1", None, true, 2)
    );
    assert_eq!(
        (q.state, q.voted, q.mine, q.deleted),
        (QuestionState::Open, false, false, false)
    );
    let ev = parse_events(r#"{"type":"question_votes","votes":{"Q1":3,"Q2":0}}"#);
    assert_eq!(
        ev,
        vec![Event::Webinar(WebinarFrame::QuestionVotes {
            votes: HashMap::from([("Q1".into(), 3), ("Q2".into(), 0)])
        })]
    );
    let ev = parse_events(r#"{"type":"reactions","call":"C1","counts":{"👏":12},"ts":9}"#);
    assert_eq!(
        ev,
        vec![Event::Webinar(WebinarFrame::Reactions {
            counts: BTreeMap::from([("👏".into(), 12)])
        })]
    );
    // The call guest frames parse too.
    let ev = parse_events(r#"{"type":"denied","call":"C1","guest":"G1"}"#);
    assert_eq!(
        ev,
        vec![Event::Frame(CallGuestFrame::Denied {
            call: "C1".into(),
            guest: "G1".into()
        })]
    );
    assert!(parse_events("nonsense").is_empty());
    assert!(parse_events(r#"{"type":"role","role":"emperor"}"#).is_empty());
}

#[test]
fn a_role_in_admitted_comes_before_the_admission() {
    let ev = parse_events(
        r#"{"type":"admitted","call":"C1","guest":"G1","transports":[],"expires":0,"role":"attendee"}"#,
    );
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0], role(Role::Attendee));
    assert!(matches!(
        ev[1],
        Event::Frame(CallGuestFrame::Admitted { .. })
    ));
    // Without a role (a meeting) only the admission.
    let ev =
        parse_events(r#"{"type":"admitted","call":"C1","guest":"G1","transports":[],"expires":0}"#);
    assert_eq!(ev.len(), 1);
}

#[test]
fn the_guest_frames_are_the_wire_json() {
    let json = |o: Outgoing| serde_json::to_value(o).unwrap();
    assert_eq!(
        json(Outgoing::Hand { up: true }),
        serde_json::json!({"type":"hand","up":true})
    );
    assert_eq!(
        json(Outgoing::Question {
            text: "Why?".into(),
            anonymous: true
        }),
        serde_json::json!({"type":"question","text":"Why?","anonymous":true})
    );
    assert_eq!(
        json(Outgoing::Vote {
            question: "Q1".into(),
            on: false
        }),
        serde_json::json!({"type":"vote","question":"Q1","on":false})
    );
    assert_eq!(
        json(Outgoing::Reaction {
            emoji: "🎉".into()
        }),
        serde_json::json!({"type":"reaction","emoji":"🎉"})
    );
}

// ---------------------------------------------------------------- meeting

#[test]
fn without_a_webinar_the_page_is_a_meeting_as_before() {
    let mut m = joined();
    m.update(Event::ToggleMic);
    m.update(admitted());
    assert_eq!(
        m.update(Event::MediaConnected),
        vec![Effect::SetMic(true), Effect::SetCamera(false)]
    );
    assert_eq!(m.role, None);
    assert!(!m.is_webinar() && !m.attendee());
    // Webinar actions do nothing in a meeting.
    assert!(m.update(Event::ToggleHand).is_empty());
    assert!(
        m.update(Event::React {
            emoji: "👏".into()
        })
        .is_empty()
    );
    assert!(
        m.update(Event::Ask {
            text: "Hi".into(),
            anonymous: false,
            now_ms: 0.0
        })
        .is_empty()
    );
}

// --------------------------------------------------------------- attendee

#[test]
fn an_attendee_never_captures() {
    let mut m = joined();
    // Wanted before joining, then admitted into the audience.
    m.update(Event::ToggleMic);
    m.update(Event::ToggleCamera);
    m.update(role(Role::Attendee));
    assert!(!m.mic && !m.camera);
    m.update(admitted());
    assert_eq!(
        m.update(Event::MediaConnected),
        vec![Effect::SetMic(false), Effect::SetCamera(false)]
    );
    assert!(m.attendee() && m.is_webinar());
    // The toggles do nothing in the audience.
    assert!(m.update(Event::ToggleMic).is_empty());
    assert!(m.update(Event::ToggleCamera).is_empty());
    assert!(!m.mic && !m.camera);
    // Joining the audience is no promotion or demotion: no notice.
    assert_eq!(m.webinar.notice, None);
}

#[test]
fn an_attendee_role_after_the_media_stops_any_capture() {
    let mut m = joined();
    m.update(Event::ToggleMic);
    m.update(admitted());
    m.update(Event::MediaConnected);
    assert_eq!(
        m.update(role(Role::Attendee)),
        vec![Effect::SetMic(false), Effect::SetCamera(false)]
    );
    assert!(!m.mic);
    assert_eq!(m.webinar.notice, None);
}

#[test]
fn the_audience_count_is_kept() {
    let mut m = attendee();
    assert_eq!(m.webinar.attendees, None);
    m.update(Event::Webinar(WebinarFrame::Audience { attendees: 120 }));
    assert_eq!(m.webinar.attendees, Some(120));
    assert_eq!(Text::Watching.with_count(120), "120 watching");
}

#[test]
fn raising_and_lowering_a_hand() {
    let mut m = attendee();
    assert_eq!(
        sent(&m.update(Event::ToggleHand)),
        vec![Outgoing::Hand { up: true }]
    );
    assert!(m.webinar.hand);
    assert_eq!(
        sent(&m.update(Event::ToggleHand)),
        vec![Outgoing::Hand { up: false }]
    );
    assert!(!m.webinar.hand);
}

#[test]
fn reactions_go_out_and_summed_ones_come_in() {
    let mut m = attendee();
    assert_eq!(
        sent(&m.update(Event::React {
            emoji: REACTIONS[0].into()
        })),
        vec![Outgoing::Reaction {
            emoji: REACTIONS[0].into()
        }]
    );
    assert!(
        m.update(Event::React {
            emoji: String::new()
        })
        .is_empty()
    );
    let fx = m.update(Event::Webinar(WebinarFrame::Reactions {
        counts: BTreeMap::from([("👏".into(), 12), ("🎉".into(), 3)]),
    }));
    assert_eq!(fx, vec![Effect::ShowReactions]);
    assert_eq!(m.webinar.reactions.get("👏"), Some(&12));
    assert_eq!(m.webinar.reactions_seq, 1);
    // Empty sums show nothing.
    let fx = m.update(Event::Webinar(WebinarFrame::Reactions {
        counts: BTreeMap::new(),
    }));
    assert!(fx.is_empty());
}

// -------------------------------------------------------------------- Q&A

#[test]
fn questions_are_checked_like_the_route() {
    assert_eq!(check_question("  Why?\n "), Ok("Why?".to_owned()));
    assert_eq!(check_question("a\nb"), Ok("a\nb".to_owned()));
    assert_eq!(check_question("   "), Err(QuestionError::Empty));
    assert_eq!(
        check_question(&"é".repeat(MAX_QUESTION_CHARS)),
        Ok("é".repeat(MAX_QUESTION_CHARS))
    );
    assert_eq!(
        check_question(&"é".repeat(MAX_QUESTION_CHARS + 1)),
        Err(QuestionError::TooLong)
    );
    assert_eq!(check_question("a\u{7}b"), Err(QuestionError::Control));
}

#[test]
fn asking_sends_the_question_at_most_every_ten_seconds() {
    let mut m = attendee();
    let fx = m.update(Event::Ask {
        text: " Why? ".into(),
        anonymous: true,
        now_ms: 1_000.0,
    });
    assert_eq!(
        sent(&fx),
        vec![Outgoing::Question {
            text: "Why?".into(),
            anonymous: true
        }]
    );
    assert!(fx.contains(&Effect::QuestionSent));
    let fx = m.update(Event::Ask {
        text: "Again".into(),
        anonymous: false,
        now_ms: 1_000.0 + ASK_INTERVAL_MS - 1.0,
    });
    assert!(fx.is_empty());
    assert_eq!(m.webinar.qa_error, Some(QuestionError::TooSoon));
    let fx = m.update(Event::Ask {
        text: " ".into(),
        anonymous: false,
        now_ms: 1_000.0 + ASK_INTERVAL_MS,
    });
    assert!(fx.is_empty());
    assert_eq!(m.webinar.qa_error, Some(QuestionError::Empty));
    let fx = m.update(Event::Ask {
        text: "Again".into(),
        anonymous: false,
        now_ms: 1_000.0 + ASK_INTERVAL_MS,
    });
    assert_eq!(sent(&fx).len(), 1);
    assert_eq!(m.webinar.qa_error, None);
}

#[test]
fn own_questions_are_recognised_even_anonymous() {
    let mut m = attendee();
    m.update(Event::Ask {
        text: "Mine?".into(),
        anonymous: true,
        now_ms: 0.0,
    });
    let mut q = question("Q1", 0, 1, QuestionState::Open);
    q.text = "Mine?".into();
    q.author = None;
    q.anonymous = true;
    m.update(Event::Webinar(WebinarFrame::Question { question: q }));
    // By the author's relay identity too.
    let mut q = question("Q2", 0, 2, QuestionState::Open);
    q.author = Some("guest:G1".into());
    m.update(Event::Webinar(WebinarFrame::Question { question: q }));
    // Someone else's question with the same text later is not mine.
    let mut q = question("Q3", 0, 3, QuestionState::Open);
    q.text = "Mine?".into();
    m.update(Event::Webinar(WebinarFrame::Question { question: q }));
    let mine: Vec<(&str, bool)> = m
        .webinar
        .questions
        .iter()
        .map(|q| (q.id.as_str(), q.mine))
        .collect();
    assert_eq!(mine, vec![("Q1", true), ("Q2", true), ("Q3", false)]);
    // Nobody votes for their own.
    assert!(
        m.update(Event::Vote {
            question: "Q1".into()
        })
        .is_empty()
    );
}

#[test]
fn questions_are_sorted_open_by_votes_then_answered() {
    let mut m = attendee();
    for q in [
        question("A", 1, 10, QuestionState::Answered),
        question("B", 5, 20, QuestionState::Open),
        question("C", 5, 10, QuestionState::Open),
        question("D", 9, 30, QuestionState::Open),
        question("E", 2, 5, QuestionState::Dismissed),
    ] {
        m.update(Event::Webinar(WebinarFrame::Question { question: q }));
    }
    let ids: Vec<&str> = sorted(&m.webinar.questions)
        .iter()
        .map(|q| q.id.as_str())
        .collect();
    // Someone else's dismissed question is not shown.
    assert_eq!(ids, vec!["D", "C", "B", "A"]);
    // Votes change the order.
    m.update(Event::Webinar(WebinarFrame::QuestionVotes {
        votes: HashMap::from([("B".into(), 10)]),
    }));
    let ids: Vec<&str> = sorted(&m.webinar.questions)
        .iter()
        .map(|q| q.id.as_str())
        .collect();
    assert_eq!(ids, vec!["B", "D", "C", "A"]);
}

#[test]
fn a_changed_question_keeps_the_readers_vote_and_a_deleted_one_goes() {
    let mut m = attendee();
    m.update(Event::Webinar(WebinarFrame::Question {
        question: question("Q1", 0, 1, QuestionState::Open),
    }));
    assert_eq!(
        sent(&m.update(Event::Vote {
            question: "Q1".into()
        })),
        vec![Outgoing::Vote {
            question: "Q1".into(),
            on: true
        }]
    );
    assert!(m.webinar.questions[0].voted);
    assert_eq!(m.webinar.questions[0].votes, 1);
    // The frame carries no `voted`: the page keeps its own.
    m.update(Event::Webinar(WebinarFrame::Question {
        question: question("Q1", 1, 1, QuestionState::Answered),
    }));
    assert!(m.webinar.questions[0].voted);
    assert_eq!(m.webinar.questions[0].state, QuestionState::Answered);
    // Answered: no more votes.
    assert!(
        m.update(Event::Vote {
            question: "Q1".into()
        })
        .is_empty()
    );
    let mut gone = question("Q1", 1, 1, QuestionState::Answered);
    gone.deleted = true;
    m.update(Event::Webinar(WebinarFrame::Question { question: gone }));
    assert!(m.webinar.questions.is_empty());
}

#[test]
fn an_upvote_toggles() {
    let mut m = attendee();
    m.update(Event::Webinar(WebinarFrame::Question {
        question: question("Q1", 4, 1, QuestionState::Open),
    }));
    m.update(Event::Vote {
        question: "Q1".into(),
    });
    assert_eq!(
        sent(&m.update(Event::Vote {
            question: "Q1".into()
        })),
        vec![Outgoing::Vote {
            question: "Q1".into(),
            on: false
        }]
    );
    assert_eq!(
        (m.webinar.questions[0].voted, m.webinar.questions[0].votes),
        (false, 4)
    );
    assert!(
        m.update(Event::Vote {
            question: "nope".into()
        })
        .is_empty()
    );
}

#[test]
fn an_own_dismissed_question_stays_visible_to_its_author() {
    let mut m = attendee();
    let mut q = question("Q1", 0, 1, QuestionState::Dismissed);
    q.author = Some("guest:G1".into());
    m.update(Event::Webinar(WebinarFrame::Question { question: q }));
    assert_eq!(sorted(&m.webinar.questions).len(), 1);
}

// -------------------------------------------------------- stage and back

#[test]
fn promotion_asks_for_the_microphone_and_starts_muted() {
    let mut m = attendee();
    m.update(Event::ToggleHand);
    let fx = m.update(role(Role::Panelist));
    assert_eq!(fx, vec![Effect::AskMicrophone]);
    assert_eq!(m.role, Some(Role::Panelist));
    assert!(!m.mic && !m.camera && !m.webinar.hand);
    assert_eq!(m.webinar.notice, Some(Notice::OnStage));
    assert_eq!(Notice::OnStage.text(), Text::YouAreOnStage);
    // Now the toggles publish, through the same media path.
    assert_eq!(m.update(Event::ToggleMic), vec![Effect::SetMic(true)]);
    assert_eq!(m.update(Event::ToggleCamera), vec![Effect::SetCamera(true)]);
    // The notice goes when closed.
    m.update(Event::DismissNotice);
    assert_eq!(m.webinar.notice, None);
    // Host from panelist: nothing to ask.
    assert!(m.update(role(Role::Host)).is_empty());
    // The same role again: nothing.
    assert!(m.update(role(Role::Host)).is_empty());
}

#[test]
fn demotion_stops_capture() {
    let mut m = attendee();
    m.update(role(Role::Panelist));
    m.update(Event::ToggleMic);
    m.update(Event::ToggleCamera);
    let fx = m.update(role(Role::Attendee));
    assert_eq!(fx, vec![Effect::SetMic(false), Effect::SetCamera(false)]);
    assert!(!m.mic && !m.camera);
    assert_eq!(m.webinar.notice, Some(Notice::BackInAudience));
    assert_eq!(Notice::BackInAudience.text(), Text::BackInAudience);
    assert!(m.update(Event::ToggleMic).is_empty());
}

/// Two quick role changes can send the older role after the newer one; the
/// server then says the stored role again. The page follows the last frame.
#[test]
fn a_role_corrected_by_the_server_decides_the_buttons() {
    let mut m = attendee();
    for r in [Role::Panelist, Role::Attendee, Role::Panelist] {
        m.update(role(r));
    }
    assert!(!m.attendee() && !m.mic && !m.camera);
    assert_eq!(m.update(Event::ToggleMic), vec![Effect::SetMic(true)]);
    for r in [Role::Attendee, Role::Panelist, Role::Attendee] {
        m.update(role(r));
    }
    assert!(m.attendee() && !m.mic && !m.camera);
    assert!(m.update(Event::ToggleMic).is_empty());
}

#[test]
fn a_promotion_before_the_media_is_up_starts_muted_when_it_connects() {
    let mut m = joined();
    m.update(role(Role::Attendee));
    m.update(admitted());
    // Still connecting.
    assert_eq!(m.update(role(Role::Panelist)), vec![Effect::AskMicrophone]);
    assert_eq!(
        m.update(Event::MediaConnected),
        vec![Effect::SetMic(false), Effect::SetCamera(false)]
    );
    assert_eq!(m.phase, Phase::InCall);
}

#[test]
fn webinar_frames_after_the_end_are_ignored() {
    let mut m = attendee();
    m.update(Event::Leave);
    assert!(m.update(role(Role::Panelist)).is_empty());
    assert!(m.update(Event::ToggleHand).is_empty());
    assert_eq!(m.role, Some(Role::Attendee));
}

#[test]
fn every_webinar_string_is_written() {
    for t in [
        Text::Live,
        Text::Watching,
        Text::RaiseHand,
        Text::LowerHand,
        Text::Reactions,
        Text::OnStage,
        Text::YouAreOnStage,
        Text::BackInAudience,
        Text::Unmute,
        Text::TurnOnCamera,
        Text::Close,
        Text::Questions,
        Text::AskLabel,
        Text::AskAnonymously,
        Text::Ask,
        Text::Anonymous,
        Text::Answered,
        Text::Upvote,
        Text::NoQuestions,
    ] {
        assert!(Text::ALL.contains(&t), "{t:?}");
    }
    for e in [
        QuestionError::Empty,
        QuestionError::TooLong,
        QuestionError::Control,
        QuestionError::TooSoon,
    ] {
        assert!(!e.text().get().is_empty());
    }
    assert!(!REACTIONS.is_empty());
}
