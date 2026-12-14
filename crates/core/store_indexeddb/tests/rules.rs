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
        external: false,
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

fn put_batch(conv: &str, n: std::ops::RangeInclusive<u32>, text: &str) -> PersistOp {
    PersistOp::Messages {
        conversation: ConversationId(Arc::from(conv)),
        messages: n
            .map(|n| message(conv, &format!("{n}.000000"), text))
            .collect(),
    }
}

#[wasm_bindgen_test]
async fn a_conversation_filter_searches_that_conversation_to_the_end_of_its_history() {
    let name = unique_name("rules-search-conv");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    // One old match in a quiet conversation, then more newer messages in a busy
    // one than a workspace-wide scan looks at.
    s.apply(&w, put_batch("quiet", 1..=1, "needle in the quiet one"))
        .await
        .unwrap();
    let busy = store_indexeddb::SEARCH_SCAN_MAX as u32 + 100;
    s.apply(&w, put_batch("busy", 1_000..=1_000 + busy, "chatter"))
        .await
        .unwrap();
    let q = domain::SearchQuery {
        text: "needle".into(),
        conversations: vec![ConversationId(Arc::from("quiet"))],
        ..Default::default()
    };
    let hits = s.search_filtered(&w, &q, 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(&*hits[0].message.id.conversation.0, "quiet");
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_search_cut_short_by_its_budget_returns_a_prefix_in_the_requested_order() {
    for oldest in [false, true] {
        let name = unique_name("rules-search-budget");
        let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
        let w = ws();
        // `a` is entirely newer than `b`: a walk that spends the shared budget
        // on both leaves the merged list without the rest of `a`.
        s.apply(&w, put_batch("a", 1_000..=1_029, "x"))
            .await
            .unwrap();
        s.apply(&w, put_batch("b", 1..=30, "x")).await.unwrap();
        let q = domain::SearchQuery {
            conversations: vec![
                ConversationId(Arc::from("a")),
                ConversationId(Arc::from("b")),
            ],
            sort: if oldest {
                domain::SearchSort::Oldest
            } else {
                domain::SearchSort::Newest
            },
            ..Default::default()
        };
        let ids =
            |v: &[domain::MessageHit]| v.iter().map(|h| h.message.id.clone()).collect::<Vec<_>>();
        let full = ids(&s.search_filtered(&w, &q, 100).await.unwrap());
        assert_eq!(full.len(), 60);
        s.set_search_scan_max(24);
        let cut = ids(&s.search_filtered(&w, &q, 100).await.unwrap());
        assert!(!cut.is_empty() && cut.len() < full.len(), "{}", cut.len());
        assert_eq!(cut, full[..cut.len()], "oldest: {oldest}");
        drop(s);
        IdbStore::delete_database(&name).await.unwrap();
    }
}

fn file(id: &str) -> domain::FileRef {
    domain::FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from("a.bin"),
        title: None,
        mime: Arc::from("application/octet-stream"),
        size: 1,
        kind: domain::FileKind::Other,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: domain::ProviderExt::none(),
    }
}

#[wasm_bindgen_test]
async fn a_deleted_file_is_tombstoned_in_every_message_that_carries_it() {
    let name = unique_name("rules-file-deleted");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let mut batch = put_batch("c1", 1..=700, "x");
    if let PersistOp::Messages { messages, .. } = &mut batch {
        for (i, m) in messages.iter_mut().enumerate() {
            m.files = Arc::from([file(if i == 5 { "keep" } else { "gone" })]);
        }
    }
    s.apply(&w, batch).await.unwrap();
    s.apply(
        &w,
        PersistOp::FileDeleted(domain::FileId(Arc::from("gone"))),
    )
    .await
    .unwrap();
    let got = s
        .messages_before(&w, &ConversationId(Arc::from("c1")), None, 1_000)
        .await
        .unwrap();
    assert_eq!(got.len(), 700);
    for m in &got {
        let kept = m.files[0].id.0.as_ref() == "keep";
        assert_eq!(m.files[0].tombstone, !kept, "{:?}", m.id);
    }
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_relevance_search_returns_the_best_few_of_many_matches() {
    let name = unique_name("rules-relevance");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    s.apply(&w, put_batch("c1", 1..=60, "needle among words"))
        .await
        .unwrap();
    s.apply(&w, put_batch("c2", 100..=100, "needle"))
        .await
        .unwrap();
    let q = domain::SearchQuery {
        text: "needle".into(),
        sort: domain::SearchSort::Relevant,
        ..Default::default()
    };
    let all = s.search_filtered(&w, &q, 100).await.unwrap();
    let top = s.search_filtered(&w, &q, 3).await.unwrap();
    assert_eq!(top.len(), 3);
    let ids = |v: &[domain::MessageHit]| v.iter().map(|h| h.message.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&top), ids(&all)[..3]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn latest_all_covers_more_conversations_than_it_walks_at_once() {
    let name = unique_name("rules-latest-many");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let ids: Vec<String> = (0..150).map(|n| format!("c{n}")).collect();
    s.apply(
        &w,
        PersistOp::Conversations(ids.iter().map(|i| domain_conversation(i)).collect()),
    )
    .await
    .unwrap();
    for id in &ids {
        s.apply(&w, put_batch(id, 5..=5, "x")).await.unwrap();
    }
    assert_eq!(s.latest_all(&w).await.unwrap().len(), 150);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn a_timestamp_beyond_i64_seconds_sorts_as_the_domain_orders_it() {
    let name = unique_name("rules-ts-u64");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let c = ConversationId(Arc::from("c1"));
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: c.clone(),
            messages: vec![
                message("c1", "9223372036854775808.000001", "huge"),
                message("c1", "1.000000", "small"),
            ],
        },
    )
    .await
    .unwrap();
    let got = s.messages_before(&w, &c, None, 10).await.unwrap();
    assert_eq!(&*got[0].text, "huge");
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn prune_drops_old_messages_in_every_conversation_and_keeps_the_rest() {
    let name = unique_name("prune");
    let s = IdbStore::open(&name, Arc::new(domain::NoExtCodec))
        .await
        .unwrap();
    let w = ws();
    let other = WorkspaceKey::new("fake", "w2");
    for (w, conv, ts, text) in [
        (&w, "c1", "5.000001", "old"),
        (&w, "c1", "10.000000", "edge"),
        (&w, "c1", "20.000001", "new"),
        (&w, "c2", "7.000001", "old two"),
        (&other, "c1", "5.000001", "other old"),
    ] {
        s.apply(
            w,
            PersistOp::Messages {
                conversation: ConversationId(Arc::from(conv)),
                messages: vec![message(conv, ts, text)],
            },
        )
        .await
        .unwrap();
    }
    s.prune_messages(&w, &MessageTs(Arc::from("10.000000")))
        .await
        .unwrap();
    let texts = |w: WorkspaceKey, c: &'static str| {
        let s = &s;
        async move {
            s.messages_before(&w, &ConversationId(Arc::from(c)), None, 10)
                .await
                .unwrap()
                .iter()
                .map(|m| m.text.to_string())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(texts(ws(), "c1").await, ["new", "edge"]);
    assert!(texts(ws(), "c2").await.is_empty());
    assert_eq!(texts(other, "c1").await, ["other old"]);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn external_flags_and_org_round_trip() {
    let name = unique_name("rules-external");
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    let w = ws();
    let mut shared = domain_conversation("c1");
    shared.external = true;
    s.apply(
        &w,
        PersistOp::Conversations(vec![shared, domain_conversation("c2")]),
    )
    .await
    .unwrap();
    let mut ana = domain::test_support::member("u1", "Ana");
    ana.external = true;
    ana.org = Some(Arc::from("Acme Ltd"));
    s.apply(
        &w,
        PersistOp::Members(vec![ana, domain::test_support::member("u2", "Bo")]),
    )
    .await
    .unwrap();
    let cs = s.conversations(&w).await.unwrap();
    assert!(cs.iter().find(|c| &*c.id.0 == "c1").unwrap().external);
    assert!(!cs.iter().find(|c| &*c.id.0 == "c2").unwrap().external);
    let ms = s.members(&w).await.unwrap();
    let u1 = ms.iter().find(|m| &*m.id.0 == "u1").unwrap();
    assert!(u1.external && u1.org.as_deref() == Some("Acme Ltd"));
    let u2 = ms.iter().find(|m| &*m.id.0 == "u2").unwrap();
    assert!(!u2.external && u2.org.is_none());
    IdbStore::delete_database(&name).await.unwrap();
}
