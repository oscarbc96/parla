//! `file_deleted` finds its messages through the `message_files` index.

use std::sync::Arc;

use domain::test_support::{cid, msg, ts};
use domain::{FileId, FileKind, FileRef, Message, MessageId, NoExtCodec, PersistOp, ProviderExt};
use settings::WorkspaceKey;
use store::Store;
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

fn w() -> WorkspaceKey {
    WorkspaceKey::new("fake", "fd")
}

fn file(id: &str) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from("a.png"),
        title: None,
        mime: Arc::from("image/png"),
        size: 1,
        kind: FileKind::Image,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn with_files(c: &str, t: &str, ids: &[&str]) -> Message {
    let mut m = msg(c, t, "x");
    m.files = ids.iter().map(|i| file(i)).collect();
    m
}

async fn open(dir: &std::path::Path) -> SqliteStore {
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

async fn put(s: &SqliteStore, c: &str, messages: Vec<Message>) {
    s.apply(
        &w(),
        PersistOp::Messages {
            conversation: cid(c),
            messages,
        },
    )
    .await
    .unwrap();
}

fn rows(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[tokio::test]
async fn tombstones_every_holder_through_the_index() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path()).await;
    put(&s, "C1", vec![with_files("C1", "1.000001", &["F1", "F2"])]).await;
    put(
        &s,
        "C2",
        vec![
            with_files("C2", "2.000001", &["F1"]),
            with_files("C2", "3.000001", &["F3"]),
        ],
    )
    .await;
    assert_eq!(
        s.file_index_rows(&w(), "F1").await.unwrap(),
        rows(&[("C1", "1.000001"), ("C2", "2.000001")])
    );
    s.apply(&w(), PersistOp::FileDeleted(FileId(Arc::from("F1"))))
        .await
        .unwrap();
    let c1 = s.messages_before(&w(), &cid("C1"), None, 10).await.unwrap();
    let c2 = s.messages_before(&w(), &cid("C2"), None, 10).await.unwrap();
    let f = |ms: &[Message], t: &str, i: usize| {
        ms.iter().find(|m| m.id.ts == ts(t)).unwrap().files[i].tombstone
    };
    assert!(f(&c1, "1.000001", 0));
    assert!(!f(&c1, "1.000001", 1));
    assert!(f(&c2, "2.000001", 0));
    assert!(!f(&c2, "3.000001", 0));
    // The tombstoned message keeps its index row.
    assert_eq!(s.file_index_rows(&w(), "F1").await.unwrap().len(), 2);
    // An unknown file touches nothing.
    s.apply(&w(), PersistOp::FileDeleted(FileId(Arc::from("NOPE"))))
        .await
        .unwrap();
}

#[tokio::test]
async fn an_edit_that_drops_a_file_drops_its_row() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path()).await;
    put(&s, "C1", vec![with_files("C1", "1.000001", &["F1", "F2"])]).await;
    put(&s, "C1", vec![with_files("C1", "1.000001", &["F2"])]).await;
    assert!(s.file_index_rows(&w(), "F1").await.unwrap().is_empty());
    assert_eq!(s.file_index_rows(&w(), "F2").await.unwrap().len(), 1);
    put(&s, "C1", vec![with_files("C1", "1.000001", &[])]).await;
    assert!(s.file_index_rows(&w(), "F2").await.unwrap().is_empty());
}

#[tokio::test]
async fn deleting_a_message_drops_its_rows() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path()).await;
    put(
        &s,
        "C1",
        vec![
            with_files("C1", "1.000001", &["F1"]),
            with_files("C1", "2.000001", &["F1"]),
        ],
    )
    .await;
    s.apply(
        &w(),
        PersistOp::DeleteMessage(MessageId {
            conversation: cid("C1"),
            ts: ts("1.000001"),
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        s.file_index_rows(&w(), "F1").await.unwrap(),
        rows(&[("C1", "2.000001")])
    );
}

#[tokio::test]
async fn lookup_is_a_primary_key_search() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path()).await;
    let plan = s.explain_file_holders(&w()).await.unwrap().join(" | ");
    s.shutdown();
    assert!(plan.contains("SEARCH f USING PRIMARY KEY"), "plan: {plan}");
    assert!(!plan.contains("SCAN m"), "scan: {plan}");
    assert!(!plan.contains("SCAN messages"), "scan: {plan}");
}

/// Timing of one `file_deleted` for a file nobody holds, 50k messages with
/// files: `cargo nextest run -p store_sqlite --run-ignored only --no-capture`.
#[tokio::test]
#[ignore = "perf: prints a timing; run by `mise run test:perf`"]
async fn bench_unknown_file_deleted() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path()).await;
    for c in 0..50 {
        let ms = (0..1000)
            .map(|i| {
                with_files(
                    &format!("C{c}"),
                    &format!("{}.000001", i + 1),
                    &[&format!("F{c}_{i}")],
                )
            })
            .collect();
        put(&s, &format!("C{c}"), ms).await;
    }
    let t = std::time::Instant::now();
    s.apply(&w(), PersistOp::FileDeleted(FileId(Arc::from("NOPE"))))
        .await
        .unwrap();
    println!("file_deleted unknown: {:?}", t.elapsed());
}
