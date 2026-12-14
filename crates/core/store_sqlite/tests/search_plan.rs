//! A filtered search without text (only dates or `has:`) reads the newest
//! messages in index order: no sort of the whole messages table per keystroke.

use std::sync::Arc;

use domain::{Has, SearchQuery};
use settings::WorkspaceKey;
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

async fn plan(q: SearchQuery) -> String {
    let dir = tempfile::tempdir().unwrap();
    let db = SqliteStore::start(
        SqliteConfig {
            dir: dir.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let ws = WorkspaceKey::new("fake", "plan");
    db.open(&ws, Arc::new(domain::NoExtCodec)).await.unwrap();
    let plan = db
        .explain_search_filtered(&ws, &q)
        .await
        .unwrap()
        .join(" | ");
    db.shutdown();
    plan
}

fn assert_ordered_by_index(plan: &str) {
    assert!(!plan.contains("USE TEMP B-TREE"), "sorts: {plan}");
    assert!(plan.contains("messages_ts"), "plan: {plan}");
}

#[tokio::test]
async fn date_only_search_is_not_sorted() {
    let q = SearchQuery {
        before: Some(jiff::civil::date(2024, 1, 2)),
        ..Default::default()
    };
    assert_ordered_by_index(&plan(q).await);
    let q = SearchQuery {
        after: Some(jiff::civil::date(2024, 1, 2)),
        ..Default::default()
    };
    assert_ordered_by_index(&plan(q).await);
}

#[tokio::test]
async fn has_only_search_is_not_sorted() {
    for has in [Has::File, Has::Reaction] {
        let q = SearchQuery {
            has: vec![has],
            ..Default::default()
        };
        assert_ordered_by_index(&plan(q).await);
    }
}

#[tokio::test]
async fn oldest_first_filter_search_is_not_sorted() {
    let q = SearchQuery {
        has: vec![Has::File],
        sort: domain::SearchSort::Oldest,
        ..Default::default()
    };
    assert_ordered_by_index(&plan(q).await);
}

#[tokio::test]
async fn negative_only_and_thread_searches_are_not_sorted() {
    let q = SearchQuery {
        text: Arc::from("-deploy"),
        ..Default::default()
    };
    assert_ordered_by_index(&plan(q).await);
    let q = SearchQuery {
        is_thread: true,
        exclude_authors: vec![domain::UserId(Arc::from("u1"))],
        ..Default::default()
    };
    assert_ordered_by_index(&plan(q).await);
}
