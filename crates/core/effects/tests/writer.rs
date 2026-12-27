//! `Writer`: one ordered queue to the store, for persists, the outbox
//! and drafts.

use std::sync::Arc;

use domain::test_support::{cid, cmid, mid, msg};
use domain::{ComposedText, DraftKey, OutboxItem, OutboxOp, OutboxState, PersistOp};
use effects::{Write, Writer};
use futures::executor::{LocalPool, block_on};
use futures::task::LocalSpawnExt as _;
use settings::WorkspaceKey;
use store::{MemoryStore, Store, WriteFault};

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w")
}

fn item(id: &str) -> OutboxItem {
    OutboxItem {
        id: cmid(id),
        conversation: cid("c1"),
        thread: None,
        broadcast: false,
        text: Arc::from("hi"),
        created_ms: 1,
        attempts: 0,
        state: OutboxState::Queued,
    }
}

fn key() -> DraftKey {
    DraftKey {
        conversation: cid("c1"),
        thread: None,
    }
}

fn run(store: &Arc<MemoryStore>, f: impl FnOnce(&Writer)) {
    let (writer, work) = Writer::new(store.clone());
    f(&writer);
    // Closing the queue ends the task once every write has settled.
    drop(writer);
    block_on(work);
}

#[test]
fn persists_reach_the_store_in_emit_order() {
    let store = Arc::new(MemoryStore::default());
    run(&store, |w| {
        w.push(Write::persist(
            ws(),
            PersistOp::Messages {
                conversation: cid("c1"),
                messages: vec![msg("c1", "1.000001", "a")],
            },
        ));
        w.push(Write::persist(
            ws(),
            PersistOp::DeleteMessage(mid("c1", "1.000001")),
        ));
    });
    let page = block_on(store.messages_before(&ws(), &cid("c1"), None, 10)).unwrap();
    assert!(page.is_empty(), "the delete ran after the insert");
}

#[test]
fn an_outbox_put_then_remove_leaves_nothing() {
    let store = Arc::new(MemoryStore::default());
    run(&store, |w| {
        w.push(Write::outbox(ws(), OutboxOp::Put(item("a"))));
        w.push(Write::outbox(ws(), OutboxOp::Put(item("b"))));
        w.push(Write::outbox(ws(), OutboxOp::Remove(cmid("a"))));
    });
    let left = block_on(store.outbox(&ws())).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, cmid("b"));
}

#[test]
fn a_blank_draft_deletes_the_draft_before_it() {
    let store = Arc::new(MemoryStore::default());
    run(&store, |w| {
        w.push(Write::draft(
            ws(),
            key(),
            Some(ComposedText::plain("later")),
            5,
        ));
    });
    let all = block_on(store.drafts(&ws())).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(&*all[0].1.text, "later");
    run(&store, |w| {
        w.push(Write::draft(ws(), key(), None, 6));
    });
    assert!(block_on(store.drafts(&ws())).unwrap().is_empty());
}

#[test]
fn flushed_answers_once_the_earlier_writes_settled() {
    let store = Arc::new(MemoryStore::default());
    let (writer, work) = Writer::new(store.clone());
    writer.push(Write::outbox(ws(), OutboxOp::Put(item("a"))));
    let done = writer.flushed();
    drop(writer);
    block_on(async {
        work.await;
        assert!(done.await.is_ok());
    });
    assert_eq!(block_on(store.outbox(&ws())).unwrap().len(), 1);
}

#[test]
fn a_wipe_clears_the_workspace_after_the_writes_before_it() {
    let store = Arc::new(MemoryStore::default());
    run(&store, |w| {
        w.push(Write::outbox(ws(), OutboxOp::Put(item("a"))));
        w.push(Write::draft(
            ws(),
            key(),
            Some(ComposedText::plain("later")),
            5,
        ));
        w.push(Write::Wipe(ws()));
    });
    assert!(block_on(store.outbox(&ws())).unwrap().is_empty());
    assert!(block_on(store.drafts(&ws())).unwrap().is_empty());
}

#[test]
fn a_latest_read_sees_the_writes_before_it_and_none_after() {
    let store = Arc::new(MemoryStore::default());
    let (writer, work) = Writer::new(store.clone());
    writer.push(Write::persist(
        ws(),
        PersistOp::Messages {
            conversation: cid("c1"),
            messages: vec![msg("c1", "1.000001", "a")],
        },
    ));
    let before = writer.latest(&ws());
    writer.push(Write::persist(
        ws(),
        PersistOp::Messages {
            conversation: cid("c1"),
            messages: vec![msg("c1", "2.000001", "b")],
        },
    ));
    drop(writer);
    block_on(work);
    let seen = block_on(before).unwrap().expect("the read answered");
    assert_eq!(
        seen.get(&cid("c1")),
        Some(&domain::test_support::ts("1.000001"))
    );
}

/// A writer whose task runs as far as it can on each `run_until_stalled`.
fn pooled(store: &Arc<MemoryStore>) -> (Writer, LocalPool) {
    let (writer, work) = Writer::new(store.clone());
    let pool = LocalPool::new();
    pool.spawner().spawn_local(work).unwrap();
    (writer, pool)
}

fn put(w: &Writer, id: &str) {
    w.push(Write::outbox(ws(), OutboxOp::Put(item(id))));
}

#[test]
fn a_failed_message_is_noted_until_a_write_of_it_succeeds() {
    let store = Arc::new(MemoryStore::default());
    let (writer, mut pool) = pooled(&store);
    store.set_write_fault(WriteFault::Fail);
    put(&writer, "a");
    pool.run_until_stalled();
    assert!(writer.failed_outbox(&ws()));
    store.set_write_fault(WriteFault::None);
    put(&writer, "a");
    pool.run_until_stalled();
    assert!(!writer.failed_outbox(&ws()));
}

#[test]
fn a_row_is_unsettled_from_the_push_until_the_store_answers() {
    let store = Arc::new(MemoryStore::default());
    let (writer, mut pool) = pooled(&store);
    put(&writer, "a");
    assert!(writer.unsettled(&ws()), "queued");
    pool.run_until_stalled();
    assert!(!writer.unsettled(&ws()));
    store.set_write_fault(WriteFault::Stall);
    put(&writer, "b");
    pool.run_until_stalled();
    assert!(writer.unsettled(&ws()), "in flight");
}

#[test]
fn a_waiting_flush_does_not_hold_back_later_writes() {
    let store = Arc::new(MemoryStore::default());
    let (writer, mut pool) = pooled(&store);
    store.set_write_fault(WriteFault::Stall);
    put(&writer, "a");
    let mut done = writer.flushed();
    pool.run_until_stalled();
    store.set_write_fault(WriteFault::None);
    put(&writer, "b");
    pool.run_until_stalled();
    assert_eq!(block_on(store.outbox(&ws())).unwrap().len(), 1);
    assert_eq!(done.try_recv(), Ok(None), "the first write never settled");
}
