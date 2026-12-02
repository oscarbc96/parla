//! The statements `vectors_put` runs on every indexing batch never scan the
//! embeddings table (a full window is ~625 batches of 32).

use std::sync::Arc;

use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

#[tokio::test]
async fn put_batch_does_not_scan_embeddings() {
    let dir = tempfile::tempdir().unwrap();
    let db = SqliteStore::start(
        SqliteConfig {
            dir: dir.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let ws = settings::WorkspaceKey::new("fake", "plan");
    db.open(&ws, Arc::new(domain::NoExtCodec)).await.unwrap();
    let lines = db.explain_vectors_put(&ws).await.unwrap();
    db.shutdown();
    let plan = lines.join(" | ");
    // `SCAN embeddings_state` (one row) is fine; the table itself is not.
    let scans = |l: &&String| {
        l.strip_prefix("SCAN embeddings")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    };
    assert!(lines.iter().find(scans).is_none(), "scans: {plan}");
    assert!(plan.contains("embeddings_state"), "plan: {plan}");
}
