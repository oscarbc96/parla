use std::sync::Arc;

use domain::NoExtCodec;
use domain::PersistOp;
use domain::test_support::{cid, conv, msg};
use settings::WorkspaceKey;
use store::{Store, StoreError};
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

const DAY_MS: i64 = 86_400_000;
const NOW: i64 = 100 * DAY_MS;

fn w() -> WorkspaceKey {
    WorkspaceKey::new("fake", "W1")
}

async fn start(dir: &std::path::Path) -> SqliteStore {
    let s = SqliteStore::start(
        SqliteConfig {
            dir: dir.to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    s.open(&w(), Arc::new(NoExtCodec)).await.unwrap();
    s
}

async fn sql(s: &SqliteStore, q: &'static str) {
    s.write(&w(), move |c, _| {
        c.execute_batch(q)
            .map_err(|e| StoreError::Other(e.to_string()))
    })
    .await
    .unwrap();
}

async fn put(s: &SqliteStore, conv: &str, ts: &str, text: &str) {
    s.apply(
        &w(),
        PersistOp::Messages {
            conversation: cid(conv),
            messages: vec![msg(conv, ts, text)],
        },
    )
    .await
    .unwrap();
}

async fn n(s: &SqliteStore, table: &'static str) -> i64 {
    s.read(&w(), move |c, _| {
        c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .map_err(|e| StoreError::Other(e.to_string()))
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn prune_respects_retention_and_recent_opens() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    sql(&s, "INSERT INTO conversations (id, kind, name, last_opened_ms) VALUES ('NEW',0,'n',95*86400000), ('OLD',0,'o',60*86400000), ('NEVER',0,'v',NULL)").await;
    for c in ["NEW", "OLD", "NEVER"] {
        put(&s, c, "1000.000001", "ancient").await; // far older than 30 days
        put(&s, c, &format!("{}.000001", 99 * 86_400), "fresh").await;
    }
    let deleted = s.prune(&w(), NOW, 30).await.unwrap();
    assert_eq!(deleted, 2); // OLD and NEVER ancient
    assert_eq!(n(&s, "messages").await, 4);
    let hits = s.search(&w(), "ancient", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(&*hits[0].id.conversation.0, "NEW");
}

/// The app opens a conversation before the bootstrap has written its
/// `conversations` row (a click, or a deep link, as soon as the window packs).
/// Its marker must survive that ordering: startup retention otherwise deletes
/// the page just fetched for it, because an old `ts` plus a missing row looks
/// like a conversation nobody ever opened.
#[tokio::test]
async fn prune_keeps_a_conversation_opened_before_it_was_stored() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    s.apply(
        &w(),
        PersistOp::Opened {
            conversation: cid("C"),
            at_ms: NOW,
        },
    )
    .await
    .unwrap();
    put(&s, "C", "1000.000001", "ancient").await;
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), 0);
    // The bootstrap's row arrives later; it does not clear the marker.
    s.apply(&w(), PersistOp::Conversations(vec![conv("C", "c")]))
        .await
        .unwrap();
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), 0);
    assert_eq!(n(&s, "messages").await, 1);
}

#[tokio::test]
async fn prune_drops_markers_past_the_recent_open_window() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    sql(
        &s,
        "INSERT INTO conversations (id, kind, name) VALUES ('C',0,'c')",
    )
    .await;
    s.apply(
        &w(),
        PersistOp::Opened {
            conversation: cid("C"),
            at_ms: NOW - 40 * DAY_MS,
        },
    )
    .await
    .unwrap();
    put(&s, "C", "1000.000001", "ancient").await;
    // The open is older than the window that keeps old messages, so the page
    // goes; its marker cannot matter again either and does not pile up.
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), 1);
    assert_eq!(n(&s, "opened").await, 0);
}

#[tokio::test]
async fn prune_keeps_outbox_and_drafts() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    sql(&s, "INSERT INTO outbox (id, conversation_id, text, created_ms) VALUES ('o1','C','t',1); INSERT INTO drafts (conversation_id, body) VALUES ('C','d')").await;
    put(&s, "C", "1000.000001", "ancient").await;
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), 1);
    assert_eq!(n(&s, "outbox").await, 1);
    assert_eq!(n(&s, "drafts").await, 1);
}

#[tokio::test]
async fn incremental_vacuum_shrinks_freelist() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    let big = "x".repeat(2000);
    for i in 0..300 {
        put(&s, "C", &format!("{}.000001", 1000 + i), &big).await;
    }
    let pages: i64 = s.pragma(&w(), "page_count").await.unwrap().parse().unwrap();
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), 300);
    let after: i64 = s.pragma(&w(), "page_count").await.unwrap().parse().unwrap();
    let free: i64 = s
        .pragma(&w(), "freelist_count")
        .await
        .unwrap()
        .parse()
        .unwrap();
    assert!(after < pages, "{after} !< {pages}");
    assert_eq!(free, 0);
}

#[tokio::test]
async fn zero_retention_days_is_clamped_to_one_day() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    put(&s, "C", &format!("{}.000001", 99 * 86_400), "fresh").await;
    put(&s, "C", "1000.000001", "ancient").await;
    assert_eq!(s.prune(&w(), NOW, 0).await.unwrap(), 1);
    assert_eq!(n(&s, "messages").await, 1);
}

/// Old rows in a conversation nobody opened lately (pruned) interleaved, in
/// time order, with old rows of one opened yesterday (kept), plus one fresh
/// row. More rows than two prune chunks.
const OLD_ROWS: i64 = 2500;
const KEPT_ROWS: i64 = 700;

async fn seed_many(s: &SqliteStore) {
    sql(
        s,
        "INSERT INTO conversations (id, kind, name, last_opened_ms) VALUES \
           ('OLD',0,'o',NULL), ('KEEP',0,'k',99*86400000); \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 2500) \
           SELECT 'OLD', printf('%d.000001', 1000+i), (1000+i)*1000000, 'oldword', 'oldword' FROM n; \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 700) \
           SELECT 'KEEP', printf('%d.000001', 1000+i*3), (1000+i*3)*1000000, 'oldword', 'oldword' FROM n;",
    )
    .await;
    put(s, "OLD", &format!("{}.000001", 99 * 86_400), "fresh").await;
}

async fn count(s: &SqliteStore, q: &'static str) -> i64 {
    s.read(&w(), move |c, _| {
        c.query_row(q, [], |r| r.get(0))
            .map_err(|e| StoreError::Other(e.to_string()))
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn prune_over_many_chunks_deletes_all_and_keeps_fts_consistent() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    seed_many(&s).await;
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), OLD_ROWS as u64);
    assert_eq!(n(&s, "messages").await, KEPT_ROWS + 1);
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM messages WHERE conversation_id = 'KEEP'"
        )
        .await,
        KEPT_ROWS
    );
    // The index follows the rows: no entry left for a deleted message.
    assert_eq!(n(&s, "messages_fts_map").await, KEPT_ROWS + 1);
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH 'oldword'"
        )
        .await,
        KEPT_ROWS
    );
    let hits = s.search(&w(), "fresh", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    // Nothing left to do on a second pass.
    assert_eq!(s.prune(&w(), NOW, 30).await.unwrap(), 0);
}

/// A write queued while the prune runs gets its turn before the prune is
/// done: the prune is several short write jobs, not one long one.
#[tokio::test]
async fn prune_lets_other_writes_in_between_chunks() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    seed_many(&s).await;
    // Queued on its first poll, which `join!` does right after the prune's.
    let probe = async {
        s.write(&w(), |c, _| {
            c.query_row(
                "SELECT count(*) FROM messages WHERE conversation_id = 'OLD' AND plain = 'oldword'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| StoreError::Other(e.to_string()))
        })
        .await
        .unwrap()
    };
    let ws = w();
    let (deleted, left_when_probed) = tokio::join!(s.prune(&ws, NOW, 30), probe);
    assert_eq!(deleted.unwrap(), OLD_ROWS as u64);
    assert!(
        left_when_probed > 0 && left_when_probed < OLD_ROWS,
        "the write ran with {left_when_probed} of {OLD_ROWS} old rows left"
    );
}

/// Each chunk is a range read of the `(ts_key, ts)` index and its deletes go
/// by primary key: no walk or sort of the whole messages table.
#[tokio::test]
async fn prune_reads_and_deletes_by_index() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    let plan = s.explain_prune(&w()).await.unwrap().join(" | ");
    assert!(
        plan.contains(
            "SEARCH messages USING COVERING INDEX messages_window \
             (conversation_id=? AND ts_key>? AND ts_key<?)"
        ),
        "plan: {plan}"
    );
    assert!(!plan.contains("messages_ts"), "global walk: {plan}");
    assert!(
        plan.contains("SEARCH messages USING PRIMARY KEY (conversation_id=? AND ts=?)"),
        "plan: {plan}"
    );
    assert!(!plan.contains("SCAN messages"), "scans: {plan}");
    assert!(!plan.contains("USE TEMP B-TREE"), "sorts: {plan}");
}

/// One vacuum job frees a bounded number of pages, and repeated jobs reclaim
/// the whole freelist, so a big purge never holds the writer for all of it.
#[tokio::test]
async fn vacuum_chunk_is_bounded_and_repeats_to_empty() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    let big = "x".repeat(2000);
    for i in 0..600 {
        put(&s, "C", &format!("{}.000001", 1000 + i), &big).await;
    }
    sql(&s, "DELETE FROM messages").await;
    let free = |s: &SqliteStore| {
        let s = s.clone();
        async move {
            s.pragma(&w(), "freelist_count")
                .await
                .unwrap()
                .parse::<i64>()
                .unwrap()
        }
    };
    let before = free(&s).await;
    assert!(before > 512, "need more than two chunks, got {before}");
    let left = s.vacuum_chunk(&w()).await.unwrap();
    assert!(before - left <= 256, "freed {} in one job", before - left);
    assert_eq!(left, free(&s).await);
    while s.vacuum_chunk(&w()).await.unwrap() > 0 {}
    assert_eq!(free(&s).await, 0);
}

/// Rows of a conversation opened lately are never deleted, so the scan must
/// not read them: every launch would otherwise walk them again and queue a
/// chunk of no-op deletes per thousand ahead of live writes.
#[tokio::test]
async fn prune_does_not_scan_recently_opened_conversations() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    sql(
        &s,
        "INSERT INTO conversations (id, kind, name, last_opened_ms) VALUES \
           ('HOT',0,'h',99*86400000), ('COLD',0,'c',NULL); \
         INSERT INTO opened (conversation_id, at_ms) VALUES ('HOT2', 99*86400000); \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 2000) \
           SELECT 'HOT', printf('%d.000001', 1000+i), (1000+i)*1000000, 'w', 'w' FROM n; \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 1000) \
           SELECT 'HOT2', printf('%d.000001', 1000+i), (1000+i)*1000000, 'w', 'w' FROM n; \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 10) \
           SELECT 'COLD', printf('%d.000001', 1000+i*7), (1000+i*7)*1000000, 'w', 'w' FROM n;",
    )
    .await;
    let (deleted, chunks, scanned, _) = s.prune_stats(&w(), NOW, 30).await.unwrap();
    assert_eq!(deleted, 10);
    assert_eq!(n(&s, "messages").await, 3000);
    assert_eq!(chunks, 1);
    assert!(scanned <= 20, "read {scanned} index entries");
}

/// A conversation opened yesterday keeps 5000 old rows. The walk must not read
/// them, and no single job may read more than a chunk: the cold conversations
/// around it are pruned over several jobs, the hot one stays whole.
#[tokio::test]
async fn prune_job_reads_stay_bounded_beside_a_hot_conversation() {
    let d = tempfile::tempdir().unwrap();
    let s = start(d.path()).await;
    sql(
        &s,
        "INSERT INTO conversations (id, kind, name, last_opened_ms) VALUES \
           ('C0',0,'a',NULL), ('C1',0,'b',NULL), ('C2',0,'c',NULL), \
           ('C3',0,'d',NULL), ('C4',0,'e',NULL), ('C5',0,'f',NULL), \
           ('C_HOT',0,'h',99*86400000); \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 5000) \
           SELECT 'C_HOT', printf('%d.000001', 1000+i), (1000+i)*1000000, 'w', 'w' FROM n; \
         INSERT INTO messages (conversation_id, ts, ts_key, text, plain) \
           WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 500), \
           c(k) AS (SELECT 0 UNION ALL SELECT k+1 FROM c WHERE k < 5) \
           SELECT 'C' || k, printf('%d.000001', 1000+i), (1000+i)*1000000, 'w', 'w' \
           FROM c, n;",
    )
    .await;
    let (deleted, chunks, scanned, widest) = s.prune_stats(&w(), NOW, 30).await.unwrap();
    assert_eq!(deleted, 3000);
    assert_eq!(n(&s, "messages").await, 5000);
    assert!(chunks >= 3, "chunks {chunks}");
    assert!(widest <= 1000, "one job read {widest} index entries");
    assert!(
        scanned < 3100,
        "read {scanned} entries; the hot rows were walked"
    );
}
