//! The provider's activity feed: mentions, reactions to the own messages,
//! invitations, thread and direct message items and the like.

use std::sync::Arc;

use crate::ids::{ConversationId, MessageId, MessageTs, UserId};

/// How many feed items the state keeps (newest first).
pub const ACTIVITY_KEEP: usize = 50;

/// What an activity item is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivityKind {
    /// Someone mentioned the user.
    Mention,
    /// Someone reacted to a message of the user.
    Reaction,
    /// The user was invited to a conversation.
    Invite,
    /// New replies in a thread the user takes part in.
    Thread,
    /// New direct messages.
    DirectMessage,
    /// New messages in a conversation the user asked to follow.
    Channel,
    /// An item from an app or integration.
    App,
    /// A reminder came due.
    Reminder,
    /// Anything the provider has that has no kind here.
    Other,
}

/// One entry of the activity feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityItem {
    /// The provider's stable id of the item (opaque).
    pub key: Arc<str>,
    pub kind: ActivityKind,
    /// When it happened; the feed is sorted newest first by this.
    pub at: MessageTs,
    pub unread: bool,
    pub conversation: ConversationId,
    /// The message it points at: the mention, the reacted message, the
    /// invite message, the newest of a thread or direct message bundle.
    pub message: Option<MessageId>,
    /// The thread root when the item is in or about a thread.
    pub thread: Option<MessageTs>,
    /// Who mentioned, reacted or invited.
    pub actor: Option<UserId>,
    /// The emoji name of a `Reaction`.
    pub reaction: Option<Arc<str>>,
    /// Unread messages bundled in the item (thread, direct message and
    /// channel items), else 0.
    pub count: u32,
}
