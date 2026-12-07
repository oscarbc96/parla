//! The token index: a search finds what a bounded scan would not reach, and the
//! index follows inserts, edits and deletes; rows outside the recency window
//! (or with too many tokens) are searched through the `unindexed` fallback.

use std::sync::Arc;

use domain::{
    ConversationId, Message, MessageId, MessageTs, NoExtCodec, PersistOp, SearchQuery, SearchSort,
};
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

async fn ids(s: &IdbStore, q: &SearchQuery, limit: usize) -> Vec<MessageId> {
    s.search_filtered(&ws(), q, limit)
        .await
        .unwrap()
        .into_iter()
        .map(|h| h.message.id)
        .collect()
}

fn query(text: &str) -> SearchQuery {
    SearchQuery {
        text: text.into(),
        ..Default::default()
    }
}

fn msgs(conv: &str, from: u32, n: u32, text: &str) -> PersistOp {
    PersistOp::Messages {
        conversation: ConversationId(Arc::from(conv)),
        messages: (from..from + n)
            .map(|t| Message::new(id(conv, &format!("{t}.000000")), None, Arc::from(text)))
            .collect(),
    }
}

#[wasm_bindgen_test]
async fn a_prefix_search_over_more_rows_than_the_budget_returns_the_newest() {
    let name = unique_name("idx-prefix-newest");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    // Older rows under `azure`, newer under `alpha`: a walk that reads the
    // tokens backwards meets `azure` first and would return the wrong rows.
    s.apply(&ws(), msgs("c", 1_000, 100, "azure"))
        .await
        .unwrap();
    s.apply(&ws(), msgs("c", 2_000, 100, "alpha"))
        .await
        .unwrap();
    s.set_search_scan_max(24);
    let got = ids(&s, &query("a*"), 5).await;
    let want: Vec<_> = (2_095..=2_099)
        .rev()
        .map(|t| id("c", &format!("{t}.000000")))
        .collect();
    assert_eq!(got, want);
    let mut q = query("a*");
    q.sort = SearchSort::Oldest;
    let got = ids(&s, &q, 3).await;
    let want: Vec<_> = (1_000..=1_002)
        .map(|t| id("c", &format!("{t}.000000")))
        .collect();
    assert_eq!(got, want);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_row_under_several_prefix_tokens_is_returned_once() {
    let name = unique_name("idx-prefix-once");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), put("c", "1.000000", "alpha alps alder"))
        .await
        .unwrap();
    s.apply(&ws(), put("c", "2.000000", "alpha")).await.unwrap();
    // Five index entries, two rows (relevance order: the row with three
    // matching words first): the budget is charged per row.
    s.set_search_scan_max(2);
    assert_eq!(
        ids(&s, &query("al*"), 10).await,
        vec![id("c", "1.000000"), id("c", "2.000000")]
    );
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_conversation_filter_finds_an_old_message_of_a_common_word() {
    let name = unique_name("idx-conv-common");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), put("quiet", "1.000000", "common old"))
        .await
        .unwrap();
    let busy = store_indexeddb::SEARCH_SCAN_MAX as u32 + 100;
    s.apply(&ws(), msgs("busy", 1_000, busy, "common"))
        .await
        .unwrap();
    let mut q = query("common");
    q.conversations = vec![ConversationId(Arc::from("quiet"))];
    assert_eq!(ids(&s, &q, 10).await, vec![id("quiet", "1.000000")]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_far_future_timestamp_does_not_push_later_rows_out_of_the_index() {
    let name = unique_name("idx-future");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), put("c", "9999999999.000000", "from the future"))
        .await
        .unwrap();
    let day_ago = (js_sys::Date::now() / 1000.0) as u64 - 86_400;
    s.apply(
        &ws(),
        put("c", &format!("{day_ago}.000000"), "recent needle"),
    )
    .await
    .unwrap();
    assert_eq!(count(&s, "unindexed").await, 0.0);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_word_over_32_characters_is_found_exact_and_by_prefix() {
    let name = unique_name("idx-long");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let base = "a".repeat(40);
    s.apply(&ws(), put("c", "1.000000", &format!("{base}b")))
        .await
        .unwrap();
    s.apply(&ws(), put("c", "2.000000", &format!("{base}c")))
        .await
        .unwrap();
    s.apply(&ws(), chatter("busy", 1_000, 100)).await.unwrap();
    s.set_search_scan_max(24);
    assert_eq!(
        ids(&s, &query(&format!("{base}b")), 10).await,
        vec![id("c", "1.000000")]
    );
    let both = ids(&s, &query(&format!("{}*", "a".repeat(35))), 10).await;
    assert_eq!(both, vec![id("c", "2.000000"), id("c", "1.000000")]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn oldest_and_relevance_orders_work_through_the_index() {
    let name = unique_name("idx-orders");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), put("c", "1.000000", "needle"))
        .await
        .unwrap();
    s.apply(&ws(), put("c", "2.000000", "needle needle"))
        .await
        .unwrap();
    s.apply(&ws(), put("c", "3.000000", "needle"))
        .await
        .unwrap();
    s.apply(&ws(), chatter("busy", 1_000, 100)).await.unwrap();
    s.set_search_scan_max(24);
    let mut q = query("needle");
    q.sort = SearchSort::Oldest;
    assert_eq!(
        ids(&s, &q, 10).await,
        vec![
            id("c", "1.000000"),
            id("c", "2.000000"),
            id("c", "3.000000")
        ]
    );
    q.sort = SearchSort::Relevant;
    assert_eq!(
        ids(&s, &q, 10).await,
        vec![
            id("c", "2.000000"),
            id("c", "3.000000"),
            id("c", "1.000000")
        ]
    );
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn day_bounds_apply_to_a_prefix_walk() {
    let name = unique_name("idx-days");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), put("c", "1.000000", "needle"))
        .await
        .unwrap();
    s.apply(&ws(), put("c", "864000.000000", "needle"))
        .await
        .unwrap();
    let mut q = query("need*");
    q.before = Some(jiff::civil::date(1970, 1, 5));
    assert_eq!(ids(&s, &q, 10).await, vec![id("c", "1.000000")]);
    let mut q = query("need*");
    q.after = Some(jiff::civil::date(1970, 1, 5));
    assert_eq!(ids(&s, &q, 10).await, vec![id("c", "864000.000000")]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn token_and_unindexed_hits_merge_in_time_order_under_a_budget_cut() {
    let name = unique_name("idx-merge");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), chatter("busy", 1_000_000_000, 100))
        .await
        .unwrap();
    // Two in the index, two older than its window.
    for t in ["1000000150", "1000000160", "5", "3"] {
        s.apply(&ws(), put("c", &format!("{t}.000000"), "needle"))
            .await
            .unwrap();
    }
    s.set_search_scan_max(24);
    assert_eq!(count(&s, "unindexed").await, 2.0);
    let order = |ts: &[&str]| {
        ts.iter()
            .map(|t| id("c", &format!("{t}.000000")))
            .collect::<Vec<_>>()
    };
    let mut q = query("needle");
    assert_eq!(
        ids(&s, &q, 10).await,
        order(&["1000000160", "1000000150", "5", "3"])
    );
    q.sort = SearchSort::Oldest;
    assert_eq!(
        ids(&s, &q, 10).await,
        order(&["3", "5", "1000000150", "1000000160"])
    );
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_cut_token_and_unindexed_walk_returns_a_hole_free_prefix_in_both_orders() {
    let name = unique_name("idx-merge-cut");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    s.apply(&ws(), chatter("busy", 1_000_000_000, 100))
        .await
        .unwrap();
    // Thirty needles before the window: all unindexed.
    s.apply(&ws(), msgs("c", 1, 30, "needle")).await.unwrap();
    assert_eq!(count(&s, "unindexed").await, 30.0);
    s.set_search_scan_max(12);
    let order = |ts: std::ops::RangeInclusive<u32>| {
        ts.map(|t| id("c", &format!("{t}.000000")))
            .collect::<Vec<_>>()
    };
    let mut q = query("needle");
    let want: Vec<_> = (21..=30)
        .rev()
        .map(|t| id("c", &format!("{t}.000000")))
        .collect();
    assert_eq!(ids(&s, &q, 10).await, want);
    q.sort = SearchSort::Oldest;
    assert_eq!(ids(&s, &q, 10).await, order(1..=10));
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_cut_exact_search_is_never_thinner_than_the_plain_scan() {
    let name = unique_name("idx-exact-cut");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    // A common word in many indexed rows and many older unindexed ones.
    s.apply(&ws(), msgs("c", 1, 40, "common")).await.unwrap();
    s.apply(&ws(), msgs("c", 1_000_000_000, 100, "common"))
        .await
        .unwrap();
    // The plain scan, budget 30, reaches the 30 newest rows.
    s.set_search_scan_max(30);
    let got = ids(&s, &query("common"), 50).await;
    let want: Vec<_> = (1_000_000_070..1_000_000_100)
        .rev()
        .map(|t| id("c", &format!("{t}.000000")))
        .collect();
    assert_eq!(got, want);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}
