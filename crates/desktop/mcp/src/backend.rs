//! The seam between the neutral tool server and the app: the app implements
//! [`Backend`] over its workspace sessions, tests over `FakeProvider`s.

use std::sync::Arc;

use domain::{
    Capabilities, Conversation, ConversationId, EmojiRef, HistoryPage, Member, Message, MessageId,
    MessageTs, ProviderError, ScheduledMessage, Status, UserId,
};
use futures::future::BoxFuture;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;

#[derive(Debug, Clone)]
pub struct WorkspaceInfo {
    pub key: WorkspaceKey,
    pub name: Arc<str>,
    pub provider_display: Arc<str>,
    pub self_user: Option<UserId>,
    pub caps: Capabilities,
    /// The running session expired: only what is stored can be read.
    pub signed_out: bool,
}

/// A saved workspace that is not running: it has no data to read.
#[derive(Debug, Clone)]
pub struct StoppedWorkspace {
    pub key: WorkspaceKey,
    pub name: Arc<str>,
    pub provider_display: Arc<str>,
    pub state: WorkspaceState,
}

/// Whether a workspace can be used, as `list_workspaces` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceState {
    /// Running.
    Ready,
    /// Still starting.
    Starting,
    /// Its session expired: the user has to sign in again in the app.
    SignedOut,
    /// It could not start for another reason, shown in the app.
    Failed,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum BackendError {
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Provider(ProviderError),
    #[error("workspace is offline")]
    Offline,
    #[error("app is shutting down")]
    Closed,
    /// An idempotency key was reused for a different message.
    #[error("idempotency_key was already used for a different message")]
    KeyReused,
    /// The send under this key failed earlier and is still in Parla as a
    /// failed message; `maybe_sent` unless the provider refused it outright.
    #[error("an earlier send with this key failed")]
    EarlierFailed { maybe_sent: bool },
    /// The user discarded the send in Parla; `maybe_sent` when it had already
    /// been tried.
    #[error("the send was discarded")]
    Discarded { maybe_sent: bool },
    /// A network or rate limit error put the send back in Parla's queue,
    /// which sends it again by itself.
    #[error("the send is queued to be tried again")]
    Requeued,
    /// Parla stopped waiting (session dropped, app exit): it may have been sent.
    #[error("the outcome of the send is unknown")]
    MaybeSent,
    /// A `known_only` send found no entry for its key (forgotten since the
    /// check): nothing was sent and the user was not asked.
    #[error("the idempotency key is no longer known")]
    KeyForgotten,
}

/// An answer plus how many provider requests it cost (0 when the local store
/// had it), for the rate limiter.
#[derive(Debug, Clone)]
pub struct Fetched<T> {
    pub value: T,
    pub provider_calls: u32,
}

#[derive(Debug, Clone)]
pub struct SendRequest {
    /// The MCP client name without its version: keys are scoped to it.
    pub client: Arc<str>,
    pub conversation: ConversationId,
    pub thread: Option<MessageTs>,
    pub broadcast: bool,
    pub text: Arc<str>,
    pub idempotency_key: Option<Arc<str>>,
    /// Set when the user was not asked because the app knew the key: the
    /// backend answers from what it knows and never enqueues a new send, so an
    /// entry forgotten in between cannot post an unconfirmed message.
    pub known_only: bool,
}

#[derive(Debug, Clone)]
pub struct ScheduleRequest {
    pub conversation: ConversationId,
    pub thread: Option<MessageTs>,
    pub text: Arc<str>,
    pub at: jiff::Timestamp,
}

/// Everything the tools need from the running app. Reads answer from the
/// local store first. MCP policy is applied above this trait, not in it.
pub trait Backend: Send + Sync + 'static {
    /// Signed-in workspaces; MCP enablement is ignored here.
    fn workspaces(&self) -> Vec<WorkspaceInfo>;
    /// Saved workspaces missing from [`Backend::workspaces`] because they are
    /// not running; MCP enablement is ignored here.
    fn stopped_workspaces(&self) -> Vec<StoppedWorkspace>;
    fn conversations(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, BackendError>>;
    /// Newest first, strictly older than `before`. With `remote` false the
    /// answer comes from the local store alone (possibly short) and costs no
    /// provider request; the tools use it to honour the provider read budget.
    fn messages(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: u32,
        remote: bool,
    ) -> BoxFuture<'_, Result<Fetched<HistoryPage>, BackendError>>;
    /// Ascending, root first when `after` is `None`. `remote` as in
    /// [`Backend::messages`].
    fn thread(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        root: &MessageTs,
        after: Option<MessageTs>,
        limit: u32,
        remote: bool,
    ) -> BoxFuture<'_, Result<Fetched<HistoryPage>, BackendError>>;
    /// Local full text first; `remote` also asks the provider.
    fn search(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        limit: u32,
        remote: bool,
    ) -> BoxFuture<'_, Result<Fetched<Vec<Message>>, BackendError>>;
    fn member(
        &self,
        ws: &WorkspaceKey,
        id: &UserId,
    ) -> BoxFuture<'_, Result<Option<Member>, BackendError>>;
    fn search_members(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Member>, BackendError>>;
    fn scheduled(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<ScheduledMessage>, BackendError>>;
    fn send(
        &self,
        ws: &WorkspaceKey,
        req: SendRequest,
    ) -> BoxFuture<'_, Result<Message, BackendError>>;
    /// Whether the app already knows this send's idempotency key (sent,
    /// queued, failed or discarded). Side-effect free: a replay of a known
    /// key is answered or joined by `send` without asking the user again.
    fn send_known(&self, _ws: &WorkspaceKey, _req: &SendRequest) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }
    fn schedule(
        &self,
        ws: &WorkspaceKey,
        req: ScheduleRequest,
    ) -> BoxFuture<'_, Result<ScheduledMessage, BackendError>>;
    fn react(
        &self,
        ws: &WorkspaceKey,
        id: &MessageId,
        emoji: &EmojiRef,
    ) -> BoxFuture<'_, Result<(), BackendError>>;
    fn set_status(
        &self,
        ws: &WorkspaceKey,
        status: Option<Status>,
    ) -> BoxFuture<'_, Result<(), BackendError>>;
    fn web_url(&self, ws: &WorkspaceKey, id: &MessageId) -> Option<String>;
}

/// True when the cached thread `messages` (ascending) already hold the whole
/// first page: the root and every reply the page can contain. The backend
/// skips the provider then, so callers must not charge a provider read.
pub fn thread_cache_complete(
    messages: &[domain::Message],
    root: &domain::MessageTs,
    after_is_none: bool,
    limit: u32,
) -> bool {
    after_is_none
        && messages.first().is_some_and(|r| {
            r.id.ts == *root && messages.len() as u32 > r.reply_count.min(limit.saturating_sub(1))
        })
}
