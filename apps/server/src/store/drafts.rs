//! Drafts (P 9.6): one per user, conversation and thread root,
//! private to the author, synced by `draft_changed` to the author's sockets.

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Content, Draft, Event, Micros, Page, PutDraft};
use serde_json::json;

use super::clock::new_id;
use super::content::plain_text;
use super::error::{Result, StoreError};
use super::files;
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Drafts per user and workspace.
pub const MAX_DRAFTS: i64 = 200;

/// What `PUT` came to.
#[derive(Clone, Debug, PartialEq)]
pub enum DraftOutcome {
    Saved(Draft),
    /// The revision did not match: the current draft, if any.
    Conflict(Option<Draft>),
}

const COLS: &str =
    "id, conversation, thread_root, content_json, text, files_json, revision, updated";

fn row(r: &crate::store::db::Row) -> rusqlite::Result<Draft> {
    let root: i64 = r.get(2)?;
    let content: Option<String> = r.get(3)?;
    let files: String = r.get(5)?;
    Ok(Draft {
        id: r.get(0)?,
        conversation: r.get(1)?,
        thread_root: (root != 0).then(|| u(root)),
        content: content.and_then(|j| serde_json::from_str::<Content>(&j).ok()),
        text: r.get(4)?,
        files: serde_json::from_str(&files).unwrap_or_default(),
        revision: u(r.get(6)?),
        updated: u(r.get(7)?),
    })
}

pub(crate) fn get(
    conn: &Connection,
    user: &str,
    conv: &str,
    root: Option<Micros>,
) -> Result<Option<Draft>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {COLS} FROM drafts WHERE user = ?1 AND conversation = ?2 AND thread_root = ?3"
            ),
            params![user, conv, i(root.unwrap_or(0))],
            row,
        )
        .optional()?)
}

pub(crate) fn read_one(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    root: Option<Micros>,
) -> Result<Draft> {
    ops::require_ws_member(conn, ws, user)?;
    get(conn, user, conv, root)?.ok_or_else(|| StoreError::NotFound("draft".into()))
}

fn changed(tx: &mut Tx, ws: &str, user: &str, conv: &str, root: Option<Micros>) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "draft_changed",
        json!({ "conversation": conv, "thread_root": root }),
    )
}

pub(crate) fn put(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    req: PutDraft,
) -> Result<DraftOutcome> {
    ops::require_member(tx.conn, ws, user, conv)?;
    let root = req.thread_root.filter(|r| *r != 0);
    let text_cap = tx.limits.max_text_bytes;
    if req.text.as_ref().is_some_and(|t| t.len() > text_cap) {
        return Err(StoreError::TooLarge(format!(
            "a draft holds at most {text_cap} bytes of text"
        )));
    }
    let content_json = match &req.content {
        Some(c) => {
            let j = serde_json::to_string(c)?;
            if j.len() > text_cap * 4 {
                return Err(StoreError::TooLarge(
                    "the draft content is too large".into(),
                ));
            }
            Some(j)
        }
        None => None,
    };
    let text = match (&req.text, &req.content) {
        (Some(t), _) => t.clone(),
        (None, Some(c)) => plain_text(c),
        (None, None) => String::new(),
    };
    if text.len() > text_cap {
        return Err(StoreError::TooLarge(format!(
            "a draft holds at most {text_cap} bytes of text"
        )));
    }
    let file_ids = files::validate_attach(tx, ws, user, &req.files)?;
    let current = get(tx.conn, user, conv, root)?;
    match (&current, req.revision) {
        (Some(d), Some(r)) if d.revision == r => {}
        (None, None) => {}
        _ => return Ok(DraftOutcome::Conflict(current)),
    }
    let revision = current.as_ref().map_or(1, |d| d.revision + 1);
    match &current {
        Some(d) => {
            tx.conn.execute(
                "UPDATE drafts SET content_json = ?2, text = ?3, files_json = ?4, revision = ?5, updated = ?6
                 WHERE id = ?1",
                params![d.id, content_json, text, serde_json::to_string(&file_ids)?, i(revision), i(tx.now)],
            )?;
        }
        None => {
            let n: i64 = tx.conn.query_row(
                "SELECT COUNT(*) FROM drafts WHERE user = ?1 AND workspace = ?2",
                params![user, ws],
                |r| r.get(0),
            )?;
            if n >= MAX_DRAFTS {
                return Err(StoreError::TooLarge(format!("at most {MAX_DRAFTS} drafts")));
            }
            tx.conn.execute(
                "INSERT INTO drafts (id, workspace, user, conversation, thread_root, content_json, text,
                                     files_json, revision, updated)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    new_id("dr_"), ws, user, conv, i(root.unwrap_or(0)), content_json, text,
                    serde_json::to_string(&file_ids)?, i(revision), i(tx.now)
                ],
            )?;
        }
    }
    changed(tx, ws, user, conv, root)?;
    Ok(DraftOutcome::Saved(
        get(tx.conn, user, conv, root)?.expect("just stored"),
    ))
}

pub(crate) fn delete(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    root: Option<Micros>,
) -> Result<()> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let n = tx.conn.execute(
        "DELETE FROM drafts WHERE user = ?1 AND conversation = ?2 AND thread_root = ?3",
        params![user, conv, i(root.unwrap_or(0))],
    )?;
    if n > 0 {
        changed(tx, ws, user, conv, root.filter(|r| *r != 0))?;
    }
    Ok(())
}

pub(crate) fn list(
    conn: &Connection,
    ws: &str,
    user: &str,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Page<Draft>> {
    ops::require_ws_member(conn, ws, user)?;
    let limit = limit.unwrap_or(50).clamp(1, 200) as usize;
    let (at, id) = match cursor {
        None => (i64::MAX, "\u{10ffff}".to_owned()),
        Some(c) => {
            let (a, id) = c
                .split_once('.')
                .ok_or_else(|| StoreError::InvalidRequest("bad cursor".into()))?;
            (
                a.parse()
                    .map_err(|_| StoreError::InvalidRequest("bad cursor".into()))?,
                id.to_owned(),
            )
        }
    };
    let mut st = conn.prepare_cached(&format!(
        "SELECT {COLS} FROM drafts WHERE user = ?1 AND workspace = ?2 AND (updated, id) < (?3, ?4)
         ORDER BY updated DESC, id DESC LIMIT ?5"
    ))?;
    let mut items: Vec<Draft> = st
        .query_map(params![user, ws, at, id, (limit + 1) as i64], row)?
        .collect::<std::result::Result<_, _>>()?;
    let more = items.len() > limit;
    items.truncate(limit);
    let next_cursor = if more {
        items.last().map(|d| format!("{}.{}", d.updated, d.id))
    } else {
        None
    };
    Ok(Page { items, next_cursor })
}

/// A post with `draft_id` was written: the author's draft for that target
/// goes, in the same transaction. Unknown ids and other targets are ignored.
pub(crate) fn on_post(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    roots: &[Micros],
    draft_id: &str,
) -> Result<()> {
    let found: Option<(String, i64)> = tx
        .conn
        .query_row(
            "SELECT conversation, thread_root FROM drafts WHERE id = ?1 AND user = ?2",
            params![draft_id, user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((c, root)) = found else {
        return Ok(());
    };
    let same = c == conv
        && if roots.is_empty() {
            root == 0
        } else {
            roots.contains(&u(root))
        };
    if same {
        delete(tx, ws, user, conv, (root != 0).then(|| u(root)))?;
    }
    Ok(())
}

/// A user left or was removed from `conv`: their drafts there go.
pub(crate) fn on_member_dropped(tx: &mut Tx, ws: &str, conv: &str, user: &str) -> Result<()> {
    let mut st = tx
        .conn
        .prepare_cached("SELECT thread_root FROM drafts WHERE user = ?1 AND conversation = ?2")?;
    let roots: Vec<i64> = st
        .query_map(params![user, conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for r in roots {
        delete(tx, ws, user, conv, (r != 0).then(|| u(r)))?;
    }
    Ok(())
}

/// A conversation is being deleted: every draft in it goes.
pub(crate) fn on_conversation_deleting(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    let mut st = tx
        .conn
        .prepare_cached("SELECT DISTINCT user FROM drafts WHERE conversation = ?1")?;
    let users: Vec<String> = st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for user in users {
        on_member_dropped(tx, ws, conv, &user)?;
    }
    Ok(())
}

/// The frame of `draft_changed`: the draft as it is now, or `null`.
pub(crate) fn build(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    root: Option<Micros>,
) -> Result<Option<Event>> {
    Ok(Some(Event::DraftChanged {
        conversation: conv.to_owned(),
        thread_root: root,
        draft: get(conn, viewer, conv, root)?,
    }))
}

impl SqliteStorage {
    pub fn put_draft(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        req: PutDraft,
    ) -> Result<Committed<DraftOutcome>> {
        self.write(|t| put(t, ws, user, conv, req))
    }
    pub fn get_draft(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Option<Micros>,
    ) -> Result<Draft> {
        self.read(|c| read_one(c, ws, user, conv, root))
    }
    pub fn delete_draft(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Option<Micros>,
    ) -> Result<Committed<()>> {
        self.write(|t| delete(t, ws, user, conv, root))
    }
    pub fn list_drafts(
        &self,
        ws: &str,
        user: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<Draft>> {
        self.read(|c| list(c, ws, user, cursor, limit))
    }
}
