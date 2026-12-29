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
        state: LocalVideoState::On,
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Off,
    });
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(
        got,
        vec![
            CallEvent::LocalVideo {
                kind: VideoKind::Camera,
                state: LocalVideoState::Off,
            },
            CallEvent::LocalVideo {
                kind: VideoKind::Screen,
                state: LocalVideoState::On,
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

#[test]
fn a_camera_failure_or_refusal_is_never_coalesced_away() {
    let (tx, rx) = channel();
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::Failed("capture stopped".into()),
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Screen,
        state: LocalVideoState::On,
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Denied,
    });
    tx.send(CallEvent::LocalVideo {
        kind: VideoKind::Camera,
        state: LocalVideoState::Off,
    });
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(
        got,
        vec![
            CallEvent::LocalVideo {
                kind: VideoKind::Screen,
                state: LocalVideoState::Failed("capture stopped".into()),
            },
            CallEvent::LocalVideo {
                kind: VideoKind::Screen,
                state: LocalVideoState::On,
            },
            CallEvent::LocalVideo {
                kind: VideoKind::Camera,
                state: LocalVideoState::Denied,
            },
            CallEvent::LocalVideo {
                kind: VideoKind::Camera,
                state: LocalVideoState::Off,
            },
        ]
    );
}

#[test]
fn a_device_error_storm_queues_one_error_per_device() {
    let (tx, rx) = channel();
    for i in 0..10_000 {
        tx.send(CallEvent::CaptureError(format!("mic {i}")));
        tx.send(CallEvent::PlaybackError(format!("speaker {i}")));
    }
    assert_eq!(tx.queued(), 2);
    drop(tx);
    assert_eq!(
        block_on(rx.collect::<Vec<_>>()),
        vec![
            CallEvent::CaptureError("mic 9999".into()),
            CallEvent::PlaybackError("speaker 9999".into()),
        ]
    );
}

#[test]
fn a_waiting_receiver_is_woken_by_a_send() {
    use futures::task::{ArcWake, waker};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};

    struct Count(AtomicUsize);
    impl ArcWake for Count {
        fn wake_by_ref(this: &Arc<Self>) {
            this.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = waker(count.clone());
    let mut cx = Context::from_waker(&waker);
    let (tx, mut rx) = channel();

    assert_eq!(rx.poll_next_unpin(&mut cx), Poll::Pending);
    tx.send(CallEvent::Live);
    assert_eq!(count.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        rx.poll_next_unpin(&mut cx),
        Poll::Ready(Some(CallEvent::Live))
    );
    assert_eq!(rx.poll_next_unpin(&mut cx), Poll::Pending);
    drop(tx);
    assert_eq!(count.0.load(Ordering::SeqCst), 2);
    assert_eq!(rx.poll_next_unpin(&mut cx), Poll::Ready(None));
}

#[test]
fn a_dropped_connection_is_never_coalesced_away() {
    let (tx, rx) = channel();
    let at = std::time::SystemTime::UNIX_EPOCH;
    tx.send(CallEvent::Muted(true));
    tx.send(CallEvent::Dropped {
        reason: "first".into(),
        last_rx: at,
    });
    tx.send(CallEvent::Muted(false));
    tx.send(CallEvent::Dropped {
        reason: "second".into(),
        last_rx: at,
    });
    drop(tx);

    let got: Vec<CallEvent> = block_on(rx.collect());
    let dropped = got
        .iter()
        .filter(|e| matches!(e, CallEvent::Dropped { .. }))
        .count();
    assert_eq!(dropped, 2);
    assert_eq!(
        got.last(),
        Some(&CallEvent::Dropped {
            reason: "second".into(),
            last_rx: at,
        })
    );
}

fn hand(id: &str, up: bool) -> CallEvent {
    CallEvent::Hand {
        attendee_id: id.into(),
        external_user_id: format!("ext-{id}"),
        up,
    }
}

fn reaction(id: &str, emoji: &str) -> CallEvent {
    CallEvent::Reaction {
        attendee_id: id.into(),
        external_user_id: format!("ext-{id}"),
        emoji: emoji.into(),
    }
}

#[test]
fn a_hand_replaces_the_queued_hand_of_the_same_attendee_in_place() {
    let (tx, rx) = channel();
    tx.send(hand("a", true));
    tx.send(hand("b", true));
    tx.send(hand("a", false));
    drop(tx);
    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(got, vec![hand("a", false), hand("b", true)]);
}

#[test]
fn reactions_are_never_coalesced_but_only_the_newest_are_kept() {
    let (tx, rx) = channel();
    tx.send(reaction("a", "heart"));
    tx.send(reaction("a", "heart"));
    for i in 0..100 {
        tx.send(reaction("b", &format!("e{i}")));
    }
    tx.send(CallEvent::Left);
    drop(tx);
    let got: Vec<CallEvent> = block_on(rx.collect());
    let reactions: Vec<&CallEvent> = got
        .iter()
        .filter(|e| matches!(e, CallEvent::Reaction { .. }))
        .collect();
    assert_eq!(reactions.len(), super::events::MAX_QUEUED_REACTIONS);
    assert_eq!(reactions.last(), Some(&&reaction("b", "e99")));
    assert_eq!(got.last(), Some(&CallEvent::Left));
}

#[test]
fn hands_of_many_attendees_stay_bounded() {
    let (tx, rx) = channel();
    for i in 0..1000 {
        tx.send(hand(&format!("p{i}"), true));
    }
    drop(tx);
    let got: Vec<CallEvent> = block_on(rx.collect());
    assert_eq!(got.len(), super::events::MAX_QUEUED_HANDS);
    assert_eq!(got.last(), Some(&hand("p999", true)));
}

/// A microphone failure and the opened event after it reach the owner in the
/// order they were sent: later errors merge with neither side of it, and a
/// flood of other events drops none of them.
#[test]
fn a_microphone_failure_and_its_opening_keep_their_order() {
    let (tx, rx) = channel();
    let sent = [
        CallEvent::CaptureError("first".into()),
        CallEvent::CaptureOpened,
        CallEvent::CaptureError("second".into()),
        CallEvent::CaptureUnavailable("gone".into()),
        CallEvent::CaptureError("third".into()),
        CallEvent::CaptureOpened,
        CallEvent::CaptureDenied,
        CallEvent::CaptureOpened,
    ];
    for event in &sent {
        tx.send(event.clone());
        for i in 0..1_000 {
            tx.send(CallEvent::Speaking(vec![i.to_string()]));
        }
    }
    drop(tx);
    let got: Vec<CallEvent> = block_on(rx.collect::<Vec<_>>())
        .into_iter()
        .filter(|e| !matches!(e, CallEvent::Speaking(_)))
        .collect();
    assert_eq!(got, sent);
}
