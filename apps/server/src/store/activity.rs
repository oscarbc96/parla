//! Activity items (protocol 9.60.1): what concerns a user, newest first,
//! bounded per user. Rows hold ids; the message is loaded per viewer when a
//! page or a frame is built, so a lost permission hides the item.

use std::collections::BTreeSet;

use crate::store::db::{Connection, params};
use parla_protocol::Event;
use serde_json::{Value, json};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::mentions::{Recipients, Scan};
use super::notify_settings;
use super::ops::{self, ConvRow, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Items kept per user.
pub const KEEP: i64 = 1000;
pub const TYPES: [&str; 16] = [
    "mention",
    "group_mention",
    "broadcast",
    "thread_reply",
    "reaction",
    "keyword",
    "invite",
    "missed_call",
    "reminder",
    "document_mention",
    "document_comment",
    "list_assigned",
    "list_due",
    "list_comment_mention",
    "list_row_changed",
    "reminder_due",
];

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// Adds one item for `user` and tells them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn add(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    ty: &str,
    conv: &str,
    ts: u64,
    root: Option<u64>,
    actor: Option<&str>,
    detail: Option<&str>,
) -> Result<String> {
    let id = new_id("act_");
    tx.conn.execute(
        "INSERT INTO activity (id, workspace, user, type, conversation, ts, thread_root, actor, detail, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, ws, user, ty, conv, i(ts), root.map(i), actor, detail, i(tx.now)],
    )?;
    tx.conn.execute(
        "DELETE FROM activity WHERE user = ?1 AND seq <=
           (SELECT seq FROM activity WHERE user = ?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2)",
        params![user, KEEP],
    )?;
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "activity_added",
        json!({ "item": id, "user": user }),
    )?;
    Ok(id)
}

fn muted(conn: &Connection, conv: &str, user: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT is_muted FROM conversation_members WHERE conversation = ?1 AND user = ?2",
            params![conv, user],
            |r| r.get(0),
        )
        .unwrap_or(true))
}

/// A message was written: items for the people it concerns.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_post(
    tx: &mut Tx,
    ws: &str,
    row: &ConvRow,
    author: &str,
    ts: u64,
    root: Option<u64>,
    scan: &Scan,
    rec: &Recipients,
) -> Result<Vec<(String, &'static str)>> {
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut items: Vec<(String, &'static str)> = vec![];
    for user in &rec.all {
        if muted(tx.conn, &row.id, user)? {
            continue;
        }
        let ty = if scan.users.contains(user) {
            "mention"
        } else if rec.explicit.contains(user) {
            "group_mention"
        } else if scan.has_broadcast() {
            "broadcast"
        } else {
            let s = notify_settings::load(tx.conn, ws, user)?;
            if !s["keywords"].as_bool().unwrap_or(true) {
                continue;
            }
            "keyword"
        };
        add(tx, ws, user, ty, &row.id, ts, root, Some(author), None)?;
        items.push((user.clone(), ty));
        done.insert(user.clone());
    }
    if let Some(r) = root {
        let mut st = tx.conn.prepare_cached(
            "SELECT f.user FROM thread_followers f
             JOIN conversation_members m ON m.conversation = f.conversation AND m.user = f.user
             WHERE f.conversation = ?1 AND f.root_ts = ?2 AND f.following = 1 AND f.user <> ?3
               AND m.is_muted = 0 LIMIT 500",
        )?;
        let users: Vec<String> = st
            .query_map(params![row.id, i(r), author], |x| x.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        drop(st);
        for user in users {
            if done.contains(&user) {
                continue;
            }
            let s = notify_settings::load(tx.conn, ws, &user)?;
            if !s["thread_replies"].as_bool().unwrap_or(true) {
                continue;
            }
            add(
                tx,
                ws,
                &user,
                "thread_reply",
                &row.id,
                ts,
                root,
                Some(author),
                None,
            )?;
            items.push((user, "thread_reply"));
        }
    }
    Ok(items)
}

/// `user` reacted to a message by someone else.
pub(crate) fn on_reaction(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    user: &str,
    emoji: &str,
) -> Result<()> {
    let author: Option<String> = tx
        .conn
        .query_row(
            "SELECT author FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let Some(author) = author else { return Ok(()) };
    if author == user || muted(tx.conn, conv, &author)? {
        return Ok(());
    }
    add(
        tx,
        ws,
        &author,
        "reaction",
        conv,
        ts,
        None,
        Some(user),
        Some(emoji),
    )
    .map(|_| ())
}

/// `user` was added to `conv` by `actor`.
pub(crate) fn on_invite(tx: &mut Tx, ws: &str, conv: &str, user: &str, actor: &str) -> Result<()> {
    if user == actor {
        return Ok(());
    }
    add(tx, ws, user, "invite", conv, 0, None, Some(actor), None).map(|_| ())
}

/// Whether `user` can still see the document: a member of its conversation,
/// its author or a person it is shared with (one by one or through a
/// conversation), or a member of the conversation of its call. `{d}` names the
/// document id expression, `{u}` the user, `{w}` the workspace.
pub(crate) fn document_visible_sql(d: &str, u: &str, w: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM documents dd WHERE dd.id = {d} AND dd.workspace = {w} AND (
           EXISTS (SELECT 1 FROM conversation_members x
                   WHERE x.conversation = dd.conversation AND x.user = {u})
           OR (dd.conversation IS NULL AND (
                dd.author = {u}
                OR EXISTS (SELECT 1 FROM document_shares s WHERE s.document = dd.id AND (
                     s.user = {u} OR s.conversation IN
                       (SELECT y.conversation FROM conversation_members y WHERE y.user = {u})
                     OR (s.everyone = 1 AND NOT EXISTS (
                           SELECT 1 FROM memberships gm
                           WHERE gm.workspace = dd.workspace AND gm.user = {u} AND gm.role = 'guest'))))
                OR EXISTS (SELECT 1 FROM call_notes n JOIN calls c ON c.id = n.call
                           JOIN conversation_members z ON z.conversation = c.conversation
                             AND z.user = {u}
                           WHERE n.document = dd.id)))))"
    )
}

/// Whether `{u}` can still see the list `{l}` of workspace `{w}`: a member of
/// its conversation, or (for a list of nobody's conversation) its author or a
/// person it is shared with, one by one or through a conversation.
pub(crate) fn list_visible_sql(l: &str, u: &str, w: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM lists ll WHERE ll.id = {l} AND ll.workspace = {w} AND (
           EXISTS (SELECT 1 FROM conversation_members x
                   WHERE x.conversation = ll.conversation AND x.user = {u})
           OR (ll.conversation IS NULL AND (
                ll.author = {u}
                OR EXISTS (SELECT 1 FROM list_shares s WHERE s.list = ll.id AND (
                     s.user = {u} OR s.conversation IN
                       (SELECT y.conversation FROM conversation_members y WHERE y.user = {u})))))))"
    )
}

pub(crate) fn visible_sql() -> &'static str {
    use std::sync::OnceLock;
    static SQL: OnceLock<String> = OnceLock::new();
    SQL.get_or_init(|| {
        format!(
            "FROM activity a
             LEFT JOIN conversation_members cm ON cm.conversation = a.conversation AND cm.user = a.user
             LEFT JOIN messages m ON m.conversation = a.conversation AND m.ts = a.ts
             WHERE a.user = ?1 AND a.workspace = ?2 AND (
               (a.document IS NULL AND a.list IS NULL AND a.reminder IS NULL
                  AND cm.user IS NOT NULL
                  AND (a.ts = 0 OR (m.ts IS NOT NULL AND m.deleted = 0)))
               OR a.reminder IS NOT NULL
               OR (a.document IS NOT NULL AND {})
               OR (a.list IS NOT NULL AND {}))",
            document_visible_sql("a.document", "a.user", "a.workspace"),
            list_visible_sql("a.list", "a.user", "a.workspace")
        )
    })
}

/// An item about a document (a mention in it or a comment on it).
pub(crate) fn add_document(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    ty: &str,
    doc: &str,
    comment: Option<&str>,
    actor: &str,
) -> Result<String> {
    let id = new_id("act_");
    tx.conn.execute(
        "INSERT INTO activity (id, workspace, user, type, conversation, ts, actor, created, document, comment)
         VALUES (?1, ?2, ?3, ?4, '', 0, ?5, ?6, ?7, ?8)",
        params![id, ws, user, ty, actor, i(tx.now), doc, comment],
    )?;
    tx.conn.execute(
        "DELETE FROM activity WHERE user = ?1 AND seq <=
           (SELECT seq FROM activity WHERE user = ?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2)",
        params![user, KEEP],
    )?;
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        "activity_added",
        json!({ "item": id, "user": user }),
    )?;
    Ok(id)
}

/// An item about a list row (an assignment, a due date, a mention in a
/// comment, a change to a followed row).
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_list(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    ty: &str,
    list: &str,
    row: &str,
    comment: Option<&str>,
    actor: Option<&str>,
    detail: Option<&str>,
) -> Result<String> {
    let id = new_id("act_");
    tx.conn.execute(
        "INSERT INTO activity (id, workspace, user, type, conversation, ts, actor, detail, created, comment, list, list_row)
         VALUES (?1, ?2, ?3, ?4, '', 0, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, ws, user, ty, actor, detail, i(tx.now), comment, list, row],
    )?;
    tx.conn.execute(
        "DELETE FROM activity WHERE user = ?1 AND seq <=
           (SELECT seq FROM activity WHERE user = ?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2)",
        params![user, KEEP],
    )?;
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        "activity_added",
        json!({ "item": id, "user": user }),
    )?;
    super::push::on_activity(tx, ws, user, &id)?;
    super::notify::on_activity(tx, ws, user, &id)?;
    Ok(id)
}

/// A reminder of `user` fired: an item of its own, unread until seen, so a
/// person who was away finds it later. `actor` is who set it for them.
pub(crate) fn add_reminder(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    reminder: &str,
    text: &str,
    actor: Option<&str>,
) -> Result<String> {
    let id = new_id("act_");
    tx.conn.execute(
        "INSERT INTO activity (id, workspace, user, type, conversation, ts, actor, detail, created, reminder)
         VALUES (?1, ?2, ?3, 'reminder_due', '', 0, ?4, ?5, ?6, ?7)",
        params![id, ws, user, actor, text, i(tx.now), reminder],
    )?;
    tx.conn.execute(
        "DELETE FROM activity WHERE user = ?1 AND seq <=
           (SELECT seq FROM activity WHERE user = ?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2)",
        params![user, KEEP],
    )?;
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        "activity_added",
        json!({ "item": id, "user": user }),
    )?;
    super::push::on_activity(tx, ws, user, &id)?;
    Ok(id)
}

pub(crate) fn unread_count(conn: &Connection, ws: &str, user: &str) -> Result<u32> {
    Ok(conn.query_row(
        &format!("SELECT COUNT(*) {} AND a.is_read = 0", visible_sql()),
        params![user, ws],
        |r| r.get(0),
    )?)
}

fn item_json(conn: &Connection, viewer: &str, r: &Row) -> Result<Value> {
    let message = if r.ts > 0 {
        ops::load_message(conn, viewer, &r.conversation, r.ts)?
            .map(|m| serde_json::to_value(m).unwrap_or(Value::Null))
    } else {
        None
    };
    let document = match &r.document {
        Some(d) => {
            let title: Option<String> = conn
                .query_row("SELECT title FROM documents WHERE id = ?1", [d], |x| {
                    x.get(0)
                })
                .ok();
            Some(json!({ "id": d, "title": title.unwrap_or_default() }))
        }
        None => None,
    };
    let mut v = json!({
        "id": r.id, "type": r.ty, "created": r.created, "read": r.read,
        "conversation": r.conversation, "ts": r.ts, "thread_root": r.root,
        "actor": r.actor, "detail": r.detail, "message": message,
        "document": document, "comment": r.comment,
    });
    if let Some(l) = &r.list {
        let title: Option<String> = conn
            .query_row("SELECT title FROM lists WHERE id = ?1", [l], |x| x.get(0))
            .ok();
        v["list"] = json!({ "id": l, "title": title.unwrap_or_default() });
        v["row"] = json!(r.list_row);
    }
    if let Some(rem) = &r.reminder {
        v["reminder"] = json!({ "id": rem, "text": r.detail });
    }
    Ok(v)
}

struct Row {
    seq: i64,
    id: String,
    ty: String,
    conversation: String,
    ts: u64,
    root: Option<u64>,
    actor: Option<String>,
    detail: Option<String>,
    created: u64,
    read: bool,
    document: Option<String>,
    comment: Option<String>,
    list: Option<String>,
    list_row: Option<String>,
    reminder: Option<String>,
}

fn row_of(r: &crate::store::db::Row) -> rusqlite::Result<Row> {
    Ok(Row {
        seq: r.get(0)?,
        id: r.get(1)?,
        ty: r.get(2)?,
        conversation: r.get(3)?,
        ts: u(r.get(4)?),
        root: r.get::<_, Option<i64>>(5)?.map(u),
        actor: r.get(6)?,
        detail: r.get(7)?,
        created: u(r.get(8)?),
        read: r.get::<_, i64>(9)? != 0,
        document: r.get(10)?,
        comment: r.get(11)?,
        list: r.get(12)?,
        list_row: r.get(13)?,
        reminder: r.get(14)?,
    })
}

const COLS: &str = "a.seq, a.id, a.type, a.conversation, a.ts, a.thread_root, a.actor, a.detail, a.created, a.is_read, a.document, a.comment, a.list, a.list_row, a.reminder";

pub(crate) fn list(
    conn: &Connection,
    ws: &str,
    user: &str,
    types: &[String],
    unread_only: bool,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Value> {
    ops::require_ws_member(conn, ws, user)?;
    for t in types {
        if !TYPES.contains(&t.as_str()) {
            return Err(bad("unknown activity type"));
        }
    }
    let before: i64 = match cursor {
        None => i64::MAX,
        Some(c) => c.parse().map_err(|_| bad("bad cursor"))?,
    };
    let limit = limit.unwrap_or(30).clamp(1, 100) as usize;
    let mut st = conn.prepare(&format!(
        "SELECT {COLS} {} AND a.seq < ?3 ORDER BY a.seq DESC",
        visible_sql()
    ))?;
    let rows = st.query_map(params![user, ws, before], row_of)?;
    let mut items: Vec<(i64, Value)> = vec![];
    let mut more = false;
    for r in rows {
        let r = r?;
        if (!types.is_empty() && !types.contains(&r.ty)) || (unread_only && r.read) {
            continue;
        }
        if items.len() == limit {
            more = true;
            break;
        }
        items.push((r.seq, item_json(conn, user, &r)?));
    }
    let cursor_out = if more {
        items.last().map(|(s, _)| s.to_string())
    } else {
        None
    };
    Ok(json!({
        "items": items.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "next_cursor": cursor_out,
        "unread": unread_count(conn, ws, user)?,
    }))
}

pub(crate) fn mark(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    ids: &[String],
    all: bool,
    types: &[String],
) -> Result<u32> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let mut changed = 0usize;
    if all {
        for t in types {
            if !TYPES.contains(&t.as_str()) {
                return Err(bad("unknown activity type"));
            }
        }
        let mut st = tx
            .conn
            .prepare("SELECT id, type FROM activity WHERE user = ?1 AND is_read = 0")?;
        let rows: Vec<(String, String)> = st
            .query_map([user], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        drop(st);
        for (id, ty) in rows {
            if types.is_empty() || types.contains(&ty) {
                changed += tx
                    .conn
                    .execute("UPDATE activity SET is_read = 1 WHERE id = ?1", [&id])?;
            }
        }
    } else {
        for id in ids.iter().take(500) {
            changed += tx.conn.execute(
                "UPDATE activity SET is_read = 1 WHERE id = ?1 AND user = ?2 AND is_read = 0",
                params![id, user],
            )?;
        }
    }
    if changed > 0 {
        tx.emit(
            ws,
            None,
            Audience::User(user.to_owned()),
            "activity_read",
            json!({ "user": user, "ids": ids.iter().take(500).collect::<Vec<_>>(), "all": all }),
        )?;
    }
    unread_count(tx.conn, ws, user)
}

/// Frames of the two activity events.
pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    kind: &str,
    payload: &Value,
) -> Result<Option<Event>> {
    if payload["user"].as_str() != Some(viewer) {
        return Ok(None);
    }
    Ok(match kind {
        "activity_added" => {
            let id = payload["item"].as_str().unwrap_or_default();
            let r = conn
                .prepare(&format!("SELECT {COLS} {} AND a.id = ?3", visible_sql()))?
                .query_row(params![viewer, ws, id], row_of)
                .ok();
            match r {
                Some(r) => Some(Event::Unknown(json!({
                    "type": "activity_added",
                    "item": item_json(conn, viewer, &r)?,
                    "unread": unread_count(conn, ws, viewer)?,
                }))),
                None => None,
            }
        }
        "saved_due" => Some(Event::Unknown(json!({
            "type": "saved_due", "conversation": payload["conversation"],
            "ts": payload["ts"], "due": payload["due"],
        }))),
        _ => Some(Event::Unknown(json!({
            "type": "activity_read",
            "ids": payload["ids"], "all": payload["all"],
            "unread": unread_count(conn, ws, viewer)?,
        }))),
    })
}

pub const KIND_SAVED_DUE: &str = "saved_due";

fn due_key(user: &str, conv: &str, ts: u64) -> String {
    format!("saved_due:{user}:{conv}:{ts}")
}

/// Arms (or cancels) the single deadline of a saved item: armed only while
/// the item is open and has a `due`.
pub(crate) fn due_sync(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    changed: bool,
) -> Result<()> {
    let row: Option<(Option<i64>, String)> = tx
        .conn
        .query_row(
            "SELECT due, state FROM saved WHERE user = ?1 AND conversation = ?2 AND ts = ?3",
            params![user, conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let key = due_key(user, conv, ts);
    match row {
        Some((Some(due), state)) if state == "open" => {
            if changed {
                super::jobs::disarm(tx.conn, &key)?;
                super::jobs::arm(
                    tx.conn,
                    KIND_SAVED_DUE,
                    u(due),
                    &json!({ "ws": ws, "user": user, "conv": conv, "ts": ts, "due": due }),
                    &key,
                )?;
                tx.arm_job();
            }
        }
        _ => super::jobs::disarm(tx.conn, &key)?,
    }
    Ok(())
}

pub(crate) fn due_cancel(conn: &Connection, user: &str, conv: &str, ts: u64) -> Result<()> {
    super::jobs::disarm(conn, &due_key(user, conv, ts))
}

/// The job handler: the item is due. Once per `due`; a moved or completed
/// item does nothing.
pub(crate) fn fire_saved_due(tx: &mut Tx, p: &Value) -> Result<bool> {
    let (ws, user, conv) = (
        p["ws"].as_str().unwrap_or_default(),
        p["user"].as_str().unwrap_or_default(),
        p["conv"].as_str().unwrap_or_default(),
    );
    let ts = p["ts"].as_u64().unwrap_or(0);
    let row: Option<(Option<i64>, String)> = tx
        .conn
        .query_row(
            "SELECT due, state FROM saved WHERE user = ?1 AND conversation = ?2 AND ts = ?3",
            params![user, conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let Some((Some(due), state)) = row else {
        return Ok(false);
    };
    if state != "open" || Some(due) != p["due"].as_i64() {
        return Ok(false);
    }
    if u(due) > tx.now {
        super::jobs::arm(tx.conn, KIND_SAVED_DUE, u(due), p, &due_key(user, conv, ts))?;
        return Ok(false);
    }
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "saved_due",
        json!({ "user": user, "conversation": conv, "ts": ts, "due": u(due) }),
    )?;
    if !muted(tx.conn, conv, user)? {
        let id = add(tx, ws, user, "reminder", conv, ts, None, None, None)?;
        super::push::on_activity(tx, ws, user, &id)?;
    }
    Ok(true)
}

impl SqliteStorage {
    pub fn fire_saved_due(&self, p: &Value) -> Result<Committed<bool>> {
        self.write(|t| fire_saved_due(t, p))
    }

    pub fn activity(
        &self,
        ws: &str,
        user: &str,
        types: &[String],
        unread_only: bool,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Value> {
        self.read(|c| list(c, ws, user, types, unread_only, cursor, limit))
    }

    pub fn mark_activity(
        &self,
        ws: &str,
        user: &str,
        ids: &[String],
        all: bool,
        types: &[String],
    ) -> Result<Committed<u32>> {
        self.write(|t| mark(t, ws, user, ids, all, types))
    }
}
