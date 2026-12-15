use std::sync::Arc;

use domain::test_support::{Call, FakeProvider, cid, uid};
use domain::{Capabilities, ChatProvider, MediaCapability, NativeCallJoin, ProviderError};
use futures::executor::block_on;

#[test]
fn capability_is_off_by_default() {
    assert!(!Capabilities::default().native_calls);
}

#[test]
fn default_native_call_join_is_unsupported() {
    let f = FakeProvider::new("w1", uid("me"));
    let r = block_on(f.native_call_join(&cid("c1")));
    assert!(matches!(r, Err(ProviderError::Unsupported)));
    assert!(f.calls().is_empty());
}

#[test]
fn fake_returns_deterministic_join_and_logs_calls() {
    let f = FakeProvider::new("w1", uid("me")).with_capabilities(Capabilities {
        native_calls: true,
        ..Capabilities::default()
    });
    let a = block_on(f.native_call_join(&cid("c1"))).unwrap();
    let b = block_on(f.native_call_join(&cid("c2"))).unwrap();
    assert_eq!(a.meeting_id.as_ref(), "meeting-c1");
    assert_eq!(a.attendee_id.as_ref(), "attendee-me");
    assert_eq!(a.external_user_id.as_ref(), "me");
    assert_eq!(a.join_token.expose(), "join-token-c1");
    assert_eq!(b.join_token.expose(), "join-token-c2");
    assert_eq!(
        a.signaling_url.as_ref(),
        "wss://signal.example.test/control/meeting-c1"
    );
    assert_eq!(a.audio_host_url.as_ref(), "audio.example.test:443");
    assert_eq!(
        a.turn_control_url.as_deref(),
        Some("https://turn.example.test/v2/turn_sessions")
    );
    assert_eq!(a.video, MediaCapability::SendReceive);
    assert_eq!(a.content, MediaCapability::SendReceive);
    assert_eq!(
        f.calls(),
        vec![
            Call::NativeCallJoin(cid("c1")),
            Call::NativeCallJoin(cid("c2")),
        ]
    );
}

fn join_with(content: MediaCapability) -> NativeCallJoin {
    NativeCallJoin {
        meeting_id: Arc::from("m"),
        attendee_id: Arc::from("a"),
        external_user_id: Arc::from("e"),
        join_token: domain::SecretText::new("t0ken-value"),
        signaling_url: Arc::from("wss://s.example.test/control/m"),
        audio_host_url: Arc::from("a.example.test:443"),
        turn_control_url: Some(Arc::from("https://turn.example.test/v2/turn_sessions")),
        video: MediaCapability::SendReceive,
        content,
        gestures: None,
    }
}

#[test]
fn join_debug_hides_the_token() {
    let j = join_with(MediaCapability::SendReceive);
    let d = format!("{j:?}");
    assert!(!d.contains("t0ken-value"));
    assert!(d.contains("redacted"));
}

#[test]
fn media_capability_says_what_it_allows() {
    for (cap, send, receive) in [
        (MediaCapability::None, false, false),
        (MediaCapability::Receive, false, true),
        (MediaCapability::Send, true, false),
        (MediaCapability::SendReceive, true, true),
    ] {
        assert_eq!(cap.can_send(), send, "{cap:?} send");
        assert_eq!(cap.can_receive(), receive, "{cap:?} receive");
    }
    assert_eq!(MediaCapability::default(), MediaCapability::SendReceive);
}

#[test]
fn start_logs_a_start_not_a_join_and_needs_the_capability() {
    let f = FakeProvider::new("w1", uid("me"));
    assert!(matches!(
        block_on(f.native_call_start(&cid("c1"))),
        Err(ProviderError::Unsupported)
    ));
    let f = FakeProvider::new("w1", uid("me")).with_capabilities(Capabilities {
        native_calls: true,
        ..Capabilities::default()
    });
    let j = block_on(f.native_call_start(&cid("c1"))).unwrap();
    assert_eq!(j.meeting_id.as_ref(), "meeting-c1");
    assert_eq!(f.calls(), vec![Call::NativeCallStart(cid("c1"))]);
}

#[test]
fn the_fake_join_carries_a_gesture_codec_that_roundtrips() {
    use domain::test_support::FakeGestureCodec;
    use domain::{CallGesture, CallGestureCodec};
    let c = FakeGestureCodec;
    for g in [
        CallGesture::Hand(true),
        CallGesture::Hand(false),
        CallGesture::Reaction("heart".into()),
        CallGesture::StateWanted,
    ] {
        let sent = c.encode(&g);
        assert_eq!(sent.len(), 1);
        assert_eq!(c.decode(&sent[0].topic, &sent[0].data), Some(g));
    }
    assert_eq!(c.decode("other", b"hand:up"), None);
    assert_eq!(c.decode("gesture", &[0xff, 0xfe]), None);
}

#[test]
fn the_reaction_set_is_the_six_webinar_shortcodes() {
    assert_eq!(
        domain::CALL_REACTIONS,
        ["clap", "heart", "joy", "tada", "+1", "open_mouth"]
    );
}
