//! Retention pruning and incremental vacuum.

use settings::WorkspaceKey;
use store::StoreError;

use crate::DbId;
use crate::thread::SqliteStore;

const DAY_MS: i64 = 86_400_000;
/// Conversations opened within this window are never pruned.
const RECENT_OPEN_DAYS: i64 = 30;

/// Index rows one prune job reads. A prune is a run of short write jobs, each
/// its own turn on the writer thread, so a live message waits for one chunk at
/// most and never for the whole prune.
const PRUNE_CHUNK: i64 = 1000;

/// One conversation's prune candidates, oldest first: a range read of
/// `messages_window` (`conversation_id, ts_key`, plus `ts` as the primary key
/// of the `WITHOUT ROWID` table, so the order needs no sort), resumed after
/// the last row read before (`?3`, `?4`). It touches only that conversation's
/// rows older than the cutoff `?2`, never the newer ones.
pub(crate) const PRUNE_READ_SQL: &str = "SELECT ts_key, ts FROM messages \
     WHERE conversation_id = ?1 AND ts_key < ?2 AND ts_key >= ?3 \
     AND (ts_key, ts) > (?3, ?4) ORDER BY ts_key, ts LIMIT ?5";

/// The next conversation with any message after `?1`: one index seek, so the
/// walk visits conversations, not the rows of the ones it skips.
pub(crate) const PRUNE_NEXT_SQL: &str = "SELECT conversation_id FROM messages \
     WHERE conversation_id > ?1 ORDER BY conversation_id LIMIT 1";

/// Whether a conversation was opened since `?2`; its messages are never
/// pruned, so they are not read. The delete repeats the check for an open that
/// lands between chunks.
pub(crate) const PRUNE_OPEN_SQL: &str = "SELECT \
     EXISTS (SELECT 1 FROM conversations c WHERE c.id = ?1 AND c.last_opened_ms >= ?2) \
     OR EXISTS (SELECT 1 FROM opened o WHERE o.conversation_id = ?1 AND o.at_ms >= ?2)";

/// Deletes one candidate by primary key, unless its conversation was opened
/// since `?4`. The marker lives in `opened` as well, because the open can land
/// before its `conversations` row does. The check runs in the delete's own
/// transaction, so an open stored between two chunks still keeps its messages.
pub(crate) const PRUNE_DELETE_SQL: &str = "DELETE FROM messages \
     WHERE conversation_id = ?1 AND ts = ?2 AND ts_key < ?3 \
     AND NOT EXISTS \
       (SELECT 1 FROM conversations c WHERE c.id = messages.conversation_id \
        AND c.last_opened_ms >= ?4) \
     AND NOT EXISTS \
       (SELECT 1 FROM opened o WHERE o.conversation_id = messages.conversation_id \
        AND o.at_ms >= ?4)";

/// Where the next chunk resumes: the `(conversation_id, ts_key, ts)` of the
/// last row read, or a conversation start `(id, i64::MIN, "")`. The walk goes
/// conversation by conversation, so a job reads at most [`PRUNE_CHUNK`] index
/// entries (rows and conversation seeks) however many old rows the
/// recently opened conversations keep.
type Cursor = (String, i64, String);

/// What one prune job did: rows deleted, index entries read, where to resume.
type Chunk = (u64, u64, Option<Cursor>);

/// Free pages one `incremental_vacuum` job releases. Each page costs about a
/// few microseconds, so a chunk holds the writer for a few ms at most.
pub(crate) const VACUUM_PAGES: i64 = 256;

impl SqliteStore {
    /// Frees the freelist pages a delete left (`auto_vacuum=INCREMENTAL`) in
    /// chunks of [`VACUUM_PAGES`], one write job each, so writes queued
    /// meanwhile run between two chunks instead of waiting for the whole
    /// freelist. A separate job from the delete: inside its transaction the
    /// pragma leaves pages behind. Runs until the freelist is empty, or a
    /// chunk frees nothing (a db without incremental auto-vacuum keeps its
    /// freelist; looping on it would never end).
    pub(crate) async fn vacuum_db(&self, id: &DbId) -> Result<(), StoreError> {
        let mut left = i64::MAX;
        loop {
            let now = self.vacuum_chunk_db(id).await?;
            if now == 0 || now >= left {
                return Ok(());
            }
            left = now;
        }
    }

    /// One bounded `incremental_vacuum` job; returns the pages still free.
    pub(crate) async fn vacuum_chunk_db(&self, id: &DbId) -> Result<i64, StoreError> {
        self.write_db(id, |c, _| {
            let db = crate::err::other;
            let mut st = c
                .prepare(&format!("PRAGMA incremental_vacuum({VACUUM_PAGES})"))
                .map_err(db)?;
            let mut rows = st.query([]).map_err(db)?;
            while rows.next().map_err(db)?.is_some() {}
            drop(rows);
            c.query_row("PRAGMA freelist_count", [], |r| r.get(0))
                .map_err(db)
        })
        .await
    }

    /// One bounded vacuum job on a workspace db; the pages still free.
    #[cfg(feature = "test-support")]
    pub async fn vacuum_chunk(&self, ws: &WorkspaceKey) -> Result<i64, StoreError> {
        self.vacuum_chunk_db(&DbId::Workspace(ws.clone())).await
    }

    /// Deletes messages older than `retention_days` in conversations not
    /// opened in the last 30 days (or never), then frees the pages with
    /// `PRAGMA incremental_vacuum`. Outbox and drafts are untouched. Returns
    /// the number of messages deleted. `retention_days` is clamped to at least
    /// one day, so `0` cannot delete everything older than now.
    ///
    /// The delete runs in chunks of [`PRUNE_CHUNK`] rows, one write job each,
    /// so writes queued meanwhile run between two chunks.
    pub async fn prune(
        &self,
        ws: &WorkspaceKey,
        now_ms: i64,
        retention_days: u32,
    ) -> Result<u64, StoreError> {
        Ok(self.prune_counted(ws, now_ms, retention_days).await?.0)
    }

    /// [`Self::prune`] that also reports `(deleted, chunk jobs, index entries
    /// read, most entries one job read)`.
    #[cfg(feature = "test-support")]
    pub async fn prune_stats(
        &self,
        ws: &WorkspaceKey,
        now_ms: i64,
        retention_days: u32,
    ) -> Result<(u64, u64, u64, u64), StoreError> {
        self.prune_counted(ws, now_ms, retention_days).await
    }

    async fn prune_counted(
        &self,
        ws: &WorkspaceKey,
        now_ms: i64,
        retention_days: u32,
    ) -> Result<(u64, u64, u64, u64), StoreError> {
        let db = crate::err::other;
        let cutoff_ts_key = now_ms
            .saturating_sub(i64::from(retention_days.max(1)).saturating_mul(DAY_MS))
            .saturating_mul(1000);
        let recent_open = now_ms.saturating_sub(RECENT_OPEN_DAYS * DAY_MS);
        let (mut deleted, mut chunks, mut scanned, mut widest) = (0u64, 0u64, 0u64, 0u64);
        let mut cursor: Cursor = (String::new(), i64::MIN, String::new());
        loop {
            let after = cursor;
            let (n, read, next) = self
                .write(ws, move |c, _| {
                    prune_chunk(c, cutoff_ts_key, recent_open, &after)
                })
                .await?;
            deleted += n;
            chunks += 1;
            scanned += read;
            widest = widest.max(read);
            match next {
                Some(next) => cursor = next,
                None => break,
            }
        }
        // Older than the window that can keep a message, so it cannot matter
        // again: dropping it keeps the table as small as the conversations
        // opened in the last month.
        self.write(ws, move |c, _| {
            c.execute(
                "DELETE FROM opened WHERE at_ms < ?1",
                rusqlite::params![recent_open],
            )
            .map_err(db)?;
            Ok(())
        })
        .await?;
        self.vacuum_db(&DbId::Workspace(ws.clone())).await?;
        Ok((deleted, chunks, scanned, widest))
    }

    /// `EXPLAIN QUERY PLAN` detail lines of the prune's two statements.
    #[cfg(feature = "test-support")]
    pub fn explain_prune(
        &self,
        ws: &WorkspaceKey,
    ) -> futures::future::BoxFuture<'_, Result<Vec<String>, StoreError>> {
        self.read(ws, move |c, _| {
            let other = crate::err::other;
            let mut out = Vec::new();
            for (sql, args) in [
                (PRUNE_READ_SQL, 5),
                (PRUNE_NEXT_SQL, 1),
                (PRUNE_OPEN_SQL, 2),
                (PRUNE_DELETE_SQL, 4),
            ] {
                let mut st = c
                    .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                    .map_err(other)?;
                let rows = st
                    .query_map(rusqlite::params_from_iter(0..args), |r| {
                        r.get::<_, String>(3)
                    })
                    .map_err(other)?;
                for row in rows {
                    out.push(row.map_err(other)?);
                }
            }
            Ok(out)
        })
    }
}

/// Walks conversations from `after`, reading at most [`PRUNE_CHUNK`] index
/// entries (candidate rows plus one seek per conversation visited), and deletes
/// the candidates of conversations not opened lately. Returns the number
/// deleted, the entries read and where the next chunk resumes, `None` once the
/// walk has passed the last conversation.
fn prune_chunk(
    c: &rusqlite::Connection,
    cutoff_ts_key: i64,
    recent_open: i64,
    after: &Cursor,
) -> Result<Chunk, StoreError> {
    let db = crate::err::other;
    let mut read_st = c.prepare_cached(PRUNE_READ_SQL).map_err(db)?;
    let mut next_st = c.prepare_cached(PRUNE_NEXT_SQL).map_err(db)?;
    let mut open_st = c.prepare_cached(PRUNE_OPEN_SQL).map_err(db)?;
    let mut budget = PRUNE_CHUNK;
    let mut cur = after.clone();
    let mut todo: Vec<(String, String)> = Vec::new();
    let next = loop {
        if !cur.0.is_empty() {
            let opened: bool = open_st
                .query_row(rusqlite::params![cur.0, recent_open], |r| r.get(0))
                .map_err(db)?;
            if !opened {
                let rows: Vec<(i64, String)> = read_st
                    .query_map(
                        rusqlite::params![cur.0, cutoff_ts_key, cur.1, cur.2, budget],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(db)?
                    .collect::<Result<_, _>>()
                    .map_err(db)?;
                let full = rows.len() as i64 == budget;
                budget -= rows.len() as i64;
                todo.extend(rows.iter().map(|(_, ts)| (cur.0.clone(), ts.clone())));
                if full && let Some((ts_key, ts)) = rows.into_iter().next_back() {
                    break Some((cur.0, ts_key, ts));
                }
            }
        }
        let following: Option<String> = next_st
            .query_row(rusqlite::params![cur.0], |r| r.get(0))
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })
            .map_err(db)?;
        budget -= 1;
        match following {
            None => break None,
            Some(id) => cur = (id, i64::MIN, String::new()),
        }
        if budget <= 0 {
            break Some(cur);
        }
    };
    let read = (PRUNE_CHUNK - budget).max(0) as u64;
    let mut delete = c.prepare_cached(PRUNE_DELETE_SQL).map_err(db)?;
    let mut n = 0u64;
    for (conversation, ts) in &todo {
        n += delete
            .execute(rusqlite::params![
                conversation,
                ts,
                cutoff_ts_key,
                recent_open
            ])
            .map_err(db)? as u64;
    }
    Ok((n, read, next))
}
