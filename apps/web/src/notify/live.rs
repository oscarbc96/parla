//! The bookkeeping behind the browser notifier, kept free of the browser so
//! the host tests cover it: the bounded set of live notifications and the
//! place a click is delivered to.

use std::cell::RefCell;
use std::rc::Rc;

use domain::ConversationId;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// Notifications kept alive, one per conversation, oldest first. Past `max`
/// the oldest are evicted (a bound, not a cache); the entry just inserted is
/// never the one evicted.
pub struct LiveSet<T> {
    max: usize,
    next: u64,
    items: Vec<(ConversationId, u64, T)>,
}

impl<T> LiveSet<T> {
    pub fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            next: 0,
            items: Vec::new(),
        }
    }

    /// Adds `value` for `key` as the newest. Returns its serial (to tell it
    /// from a later one of the same key) and what left: the entry it replaced
    /// and the oldest ones past the bound.
    pub fn insert(&mut self, key: ConversationId, value: T) -> (u64, Vec<T>) {
        let mut out = Vec::new();
        if let Some(i) = self.items.iter().position(|(k, _, _)| *k == key) {
            out.push(self.items.remove(i).2);
        }
        self.next += 1;
        self.items.push((key, self.next, value));
        while self.items.len() > self.max {
            out.push(self.items.remove(0).2);
        }
        (self.next, out)
    }

    /// Removes the entry of `key` if it is still the one with `serial`.
    pub fn remove(&mut self, key: &ConversationId, serial: u64) -> Option<T> {
        let i = self
            .items
            .iter()
            .position(|(k, s, _)| k == key && *s == serial)?;
        Some(self.items.remove(i).2)
    }

    /// Removes and returns the entries whose conversation `pick` accepts.
    pub fn take_where(&mut self, pick: impl Fn(&ConversationId) -> bool) -> Vec<T> {
        let mut out = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if pick(&item.0) {
                out.push(item.2);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        out
    }

    pub fn take_all(&mut self) -> Vec<T> {
        self.items.drain(..).map(|(_, _, v)| v).collect()
    }

    /// The conversations held, oldest first.
    pub fn keys(&self) -> Vec<&ConversationId> {
        self.items.iter().map(|(k, _, _)| k).collect()
    }
}

/// Where a clicked notification is reported: the session that listens now.
/// Shared by clone, so a notification shown before a session restart still
/// reaches the new session.
#[derive(Clone, Default)]
pub struct ClickSink(Rc<RefCell<Option<UnboundedSender<ConversationId>>>>);

impl ClickSink {
    /// Becomes the listener; the previous one's receiver ends.
    pub fn listen(&self) -> UnboundedReceiver<ConversationId> {
        let (tx, rx) = unbounded();
        *self.0.borrow_mut() = Some(tx);
        rx
    }

    pub fn send(&self, c: ConversationId) {
        if let Some(tx) = self.0.borrow().as_ref() {
            let _ = tx.unbounded_send(c);
        }
    }
}
