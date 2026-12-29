//! The messages of a workspace that have not gone out yet, between two of its
//! sessions. Each session has its own outbox; when one closes (the workspace is
//! opened again, or the user switches away) its outbox comes here and the next
//! session of the same user takes it, so a failed message keeps its Retry and
//! a waiting one still goes out. The core's outbox rules stay in
//! `domain::outbox_logic`: this only carries the items across.
//!
//! A send on its way is not cut: the closed session waits for its answer and
//! leaves it here. Until then no session sends that message again.
//!
//! Like the drafts, the messages belong to the signed-in user (the workspace
//! key is the same for every member): another user's sign-in drops them. In
//! memory only.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use domain::{ClientMsgId, Input, OutboxItem, OutboxState, UserId};

/// The unsent messages of one workspace, shared by its sessions.
pub(crate) type SharedUnsent = Arc<Mutex<Unsent>>;

#[derive(Default)]
pub(crate) struct Unsent {
    /// Who the messages belong to: the user of the last session that signed in.
    owner: Option<UserId>,
    /// What closed sessions left and no open one has taken.
    items: Vec<OutboxItem>,
    /// The sends a closed session still waits for. Its answer takes each out.
    waiting: HashSet<ClientMsgId>,
    /// Their answers (`Input::SendFinished`), until a session takes them.
    answers: Vec<(ClientMsgId, Input)>,
}

/// What a session takes over. An item that is `Sending` is one a closed
/// session called the provider for: its answer is in `answers` or will come.
#[derive(Default)]
pub(crate) struct Taken {
    pub(crate) items: Vec<OutboxItem>,
    pub(crate) answers: Vec<Input>,
}

impl Unsent {
    /// The open session of `user` takes everything. What another user left is
    /// dropped, never kept for later.
    pub(crate) fn take(&mut self, user: &UserId) -> Taken {
        if self.owner.as_ref() != Some(user) {
            self.items.clear();
            self.answers.clear();
            self.owner = Some(user.clone());
        }
        Taken {
            items: std::mem::take(&mut self.items),
            answers: self.answers.drain(..).map(|(_, a)| a).collect(),
        }
    }

    /// The session of `user` closed with `items` in its outbox. Returns the
    /// ones it called the provider for itself: it owes an `answered` for each.
    /// Nothing is kept once another user has signed in.
    pub(crate) fn keep(&mut self, user: &UserId, items: Vec<OutboxItem>) -> Vec<OutboxItem> {
        if self.owner.as_ref() != Some(user) {
            return Vec::new();
        }
        let own: Vec<OutboxItem> = items
            .iter()
            .filter(|i| {
                i.state == OutboxState::Sending
                    && !self.waiting.contains(&i.id)
                    && !self.answers.iter().any(|(id, _)| *id == i.id)
            })
            .cloned()
            .collect();
        self.waiting.extend(own.iter().map(|i| i.id.clone()));
        self.items.extend(items);
        own
    }

    /// The provider answered the send `id` of the closed session of `user`.
    pub(crate) fn answered(&mut self, user: &UserId, id: ClientMsgId, answer: Input) {
        self.waiting.remove(&id);
        if self.owner.as_ref() == Some(user) {
            self.answers.push((id, answer));
        }
    }
}
