//! Bookmark folders (protocol 9.40.8): one level of folders per conversation.

use crate::store::db::{Connection, params};
use serde_json::{Value, json};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Folders per conversation.
pub const MAX_FOLDERS: i64 = 20;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn changed(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "bookmarks_changed",
        json!({ "conversation": conv }),
    )
}

fn name_of(raw: &str) -> Result<String> {
    let n = raw.trim();
    if n.is_empty() || n.chars().count() > 60 || n.chars().any(char::is_control) {
        return Err(bad("a folder name is 1 to 60 characters"));
    }
    Ok(n.to_owned())
}

fn ids(conn: &Connection, conv: &str, skip: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT id FROM bookmark_folders WHERE conversation = ?1 AND id <> ?2 ORDER BY position, id",
    )?;
    Ok(st
        .query_map([conv, skip], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Puts `id` at `position` and renumbers densely.
fn place(conn: &Connection, conv: &str, id: &str, position: Option<i64>) -> Result<()> {
    let mut order = ids(conn, conv, id)?;
    let at = position.map_or(order.len(), |p| p.clamp(0, order.len() as i64) as usize);
    order.insert(at, id.to_owned());
    for (n, f) in order.iter().enumerate() {
        conn.execute(
            "UPDATE bookmark_folders SET position = ?2 WHERE id = ?1 AND position <> ?2",
            params![f, n as i64],
        )?;
    }
    Ok(())
}

fn json_of(conn: &Connection, conv: &str, id: &str) -> Result<Value> {
    conn.query_row(
        "SELECT id, name, position FROM bookmark_folders WHERE id = ?1 AND conversation = ?2",
        [id, conv],
        |r| Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "position": r.get::<_, i64>(2)? })),
    )
    .map_err(|_| StoreError::NotFound("bookmark folder".into()))
}

fn writable(conn: &Connection, ws: &str, user: &str, conv: &str) -> Result<()> {
    let row = ops::require_member(conn, ws, user, conv)?;
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    Ok(())
}

impl SqliteStorage {
    pub fn list_bookmark_folders(&self, ws: &str, user: &str, conv: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_read(c, ws, user, conv)?;
            let mut st = c.prepare(
                "SELECT id, name, position FROM bookmark_folders WHERE conversation = ?1 ORDER BY position, id",
            )?;
            Ok(st
                .query_map([conv], |r| {
                    Ok(json!({ "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "position": r.get::<_, i64>(2)? }))
                })?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    pub fn create_bookmark_folder(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        name: &str,
        position: Option<i64>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            writable(t.conn, ws, user, conv)?;
            let name = name_of(name)?;
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM bookmark_folders WHERE conversation = ?1",
                [conv],
                |r| r.get(0),
            )?;
            if n >= MAX_FOLDERS {
                return Err(StoreError::TooLarge(format!("at most {MAX_FOLDERS} folders")));
            }
            let id = new_id("bmf_");
            t.conn.execute(
                "INSERT INTO bookmark_folders (id, conversation, name, position) VALUES (?1, ?2, ?3, ?4)",
                params![id, conv, name, n],
            )?;
            place(t.conn, conv, &id, position)?;
            changed(t, ws, conv)?;
            json_of(t.conn, conv, &id)
        })
    }

    pub fn patch_bookmark_folder(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        id: &str,
        name: Option<&str>,
        position: Option<i64>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            writable(t.conn, ws, user, conv)?;
            json_of(t.conn, conv, id)?;
            if let Some(n) = name {
                t.conn.execute(
                    "UPDATE bookmark_folders SET name = ?2 WHERE id = ?1",
                    params![id, name_of(n)?],
                )?;
            }
            if position.is_some() {
                place(t.conn, conv, id, position)?;
            }
            changed(t, ws, conv)?;
            json_of(t.conn, conv, id)
        })
    }

    pub fn delete_bookmark_folder(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            writable(t.conn, ws, user, conv)?;
            json_of(t.conn, conv, id)?;
            t.conn
                .execute("UPDATE bookmarks SET folder = NULL WHERE folder = ?1", [id])?;
            t.conn
                .execute("DELETE FROM bookmark_folders WHERE id = ?1", [id])?;
            place_all(t.conn, conv)?;
            changed(t, ws, conv)
        })
    }
}

fn place_all(conn: &Connection, conv: &str) -> Result<()> {
    for (n, f) in ids(conn, conv, "")?.iter().enumerate() {
        conn.execute(
            "UPDATE bookmark_folders SET position = ?2 WHERE id = ?1",
            params![f, n as i64],
        )?;
    }
    Ok(())
}
