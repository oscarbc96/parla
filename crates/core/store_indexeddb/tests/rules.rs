//! The rules of the store beyond the shared contract: error mapping, parallel
//! operations, a connection closed by another tab.

use std::sync::Arc;

use domain::{ConversationId, Message, MessageId, MessageTs, NoExtCodec, PersistOp};
use settings::WorkspaceKey;
use store::{Store, StoreError};
use store_indexeddb::{IdbStore, map_js_error};
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::DomException;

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

fn dom(name: &str, message: &str) -> wasm_bindgen::JsValue {
    DomException::new_with_message_and_name(message, name)
        .expect("a DOMException")
        .into()
}

#[wasm_bindgen_test]
fn a_full_quota_is_a_limit_error() {
    assert!(matches!(
        map_js_error(&dom("QuotaExceededError", "quota")),
        StoreError::Limit(_)
    ));
}

#[wasm_bindgen_test]
fn a_newer_database_is_a_migration_error_and_a_closing_one_is_closed() {
    assert!(matches!(
        map_js_error(&dom("VersionError", "v")),
        StoreError::Migration(_)
    ));
    assert_eq!(
        map_js_error(&dom("InvalidStateError", "s")),
        StoreError::Closed
    );
}

#[wasm_bindgen_test]
fn an_error_never_carries_the_browser_message() {
    let e = map_js_error(&dom(
        "DataError",
        "key [w1, SECRET-MESSAGE-TEXT] is invalid",
    ));
    assert!(!format!("{e:?} {e}").contains("SECRET"), "{e}");
}

#[wasm_bindgen_test]
async fn parallel_operations_all_land() {
    let name = unique_name("rules-parallel");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let puts = (0..20).map(|n| {
        let conv = format!("c{n}");
        s.apply(
            &w,
            PersistOp::Messages {
                conversation: ConversationId(Arc::from(conv.as_str())),
                messages: vec![message(&conv, "100.000001", "hello")],
            },
        )
    });
    for r in futures::future::join_all(puts).await {
        r.unwrap();
    }
    // The conversation rows are what `latest_all` walks.
    let convs = (0..20)
        .map(|n| domain_conversation(&format!("c{n}")))
        .collect();
    s.apply(&w, PersistOp::Conversations(convs)).await.unwrap();
    assert_eq!(s.latest_all(&w).await.unwrap().len(), 20);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

fn domain_conversation(id: &str) -> domain::Conversation {
    domain::Conversation {
        id: ConversationId(Arc::from(id)),
        kind: domain::ConversationKind::Channel,
        name: Arc::from(id),
        peer: None,
        is_member: true,
        is_archived: false,
        is_open: true,
        is_muted: false,
        last_read: None,
        latest: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
        participants: Arc::from([]),
        member_ids: Arc::from([]),
        topic: Arc::from(""),
        member_count: None,
        purpose: Arc::from(""),
        ext: domain::ProviderExt::none(),
    }
}

#[wasm_bindgen_test]
async fn parallel_read_modify_writes_do_not_lose_each_other() {
    let name = unique_name("rules-rmw");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let conv = ConversationId(Arc::from("c1"));
    let id = MessageId {
        conversation: conv.clone(),
        ts: MessageTs(Arc::from("100.000001")),
    };
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: conv.clone(),
            messages: vec![message("c1", "100.000001", "first")],
        },
    )
    .await
    .unwrap();
    let edit = s.apply(
        &w,
        PersistOp::EditMessage {
            id: id.clone(),
            text: Arc::from("second"),
            plain: Arc::from("second"),
            edited: MessageTs(Arc::from("101.000001")),
        },
    );
    let summary = s.apply(
        &w,
        PersistOp::ThreadSummary {
            root: id.clone(),
            reply_count: 3,
            latest_reply: None,
            reply_users: Arc::from([]),
        },
    );
    let (a, b) = futures::future::join(edit, summary).await;
    a.unwrap();
    b.unwrap();
    let m = s.message(&w, &conv, &id.ts).await.unwrap().unwrap();
    assert_eq!(&*m.text, "second");
    assert_eq!(m.reply_count, 3);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_store_closed_by_another_tab_answers_closed() {
    let name = unique_name("rules-closed");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    // Deleting the database makes this connection close itself (as a second
    // tab signing out would).
    IdbStore::delete_database(&name).await.unwrap();
    let err = s.conversations(&ws()).await.err().expect("closed");
    assert_eq!(err, StoreError::Closed);
}
