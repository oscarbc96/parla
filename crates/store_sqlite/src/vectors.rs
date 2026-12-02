//! `impl VectorIndex for SqliteStore`: the semantic index in the workspace
//! database (the `embeddings` table), so it is encrypted with the same key
//! as the messages and goes with the workspace's file.

use domain::MessageId;
use futures::future::BoxFuture;
use rusqlite::params;
use settings::WorkspaceKey;
use store::vectors::{ROW_OVERHEAD_BYTES, decode_vector, encode_vector, keep_best};
use store::{PendingText, StoreError, VectorHit, VectorIndex, VectorScope, VectorStats, cosine};

use crate::err::other as db;
use crate::store_impl::ts_text;
use crate::thread::SqliteStore;

/// The window: the newest `?1` messages with text.
const WINDOW: &str = "SELECT conversation_id, ts, ts_key, plain FROM messages \
     WHERE plain <> '' ORDER BY ts_key DESC, ts DESC LIMIT ?1";

fn cap(scope: &VectorScope) -> i64 {
    i64::try_from(scope.cap).unwrap_or(i64::MAX)
}

impl VectorIndex for SqliteStore {
    fn vectors_pending(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>> {
        let (model, cap) = (scope.model.clone(), cap(scope));
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.read(ws, move |c, _| {
            let sql = format!(
                "SELECT w.conversation_id, w.ts, w.plain FROM ({WINDOW}) w \
                 WHERE NOT EXISTS (SELECT 1 FROM embeddings e WHERE \
                 e.conversation_id = w.conversation_id AND e.ts = w.ts AND e.model = ?2) \
                 ORDER BY w.ts_key DESC, w.ts DESC LIMIT ?3"
            );
            let mut st = c.prepare_cached(&sql).map_err(db)?;
            let rows = st
                .query_map(params![cap, model, limit], |r| {
                    Ok(PendingText {
                        id: MessageId {
                            conversation: domain::ConversationId(r.get::<_, String>(0)?.into()),
                            ts: domain::MessageTs(r.get::<_, String>(1)?.into()),
                        },
                        text: r.get::<_, String>(2)?.into(),
                    })
                })
                .map_err(db)?;
            rows.collect::<Result<_, _>>().map_err(db)
        })
    }

    fn vectors_put(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        rows: Vec<(MessageId, Vec<f32>)>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let (model, cap) = (scope.model.clone(), cap(scope));
        self.write(ws, move |c, _| {
            // A model change: the old vectors cannot be compared with the new.
            c.execute("DELETE FROM embeddings WHERE model <> ?1", [&model])
                .map_err(db)?;
            {
                let mut st = c
                    .prepare_cached(
                        "INSERT OR REPLACE INTO embeddings \
                         (conversation_id, ts, ts_key, model, dim, vector) \
                         SELECT conversation_id, ts, ts_key, ?3, ?4, ?5 FROM messages \
                         WHERE conversation_id = ?1 AND ts = ?2 AND plain <> ''",
                    )
                    .map_err(db)?;
                for (id, vector) in rows {
                    st.execute(params![
                        &*id.conversation.0,
                        ts_text(&id.ts),
                        model,
                        vector.len() as i64,
                        encode_vector(&vector),
                    ])
                    .map_err(db)?;
                }
            }
            // Older than the window: dropped, so the index stays bounded.
            c.execute(
                "DELETE FROM embeddings WHERE ts_key < (SELECT ts_key FROM messages \
                 WHERE plain <> '' ORDER BY ts_key DESC, ts DESC LIMIT 1 OFFSET ?1)",
                [cap.saturating_sub(1)],
            )
            .map_err(db)?;
            Ok(())
        })
    }

    fn vectors_stats(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
    ) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        let (model, cap) = (scope.model.clone(), cap(scope));
        self.read(ws, move |c, _| {
            let total: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM (SELECT 1 FROM messages WHERE plain <> '' LIMIT ?1)",
                    [cap],
                    |r| r.get(0),
                )
                .map_err(db)?;
            let (indexed, bytes): (i64, i64) = c
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(length(vector) + length(conversation_id) \
                     + length(ts) + length(model) + ?2), 0) FROM embeddings WHERE model = ?1",
                    params![model, ROW_OVERHEAD_BYTES as i64],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(db)?;
            Ok(VectorStats {
                indexed: indexed.min(total).max(0) as usize,
                total: total.max(0) as usize,
                bytes: bytes.max(0) as u64,
            })
        })
    }

    fn vectors_nearest(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        query: Vec<f32>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<VectorHit>, StoreError>> {
        let model = scope.model.clone();
        self.read(ws, move |c, _| {
            let mut st = c
                .prepare_cached(
                    "SELECT conversation_id, ts, vector FROM embeddings \
                     WHERE model = ?1 AND dim = ?2",
                )
                .map_err(db)?;
            let mut rows = st.query(params![model, query.len() as i64]).map_err(db)?;
            let mut best = Vec::new();
            while let Some(r) = rows.next().map_err(db)? {
                let blob = r.get_ref(2).map_err(db)?.as_blob().map_err(db)?;
                let score = cosine(&query, &decode_vector(blob));
                if best.len() == limit && best.last().is_some_and(|w: &VectorHit| w.score >= score)
                {
                    continue;
                }
                let hit = VectorHit {
                    id: MessageId {
                        conversation: domain::ConversationId(
                            r.get::<_, String>(0).map_err(db)?.into(),
                        ),
                        ts: domain::MessageTs(r.get::<_, String>(1).map_err(db)?.into()),
                    },
                    score,
                };
                keep_best(&mut best, hit, limit);
            }
            Ok(best)
        })
    }

    fn vectors_clear(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        let ws = ws.clone();
        Box::pin(async move {
            self.write(&ws, |c, _| {
                c.execute("DELETE FROM embeddings", []).map_err(db)?;
                Ok(())
            })
            .await?;
            self.vacuum_db(&crate::key::DbId::Workspace(ws)).await
        })
    }
}
