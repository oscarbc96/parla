//! The cache read at session start: what a host paints before the provider
//! answers. Shared by the desktop and the browser app; the store is an
//! argument, so each host reads its own (SQLite, IndexedDB).

use std::collections::HashMap;

use domain::{Conversation, ConversationId, Member, Message, MessageTs, UserGroup};
use settings::WorkspaceKey;
use store::{Draft, Store};

/// What the store held for one workspace. A read that failed leaves its part
/// empty (the cache is an optimisation, never a reason not to start); only
/// `drafts` tells a failed read (`None`) from an empty one.
pub struct Cache {
    pub conversations: Vec<Conversation>,
    pub members: Vec<Member>,
    /// The most recently active conversation, the one whose newest window is
    /// in `messages`.
    pub conversation: Option<ConversationId>,
    /// The newest `window` messages of `conversation`, oldest first.
    pub messages: Vec<Message>,
    pub drafts: Option<Vec<Draft>>,
    pub groups: Vec<UserGroup>,
    /// The newest stored timestamp of each conversation.
    pub latest: HashMap<ConversationId, MessageTs>,
}

/// Reads the lists of `ws` only: the conversations, the members and the user
/// groups. No message row is read (`conversation`, `messages` and `latest` stay
/// empty), for a host that does not paint messages from the cache.
pub async fn load_lists(st: &dyn Store, ws: &WorkspaceKey) -> Cache {
    let conversations = st.conversations(ws).await.unwrap_or_default();
    let members = st.members(ws).await.unwrap_or_default();
    let groups = st.user_groups(ws).await.unwrap_or_default();
    Cache {
        conversations,
        members,
        conversation: None,
        messages: Vec::new(),
        drafts: None,
        groups,
        latest: HashMap::new(),
    }
}

/// Reads the cache of `ws`: the conversations, the members, the user groups
/// and the newest `window` messages of the most recently active conversation.
/// The drafts are read only when `drafts` is set (a host that reads them
/// itself, later, leaves them out).
pub async fn load(st: &dyn Store, ws: &WorkspaceKey, window: usize, drafts: bool) -> Cache {
    let mut cache = load_lists(st, ws).await;
    let latest = st.latest_all(ws).await.unwrap_or_default();
    let conversation = latest
        .iter()
        .max_by(|a, b| a.1.cmp(b.1))
        .map(|(c, _)| c.clone());
    let mut messages = match &conversation {
        Some(c) => st
            .messages_before(ws, c, None, window)
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };
    messages.reverse();
    if drafts {
        cache.drafts = st.drafts(ws).await.ok();
    }
    cache.conversation = conversation;
    cache.messages = messages;
    cache.latest = latest;
    cache
}
