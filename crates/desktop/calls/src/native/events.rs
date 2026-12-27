//! The queue that carries [`CallEvent`]s from the call engine to its owner.
//!
//! One-shot events (connecting, live, a missing, refused or reopened
//! microphone, a
//! camera or screen that failed or was refused, the final `Failed`, `Left` or `Dropped`)
//! are never dropped. Repeatable updates coalesce: mute, attendees, speakers,
//! remote videos, screen share, this person's camera or screen turning on or
//! off, and a microphone or speaker stream error (the owner reopens the device
//! once, whatever the count). A newer one replaces the queued one of the same
//! kind in place when no one-shot of that kind came after it, so a consumer
//! that is behind still gets the latest state, in order with the one-shots
//! around it. The queue therefore holds at most one update per kind plus the
//! one-shots, which come from the call's life cycle and the person's own
//! actions; sending never blocks and never fails.
//!
//! Gestures are the exception to "one-shots are never dropped", because other
//! people drive them: a hand replaces the queued hand of the same attendee
//! (the latest state wins), at most [`MAX_QUEUED_HANDS`] hands wait (the
//! oldest goes first) and at most [`MAX_QUEUED_REACTIONS`] reactions wait (the
//! oldest goes first), so a flood cannot grow the queue.

use super::call::CallEvent;
use crate::frames::{LocalVideoState, VideoKind};
use futures::Stream;
use futures::stream::FusedStream;
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

/// Hand events waiting at most; the oldest is dropped past it.
pub const MAX_QUEUED_HANDS: usize = 64;
/// Reaction events waiting at most; the oldest is dropped past it.
pub const MAX_QUEUED_REACTIONS: usize = 16;

/// Creates a connected sender and receiver.
pub fn channel() -> (EventSender, CallEvents) {
    let inner = Arc::new(Mutex::new(Inner {
        queue: VecDeque::new(),
        senders: 1,
        receiver: true,
        waker: None,
    }));
    (EventSender(inner.clone()), CallEvents(inner))
}

/// The kinds of event that coalesce; one of each is queued at most.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Muted,
    Participants,
    Speaking,
    VideoStreams,
    ScreenShare,
    LocalVideo(VideoKind),
    CaptureError,
    PlaybackError,
}

/// The slot an event belongs to, and whether it may coalesce (a camera or
/// screen failure or refusal belongs to its kind but never coalesces).
fn slot(event: &CallEvent) -> Option<(Slot, bool)> {
    match event {
        CallEvent::Muted(_) => Some((Slot::Muted, true)),
        CallEvent::Participants(_) => Some((Slot::Participants, true)),
        CallEvent::Speaking(_) => Some((Slot::Speaking, true)),
        CallEvent::VideoStreams(_) => Some((Slot::VideoStreams, true)),
        CallEvent::ScreenShare(_) => Some((Slot::ScreenShare, true)),
        CallEvent::CaptureError(_) => Some((Slot::CaptureError, true)),
        // A later error must not merge into one queued before these: the
        // owner reads the microphone's failures and openings in order.
        CallEvent::CaptureUnavailable(_) | CallEvent::CaptureDenied | CallEvent::CaptureOpened => {
            Some((Slot::CaptureError, false))
        }
        CallEvent::PlaybackError(_) => Some((Slot::PlaybackError, true)),
        CallEvent::LocalVideo { kind, state } => Some((
            Slot::LocalVideo(*kind),
            matches!(state, LocalVideoState::On | LocalVideoState::Off),
        )),
        CallEvent::Connecting
        | CallEvent::Live
        | CallEvent::Failed { .. }
        | CallEvent::Dropped { .. }
        | CallEvent::Hand { .. }
        | CallEvent::Reaction { .. }
        | CallEvent::Left => None,
    }
}

struct Inner {
    queue: VecDeque<CallEvent>,
    senders: usize,
    receiver: bool,
    waker: Option<Waker>,
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends [`CallEvent`]s; the stream ends once every sender is dropped.
pub struct EventSender(Arc<Mutex<Inner>>);

/// Makes room for one more event of a kind: drops the oldest queued one of it
/// while `max` or more are queued.
fn trim(queue: &mut VecDeque<CallEvent>, max: usize, of_kind: impl Fn(&CallEvent) -> bool) {
    while queue.iter().filter(|q| of_kind(q)).count() >= max {
        match queue.iter().position(&of_kind) {
            Some(i) => queue.remove(i),
            None => return,
        };
    }
}

impl EventSender {
    /// Queues `event`, or replaces the queued update of the same kind. A
    /// receiver that is gone discards it.
    pub fn send(&self, event: CallEvent) {
        let waker = {
            let mut inner = lock(&self.0);
            if !inner.receiver {
                return;
            }
            match &event {
                CallEvent::Hand { attendee_id, .. } => {
                    let same = inner.queue.iter_mut().find(
                        |q| matches!(q, CallEvent::Hand { attendee_id: a, .. } if a == attendee_id),
                    );
                    match same {
                        Some(queued) => *queued = event,
                        None => {
                            trim(&mut inner.queue, MAX_QUEUED_HANDS, |q| {
                                matches!(q, CallEvent::Hand { .. })
                            });
                            inner.queue.push_back(event);
                        }
                    }
                    let waker = inner.waker.take();
                    drop(inner);
                    if let Some(waker) = waker {
                        waker.wake();
                    }
                    return;
                }
                CallEvent::Reaction { .. } => {
                    trim(&mut inner.queue, MAX_QUEUED_REACTIONS, |q| {
                        matches!(q, CallEvent::Reaction { .. })
                    });
                }
                _ => {}
            }
            let queued = match slot(&event) {
                Some((kind, true)) => inner
                    .queue
                    .iter_mut()
                    .rev()
                    .find(|queued| slot(queued).is_some_and(|(k, _)| k == kind))
                    .filter(|queued| slot(queued).is_some_and(|(_, coalesces)| coalesces)),
                _ => None,
            };
            match queued {
                Some(queued) => *queued = event,
                None => inner.queue.push_back(event),
            }
            inner.waker.take()
        };
        // Woken outside the lock: a waker may poll the receiver at once.
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Events waiting for the receiver.
    pub fn queued(&self) -> usize {
        lock(&self.0).queue.len()
    }
}

impl Clone for EventSender {
    fn clone(&self) -> Self {
        lock(&self.0).senders += 1;
        Self(self.0.clone())
    }
}

impl Drop for EventSender {
    fn drop(&mut self) {
        let waker = {
            let mut inner = lock(&self.0);
            inner.senders -= 1;
            if inner.senders == 0 {
                inner.waker.take()
            } else {
                None
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Receives [`CallEvent`]s; the last one is `Failed`, `Left` or `Dropped`, then the
/// stream ends.
pub struct CallEvents(Arc<Mutex<Inner>>);

impl Drop for CallEvents {
    fn drop(&mut self) {
        let mut inner = lock(&self.0);
        inner.receiver = false;
        let queue = std::mem::take(&mut inner.queue);
        drop(inner);
        drop(queue);
    }
}

impl Stream for CallEvents {
    type Item = CallEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<CallEvent>> {
        let mut inner = lock(&self.0);
        if let Some(event) = inner.queue.pop_front() {
            return Poll::Ready(Some(event));
        }
        if inner.senders == 0 {
            return Poll::Ready(None);
        }
        inner.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl FusedStream for CallEvents {
    fn is_terminated(&self) -> bool {
        let inner = lock(&self.0);
        inner.senders == 0 && inner.queue.is_empty()
    }
}
