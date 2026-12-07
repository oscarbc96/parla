//! The token index: a search finds what a bounded scan would not reach, and the
//! index follows inserts, edits and deletes; rows outside the recency window
//! (or with too many tokens) are searched through the `unindexed` fallback.

use std::sync::Arc;

use domain::{ConversationId, Message, MessageId, MessageTs, NoExtCodec, PersistOp, SearchQuery};
use settings::WorkspaceKey;
use store::Store;
use store_indexeddb::IdbStore;
use wasm_bindgen_test::wasm_bindgen_test;

use crate::support::unique_name;

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn id(conv: &str, ts: &str) -> MessageId {
    MessageId {
        conversation: ConversationId(Arc::from(conv)),
        ts: MessageTs(Arc::from(ts)),
    }
}

fn put(conv: &str, ts: &str, text: &str) -> PersistOp {
    PersistOp::Messages {
        conversation: ConversationId(Arc::from(conv)),
        messages: vec![Message::new(id(conv, ts), None, Arc::from(text))],
    }
}

fn chatter(conv: &str, from: u32, n: u32) -> PersistOp {
    PersistOp::Messages {
        conversation: ConversationId(Arc::from(conv)),
        messages: (from..from + n)
            .map(|t| Message::new(id(conv, &format!("{t}.000000")), None, Arc::from("chatter")))
            .collect(),
    }
}

/// A store holding `needle` messages far older than 100 newer ones, with a
/// scan budget (24 rows) that cannot reach them.
async fn seeded(label: &str) -> (IdbStore, String) {
    let name = unique_name(label);
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), put("quiet", "1.000000", "needle in the quiet one"))
        .await
        .unwrap();
    s.apply(&ws(), chatter("busy", 1_000, 100)).await.unwrap();
    s.set_search_scan_max(24);
    (s, name)
}

async fn found(s: &IdbStore, text: &str) -> Vec<MessageId> {
    let q = SearchQuery {
        text: text.into(),
        ..Default::default()
    };
    s.search_filtered(&ws(), &q, 10)
        .await
        .unwrap()
        .into_iter()
        .map(|h| h.message.id)
        .collect()
}

async fn count(s: &IdbStore, index: &str) -> f64 {
    let tx = store_indexeddb::begin(&s.raw_db(), &["messages"], false).unwrap();
    let ix = tx.store("messages").unwrap().index(index).unwrap();
    let n = store_indexeddb::request(ix.count()).unwrap().await.unwrap();
    tx.finish().await.unwrap();
    n.as_f64().unwrap()
}

#[wasm_bindgen_test]
async fn an_old_match_is_found_past_the_scan_budget() {
    let (s, name) = seeded("idx-old").await;
    assert_eq!(found(&s, "needle").await, vec![id("quiet", "1.000000")]);
    assert_eq!(found(&s, "need*").await, vec![id("quiet", "1.000000")]);
    assert_eq!(
        found(&s, "\"the quiet one\"").await,
        vec![id("quiet", "1.000000")]
    );
    assert!(found(&s, "needle nothing").await.is_empty());
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_edit_moves_the_message_to_its_new_words() {
    let (s, name) = seeded("idx-edit").await;
    s.apply(
        &ws(),
        PersistOp::EditMessage {
            id: id("quiet", "1.000000"),
            text: Arc::from("haystack now"),
            plain: Arc::from("haystack now"),
            edited: MessageTs(Arc::from("2.000000")),
        },
    )
    .await
    .unwrap();
    assert!(found(&s, "needle").await.is_empty());
    assert_eq!(found(&s, "haystack").await, vec![id("quiet", "1.000000")]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_delete_removes_the_message_from_the_index() {
    let (s, name) = seeded("idx-delete").await;
    assert_eq!(found(&s, "needle").await.len(), 1);
    s.apply(&ws(), PersistOp::DeleteMessage(id("quiet", "1.000000")))
        .await
        .unwrap();
    assert!(found(&s, "needle").await.is_empty());
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_message_older_than_the_window_is_searched_through_the_fallback() {
    let name = unique_name("idx-window");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    // History loaded after the newest messages: 1.0 s against 1e9 s is far
    // outside the one year window.
    s.apply(&ws(), chatter("busy", 1_000_000_000, 100))
        .await
        .unwrap();
    s.apply(&ws(), put("quiet", "1.000000", "ancient needle"))
        .await
        .unwrap();
    s.set_search_scan_max(24);
    assert_eq!(count(&s, "unindexed").await, 1.0);
    assert_eq!(found(&s, "needle").await, vec![id("quiet", "1.000000")]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_message_with_too_many_words_is_searched_through_the_fallback() {
    let name = unique_name("idx-wide");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let wide = (0..600)
        .map(|n| format!("w{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    s.apply(&ws(), put("quiet", "1.000000", &wide))
        .await
        .unwrap();
    s.apply(&ws(), chatter("busy", 1_000, 100)).await.unwrap();
    s.set_search_scan_max(24);
    assert_eq!(count(&s, "unindexed").await, 1.0);
    assert_eq!(found(&s, "w599").await, vec![id("quiet", "1.000000")]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn the_conversation_filter_applies_to_index_hits() {
    let (s, name) = seeded("idx-filter").await;
    let q = SearchQuery {
        text: "need*".into(),
        conversations: vec![ConversationId(Arc::from("busy"))],
        ..Default::default()
    };
    assert!(s.search_filtered(&ws(), &q, 10).await.unwrap().is_empty());
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}
