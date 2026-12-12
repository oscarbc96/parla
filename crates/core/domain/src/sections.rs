//! A provider's own sidebar sections, for a provider that keeps some
//! (`Capabilities::sidebar_sections`): the shapes the host reads, writes and
//! receives. Provider-neutral; the host's merge rule lives with the sidebar.

use crate::ConversationId;

/// A provider's id of one of its sections, opaque to the app.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RemoteSectionId(pub String);

/// One of the user's own sections on the provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteSection {
    pub id: RemoteSectionId,
    pub name: String,
    /// The conversations it holds, in the provider's order.
    pub conversations: Vec<ConversationId>,
}

/// A live change of the user's sections made elsewhere (another client).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionChange {
    /// Created or renamed or moved: `before` is the custom section it sits
    /// above, `None` for last.
    Upserted {
        id: RemoteSectionId,
        name: String,
        before: Option<RemoteSectionId>,
    },
    Deleted {
        id: RemoteSectionId,
    },
    ConversationsAdded {
        id: RemoteSectionId,
        conversations: Vec<ConversationId>,
    },
    ConversationsRemoved {
        id: RemoteSectionId,
        conversations: Vec<ConversationId>,
    },
}
