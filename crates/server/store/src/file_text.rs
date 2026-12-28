//! Text read out of files for search, and the preview image a client attaches
//! to its own file (protocol 9.2.2, 9.3.2).
//!
//! The text is found by the `file_text` job (see `extract::job`), which runs
//! outside any transaction and hands the result to [`record`](SqliteStorage::file_text_record).
//! The text joins the file's search body, so the triggers of the search index
//! and the refresh in `clips` keep it in step with attaching and deleting.
//! With the workspace switch `file_content_search` off the rows are deleted.

use crate::db::{Connection, OptionalExtension, params, params_from_iter};
use protocol::{File, Thumb};
use serde_json::json;

use super::error::{Result, StoreError};
use super::files::{self, FileConfig, FileRow};
use super::ops::{Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};
use crate::extract::{MAX_INPUT_BYTES, is_candidate};

/// The job kind (class `text`).
pub const KIND: &str = "file_text";
/// Starts of the reading of one file that may end without a result before
/// the file is marked not indexable (one try and one retry).
pub const MAX_READ_STARTS: i64 = 2;
/// Files one backfill batch queues.
pub const BACKFILL_BATCH: usize = 100;

/// SQL for the files whose type may hold text (the SQL twin of
/// [`is_candidate`]).
const CANDIDATE_SQL: &str = "(f.kind = 'snippet'
     OR f.mime LIKE 'text/%'
     OR f.mime IN ('application/json', 'application/x-ndjson', 'application/pdf',
                   'application/zip', 'application/octet-stream')
     OR f.mime LIKE 'application/vnd.openxmlformats-officedocument.%'
     OR f.mime LIKE 'application/vnd.oasis.opendocument.%')";

/// Whether the workspace reads text out of files (default on).
pub(crate) fn enabled(conn: &Connection, ws: &str) -> Result<bool> {
    Ok(
        super::admin::settings_value(conn, ws)?["file_content_search"]
            .as_bool()
            .unwrap_or(true),
    )
}

/// A stored file the job may read.
#[derive(Clone, Debug)]
pub struct TextTarget {
    pub file: String,
    pub name: String,
    pub mime: String,
    pub kind: String,
    pub size: u64,
    pub sha256: String,
}

/// What the job found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextOutcome {
    Indexed {
        text: String,
        excerpt: Option<String>,
        pages: Option<u32>,
    },
    NotIndexable,
}

/// What the job does when it starts on a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStart {
    /// Read it; a `reading` marker is committed.
    Read,
    /// Two earlier starts never finished (the reader took the process down):
    /// the file is now marked not indexable and is not read.
    GiveUp,
    /// The file is gone or its workspace does not read files now: nothing is
    /// marked and nothing is read.
    Off,
}

/// A stored preview image.
#[derive(Clone, Debug)]
pub struct PreviewRow {
    pub key: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
}

/// What the check before a preview upload found out.
#[derive(Clone, Debug)]
pub struct PreviewTarget {
    /// The file's coarse kind (images have thumbnails and take no preview).
    pub kind: String,
}

fn live_target(conn: &Connection, file: &str) -> Result<Option<TextTarget>> {
    let Some(r) = files::find(conn, file)? else {
        return Ok(None);
    };
    let (Some(ws), Some(sha)) = (r.workspace.clone(), r.sha256.clone()) else {
        return Ok(None);
    };
    // The bytes are stored once `sha256` is set, even before `complete`.
    if r.deleted || !enabled(conn, &ws)? {
        return Ok(None);
    }
    Ok(Some(TextTarget {
        file: r.id,
        name: r.name,
        mime: r.mime,
        kind: r.kind,
        size: r.size,
        sha256: sha,
    }))
}

fn job_payload(file: &str, backfill: bool) -> serde_json::Value {
    json!({ "id": file, "b": backfill })
}

fn dedupe(file: &str) -> String {
    format!("file_text:{file}")
}

impl SqliteStorage {
    /// The file the job should read, or `None` when there is nothing to do
    /// (deleted, not stored, the workspace turned content search off).
    pub fn file_text_target(&self, file: &str) -> Result<Option<TextTarget>> {
        self.read(|c| live_target(c, file))
    }

    /// The state and the number of starts of a file's `file_text` row (tests).
    #[doc(hidden)]
    pub fn file_text_state(&self, file: &str) -> Result<Option<(String, u32)>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT state, tries FROM file_text WHERE file = ?1",
                [file],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        u32::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                    ))
                },
            )
            .optional()?)
        })
    }

    /// Whether the SQL twin of `is_candidate` accepts a file of this type
    /// and kind (tests: the two must agree).
    #[doc(hidden)]
    pub fn file_text_candidate_sql(&self, mime: &str, kind: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM (SELECT ?1 AS mime, ?2 AS kind) f WHERE {CANDIDATE_SQL})"
                ),
                params![mime, kind],
                |r| r.get(0),
            )?)
        })
    }

    /// How many search documents index a file (tests).
    #[doc(hidden)]
    pub fn search_docs_of_file(&self, file: &str) -> Result<usize> {
        self.read(|c| {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM search_docs WHERE file = ?1",
                [file],
                |r| r.get(0),
            )?;
            Ok(usize::try_from(n).unwrap_or(0))
        })
    }

    /// The file whose reading is marked started (tests).
    #[doc(hidden)]
    pub fn file_text_any_reading(&self) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT file FROM file_text WHERE state = 'reading' LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Queues the extraction of a file just stored, when its type may hold
    /// text and its workspace reads files. Idempotent. True when queued.
    pub fn file_text_queue(&self, file: &str, now: u64) -> Result<Committed<bool>> {
        self.write(|t| {
            let Some(tg) = live_target(t.conn, file)? else {
                return Ok(false);
            };
            if !is_candidate(&tg.mime, &tg.kind) || tg.size > MAX_INPUT_BYTES {
                return Ok(false);
            }
            let done: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_text WHERE file = ?1)",
                [file],
                |r| r.get(0),
            )?;
            if done {
                return Ok(false);
            }
            super::jobs::enqueue(
                t.conn,
                KIND,
                now,
                &job_payload(file, false),
                Some(&dedupe(file)),
            )?;
            t.arm_job();
            Ok(true)
        })
    }

    /// Queues up to `limit` attached files nobody has read yet (uploaded
    /// before the feature, imported, or left over when the workspace switched
    /// content search on). Returns how many were queued.
    pub fn file_text_backfill(&self, now: u64, limit: usize) -> Result<Committed<usize>> {
        self.write(|t| {
            let spaces: Vec<(String, String)> = {
                let mut st = t.conn.prepare("SELECT id, settings_json FROM workspaces WHERE deleted_at IS NULL")?;
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            let mut n = 0usize;
            for (ws, json) in spaces {
                if n >= limit {
                    break;
                }
                let on = serde_json::from_str::<serde_json::Value>(&json)
                    .ok()
                    .and_then(|v| v["file_content_search"].as_bool())
                    .unwrap_or(true);
                if !on {
                    continue;
                }
                let ids: Vec<String> = {
                    let mut st = t.conn.prepare(&format!(
                        "SELECT f.id FROM files f
                         WHERE f.workspace = ?1 AND f.deleted = 0 AND f.state = 'attached'
                           AND f.sha256 IS NOT NULL AND f.size <= ?2 AND {CANDIDATE_SQL}
                           AND NOT EXISTS (SELECT 1 FROM file_text x WHERE x.file = f.id)
                           AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.dedupe_key = 'file_text:' || f.id)
                         ORDER BY f.created LIMIT ?3"
                    ))?;
                    st.query_map(params![ws, i(MAX_INPUT_BYTES), (limit - n) as i64], |r| {
                        r.get(0)
                    })?
                    .collect::<std::result::Result<_, _>>()?
                };
                for id in &ids {
                    super::jobs::enqueue(
                        t.conn,
                        KIND,
                        now,
                        &job_payload(id, true),
                        Some(&dedupe(id)),
                    )?;
                }
                n += ids.len();
            }
            if n > 0 {
                t.arm_job();
            }
            Ok(n)
        })
    }

    /// Marks the start of a file's reading, in a commit of its own that
    /// precedes the reading, so a file that kills the process leaves a trace:
    /// a `reading` row (which the backfill skips). Finding one left by two
    /// starts that never finished, the file becomes not indexable.
    pub fn file_text_begin(&self, file: &str) -> Result<Committed<TextStart>> {
        self.write(|t| {
            // The switch is looked at again here: it may have gone off since
            // the job found its target.
            let on = match files::find(t.conn, file)?.filter(|r| !r.deleted) {
                Some(f) => match f.workspace {
                    Some(ws) => enabled(t.conn, &ws)?,
                    None => false,
                },
                None => false,
            };
            if !on {
                return Ok(TextStart::Off);
            }
            let row: Option<(String, i64)> = t
                .conn
                .query_row(
                    "SELECT state, tries FROM file_text WHERE file = ?1",
                    [file],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match row {
                None => {
                    t.conn.execute(
                        "INSERT INTO file_text (file, state, body, excerpt, pages, indexed, tries)
                         VALUES (?1, 'reading', '', NULL, NULL, ?2, 1)",
                        params![file, i(t.now)],
                    )?;
                    Ok(TextStart::Read)
                }
                Some((state, tries)) if state == "reading" && tries >= MAX_READ_STARTS => {
                    t.conn.execute(
                        "UPDATE file_text SET state = 'none', body = '', excerpt = NULL,
                           pages = NULL, indexed = ?2 WHERE file = ?1",
                        params![file, i(t.now)],
                    )?;
                    Ok(TextStart::GiveUp)
                }
                Some((state, _)) if state == "reading" => {
                    t.conn.execute(
                        "UPDATE file_text SET tries = tries + 1, indexed = ?2 WHERE file = ?1",
                        params![file, i(t.now)],
                    )?;
                    Ok(TextStart::Read)
                }
                Some(_) => Ok(TextStart::Read),
            }
        })
    }

    /// The reading ended without a result for a reason that is not the
    /// file's (the blob store failed, the reader could not start): the marker
    /// goes, so the retry of the job is not counted against the file.
    pub fn file_text_abandon(&self, file: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "DELETE FROM file_text WHERE file = ?1 AND state = 'reading'",
                [file],
            )?;
            Ok(())
        })
        .map(|_| ())
    }

    /// Forgets every reading marker (a graceful shutdown ended the readings;
    /// the files are read again at the next start without a strike).
    pub fn file_text_clear_reading(&self) -> Result<()> {
        self.write(|t| {
            t.conn
                .execute("DELETE FROM file_text WHERE state = 'reading'", [])?;
            Ok(())
        })
        .map(|_| ())
    }

    /// Stores what the job found and puts the text into the search body. The
    /// carrying messages are told when the file object changed.
    pub fn file_text_record(&self, file: &str, out: &TextOutcome) -> Result<Committed<()>> {
        self.write(|t| {
            let Some(row) = files::find(t.conn, file)?.filter(|r| !r.deleted) else {
                return Ok(());
            };
            let Some(ws) = row.workspace.clone() else {
                return Ok(());
            };
            if !enabled(t.conn, &ws)? {
                // Off: the marker of this very reading goes too, so the file
                // is read when the switch comes back.
                t.conn.execute(
                    "DELETE FROM file_text WHERE file = ?1 AND state = 'reading'",
                    [file],
                )?;
                return Ok(());
            }
            let before: Option<(Option<String>, Option<i64>)> = t
                .conn
                .query_row(
                    "SELECT excerpt, pages FROM file_text WHERE file = ?1 AND state = 'indexed'",
                    [file],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (state, body, excerpt, pages) = match out {
                TextOutcome::Indexed {
                    text,
                    excerpt,
                    pages,
                } => (
                    "indexed",
                    text.as_str(),
                    excerpt.clone(),
                    pages.map(i64::from),
                ),
                TextOutcome::NotIndexable => ("none", "", None, None),
            };
            t.conn.execute(
                "INSERT INTO file_text (file, state, body, excerpt, pages, indexed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (file) DO UPDATE SET state = excluded.state, body = excluded.body,
                   excerpt = excluded.excerpt, pages = excluded.pages, indexed = excluded.indexed",
                params![file, state, body, excerpt, pages, i(t.now)],
            )?;
            super::clips::refresh_search(t.conn, file)?;
            let shown = (state == "indexed").then(|| (excerpt.clone(), pages));
            if before != shown {
                touch_carriers(t, &ws, file)?;
            }
            Ok(())
        })
    }

    /// Checks that `user` may attach a preview to `file`: the uploader, a
    /// completed file, not deleted. `not_found` when the file is not visible.
    pub fn file_preview_check(&self, ws: &str, user: &str, file: &str) -> Result<PreviewTarget> {
        self.read(|c| {
            let r = preview_owner(c, ws, user, file)?;
            Ok(PreviewTarget { kind: r.kind })
        })
    }

    /// Stores the preview (replacing the file's earlier one), counted in the
    /// quota. The replaced image is queued for collection.
    pub fn file_preview_set(
        &self,
        ws: &str,
        user: &str,
        file: &str,
        new: &PreviewRow,
    ) -> Result<Committed<File>> {
        self.write(|t| {
            let row = preview_owner(t.conn, ws, user, file)?;
            let cfg = files::config(t.conn)?;
            let old: Option<(String, i64)> = t
                .conn
                .query_row(
                    "SELECT blob_key, size FROM file_previews WHERE file = ?1",
                    [file],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some(quota) = cfg.quota_bytes {
                let held = files::pending_reserved(t.conn, ws, t.now)?;
                let after = held
                    .saturating_sub(old.as_ref().map_or(0, |o| u(o.1)))
                    .saturating_add(new.size);
                if after > quota {
                    return Err(StoreError::QuotaExceeded {
                        policy: "storage_quota",
                        message: "the workspace's file storage is full".into(),
                    });
                }
            }
            // In the write, as for an upload: before it, the collector could
            // still remove a blob shared with a deleted file.
            if let Some(b) = self.files.blob()
                && !matches!(b.exists(&new.key), Ok(true))
            {
                return Err(StoreError::Conflict(
                    "the preview was lost; send it again".into(),
                ));
            }
            t.conn.execute(
                "INSERT INTO file_previews (file, blob_key, mime, width, height, size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (file) DO UPDATE SET blob_key = excluded.blob_key,
                   mime = excluded.mime, width = excluded.width, height = excluded.height,
                   size = excluded.size",
                params![file, new.key, new.mime, new.width, new.height, i(new.size)],
            )?;
            // The new image is referenced now: it cannot be collected, and the
            // replaced one may be (unless it is the same bytes).
            t.conn
                .execute("DELETE FROM blob_gc WHERE key = ?1", [&new.key])?;
            if let Some((k, _)) = old
                && k != new.key
            {
                files::mark_gc(t.conn, &k)?;
            }
            touch_carriers(t, ws, file)?;
            let mut f = vec![files::wire(&cfg, &row)];
            super::clips::decorate(t.conn, &cfg, &mut f)?;
            Ok(f.remove(0))
        })
    }

    /// The preview a viewer of the file may read.
    pub fn file_preview_blob(&self, ws: &str, user: &str, file: &str) -> Result<(String, String)> {
        self.read(|c| {
            let row = files::visible(c, ws, user, file)?;
            if row.deleted {
                return Err(StoreError::Gone("file".into()));
            }
            c.query_row(
                "SELECT blob_key, mime FROM file_previews WHERE file = ?1",
                [file],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("preview".into()))
        })
    }
}

fn preview_owner(conn: &Connection, ws: &str, user: &str, file: &str) -> Result<FileRow> {
    let row = files::visible(conn, ws, user, file)?;
    if row.deleted {
        return Err(StoreError::Gone("file".into()));
    }
    if row.uploader.as_deref() != Some(user) {
        return Err(StoreError::Forbidden(
            "only the uploader can attach a preview".into(),
        ));
    }
    if row.sha256.is_none() || !matches!(row.state.as_str(), "uploaded" | "attached") {
        return Err(StoreError::Conflict("the file is not complete yet".into()));
    }
    Ok(row)
}

fn touch_carriers(tx: &mut Tx, ws: &str, file: &str) -> Result<()> {
    for (conv, ts) in files::carriers(tx.conn, file)? {
        tx.emit(
            ws,
            Some(&conv),
            Audience::Conversation,
            "message_updated",
            json!({ "conversation": conv, "ts": ts }),
        )?;
    }
    Ok(())
}

/// A file was deleted: its text and its preview go (the image is queued for
/// collection).
pub(super) fn forget_file(conn: &Connection, file: &str) -> Result<()> {
    conn.execute("DELETE FROM file_text WHERE file = ?1", [file])?;
    let key: Option<String> = conn
        .query_row(
            "SELECT blob_key FROM file_previews WHERE file = ?1",
            [file],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(k) = key {
        conn.execute("DELETE FROM file_previews WHERE file = ?1", [file])?;
        files::mark_gc(conn, &k)?;
    }
    Ok(())
}

/// Bytes of preview images of the workspace's live files (they count in the
/// quota).
pub(super) fn preview_bytes(conn: &Connection, ws: &str) -> Result<u64> {
    let v: i64 = conn.query_row(
        "SELECT COALESCE(SUM(p.size), 0) FROM file_previews p JOIN files f ON f.id = p.file
         WHERE f.workspace = ?1 AND f.deleted = 0",
        [ws],
        |r| r.get(0),
    )?;
    Ok(u(v))
}

/// Most messages told about the switch in one go.
const PURGE_EVENTS_MAX: i64 = 2_000;

/// The workspace switched content search off: the text goes from the files
/// and from the search index. Names and titles stay searchable. The messages
/// that carried a file with an excerpt or a page count are told (as for any
/// change of a file object), so clients drop what they show; past
/// [`PURGE_EVENTS_MAX`] messages the rest see it when they next load them.
pub(crate) fn purge_workspace(tx: &mut Tx, ws: &str) -> Result<()> {
    let told: Vec<(String, u64)> = {
        let mut st = tx.conn.prepare(
            "SELECT mf.conversation, mf.ts FROM message_files mf
             JOIN files f ON f.id = mf.file AND f.deleted = 0
             JOIN file_text x ON x.file = f.id AND x.state = 'indexed'
             WHERE f.workspace = ?1 AND (x.excerpt IS NOT NULL OR x.pages IS NOT NULL)
             ORDER BY mf.ts DESC, mf.conversation LIMIT ?2",
        )?;
        st.query_map(params![ws, PURGE_EVENTS_MAX], |r| {
            Ok((r.get::<_, String>(0)?, u(r.get(1)?)))
        })?
        .collect::<std::result::Result<_, _>>()?
    };
    let conn = tx.conn;
    conn.execute(
        "UPDATE search_fts SET body = (
           SELECT replace(replace(f.name || ' ' || COALESCE(f.title, '') || ' ' ||
             COALESCE((SELECT transcript FROM file_clips WHERE file = f.id), ''), char(2), ' '), char(3), ' ')
           FROM files f JOIN search_docs d ON d.file = f.id WHERE d.id = search_fts.rowid)
         WHERE rowid IN (SELECT d.id FROM search_docs d JOIN files f ON f.id = d.file
                         WHERE d.kind = 'f' AND f.workspace = ?1
                           AND EXISTS (SELECT 1 FROM file_text x WHERE x.file = f.id))",
        [ws],
    )?;
    conn.execute(
        "DELETE FROM file_text WHERE file IN (SELECT id FROM files WHERE workspace = ?1)",
        [ws],
    )?;
    for (conv, ts) in told {
        tx.emit(
            ws,
            Some(&conv),
            Audience::Conversation,
            "message_updated",
            json!({ "conversation": conv, "ts": ts }),
        )?;
    }
    Ok(())
}

/// Adds text, page count and preview to wire files: two statements however
/// many files there are.
pub(crate) fn decorate(conn: &Connection, cfg: &FileConfig, files: &mut [File]) -> Result<()> {
    use std::collections::HashMap;
    let live: Vec<String> = files
        .iter()
        .filter(|f| !f.deleted)
        .map(|f| f.id.clone())
        .collect();
    if live.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; live.len()].join(",");
    let mut texts: HashMap<String, (Option<String>, Option<i64>)> = HashMap::new();
    let mut st = conn.prepare(&format!(
        "SELECT file, excerpt, pages FROM file_text WHERE state = 'indexed' AND file IN ({marks})"
    ))?;
    for r in st.query_map(params_from_iter(live.iter()), |r| {
        Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?)))
    })? {
        let (id, v) = r?;
        texts.insert(id, v);
    }
    let mut previews: HashMap<String, (i64, i64, String)> = HashMap::new();
    let mut st = conn.prepare(&format!(
        "SELECT p.file, p.width, p.height, COALESCE(f.workspace, '')
         FROM file_previews p JOIN files f ON f.id = p.file WHERE p.file IN ({marks})"
    ))?;
    for r in st.query_map(params_from_iter(live.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            (r.get(1)?, r.get(2)?, r.get::<_, String>(3)?),
        ))
    })? {
        let (id, v) = r?;
        previews.insert(id, v);
    }
    for f in files.iter_mut().filter(|f| !f.deleted) {
        if let Some((excerpt, pages)) = texts.remove(&f.id) {
            f.excerpt = excerpt;
            f.pages = pages.map(|p| u32::try_from(p).unwrap_or(u32::MAX));
        }
        if let Some((w, h, ws)) = previews.remove(&f.id) {
            f.preview_image = Some(Thumb {
                url: format!(
                    "{}/v1/workspaces/{ws}/files/{}/preview",
                    cfg.public_url, f.id
                ),
                width: u32::try_from(w).unwrap_or(0),
                height: u32::try_from(h).unwrap_or(0),
            });
        }
    }
    Ok(())
}
