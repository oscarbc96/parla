//! `PersistOp::DeleteConversation` clears every table keyed by the conversation
//! and leaves the others, the outbox and local schedules included.

use std::sync::Arc;

use domain::test_support::{cid, conv, msg};
use domain::{NoExtCodec, PersistOp};
use settings::WorkspaceKey;
use store::Store;
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

const TABLES: [&str; 13] = [
    "conversations",
    "messages",
    "messages_fts_map",
    "embeddings",
    "gaps",
    "drafts",
    "local_notify_prefs",
    "local_notify_extras",
    "local_starred",
    "local_previews_collapsed",
    "opened",
    "outbox",
    "local_schedules",
];

fn key(t: &str) -> &'static str {
    if t == "conversations" {
        "id"
    } else {
        "conversation_id"
    }
}

async fn counts(s: &SqliteStore, w: &WorkspaceKey, id: &str) -> Vec<(&'static str, i64)> {
    let id = id.to_string();
    s.write(w, move |c, _| {
        Ok(TABLES
            .iter()
            .map(|t| {
                let n: i64 = c
                    .query_row(
                        &format!("SELECT COUNT(*) FROM {t} WHERE {} = ?1", key(t)),
                        [&id],
                        |r| r.get(0),
                    )
                    .unwrap();
                (*t, n)
            })
            .collect())
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn delete_conversation_clears_its_rows_everywhere() {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStore::start(
        SqliteConfig {
            dir: dir.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let w = WorkspaceKey::new("fake", "w");
    s.open(&w, Arc::new(NoExtCodec)).await.unwrap();
    for c in ["C1", "C2"] {
        s.apply(&w, PersistOp::Conversations(vec![conv(c, c)]))
            .await
            .unwrap();
        s.apply(
            &w,
            PersistOp::Messages {
                conversation: cid(c),
                messages: vec![msg(c, "1.000000", "hello")],
            },
        )
        .await
        .unwrap();
        s.apply(
            &w,
            PersistOp::Opened {
                conversation: cid(c),
                at_ms: 5,
            },
        )
        .await
        .unwrap();
        s.write(&w, move |db, _| {
            for sql in [
                "INSERT INTO gaps (conversation_id, after_ts, before_ts) VALUES (?1,'1.0','2.0')",
                "INSERT INTO drafts (conversation_id, body) VALUES (?1,'d')",
                "INSERT INTO local_notify_prefs VALUES (?1,1,0)",
                "INSERT INTO local_notify_extras VALUES (?1,1,0,NULL)",
                "INSERT INTO local_starred VALUES (?1)",
                "INSERT INTO local_previews_collapsed VALUES (?1)",
                "INSERT INTO embeddings VALUES (?1,'1.000000',1,'m',1,x'00000000')",
                "INSERT INTO outbox (id, conversation_id, text, created_ms) VALUES (?1,?1,'t',1)",
                "INSERT INTO local_schedules (id, conversation_id, text, post_at, created_ms) \
                 VALUES (?1,?1,'t',1,1)",
            ] {
                db.execute(sql, [c])
                    .map_err(|e| store::StoreError::Other(e.to_string()))?;
            }
            Ok(())
        })
        .await
        .unwrap();
    }
    for (t, n) in counts(&s, &w, "C1").await {
        assert_eq!(n, 1, "{t} before");
    }

    s.apply(&w, PersistOp::DeleteConversation(cid("C1")))
        .await
        .unwrap();

    for (t, n) in counts(&s, &w, "C1").await {
        let kept = matches!(t, "outbox" | "local_schedules");
        assert_eq!(n, i64::from(kept), "{t} after");
    }
    for (t, n) in counts(&s, &w, "C2").await {
        assert_eq!(n, 1, "{t} of the other conversation");
    }
    s.shutdown();
}
