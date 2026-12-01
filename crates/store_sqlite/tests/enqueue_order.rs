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
