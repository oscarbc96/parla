//! Dropping a store and deleting its database right away. An operation the
//! store already started runs to its end after the drop and keeps a transaction
//! open; the delete waits for it instead of answering `blocked`.
//!
//! Without the fix, `a_delete_waits_for_a_closing_connection_that_still_has_a_transaction`
//! and `an_open_right_after_a_detached_delete_keeps_the_new_store` fail. The
//! `guard_` tests pass without it too: they keep behaviour that must not
//! regress (a write, a read in flight, no leftovers, `blocked` for a connection
//! held open) and are not reproductions.

use std::sync::Arc;

use domain::{ConversationId, Message, MessageId, MessageTs, NoExtCodec, PersistOp};
use futures::FutureExt;
use settings::WorkspaceKey;
use store::Store;
use store_indexeddb::{IdbStore, begin, is_blocked, request, running_transactions};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

use crate::support::unique_name;

fn batch(n: usize) -> PersistOp {
    let conversation = ConversationId(Arc::from("c1"));
    let messages = (0..n)
        .map(|i| {
            Message::new(
                MessageId {
                    conversation: conversation.clone(),
                    ts: MessageTs(Arc::from(format!("{}.000001", 100 + i))),
                },
                None,
                Arc::from(format!("message number {i} with some words to index")),
            )
        })
        .collect();
    PersistOp::Messages {
        conversation,
        messages,
    }
}

/// Lets the tasks already queued run until the operation has begun its
/// transaction on `name`, without waiting for the browser. Panics when it has
/// not begun after a few turns, so a test never runs on nothing.
async fn wait_until_begun(name: &str) {
    for _ in 0..20 {
        if running_transactions(name) > 0 {
            return;
        }
        wasm_bindgen_futures::JsFuture::from(js_sys::Promise::resolve(
            &wasm_bindgen::JsValue::NULL,
        ))
        .await
        .unwrap();
    }
    panic!("no transaction began on {name}");
}

#[wasm_bindgen_test]
async fn guard_a_delete_right_after_dropping_a_store_with_a_write_in_flight_succeeds() {
    let w = WorkspaceKey::new("fake", "w1");
    for i in 0..30 {
        let name = unique_name(&format!("close-write-{i}"));
        let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
        // Polled once (the write is under way), then dropped with the store.
        assert!(s.apply(&w, batch(600)).now_or_never().is_none());
        wait_until_begun(&name).await;
        drop(s);
        IdbStore::delete_database(&name).await.unwrap();
    }
}

#[wasm_bindgen_test]
async fn guard_a_delete_right_after_dropping_a_store_with_a_read_in_flight_succeeds() {
    let w = WorkspaceKey::new("fake", "w1");
    for i in 0..30 {
        let name = unique_name(&format!("close-read-{i}"));
        let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
        assert!(s.conversations(&w).now_or_never().is_none());
        wait_until_begun(&name).await;
        drop(s);
        IdbStore::delete_database(&name).await.unwrap();
    }
}

#[wasm_bindgen_test]
async fn guard_a_dropped_store_that_wrote_leaves_nothing_after_the_delete() {
    let w = WorkspaceKey::new("fake", "w1");
    let name = unique_name("close-gone");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    assert!(s.apply(&w, batch(50)).now_or_never().is_none());
    wait_until_begun(&name).await;
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let got = s
        .messages_before(&w, &ConversationId(Arc::from("c1")), None, 10)
        .await
        .unwrap();
    assert!(got.is_empty());
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

/// A read transaction with requests still queued, begun on `s`.
fn busy_read(s: &IdbStore) -> store_indexeddb::Tx {
    busy_read_n(s, 50)
}

fn busy_read_n(s: &IdbStore, n: usize) -> store_indexeddb::Tx {
    let tx = begin(&s.raw_db(), &["messages"], false).expect("read transaction");
    let st = tx.store("messages").expect("the store");
    for _ in 0..n {
        let _ = st.count();
    }
    tx
}

#[wasm_bindgen_test]
async fn a_delete_waits_for_a_closing_connection_that_still_has_a_transaction() {
    for i in 0..30 {
        let name = unique_name(&format!("close-tx-{i}"));
        let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
        let tx = busy_read(&s);
        drop(s);
        IdbStore::delete_database(&name).await.unwrap();
        tx.finish().await.ok();
    }
}

#[wasm_bindgen_test]
async fn guard_a_delete_still_answers_blocked_for_a_connection_held_open_while_a_transaction_runs()
{
    let name = unique_name("close-held");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let factory: web_sys::IdbFactory = js_sys::Reflect::get(&js_sys::global(), &"indexedDB".into())
        .unwrap()
        .unchecked_into();
    let held: web_sys::IdbDatabase = request(Ok(factory.open(&name).unwrap().into()))
        .unwrap()
        .await
        .unwrap()
        .unchecked_into();
    let tx = busy_read(&s);
    drop(s);
    let err = IdbStore::delete_database(&name).await.expect_err("blocked");
    assert!(is_blocked(&err), "{err:?}");
    held.close();
    tx.finish().await.ok();
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_detached_delete_the_browser_blocks_reports_the_error() {
    let name = unique_name("detached-blocked");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let factory: web_sys::IdbFactory = js_sys::Reflect::get(&js_sys::global(), &"indexedDB".into())
        .unwrap()
        .unchecked_into();
    let held: web_sys::IdbDatabase = request(Ok(factory.open(&name).unwrap().into()))
        .unwrap()
        .await
        .unwrap()
        .unchecked_into();
    drop(s);
    let (tx, rx) = futures::channel::oneshot::channel();
    IdbStore::delete_database_detached_or(&name, move |e| {
        tx.send(e).ok();
    });
    let err = rx.await.expect("the delete reported");
    assert!(is_blocked(&err), "{err:?}");
    held.close();
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_open_right_after_a_detached_delete_keeps_the_new_store() {
    let w = WorkspaceKey::new("fake", "w1");
    for i in 0..10 {
        let name = unique_name(&format!("close-order-{i}"));
        let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
        let tx = busy_read_n(&s, 500);
        drop(s);
        // Sign-out then sign-in: the delete waits for the running transaction,
        // the open asked right after must wait for the delete, not slip in
        // front of it and be wiped.
        IdbStore::delete_database_detached(&name);
        let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
        s.apply(&w, batch(5)).await.unwrap();
        let got = s
            .messages_before(&w, &ConversationId(Arc::from("c1")), None, 10)
            .await
            .unwrap();
        assert_eq!(got.len(), 5, "the new store kept its data");
        tx.finish().await.ok();
        drop(s);
        IdbStore::delete_database(&name).await.unwrap();
    }
}

/// The browser app's sign-out: wipe the workspace, drop the store, delete the
/// database without waiting. What the next open sees is an empty database.
#[wasm_bindgen_test]
async fn guard_sign_out_leaves_nothing_on_the_device() {
    let w = WorkspaceKey::new("fake", "w1");
    let name = unique_name("sign-out");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&w, batch(5)).await.unwrap();
    s.wipe(&w).await.unwrap();
    drop(s);
    IdbStore::delete_database_detached(&name);
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let got = s
        .messages_before(&w, &ConversationId(Arc::from("c1")), None, 10)
        .await
        .unwrap();
    assert!(got.is_empty());
    assert!(s.conversations(&w).await.unwrap().is_empty());
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

/// The database goes while the store is still alive (the root erases by name
/// whenever the session ends): later operations answer closed, never hang or
/// resurrect the data, and a reopen is empty.
#[wasm_bindgen_test]
async fn a_delete_while_the_store_is_alive_closes_it_and_a_reopen_is_empty() {
    let w = WorkspaceKey::new("fake", "w1");
    let name = unique_name("alive-delete");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&w, batch(5)).await.unwrap();
    IdbStore::delete_database(&name).await.unwrap();
    let c1 = ConversationId(Arc::from("c1"));
    let err = s
        .messages_before(&w, &c1, None, 10)
        .await
        .expect_err("closed");
    assert!(matches!(err, store::StoreError::Closed), "{err:?}");
    let err = s.apply(&w, batch(1)).await.expect_err("closed");
    assert!(matches!(err, store::StoreError::Closed), "{err:?}");
    drop(s);
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    assert!(
        s.messages_before(&w, &c1, None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}
