//! `MessageHook` and `EventObserver` (spec 11).

use protocol::{EditMessage, Id, Message, PostMessage};

use std::sync::Arc;

use crate::{ActionLog, ActionRecord, BoxFuture};

/// Where a hook is called: ids only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookContext {
    pub org: Id,
    pub workspace: Id,
    pub conversation: Id,
    /// The user doing the action.
    pub user: Id,
}

/// A veto. The message is shown to the author as the error, so it says what
/// to change. It never repeats the content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub message: String,
}

impl Rejection {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// What changed, for [`MessageHook::after_commit`].
#[derive(Clone, Debug)]
pub enum MessageChange {
    Posted(Message),
    Edited(Message),
    Deleted { ts: u64 },
}

/// Inspects, transforms or rejects messages before they commit, and observes
/// them after. Hooks run inside the request's deadline; a hook that returns
/// `Err` fails the write closed with its message as the error body. With
/// several hooks, each sees the previous one's output and the first
/// rejection wins.
///
/// Every method has a pass-through default.
pub trait MessageHook: Send + Sync + 'static {
    /// Before a post commits. Return the (possibly changed) post.
    ///
    /// Be quick. For an automatic reply this runs inside the write
    /// transaction, so every other write of the organisation waits for it. On
    /// PostgreSQL a hook slower than the idle-in-transaction limit (2 minutes
    /// by default) loses the connection and fails that write.
    fn before_post<'a>(
        &'a self,
        _ctx: &'a HookContext,
        post: PostMessage,
    ) -> BoxFuture<'a, Result<PostMessage, Rejection>> {
        Box::pin(async move { Ok(post) })
    }

    /// Before an edit commits; `current` is the message as it is now.
    fn before_edit<'a>(
        &'a self,
        _ctx: &'a HookContext,
        _current: &'a Message,
        edit: EditMessage,
    ) -> BoxFuture<'a, Result<EditMessage, Rejection>> {
        Box::pin(async move { Ok(edit) })
    }

    /// Before a deletion, with the content still present. May veto.
    fn before_delete<'a>(
        &'a self,
        _ctx: &'a HookContext,
        _message: &'a Message,
    ) -> BoxFuture<'a, Result<(), Rejection>> {
        Box::pin(async { Ok(()) })
    }

    /// After a change committed. Cannot affect it.
    fn after_commit<'a>(
        &'a self,
        _ctx: &'a HookContext,
        _change: &'a MessageChange,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// A committed event as an observer sees it: ids and the event type only,
/// never message text, file names or addresses.
#[derive(Clone, Copy, Debug)]
pub struct ObservedEvent<'a> {
    pub org: &'a str,
    pub workspace: &'a str,
    pub seq: u64,
    /// The protocol event type, for example `message_posted`.
    pub kind: &'a str,
    pub conversation: Option<&'a str>,
}

/// Receives every committed event and every security-log entry after commit.
/// Called inline on the committing thread: it must return quickly and must
/// not block (queue the work elsewhere).
pub trait EventObserver: Send + Sync + 'static {
    fn event(&self, event: &ObservedEvent<'_>);

    /// A security-log entry: a name (`web_sign_in`, `sign_in_failed`, ...)
    /// and identifier pairs.
    fn security(&self, _name: &str, _fields: &[(&str, &str)]) {}

    /// An action record committed. A hint only: it is lost if the process
    /// stops first, and threads may call out of order. Read
    /// [`ActionLog::read`] from your cursor for every record in commit order.
    fn action(&self, _record: &ActionRecord) {}

    /// Called once when the server is built, with the record log.
    fn attach_actions(&self, _log: Arc<dyn ActionLog>) {}
}
