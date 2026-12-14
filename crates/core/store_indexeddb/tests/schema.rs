//! The schema and its migrations: v1, an upgrade that keeps data, a database
//! newer than the build, a failed step, and deleting the database.

use std::sync::Arc;

use domain::{ConversationId, Message, MessageId, MessageTs, NoExtCodec, PersistOp};
use settings::WorkspaceKey;
use store::{Store, StoreError};
use store_indexeddb::schema::{STEPS, Step, Upgrade};
use store_indexeddb::{IdbStore, begin};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;

use crate::support::unique_name;

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn message(conv: &str, ts: &str, text: &str) -> Message {
    Message::new(
        MessageId {
            conversation: ConversationId(Arc::from(conv)),
            ts: MessageTs(Arc::from(ts)),
        },
        None,
        Arc::from(text),
    )
}

async fn open(name: &str, steps: &'static [Step]) -> Result<IdbStore, StoreError> {
    IdbStore::open_with(name, Arc::new(NoExtCodec), steps).await
}

/// A second version that adds a store, as a real step would.
fn v3(u: &Upgrade<'_>) -> Result<(), StoreError> {
    u.create_store("added_in_v2")?;
    u.create_index("messages", "added_in_v2", "x", false)
}

fn v3_fails(u: &Upgrade<'_>) -> Result<(), StoreError> {
    u.create_store("half_done")?;
    Err(StoreError::Migration("this step fails".into()))
}

const TWO: &[Step] = &[STEPS[0], STEPS[1], STEPS[2], v3];
const BROKEN: &[Step] = &[STEPS[0], STEPS[1], STEPS[2], v3_fails];

fn store_names(s: &IdbStore) -> Vec<String> {
    let list = s.raw_db().object_store_names();
    (0..list.length()).filter_map(|i| list.item(i)).collect()
}

fn index_names(s: &IdbStore, store: &str) -> Vec<String> {
    // Through `begin`, so a delete right after knows the transaction (a raw
    // one is invisible to it and made `blocked` answers flaky).
    let tx = begin(&s.raw_db(), &[store], false).expect("read transaction");
    let list = tx.store(store).expect("the store").index_names();
    (0..list.length()).filter_map(|i| list.item(i)).collect()
}

#[wasm_bindgen_test]
async fn the_schema_creates_every_store_and_index() {
    let name = unique_name("schema-v1");
    let s = open(&name, STEPS).await.unwrap();
    assert_eq!(s.schema_version(), 3);
    let stores = store_names(&s);
    for n in [
        "searches",
        "conversations",
        "members",
        "messages",
        "gaps",
        "outbox",
        "drafts",
        "schedules",
        "reminders",
        "emoji",
        "user_groups",
        "local",
    ] {
        assert!(
            stores.iter().any(|s| s == n),
            "missing store {n}: {stores:?}"
        );
    }
    let ix = index_names(&s, "messages");
    for n in [
        "shown",
        "thread",
        "files",
        "file_id",
        "recent",
        "tokens",
        "unindexed",
    ] {
        assert!(ix.iter().any(|i| i == n), "missing index {n}: {ix:?}");
    }
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_upgrade_from_v2_keeps_the_data_and_adds_the_new_parts() {
    let name = unique_name("schema-upgrade");
    let w = ws();
    let s = open(&name, STEPS).await.unwrap();
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: ConversationId(Arc::from("c1")),
            messages: vec![message("c1", "100.000001", "kept")],
        },
    )
    .await
    .unwrap();
    drop(s);

    let s = open(&name, TWO).await.unwrap();
    assert_eq!(s.schema_version(), 4);
    assert!(store_names(&s).iter().any(|n| n == "added_in_v2"));
    assert!(
        index_names(&s, "messages")
            .iter()
            .any(|n| n == "added_in_v2")
    );
    let got = s
        .messages_before(&w, &ConversationId(Arc::from("c1")), None, 10)
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(&*got[0].text, "kept");
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_database_newer_than_the_build_is_refused() {
    let name = unique_name("schema-newer");
    drop(open(&name, TWO).await.unwrap());
    let err = open(&name, STEPS).await.err().expect("refused");
    assert!(matches!(err, StoreError::Migration(_)), "{err:?}");
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_failed_step_leaves_the_database_as_it_was() {
    let name = unique_name("schema-failed");
    drop(open(&name, STEPS).await.unwrap());
    let err = open(&name, BROKEN).await.err().expect("the step fails");
    assert!(matches!(err, StoreError::Migration(_)), "{err:?}");
    let s = open(&name, STEPS).await.unwrap();
    assert_eq!(s.schema_version(), 3);
    assert!(!store_names(&s).iter().any(|n| n == "half_done"));
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn deleting_the_database_removes_the_data() {
    let name = unique_name("schema-delete");
    let w = ws();
    let s = open(&name, STEPS).await.unwrap();
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: ConversationId(Arc::from("c1")),
            messages: vec![message("c1", "100.000001", "gone")],
        },
    )
    .await
    .unwrap();
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
    let s = open(&name, STEPS).await.unwrap();
    assert!(
        s.messages_before(&w, &ConversationId(Arc::from("c1")), None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn wipe_clears_every_store_the_database_has_not_only_the_first_version_s() {
    let name = unique_name("schema-wipe");
    let w = ws();
    let s = open(&name, TWO).await.unwrap();
    let row = js_sys::Object::new();
    let key: js_sys::Array = ["fake", "w1", "x"]
        .iter()
        .map(|v| wasm_bindgen::JsValue::from_str(v))
        .collect();
    js_sys::Reflect::set(&row, &"k".into(), &key).unwrap();
    let tx = store_indexeddb::begin(&s.raw_db(), &["added_in_v2"], true).unwrap();
    store_indexeddb::request(tx.store("added_in_v2").unwrap().put(&row))
        .unwrap()
        .await
        .unwrap();
    tx.finish().await.unwrap();
    s.wipe(&w).await.unwrap();
    let tx = store_indexeddb::begin(&s.raw_db(), &["added_in_v2"], false).unwrap();
    let n = store_indexeddb::request(tx.store("added_in_v2").unwrap().count())
        .unwrap()
        .await
        .unwrap();
    tx.finish().await.unwrap();
    assert_eq!(n.as_f64(), Some(0.0));
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

const ONE: &[Step] = &[STEPS[0]];

#[wasm_bindgen_test]
async fn upgrading_from_v1_leaves_old_rows_searchable_through_the_unindexed_walk() {
    let name = unique_name("schema-v1-to-v2");
    let w = ws();
    let s = open(&name, ONE).await.unwrap();
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: ConversationId(Arc::from("c1")),
            messages: vec![message("c1", "100.000001", "an old needle")],
        },
    )
    .await
    .unwrap();
    // A version 1 row has neither field: strip them as the old build left it.
    let tx = store_indexeddb::begin(&s.raw_db(), &["messages"], true).unwrap();
    let store = tx.store("messages").unwrap();
    let rows = store_indexeddb::request(store.get_all())
        .unwrap()
        .await
        .unwrap();
    for row in js_sys::Array::from(&rows).iter() {
        for f in ["tok", "ux"] {
            js_sys::Reflect::delete_property(row.unchecked_ref::<js_sys::Object>(), &f.into())
                .unwrap();
        }
        store_indexeddb::request(store.put(&row))
            .unwrap()
            .await
            .unwrap();
    }
    tx.finish().await.unwrap();
    drop(s);
    let s = open(&name, STEPS).await.unwrap();
    assert_eq!(s.schema_version(), 3);
    let q = domain::SearchQuery {
        text: "needle".into(),
        ..Default::default()
    };
    assert_eq!(s.search_filtered(&w, &q, 10).await.unwrap().len(), 1);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}
