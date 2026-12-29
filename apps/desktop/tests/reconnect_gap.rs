//! A reconnect refetches the newest page of the open conversation while the
//! catch-up reads what the store holds to know where to start. Whatever this
//! connection persists must not move that start: with more messages missed
//! than one page, the ones between would never be fetched and no gap would
//! mark them. The store here answers `latest_all` only when the test lets it,
//! so the refetched page is on screen and on disk first.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::support::{settle, settle_until};
use domain::test_support::{FakeProvider, Op, cid, conv, member, msg, ts, uid};
use domain::{
    ChatProvider, ClientMsgId, Conversation, ConversationCounts, ConversationId, DraftKey, Gap,
    Member, Message, MessageId, MessageTs, OutboxItem, PersistOp, ProviderError, ProviderEvent,
    SearchHit,
};
use futures::channel::oneshot;
use futures::future::BoxFuture;
use gpui::{AppContext as _, Entity, TestAppContext};
use parla::session::WorkspaceSession;
use settings::WorkspaceKey;
use store::{Draft, MemoryStore, Store, StoreError};

type R<'a, T> = BoxFuture<'a, Result<T, StoreError>>;

/// A `MemoryStore` whose reads of the latest messages can wait for the test or
/// fail. Two flavours, like a store with a writer queue and readers:
/// `latest_all` is a reader, whose snapshot is taken only once the gate opens
/// (a read that reaches the database late); `latest_all_ordered` is queued
/// behind the writes before it, so its snapshot is taken when it is called
/// and only its answer waits for the gate.
pub(crate) struct GateStore {
    inner: MemoryStore,
    /// The next read of the local schedules waits for this.
    pub(crate) schedules_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The next read of the drafts waits for this.
    pub(crate) drafts_gate: Mutex<Option<oneshot::Receiver<()>>>,
    pub(crate) fail_drafts: AtomicBool,
    pub(crate) fail_schedules: AtomicBool,
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    fail_latest_all: AtomicBool,
    writes: Mutex<Vec<PersistOp>>,
    page_gate: Mutex<Option<(std::sync::mpsc::Sender<()>, oneshot::Receiver<()>)>>,
}

impl GateStore {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryStore::default(),
            schedules_gate: Mutex::new(None),
            drafts_gate: Mutex::new(None),
            fail_drafts: AtomicBool::new(false),
            fail_schedules: AtomicBool::new(false),
            gate: Mutex::new(None),
            fail_latest_all: AtomicBool::new(false),
            writes: Mutex::new(Vec::new()),
            page_gate: Mutex::new(None),
        })
    }

    /// The next read of the latest messages waits until the returned sender fires.
    fn arm(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.gate.lock().unwrap() = Some(rx);
        tx
    }

    /// The next page write completes, then waits before answering its caller.
    pub(crate) fn pause_after_next_page(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = oneshot::channel();
        *self.page_gate.lock().unwrap() = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    pub(crate) fn clear_writes(&self) {
        self.writes.lock().unwrap().clear();
    }

    pub(crate) fn writes(&self) -> Vec<PersistOp> {
        self.writes.lock().unwrap().clone()
    }

    pub(crate) fn set_write_fault(&self, fault: store::WriteFault) {
        self.inner.set_write_fault(fault);
    }

    fn read(&self, ws: &WorkspaceKey, late: bool) -> R<'_, HashMap<ConversationId, MessageTs>> {
        if self.fail_latest_all.load(Ordering::SeqCst) {
            return Box::pin(async { Err(StoreError::Closed) });
        }
        let gate = self.gate.lock().unwrap().take();
        if late {
            let (inner, ws) = (&self.inner, ws.clone());
            Box::pin(async move {
                if let Some(rx) = gate {
                    rx.await.ok();
                }
                // The snapshot is taken once the gate opens.
                inner.latest_all(&ws).await
            })
        } else {
            // `MemoryStore` answers from a snapshot taken here.
            let snapshot = self.inner.latest_all(ws);
            Box::pin(async move {
                if let Some(rx) = gate {
                    rx.await.ok();
                }
                snapshot.await
            })
        }
    }
}

impl Store for GateStore {
    fn apply(&self, ws: &WorkspaceKey, op: PersistOp) -> R<'_, ()> {
        self.writes.lock().unwrap().push(op.clone());
        let gate = matches!(&op, PersistOp::Page { .. })
            .then(|| self.page_gate.lock().unwrap().take())
            .flatten();
        let written = self.inner.apply(ws, op);
        Box::pin(async move {
            let out = written.await;
            if let Some((entered, release)) = gate {
                let _ = entered.send(());
                let _ = release.await;
            }
            out
        })
    }
    fn conversations(&self, ws: &WorkspaceKey) -> R<'_, Vec<Conversation>> {
        self.inner.conversations(ws)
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
        self.inner.messages_before(ws, c, before, limit)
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
        self.read(ws, true)
    }
    fn latest_all_ordered(&self, ws: &WorkspaceKey) -> R<'_, HashMap<ConversationId, MessageTs>> {
        self.read(ws, false)
    }
    fn gaps(&self, ws: &WorkspaceKey, c: &ConversationId) -> R<'_, Vec<Gap>> {
        self.inner.gaps(ws, c)
    }
    fn outbox(&self, ws: &WorkspaceKey) -> R<'_, Vec<OutboxItem>> {
        self.inner.outbox(ws)
    }
    fn outbox_put(&self, ws: &WorkspaceKey, item: OutboxItem) -> R<'_, ()> {
        self.inner.outbox_put(ws, item)
    }
    fn outbox_remove(&self, ws: &WorkspaceKey, id: &ClientMsgId) -> R<'_, ()> {
        self.inner.outbox_remove(ws, id)
    }
    fn drafts(&self, ws: &WorkspaceKey) -> R<'_, Vec<Draft>> {
        if self.fail_drafts.load(Ordering::SeqCst) {
            return Box::pin(async { Err(StoreError::Closed) });
        }
        let gate = self.drafts_gate.lock().unwrap().take();
        let read = self.inner.drafts(ws);
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            read.await
        })
    }
    fn draft_put(
        &self,
        ws: &WorkspaceKey,
        key: DraftKey,
        body: Option<domain::ComposedText>,
        edited: i64,
    ) -> R<'_, ()> {
        self.inner.draft_put(ws, key, body, edited)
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
        if self.fail_schedules.load(Ordering::SeqCst) {
            return Box::pin(async { Err(StoreError::Closed) });
        }
        let gate = self.schedules_gate.lock().unwrap().take();
        let read = self.inner.local_schedules(ws);
        Box::pin(async move {
            if let Some(rx) = gate {
                rx.await.ok();
            }
            read.await
        })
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
}

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    futures::executor::block_on(f)
}

fn t(n: u32) -> String {
    format!("{n}.000000")
}

fn counts(latest: u32) -> Vec<ConversationCounts> {
    vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts(&t(latest))),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]
}

struct Rig {
    provider: Arc<FakeProvider>,
    store: Arc<GateStore>,
    session: Entity<WorkspaceSession>,
}

/// A session with C1 open and its first message stored, after the first sync.
fn rig(cx: &mut TestAppContext) -> Rig {
    rig_with(cx, &[])
}

/// `rig`, with more conversations (members, one message each, none open: the
/// reconnect refetches only the open C1's newest page, which would move the
/// start the next sync reads).
fn rig_with(cx: &mut TestAppContext, more: &[&str]) -> Rig {
    cx.executor().allow_parking();
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    for c in more {
        provider.add_conversation(conv(c, c));
        provider.add_message(msg(c, &t(1), "hi"));
    }
    provider.add_member(member("u1", "Me"));
    provider.add_message(msg("C1", &t(1), "hi"));
    let store = GateStore::new();
    for c in more {
        // What the last run stored of it: where its catch-up starts.
        block(store.apply(
            &ws(),
            PersistOp::Messages {
                conversation: cid(c),
                messages: vec![msg(c, &t(1), "hi")],
            },
        ))
        .unwrap();
    }
    let (p, st): (Arc<dyn ChatProvider>, Arc<dyn Store>) = (provider.clone(), store.clone());
    let session = cx.new(|cx| WorkspaceSession::new(p, st, cx));
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(store.message(&ws(), &cid("C1"), &ts(&t(1))))
            .unwrap()
            .is_some()
    });
    Rig {
        provider,
        store,
        session,
    }
}

fn window_newest(cx: &mut TestAppContext, r: &Rig) -> Option<MessageTs> {
    r.session.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid("C1"))
            .and_then(|w| w.newest_ts().cloned())
    })
}

/// Every message from 2 to `last` is stored or inside a recorded gap.
fn nothing_lost(r: &Rig, last: u32) -> bool {
    let gaps = block(r.store.gaps(&ws(), &cid("C1"))).unwrap();
    (2..=last).all(|n| {
        let at = ts(&t(n));
        block(r.store.message(&ws(), &cid("C1"), &at))
            .unwrap()
            .is_some()
            || gaps.iter().any(|g| g.after < at && at < g.before)
    })
}

fn add_missed(r: &Rig, last: u32) {
    for n in 2..=last {
        r.provider.add_message(msg("C1", &t(n), "missed"));
    }
    r.provider.set_counts(counts(last));
}

fn stored(r: &Rig, n: u32) -> bool {
    block(r.store.message(&ws(), &cid("C1"), &ts(&t(n))))
        .unwrap()
        .is_some()
}

fn reconnect(r: &Rig) {
    r.provider
        .push(ProviderEvent::Connected { reconnect: true });
}

fn start_of_c1(cx: &mut TestAppContext, r: &Rig) -> Option<MessageTs> {
    r.session.read_with(cx, |s, _| s.catch_up_start(&cid("C1")))
}

/// More than a page was missed. The reconnect's refetched newest page is
/// stored before the plain read of what is stored can run (the gate holds the
/// read until the page is on disk, and it then snapshots 61). Reading there
/// starts the catch-up at 61, so 2..=60 are neither fetched nor in a gap. The
/// read queued behind the writes snapshots at its place in the queue, before
/// the page, whatever the delay of its answer.
#[gpui::test]
async fn the_refetched_page_does_not_move_where_the_catch_up_starts(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    let open = r.store.arm();
    reconnect(&r);
    settle_until(cx, |cx| {
        window_newest(cx, &r) == Some(ts(&t(61))) && stored(&r, 61)
    });
    open.send(()).ok();
    settle_until(cx, |_| caught_up(&r, "C1", 61));
}

/// The same with a live post as the first write of the connection.
#[gpui::test]
async fn a_live_post_before_the_read_does_not_move_where_the_catch_up_starts(
    cx: &mut TestAppContext,
) {
    let r = rig(cx);
    add_missed(&r, 62);
    let open = r.store.arm();
    reconnect(&r);
    r.provider
        .push(ProviderEvent::MessagePosted(msg("C1", &t(62), "live")));
    settle_until(cx, |cx| {
        window_newest(cx, &r) == Some(ts(&t(62))) && stored(&r, 62)
    });
    open.send(()).ok();
    settle_until(cx, |_| caught_up(&r, "C1", 62));
}

/// A store that cannot answer the read blocks neither the refetch nor what
/// the connection persists.
#[gpui::test]
async fn a_failing_read_still_refetches_and_persists(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.store.fail_latest_all.store(true, Ordering::SeqCst);
    reconnect(&r);
    settle_until(cx, |cx| {
        window_newest(cx, &r) == Some(ts(&t(61))) && stored(&r, 61)
    });
    r.session.read_with(cx, |s, _| assert!(!s.connecting()));
}

/// Counts fails on the first reconnect: nothing was planned, so the start is
/// kept and the next reconnect, which reads a store that now holds the newest
/// page, still catches up from the old start.
#[gpui::test]
async fn a_failed_counts_keeps_the_start_for_the_next_reconnect(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.provider
        .fail_next(Op::Counts, ProviderError::Network("down".into()));
    reconnect(&r);
    settle_until(cx, |cx| {
        stored(&r, 61) && start_of_c1(cx, &r) == Some(ts(&t(1)))
    });
    settle(cx);
    assert_eq!(start_of_c1(cx, &r), Some(ts(&t(1))), "nothing was planned");
    assert!(nothing_lost(&r, 61), "the page marks the hole");
    assert!(
        !caught_up(&r, "C1", 61),
        "the failed counts fetched nothing"
    );
    reconnect(&r);
    settle_until(cx, |_| caught_up(&r, "C1", 61));
}

/// A failed counts, then a reconnect whose read fails: the remembered start
/// stands in for it.
#[gpui::test]
async fn a_failed_read_falls_back_to_the_remembered_start(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.provider
        .fail_next(Op::Counts, ProviderError::Network("down".into()));
    reconnect(&r);
    settle_until(cx, |cx| {
        stored(&r, 61) && start_of_c1(cx, &r) == Some(ts(&t(1)))
    });
    settle(cx);
    r.store.fail_latest_all.store(true, Ordering::SeqCst);
    reconnect(&r);
    settle_until(cx, |_| caught_up(&r, "C1", 61));
}

/// Two reconnects overlap: the first one's answer is delayed, the second one's
/// read is answered at once with the store as it is then (the newest page
/// already in). The starts are min-merged, whichever plan takes the entry first.
#[gpui::test]
async fn two_overlapping_reconnects_both_catch_up(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    let first = r.store.arm();
    reconnect(&r);
    settle_until(cx, |cx| {
        window_newest(cx, &r) == Some(ts(&t(61))) && stored(&r, 61)
    });
    reconnect(&r);
    settle(cx);
    first.send(()).ok();
    settle_until(cx, |_| caught_up(&r, "C1", 61));
}

/// A conversation the counts do not mention is not planned, so its start
/// survives the plan: a later reconnect, which reads a store that now holds
/// the newest page, still catches up from it.
#[gpui::test]
async fn a_start_not_planned_survives_for_a_later_reconnect(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.provider.set_counts(vec![]);
    reconnect(&r);
    settle_until(cx, |cx| {
        stored(&r, 61) && start_of_c1(cx, &r) == Some(ts(&t(1)))
    });
    settle(cx);
    assert_eq!(start_of_c1(cx, &r), Some(ts(&t(1))), "C1 was not planned");
    assert!(nothing_lost(&r, 61), "the page marks the hole");
    assert!(!caught_up(&r, "C1", 61));
    r.provider.set_counts(counts(61));
    reconnect(&r);
    settle_until(cx, |_| caught_up(&r, "C1", 61));
    settle_until(cx, |cx| start_of_c1(cx, &r).is_none());
}

/// The socket drops while HTTP still works: the newest page of a channel
/// opened meanwhile is stored before the reconnect. The start is read when the
/// socket goes down, ahead of that write, and a repeated `Disconnected` moves
/// none (the second read already sees 61).
#[gpui::test]
async fn a_page_stored_while_disconnected_does_not_move_where_the_catch_up_starts(
    cx: &mut TestAppContext,
) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.provider.push(ProviderEvent::Disconnected);
    settle_until(cx, |cx| start_of_c1(cx, &r) == Some(ts(&t(1))));
    // The page a channel opened while offline would store.
    block(r.store.apply(
        &ws(),
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", &t(61), "newest")],
        },
    ))
    .unwrap();
    r.provider.push(ProviderEvent::Disconnected);
    settle(cx);
    assert_eq!(start_of_c1(cx, &r), Some(ts(&t(1))), "min-merged");
    reconnect(&r);
    settle_until(cx, |_| caught_up(&r, "C1", 61));
}

/// Lean mode closes the store: a reconnect then plans nothing and keeps the
/// starts, and the wake catches up once.
#[gpui::test]
async fn a_reconnect_while_lean_catches_up_on_wake(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    reconnect(&r);
    settle(cx);
    assert_eq!(start_of_c1(cx, &r), Some(ts(&t(1))), "kept while lean");
    assert!(!caught_up(&r, "C1", 61), "no job ran while lean");
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |_| caught_up(&r, "C1", 61));
    settle_until(cx, |cx| start_of_c1(cx, &r).is_none());
}

/// Counts that do not know the newest message of a conversation plan nothing
/// for it, so its start is kept.
#[gpui::test]
async fn a_start_whose_latest_is_unknown_survives(cx: &mut TestAppContext) {
    let r = rig(cx);
    add_missed(&r, 61);
    r.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: None,
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    reconnect(&r);
    settle_until(cx, |cx| {
        stored(&r, 61) && start_of_c1(cx, &r) == Some(ts(&t(1)))
    });
    settle(cx);
    assert_eq!(start_of_c1(cx, &r), Some(ts(&t(1))), "latest was unknown");
    r.provider.set_counts(counts(61));
    reconnect(&r);
    settle_until(cx, |_| caught_up(&r, "C1", 61));
}

fn history_calls(r: &Rig) -> Vec<(ConversationId, MessageTs)> {
    r.provider
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            domain::test_support::Call::HistoryBetween {
                conversation,
                after,
                ..
            } => Some((conversation, after)),
            _ => None,
        })
        .collect()
}

/// `n` messages (2..=`last`) missed in each of `cs`, whose counts say so.
fn miss_in(r: &Rig, cs: &[&str], last: u32) {
    for c in cs {
        for n in 2..=last {
            r.provider.add_message(msg(c, &t(n), "missed"));
        }
    }
    let all = cs
        .iter()
        .map(|c| ConversationCounts {
            conversation: cid(c),
            latest: Some(ts(&t(last))),
            last_read: None,
            unread: false,
            mentions: 0,
            thread_mentions: 0,
        })
        .collect();
    r.provider.set_counts(all);
}

fn queued(cx: &mut TestAppContext, r: &Rig) -> usize {
    r.session.read_with(cx, |s, _| s.catch_up_queued())
}

fn caught_up(r: &Rig, c: &str, last: u32) -> bool {
    (2..=last).all(|n| {
        block(r.store.message(&ws(), &cid(c), &ts(&t(n))))
            .unwrap()
            .is_some()
    })
}

/// A flapping link: the second reconnect's job for the same conversation
/// waits for the first catch-up, never two fetches in flight.
#[gpui::test]
async fn two_reconnects_never_fetch_at_once(cx: &mut TestAppContext) {
    let r = rig_with(cx, &["C2"]);
    miss_in(&r, &["C2"], 61);
    r.provider.hold(Op::HistoryBetween);
    reconnect(&r);
    settle_until(cx, |_| history_calls(&r).len() == 1);
    // The runner holds C2's job: the second sync's job waits in the queue.
    reconnect(&r);
    settle_until(cx, |cx| queued(cx, &r) == 1);
    assert_eq!(history_calls(&r).len(), 1, "one in flight at a time");
    r.provider.release();
    settle_until(cx, |_| caught_up(&r, "C2", 61));
}

/// A conversation pending from two syncs is fetched once, from the older
/// start, once the runner is free.
#[gpui::test]
async fn a_conversation_pending_from_two_syncs_is_fetched_once(cx: &mut TestAppContext) {
    let r = rig_with(cx, &["C2", "C3"]);
    miss_in(&r, &["C2", "C3"], 61);
    r.provider.hold(Op::HistoryBetween);
    reconnect(&r);
    settle_until(cx, |_| history_calls(&r).len() == 1);
    // The runner holds C2's job and C3 waits from the first sync. The second
    // sync plans both again in one step: C2 queues anew (the runner took the
    // first), C3 merges into the pending one.
    assert_eq!(queued(cx, &r), 1);
    reconnect(&r);
    settle_until(cx, |cx| queued(cx, &r) == 2);
    assert_eq!(history_calls(&r).len(), 1);
    r.provider.release();
    // The first job was taken by the runner; each conversation is pending
    // once however many syncs planned it: 1 + 2 fetches, not 1 + 2 * 2.
    settle_until(cx, |cx| {
        caught_up(&r, "C2", 61) && caught_up(&r, "C3", 61) && queued(cx, &r) == 0
    });
    settle(cx);
    let calls = history_calls(&r);
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(
        calls.iter().all(|(_, after)| *after == ts(&t(1))),
        "{calls:?}"
    );
}

/// C2 held but not on screen, with one unread message: a reconnect does not
/// refetch it.
fn held_in_the_background(cx: &mut TestAppContext) -> Rig {
    let r = rig_with(cx, &["C2"]);
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    settle(cx);
    r.session.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle(cx);
    let mut m = msg("C2", &t(2), "new");
    m.author = Some(uid("u2"));
    r.provider.add_message(m.clone());
    r.provider.push(ProviderEvent::MessagePosted(m));
    r.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C2"),
        latest: Some(ts(&t(2))),
        last_read: Some(ts(&t(1))),
        unread: true,
        mentions: 0,
        thread_mentions: 0,
    }]);
    settle_until(cx, |cx| c2_partial(cx, &r) == Some(false));
    r
}

fn c2_partial(cx: &mut TestAppContext, r: &Rig) -> Option<bool> {
    r.session.read_with(cx, |s, _| {
        domain::held_unread(s.state(), &cid("C2")).map(|h| h.partial)
    })
}

#[gpui::test]
async fn a_failed_counts_leaves_held_unread_counts_partial(cx: &mut TestAppContext) {
    let r = held_in_the_background(cx);
    r.provider
        .fail_next(Op::Counts, ProviderError::Network("down".into()));
    reconnect(&r);
    settle(cx);
    assert_eq!(c2_partial(cx, &r), Some(true));
}

/// Counts asked for before a disconnect say nothing about what was posted
/// during it, however late they answer.
#[gpui::test]
async fn counts_asked_before_a_disconnect_keep_held_unread_counts_partial(cx: &mut TestAppContext) {
    let r = held_in_the_background(cx);
    // Uses up the start remembered below C2's messages, so that no later
    // reconnect plans a catch-up of it: only the counts can clear the `+`.
    reconnect(&r);
    settle(cx);
    assert_eq!(c2_partial(cx, &r), Some(false));
    r.provider.hold(Op::Counts);
    reconnect(&r);
    settle(cx);
    reconnect(&r);
    settle(cx);
    r.provider.release_oldest();
    settle(cx);
    assert_eq!(c2_partial(cx, &r), Some(true));
    r.provider.release();
    settle_until(cx, |cx| c2_partial(cx, &r) == Some(false));
}

/// C1 read up to 1 with 61 messages, of which the store holds 1, 2, 60 and 61
/// and the gap between 2 and 60. Marked unread, so nothing marks it read.
fn unread_over_a_stored_gap(cx: &mut TestAppContext) -> Rig {
    let r = rig(cx);
    for n in 2..=61 {
        r.provider.add_message(msg("C1", &t(n), "missed"));
    }
    for op in [
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: [2, 60, 61].map(|n| msg("C1", &t(n), "missed")).into(),
        },
        PersistOp::AddGap(Gap {
            conversation: cid("C1"),
            after: ts(&t(2)),
            before: ts(&t(60)),
        }),
    ] {
        block(r.store.apply(&ws(), op)).unwrap();
    }
    r.session.update(cx, |s, cx| {
        s.focus(cid("C1"), false, false, cx);
        // The first call makes 61 the latest, the second moves the marker to 1.
        for n in [61, 2] {
            s.mark_unread(domain::test_support::mid("C1", &t(n)), cx);
        }
    });
    settle(cx);
    r
}

/// Lets the held newest page (12..=61, more before) land on the stored rows
/// and returns the unread count of C1 and whether it is partial.
fn count_after_the_newest_page(cx: &mut TestAppContext, r: &Rig) -> Option<(u32, bool)> {
    settle_until(cx, |cx| window_newest(cx, r) == Some(ts(&t(61))));
    r.provider.release();
    settle_until(cx, |cx| {
        r.session.read_with(cx, |s, _| {
            s.state().windows[&cid("C1")]
                .messages()
                .iter()
                .any(|m| m.id.ts == ts(&t(30)))
        })
    });
    r.session.read_with(cx, |s, _| {
        domain::held_unread(s.state(), &cid("C1")).map(|h| (h.count, h.partial))
    })
}

/// The stored rows below a recorded gap do not lead up to the newest ones:
/// painted together, the count would leave out what the gap hides.
#[gpui::test]
async fn jump_to_latest_over_a_stored_gap_keeps_the_count_partial(cx: &mut TestAppContext) {
    let r = unread_over_a_stored_gap(cx);
    r.provider.hold(Op::History);
    r.session
        .update(cx, |s, cx| s.jump_to_latest(cid("C1"), cx));
    assert_eq!(count_after_the_newest_page(cx, &r), Some((50, true)));
}

/// Leaving lean mode paints the open conversation from the store the same way.
#[gpui::test]
async fn leaving_lean_mode_over_a_stored_gap_keeps_the_count_partial(cx: &mut TestAppContext) {
    let r = unread_over_a_stored_gap(cx);
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    assert_eq!(window_newest(cx, &r), None, "lean holds no messages");
    r.provider.hold(Op::History);
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    assert_eq!(count_after_the_newest_page(cx, &r), Some((50, true)));
}

/// Lets a held newest page land and returns the unread count of C1 and
/// whether it is partial.
fn count_once_loaded(cx: &mut TestAppContext, r: &Rig) -> Option<(u32, bool)> {
    r.provider.release();
    settle_until(cx, |cx| {
        r.session.read_with(cx, |s, _| {
            let w = s.state().windows.get(&cid("C1"));
            w.is_some_and(|w| w.is_loaded() && w.is_live())
        })
    });
    r.session.read_with(cx, |s, _| {
        domain::held_unread(s.state(), &cid("C1")).map(|h| (h.count, h.partial))
    })
}

/// An old message opened from a search stores the rows around it, and nothing
/// says how far they are from the newest ones. The newest page that lands far
/// above them must record that, or the next paint from the store shows both
/// as one block and counts it as complete.
#[gpui::test]
async fn a_newest_page_far_above_the_stored_rows_keeps_the_count_partial(cx: &mut TestAppContext) {
    let r = rig(cx);
    for n in 2..=200 {
        r.provider.add_message(msg("C1", &t(n), "missed"));
    }
    r.session.update(cx, |s, cx| {
        s.focus(cid("C1"), false, false, cx);
        s.open_at(domain::test_support::mid("C1", &t(40)), cx);
    });
    settle_until(cx, |cx| {
        r.session
            .read_with(cx, |s, _| !s.state().windows[&cid("C1")].is_live())
    });
    settle(cx);
    let top = window_newest(cx, &r);
    assert!(top < Some(ts(&t(151))), "the page starts above {top:?}");
    r.session.update(cx, |s, cx| {
        // The first call makes 200 the latest, the second moves the marker to
        // a row the store holds.
        for n in [200, 40] {
            s.mark_unread(domain::test_support::mid("C1", &t(n)), cx);
        }
    });
    settle(cx);

    r.provider.hold(Op::History);
    r.session
        .update(cx, |s, cx| s.jump_to_latest(cid("C1"), cx));
    settle_until(cx, |cx| window_newest(cx, &r) == top);
    let jumped = count_once_loaded(cx, &r);
    assert!(jumped.is_some_and(|c| c.1), "after a jump: {jumped:?}");

    settle(cx);
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    r.provider.hold(Op::History);
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| window_newest(cx, &r) == Some(ts(&t(200))));
    assert_eq!(count_once_loaded(cx, &r), Some((50, true)), "after lean");
}

fn tss_of(cx: &mut TestAppContext, r: &Rig, c: &str) -> Vec<u32> {
    r.session.read_with(cx, |s, _| {
        s.state().windows.get(&cid(c)).map_or(Vec::new(), |w| {
            w.messages()
                .iter()
                .map(|m| m.id.ts.0.split('.').next().unwrap().parse().unwrap())
                .collect()
        })
    })
}

fn c2_gaps(r: &Rig) -> Vec<(MessageTs, MessageTs)> {
    block(r.store.gaps(&ws(), &cid("C2")))
        .unwrap()
        .into_iter()
        .map(|g| (g.after, g.before))
        .collect()
}

fn c2_count(cx: &mut TestAppContext, r: &Rig) -> Option<(u32, bool)> {
    r.session.read_with(cx, |s, _| {
        domain::held_unread(s.state(), &cid("C2")).map(|h| (h.count, h.partial))
    })
}

/// C2 of 200 messages, not opened since the start, whose store holds the
/// first one: message 40 is opened from a search. Returns the newest row the
/// jump stored.
fn jumped_to_an_old_message(cx: &mut TestAppContext) -> (Rig, u32) {
    let r = rig_with(cx, &["C2"]);
    // The first sync's start is used up, so a later reconnect plans C2 only
    // from what is stored.
    r.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C2"),
        ..counts(1).remove(0)
    }]);
    reconnect(&r);
    settle_until(cx, |cx| {
        r.session
            .read_with(cx, |s, _| s.catch_up_start(&cid("C2")).is_none())
    });
    settle(cx);
    for n in 2..=200 {
        r.provider.add_message(msg("C2", &t(n), "missed"));
    }
    r.session.update(cx, |s, cx| {
        s.open_at(domain::test_support::mid("C2", &t(40)), cx);
    });
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&40));
    settle(cx);
    let top = *tss_of(cx, &r, "C2").last().unwrap();
    assert!((40..150).contains(&top), "{top}");
    (r, top)
}

/// Marks C2 unread from message 40 on, with `last` its newest message.
fn unread_from_40(cx: &mut TestAppContext, r: &Rig, last: u32) {
    r.session.update(cx, |s, cx| {
        s.focus(cid("C2"), false, false, cx);
        for n in [last, 40] {
            s.mark_unread(domain::test_support::mid("C2", &t(n)), cx);
        }
    });
    settle(cx);
}

/// The newest 50 of C2 up to `last` are shown alone, counted with a `+`, and
/// the store holds the hole from `top` up to them.
#[track_caller]
fn hole_is_kept(cx: &mut TestAppContext, r: &Rig, top: u32, last: u32, when: &str) {
    let rows = tss_of(cx, r, "C2");
    assert_eq!(rows, (last - 49..=last).collect::<Vec<_>>(), "{when}");
    assert_eq!(c2_count(cx, r), Some((50, true)), "{when}");
    let gaps = c2_gaps(r);
    assert!(
        gaps.contains(&(ts(&t(top)), ts(&t(last - 49)))),
        "{when}: {gaps:?}"
    );
}

/// Lean mode and a restart paint C2 from the store: neither joins the blocks.
fn hole_survives(cx: &mut TestAppContext, r: Rig, top: u32, last: u32) -> Rig {
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    r.provider.hold(Op::History);
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&last));
    hole_is_kept(cx, &r, top, last, "painted after lean");
    r.provider.release();
    settle(cx);
    hole_is_kept(cx, &r, top, last, "after lean");

    let r = restarted(cx, r, last);
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&last));
    settle(cx);
    unread_from_40(cx, &r, last);
    hole_is_kept(cx, &r, top, last, "after a restart");
    r
}

/// A new session over the same store, after its first sync; C2 goes up to
/// `last` on the server.
fn restarted(cx: &mut TestAppContext, r: Rig, last: u32) -> Rig {
    let Rig { store, session, .. } = r;
    drop(session);
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_member(member("u1", "Me"));
    for c in ["C1", "C2"] {
        provider.add_conversation(conv(c, c));
        provider.add_message(msg(c, &t(1), "hi"));
    }
    for n in 2..=last {
        provider.add_message(msg("C2", &t(n), "missed"));
    }
    provider.set_counts(vec![ConversationCounts {
        conversation: cid("C2"),
        ..counts(last).remove(0)
    }]);
    let (p, st): (Arc<dyn ChatProvider>, Arc<dyn Store>) = (provider.clone(), store.clone());
    let session = cx.new(|cx| WorkspaceSession::new(p, st, cx));
    settle_until(cx, |cx| {
        session.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    Rig {
        provider,
        store,
        session,
    }
}

/// Scrolls C2 up until the hole over `top` is gone; the window is then whole.
fn scroll_fills_the_hole(cx: &mut TestAppContext, r: &Rig, top: u32, last: u32) {
    for _ in 0..12 {
        if tss_of(cx, r, "C2").first().is_some_and(|n| *n <= top) {
            break;
        }
        r.session.update(cx, |s, cx| s.load_older(cid("C2"), cx));
        settle(cx);
    }
    let rows = tss_of(cx, r, "C2");
    let first = rows[0];
    assert!(first <= top, "the hole was crossed: {first}");
    assert_eq!(rows, (first..=last).collect::<Vec<_>>(), "nothing skipped");
    let gaps = c2_gaps(r);
    assert!(gaps.iter().all(|g| g.1 <= ts(&t(top))), "{gaps:?}");
}

/// 201 and 202 are posted in C2 by someone else, and stored.
fn two_live_posts(cx: &mut TestAppContext, r: &Rig) {
    for n in [201, 202] {
        let mut m = msg("C2", &t(n), "live");
        m.author = Some(uid("u2"));
        r.provider.add_message(m.clone());
        r.provider.push(ProviderEvent::MessagePosted(m));
    }
    settle_until(cx, |_| {
        block(r.store.message(&ws(), &cid("C2"), &ts(&t(202))))
            .unwrap()
            .is_some()
    });
}

/// Opens C2 at its newest messages, unread from 40 on.
fn open_c2(cx: &mut TestAppContext, r: &Rig, last: u32) {
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    settle_until(cx, |cx| tss_of(cx, r, "C2").contains(&last));
    settle(cx);
    unread_from_40(cx, r, last);
}

/// A post that arrives while the window is away from the newest messages is
/// stored over the rows the jump stored, with everything between unknown.
#[gpui::test]
async fn a_post_after_a_jump_from_search_records_the_hole_under_it(cx: &mut TestAppContext) {
    let (r, top) = jumped_to_an_old_message(cx);
    two_live_posts(cx, &r);
    let gaps = c2_gaps(&r);
    assert!(gaps.contains(&(ts(&t(top)), ts(&t(201)))), "{gaps:?}");
    assert!(gaps.iter().all(|g| g.1 <= ts(&t(201))), "{gaps:?}");
    unread_from_40(cx, &r, 202);

    r.provider.hold(Op::History);
    r.session
        .update(cx, |s, cx| s.jump_to_latest(cid("C2"), cx));
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&202));
    assert_eq!(tss_of(cx, &r, "C2"), [201, 202], "the old rows stay out");
    r.provider.release();
    settle(cx);
    hole_is_kept(cx, &r, top, 202, "after the jump to latest");
    let r = hole_survives(cx, r, top, 202);
    scroll_fills_the_hole(cx, &r, top, 202);
}

/// The rows a jump stored, their window let go, then the channel opened: the
/// newest page is stored over them.
#[gpui::test]
async fn a_newest_page_over_a_dropped_window_records_the_hole(cx: &mut TestAppContext) {
    let (r, top) = jumped_to_an_old_message(cx);
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    settle(cx);
    assert!(tss_of(cx, &r, "C2").is_empty(), "the window was let go");
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&200));
    settle(cx);
    unread_from_40(cx, &r, 200);
    hole_is_kept(cx, &r, top, 200, "after opening it");
    let r = hole_survives(cx, r, top, 200);
    scroll_fills_the_hole(cx, &r, top, 200);
}

/// A hole that scrolling filled is not fetched again at the next reconnect.
#[gpui::test]
async fn a_filled_hole_is_not_fetched_again_on_reconnect(cx: &mut TestAppContext) {
    let (r, top) = jumped_to_an_old_message(cx);
    unread_from_40(cx, &r, 200);
    r.session
        .update(cx, |s, cx| s.jump_to_latest(cid("C2"), cx));
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&200));
    settle(cx);
    hole_is_kept(cx, &r, top, 200, "after the jump to latest");
    scroll_fills_the_hole(cx, &r, top, 200);
    r.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C2"),
        ..counts(200).remove(0)
    }]);
    let before = history_calls(&r).len();
    reconnect(&r);
    settle(cx);
    settle(cx);
    let calls = history_calls(&r);
    assert!(
        calls[before..].iter().all(|(c, _)| *c != cid("C2")),
        "{:?}",
        &calls[before..]
    );
}

/// One page up, the count is every message from the oldest shown (or from the
/// first unread one, 40) to `last`, with a `+` until 40 is reached.
#[track_caller]
fn the_count_is_honest_one_page_up(cx: &mut TestAppContext, r: &Rig, last: u32) {
    let was = tss_of(cx, r, "C2")[0];
    r.session.update(cx, |s, cx| s.load_older(cid("C2"), cx));
    settle(cx);
    let first = tss_of(cx, r, "C2")[0];
    assert!(first < was, "scrolled up from {was}");
    let whole = (last + 1 - first.max(40), first > 40);
    assert_eq!(c2_count(cx, r), Some(whole), "from {first}");
}

// The four below check what the user sees, not the recorded gap: 40 to 202 are
// unread and only the newest 50 are held, so the count is 50 with a `+`.

#[gpui::test]
async fn the_count_is_partial_straight_after_a_jump_over_a_hole(cx: &mut TestAppContext) {
    let (r, _) = jumped_to_an_old_message(cx);
    two_live_posts(cx, &r);
    unread_from_40(cx, &r, 202);
    r.session
        .update(cx, |s, cx| s.jump_to_latest(cid("C2"), cx));
    settle_until(cx, |cx| tss_of(cx, &r, "C2").contains(&202));
    settle(cx);
    assert_eq!(c2_count(cx, &r), Some((50, true)));
}

#[gpui::test]
async fn the_count_over_a_hole_is_partial_after_lean_mode(cx: &mut TestAppContext) {
    let (r, _) = jumped_to_an_old_message(cx);
    two_live_posts(cx, &r);
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    settle(cx);
    open_c2(cx, &r, 202);
    assert_eq!(c2_count(cx, &r), Some((50, true)));
    the_count_is_honest_one_page_up(cx, &r, 202);
}

#[gpui::test]
async fn the_count_over_a_hole_is_partial_after_a_restart(cx: &mut TestAppContext) {
    let (r, _) = jumped_to_an_old_message(cx);
    two_live_posts(cx, &r);
    let r = restarted(cx, r, 202);
    open_c2(cx, &r, 202);
    assert_eq!(c2_count(cx, &r), Some((50, true)));
    the_count_is_honest_one_page_up(cx, &r, 202);
}

/// Path two: the newest page is stored over the old rows, and scrolling up
/// reads what is under it.
#[gpui::test]
async fn scrolling_up_from_a_page_over_a_dropped_window_skips_nothing(cx: &mut TestAppContext) {
    let (r, top) = jumped_to_an_old_message(cx);
    r.session.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    r.session.update(cx, |s, cx| s.set_lean(false, cx));
    settle(cx);
    open_c2(cx, &r, 200);
    scroll_fills_the_hole(cx, &r, top, 200);
}
