//! Clips and snippets (protocol 9.40.1, 9.40.2): metadata the client
//! supplies for audio and video files, and text files made from JSON.

use crate::db::{Connection, params};
use protocol::{Clip, File, Thumb, Video};
use serde_json::json;

use super::clock::{new_id, prefix};
use super::error::{Result, StoreError};
use super::files::{FileConfig, find, mark_gc};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};
use crate::blob::BlobPut;

/// Longest clip, milliseconds.
pub const MAX_CLIP_MS: u64 = 300_000;
const MAX_WAVEFORM: usize = 256;
const MAX_TRANSCRIPT: usize = 20_000;
/// Containers a clip may have (as sniffed).
const CONTAINERS: &[&str] = &[
    "video/mp4",
    "audio/m4a",
    "audio/x-m4a",
    "audio/mp4",
    "video/webm",
    "audio/webm",
    "audio/ogg",
    "audio/opus",
    "audio/mpeg",
    "audio/x-wav",
    "audio/wav",
    "audio/vnd.wave",
];

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// Validates the clip metadata of a new file and stores it.
pub(crate) fn register(tx: &mut Tx, ws: &str, user: &str, file: &str, c: &Clip) -> Result<()> {
    if c.duration_ms == 0 || c.duration_ms > MAX_CLIP_MS {
        return Err(bad("clip duration_ms is 1 to 300000"));
    }
    if let Some(w) = &c.waveform
        && w.len() > MAX_WAVEFORM
    {
        return Err(bad("clip waveform has at most 256 values"));
    }
    if let Some(t) = &c.transcript
        && t.chars().count() > MAX_TRANSCRIPT
    {
        return Err(bad("clip transcript is at most 20000 characters"));
    }
    if let Some(p) = &c.poster {
        let ok = find(tx.conn, p)?.is_some_and(|r| {
            r.workspace.as_deref() == Some(ws)
                && r.uploader.as_deref() == Some(user)
                && !r.deleted
                && r.kind == "image"
                && matches!(r.state.as_str(), "uploaded" | "attached")
        });
        if !ok {
            return Err(bad("clip poster must be your own uploaded image"));
        }
    }
    tx.conn.execute(
        "INSERT INTO file_clips (file, duration_ms, poster, waveform, transcript) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            file,
            c.duration_ms as i64,
            c.poster,
            c.waveform.as_ref().map(|w| json!(w).to_string()),
            c.transcript
        ],
    )?;
    Ok(())
}

/// Refuses bytes that cannot be the clip the file was declared as.
pub(crate) fn check_container(conn: &Connection, file: &str, mime: &str, kind: &str) -> Result<()> {
    let is_clip: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM file_clips WHERE file = ?1)",
        [file],
        |r| r.get(0),
    )?;
    if is_clip && (!matches!(kind, "audio" | "video") || !CONTAINERS.contains(&mime)) {
        return Err(bad(
            "a clip is mp4, m4a, webm, ogg, mp3 or wav audio or video",
        ));
    }
    Ok(())
}

/// Adds clip, snippet and video information to wire files: two statements
/// however many files there are.
pub(crate) fn decorate(conn: &Connection, cfg: &FileConfig, files: &mut [File]) -> Result<()> {
    use std::collections::HashMap;
    super::file_text::decorate(conn, cfg, files)?;
    let live: Vec<String> = files
        .iter()
        .filter(|f| !f.deleted)
        .map(|f| f.id.clone())
        .collect();
    if live.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; live.len()].join(",");
    type ClipRow = (i64, Option<String>, Option<String>, Option<String>, String);
    let mut clips: HashMap<String, ClipRow> = HashMap::new();
    let mut st = conn.prepare(&format!(
        "SELECT c.file, c.duration_ms, c.poster, c.waveform, c.transcript, COALESCE(f.workspace, '')
         FROM file_clips c JOIN files f ON f.id = c.file WHERE c.file IN ({marks})"
    ))?;
    for r in st.query_map(crate::db::params_from_iter(live.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?),
        ))
    })? {
        let (id, v) = r?;
        clips.insert(id, v);
    }
    let mut langs: HashMap<String, Option<String>> = HashMap::new();
    let mut st = conn.prepare(&format!(
        "SELECT file, language FROM file_snippets WHERE file IN ({marks})"
    ))?;
    for r in st.query_map(crate::db::params_from_iter(live.iter()), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    })? {
        let (id, l) = r?;
        langs.insert(id, l);
    }
    for f in files.iter_mut().filter(|f| !f.deleted) {
        if let Some((ms, poster, wave, transcript, ws)) = clips.remove(&f.id) {
            f.duration_ms = Some(u(ms));
            f.clip = Some(Clip {
                duration_ms: u(ms),
                poster: poster.clone(),
                waveform: wave.and_then(|w| serde_json::from_str(&w).ok()),
                transcript,
            });
            if f.kind == "video" {
                let thumb = poster.map(|p| Thumb {
                    url: format!("{}/v1/workspaces/{ws}/files/{p}/content", cfg.public_url),
                    width: 0,
                    height: 0,
                });
                f.video = Some(Video {
                    mp4: f.url.clone(),
                    mp4_low: None,
                    poster: thumb,
                });
            }
        }
        if let Some(l) = langs.remove(&f.id) {
            f.language = l;
        }
    }
    Ok(())
}

fn carriers(conn: &Connection, file: &str) -> Result<Vec<(String, u64)>> {
    let mut st = conn.prepare_cached(
        "SELECT conversation, ts FROM message_files WHERE file = ?1 ORDER BY conversation, ts",
    )?;
    Ok(st
        .query_map([file], |r| Ok((r.get(0)?, u(r.get(1)?))))?
        .collect::<std::result::Result<_, _>>()?)
}

fn touch(tx: &mut Tx, ws: &str, file: &str) -> Result<()> {
    for (conv, ts) in carriers(tx.conn, file)? {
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

fn language_of(raw: Option<&str>) -> Result<Option<String>> {
    match raw.map(str::trim).filter(|l| !l.is_empty()) {
        None => Ok(None),
        Some(l)
            if l.len() <= 32
                && l.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"+#.-_".contains(&b)
                }) =>
        {
            Ok(Some(l.to_owned()))
        }
        Some(_) => Err(bad(
            "language is up to 32 characters of a-z, 0-9, + # . - _",
        )),
    }
}

fn title_of(raw: &str) -> Result<String> {
    let t = raw.trim();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        return Err(bad("title is 1 to 200 characters"));
    }
    Ok(t.to_owned())
}

/// The preview of a text: its first 4 KB on a character boundary.
pub fn preview_of(text: &str) -> String {
    let mut n = text.len().min(4096);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    text[..n].to_owned()
}

/// Checks a snippet request before the bytes are stored.
pub fn check_snippet(title: &str, language: Option<&str>, text: &str) -> Result<()> {
    title_of(title)?;
    language_of(language)?;
    if text.trim().is_empty() {
        return Err(bad("text is empty"));
    }
    Ok(())
}

pub(super) fn refresh_search(conn: &Connection, file: &str) -> Result<()> {
    conn.execute(
        "UPDATE search_fts SET body = (SELECT replace(replace(f.name || ' ' || COALESCE(f.title, '') || ' ' ||
             COALESCE((SELECT transcript FROM file_clips WHERE file = f.id), '') || ' ' ||
             COALESCE((SELECT body FROM file_text WHERE file = f.id), ''), char(2), ' '), char(3), ' ')
           FROM files f WHERE f.id = ?1)
         WHERE rowid IN (SELECT id FROM search_docs WHERE kind = 'f' AND file = ?1)",
        [file],
    )?;
    Ok(())
}

/// The collector deleted the bytes of a snippet before it was recorded.
fn lost() -> StoreError {
    StoreError::Conflict("the snippet was lost; send it again".into())
}

impl SqliteStorage {
    /// Records a snippet whose bytes are already stored.
    pub fn create_snippet(
        &self,
        ws: &str,
        user: &str,
        title: &str,
        language: Option<&str>,
        text: &str,
        put: &BlobPut,
    ) -> Result<Committed<File>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let title = title_of(title)?;
            let lang = language_of(language)?;
            let id = new_id(prefix::FILE);
            let name = format!("{}.txt", title.chars().take(60).collect::<String>().replace(['/', '\\'], "_"));
            t.conn.execute(
                "INSERT INTO files (id, workspace, uploader, name, title, mime, size, kind, state, created,
                   sha256, blob_key, preview)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'text/plain', ?6, 'snippet', 'uploaded', ?7, ?8, ?8, ?9)",
                params![id, ws, user, name, title, i(put.size), i(t.now), put.key, preview_of(text)],
            )?;
            // In the write, as for an upload (`finish_upload`).
            if !self.files.keep(t.conn, &put.key)? {
                return Err(lost());
            }
            t.conn.execute(
                "INSERT INTO file_snippets (file, language) VALUES (?1, ?2)",
                params![id, lang],
            )?;
            super::analytics::on_file(t, ws, put.size)?;
            let cfg = super::files::config(t.conn)?;
            let row = find(t.conn, &id)?.expect("just inserted");
            let mut f = vec![super::files::wire(&cfg, &row)];
            decorate(t.conn, &cfg, &mut f)?;
            Ok(f.remove(0))
        })
    }

    /// Replaces the title, language or bytes of the author's own snippet.
    #[allow(clippy::too_many_arguments)]
    pub fn update_snippet(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        title: Option<&str>,
        language: Option<&str>,
        text: Option<&str>,
        put: Option<&BlobPut>,
    ) -> Result<Committed<File>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let row = find(t.conn, id)?
                .filter(|r| r.workspace.as_deref() == Some(ws) && !r.deleted)
                .ok_or_else(|| StoreError::NotFound("snippet".into()))?;
            let is_snippet: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_snippets WHERE file = ?1)",
                [id],
                |r| r.get(0),
            )?;
            if !is_snippet {
                return Err(StoreError::NotFound("snippet".into()));
            }
            if row.uploader.as_deref() != Some(user) {
                return Err(StoreError::Forbidden("only the author edits a snippet".into()));
            }
            if let Some(x) = title {
                let x = title_of(x)?;
                t.conn
                    .execute("UPDATE files SET title = ?2 WHERE id = ?1", params![id, x])?;
            }
            if language.is_some() {
                t.conn.execute(
                    "UPDATE file_snippets SET language = ?2 WHERE file = ?1",
                    params![id, language_of(language)?],
                )?;
            }
            if let (Some(p), Some(text)) = (put, text) {
                if text.trim().is_empty() {
                    return Err(bad("text is empty"));
                }
                t.conn.execute(
                    "UPDATE files SET sha256 = ?2, blob_key = ?2, size = ?3, preview = ?4 WHERE id = ?1",
                    params![id, p.key, i(p.size), preview_of(text)],
                )?;
                if !self.files.keep(t.conn, &p.key)? {
                    return Err(lost());
                }
                if let Some(old) = &row.sha256
                    && *old != p.key
                {
                    mark_gc(t.conn, old)?;
                }
            }
            refresh_search(t.conn, id)?;
            touch(t, ws, id)?;
            let cfg = super::files::config(t.conn)?;
            let row = find(t.conn, id)?.expect("exists");
            let mut f = vec![super::files::wire(&cfg, &row)];
            decorate(t.conn, &cfg, &mut f)?;
            Ok(f.remove(0))
        })
    }

    /// Replaces the transcript of the uploader's clip.
    pub fn set_transcript(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        transcript: &str,
    ) -> Result<Committed<File>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let row = find(t.conn, id)?
                .filter(|r| r.workspace.as_deref() == Some(ws) && !r.deleted)
                .ok_or_else(|| StoreError::NotFound("file".into()))?;
            let is_clip: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_clips WHERE file = ?1)",
                [id],
                |r| r.get(0),
            )?;
            if !is_clip {
                return Err(StoreError::NotFound("clip".into()));
            }
            if row.uploader.as_deref() != Some(user) {
                return Err(StoreError::Forbidden(
                    "only the uploader edits the transcript".into(),
                ));
            }
            if transcript.chars().count() > MAX_TRANSCRIPT {
                return Err(bad("transcript is at most 20000 characters"));
            }
            let v = (!transcript.is_empty()).then_some(transcript);
            t.conn.execute(
                "UPDATE file_clips SET transcript = ?2 WHERE file = ?1",
                params![id, v],
            )?;
            refresh_search(t.conn, id)?;
            touch(t, ws, id)?;
            let cfg = super::files::config(t.conn)?;
            let row = find(t.conn, id)?.expect("exists");
            let mut f = vec![super::files::wire(&cfg, &row)];
            decorate(t.conn, &cfg, &mut f)?;
            Ok(f.remove(0))
        })
    }
}
