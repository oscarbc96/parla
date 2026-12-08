//! Coalescing of read-marker requests: the requests of one conversation go
//! out one at a time, and only the latest that arrived meanwhile goes next,
//! so the last one emitted is the one the provider ends with.

use std::collections::HashMap;

use crate::ids::{ConversationId, MessageTs};

/// Conversations with a read-marker request on the wire, each with the latest
/// request that arrived meanwhile. Entries leave when idle.
#[derive(Debug, Default)]
pub struct MarkReadQueue {
    inflight: HashMap<ConversationId, Option<MessageTs>>,
}

impl MarkReadQueue {
    /// A `MarkRead` effect arrived. `Some(ts)` is the request to send now;
    /// `None` means one is already on the wire and `ts` waits behind it
    /// (replacing any request that waited before it).
    pub fn request(&mut self, conversation: ConversationId, ts: MessageTs) -> Option<MessageTs> {
        match self.inflight.get_mut(&conversation) {
            Some(pending) => {
                *pending = Some(ts);
                None
            }
            None => {
                self.inflight.insert(conversation, None);
                Some(ts)
            }
        }
    }

    /// The request on the wire ended. `Some(ts)` is the one that queued
    /// behind it, to send now (the conversation stays busy); `None` means
    /// the conversation is idle again and the caller tells the reducer
    /// (`Input::MarkReadSettled`).
    pub fn settle(&mut self, conversation: &ConversationId) -> Option<MessageTs> {
        match self.inflight.get_mut(conversation).and_then(Option::take) {
            Some(ts) => Some(ts),
            None => {
                self.inflight.remove(conversation);
                None
            }
        }
    }

    /// No request is on the wire.
    pub fn is_idle(&self) -> bool {
        self.inflight.is_empty()
    }
}
