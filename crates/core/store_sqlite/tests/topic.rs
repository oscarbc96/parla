//! A conversation's topic, description and member count survive a reopen, so the header can
//! show them from the cache before the first bootstrap.

use std::sync::Arc;

use domain::test_support::conv;
use domain::{NoExtCodec, PersistOp};
use settings::WorkspaceKey;
use store::Store;
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

#[tokio::test]
async fn topic_and_member_count_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStore::start(
        SqliteConfig {
            dir: dir.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let w = WorkspaceKey::new("fake", "w1");
    s.open(&w, Arc::new(NoExtCodec)).await.unwrap();
    let mut c = conv("C1", "general");
    c.topic = Arc::from("Ship it: <https://example.com|the plan>");
    c.member_count = Some(42);
    c.purpose = Arc::from("Plans for the launch");
    s.apply(&w, PersistOp::Conversations(vec![c, conv("C2", "random")]))
        .await
        .unwrap();
    let cs = s.conversations(&w).await.unwrap();
    let c1 = cs.iter().find(|c| &*c.id.0 == "C1").unwrap();
    assert_eq!(&*c1.topic, "Ship it: <https://example.com|the plan>");
    assert_eq!(c1.member_count, Some(42));
    assert_eq!(&*c1.purpose, "Plans for the launch");
    let c2 = cs.iter().find(|c| &*c.id.0 == "C2").unwrap();
    assert!(c2.topic.is_empty() && c2.purpose.is_empty());
    assert_eq!(c2.member_count, None);
}

#[tokio::test]
async fn external_flags_and_org_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStore::start(
        SqliteConfig {
            dir: dir.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let w = WorkspaceKey::new("fake", "w1");
    s.open(&w, Arc::new(NoExtCodec)).await.unwrap();
    let mut c = conv("C1", "shared");
    c.external = true;
    let mut m = domain::test_support::member("U1", "Ana");
    m.external = true;
    m.org = Some(Arc::from("Acme Ltd"));
    s.apply(&w, PersistOp::Conversations(vec![c, conv("C2", "own")]))
        .await
        .unwrap();
    s.apply(
        &w,
        PersistOp::Members(vec![m, domain::test_support::member("U2", "Bo")]),
    )
    .await
    .unwrap();
    let cs = s.conversations(&w).await.unwrap();
    assert!(cs.iter().find(|c| &*c.id.0 == "C1").unwrap().external);
    assert!(!cs.iter().find(|c| &*c.id.0 == "C2").unwrap().external);
    let ms = s.members(&w).await.unwrap();
    let u1 = ms.iter().find(|m| &*m.id.0 == "U1").unwrap();
    assert!(u1.external);
    assert_eq!(u1.org.as_deref(), Some("Acme Ltd"));
    let u2 = ms.iter().find(|m| &*m.id.0 == "U2").unwrap();
    assert!(!u2.external && u2.org.is_none());
}
