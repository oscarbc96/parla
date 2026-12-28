//! `impl VectorIndex for SqliteStore`: the semantic index in the workspace
//! database (the `embeddings` table), so it is encrypted with the same key
//! as the messages and goes with the workspace's file.

use domain::MessageId;
use futures::future::BoxFuture;
use std::sync::Arc;

use rusqlite::{OptionalExtension, params};
use settings::WorkspaceKey;
use store::vectors::{ROW_OVERHEAD_BYTES, decode_vector, encode_vector, keep_best};
use store::{
    PendingCursor, PendingText, StoreError, VectorHit, VectorIndex, VectorScope, VectorStats,
    cosine,
};

use crate::err::other as db;
use crate::store_impl::ts_text;
use crate::thread::SqliteStore;

fn cap(scope: &VectorScope) -> i64 {
    i64::try_from(scope.cap).unwrap_or(i64::MAX)
}

/// The window is the newest `cap` messages with text, `ORDER BY ts_key DESC,
/// ts DESC`. Its oldest row (the floor) is found once, when a walk starts;
/// each batch then reads only rows between the cursor and the floor, so the
/// indexed rows already passed are never probed again.
const FLOOR: &str = "SELECT ts_key, ts FROM messages WHERE plain <> '' \
     ORDER BY ts_key DESC, ts DESC LIMIT 1 OFFSET ?1";

/// The statements `vectors_put` runs on every batch (none may scan the
/// table; the purge and trim run only on a model change or an overflow).
const PUT_MODEL: &str = "SELECT model FROM embeddings_state";
const PUT_COUNT: &str = "SELECT n FROM embeddings_state";
const PUT_UPSERT: &str = "INSERT INTO embeddings \
     (conversation_id, ts, ts_key, model, dim, vector) \
     SELECT conversation_id, ts, ts_key, ?3, ?4, ?5 FROM messages \
     WHERE conversation_id = ?1 AND ts = ?2 AND plain <> '' \
     ON CONFLICT (conversation_id, ts) DO UPDATE SET \
     ts_key = excluded.ts_key, model = excluded.model, dim = excluded.dim, \
     vector = excluded.vector";

impl SqliteStore {
    /// `EXPLAIN QUERY PLAN` detail lines of the statements every
    /// `vectors_put` batch runs.
    #[cfg(feature = "test-support")]
    pub fn explain_vectors_put(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<String>, StoreError>> {
        self.read(ws, |c, _| {
            let mut out = Vec::new();
            for sql in [PUT_MODEL, PUT_COUNT, PUT_UPSERT] {
                let mut st = c
                    .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                    .map_err(db)?;
                let n = st.parameter_count();
                let args = vec![rusqlite::types::Value::Null; n];
                let rows = st
                    .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))
                    .map_err(db)?;
                for r in rows {
                    out.push(r.map_err(db)?);
                }
            }
            Ok(out)
        })
    }
}

impl VectorIndex for SqliteStore {
    fn vectors_pending_after(
        &self,
        ws: &WorkspaceKey,
        scope: &VectorScope,
        limit: usize,
        after: Option<&PendingCursor>,
    ) -> BoxFuture<'_, Result<Vec<PendingText>, StoreError>> {
        let (model, cap) = (scope.model.clone(), cap(scope));
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let after = after.cloned();
        self.read(ws, move |c, _| {
            let (below, floor) = match &after {
                Some(a) => (Some((a.key, a.ts.clone())), a.floor.clone()),
                None => {
                    let floor = c
                        .query_row(FLOOR, [cap.saturating_sub(1)], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                Arc::<str>::from(r.get::<_, String>(1)?),
                            ))
                        })
                        .optional()
                        .map_err(db)?;
                    (None, floor)
                }
            };
            let mut sql = String::from(
                "SELECT conversation_id, ts, ts_key, plain FROM messages WHERE plain <> ''",
            );
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some((k, t)) = &below {
                args.push((*k).into());
                args.push(t.to_string().into());
                sql.push_str(&format!(
                    " AND (ts_key, ts) < (?{}, ?{})",
                    args.len() - 1,
                    args.len()
                ));
            }
            if let Some((k, t)) = &floor {
                args.push((*k).into());
                args.push(t.to_string().into());
                sql.push_str(&format!(
                    " AND (ts_key, ts) >= (?{}, ?{})",
                    args.len() - 1,
                    args.len()
                ));
            }
            args.push(model.into());
            let m = args.len();
            args.push(limit.into());
            let l = args.len();
            sql.push_str(&format!(
                " AND NOT EXISTS (SELECT 1 FROM embeddings e WHERE \
                 e.conversation_id = messages.conversation_id AND e.ts = messages.ts \
                 AND e.model = ?{m}) ORDER BY ts_key DESC, ts DESC LIMIT ?{l}"
            ));
            let mut st = c.prepare_cached(&sql).map_err(db)?;
            let rows = st
                .query_map(rusqlite::params_from_iter(args), |r| {
                    let ts: String = r.get(1)?;
                    let ts: Arc<str> = ts.into();
                    Ok(PendingText {
                        id: MessageId {
                            conversation: domain::ConversationId(r.get::<_, String>(0)?.into()),
                            ts: domain::MessageTs(ts.clone()),
                        },
                        text: r.get::<_, String>(3)?.into(),
                        cursor: PendingCursor {
                            key: r.get(2)?,
                            ts,
                            floor: floor.clone(),
                        },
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
            // Checked against the stored model, not by scanning the table.
            let current: Option<String> = c.query_row(PUT_MODEL, [], |r| r.get(0)).map_err(db)?;
            if current.as_deref() != Some(model.as_str()) {
                c.execute("DELETE FROM embeddings WHERE model <> ?1", [&model])
                    .map_err(db)?;
                c.execute("UPDATE embeddings_state SET model = ?1", [&model])
                    .map_err(db)?;
            }
            {
                let mut st = c.prepare_cached(PUT_UPSERT).map_err(db)?;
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
            // Only when the index outgrew the window: finding the window's
            // edge walks `cap` rows, too much to do after every batch.
            let stored: i64 = c.query_row(PUT_COUNT, [], |r| r.get(0)).map_err(db)?;
            if stored > cap {
                c.execute(
                    "DELETE FROM embeddings WHERE ts_key < (SELECT ts_key FROM messages \
                     WHERE plain <> '' ORDER BY ts_key DESC, ts DESC LIMIT 1 OFFSET ?1)",
                    [cap.saturating_sub(1)],
                )
                .map_err(db)?;
            }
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

    fn vectors_stored(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<VectorStats, StoreError>> {
        let cap = cap(&VectorScope::new(""));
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
                     + length(ts) + length(model) + ?1), 0) FROM embeddings",
                    [ROW_OVERHEAD_BYTES as i64],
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
