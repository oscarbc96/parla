//! Where a conversation's messages live (spec 8.11).

use std::sync::Arc;

/// The storage a conversation's messages live in.
///
/// `None` (the built-in answer) means the conversation lives in the
/// organisation's own storage; `Some(storage)` means it lives in another
/// storage handle (a shared conversation database, spec 8.11 option 2) and
/// the services that read or write the conversation's messages use that
/// handle instead. The request's workspace role, policy and hook checks
/// stay with the organisation's own storage; the store calls made on the
/// other handle check conversation membership against that handle's rows, so
/// an implementation keeps the members of a shared conversation there.
///
/// Must be quick and must not block: it is called on the request path.
pub trait ConversationHome<S: ?Sized>: Send + Sync + 'static {
    /// The storage of `conversation_id` in `org_id`, or `None` for the
    /// organisation's own storage.
    fn home(&self, org_id: &str, conversation_id: &str) -> Option<Arc<S>>;
}
