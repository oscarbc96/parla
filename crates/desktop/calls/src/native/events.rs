//! Failing-first stub: the old bounded queue that drops events when full and
//! never coalesces. Replaced by the fix in the next commit.
#![allow(dead_code)]

use super::call::CallEvent;
use futures::Stream;
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

const EVENT_QUEUE: usize = 64;

struct Inner {
    queue: VecDeque<CallEvent>,
    senders: usize,
    receiver: bool,
    waker: Option<Waker>,
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn channel() -> (EventSender, CallEvents) {
    let inner = Arc::new(Mutex::new(Inner {
        queue: VecDeque::new(),
        senders: 1,
        receiver: true,
        waker: None,
    }));
    (EventSender(inner.clone()), CallEvents(inner))
}

pub struct EventSender(Arc<Mutex<Inner>>);
pub struct CallEvents(Arc<Mutex<Inner>>);

impl EventSender {
    pub fn send(&self, event: CallEvent) {
        let mut inner = lock(&self.0);
        if inner.queue.len() < EVENT_QUEUE {
            inner.queue.push_back(event);
        }
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
    }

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
        let mut inner = lock(&self.0);
        inner.senders -= 1;
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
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
