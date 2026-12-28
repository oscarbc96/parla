//! Files (protocol 9.2): rows, upload tokens, attach and visibility rules,
//! thumbnails bookkeeping, orphan cleanup and the garbage sweep of blobs.
//!
//! The bytes live in a [`BlobStore`]; this module keeps the rows. Every
//! mutation goes through the write path of spec 5.4, so events and rows
//! commit together. Blob deletion happens after commit, from `blob_gc`: a
//! blob is removed only when no live file row and no cached thumbnail refers
//! to it, so a crash between commit and deletion leaves a retry, never a
//! dangling row.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use crate::db::{Connection, OptionalExtension, Row, params};
use protocol::{CreateFile, File, Id, Message, MessageKind, Micros, Thumb};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::Storage;
use super::clock::{new_id, prefix};
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};
use crate::blob::media::{THUMB_WIDTHS, thumbnailable};
use crate::blob::{BlobPut, BlobStore};

/// Unattached files older than this are discarded (P 9.2).
pub const ORPHAN_AGE_US: u64 = 24 * 3600 * 1_000_000;

/// Settings the storage layer needs from the server configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileConfig {
    /// Public base URL (with its path prefix), for absolute file URLs.
    pub public_url: String,
    pub files_per_message: u32,
    pub file_bytes: u64,
    /// Bytes a workspace may hold; `None` for no quota.
    pub quota_bytes: Option<u64>,
    /// Lifetime of an upload link, seconds.
    pub upload_ttl_s: u64,
}

impl Default for FileConfig {
    fn default() -> Self {
        Self {
            public_url: String::new(),
            files_per_message: 10,
            file_bytes: 1_073_741_824,
            quota_bytes: None,
            upload_ttl_s: 900,
        }
    }
}

/// Per-storage state: the blob store and the thumbnail concurrency limit.
pub struct FilesExt {
    blobs: OnceLock<Arc<dyn BlobStore>>,
    thumb_permits: Arc<tokio::sync::Semaphore>,
}

impl Default for FilesExt {
    fn default() -> Self {
        Self {
            blobs: OnceLock::new(),
            thumb_permits: Arc::new(tokio::sync::Semaphore::new(2)),
        }
    }
}

thread_local! {
    static GC_DIRTY: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn mark_gc(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("INSERT OR IGNORE INTO blob_gc (key) VALUES (?1)", [key])?;
    GC_DIRTY.with(|d| d.set(true));
    Ok(())
}

impl FilesExt {
    pub(super) fn blob(&self) -> Option<&Arc<dyn BlobStore>> {
        self.blobs.get()
    }

    /// Called by the write path after every commit: removes blobs that lost
    /// their last reference, when this transaction queued any.
    pub(crate) fn sweep(&self, conn: &Connection) {
        if !GC_DIRTY.with(|d| d.replace(false)) {
            return;
        }
        if let Some(b) = self.blobs.get() {
            run_gc(conn, b.as_ref());
        }
    }
}

fn run_gc(conn: &Connection, blobs: &dyn BlobStore) {
    let Ok(mut st) = conn.prepare("SELECT key FROM blob_gc LIMIT 500") else {
        return;
    };
    let keys: Vec<String> = match st.query_map([], |r| r.get(0)) {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => return,
    };
    drop(st);
    for key in keys {
        let referenced = |k: &str| -> bool {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1 AND deleted = 0)
                     OR EXISTS(SELECT 1 FROM file_thumbs WHERE thumb_key = ?1)
                     OR EXISTS(SELECT 1 FROM file_previews WHERE blob_key = ?1)",
                [k],
                |r| r.get(0),
            )
            .unwrap_or(true)
        };
        if !referenced(&key) {
            let thumbs: Vec<String> = conn
                .prepare("SELECT thumb_key FROM file_thumbs WHERE sha256 = ?1")
                .and_then(|mut s| s.query_map([&key], |r| r.get(0))?.collect())
                .unwrap_or_default();
            let _ = conn.execute("DELETE FROM file_thumbs WHERE sha256 = ?1", [&key]);
            for t in thumbs {
                if !referenced(&t) && blobs.delete(&t).is_err() {
                    let _ = conn.execute("INSERT OR IGNORE INTO blob_gc (key) VALUES (?1)", [&t]);
                }
            }
            if blobs.delete(&key).is_err() {
                continue; // keep the row, retry at the next sweep
            }
        }
        let _ = conn.execute("DELETE FROM blob_gc WHERE key = ?1", [&key]);
    }
}

// ------------------------------------------------------------------ types

/// A file just created and the one-time token of its upload link.
#[derive(Clone, Debug)]
pub struct NewUpload {
    pub file: File,
    /// Plaintext token; only its hash is stored.
    pub token: String,
}

#[derive(Clone, Debug)]
pub struct UploadClaim {
    pub file: Id,
    /// The declared size: the upload must match it exactly.
    pub size: u64,
    /// The media type the client declared (the real one is sniffed).
    pub declared_mime: String,
}

/// What the server decided about the bytes of an upload.
#[derive(Clone, Debug)]
pub struct UploadMeta {
    pub mime: String,
    pub kind: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub preview: Option<String>,
}

/// What a download needs, after the visibility check.
#[derive(Clone, Debug)]
pub struct FileBlob {
    pub id: Id,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub sha256: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct ThumbRow {
    pub key: String,
    pub width: u32,
    pub height: u32,
    pub mime: String,
}

/// Per-workspace storage accounting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUsage {
    pub bytes_used: u64,
    pub file_count: u64,
    pub quota_bytes: Option<u64>,
}

/// File operations of a storage back end. Blocking, like [`Storage`].
pub trait FileStore: Send + Sync {
    fn blobs(&self) -> Result<Arc<dyn BlobStore>>;
    /// Limits how many thumbnails decode at once.
    fn thumb_permits(&self) -> Arc<tokio::sync::Semaphore>;
    fn file_config(&self) -> Result<FileConfig>;
    /// Step 1 of the upload (P 9.2). Idempotent on `idempotency_key`.
    fn create_file(&self, ws: &str, user: &str, req: CreateFile) -> Result<NewUpload>;
    /// Consumes an upload token (single use) and checks the file may take bytes.
    fn claim_upload(&self, ws: &str, file: &str, token: &str) -> Result<UploadClaim>;
    /// Records the stored bytes on the file.
    fn finish_upload(&self, ws: &str, file: &str, put: &BlobPut, meta: &UploadMeta) -> Result<()>;
    /// Step 3: the file becomes attachable. Idempotent.
    fn complete_file(&self, ws: &str, user: &str, file: &str) -> Result<File>;
    fn get_file(&self, ws: &str, user: &str, file: &str) -> Result<File>;
    /// Visibility check for a download; `gone` for a deleted file.
    fn file_blob(&self, ws: &str, user: &str, file: &str) -> Result<FileBlob>;
    fn thumb_lookup(&self, sha256: &str, width: u32) -> Result<Option<ThumbRow>>;
    fn thumb_record(&self, sha256: &str, width: u32, row: &ThumbRow) -> Result<()>;
    /// Queues a stored blob for deletion when nothing refers to it.
    fn release_blob(&self, key: &str) -> Result<()>;
    /// Sets or clears the title of a file (the uploader, or an admin); the
    /// conversations that carry it hear `message_updated` and `file_updated`.
    fn set_file_title(
        &self,
        ws: &str,
        user: &str,
        admin: bool,
        file: &str,
        title: Option<String>,
    ) -> Result<Committed<File>>;
    /// Deletes a file (the uploader, or an admin): events `message_updated`
    /// for each carrying message and `file_deleted`.
    fn delete_file(&self, ws: &str, user: &str, admin: bool, file: &str) -> Result<Committed<()>>;
    /// Deletes files never attached that are older than 24 hours at `now`,
    /// and expired upload tokens. Returns the number of files removed.
    fn cleanup_orphans(&self, now: Micros) -> Result<u64>;
    fn usage(&self, ws: &str) -> Result<FileUsage>;
}

/// The file operations of `s`, or `unsupported`.
pub fn files_of(s: &dyn Storage) -> Result<&dyn FileStore> {
    s.as_any()
        .downcast_ref::<SqliteStorage>()
        .map(|x| x as &dyn FileStore)
        .ok_or_else(|| StoreError::Internal("this storage has no file support".into()))
}

impl SqliteStorage {
    /// Gives the storage its blob store and settings. Call once at start.
    pub fn configure_files(&self, cfg: &FileConfig, blobs: Arc<dyn BlobStore>) -> Result<()> {
        let json = serde_json::to_string(cfg)?;
        self.write(|t| {
            t.conn.execute(
                "INSERT INTO file_config (id, json) VALUES (1, ?1)
                 ON CONFLICT (id) DO UPDATE SET json = excluded.json",
                [json],
            )?;
            Ok(())
        })?;
        let _ = self.files.blobs.set(blobs);
        // Finish a sweep a crash interrupted.
        self.write(|t| {
            if t.conn
                .query_row("SELECT EXISTS(SELECT 1 FROM blob_gc)", [], |r| {
                    r.get::<_, bool>(0)
                })?
            {
                GC_DIRTY.with(|d| d.set(true));
            }
            Ok(())
        })?;
        Ok(())
    }
}

// ------------------------------------------------------------ row helpers

const FILE_COLS: &str = "f.id, f.workspace, f.uploader, f.name, f.title, f.mime, f.size, f.kind, \
     f.sha256, f.width, f.height, f.duration_ms, f.state, f.created, f.deleted, f.preview";

#[derive(Clone, Debug)]
pub(super) struct FileRow {
    pub(super) id: String,
    pub(super) workspace: Option<String>,
    pub(super) uploader: Option<String>,
    pub(super) name: String,
    pub(super) title: Option<String>,
    pub(super) mime: String,
    pub(super) size: u64,
    pub(super) kind: String,
    pub(super) sha256: Option<String>,
    pub(super) width: Option<u32>,
    pub(super) height: Option<u32>,
    pub(super) duration_ms: Option<u64>,
    pub(super) state: String,
    pub(super) created: u64,
    pub(super) deleted: bool,
    pub(super) preview: Option<String>,
}

fn row_of(r: &Row, o: usize) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(o)?,
        workspace: r.get(o + 1)?,
        uploader: r.get(o + 2)?,
        name: r.get(o + 3)?,
        title: r.get(o + 4)?,
        mime: r.get(o + 5)?,
        size: u(r.get(o + 6)?),
        kind: r.get(o + 7)?,
        sha256: r.get(o + 8)?,
        width: r.get(o + 9)?,
        height: r.get(o + 10)?,
        duration_ms: r.get::<_, Option<i64>>(o + 11)?.map(u),
        state: r.get(o + 12)?,
        created: u(r.get(o + 13)?),
        deleted: r.get(o + 14)?,
        preview: r.get(o + 15)?,
    })
}

pub(super) fn config(conn: &Connection) -> Result<FileConfig> {
    let json: Option<String> = conn
        .query_row("SELECT json FROM file_config WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(match json {
        Some(j) => serde_json::from_str(&j)?,
        None => FileConfig::default(),
    })
}

/// The absolute URL of a file's content.
fn content_url(cfg: &FileConfig, ws: &str, id: &str) -> String {
    format!("{}/v1/workspaces/{ws}/files/{id}/content", cfg.public_url)
}

pub(super) fn wire(cfg: &FileConfig, r: &FileRow) -> File {
    let ws = r.workspace.clone().unwrap_or_default();
    let url = content_url(cfg, &ws, &r.id);
    if r.deleted {
        return File {
            id: r.id.clone(),
            name: String::new(),
            title: None,
            mime: String::new(),
            size: 0,
            kind: "other".into(),
            uploader: r.uploader.clone().unwrap_or_default(),
            created: r.created,
            width: None,
            height: None,
            duration_ms: None,
            url: String::new(),
            thumbs: vec![],
            preview: None,
            video: None,
            clip: None,
            language: None,
            pages: None,
            excerpt: None,
            preview_image: None,
            deleted: true,
        };
    }
    let mut thumbs = vec![];
    if let (Some(w), Some(h)) = (r.width, r.height)
        && thumbnailable(&r.mime)
        && w > 0
    {
        for tw in THUMB_WIDTHS {
            if tw < w {
                let th = (u64::from(h) * u64::from(tw) + u64::from(w) / 2) / u64::from(w);
                thumbs.push(Thumb {
                    url: format!("{url}?w={tw}"),
                    width: tw,
                    height: th.max(1) as u32,
                });
            }
        }
    }
    File {
        id: r.id.clone(),
        name: r.name.clone(),
        title: r.title.clone(),
        mime: r.mime.clone(),
        size: r.size,
        kind: r.kind.clone(),
        uploader: r.uploader.clone().unwrap_or_default(),
        created: r.created,
        width: r.width,
        height: r.height,
        duration_ms: r.duration_ms,
        url,
        thumbs,
        preview: r.preview.clone(),
        video: None,
        clip: None,
        language: None,
        pages: None,
        excerpt: None,
        preview_image: None,
        deleted: false,
    }
}

pub(super) fn find(conn: &Connection, id: &str) -> Result<Option<FileRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {FILE_COLS} FROM files f WHERE f.id = ?1"),
            [id],
            |r| row_of(r, 0),
        )
        .optional()?)
}

/// The conversations whose messages carry `file`.
pub(super) fn carriers(conn: &Connection, file: &str) -> Result<Vec<(String, u64)>> {
    let mut st = conn.prepare_cached(
        "SELECT conversation, ts FROM message_files WHERE file = ?1 ORDER BY conversation, ts",
    )?;
    Ok(st
        .query_map([file], |r| Ok((r.get(0)?, u(r.get(1)?))))?
        .collect::<std::result::Result<_, _>>()?)
}

/// A file is visible to its uploader and to whoever can read a message that
/// carries it (P 15: `404` otherwise).
pub(super) fn visible(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<FileRow> {
    ops::require_ws_member(conn, ws, user)?;
    let not_found = || StoreError::NotFound("file".into());
    let row = find(conn, id)?.ok_or_else(not_found)?;
    let home = row.workspace.as_deref() == Some(ws);
    if home && row.uploader.as_deref() == Some(user) {
        return Ok(row);
    }
    // Avatars are shown to every workspace their owner is in (the file lives
    // in one of them); custom emoji to the workspace they belong to.
    let shared: bool = conn.query_row(
        "SELECT (?3 AND EXISTS(SELECT 1 FROM emoji WHERE file = ?1 AND workspace = ?2))
             OR EXISTS(SELECT 1 FROM users u JOIN memberships m ON m.user = u.id
                       WHERE u.avatar_file = ?1 AND m.workspace = ?2)",
        params![id, ws, home],
        |r| r.get(0),
    )?;
    if shared {
        return Ok(row);
    }
    if !home {
        return Err(not_found());
    }
    let mut seen = std::collections::BTreeSet::new();
    // A webhook's avatar is shown to whoever can read its conversation.
    let hooked: Vec<String> = {
        let mut st = conn.prepare_cached(
            "SELECT conversation FROM webhooks WHERE avatar_file = ?1 AND revoked = 0",
        )?;
        st.query_map([id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for conv in hooked {
        if seen.insert(conv.clone()) && ops::require_read(conn, ws, user, &conv).is_ok() {
            return Ok(row);
        }
    }
    for (conv, _) in carriers(conn, id)? {
        if seen.insert(conv.clone()) && ops::require_read(conn, ws, user, &conv).is_ok() {
            return Ok(row);
        }
    }
    Err(not_found())
}

fn hash_hex(s: &str) -> String {
    crate::auth::tokens::hex(&Sha256::digest(s.as_bytes()))
}

/// Validates and normalises a file name: no path, no control characters.
fn clean_name(raw: &str) -> Result<String> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = base.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim().to_owned();
    if name.is_empty() || name == "." || name == ".." {
        return Err(StoreError::InvalidRequest("name is empty".into()));
    }
    if name.len() > 255 {
        return Err(StoreError::InvalidRequest("name is over 255 bytes".into()));
    }
    Ok(name)
}

pub(crate) fn release_file(conn: &Connection, id: &str) -> Result<()> {
    mark_deleted(conn, id)
}

fn mark_deleted(conn: &Connection, id: &str) -> Result<()> {
    let sha: Option<String> = conn
        .query_row("SELECT sha256 FROM files WHERE id = ?1", [id], |r| r.get(0))
        .optional()?
        .flatten();
    conn.execute(
        "UPDATE files SET deleted = 1, name = '', title = NULL, preview = NULL, sha256 = NULL, blob_key = NULL
         WHERE id = ?1",
        [id],
    )?;
    super::file_text::forget_file(conn, id)?;
    if let Some(s) = sha {
        mark_gc(conn, &s)?;
    }
    Ok(())
}

// --------------------------------------------------------- hooks for ops.rs

/// Fills `files` of the live messages of `msgs` (all in `conv`): one
/// statement for any number of messages.
pub(crate) fn fill_files(conn: &Connection, conv: &str, msgs: &mut [Message]) -> Result<()> {
    let tss: Vec<u64> = msgs
        .iter()
        .filter(|m| m.kind != MessageKind::Deleted)
        .map(|m| m.ts)
        .collect();
    let (Some(lo), Some(hi)) = (tss.iter().min(), tss.iter().max()) else {
        return Ok(());
    };
    let mut st = conn.prepare_cached(&format!(
        "SELECT mf.ts, {FILE_COLS} FROM message_files mf JOIN files f ON f.id = mf.file
         WHERE mf.conversation = ?1 AND mf.ts BETWEEN ?2 AND ?3 ORDER BY mf.ts, mf.position"
    ))?;
    let rows: Vec<(u64, FileRow)> = st
        .query_map(params![conv, i(*lo), i(*hi)], |r| {
            Ok((u(r.get(0)?), row_of(r, 1)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    if rows.is_empty() {
        return Ok(());
    }
    let cfg = config(conn)?;
    let mut by_ts: BTreeMap<u64, Vec<File>> = BTreeMap::new();
    for (ts, r) in rows {
        by_ts.entry(ts).or_default().push(wire(&cfg, &r));
    }
    let mut all: Vec<File> = by_ts.values().flatten().cloned().collect();
    super::clips::decorate(conn, &cfg, &mut all)?;
    let decorated: BTreeMap<String, File> = all.into_iter().map(|f| (f.id.clone(), f)).collect();
    for v in by_ts.values_mut() {
        for f in v.iter_mut() {
            if let Some(d) = decorated.get(&f.id).cloned() {
                *f = d;
            }
        }
    }
    for m in msgs.iter_mut() {
        if let Some(f) = by_ts.remove(&m.ts) {
            m.files = f;
        }
    }
    Ok(())
}

/// Checks the files of a post: the uploader's own, completed, not deleted, no
/// duplicates, at most `files_per_message`. Returns the ids in order.
pub(crate) fn validate_attach(tx: &Tx, ws: &str, user: &str, ids: &[Id]) -> Result<Vec<Id>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let cfg = config(tx.conn)?;
    if ids.len() > cfg.files_per_message as usize {
        return Err(StoreError::TooLarge(format!(
            "a message carries at most {} files",
            cfg.files_per_message
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if !seen.insert(id.clone()) {
            return Err(StoreError::InvalidRequest("a file is listed twice".into()));
        }
        let ok = find(tx.conn, id)?.is_some_and(|r| {
            r.workspace.as_deref() == Some(ws)
                && r.uploader.as_deref() == Some(user)
                && !r.deleted
                && matches!(r.state.as_str(), "uploaded" | "attached")
        });
        if !ok {
            return Err(StoreError::InvalidRequest(
                "files must be your own completed uploads".into(),
            ));
        }
    }
    Ok(ids.to_vec())
}

/// Links the files to the message just inserted.
pub(crate) fn attach(tx: &Tx, conv: &str, ts: u64, ids: &[Id]) -> Result<()> {
    for (pos, id) in ids.iter().enumerate() {
        tx.conn.execute(
            "INSERT INTO message_files (conversation, ts, file, position) VALUES (?1, ?2, ?3, ?4)",
            params![conv, i(ts), id, pos as i64],
        )?;
        tx.conn.execute(
            "UPDATE files SET state = 'attached' WHERE id = ?1 AND state = 'uploaded'",
            [id],
        )?;
    }
    Ok(())
}

/// A message is about to be deleted: its files go with it unless another
/// message carries them too.
pub(crate) fn on_message_deleting(tx: &mut Tx, ws: &str, conv: &str, ts: u64) -> Result<()> {
    let mut st = tx
        .conn
        .prepare_cached("SELECT file FROM message_files WHERE conversation = ?1 AND ts = ?2")?;
    let ids: Vec<String> = st
        .query_map(params![conv, i(ts)], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for id in ids {
        let elsewhere: bool = tx.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_files WHERE file = ?1
               AND NOT (conversation = ?2 AND ts = ?3))",
            params![id, conv, i(ts)],
            |r| r.get(0),
        )?;
        if !elsewhere {
            mark_deleted(tx.conn, &id)?;
            tx.emit(
                ws,
                Some(conv),
                Audience::Conversation,
                "file_deleted",
                json!({ "file": id }),
            )?;
        }
    }
    Ok(())
}

/// A conversation is about to be deleted: files only its messages carry are
/// deleted (and their blobs swept); a file shared elsewhere stays. With
/// `announce`, the conversation hears `file_deleted` for each.
pub(crate) fn on_conversation_deleting(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    announce: bool,
) -> Result<()> {
    let mut st = tx
        .conn
        .prepare_cached("SELECT DISTINCT file FROM message_files WHERE conversation = ?1")?;
    let ids: Vec<String> = st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for id in ids {
        let elsewhere: bool = tx.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_files WHERE file = ?1 AND conversation <> ?2)",
            params![id, conv],
            |r| r.get(0),
        )?;
        if !elsewhere {
            mark_deleted(tx.conn, &id)?;
            if announce {
                tx.emit(
                    ws,
                    Some(conv),
                    Audience::Conversation,
                    "file_deleted",
                    json!({ "file": id }),
                )?;
            }
        }
    }
    Ok(())
}

/// Deletes a file that outlived the workspace's file retention. The messages
/// that carry it stay and show the file as deleted; their conversations hear
/// `message_updated` and `file_deleted`, as when a person deletes the file.
pub(crate) fn expire_file(tx: &mut Tx, ws: &str, file: &str) -> Result<()> {
    let carrying = carriers(tx.conn, file)?;
    mark_deleted(tx.conn, file)?;
    let mut convs: Vec<String> = vec![];
    for (conv, ts) in &carrying {
        tx.emit(
            ws,
            Some(conv),
            Audience::Conversation,
            "message_updated",
            json!({ "conversation": conv, "ts": ts }),
        )?;
        if !convs.contains(conv) {
            convs.push(conv.clone());
        }
    }
    for conv in &convs {
        tx.emit(
            ws,
            Some(conv),
            Audience::Conversation,
            "file_deleted",
            json!({ "file": file }),
        )?;
    }
    Ok(())
}

/// Like [`on_message_deleting`] without events: for the retention purge.
/// Returns how many files went.
pub(crate) fn drop_message_files(conn: &Connection, conv: &str, ts: u64) -> Result<usize> {
    let mut st = conn.prepare_cached(
        "SELECT m.file, f.deleted FROM message_files m JOIN files f ON f.id = m.file
         WHERE m.conversation = ?1 AND m.ts = ?2",
    )?;
    let ids: Vec<(String, bool)> = st
        .query_map(params![conv, i(ts)], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    let mut n = 0;
    for (id, gone) in ids {
        let elsewhere: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_files WHERE file = ?1
               AND NOT (conversation = ?2 AND ts = ?3))",
            params![id, conv, i(ts)],
            |r| r.get(0),
        )?;
        if !elsewhere {
            mark_deleted(conn, &id)?;
            n += usize::from(!gone);
        }
    }
    Ok(n)
}

// ------------------------------------------------------------- the store

pub(super) fn pending_reserved(conn: &Connection, ws: &str, now: u64) -> Result<u64> {
    let v: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size), 0) FROM files WHERE workspace = ?1 AND deleted = 0
           AND (state IN ('uploaded', 'attached') OR (state = 'pending' AND created > ?2))",
        params![ws, i(now.saturating_sub(ORPHAN_AGE_US))],
        |r| r.get(0),
    )?;
    Ok(u(v).saturating_add(super::file_text::preview_bytes(conn, ws)?))
}

fn random_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn issue_token(tx: &Tx, file: &str, ttl_s: u64) -> Result<String> {
    let token = random_token();
    tx.conn.execute(
        "INSERT INTO upload_tokens (hash, file, expires) VALUES (?1, ?2, ?3)",
        params![hash_hex(&token), file, i(tx.now + ttl_s * 1_000_000)],
    )?;
    Ok(token)
}

impl FileStore for SqliteStorage {
    fn blobs(&self) -> Result<Arc<dyn BlobStore>> {
        self.files
            .blobs
            .get()
            .cloned()
            .ok_or_else(|| StoreError::Internal("no blob store configured".into()))
    }

    fn thumb_permits(&self) -> Arc<tokio::sync::Semaphore> {
        self.files.thumb_permits.clone()
    }

    fn file_config(&self) -> Result<FileConfig> {
        self.read(config)
    }

    fn create_file(&self, ws: &str, user: &str, req: CreateFile) -> Result<NewUpload> {
        let c = self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let cfg = config(t.conn)?;
            let name = clean_name(&req.name)?;
            if req.mime.is_empty() || req.mime.len() > 127 || !req.mime.contains('/') {
                return Err(StoreError::InvalidRequest("mime is not a media type".into()));
            }
            if req
                .idempotency_key
                .as_ref()
                .is_some_and(|k| k.is_empty() || k.len() > 128)
            {
                return Err(StoreError::InvalidRequest(
                    "idempotency_key must be 1 to 128 bytes".into(),
                ));
            }
            let hash = hash_hex(&json!({ "n": name, "m": req.mime, "s": req.size }).to_string());
            // The key is the uploader's within one workspace.
            let scoped_key = req
                .idempotency_key
                .as_ref()
                .map(|k| format!("{ws}\u{1f}{k}"));
            if let Some(key) = &scoped_key {
                let found: Option<(String, Option<String>)> = t
                    .conn
                    .query_row(
                        "SELECT id, idem_hash FROM files WHERE uploader = ?1 AND idem_key = ?2",
                        params![user, key],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((id, h)) = found {
                    if h.as_deref() != Some(hash.as_str()) {
                        return Err(StoreError::IdempotencyMismatch);
                    }
                    let row = find(t.conn, &id)?.expect("row exists");
                    if row.deleted {
                        return Err(StoreError::Gone("file".into()));
                    }
                    t.replayed = true;
                    let token = issue_token(t, &id, cfg.upload_ttl_s)?;
                    return Ok(NewUpload {
                        file: {
                            let mut f = vec![wire(&cfg, &row)];
                            super::clips::decorate(t.conn, &cfg, &mut f)?;
                            f.remove(0)
                        },
                        token,
                    });
                }
            }
            if req.size == 0 {
                return Err(StoreError::InvalidRequest("size must be at least 1".into()));
            }
            if req.size > cfg.file_bytes {
                return Err(StoreError::TooLarge(format!(
                    "files are limited to {} bytes",
                    cfg.file_bytes
                )));
            }
            if let Some(quota) = cfg.quota_bytes
                && pending_reserved(t.conn, ws, t.now)?.saturating_add(req.size) > quota
            {
                return Err(StoreError::QuotaExceeded {
                    policy: "storage_quota",
                    message: "the workspace's file storage is full".into(),
                });
            }
            let id = new_id(prefix::FILE);
            t.conn.execute(
                "INSERT INTO files (id, workspace, uploader, name, mime, size, kind, state, created, idem_key, idem_hash)
                 VALUES (?1, ?2, ?3, ?4, ?9, ?5, 'other', 'pending', ?6, ?7, ?8)",
                params![id, ws, user, name, i(req.size), i(t.now), scoped_key, hash, req.mime],
            )?;
            if let Some(clip) = &req.clip {
                super::clips::register(t, ws, user, &id, clip)?;
            }
            let token = issue_token(t, &id, cfg.upload_ttl_s)?;
            let row = find(t.conn, &id)?.expect("just inserted");
            let mut f = vec![wire(&cfg, &row)];
            super::clips::decorate(t.conn, &cfg, &mut f)?;
            Ok(NewUpload {
                file: f.remove(0),
                token,
            })
        })?;
        Ok(c.value)
    }

    fn claim_upload(&self, ws: &str, file: &str, token: &str) -> Result<UploadClaim> {
        let c = self.write(|t| {
            let hash = hash_hex(token);
            let found: Option<(String, u64)> = t
                .conn
                .query_row(
                    "SELECT file, expires FROM upload_tokens WHERE hash = ?1",
                    [&hash],
                    |r| Ok((r.get(0)?, u(r.get(1)?))),
                )
                .optional()?;
            let (tf, expires) = found.ok_or_else(|| StoreError::NotFound("upload".into()))?;
            if tf != file {
                return Err(StoreError::NotFound("upload".into()));
            }
            if expires < t.now {
                t.conn
                    .execute("DELETE FROM upload_tokens WHERE hash = ?1", [&hash])?;
                return Err(StoreError::Gone("upload link".into()));
            }
            let row = find(t.conn, file)?
                .filter(|r| r.workspace.as_deref() == Some(ws))
                .ok_or_else(|| StoreError::NotFound("upload".into()))?;
            if row.deleted {
                return Err(StoreError::Gone("file".into()));
            }
            if row.state != "pending" || row.sha256.is_some() {
                return Err(StoreError::Conflict(
                    "the bytes were already uploaded".into(),
                ));
            }
            t.conn
                .execute("DELETE FROM upload_tokens WHERE hash = ?1", [&hash])?;
            Ok(UploadClaim {
                file: row.id,
                size: row.size,
                declared_mime: row.mime,
            })
        })?;
        Ok(c.value)
    }

    fn finish_upload(&self, ws: &str, file: &str, put: &BlobPut, meta: &UploadMeta) -> Result<()> {
        self.write(|t| {
            super::clips::check_container(t.conn, file, &meta.mime, meta.kind)?;
            let n = t.conn.execute(
                "UPDATE files SET sha256 = ?3, blob_key = ?3, size = ?4, mime = ?5, kind = ?6,
                   width = ?7, height = ?8, preview = ?9
                 WHERE id = ?1 AND workspace = ?2 AND deleted = 0 AND state = 'pending' AND sha256 IS NULL",
                params![
                    file, ws, put.key, i(put.size), meta.mime, meta.kind, meta.width,
                    meta.height, meta.preview
                ],
            )?;
            if n == 0 {
                return Err(StoreError::Conflict("the file cannot take bytes".into()));
            }
            super::analytics::on_file(t, ws, put.size)?;
            // The blob may be shared with a file that was just deleted and
            // queued for collection: take it off the queue, and make sure the
            // collector did not get to it first. The check belongs in the
            // write: before it, the collector could still remove the blob.
            t.conn
                .execute("DELETE FROM blob_gc WHERE key = ?1", [&put.key])?;
            if let Some(b) = self.files.blobs.get()
                && !matches!(b.exists(&put.key), Ok(true))
            {
                return Err(StoreError::Conflict(
                    "the upload was lost; send the bytes again".into(),
                ));
            }
            Ok(())
        })?;
        Ok(())
    }

    fn complete_file(&self, ws: &str, user: &str, file: &str) -> Result<File> {
        let c = self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let cfg = config(t.conn)?;
            let row = find(t.conn, file)?
                .filter(|r| {
                    r.workspace.as_deref() == Some(ws) && r.uploader.as_deref() == Some(user)
                })
                .ok_or_else(|| StoreError::NotFound("file".into()))?;
            if row.deleted {
                return Err(StoreError::Gone("file".into()));
            }
            if row.sha256.is_none() {
                return Err(StoreError::Conflict("no bytes were uploaded".into()));
            }
            if row.state == "pending" {
                t.conn
                    .execute("UPDATE files SET state = 'uploaded' WHERE id = ?1", [file])?;
            }
            let row = find(t.conn, file)?.expect("exists");
            let mut f = vec![wire(&cfg, &row)];
            super::clips::decorate(t.conn, &cfg, &mut f)?;
            Ok(f.remove(0))
        })?;
        Ok(c.value)
    }

    fn get_file(&self, ws: &str, user: &str, file: &str) -> Result<File> {
        self.read(|c| {
            let row = visible(c, ws, user, file)?;
            let cfg = config(c)?;
            let mut f = vec![wire(&cfg, &row)];
            super::clips::decorate(c, &cfg, &mut f)?;
            Ok(f.remove(0))
        })
    }

    fn file_blob(&self, ws: &str, user: &str, file: &str) -> Result<FileBlob> {
        self.read(|c| {
            let row = visible(c, ws, user, file)?;
            if row.deleted {
                return Err(StoreError::Gone("file".into()));
            }
            match (row.state.as_str(), row.sha256) {
                ("uploaded" | "attached", Some(sha256)) => Ok(FileBlob {
                    id: row.id,
                    name: row.name,
                    mime: row.mime,
                    size: row.size,
                    sha256,
                    width: row.width,
                    height: row.height,
                }),
                _ => Err(StoreError::NotFound("file".into())),
            }
        })
    }

    fn thumb_lookup(&self, sha256: &str, width: u32) -> Result<Option<ThumbRow>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT thumb_key, out_w, out_h, mime FROM file_thumbs WHERE sha256 = ?1 AND width = ?2",
                params![sha256, width],
                |r| {
                    Ok(ThumbRow {
                        key: r.get(0)?,
                        width: r.get(1)?,
                        height: r.get(2)?,
                        mime: r.get(3)?,
                    })
                },
            )
            .optional()?)
        })
    }

    fn thumb_record(&self, sha256: &str, width: u32, row: &ThumbRow) -> Result<()> {
        self.write(|t| {
            // Only for a blob that is still referenced; otherwise the sweep
            // would never learn about the thumbnail.
            let live: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE sha256 = ?1 AND deleted = 0)",
                [sha256],
                |r| r.get(0),
            )?;
            if !live {
                mark_gc(t.conn, &row.key)?;
                return Ok(());
            }
            t.conn.execute(
                "INSERT OR REPLACE INTO file_thumbs (sha256, width, thumb_key, out_w, out_h, mime)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![sha256, width, row.key, row.width, row.height, row.mime],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    fn release_blob(&self, key: &str) -> Result<()> {
        self.write(|t| mark_gc(t.conn, key))?;
        Ok(())
    }

    fn delete_file(&self, ws: &str, user: &str, admin: bool, file: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let row = visible(t.conn, ws, user, file)?;
            if row.uploader.as_deref() != Some(user) && !admin {
                return Err(StoreError::Forbidden(
                    "only the uploader or an admin can delete a file".into(),
                ));
            }
            if row.deleted {
                return Ok(());
            }
            let carrying = carriers(t.conn, file)?;
            mark_deleted(t.conn, file)?;
            let mut convs: Vec<String> = vec![];
            for (conv, ts) in &carrying {
                t.emit(
                    ws,
                    Some(conv),
                    Audience::Conversation,
                    "message_updated",
                    json!({ "conversation": conv, "ts": ts }),
                )?;
                if !convs.contains(conv) {
                    convs.push(conv.clone());
                }
            }
            for conv in &convs {
                t.emit(
                    ws,
                    Some(conv),
                    Audience::Conversation,
                    "file_deleted",
                    json!({ "file": file }),
                )?;
            }
            if convs.is_empty() {
                let up = row.uploader.clone().unwrap_or_default();
                t.emit(
                    ws,
                    None,
                    Audience::User(up),
                    "file_deleted",
                    json!({ "file": file }),
                )?;
            }
            Ok(())
        })
    }

    fn set_file_title(
        &self,
        ws: &str,
        user: &str,
        admin: bool,
        file: &str,
        title: Option<String>,
    ) -> Result<Committed<File>> {
        self.write(|t| {
            let row = visible(t.conn, ws, user, file)?;
            if row.deleted {
                return Err(StoreError::NotFound("file".into()));
            }
            if row.uploader.as_deref() != Some(user) && !admin {
                return Err(StoreError::Forbidden(
                    "only the uploader or an admin can edit a file".into(),
                ));
            }
            let title = match title {
                Some(t) => {
                    let t = t.trim().to_owned();
                    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
                        return Err(StoreError::InvalidRequest(
                            "title is 1 to 200 characters".into(),
                        ));
                    }
                    Some(t)
                }
                None => None,
            };
            if title != row.title {
                t.conn.execute(
                    "UPDATE files SET title = ?2 WHERE id = ?1",
                    params![file, title],
                )?;
                super::clips::refresh_search(t.conn, file)?;
                let carrying = carriers(t.conn, file)?;
                let mut convs: Vec<String> = vec![];
                for (conv, ts) in &carrying {
                    t.emit(
                        ws,
                        Some(conv),
                        Audience::Conversation,
                        "message_updated",
                        json!({ "conversation": conv, "ts": ts }),
                    )?;
                    if !convs.contains(conv) {
                        convs.push(conv.clone());
                    }
                }
                for conv in &convs {
                    t.emit(
                        ws,
                        Some(conv),
                        Audience::Conversation,
                        "file_updated",
                        json!({ "file": file }),
                    )?;
                }
                if convs.is_empty() {
                    t.emit(
                        ws,
                        None,
                        Audience::User(row.uploader.clone().unwrap_or_default()),
                        "file_updated",
                        json!({ "file": file }),
                    )?;
                }
            }
            let row = visible(t.conn, ws, user, file)?;
            let cfg = config(t.conn)?;
            let mut f = vec![wire(&cfg, &row)];
            super::clips::decorate(t.conn, &cfg, &mut f)?;
            Ok(f.remove(0))
        })
    }

    fn cleanup_orphans(&self, now: Micros) -> Result<u64> {
        let c = self.write(|t| {
            let cutoff = now.saturating_sub(ORPHAN_AGE_US);
            let mut st = t.conn.prepare(
                "SELECT id, sha256 FROM files
                 WHERE state IN ('pending', 'uploaded') AND deleted = 0 AND created < ?1",
            )?;
            let orphans: Vec<(String, Option<String>)> = st
                .query_map([i(cutoff)], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?;
            drop(st);
            for (id, sha) in &orphans {
                t.conn
                    .execute("DELETE FROM upload_tokens WHERE file = ?1", [id])?;
                super::file_text::forget_file(t.conn, id)?;
                t.conn.execute("DELETE FROM files WHERE id = ?1", [id])?;
                if let Some(s) = sha {
                    mark_gc(t.conn, s)?;
                }
            }
            t.conn
                .execute("DELETE FROM upload_tokens WHERE expires < ?1", [i(now)])?;
            Ok(orphans.len() as u64)
        })?;
        Ok(c.value)
    }

    fn usage(&self, ws: &str) -> Result<FileUsage> {
        self.read(|c| {
            let (bytes, count): (i64, i64) = c.query_row(
                "SELECT COALESCE(SUM(size), 0), COUNT(*) FROM files
                 WHERE workspace = ?1 AND deleted = 0 AND state IN ('uploaded', 'attached')",
                [ws],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(FileUsage {
                bytes_used: u(bytes).saturating_add(super::file_text::preview_bytes(c, ws)?),
                file_count: u(count),
                quota_bytes: config(c)?.quota_bytes,
            })
        })
    }
}
