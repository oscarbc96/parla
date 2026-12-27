//! Documents (protocol 9.10): titled rich text, either the channel
//! document of one conversation or standalone with explicit sharing. Edits
//! are guarded by a revision number; the last 50 revisions are kept.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{AppliedOp, Block, Content, DocOp, DocOpConflict, Event};
use serde_json::{Value, json};

use super::clock::new_id;
use super::content::validate_document;
use super::cursor;
use super::document_merge as merge;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::retention_records::count_removed;
use super::search::{Parsed, parse_q};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, EventRow};

/// Bytes of JSON in one document.
pub const MAX_DOC_BYTES: usize = 262_144;
/// Documents per workspace.
pub const MAX_DOCS: i64 = 5000;
/// Revisions kept per document.
pub const MAX_REVISIONS: i64 = 50;
/// Shares per document.
pub const MAX_SHARES: i64 = 100;
/// Operations in one block edit.
pub const MAX_OPS: usize = 100;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

#[derive(Clone, Debug)]
pub struct DocRow {
    pub id: String,
    pub workspace: String,
    pub title: String,
    pub conversation: Option<String>,
    pub author: String,
    pub created: u64,
    pub updated: u64,
    pub updated_by: String,
    pub revision: u64,
    pub content_json: String,
    pub size: u64,
    /// JSON array of block ids and revisions; empty until the first write.
    pub block_meta: String,
    /// The id of permalinks (`/d/{uuid}`).
    pub uuid: String,
    /// A channel document: `members`, `managers` or `list`.
    pub edit_mode: String,
    /// `author` or `editors`: who may share it on.
    pub share_by: String,
}

const COLS: &str = "id, workspace, title, conversation, author, created, updated, updated_by, revision, content_json, size, block_meta, uuid, edit_mode, share_by";

fn row(r: &crate::db::Row) -> rusqlite::Result<DocRow> {
    Ok(DocRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        title: r.get(2)?,
        conversation: r.get(3)?,
        author: r.get(4)?,
        created: u(r.get(5)?),
        updated: u(r.get(6)?),
        updated_by: r.get(7)?,
        revision: u(r.get(8)?),
        content_json: r.get(9)?,
        size: u(r.get(10)?),
        block_meta: r.get(11)?,
        uuid: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
        edit_mode: r.get(13)?,
        share_by: r.get(14)?,
    })
}

fn load(conn: &Connection, ws: &str, id: &str) -> Result<DocRow> {
    conn.query_row(
        &format!("SELECT {COLS} FROM documents WHERE id = ?1 AND workspace = ?2"),
        [id, ws],
        row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("document".into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Perm {
    None,
    Read,
    Edit,
}

fn perm_of(s: &str) -> Perm {
    if s == "edit" { Perm::Edit } else { Perm::Read }
}

/// What `user` may do with the document now.
fn permission(conn: &Connection, ws: &str, user: &str, d: &DocRow) -> Result<Perm> {
    shared_permission(
        conn,
        ws,
        user,
        d.conversation.as_deref(),
        &d.author,
        ("document_shares", "document"),
        &d.id,
    )
}

/// Whether `user`, a member of the channel `conv`, may edit its document `id`
/// under the document's edit rule: everyone in the channel (`members`), its
/// managers and the workspace admins (`managers`), or those and the named
/// editors (`list`). Managers and admins always keep the right, so a rule
/// can never lock a channel out of its document.
fn channel_edit_ok(conn: &Connection, ws: &str, conv: &str, id: &str, user: &str) -> Result<bool> {
    let mode: Option<String> = conn
        .query_row("SELECT edit_mode FROM documents WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?;
    let mode = mode.unwrap_or_default();
    if mode.is_empty() || mode == "members" {
        return Ok(true);
    }
    if is_admin(conn, ws, user)? || super::convs::is_manager(conn, conv, user)? {
        return Ok(true);
    }
    if mode == "list" {
        return Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM document_editors WHERE document = ?1 AND user = ?2)",
            [id, user],
            |r| r.get(0),
        )?);
    }
    Ok(false)
}

/// The permission rules of documents, for any object that is either attached
/// to a conversation or shared one by one (documents and lists): `shares` is
/// the table of shares and its column naming the object.
pub(crate) fn shared_permission(
    conn: &Connection,
    ws: &str,
    user: &str,
    conversation: Option<&str>,
    author: &str,
    shares: (&str, &str),
    id: &str,
) -> Result<Perm> {
    if ops::workspace_role(conn, ws, user)?.is_none() {
        return Ok(Perm::None);
    }
    // A channel document follows the channel's audience: its author has no
    // standing of their own once they have left.
    if let Some(conv) = conversation {
        let row = ops::conv_row(conn, ws, conv)?;
        if ops::is_conv_member(conn, conv, user)? {
            if row.archived
                || (shares.0 == "document_shares" && !channel_edit_ok(conn, ws, conv, id, user)?)
            {
                return Ok(Perm::Read);
            }
            return Ok(Perm::Edit);
        }
        return Ok(if ops::require_read(conn, ws, user, conv).is_ok() {
            Perm::Read
        } else {
            Perm::None
        });
    }
    // Call notes belong to the call's conversation, like a channel document:
    // whoever opened them first has no standing of their own.
    if shares.0 == "document_shares" {
        let call_conv: Option<String> = conn
            .query_row(
                "SELECT c.conversation FROM call_notes n JOIN calls c ON c.id = n.call WHERE n.document = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(conv) = call_conv {
            let row = ops::conv_row(conn, ws, &conv)?;
            if ops::is_conv_member(conn, &conv, user)? {
                return Ok(if row.archived { Perm::Read } else { Perm::Edit });
            }
            return Ok(if ops::require_read(conn, ws, user, &conv).is_ok() {
                Perm::Read
            } else {
                Perm::None
            });
        }
    }
    if author == user {
        return Ok(Perm::Edit);
    }
    let mut best = Perm::None;
    // A share with the whole workspace reaches members, never guests.
    let guest = ops::workspace_role(conn, ws, user)?.as_deref() == Some("guest");
    let everyone = if shares.0 == "document_shares" && !guest {
        " OR everyone = 1"
    } else {
        ""
    };
    let mut st = conn.prepare_cached(&format!(
        "SELECT permission FROM {} WHERE {} = ?1 AND
           ((user = ?2 OR conversation IN (SELECT conversation FROM conversation_members WHERE user = ?2)){everyone})",
        shares.0, shares.1
    ))?;
    let perms = st.query_map(params![id, user], |r| r.get::<_, String>(0))?;
    for p in perms {
        best = best.max(perm_of(&p?));
    }
    Ok(best)
}

fn require(conn: &Connection, ws: &str, user: &str, id: &str, need: Perm) -> Result<DocRow> {
    ops::require_ws_member(conn, ws, user)?;
    let d = load(conn, ws, id)?;
    let have = permission(conn, ws, user, &d)?;
    if have == Perm::None {
        return Err(StoreError::NotFound("document".into()));
    }
    if have < need {
        return Err(StoreError::Forbidden(
            "you may only read this document".into(),
        ));
    }
    Ok(d)
}

/// `(workspace, id, title, row count)`-style lookup for permalinks: the
/// document with this uuid, when `viewer` can read it.
pub(crate) fn by_uuid(
    conn: &Connection,
    viewer: &str,
    uuid: &str,
) -> Result<Option<(String, String, String)>> {
    let Some(d) = conn
        .query_row(
            &format!("SELECT {COLS} FROM documents WHERE uuid = ?1"),
            [uuid],
            row,
        )
        .optional()?
    else {
        return Ok(None);
    };
    Ok(
        (permission(conn, &d.workspace, viewer, &d)? != Perm::None).then_some((
            d.workspace,
            d.id,
            d.title,
        )),
    )
}

/// The people who can read the document now.
fn readers(conn: &Connection, ws: &str, d: &DocRow) -> Result<Vec<String>> {
    // The conversation's members, the people and conversations it is shared
    // with, and the author of a document that is not a channel's: found from
    // those rows, never by testing every member of the workspace.
    let mut st = conn.prepare_cached(
        "SELECT x.user FROM (
           SELECT cm.user AS user FROM conversation_members cm WHERE cm.conversation = ?3
           UNION SELECT s.user FROM document_shares s WHERE s.document = ?2 AND s.user IS NOT NULL
           UNION SELECT cm.user FROM document_shares s
                 JOIN conversation_members cm ON cm.conversation = s.conversation
                 WHERE s.document = ?2
           UNION SELECT ?4 WHERE ?3 IS NULL
           UNION SELECT em.user FROM memberships em
                 WHERE em.workspace = ?1 AND EXISTS(
                   SELECT 1 FROM document_shares es WHERE es.document = ?2 AND es.everyone = 1)
         ) x
         JOIN memberships m ON m.workspace = ?1 AND m.user = x.user
         JOIN users u ON u.id = x.user AND u.deactivated = 0
         GROUP BY x.user",
    )?;
    let all: Vec<String> = st
        .query_map(params![ws, d.id, d.conversation, d.author], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let mut out = vec![];
    for user in all {
        if permission(conn, ws, &user, d)? != Perm::None {
            out.push(user);
        }
    }
    Ok(out)
}

pub(crate) fn summary(conn: &Connection, ws: &str, viewer: &str, d: &DocRow) -> Result<Value> {
    let mut v = json!({
        "id": d.id, "title": d.title, "conversation": d.conversation, "author": d.author,
        "created": d.created, "updated": d.updated, "updated_by": d.updated_by,
        "revision": d.revision, "size": d.size, "uuid": d.uuid, "share_by": d.share_by,
        "can_edit": permission(conn, ws, viewer, d)? >= Perm::Edit,
    });
    if d.conversation.is_some() {
        v["edit"] = json!(d.edit_mode);
    }
    if let Some(x) = super::call_notes::extra(conn, &d.id)? {
        v["call"] = x["call"].clone();
        v["participants"] = x["participants"].clone();
    }
    Ok(v)
}

fn full(conn: &Connection, ws: &str, viewer: &str, d: &DocRow) -> Result<Value> {
    let mut v = summary(conn, ws, viewer, d)?;
    v["content"] = serde_json::from_str(&d.content_json).unwrap_or(Value::Null);
    let n = v["content"]["blocks"].as_array().map_or(0, Vec::len);
    v["block_meta"] = json!(merge::meta_for(&d.block_meta, n, d.revision));
    Ok(v)
}

pub(crate) fn announce(tx: &mut Tx, ws: &str, id: &str) -> Result<()> {
    changed(tx, ws, id)
}

pub(crate) fn load_row(conn: &Connection, ws: &str, id: &str) -> Result<DocRow> {
    load(conn, ws, id)
}

fn changed(tx: &mut Tx, ws: &str, id: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "document_updated",
        json!({ "document": id }),
    )
}

fn removed(tx: &mut Tx, ws: &str, id: &str, to: &[String]) -> Result<()> {
    if to.is_empty() {
        return Ok(());
    }
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "document_removed",
        json!({ "document": id, "to": to }),
    )
}

pub fn index(conn: &Connection, id: &str, title: &str, body: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM documents_fts WHERE rowid = (SELECT rowid FROM documents WHERE id = ?1)",
        [id],
    )?;
    conn.execute(
        "INSERT INTO documents_fts (rowid, title, body) VALUES ((SELECT rowid FROM documents WHERE id = ?1), ?2, ?3)",
        [id, title, body],
    )?;
    Ok(())
}

fn check_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        return Err(bad("title is 1 to 200 characters"));
    }
    Ok(t.to_owned())
}

/// Validates a body: returns its JSON, plain text and size.
fn prepare(conn: &Connection, content: &Content) -> Result<(String, String, u64)> {
    let json = serde_json::to_string(content)?;
    if json.len() > MAX_DOC_BYTES {
        return Err(StoreError::TooLarge(format!(
            "a document holds at most {MAX_DOC_BYTES} bytes"
        )));
    }
    let (plain, files) = validate_document(content)?;
    for f in files {
        let ok: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE id = ?1 AND deleted = 0)",
            [&f],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(bad("an image names a file that does not exist"));
        }
    }
    let size = json.len() as u64;
    Ok((json, plain, size))
}

/// Writes the new content (a replacement of the whole body) as the next
/// revision and prunes old ones. Blocks that did not change keep their ids.
#[allow(clippy::too_many_arguments)]
fn store_revision(
    tx: &mut Tx,
    ws: &str,
    d: &DocRow,
    user: &str,
    content: &Content,
    json: &str,
    plain: &str,
    size: u64,
    title: Option<&str>,
) -> Result<DocRow> {
    let old: Content = serde_json::from_str(&d.content_json)?;
    let old = merge::entries(
        merge::meta_for(&d.block_meta, old.blocks.len(), d.revision),
        old,
    );
    let meta = merge::rewrite_meta(&old, content, d.revision + 1);
    store_rev(tx, ws, d, user, (json, plain, size), title, &meta, "", "")
}

/// Writes the next revision with its block ids. `ops_json` is the batch of a
/// `document_ops` event (empty for a replacement, which announces
/// `document_updated`) and `client_op` the client's id of that batch.
#[allow(clippy::too_many_arguments)]
fn store_rev(
    tx: &mut Tx,
    ws: &str,
    d: &DocRow,
    user: &str,
    (json, plain, size): (&str, &str, u64),
    title: Option<&str>,
    meta: &[merge::Meta],
    ops_json: &str,
    client_op: &str,
) -> Result<DocRow> {
    let rev = d.revision + 1;
    let title = title.unwrap_or(&d.title);
    let meta_json = merge::meta_json(meta);
    tx.conn.execute(
        "UPDATE documents SET title = ?2, content_json = ?3, body = ?4, size = ?5, revision = ?6,
           updated = ?7, updated_by = ?8, block_meta = ?9 WHERE id = ?1",
        params![
            d.id,
            title,
            json,
            plain,
            i(size),
            i(rev),
            i(tx.now),
            user,
            meta_json
        ],
    )?;
    tx.conn.execute(
        "INSERT INTO document_revisions (document, revision, author, created, content_json, size, block_meta, ops_json, client_op)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![d.id, i(rev), user, i(tx.now), json, i(size), meta_json, ops_json, client_op],
    )?;
    tx.conn.execute(
        "DELETE FROM document_revisions WHERE document = ?1 AND revision <= ?2",
        params![d.id, i(rev) - MAX_REVISIONS],
    )?;
    index(tx.conn, &d.id, title, plain)?;
    if ops_json.is_empty() {
        changed(tx, ws, &d.id)?;
    } else {
        tx.emit(
            ws,
            None,
            Audience::Workspace,
            "document_ops",
            json!({ "document": d.id, "revision": rev }),
        )?;
    }
    let saved = load(tx.conn, ws, &d.id)?;
    super::doc_notify::on_body(tx, ws, &saved, user)?;
    Ok(saved)
}

/// What a create came to.
#[derive(Debug)]
pub enum Created {
    Doc(Box<DocRow>),
    /// The conversation already has its document.
    Exists(String),
}

/// What an edit came to.
#[derive(Debug)]
pub enum Saved {
    Doc(Box<DocRow>),
    /// The revision was not the current one.
    Conflict(u64),
}

/// What a batch of operations came to (protocol 9.10.1).
#[derive(Debug)]
pub enum OpsOutcome {
    Done {
        revision: u64,
        applied: Vec<AppliedOp>,
        replayed: bool,
        document: Value,
    },
    /// Nothing was applied: operations on blocks that changed since the
    /// client saw them in a way that cannot be merged.
    Conflict {
        revision: u64,
        conflicts: Vec<DocOpConflict>,
    },
}

/// A kept revision's block ids and content, while that revision is kept.
fn revision_blocks(
    conn: &Connection,
    doc: &str,
    revision: u64,
) -> Result<Option<(Vec<merge::Meta>, Content)>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT content_json, block_meta FROM document_revisions WHERE document = ?1 AND revision = ?2",
            params![doc, i(revision)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((json, meta)) = row else {
        return Ok(None);
    };
    let content: Content = serde_json::from_str(&json)?;
    let meta = merge::meta_for(&meta, content.blocks.len(), revision);
    Ok(Some((meta, content)))
}

#[derive(Debug, Clone)]
pub struct ShareRow {
    pub id: String,
    pub user: Option<String>,
    pub conversation: Option<String>,
    pub permission: String,
    /// Shared with everyone in the workspace.
    pub everyone: bool,
}

impl ShareRow {
    pub fn json(&self) -> Value {
        let mut v = json!({
            "id": self.id, "user": self.user, "conversation": self.conversation,
            "permission": self.permission,
        });
        if self.everyone {
            v["workspace"] = json!(true);
        }
        v
    }
}

fn share_row(r: &crate::db::Row) -> rusqlite::Result<ShareRow> {
    Ok(ShareRow {
        id: r.get(0)?,
        user: r.get(1)?,
        conversation: r.get(2)?,
        permission: r.get(3)?,
        everyone: r.get::<_, i64>(4)? != 0,
    })
}

fn is_admin(conn: &Connection, ws: &str, user: &str) -> Result<bool> {
    Ok(matches!(
        ops::workspace_role(conn, ws, user)?.as_deref(),
        Some("owner" | "admin")
    ))
}

/// Who may add and remove shares: the author, an admin, and, when the
/// document says so, anyone who may edit it.
fn may_share(conn: &Connection, ws: &str, user: &str, d: &DocRow) -> Result<()> {
    if d.author == user
        || is_admin(conn, ws, user)?
        || (d.share_by == "editors" && permission(conn, ws, user, d)? >= Perm::Edit)
    {
        return Ok(());
    }
    Err(StoreError::Forbidden(if d.share_by == "editors" {
        "only an editor, the author or an admin shares it".into()
    } else {
        "only the author or an admin shares it".into()
    }))
}

/// The editors named for a channel document, by user id.
fn editors_of(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut st =
        conn.prepare_cached("SELECT user FROM document_editors WHERE document = ?1 ORDER BY user")?;
    Ok(st
        .query_map([id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

fn access_json(conn: &Connection, d: &DocRow) -> Result<Value> {
    let mut v = json!({ "share_by": d.share_by });
    if d.conversation.is_some() {
        v["edit"] = json!(d.edit_mode);
        v["editors"] = json!(editors_of(conn, &d.id)?);
    }
    Ok(v)
}

/// Most named editors of one channel document.
pub const MAX_EDITORS: usize = 100;

/// A page of document ids and the cursor of the next page.
fn page_of(
    conn: &Connection,
    sql_where: &str,
    args: Vec<rusqlite::types::Value>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<(Vec<DocRow>, Option<String>)> {
    let n = limit.unwrap_or(50).clamp(1, 200) as usize;
    let mut args = args;
    let mut sql = format!("SELECT {COLS} FROM documents d WHERE {sql_where}");
    if let Some(c) = cursor {
        let raw = cursor::decode(c).ok_or_else(|| bad("cursor is not valid"))?;
        let (upd, id) = raw
            .split_once('|')
            .ok_or_else(|| bad("cursor is not valid"))?;
        let upd: i64 = upd.parse().map_err(|_| bad("cursor is not valid"))?;
        sql.push_str(" AND (d.updated < ? OR (d.updated = ? AND d.id < ?))");
        args.push(upd.into());
        args.push(upd.into());
        args.push(id.to_owned().into());
    }
    sql.push_str(&format!(
        " ORDER BY d.updated DESC, d.id DESC LIMIT {}",
        n + 1
    ));
    let mut st = conn.prepare(&sql)?;
    let mut rows: Vec<DocRow> = st
        .query_map(crate::db::params_from_iter(args), row)?
        .collect::<std::result::Result<_, _>>()?;
    let next = if rows.len() > n {
        rows.truncate(n);
        rows.last()
            .map(|d| cursor::encode(&format!("{}|{}", d.updated, d.id)))
    } else {
        None
    };
    Ok((rows, next))
}

// ---------------------------------------------------------------- hooks

/// `user` left or was removed from `conv`: documents they can no longer read.
pub(crate) fn on_member_dropped(tx: &mut Tx, ws: &str, conv: &str, user: &str) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = tx.conn.prepare_cached(
            "SELECT id FROM documents WHERE conversation = ?1
             UNION SELECT document FROM document_shares WHERE conversation = ?1",
        )?;
        st.query_map([conv], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    tx.conn.execute(
        "DELETE FROM document_editors WHERE user = ?2
           AND document IN (SELECT id FROM documents WHERE conversation = ?1)",
        [conv, user],
    )?;
    for id in ids {
        let Ok(d) = load(tx.conn, ws, &id) else {
            continue;
        };
        if permission(tx.conn, ws, user, &d)? == Perm::None {
            removed(tx, ws, &id, &[user.to_owned()])?;
        }
    }
    Ok(())
}

/// `conv` is about to be deleted: its channel document goes, shares into it end.
pub(crate) fn on_conversation_deleting(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    let doc: Option<String> = tx
        .conn
        .query_row(
            "SELECT id FROM documents WHERE conversation = ?1",
            [conv],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = doc {
        let d = load(tx.conn, ws, &id)?;
        let to = readers(tx.conn, ws, &d)?;
        delete_rows(tx, &id)?;
        removed(tx, ws, &id, &to)?;
    }
    tx.conn.execute(
        "DELETE FROM document_shares WHERE conversation = ?1",
        [conv],
    )?;
    Ok(())
}

pub(crate) fn delete_rows(tx: &Tx, id: &str) -> Result<()> {
    tx.conn.execute(
        "DELETE FROM documents_fts WHERE rowid = (SELECT rowid FROM documents WHERE id = ?1)",
        [id],
    )?;
    tx.conn
        .execute("DELETE FROM document_revisions WHERE document = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM document_comments WHERE document = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM document_shares WHERE document = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM document_editors WHERE document = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM documents WHERE id = ?1", [id])?;
    Ok(())
}

/// The frame of `document_updated` and `document_removed` for `viewer`.
pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    row: &EventRow,
) -> Result<Option<Event>> {
    let id = row.payload["document"].as_str().unwrap_or_default();
    match row.kind.as_str() {
        "document_updated" => {
            let Ok(d) = load(conn, ws, id) else {
                return Ok(None);
            };
            if permission(conn, ws, viewer, &d)? == Perm::None {
                return Ok(None);
            }
            let mut v = json!({ "type": "document_updated" });
            v["document"] = summary(conn, ws, viewer, &d)?;
            Ok(Some(Event::Unknown(v)))
        }
        "document_ops" => {
            let Ok(d) = load(conn, ws, id) else {
                return Ok(None);
            };
            if permission(conn, ws, viewer, &d)? == Perm::None {
                return Ok(None);
            }
            let revision = row.payload["revision"].as_u64().unwrap_or(0);
            let kept: Option<(String, String)> = conn
                .query_row(
                    "SELECT author, ops_json FROM document_revisions WHERE document = ?1 AND revision = ?2",
                    params![id, i(revision)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let mut v = json!({ "document": summary(conn, ws, viewer, &d)? });
            match kept {
                // The batch is still kept: the viewer applies it.
                Some((author, ops)) if !ops.is_empty() => {
                    v["type"] = json!("document_ops");
                    v["revision"] = json!(revision);
                    v["author"] = json!(author);
                    v["ops"] = serde_json::from_str(&ops).unwrap_or(Value::Null);
                }
                // Pruned since: the viewer refetches, as for any update.
                _ => v["type"] = json!("document_updated"),
            }
            Ok(Some(Event::Unknown(v)))
        }
        "document_comment" => {
            let Ok(d) = load(conn, ws, id) else {
                return Ok(None);
            };
            if permission(conn, ws, viewer, &d)? == Perm::None {
                return Ok(None);
            }
            let mut v = row.payload.clone();
            v["type"] = json!("document_comment");
            Ok(Some(Event::Unknown(v)))
        }
        "document_removed" => {
            let to = row.payload["to"].as_array().cloned().unwrap_or_default();
            if to.iter().any(|t| t == viewer) {
                Ok(Some(Event::Unknown(
                    json!({ "type": "document_removed", "document": id }),
                )))
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

/// Creates a document inside an open write transaction.
pub(crate) fn create_in(
    t: &mut Tx,
    ws: &str,
    user: &str,
    title: &str,
    content: Option<Content>,
    conv: Option<&str>,
) -> Result<Created> {
    ops::require_ws_member(t.conn, ws, user)?;
    let title = check_title(title)?;
    let content = content.unwrap_or_default();
    let (json, plain, size) = prepare(t.conn, &content)?;
    let n: i64 = t.conn.query_row(
        "SELECT COUNT(*) FROM documents WHERE workspace = ?1",
        [ws],
        |r| r.get(0),
    )?;
    if n >= MAX_DOCS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_DOCS} documents"
        )));
    }
    if let Some(c) = conv {
        let is_member: bool = t.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM conversation_members WHERE conversation = ?1 AND user = ?2)",
                    [c, user],
                    |r| r.get(0),
                )?;
        if !is_member {
            return Err(StoreError::NotMember("conversation".into()));
        }
        let row = ops::require_member(t.conn, ws, user, c)?;
        if row.archived {
            return Err(StoreError::Conflict("the conversation is archived".into()));
        }
        let existing: Option<String> = t
            .conn
            .query_row(
                "SELECT id FROM documents WHERE conversation = ?1",
                [c],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return Ok(Created::Exists(id));
        }
    }
    let id = new_id("doc_");
    let meta = merge::meta_json(&merge::fresh_meta(content.blocks.len(), 1));
    t.conn.execute(
                "INSERT INTO documents (id, workspace, title, conversation, author, created, updated, updated_by, revision, content_json, body, size, block_meta, uuid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?5, 1, ?7, ?8, ?9, ?10, ?11)",
                params![id, ws, title, conv, user, i(t.now), json, plain, i(size), meta, new_id("du_")],
            )?;
    t.conn.execute(
                "INSERT INTO document_revisions (document, revision, author, created, content_json, size, block_meta) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6)",
                params![id, user, i(t.now), json, i(size), meta],
            )?;
    index(t.conn, &id, &title, &plain)?;
    changed(t, ws, &id)?;
    let created = load(t.conn, ws, &id)?;
    super::doc_notify::on_body(t, ws, &created, user)?;
    Ok(Created::Doc(Box::new(created)))
}

// ---------------------------------------------------------------- the storage API

impl SqliteStorage {
    pub fn create_document(
        &self,
        ws: &str,
        user: &str,
        title: &str,
        content: Option<Content>,
        conv: Option<&str>,
    ) -> Result<Committed<Created>> {
        self.write(|t| create_in(t, ws, user, title, content, conv))
    }

    /// The document with its content, as `user` sees it.
    pub fn get_document(&self, ws: &str, user: &str, id: &str) -> Result<Value> {
        self.read(|c| {
            let d = require(c, ws, user, id, Perm::Read)?;
            full(c, ws, user, &d)
        })
    }

    /// The JSON of a stored row as `user` sees it, content included.
    pub fn document_json(&self, ws: &str, user: &str, d: &DocRow) -> Result<Value> {
        self.read(|c| full(c, ws, user, d))
    }

    pub fn list_documents(
        &self,
        ws: &str,
        user: &str,
        scope: &str,
        conv: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let (rows, next) = match scope {
                "mine" => page_of(
                    c,
                    "d.workspace = ? AND d.author = ?",
                    vec![ws.to_owned().into(), user.to_owned().into()],
                    cursor,
                    limit,
                )?,
                "shared" => page_of(
                    c,
                    "d.workspace = ? AND d.conversation IS NULL AND d.author <> ? AND (
                       EXISTS(SELECT 1 FROM document_shares s WHERE s.document = d.id AND s.user = ?)
                       OR EXISTS(SELECT 1 FROM document_shares s
                                 JOIN conversation_members cm ON cm.conversation = s.conversation AND cm.user = ?
                                 WHERE s.document = d.id)
                       OR EXISTS(SELECT 1 FROM document_shares s WHERE s.document = d.id AND s.everyone = 1))",
                    vec![
                        ws.to_owned().into(),
                        user.to_owned().into(),
                        user.to_owned().into(),
                        user.to_owned().into(),
                    ],
                    cursor,
                    limit,
                )?,
                "conversation" => {
                    let conv = conv.ok_or_else(|| bad("conversation is required"))?;
                    ops::require_read(c, ws, user, conv)?;
                    page_of(
                        c,
                        "d.workspace = ? AND (d.conversation = ? OR EXISTS(SELECT 1 FROM document_shares s WHERE s.document = d.id AND s.conversation = ?))",
                        vec![ws.to_owned().into(), conv.to_owned().into(), conv.to_owned().into()],
                        cursor,
                        limit,
                    )?
                }
                _ => return Err(bad("scope is mine, shared or conversation")),
            };
            let mut items = vec![];
            for d in &rows {
                if permission(c, ws, user, d)? != Perm::None {
                    items.push(summary(c, ws, user, d)?);
                }
            }
            Ok((items, next))
        })
    }

    /// `GET /documents/{id}/access`.
    pub fn get_document_access(&self, ws: &str, user: &str, id: &str) -> Result<Value> {
        self.read(|c| {
            let d = require(c, ws, user, id, Perm::Read)?;
            access_json(c, &d)
        })
    }

    /// `PUT /documents/{id}/access`: who may share the document on (the
    /// author or an admin) and, for a channel document, who edits it (its
    /// author, the channel's managers or an admin).
    pub fn put_document_access(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        share_by: Option<&str>,
        edit: Option<&str>,
        editors: Option<&[String]>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Read)?;
            if share_by.is_none() && edit.is_none() && editors.is_none() {
                return Err(bad("name share_by, edit or editors"));
            }
            let admin = is_admin(t.conn, ws, user)?;
            if let Some(s) = share_by {
                if !matches!(s, "author" | "editors") {
                    return Err(bad("share_by is author or editors"));
                }
                if d.author != user && !admin {
                    return Err(StoreError::Forbidden(
                        "only the author or an admin changes who shares it".into(),
                    ));
                }
                t.conn
                    .execute("UPDATE documents SET share_by = ?2 WHERE id = ?1", [id, s])?;
            }
            if edit.is_some() || editors.is_some() {
                let Some(conv) = d.conversation.as_deref() else {
                    return Err(bad("only a channel document has an edit rule"));
                };
                if d.author != user && !admin && !super::convs::is_manager(t.conn, conv, user)? {
                    return Err(StoreError::Forbidden(
                        "only the author, a manager of the channel or an admin changes who edits"
                            .into(),
                    ));
                }
                let mode = edit.unwrap_or(&d.edit_mode);
                if !matches!(mode, "members" | "managers" | "list") {
                    return Err(bad("edit is members, managers or list"));
                }
                if mode != "list" && editors.is_some_and(|e| !e.is_empty()) {
                    return Err(bad("editors are named with edit: list only"));
                }
                if let Some(list) = editors {
                    if list.len() > MAX_EDITORS {
                        return Err(StoreError::TooLarge(format!(
                            "at most {MAX_EDITORS} editors"
                        )));
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    for e in list {
                        if !seen.insert(e.as_str()) {
                            return Err(bad("an editor is listed twice"));
                        }
                        if !ops::is_conv_member(t.conn, conv, e)? {
                            return Err(bad("an editor must be a member of the channel"));
                        }
                    }
                    t.conn
                        .execute("DELETE FROM document_editors WHERE document = ?1", [id])?;
                    for e in list {
                        t.conn.execute(
                            "INSERT INTO document_editors (document, user) VALUES (?1, ?2)",
                            [id, e],
                        )?;
                    }
                }
                if mode != "list" {
                    t.conn
                        .execute("DELETE FROM document_editors WHERE document = ?1", [id])?;
                }
                t.conn.execute(
                    "UPDATE documents SET edit_mode = ?2 WHERE id = ?1",
                    [id, mode],
                )?;
            }
            changed(t, ws, id)?;
            access_json(t.conn, &load(t.conn, ws, id)?)
        })
    }

    pub fn rename_document(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        title: &str,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Edit)?;
            let title = check_title(title)?;
            let body: String =
                t.conn
                    .query_row("SELECT body FROM documents WHERE id = ?1", [id], |r| {
                        r.get(0)
                    })?;
            t.conn.execute(
                "UPDATE documents SET title = ?2, updated = ?3, updated_by = ?4 WHERE id = ?1",
                params![id, title, i(t.now), user],
            )?;
            index(t.conn, id, &title, &body)?;
            changed(t, ws, id)?;
            let d = load(t.conn, ws, &d.id)?;
            summary(t.conn, ws, user, &d)
        })
    }

    pub fn delete_document(&self, ws: &str, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let d = load(t.conn, ws, id)?;
            let can_see = permission(t.conn, ws, user, &d)? != Perm::None;
            let admin = is_admin(t.conn, ws, user)?;
            if !can_see && !admin {
                return Err(StoreError::NotFound("document".into()));
            }
            if d.author != user && !admin {
                return Err(StoreError::Forbidden(
                    "only the author or an admin may delete it".into(),
                ));
            }
            let to = readers(t.conn, ws, &d)?;
            delete_rows(t, id)?;
            removed(t, ws, id, &to)?;
            Ok(())
        })
    }

    pub fn put_document_content(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        revision: u64,
        content: Content,
        title: Option<&str>,
    ) -> Result<Committed<Saved>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Edit)?;
            if d.revision != revision {
                return Ok(Saved::Conflict(d.revision));
            }
            let title = title.map(check_title).transpose()?;
            let (json, plain, size) = prepare(t.conn, &content)?;
            Ok(Saved::Doc(Box::new(store_revision(
                t,
                ws,
                &d,
                user,
                &content,
                &json,
                &plain,
                size,
                title.as_deref(),
            )?)))
        })
    }

    /// `POST /documents/{id}/ops`: a batch of block operations from a client
    /// that may have seen an older revision (protocol 9.10.1).
    pub fn apply_document_ops(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        op_id: &str,
        ops_list: &[Value],
    ) -> Result<Committed<OpsOutcome>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Edit)?;
            if !merge::valid_id(op_id) {
                return Err(bad("op_id is 1 to 64 letters, digits and _-.:"));
            }
            if ops_list.is_empty() || ops_list.len() > MAX_OPS {
                return Err(bad("a batch holds 1 to 100 operations"));
            }
            // A retry of a batch that was applied: its answer, once.
            let seen: Option<(i64, String)> = t
                .conn
                .query_row(
                    "SELECT revision, ops_json FROM document_revisions
                     WHERE document = ?1 AND author = ?2 AND client_op = ?3
                     ORDER BY revision DESC LIMIT 1",
                    params![id, user, op_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((rev, json)) = seen {
                return Ok(OpsOutcome::Done {
                    revision: u(rev),
                    applied: serde_json::from_str(&json)?,
                    replayed: true,
                    document: summary(t.conn, ws, user, &d)?,
                });
            }
            let mut parsed = Vec::with_capacity(ops_list.len());
            for (n, v) in ops_list.iter().enumerate() {
                parsed.push(
                    serde_json::from_value::<DocOp>(v.clone())
                        .map_err(|e| bad(&format!("operation {n} is not valid: {e}")))?,
                );
            }
            let content: Content = serde_json::from_str(&d.content_json)?;
            let meta = merge::meta_for(&d.block_meta, content.blocks.len(), d.revision);
            let mut entries = merge::entries(meta, content);
            let conn = t.conn;
            let rev = d.revision + 1;
            // Each kept revision is read and parsed once per batch (at most
            // 100 operations, so at most that many revisions).
            let mut seen: std::collections::HashMap<u64, Option<(Vec<merge::Meta>, Content)>> =
                std::collections::HashMap::new();
            let applied = match merge::apply(&mut entries, parsed, rev, &mut |base, bid| {
                if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(base) {
                    e.insert(revision_blocks(conn, id, base)?);
                }
                Ok(seen[&base].as_ref().and_then(|(meta, content)| {
                    meta.iter()
                        .position(|m| m.id == bid)
                        .map(|p| content.blocks[p].clone())
                }))
            })? {
                merge::Applied::Conflicts(conflicts) => {
                    return Ok(OpsOutcome::Conflict {
                        revision: d.revision,
                        conflicts,
                    });
                }
                merge::Applied::Done(a) => a,
            };
            if applied.is_empty() {
                return Ok(OpsOutcome::Done {
                    revision: d.revision,
                    applied,
                    replayed: false,
                    document: summary(t.conn, ws, user, &d)?,
                });
            }
            let (meta, content) = merge::split(entries);
            let (json, plain, size) = prepare(t.conn, &content)?;
            let ops_json = serde_json::to_string(&applied)?;
            let row = store_rev(
                t,
                ws,
                &d,
                user,
                (&json, &plain, size),
                None,
                &meta,
                &ops_json,
                op_id,
            )?;
            Ok(OpsOutcome::Done {
                revision: row.revision,
                applied,
                replayed: false,
                document: summary(t.conn, ws, user, &row)?,
            })
        })
    }

    pub fn patch_document_blocks(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        revision: u64,
        ops_list: &[Value],
    ) -> Result<Committed<Saved>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Edit)?;
            if d.revision != revision {
                return Ok(Saved::Conflict(d.revision));
            }
            if ops_list.len() > MAX_OPS {
                return Err(bad("at most 100 operations at once"));
            }
            let mut content: Content = serde_json::from_str(&d.content_json)?;
            for o in ops_list {
                let at = o["index"]
                    .as_u64()
                    .ok_or_else(|| bad("an operation needs an index"))?
                    as usize;
                let block = || -> Result<Block> {
                    serde_json::from_value(o["block"].clone())
                        .map_err(|_| bad("an operation needs a block"))
                };
                match o["op"].as_str() {
                    Some("replace") if at < content.blocks.len() => content.blocks[at] = block()?,
                    Some("insert") if at <= content.blocks.len() => {
                        content.blocks.insert(at, block()?)
                    }
                    Some("delete") if at < content.blocks.len() => {
                        content.blocks.remove(at);
                    }
                    Some("replace" | "insert" | "delete") => {
                        return Err(bad("an index is out of range"));
                    }
                    _ => return Err(bad("op is replace, insert or delete")),
                }
            }
            let (json, plain, size) = prepare(t.conn, &content)?;
            Ok(Saved::Doc(Box::new(store_revision(
                t, ws, &d, user, &content, &json, &plain, size, None,
            )?)))
        })
    }

    pub fn list_revisions(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            require(c, ws, user, id, Perm::Read)?;
            let n = limit.unwrap_or(50).clamp(1, 200) as i64;
            let before: i64 = match cursor {
                Some(c) => c.parse().map_err(|_| bad("cursor is not valid"))?,
                None => i64::MAX,
            };
            let mut st = c.prepare(
                "SELECT revision, author, created, size FROM document_revisions
                 WHERE document = ?1 AND revision < ?2 ORDER BY revision DESC LIMIT ?3",
            )?;
            let items: Vec<Value> = st
                .query_map(params![id, before, n + 1], |r| {
                    Ok(json!({
                        "revision": u(r.get(0)?), "author": r.get::<_, String>(1)?,
                        "created": u(r.get(2)?), "size": u(r.get(3)?),
                    }))
                })?
                .collect::<std::result::Result<_, _>>()?;
            let mut items = items;
            let next = if items.len() as i64 > n {
                items.truncate(n as usize);
                items
                    .last()
                    .and_then(|v| v["revision"].as_u64())
                    .map(|r| r.to_string())
            } else {
                None
            };
            Ok((items, next))
        })
    }

    pub fn get_revision(&self, ws: &str, user: &str, id: &str, rev: u64) -> Result<Value> {
        self.read(|c| {
            require(c, ws, user, id, Perm::Read)?;
            c.query_row(
                "SELECT revision, author, created, size, content_json FROM document_revisions WHERE document = ?1 AND revision = ?2",
                params![id, i(rev)],
                |r| {
                    let content: String = r.get(4)?;
                    Ok(json!({
                        "revision": u(r.get(0)?), "author": r.get::<_, String>(1)?,
                        "created": u(r.get(2)?), "size": u(r.get(3)?),
                        "content": serde_json::from_str::<Value>(&content).unwrap_or(Value::Null),
                    }))
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("revision".into()))
        })
    }

    pub fn restore_revision(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        rev: u64,
        current: u64,
    ) -> Result<Committed<Saved>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Edit)?;
            if d.revision != current {
                return Ok(Saved::Conflict(d.revision));
            }
            let (json, size): (String, i64) = t
                .conn
                .query_row(
                    "SELECT content_json, size FROM document_revisions WHERE document = ?1 AND revision = ?2",
                    params![id, i(rev)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("revision".into()))?;
            let content: Content = serde_json::from_str(&json)?;
            let (_, plain, _) = prepare(t.conn, &content)?;
            Ok(Saved::Doc(Box::new(store_revision(
                t, ws, &d, user, &content, &json, &plain, u(size), None,
            )?)))
        })
    }

    // ---- sharing ----

    pub fn list_shares(&self, ws: &str, user: &str, id: &str) -> Result<Vec<ShareRow>> {
        self.read(|c| {
            let d = require(c, ws, user, id, Perm::Read)?;
            if d.author != user && !is_admin(c, ws, user)? {
                return Err(StoreError::Forbidden("only the author or an admin sees the shares".into()));
            }
            let mut st = c.prepare(
                "SELECT id, user, conversation, permission, everyone FROM document_shares WHERE document = ?1 ORDER BY created, id",
            )?;
            Ok(st.query_map([id], share_row)?.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Adds a share or changes the permission of an existing one; `true`
    /// when it is new.
    #[allow(clippy::too_many_arguments)]
    pub fn share_document(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        target_user: Option<&str>,
        target_conv: Option<&str>,
        everyone: bool,
        permission: &str,
    ) -> Result<Committed<(ShareRow, bool)>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Read)?;
            may_share(t.conn, ws, user, &d)?;
            if d.conversation.is_some() {
                return Err(bad("a channel document follows its conversation"));
            }
            if !matches!(permission, "read" | "edit") {
                return Err(bad("permission is read or edit"));
            }
            match (everyone, target_user, target_conv) {
                (false, Some(u), None) => {
                    let ok = ops::workspace_role(t.conn, ws, u)?.is_some()
                        && !super::people::is_deactivated(t.conn, u)?;
                    if !ok {
                        return Err(bad("user is not an active member"));
                    }
                }
                (false, None, Some(c)) => {
                    ops::require_member(t.conn, ws, user, c)?;
                }
                (true, None, None) => {}
                _ => return Err(bad("name one user, one conversation or the workspace")),
            }
            let existing: Option<String> = if everyone {
                t.conn
                    .query_row(
                        "SELECT id FROM document_shares WHERE document = ?1 AND everyone = 1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?
            } else {
                t.conn
                    .query_row(
                        "SELECT id FROM document_shares WHERE document = ?1 AND everyone = 0 AND (user = ?2 OR conversation = ?3)",
                        params![id, target_user, target_conv],
                        |r| r.get(0),
                    )
                    .optional()?
            };
            let (sid, new) = match existing {
                Some(sid) => {
                    t.conn.execute("UPDATE document_shares SET permission = ?2 WHERE id = ?1", [&sid, permission])?;
                    (sid, false)
                }
                None => {
                    let n: i64 = t.conn.query_row(
                        "SELECT COUNT(*) FROM document_shares WHERE document = ?1",
                        [id],
                        |r| r.get(0),
                    )?;
                    if n >= MAX_SHARES {
                        return Err(StoreError::TooLarge(format!("at most {MAX_SHARES} shares")));
                    }
                    let sid = new_id("shr_");
                    t.conn.execute(
                        "INSERT INTO document_shares (id, document, user, conversation, permission, created, everyone) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![sid, id, target_user, target_conv, permission, i(t.now), i64::from(everyone)],
                    )?;
                    (sid, true)
                }
            };
            changed(t, ws, id)?;
            let s = t.conn.query_row(
                "SELECT id, user, conversation, permission, everyone FROM document_shares WHERE id = ?1",
                [&sid],
                share_row,
            )?;
            Ok((s, new))
        })
    }

    pub fn unshare_document(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        share: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Read)?;
            may_share(t.conn, ws, user, &d)?;
            let s: ShareRow = t
                .conn
                .query_row(
                    "SELECT id, user, conversation, permission, everyone FROM document_shares WHERE id = ?1 AND document = ?2",
                    [share, id],
                    share_row,
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("share".into()))?;
            let affected: Vec<String> = match (&s.user, &s.conversation) {
                (Some(u), _) => vec![u.clone()],
                (_, Some(c)) => ops::conversation_audience(t.conn, c)?,
                _ if s.everyone => {
                    let mut st = t
                        .conn
                        .prepare("SELECT user FROM memberships WHERE workspace = ?1")?;
                    st.query_map([ws], |r| r.get(0))?
                        .collect::<std::result::Result<_, _>>()?
                }
                _ => vec![],
            };
            t.conn.execute("DELETE FROM document_shares WHERE id = ?1", [share])?;
            let mut to = vec![];
            for u in affected {
                if permission(t.conn, ws, &u, &d)? == Perm::None {
                    to.push(u);
                }
            }
            removed(t, ws, id, &to)?;
            Ok(())
        })
    }

    /// The people to tell about presence on a document; `user` must read it.
    pub fn document_readers(&self, ws: &str, user: &str, id: &str) -> Result<Vec<String>> {
        self.read(|c| {
            let d = require(c, ws, user, id, Perm::Read)?;
            readers(c, ws, &d)
        })
    }

    /// Documents by title and text among those `user` can read.
    pub fn search_documents(
        &self,
        ws: &str,
        user: &str,
        q: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let Parsed::Expr(expr) = parse_q(q)? else {
                return Ok((vec![], None));
            };
            let skip: usize = match cursor {
                Some(c) => c.parse().map_err(|_| bad("cursor is not valid"))?,
                None => 0,
            };
            let n = limit.unwrap_or(25).clamp(1, 100) as usize;
            let pg_sql = format!(
                "SELECT d.id, {}, d.title
                 FROM documents_fts JOIN documents d ON d.rowid = documents_fts.rowid,
                      (SELECT to_tsquery('simple', ?1) AS q) qq
                 WHERE documents_fts.tsv @@ qq.q AND d.workspace = ?2
                 ORDER BY ts_rank_cd(documents_fts.tsv, qq.q) DESC, d.id LIMIT 500",
                super::fts::plain_headline("documents_fts.body", "qq.q")
            );
            let (sql, expr) = if c.is_postgres() {
                (pg_sql.as_str(), super::fts::tsquery(&expr))
            } else {
                (
                    "SELECT d.id, snippet(documents_fts, 1, '', '', '…', 16), d.title
                 FROM documents_fts JOIN documents d ON d.rowid = documents_fts.rowid
                 WHERE documents_fts MATCH ?1 AND d.workspace = ?2
                 ORDER BY bm25(documents_fts), d.id LIMIT 500",
                    expr,
                )
            };
            let mut st = c.prepare(sql)?;
            let hits: Vec<(String, String, String)> = st
                .query_map(params![expr, ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<_, _>>()?;
            let mut visible = vec![];
            for (id, snippet, title) in hits {
                let d = load(c, ws, &id)?;
                if permission(c, ws, user, &d)? != Perm::None {
                    let snippet = if snippet.trim().is_empty() {
                        title
                    } else {
                        snippet
                    };
                    visible
                        .push(json!({ "document": summary(c, ws, user, &d)?, "snippet": snippet }));
                }
            }
            let more = visible.len() > skip + n;
            let items: Vec<Value> = visible.into_iter().skip(skip).take(n).collect();
            Ok((items, more.then(|| (skip + n).to_string())))
        })
    }

    /// Applies each workspace's retention period to the old revisions of its
    /// channel documents.
    pub fn purge_document_revisions_all(&self) -> Result<Committed<usize>> {
        self.write(|t| {
            let spans: Vec<(String, i64)> = {
                let mut st = t.conn.prepare(
                    "SELECT id, retention_days FROM workspaces WHERE retention_days IS NOT NULL AND deleted_at IS NULL",
                )?;
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            let mut n = 0;
            for (ws, days) in spans {
                let cutoff = t.now.saturating_sub((days.max(0) as u64) * 86_400 * 1_000_000);
                let old: Vec<(String, i64)> = {
                    let mut st = t.conn.prepare(
                        "SELECT d.conversation, COUNT(*) FROM document_revisions r
                           JOIN documents d ON d.id = r.document
                         WHERE d.workspace = ?1 AND d.conversation IS NOT NULL
                           AND r.created < ?2 AND r.revision < d.revision
                         GROUP BY d.conversation",
                    )?;
                    st.query_map(params![ws, i(cutoff)], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<std::result::Result<_, _>>()?
                };
                for (conv, n) in old {
                    count_removed(t, &ws, &conv, "revisions", u(n) as usize)?;
                }
                n += t.conn.execute(
                    "DELETE FROM document_revisions WHERE created < ?2
                       AND document IN (SELECT id FROM documents WHERE workspace = ?1 AND conversation IS NOT NULL)
                       AND revision < (SELECT revision FROM documents d WHERE d.id = document_revisions.document)",
                    params![ws, i(cutoff)],
                )?;
            }
            Ok(n)
        })
    }
}

// ---------------------------------------------------------------- comments

/// Characters in one comment.
pub const MAX_COMMENT_CHARS: usize = 4000;
/// Comments on one document.
pub const MAX_COMMENTS: i64 = 2000;

pub(crate) fn check_comment(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty()
        || t.chars().count() > MAX_COMMENT_CHARS
        || t.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(bad("text is 1 to 4000 characters"));
    }
    Ok(t.to_owned())
}

const COMMENT_COLS: &str =
    "seq, id, document, author, text, created, edited, resolved_by, resolved_at, mentions_json";

fn comment_row(r: &crate::db::Row) -> rusqlite::Result<(i64, Value)> {
    let resolved_by: Option<String> = r.get(7)?;
    let resolved_at: Option<i64> = r.get(8)?;
    let mut v = json!({
        "id": r.get::<_, String>(1)?, "document": r.get::<_, String>(2)?,
        "author": r.get::<_, String>(3)?, "text": r.get::<_, String>(4)?,
        "created": u(r.get(5)?), "resolved": resolved_by.is_some(),
    });
    // Absent when the comment names nobody.
    let named: Value = serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or(json!([]));
    if named.as_array().is_some_and(|a| !a.is_empty()) {
        v["mentions"] = named;
    }
    if let Some(e) = r.get::<_, Option<i64>>(6)? {
        v["edited"] = json!(u(e));
    }
    if let Some(by) = resolved_by {
        v["resolved_by"] = json!(by);
    }
    if let Some(at) = resolved_at {
        v["resolved_at"] = json!(u(at));
    }
    Ok((r.get(0)?, v))
}

fn load_comment(conn: &Connection, doc: &str, id: &str) -> Result<Value> {
    conn.query_row(
        &format!("SELECT {COMMENT_COLS} FROM document_comments WHERE id = ?1 AND document = ?2"),
        [id, doc],
        comment_row,
    )
    .optional()?
    .map(|(_, v)| v)
    .ok_or_else(|| StoreError::NotFound("comment".into()))
}

fn comment_event(tx: &mut Tx, ws: &str, doc: &str, action: &str, comment: Value) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "document_comment",
        json!({ "document": doc, "action": action, "comment": comment }),
    )
}

impl SqliteStorage {
    /// `GET /documents/{id}/comments`: oldest first, readers only.
    pub fn list_document_comments(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        resolved: Option<bool>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            require(c, ws, user, id, Perm::Read)?;
            let n = limit.unwrap_or(50).clamp(1, 200) as usize;
            let after: i64 = match cursor {
                Some(c) => c.parse().map_err(|_| bad("cursor is not valid"))?,
                None => 0,
            };
            let filter = match resolved {
                Some(true) => " AND resolved_by IS NOT NULL",
                Some(false) => " AND resolved_by IS NULL",
                None => "",
            };
            let mut st = c.prepare(&format!(
                "SELECT {COMMENT_COLS} FROM document_comments
                 WHERE document = ?1 AND seq > ?2{filter} ORDER BY seq LIMIT ?3"
            ))?;
            let rows: Vec<(i64, Value)> = st
                .query_map(params![id, after, (n + 1) as i64], comment_row)?
                .collect::<std::result::Result<_, _>>()?;
            let more = rows.len() > n;
            let page: Vec<&(i64, Value)> = rows.iter().take(n).collect();
            let next = if more {
                page.last().map(|(seq, _)| seq.to_string())
            } else {
                None
            };
            Ok((page.into_iter().map(|(_, v)| v.clone()).collect(), next))
        })
    }

    /// `POST /documents/{id}/comments`: any reader.
    #[allow(clippy::too_many_arguments)]
    pub fn add_document_comment(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        text: &str,
        mentions: &[String],
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Read)?;
            let text = check_comment(text)?;
            let mentions = super::doc_notify::check_mentions(mentions)?;
            let count: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM document_comments WHERE document = ?1",
                [id],
                |r| r.get(0),
            )?;
            if count >= MAX_COMMENTS {
                return Err(bad("a document holds at most 2000 comments"));
            }
            let cid = new_id("dc_");
            t.conn.execute(
                "INSERT INTO document_comments (id, document, author, text, created, mentions_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![cid, id, user, text, i(t.now), json!(mentions).to_string()],
            )?;
            super::doc_notify::on_comment(t, ws, &d, &cid, user, &mentions)?;
            let v = load_comment(t.conn, id, &cid)?;
            comment_event(t, ws, id, "created", v.clone())?;
            Ok(v)
        })
    }

    /// `PATCH /documents/{id}/comments/{cid}`: the author edits the text;
    /// the author of the comment and the editors of the document resolve it
    /// or reopen it.
    #[allow(clippy::too_many_arguments)]
    pub fn update_document_comment(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        cid: &str,
        text: Option<&str>,
        resolved: Option<bool>,
        mentions: Option<&[String]>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let d = require(t.conn, ws, user, id, Perm::Read)?;
            let current = load_comment(t.conn, id, cid)?;
            let own = current["author"] == json!(user);
            if text.is_none() && resolved.is_none() && mentions.is_none() {
                return Err(bad("nothing to change"));
            }
            if mentions.is_some() && !own {
                return Err(StoreError::Forbidden(
                    "you may only edit your own comments".into(),
                ));
            }
            if let Some(m) = mentions {
                let m = super::doc_notify::check_mentions(m)?;
                t.conn.execute(
                    "UPDATE document_comments SET mentions_json = ?2 WHERE id = ?1",
                    params![cid, json!(m).to_string()],
                )?;
                super::doc_notify::on_comment_edited(t, ws, &d, cid, user, &m)?;
                if text.is_none() {
                    t.conn.execute(
                        "UPDATE document_comments SET edited = ?2 WHERE id = ?1",
                        params![cid, i(t.now)],
                    )?;
                    let v = load_comment(t.conn, id, cid)?;
                    comment_event(t, ws, id, "edited", v)?;
                }
            }
            if let Some(text) = text {
                if !own {
                    return Err(StoreError::Forbidden(
                        "you may only edit your own comments".into(),
                    ));
                }
                let text = check_comment(text)?;
                t.conn.execute(
                    "UPDATE document_comments SET text = ?2, edited = ?3 WHERE id = ?1",
                    params![cid, text, i(t.now)],
                )?;
                let v = load_comment(t.conn, id, cid)?;
                comment_event(t, ws, id, "edited", v)?;
            }
            if let Some(res) = resolved {
                if !own && permission(t.conn, ws, user, &d)? < Perm::Edit {
                    return Err(StoreError::Forbidden(
                        "only editors resolve other people's comments".into(),
                    ));
                }
                if res != current["resolved"].as_bool().unwrap_or(false) {
                    if res {
                        t.conn.execute(
                            "UPDATE document_comments SET resolved_by = ?2, resolved_at = ?3 WHERE id = ?1",
                            params![cid, user, i(t.now)],
                        )?;
                    } else {
                        t.conn.execute(
                            "UPDATE document_comments SET resolved_by = NULL, resolved_at = NULL WHERE id = ?1",
                            [cid],
                        )?;
                    }
                    let v = load_comment(t.conn, id, cid)?;
                    comment_event(t, ws, id, if res { "resolved" } else { "reopened" }, v)?;
                }
            }
            load_comment(t.conn, id, cid)
        })
    }

    /// `DELETE /documents/{id}/comments/{cid}`: the author only.
    pub fn delete_document_comment(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        cid: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            require(t.conn, ws, user, id, Perm::Read)?;
            let current = load_comment(t.conn, id, cid)?;
            if current["author"] != json!(user) {
                return Err(StoreError::Forbidden(
                    "you may only delete your own comments".into(),
                ));
            }
            t.conn
                .execute("DELETE FROM document_comments WHERE id = ?1", [cid])?;
            super::doc_notify::on_comment_deleted(t.conn, id, cid)?;
            comment_event(t, ws, id, "deleted", json!({ "id": cid, "document": id }))?;
            Ok(())
        })
    }
}
