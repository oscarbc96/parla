//! A write is queued to the writer thread when `apply` is called, not when its
//! future is first polled, so callers that spawn the futures keep emit order.

use std::sync::Arc;

use domain::test_support::{cid, msg};
use domain::{NoExtCodec, PersistOp};
use settings::WorkspaceKey;
use store::Store;
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

#[tokio::test]
async fn apply_queues_in_call_order_even_when_awaited_in_reverse() {
    let d = tempfile::tempdir().unwrap();
    let s = SqliteStore::start(
        SqliteConfig {
            dir: d.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let w = WorkspaceKey::new("fake", "W1");
    s.open(&w, Arc::new(NoExtCodec)).await.unwrap();
    let m = msg("C1", "1.000000", "hi");
    let insert = s.apply(
        &w,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![m.clone()],
        },
    );
    let delete = s.apply(&w, PersistOp::DeleteMessage(m.id.clone()));
    // Polled in reverse: the delete future first.
    delete.await.unwrap();
    insert.await.unwrap();
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert!(got.is_empty(), "deleted message came back: {got:?}");
}

#[tokio::test]
async fn latest_all_ordered_is_queued_between_the_writes_around_it() {
    let d = tempfile::tempdir().unwrap();
    let s = SqliteStore::start(
        SqliteConfig {
            dir: d.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let w = WorkspaceKey::new("fake", "W1");
    s.open(&w, Arc::new(NoExtCodec)).await.unwrap();
    // `latest_all` lists the conversations stored, so C1 needs its row.
    s.apply(
        &w,
        PersistOp::Conversations(vec![domain::test_support::conv("C1", "general")]),
    )
    .await
    .unwrap();
    let put = |n: &str| PersistOp::Messages {
        conversation: cid("C1"),
        messages: vec![msg("C1", n, "hi")],
    };
    let first = s.apply(&w, put("1.000000"));
    let read = s.latest_all_ordered(&w);
    let later = s.apply(&w, put("2.000000"));
    // Polled in reverse: the later write first, the read last.
    later.await.unwrap();
    first.await.unwrap();
    let got = read.await.unwrap();
    assert_eq!(
        got.get(&cid("C1")),
        Some(&domain::test_support::ts("1.000000"))
    );
}
