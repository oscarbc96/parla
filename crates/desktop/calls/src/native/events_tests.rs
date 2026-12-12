//! The call event queue: one-shot events are never dropped, repeatable state
//! updates coalesce to the latest per kind, and the queue stays bounded.

use super::call::{CallEvent, Participant};
use super::events::channel;
use crate::frames::{LocalVideoState, VideoKind};
use futures::StreamExt;
use futures::executor::block_on;

fn person(id: &str) -> Participant {
    Participant {
        attendee_id: id.into(),
        ..Participant::default()
    }
}

#[test]
fn one_shot_events_survive_a_consumer_that_is_far_behind() {
    let (tx, rx) = channel();
    for i in 0..500 {
        tx.send(CallEvent::Speaking(vec![format!("a{i}")]));
        tx.send(CallEvent::Participants(vec![person(&format!("p{i}"))]));
        if i == 250 {
            tx.send(CallEvent::CaptureError("mic unplugged".into()));
        }
    }
    tx.send(CallEvent::PlaybackError("speaker gone".into()));
    tx.send(CallEvent::Failed {
        before_media: false,
        reason: "lost".into(),
    });
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    assert!(got.contains(&CallEvent::CaptureError("mic unplugged".into())));
    assert!(got.contains(&CallEvent::PlaybackError("speaker gone".into())));
    assert_eq!(
        got.last(),
        Some(&CallEvent::Failed {
            before_media: false,
            reason: "lost".into(),
        })
    );
}

#[test]
fn repeatable_events_coalesce_to_the_latest() {
    let (tx, rx) = channel();
    tx.send(CallEvent::Muted(true));
    tx.send(CallEvent::Speaking(vec!["a".into()]));
    tx.send(CallEvent::Muted(false));
    tx.send(CallEvent::Speaking(vec!["b".into()]));
    tx.send(CallEvent::ScreenShare(true));
    tx.send(CallEvent::VideoStreams(Vec::new()));
    tx.send(CallEvent::ScreenShare(false));
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(
        got,
        vec![
            CallEvent::Muted(false),
            CallEvent::Speaking(vec!["b".into()]),
            CallEvent::ScreenShare(false),
            CallEvent::VideoStreams(Vec::new()),
        ]
    );
}

#[test]
fn local_video_coalesces_per_kind() {
    let (tx, rx) = channel();
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Starting,
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::Starting,
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Failed("busy".into()),
    });
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(
        got,
        vec![
            CallEvent::LocalVideo {
                kind: VideoKind::Camera,
                state: LocalVideoState::Failed("busy".into()),
            },
            CallEvent::LocalVideo {
                kind: VideoKind::Screen,
                state: LocalVideoState::Starting,
            },
        ]
    );
}

#[test]
fn a_coalesced_update_keeps_its_place_before_later_one_shots() {
    let (tx, rx) = channel();
    tx.send(CallEvent::Connecting);
    tx.send(CallEvent::Participants(vec![person("a")]));
    tx.send(CallEvent::CaptureDenied);
    tx.send(CallEvent::Participants(vec![person("b")]));
    tx.send(CallEvent::Left);
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(
        got,
        vec![
            CallEvent::Connecting,
            CallEvent::Participants(vec![person("b")]),
            CallEvent::CaptureDenied,
            CallEvent::Left,
        ]
    );
}

#[test]
fn state_updates_alone_never_grow_the_queue() {
    let (tx, rx) = channel();
    for i in 0..10_000 {
        tx.send(CallEvent::Muted(i % 2 == 0));
        tx.send(CallEvent::Speaking(vec![i.to_string()]));
        tx.send(CallEvent::Participants(Vec::new()));
        tx.send(CallEvent::VideoStreams(Vec::new()));
        tx.send(CallEvent::ScreenShare(i % 3 == 0));
    }
    assert_eq!(tx.queued(), 5);
    drop(tx);
    assert_eq!(block_on(rx.collect::<Vec<_>>()).len(), 5);
}

#[test]
fn the_stream_ends_after_the_last_sender_and_the_queued_events() {
    let (tx, mut rx) = channel();
    let tx2 = tx.clone();
    tx.send(CallEvent::Live);
    drop(tx);
    assert_eq!(block_on(rx.next()), Some(CallEvent::Live));
    tx2.send(CallEvent::Left);
    drop(tx2);
    assert_eq!(block_on(rx.next()), Some(CallEvent::Left));
    assert_eq!(block_on(rx.next()), None);
}

#[test]
fn sends_after_the_receiver_is_gone_are_discarded() {
    let (tx, rx) = channel();
    drop(rx);
    tx.send(CallEvent::CaptureDenied);
    tx.send(CallEvent::Left);
    assert_eq!(tx.queued(), 0);
}
