//! The eager rule and atomicity: an operation starts when it is called and
//! runs to its end whatever the caller does with the returned future; a
//! transaction that is dropped, or fails half way, keeps nothing.

use std::sync::Arc;

use domain::{
    ClientMsgId, ConversationId, Message, MessageId, MessageTs, NoExtCodec, OutboxItem,
    OutboxState, PersistOp,
};
use js_sys::{Array, Object, Reflect};
use settings::WorkspaceKey;
use store::Store;
use store_indexeddb::{IdbStore, begin, request};
use wasm_bindgen_test::wasm_bindgen_test;

use crate::support::unique_name;

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn item(id: &str) -> OutboxItem {
    OutboxItem {
        id: ClientMsgId(Arc::from(id)),
        conversation: ConversationId(Arc::from("c1")),
        thread: None,
        broadcast: false,
        text: Arc::from("hi"),
        created_ms: 1,
        attempts: 0,
        state: OutboxState::Queued,
    }
}

fn message(ts: &str) -> Message {
    Message::new(
        MessageId {
            conversation: ConversationId(Arc::from("c1")),
            ts: MessageTs(Arc::from(ts)),
        },
        None,
        Arc::from("hello"),
    )
}

#[wasm_bindgen_test]
async fn a_write_is_started_when_it_is_called_not_when_it_is_polled() {
    let name = unique_name("eager-call");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    // Never polled before the read below is awaited.
    let pending = s.outbox_put(&w, item("a"));
    let got = s.outbox(&w).await.unwrap();
    assert_eq!(got.len(), 1, "the earlier call's write is visible");
    pending.await.unwrap();
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_dropped_write_future_does_not_lose_or_truncate_the_write() {
    let name = unique_name("eager-drop");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    // A multi-request operation (reads, then writes), dropped unpolled.
    drop(s.apply(
        &w,
        PersistOp::Messages {
            conversation: ConversationId(Arc::from("c1")),
            messages: (1..=30).map(|n| message(&format!("{n}.000000"))).collect(),
        },
    ));
    let got = s
        .messages_before(&w, &ConversationId(Arc::from("c1")), None, 100)
        .await
        .unwrap();
    assert_eq!(got.len(), 30);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn calls_made_back_to_back_write_in_call_order() {
    let name = unique_name("eager-order");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let id = ClientMsgId(Arc::from("a"));
    let put = s.outbox_put(&w, item("a"));
    let remove = s.outbox_remove(&w, &id);
    let (removed, put) = futures::future::join(remove, put).await;
    removed.unwrap();
    put.unwrap();
    assert!(s.outbox(&w).await.unwrap().is_empty());
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_dropped_transaction_aborts_and_keeps_nothing() {
    let name = unique_name("eager-tx-drop");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    {
        let tx = begin(&s.raw_db(), &["local"], true).unwrap();
        let row = Object::new();
        Reflect::set(&row, &"k".into(), &Array::of1(&"half".into())).unwrap();
        tx.store("local").unwrap().put(&row).unwrap();
        // Dropped without `finish`: as an operation that returned early.
    }
    let tx = begin(&s.raw_db(), &["local"], false).unwrap();
    let count = request(tx.store("local").unwrap().count())
        .unwrap()
        .await
        .unwrap();
    tx.finish().await.unwrap();
    assert_eq!(
        count.as_f64(),
        Some(0.0),
        "the dropped transaction committed"
    );
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_operation_that_fails_half_way_leaves_no_partial_rows() {
    let name = unique_name("eager-atomic");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let c = ConversationId(Arc::from("c1"));
    s.fail_after_puts(2);
    let err = s
        .apply(
            &w,
            PersistOp::Messages {
                conversation: c.clone(),
                messages: (1..=5).map(|n| message(&format!("{n}.000000"))).collect(),
            },
        )
        .await;
    assert!(err.is_err());
    assert!(
        s.messages_before(&w, &c, None, 100)
            .await
            .unwrap()
            .is_empty()
    );
    // The store is usable afterwards.
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: c.clone(),
            messages: vec![message("1.000000")],
        },
    )
    .await
    .unwrap();
    assert_eq!(s.messages_before(&w, &c, None, 100).await.unwrap().len(), 1);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}
