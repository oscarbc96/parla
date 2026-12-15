use std::sync::Arc;

use crate::ids::{ClientMsgId, ConversationId, MessageTs};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxState {
    Queued,
    Sending,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxItem {
    pub id: ClientMsgId,
    pub conversation: ConversationId,
    pub thread: Option<MessageTs>,
    pub broadcast: bool,
    pub text: Arc<str>,
    pub created_ms: i64,
    pub attempts: u32,
    pub state: OutboxState,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DraftKey {
    pub conversation: ConversationId,
    pub thread: Option<MessageTs>,
}

/// A draft the provider holds for the user (`ChatProvider::drafts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteDraft {
    pub key: DraftKey,
    /// The provider's wire text: the form `ChatProvider::send_message` takes.
    pub text: Arc<str>,
    /// Unix seconds of the server's last edit.
    pub updated: i64,
}
