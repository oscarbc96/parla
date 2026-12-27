//! A `MemoryStore` whose reads of the outbox and drafts wait for the test,
//! like a browser database that answers late.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use domain::{
    ClientMsgId, Conversation, ConversationId, DraftKey, Gap, Member, Message, MessageId,
    MessageTs, OutboxItem, PersistOp, SearchHit,
};
use futures::channel::oneshot;
use futures::future::BoxFuture;
use settings::WorkspaceKey;
use store::{Draft, MemoryStore, Store, StoreError};

type R<'a, T> = BoxFuture<'a, Result<T, StoreError>>;

pub struct GateStore {
    pub inner: MemoryStore,
    /// Reads of message rows so far (`messages_before` and `latest_all`).
    message_reads: AtomicUsize,
    /// Whether `prune_messages` never answers.
    prune_hangs: AtomicBool,
    /// Whether the reads of conversations and messages fail.
    reads_fail: AtomicBool,
    /// Whether `latest_all` never answers.
    latest_hangs: AtomicBool,
    /// Message reads left before one fails (0: none is set to fail).
    fail_in: AtomicUsize,
    latest_gate: Mutex<Option<oneshot::Receiver<()>>>,
    messages_gate: Mutex<Option<oneshot::Receiver<()>>>,
    drafts_gate: Mutex<Option<oneshot::Receiver<()>>>,
    outbox_gate: Mutex<Option<oneshot::Receiver<()>>>,
    conversations_gate: Mutex<Option<oneshot::Receiver<()>>>,
    draft_put_gate: Mutex<Option<oneshot::Receiver<()>>>,
    outbox_put_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Whether draft writes fail.
    draft_puts_fail: AtomicBool,
    /// Whether outbox writes fail.
    outbox_puts_fail: AtomicBool,
}

impl GateStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryStore::default(),
            message_reads: AtomicUsize::new(0),
            prune_hangs: AtomicBool::new(false),
            reads_fail: AtomicBool::new(false),
            latest_hangs: AtomicBool::new(false),
            fail_in: AtomicUsize::new(0),
            latest_gate: Mutex::new(None),
            messages_gate: Mutex::new(None),
            drafts_gate: Mutex::new(None),
            outbox_gate: Mutex::new(None),
            conversations_gate: Mutex::new(None),
            draft_put_gate: Mutex::new(None),
            outbox_put_gate: Mutex::new(None),
            draft_puts_fail: AtomicBool::new(false),
            outbox_puts_fail: AtomicBool::new(false),
        })
    }

    /// The next draft write lands only once the sender fires.
    pub fn hold_draft_put(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.draft_put_gate.lock().unwrap() = Some(rx);
        tx
    }

    /// The next outbox put lands only once the sender fires.
    pub fn hold_outbox_put(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.outbox_put_gate.lock().unwrap() = Some(rx);
        tx
    }

    pub fn fail_draft_puts(&self) {
        self.draft_puts_fail.store(true, Ordering::SeqCst);
    }

    /// Draft writes work again.
    pub fn restore_draft_puts(&self) {
        self.draft_puts_fail.store(false, Ordering::SeqCst);
    }

    pub fn fail_outbox_puts(&self) {
        self.outbox_puts_fail.store(true, Ordering::SeqCst);
    }

    /// The prune of old messages never answers (a slow browser database).
    pub fn hang_prune(&self) {
        self.prune_hangs.store(true, Ordering::SeqCst);
    }

    /// Every read of the conversations and the messages fails (a browser
    /// database that opened but cannot be read).
    pub fn fail_reads(&self) {
        self.reads_fail.store(true, Ordering::SeqCst);
    }

    /// The reads of where the store ends (`latest_all`) never answer.
    pub fn hang_latest(&self) {
        self.latest_hangs.store(true, Ordering::SeqCst);
    }

    /// The `n`th message read from now fails (the others answer).
    pub fn fail_message_read(&self, n: usize) {
        self.fail_in.store(n, Ordering::SeqCst);
    }

    /// The next read of where the store ends answers only once the sender
    /// fires; what it answers is what the store held when it was called.
    pub fn hold_latest(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.latest_gate.lock().unwrap() = Some(rx);
        tx
    }

    /// The next read of message rows answers only once the sender fires; what
    /// it answers is what the store held when it was called.
    pub fn hold_messages(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.messages_gate.lock().unwrap() = Some(rx);
        tx
    }

    fn reads_failing(&self) -> bool {
        self.reads_fail.load(Ordering::SeqCst)
    }

    /// How many message reads the store has seen.
    pub fn message_reads(&self) -> usize {
        self.message_reads.load(Ordering::SeqCst)
    }

    /// The next read of the drafts answers only once the sender fires; what
    /// it answers is what the store held when it was called.
    pub fn hold_drafts(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.drafts_gate.lock().unwrap() = Some(rx);
        tx
    }

    /// The same for the next read of the conversations (the first one the
    /// cache read makes).
    pub fn hold_conversations(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.conversations_gate.lock().unwrap() = Some(rx);
        tx
    }

    /// The same for the next read of the outbox.
    pub fn hold_outbox(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.outbox_gate.lock().unwrap() = Some(rx);
        tx
    }
}

impl Store for GateStore {
    fn apply(&self, ws: &WorkspaceKey, op: PersistOp) -> R<'_, ()> {
        self.inner.apply(ws, op)
    }
    fn conversations(&self, ws: &WorkspaceKey) -> R<'_, Vec<Conversation>> {
        let (gate, snapshot, fails) = (
            self.conversations_gate.lock().unwrap().take(),
            self.inner.conversations(ws),
            self.reads_failing(),
        );
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            if fails {
                return Err(StoreError::Other("unreadable".into()));
            }
            snapshot.await
        })
    }
    fn members(&self, ws: &WorkspaceKey) -> R<'_, Vec<Member>> {
        self.inner.members(ws)
    }
    fn messages_before(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> R<'_, Vec<Message>> {
        self.message_reads.fetch_add(1, Ordering::SeqCst);
        if self.reads_failing() {
            return Box::pin(async { Err(StoreError::Other("unreadable".into())) });
        }
        if self
            .fail_in
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok_and(|n| n == 1)
        {
            return Box::pin(async { Err(StoreError::Other("unreadable".into())) });
        }
        let (gate, rows) = (
            self.messages_gate.lock().unwrap().take(),
            self.inner.messages_before(ws, c, before, limit),
        );
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            rows.await
        })
    }
    fn message(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        t: &MessageTs,
    ) -> R<'_, Option<Message>> {
        self.inner.message(ws, c, t)
    }
    fn latest_ts(&self, ws: &WorkspaceKey, c: &ConversationId) -> R<'_, Option<MessageTs>> {
        self.inner.latest_ts(ws, c)
    }
    fn thread(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        root: &MessageTs,
        limit: usize,
    ) -> R<'_, Vec<Message>> {
        self.inner.thread(ws, c, root, limit)
    }
    fn latest_all(&self, ws: &WorkspaceKey) -> R<'_, HashMap<ConversationId, MessageTs>> {
        self.message_reads.fetch_add(1, Ordering::SeqCst);
        if self.reads_failing() {
            return Box::pin(async { Err(StoreError::Other("unreadable".into())) });
        }
        if self.latest_hangs.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        let (gate, rows) = (
            self.latest_gate.lock().unwrap().take(),
            self.inner.latest_all(ws),
        );
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            rows.await
        })
    }
    fn gaps(&self, ws: &WorkspaceKey, c: &ConversationId) -> R<'_, Vec<Gap>> {
        self.inner.gaps(ws, c)
    }
    fn outbox(&self, ws: &WorkspaceKey) -> R<'_, Vec<OutboxItem>> {
        let (gate, snapshot) = (
            self.outbox_gate.lock().unwrap().take(),
            self.inner.outbox(ws),
        );
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            snapshot.await
        })
    }
    fn outbox_put(&self, ws: &WorkspaceKey, item: OutboxItem) -> R<'_, ()> {
        if self.outbox_puts_fail.load(Ordering::SeqCst) {
            return Box::pin(async { Err(StoreError::Other("disk full".into())) });
        }
        let gate = self.outbox_put_gate.lock().unwrap().take();
        let ws = ws.clone();
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            self.inner.outbox_put(&ws, item).await
        })
    }
    fn outbox_remove(&self, ws: &WorkspaceKey, id: &ClientMsgId) -> R<'_, ()> {
        self.inner.outbox_remove(ws, id)
    }
    fn drafts(&self, ws: &WorkspaceKey) -> R<'_, Vec<Draft>> {
        let (gate, snapshot) = (
            self.drafts_gate.lock().unwrap().take(),
            self.inner.drafts(ws),
        );
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            snapshot.await
        })
    }
    fn draft_put(
        &self,
        ws: &WorkspaceKey,
        key: DraftKey,
        body: Option<domain::ComposedText>,
        edited: i64,
    ) -> R<'_, ()> {
        let gate = self.draft_put_gate.lock().unwrap().take();
        let ws = ws.clone();
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            // Read after the wait: a held write can still be made to fail.
            if self.draft_puts_fail.load(Ordering::SeqCst) {
                return Err(StoreError::Other("disk full".into()));
            }
            self.inner.draft_put(&ws, key, body, edited).await
        })
    }
    fn search(&self, ws: &WorkspaceKey, q: &str, limit: usize) -> R<'_, Vec<SearchHit>> {
        self.inner.search(ws, q, limit)
    }
    fn messages_by_ids(&self, ws: &WorkspaceKey, ids: &[MessageId]) -> R<'_, Vec<Message>> {
        self.inner.messages_by_ids(ws, ids)
    }
    fn local_notify_prefs(
        &self,
        ws: &WorkspaceKey,
    ) -> R<'_, HashMap<ConversationId, domain::ConversationPrefs>> {
        self.inner.local_notify_prefs(ws)
    }
    fn local_notify_extras(
        &self,
        ws: &WorkspaceKey,
    ) -> R<'_, HashMap<ConversationId, domain::NotifyExtras>> {
        self.inner.local_notify_extras(ws)
    }
    fn local_starred(&self, ws: &WorkspaceKey) -> R<'_, std::collections::HashSet<ConversationId>> {
        self.inner.local_starred(ws)
    }
    fn drafts_synced_at(&self, ws: &WorkspaceKey) -> R<'_, Option<i64>> {
        self.inner.drafts_synced_at(ws)
    }
    fn drafts_synced_at_put(&self, ws: &WorkspaceKey, secs: i64) -> R<'_, ()> {
        self.inner.drafts_synced_at_put(ws, secs)
    }
    fn local_previews_collapsed(
        &self,
        ws: &WorkspaceKey,
    ) -> R<'_, std::collections::HashSet<ConversationId>> {
        self.inner.local_previews_collapsed(ws)
    }
    fn last_open(&self, ws: &WorkspaceKey) -> R<'_, Option<ConversationId>> {
        self.inner.last_open(ws)
    }
    fn last_open_put(&self, ws: &WorkspaceKey, conversation: Option<ConversationId>) -> R<'_, ()> {
        self.inner.last_open_put(ws, conversation)
    }
    fn sidebar_collapsed(&self, ws: &WorkspaceKey) -> R<'_, std::collections::BTreeSet<String>> {
        self.inner.sidebar_collapsed(ws)
    }
    fn sidebar_collapsed_put(
        &self,
        ws: &WorkspaceKey,
        section: String,
        collapsed: bool,
    ) -> R<'_, ()> {
        self.inner.sidebar_collapsed_put(ws, section, collapsed)
    }
    fn local_reminders(&self, ws: &WorkspaceKey) -> R<'_, Vec<domain::Reminder>> {
        self.inner.local_reminders(ws)
    }
    fn local_schedules(&self, ws: &WorkspaceKey) -> R<'_, Vec<domain::LocalSchedule>> {
        self.inner.local_schedules(ws)
    }
    fn messages_after(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        after: &MessageTs,
        limit: usize,
    ) -> R<'_, Vec<Message>> {
        self.inner.messages_after(ws, c, after, limit)
    }
    fn recent_emoji(&self, ws: &WorkspaceKey, limit: usize) -> R<'_, Vec<domain::EmojiRef>> {
        self.inner.recent_emoji(ws, limit)
    }
    fn emoji_used(&self, ws: &WorkspaceKey, e: domain::EmojiRef, at_ms: i64) -> R<'_, ()> {
        self.inner.emoji_used(ws, e, at_ms)
    }
    fn recent_searches(&self, ws: &WorkspaceKey, limit: usize) -> R<'_, Vec<std::sync::Arc<str>>> {
        self.inner.recent_searches(ws, limit)
    }
    fn search_used(&self, ws: &WorkspaceKey, query: std::sync::Arc<str>, at_ms: i64) -> R<'_, ()> {
        self.inner.search_used(ws, query, at_ms)
    }
    fn clear_recent_searches(&self, ws: &WorkspaceKey) -> R<'_, ()> {
        self.inner.clear_recent_searches(ws)
    }
    fn search_filtered(
        &self,
        ws: &WorkspaceKey,
        q: &domain::SearchQuery,
        limit: usize,
    ) -> R<'_, Vec<domain::MessageHit>> {
        self.inner.search_filtered(ws, q, limit)
    }
    fn user_groups(&self, ws: &WorkspaceKey) -> R<'_, Vec<domain::UserGroup>> {
        self.inner.user_groups(ws)
    }
    fn conversation_files(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> R<'_, domain::Page<domain::FileHit>> {
        self.inner.conversation_files(ws, c, before, limit)
    }
    fn wipe(&self, ws: &WorkspaceKey) -> R<'_, ()> {
        self.inner.wipe(ws)
    }
    fn prune_messages(&self, ws: &WorkspaceKey, cutoff: &MessageTs) -> R<'_, ()> {
        if self.prune_hangs.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        self.inner.prune_messages(ws, cutoff)
    }
}
