//! Lists (protocol 9.40.5): typed columns, rows and saved views. Sharing and
//! permissions are those of documents (`documents::shared_permission`).

use crate::store::db::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::clock::new_id;
use super::documents::{Perm, shared_permission};
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::search::{Parsed, parse_q};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, EventRow};
use parla_protocol::Event;

mod csv;
pub use csv::{
    KIND_LIST_IMPORT, MAX_BYTES as CSV_MAX_BYTES, SYNC_BYTES as CSV_SYNC_BYTES,
    file_name as csv_file_name, parse as csv_parse,
};

pub const MAX_LISTS: i64 = 1000;
pub const MAX_COLUMNS: usize = 50;
pub const MAX_ROWS: i64 = 5000;
/// Comments on one row.
pub const MAX_ROW_COMMENTS: i64 = 500;
pub const MAX_ROW_BYTES: usize = 20_000;
pub const MAX_VIEWS: usize = 20;
/// Rows one member follows.
pub const MAX_FOLLOWED: i64 = 500;
/// Followers one change to a row tells.
const FOLLOWERS_CAP: i64 = 1000;
/// People one comment may mention.
const MENTIONS_CAP: usize = 20;
/// The job that tells the people of a row that it is due.
pub const KIND_LIST_DUE: &str = "list_due";
const MAX_SHARES: i64 = 100;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn flagged(columns: &Value, flag: &str) -> Option<String> {
    columns
        .as_array()?
        .iter()
        .find(|c| c[flag] == true)
        .and_then(|c| c["id"].as_str().map(str::to_owned))
}

/// The people the person columns of a row name.
fn assignees(columns: &Value, cells: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for c in columns.as_array().into_iter().flatten() {
        let Some(id) = c["id"].as_str() else { continue };
        match c["type"].as_str() {
            Some("person") => out.extend(cells[id].as_str().map(str::to_owned)),
            Some("people") => out.extend(
                cells[id]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned)),
            ),
            _ => {}
        }
    }
    out
}

fn is_done(columns: &Value, cells: &Value) -> bool {
    flagged(columns, "done").is_some_and(|c| cells[c.as_str()] == true)
}

/// The due date of a row, when the list has a due column and the row a date
/// in it.
fn due_date(columns: &Value, cells: &Value) -> Option<String> {
    let col = flagged(columns, "due")?;
    let date = cells[col.as_str()].as_str()?;
    let _: jiff::civil::Date = date.parse().ok()?;
    Some(date.to_owned())
}

/// The hour of the day, in the zone of each person told, at which a due date
/// is announced.
const DUE_HOUR: i8 = 9;

/// When a row is due: 09:00 on its date in the time zone of each person who
/// will be told (the assignees and the followers; their profile zone, else
/// the workspace default, else UTC). One job serves the row, so it is armed at
/// the earliest of those times; the people are those at the time the job is
/// armed or re-checked.
fn due_time(
    conn: &Connection,
    ws: &str,
    row: &str,
    cells: &Value,
    columns: &Value,
    date: &str,
) -> Result<u64> {
    let d: jiff::civil::Date = date.parse().map_err(|_| bad("due is a date"))?;
    let fallback = super::admin::default_tz(conn, ws)?;
    let mut who = assignees(columns, cells);
    who.extend(followers(conn, row)?);
    let mut zones: BTreeSet<Option<String>> = BTreeSet::new();
    for u in &who {
        let tz: Option<String> = conn
            .query_row("SELECT tz FROM users WHERE id = ?1", [u], |r| r.get(0))
            .optional()?
            .flatten();
        zones.insert(tz.or_else(|| fallback.clone()));
    }
    if zones.is_empty() {
        zones.insert(fallback);
    }
    let mut best: Option<u64> = None;
    for z in zones {
        let tz = z
            .as_deref()
            .and_then(|n| jiff::tz::TimeZone::get(n).ok())
            .unwrap_or(jiff::tz::TimeZone::UTC);
        let at = d
            .at(DUE_HOUR, 0, 0, 0)
            .to_zoned_datetime(tz)
            .ok()
            .and_then(|z| u64::try_from(z.timestamp().as_microsecond()).ok());
        if let Some(at) = at {
            best = Some(best.map_or(at, |b| b.min(at)));
        }
    }
    best.ok_or_else(|| bad("due is a date"))
}

fn due_key(row: &str) -> String {
    format!("list_due:{row}")
}

/// The date and time of the job a row needs: none for a row that is done, has
/// no date or was already announced for that date.
fn due_plan(
    conn: &Connection,
    ws: &str,
    columns: &Value,
    row: &str,
    cells: &Value,
) -> Result<Option<(String, u64)>> {
    let Some(date) = due_date(columns, cells) else {
        return Ok(None);
    };
    if is_done(columns, cells) {
        return Ok(None);
    }
    let told: Option<String> = conn
        .query_row(
            "SELECT due_notified FROM list_rows WHERE id = ?1",
            [row],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if told.as_deref() == Some(date.as_str()) {
        return Ok(None);
    }
    let at = due_time(conn, ws, row, cells, columns, &date)?;
    Ok(Some((date, at)))
}

/// One job per row: armed while the row has a due date, is not done and was
/// not announced for that date. A job already armed for the date and time is
/// left alone, so an edit that does not touch the date neither re-arms nor
/// re-runs anything; announcing is recorded per row and date.
fn due_sync(
    tx: &mut Tx,
    ws: &str,
    list: &str,
    columns: &Value,
    row: &str,
    cells: &Value,
) -> Result<()> {
    let Some((date, at)) = due_plan(tx.conn, ws, columns, row, cells)? else {
        return super::jobs::disarm(tx.conn, &due_key(row));
    };
    let armed: Option<(i64, String)> = tx
        .conn
        .query_row(
            "SELECT due, payload_json FROM jobs WHERE dedupe_key = ?1",
            [due_key(row)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((due, payload)) = armed {
        let p: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
        if u64::try_from(due).ok() == Some(at) && p["date"].as_str() == Some(date.as_str()) {
            return Ok(());
        }
    }
    // Replaced, not moved: the payload names the date it is for.
    super::jobs::disarm(tx.conn, &due_key(row))?;
    super::jobs::arm(
        tx.conn,
        KIND_LIST_DUE,
        at,
        &json!({ "ws": ws, "list": list, "row": row, "date": date }),
        &due_key(row),
    )?;
    tx.arm_job();
    Ok(())
}

/// A row that arrives by import: a job for a date still ahead only (an
/// overdue row is never announced).
pub(crate) fn due_on_import(
    conn: &Connection,
    list: &str,
    row: &str,
    cells: &Value,
    now: u64,
) -> Result<()> {
    let (ws, columns): (String, String) = conn.query_row(
        "SELECT workspace, columns_json FROM lists WHERE id = ?1",
        [list],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let columns: Value = serde_json::from_str(&columns).unwrap_or(Value::Null);
    if let Some((date, at)) = due_plan(conn, &ws, &columns, row, cells)?
        && at > now
    {
        super::jobs::arm(
            conn,
            KIND_LIST_DUE,
            at,
            &json!({ "ws": ws, "list": list, "row": row, "date": date }),
            &due_key(row),
        )?;
    }
    Ok(())
}

/// Whether `user` is told about `l`: an active member who can still see it
/// and has not muted its channel.
fn hears(conn: &Connection, ws: &str, l: &ListRow, user: &str) -> Result<bool> {
    if ops::workspace_role(conn, ws, user)?.is_none()
        || super::people::is_deactivated(conn, user)?
        || perm(conn, ws, user, l)? == Perm::None
    {
        return Ok(false);
    }
    if let Some(c) = &l.conversation {
        let muted: Option<bool> = conn
            .query_row(
                "SELECT is_muted FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                params![c, user],
                |r| r.get(0),
            )
            .optional()?;
        if muted == Some(true) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn followers(conn: &Connection, row: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT user FROM list_row_follows WHERE row_id = ?1 ORDER BY created, user LIMIT ?2",
    )?;
    Ok(st
        .query_map(params![row, FOLLOWERS_CAP], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Removes the follows of `user` in lists they cannot read any more; how
/// many went.
fn drop_blind_follows(conn: &Connection, ws: &str, user: &str) -> Result<i64> {
    let lists: Vec<String> = {
        let mut st = conn.prepare("SELECT DISTINCT list FROM list_row_follows WHERE user = ?1")?;
        st.query_map([user], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    let mut gone = 0;
    for l in lists {
        let seen = match load(conn, ws, &l) {
            Ok(row) => perm(conn, ws, user, &row)? != Perm::None,
            Err(_) => false,
        };
        if !seen {
            gone += conn.execute(
                "DELETE FROM list_row_follows WHERE list = ?1 AND user = ?2",
                params![l, user],
            )? as i64;
        }
    }
    Ok(gone)
}

/// What a row write tells: new assignees, the followers, the due job and
/// workflows triggered by the row. `origin` is the workflow run that made the
/// change, so that a workflow is never started by its own edit.
#[allow(clippy::too_many_arguments)]
fn row_saved(
    t: &mut Tx,
    ws: &str,
    l: &ListRow,
    user: &str,
    rid: &str,
    before: &Value,
    after: &Value,
    created: bool,
    origin: Option<(&str, u64)>,
) -> Result<()> {
    let old = assignees(&l.columns, before);
    let mut told: BTreeSet<String> = BTreeSet::new();
    for who in assignees(&l.columns, after).difference(&old) {
        if who != user && hears(t.conn, ws, l, who)? {
            super::activity::add_list(
                t,
                ws,
                who,
                "list_assigned",
                &l.id,
                rid,
                None,
                Some(user),
                None,
            )?;
            told.insert(who.clone());
        }
    }
    if !created {
        for f in followers(t.conn, rid)? {
            if f != user && !told.contains(&f) && hears(t.conn, ws, l, &f)? {
                super::activity::add_list(
                    t,
                    ws,
                    &f,
                    "list_row_changed",
                    &l.id,
                    rid,
                    None,
                    Some(user),
                    Some("updated"),
                )?;
            }
        }
    }
    due_sync(t, ws, &l.id, &l.columns, rid, after)?;
    row_event(
        t,
        ws,
        &l.id,
        rid,
        if created { "created" } else { "updated" },
        user,
        origin,
    )
}

/// The event workflows with a `list_row_changed` trigger read; no client
/// receives it.
fn row_event(
    t: &mut Tx,
    ws: &str,
    list: &str,
    row: &str,
    change: &str,
    by: &str,
    origin: Option<(&str, u64)>,
) -> Result<()> {
    t.emit(
        ws,
        None,
        Audience::Workspace,
        "list_row_changed",
        json!({
            "list": list, "row": row, "change": change, "by": by,
            "wf": origin.map(|o| o.0), "wf_depth": origin.map(|o| o.1),
        }),
    )
}

struct ListRow {
    id: String,
    uuid: String,
    title: String,
    conversation: Option<String>,
    author: String,
    created: u64,
    updated: u64,
    revision: u64,
    columns: Value,
    views: Value,
    row_count: i64,
}

const COLS: &str = "id, title, conversation, author, created, updated, revision, columns_json, views_json, row_count, uuid";

fn row_of(r: &crate::store::db::Row) -> rusqlite::Result<ListRow> {
    let cj: String = r.get(7)?;
    let vj: String = r.get(8)?;
    Ok(ListRow {
        id: r.get(0)?,
        uuid: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
        title: r.get(1)?,
        conversation: r.get(2)?,
        author: r.get(3)?,
        created: u(r.get(4)?),
        updated: u(r.get(5)?),
        revision: u(r.get(6)?),
        columns: serde_json::from_str(&cj).unwrap_or(json!([])),
        views: serde_json::from_str(&vj).unwrap_or(json!([])),
        row_count: r.get(9)?,
    })
}

fn load(conn: &Connection, ws: &str, id: &str) -> Result<ListRow> {
    conn.query_row(
        &format!("SELECT {COLS} FROM lists WHERE id = ?1 AND workspace = ?2"),
        [id, ws],
        row_of,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("list".into()))
}

fn perm(conn: &Connection, ws: &str, user: &str, l: &ListRow) -> Result<Perm> {
    shared_permission(
        conn,
        ws,
        user,
        l.conversation.as_deref(),
        &l.author,
        ("list_shares", "list"),
        &l.id,
    )
}

fn require(conn: &Connection, ws: &str, user: &str, id: &str, need: Perm) -> Result<ListRow> {
    ops::require_ws_member(conn, ws, user)?;
    let l = load(conn, ws, id)?;
    let have = perm(conn, ws, user, &l)?;
    if have == Perm::None {
        return Err(StoreError::NotFound("list".into()));
    }
    if have < need {
        return Err(StoreError::Forbidden("you may only read this list".into()));
    }
    Ok(l)
}

/// The list with this uuid, when `viewer` can read it: workspace, id, title
/// and row count.
pub(crate) fn by_uuid(
    conn: &Connection,
    viewer: &str,
    uuid: &str,
) -> Result<Option<(String, String, String)>> {
    Ok(card_of(conn, viewer, uuid)?.map(|c| (c.0, c.1, c.2)))
}

/// Like [`by_uuid`] with the row count, for the card of a link.
pub(crate) fn card_of(
    conn: &Connection,
    viewer: &str,
    uuid: &str,
) -> Result<Option<(String, String, String, i64)>> {
    let ws: Option<String> = conn
        .query_row("SELECT workspace FROM lists WHERE uuid = ?1", [uuid], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(ws) = ws else { return Ok(None) };
    let id: String =
        conn.query_row("SELECT id FROM lists WHERE uuid = ?1", [uuid], |r| r.get(0))?;
    let l = load(conn, &ws, &id)?;
    if perm(conn, &ws, viewer, &l)? == Perm::None {
        return Ok(None);
    }
    Ok(Some((ws, l.id, l.title, l.row_count)))
}

/// `Ok` when `user` can read the list `id`.
pub(crate) fn require_read(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<()> {
    require(conn, ws, user, id, Perm::Read).map(|_| ())
}

fn is_admin(conn: &Connection, ws: &str, user: &str) -> Result<bool> {
    Ok(matches!(
        ops::workspace_role(conn, ws, user)?.as_deref(),
        Some("owner" | "admin")
    ))
}

fn summary(conn: &Connection, ws: &str, viewer: &str, l: &ListRow) -> Result<Value> {
    Ok(json!({
        "id": l.id, "uuid": l.uuid, "title": l.title, "conversation": l.conversation, "author": l.author,
        "created": l.created, "updated": l.updated, "revision": l.revision,
        "columns": l.columns, "views": l.views, "row_count": l.row_count,
        "can_edit": perm(conn, ws, viewer, l)? >= Perm::Edit,
    }))
}

fn readers(conn: &Connection, ws: &str, l: &ListRow) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT x.user FROM (
           SELECT cm.user AS user FROM conversation_members cm WHERE cm.conversation = ?3
           UNION SELECT s.user FROM list_shares s WHERE s.list = ?2 AND s.user IS NOT NULL
           UNION SELECT cm.user FROM list_shares s
                 JOIN conversation_members cm ON cm.conversation = s.conversation
                 WHERE s.list = ?2
           UNION SELECT ?4 WHERE ?3 IS NULL
         ) x
         JOIN memberships m ON m.workspace = ?1 AND m.user = x.user
         JOIN users u ON u.id = x.user AND u.deactivated = 0
         GROUP BY x.user",
    )?;
    let all: Vec<String> = st
        .query_map(params![ws, l.id, l.conversation, l.author], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let mut out = vec![];
    for user in all {
        if perm(conn, ws, &user, l)? != Perm::None {
            out.push(user);
        }
    }
    Ok(out)
}

fn changed(tx: &mut Tx, ws: &str, id: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "list_updated",
        json!({ "list": id }),
    )
}

fn removed(tx: &mut Tx, ws: &str, id: &str, to: &[String]) -> Result<()> {
    if to.is_empty() {
        return Ok(());
    }
    // Whoever lost the list stops following its rows.
    for u in to {
        tx.conn.execute(
            "DELETE FROM list_row_follows WHERE list = ?1 AND user = ?2",
            params![id, u],
        )?;
    }
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "list_removed",
        json!({ "list": id, "to": to }),
    )
}

/// Frames of `list_updated`, `list_removed` and `list_row_comment`.
pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    row: &EventRow,
) -> Result<Option<Event>> {
    let id = row.payload["list"].as_str().unwrap_or_default();
    if row.kind == "list_row_comment" {
        let Ok(l) = load(conn, ws, id) else {
            return Ok(None);
        };
        if perm(conn, ws, viewer, &l)? == Perm::None {
            return Ok(None);
        }
        let mut v = row.payload.clone();
        v["type"] = json!("list_row_comment");
        return Ok(Some(Event::Unknown(v)));
    }
    if row.kind == "list_removed" {
        let to = row.payload["to"].as_array().cloned().unwrap_or_default();
        return Ok(to
            .iter()
            .any(|t| t == viewer)
            .then(|| Event::Unknown(json!({ "type": "list_removed", "list": id }))));
    }
    let Ok(l) = load(conn, ws, id) else {
        return Ok(None);
    };
    if perm(conn, ws, viewer, &l)? == Perm::None {
        return Ok(None);
    }
    let mut v = json!({ "type": "list_updated" });
    v["list"] = summary(conn, ws, viewer, &l)?;
    Ok(Some(Event::Unknown(v)))
}

pub(crate) fn delete_rows(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM jobs WHERE dedupe_key IN (SELECT 'list_due:' || id FROM list_rows WHERE list = ?1)",
        [id],
    )?;
    conn.execute("DELETE FROM list_row_follows WHERE list = ?1", [id])?;
    conn.execute(
        "DELETE FROM list_rows_fts WHERE rowid IN (SELECT rowid FROM list_rows WHERE list = ?1)",
        [id],
    )?;
    conn.execute(
        "DELETE FROM lists_fts WHERE rowid = (SELECT rowid FROM lists WHERE id = ?1)",
        [id],
    )?;
    conn.execute("DELETE FROM list_row_comments WHERE list = ?1", [id])?;
    conn.execute("DELETE FROM list_card_order WHERE list = ?1", [id])?;
    conn.execute("DELETE FROM list_rows WHERE list = ?1", [id])?;
    conn.execute("DELETE FROM list_shares WHERE list = ?1", [id])?;
    conn.execute("DELETE FROM lists WHERE id = ?1", [id])?;
    Ok(())
}

/// `user` left or was removed from `conv`.
pub(crate) fn on_member_dropped(tx: &mut Tx, ws: &str, conv: &str, user: &str) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = tx.conn.prepare_cached(
            "SELECT id FROM lists WHERE conversation = ?1
             UNION SELECT list FROM list_shares WHERE conversation = ?1",
        )?;
        st.query_map([conv], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        let Ok(l) = load(tx.conn, ws, &id) else {
            continue;
        };
        if perm(tx.conn, ws, user, &l)? == Perm::None {
            removed(tx, ws, &id, &[user.to_owned()])?;
        }
    }
    Ok(())
}

/// `conv` is about to be deleted.
pub(crate) fn on_conversation_deleting(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = tx
            .conn
            .prepare_cached("SELECT id FROM lists WHERE conversation = ?1")?;
        st.query_map([conv], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        let l = load(tx.conn, ws, &id)?;
        let to = readers(tx.conn, ws, &l)?;
        delete_rows(tx.conn, &id)?;
        removed(tx, ws, &id, &to)?;
    }
    tx.conn
        .execute("DELETE FROM list_shares WHERE conversation = ?1", [conv])?;
    Ok(())
}

// ------------------------------------------------------------ validation

fn check_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        return Err(bad("title is 1 to 200 characters"));
    }
    Ok(t.to_owned())
}

const TYPES: &[&str] = &[
    "text",
    "number",
    "date",
    "person",
    "select",
    "checkbox",
    "link",
    "multi_select",
    "people",
    "email",
    "phone",
    "rating",
    "file",
    "conversation",
    "created_by",
    "created",
    "updated_by",
    "updated",
];

/// Columns whose cells the server fills in from the row itself.
pub(crate) fn is_auto(ty: &str) -> bool {
    matches!(ty, "created_by" | "created" | "updated_by" | "updated")
}

/// The SQL that reads an automatic column from `list_rows`.
fn auto_expr(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "created" => "created",
        "updated" => "updated",
        "created_by" => "COALESCE(created_by, updated_by)",
        "updated_by" => "updated_by",
        _ => return None,
    })
}

/// Most people in one `people` cell and files in one `file` cell.
const MAX_PEOPLE_CELL: usize = 50;
const MAX_FILES_CELL: usize = 10;

/// Normalises columns: generates missing ids, checks names, types, options.
fn check_columns(cols: &Value) -> Result<Value> {
    let arr = cols
        .as_array()
        .ok_or_else(|| bad("columns must be a list"))?;
    if arr.len() > MAX_COLUMNS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_COLUMNS} columns"
        )));
    }
    let mut out: Vec<Value> = vec![];
    let mut seen = std::collections::BTreeSet::new();
    let mut next = 1;
    for c in arr {
        let name = c["name"].as_str().map(str::trim).unwrap_or_default();
        if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
            return Err(bad("a column name is 1 to 60 characters"));
        }
        let ty = c["type"].as_str().unwrap_or_default();
        if !TYPES.contains(&ty) {
            return Err(bad(
                "a column type is text, number, date, person, select, checkbox, link, multi_select, people, email, phone, rating, file, conversation, created_by, created, updated_by or updated",
            ));
        }
        let id = match c["id"].as_str() {
            Some(id) if !id.is_empty() => {
                if id.len() > 20
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                {
                    return Err(bad("a column id is up to 20 characters of a-z, 0-9 and _"));
                }
                id.to_owned()
            }
            _ => loop {
                let id = format!("c{next}");
                next += 1;
                if !arr.iter().any(|x| x["id"] == id.as_str()) {
                    break id;
                }
            },
        };
        if !seen.insert(id.clone()) {
            return Err(bad("column ids must differ"));
        }
        let mut col = json!({ "id": id, "name": name, "type": ty });
        for (flag, only) in [("due", "date"), ("done", "checkbox")] {
            match c.get(flag) {
                None | Some(Value::Null) | Some(Value::Bool(false)) => {}
                Some(Value::Bool(true)) if ty == only => {
                    col[flag] = json!(true);
                }
                Some(_) => {
                    return Err(bad(&format!("{flag} is true on a {only} column only")));
                }
            }
        }
        if ty == "select" || ty == "multi_select" {
            let opts = c["options"]
                .as_array()
                .ok_or_else(|| bad("a select column needs options"))?;
            let texts: Vec<&str> = opts.iter().filter_map(Value::as_str).collect();
            let distinct: std::collections::BTreeSet<&&str> = texts.iter().collect();
            if texts.len() != opts.len()
                || texts.is_empty()
                || texts.len() > 50
                || distinct.len() != texts.len()
                || texts
                    .iter()
                    .any(|t| t.is_empty() || t.chars().count() > 100)
            {
                return Err(bad("select options are 1 to 50 distinct texts"));
            }
            col["options"] = json!(texts);
        }
        out.push(col);
    }
    for flag in ["due", "done"] {
        if out.iter().filter(|c| c[flag] == true).count() > 1 {
            return Err(bad(&format!("at most one column is the {flag} column")));
        }
    }
    Ok(Value::Array(out))
}

/// Whether `s` looks like one mailbox: text, one `@`, a dotted domain.
fn email_ok(s: &str) -> bool {
    if s.len() > 254 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && !domain.contains('@')
        && domain.contains('.')
        && domain.split('.').all(|l| !l.is_empty())
}

/// A phone number: digits with spaces, dots, dashes and brackets, a leading
/// `+` allowed, 5 to 15 digits.
fn phone_ok(s: &str) -> bool {
    let body = s.strip_prefix('+').unwrap_or(s);
    let digits = body.chars().filter(char::is_ascii_digit).count();
    s.len() <= 40
        && (5..=15).contains(&digits)
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '.' | '-' | '(' | ')'))
}

/// The strings of a non-empty array of at most `max` distinct strings.
fn distinct_strings(v: &Value, max: usize) -> Option<Vec<&str>> {
    let a = v.as_array()?;
    if a.is_empty() || a.len() > max {
        return None;
    }
    let out: Vec<&str> = a.iter().map(Value::as_str).collect::<Option<_>>()?;
    let set: BTreeSet<&&str> = out.iter().collect();
    (set.len() == out.len()).then_some(out)
}

/// Checks a cell against its column. With `writer`, references are also
/// checked against that person's access: a file they can see, a conversation
/// they can read. Without it (a column retyped) only the shape counts.
fn check_cell(
    conn: &Connection,
    ws: &str,
    writer: Option<&str>,
    col: &Value,
    v: &Value,
) -> Result<()> {
    let ok = match col["type"].as_str().unwrap_or_default() {
        "text" => v.as_str().is_some_and(|s| s.chars().count() <= 2000),
        "number" => v.as_f64().is_some_and(f64::is_finite),
        "date" => v.as_str().is_some_and(|s| {
            let b = s.as_bytes();
            b.len() == 10
                && b[4] == b'-'
                && b[7] == b'-'
                && s.chars().filter(|c| c.is_ascii_digit()).count() == 8
                && s[5..7].parse::<u32>().is_ok_and(|m| (1..=12).contains(&m))
                && s[8..].parse::<u32>().is_ok_and(|d| (1..=31).contains(&d))
        }),
        "person" => match v.as_str() {
            Some(id) => ops::workspace_role(conn, ws, id)?.is_some(),
            None => false,
        },
        "select" => v.as_str().is_some_and(|s| {
            col["options"]
                .as_array()
                .is_some_and(|o| o.iter().any(|x| x == s))
        }),
        "multi_select" => {
            let opts = col["options"].as_array().cloned().unwrap_or_default();
            distinct_strings(v, opts.len())
                .is_some_and(|xs| xs.iter().all(|x| opts.iter().any(|o| o == *x)))
        }
        "people" => match distinct_strings(v, MAX_PEOPLE_CELL) {
            Some(ids) => {
                let mut all = true;
                for id in ids {
                    if ops::workspace_role(conn, ws, id)?.is_none() {
                        all = false;
                        break;
                    }
                }
                all
            }
            None => false,
        },
        "checkbox" => v.is_boolean(),
        "link" => v.as_str().is_some_and(|s| {
            s.len() <= 2000
                && !s.contains(' ')
                && (s.starts_with("http://") || s.starts_with("https://"))
        }),
        "email" => v.as_str().is_some_and(email_ok),
        "phone" => v.as_str().is_some_and(phone_ok),
        "rating" => v.as_i64().is_some_and(|n| (1..=5).contains(&n)),
        "file" => match distinct_strings(v, MAX_FILES_CELL) {
            Some(ids) => {
                let mut all = true;
                if let Some(w) = writer {
                    for id in ids {
                        if !file_seen(conn, ws, w, id) {
                            all = false;
                            break;
                        }
                    }
                }
                all
            }
            None => false,
        },
        "conversation" => match v.as_str() {
            Some(c) => match writer {
                Some(w) => ops::require_read(conn, ws, w, c).is_ok(),
                None => !c.is_empty() && c.len() <= 64,
            },
            None => false,
        },
        // Filled in by the server, never written.
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(bad("a cell does not fit its column"))
    }
}

/// Whether `user` can see the live file `id` of workspace `ws`.
fn file_seen(conn: &Connection, ws: &str, user: &str, id: &str) -> bool {
    super::files::visible(conn, ws, user, id).is_ok_and(|f| !f.deleted)
}

fn merge_cells(
    conn: &Connection,
    ws: &str,
    writer: &str,
    columns: &Value,
    cur: &Value,
    patch: &Value,
) -> Result<(Value, String)> {
    let patch = patch
        .as_object()
        .ok_or_else(|| bad("cells must be an object"))?;
    let mut cells: Map<String, Value> = cur.as_object().cloned().unwrap_or_default();
    let cols = columns.as_array().cloned().unwrap_or_default();
    for (k, v) in patch {
        let col = cols
            .iter()
            .find(|c| c["id"] == k.as_str())
            .ok_or_else(|| bad("a cell names an unknown column"))?;
        if v.is_null() {
            cells.remove(k);
        } else {
            check_cell(conn, ws, Some(writer), col, v)?;
            cells.insert(k.clone(), v.clone());
        }
    }
    let json = Value::Object(cells);
    if json.to_string().len() > MAX_ROW_BYTES {
        return Err(StoreError::TooLarge(
            "a row holds at most 20000 bytes".into(),
        ));
    }
    let mut body = vec![];
    for c in &cols {
        let cell = &json[c["id"].as_str().unwrap_or_default()];
        match c["type"].as_str() {
            Some("text" | "select" | "link" | "email" | "phone") => {
                if let Some(s) = cell.as_str() {
                    body.push(s.to_owned());
                }
            }
            Some("multi_select") => body.extend(
                cell.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(str::to_owned)),
            ),
            _ => {}
        }
    }
    Ok((json, body.join(" ")))
}

pub(crate) fn index_row(conn: &Connection, id: &str, body: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM list_rows_fts WHERE rowid = (SELECT rowid FROM list_rows WHERE id = ?1)",
        [id],
    )?;
    conn.execute(
        "INSERT INTO list_rows_fts (rowid, body) VALUES ((SELECT rowid FROM list_rows WHERE id = ?1), ?2)",
        [id, body],
    )?;
    Ok(())
}

pub(crate) fn index_list(conn: &Connection, id: &str, title: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM lists_fts WHERE rowid = (SELECT rowid FROM lists WHERE id = ?1)",
        [id],
    )?;
    conn.execute(
        "INSERT INTO lists_fts (rowid, title) VALUES ((SELECT rowid FROM lists WHERE id = ?1), ?2)",
        [id, title],
    )?;
    Ok(())
}

fn row_json(conn: &Connection, id: &str) -> Result<Value> {
    conn.query_row(
        "SELECT id, list, cells_json, revision, created, updated, updated_by,
                (SELECT COUNT(*) FROM list_row_comments c WHERE c.row_id = list_rows.id),
                COALESCE(created_by, updated_by)
         FROM list_rows WHERE id = ?1",
        [id],
        |r| {
            let c: String = r.get(2)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?, "list": r.get::<_, String>(1)?,
                "cells": serde_json::from_str::<Value>(&c).unwrap_or(json!({})),
                "revision": r.get::<_, i64>(3)?, "created": r.get::<_, i64>(4)?,
                "updated": r.get::<_, i64>(5)?, "updated_by": r.get::<_, String>(6)?,
                "comment_count": r.get::<_, i64>(7)?,
                "created_by": r.get::<_, String>(8)?,
            }))
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("row".into()))
}

/// The SQL expression of a column's value in `list_rows`: the cell, or for an
/// automatic column the row's own field. `col` is a known column id.
fn cell_expr(l: &ListRow, col: &str) -> String {
    let ty = l
        .columns
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["id"] == col)
        .and_then(|c| c["type"].as_str())
        .unwrap_or_default();
    match auto_expr(ty) {
        Some(e) => e.to_owned(),
        None => format!("json_extract(cells_json, '$.{col}')"),
    }
}

/// What one reader may see of the references in rows: the files and
/// conversations they have access to, each looked up once per request.
struct Seen<'a> {
    conn: &'a Connection<'a>,
    ws: &'a str,
    viewer: &'a str,
    files: HashMap<String, bool>,
    convs: HashMap<String, bool>,
}

impl<'a> Seen<'a> {
    fn new(conn: &'a Connection<'a>, ws: &'a str, viewer: &'a str) -> Self {
        Self {
            conn,
            ws,
            viewer,
            files: HashMap::new(),
            convs: HashMap::new(),
        }
    }

    fn file(&mut self, id: &str) -> bool {
        let (c, ws, v) = (self.conn, self.ws, self.viewer);
        *self
            .files
            .entry(id.to_owned())
            .or_insert_with(|| file_seen(c, ws, v, id))
    }

    fn conv(&mut self, id: &str) -> bool {
        let (c, ws, v) = (self.conn, self.ws, self.viewer);
        *self
            .convs
            .entry(id.to_owned())
            .or_insert_with(|| ops::require_read(c, ws, v, id).is_ok())
    }
}

/// The row as `seen` reads it: the cells of file and conversation columns
/// keep only what the reader has access to (nothing at all of a cell with
/// nothing left), and the automatic columns hold their values.
fn present(l: &ListRow, seen: &mut Seen, row: &mut Value) {
    for col in l.columns.as_array().into_iter().flatten() {
        let (Some(id), Some(ty)) = (col["id"].as_str(), col["type"].as_str()) else {
            continue;
        };
        let value = match ty {
            "file" => {
                let ids: Vec<Value> = row["cells"][id]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|f| f.as_str().is_some_and(|f| seen.file(f)))
                    .cloned()
                    .collect();
                (!ids.is_empty()).then_some(Value::Array(ids))
            }
            "conversation" => row["cells"][id]
                .as_str()
                .filter(|c| seen.conv(c))
                .map(|c| json!(c)),
            "created" => Some(row["created"].clone()),
            "updated" => Some(row["updated"].clone()),
            "created_by" => Some(row["created_by"].clone()),
            "updated_by" => Some(row["updated_by"].clone()),
            _ => continue,
        };
        match (value, row["cells"].as_object_mut()) {
            (Some(v), Some(cells)) => {
                cells.insert(id.to_owned(), v);
            }
            (None, Some(cells)) => {
                cells.remove(id);
            }
            _ => {}
        }
    }
}

/// [`row_json`] as `viewer` may see it.
fn row_view(conn: &Connection, ws: &str, viewer: &str, l: &ListRow, id: &str) -> Result<Value> {
    let mut v = row_json(conn, id)?;
    present(l, &mut Seen::new(conn, ws, viewer), &mut v);
    Ok(v)
}

fn touch(tx: &mut Tx, ws: &str, l: &ListRow, user: &str, revision: bool) -> Result<()> {
    tx.conn.execute(
        "UPDATE lists SET updated = ?2, updated_by = ?3, revision = revision + ?4,
           row_count = (SELECT COUNT(*) FROM list_rows WHERE list = ?1) WHERE id = ?1",
        params![l.id, i(tx.now), user, i64::from(revision)],
    )?;
    changed(tx, ws, &l.id)
}

/// What a row edit came to.
pub enum RowSaved {
    Row(Value),
    Conflict(u64),
}

/// What a column replace came to.
pub enum ColsSaved {
    List(Value),
    Conflict(u64),
}

/// The type of the column `id`, when the list has it.
fn type_of<'a>(cols: &'a Value, id: &Value) -> Option<&'a str> {
    cols.as_array()?
        .iter()
        .find(|x| x["id"] == *id)
        .and_then(|x| x["type"].as_str())
}

/// The layout of a stored view: `table` unless it says `board`.
fn is_board(v: &Value) -> bool {
    v["layout"] == "board"
}

fn view_ok(v: &Value, cols: &Value) -> Result<()> {
    let known = |c: &Value| {
        cols.as_array()
            .is_some_and(|a| a.iter().any(|x| x["id"] == *c))
    };
    match v["layout"].as_str() {
        None | Some("table") => {
            if !v["group_by"].is_null() {
                return Err(bad("only a board view groups its cards"));
            }
        }
        Some("board") => {
            if !matches!(type_of(cols, &v["group_by"]), Some("select" | "person")) {
                return Err(bad("a board groups by a select or person column"));
            }
        }
        Some(_) => return Err(bad("a view layout is table or board")),
    }
    if !v["layout"].is_null() && !v["layout"].is_string() {
        return Err(bad("a view layout is table or board"));
    }
    if !v["sort"].is_null()
        && (!known(&v["sort"]["column"])
            || !matches!(v["sort"]["dir"].as_str(), Some("asc" | "desc")))
    {
        return Err(bad("a view sort names a column and asc or desc"));
    }
    if !v["filter"].is_null() {
        let f = v["filter"]
            .as_array()
            .ok_or_else(|| bad("filter must be a list"))?;
        if f.len() > 10 {
            return Err(bad("a view has at most 10 filters"));
        }
        for x in f {
            if !known(&x["column"])
                || !matches!(
                    x["op"].as_str(),
                    Some("eq" | "neq" | "contains" | "empty" | "not_empty")
                )
            {
                return Err(bad("a view filter names a column and an op"));
            }
        }
    }
    Ok(())
}

/// Most cards of one group an order may name.
const MAX_ORDER_ROWS: usize = 1000;

/// The board view `view` of the list, or the refusal.
fn board_of(l: &ListRow, view: &str) -> Result<Value> {
    let v = l
        .views
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["id"] == view)
        .ok_or_else(|| StoreError::NotFound("view".into()))?;
    if !is_board(v) {
        return Err(bad("only a board view has an order of cards"));
    }
    Ok(v.clone())
}

/// The group a row's cell puts it in: the option or person, or `""`.
fn group_of(cells: &Value, col: &str) -> String {
    cells[col].as_str().unwrap_or_default().to_owned()
}

/// The stored order, by group, of the rows that are still in that group.
fn order_json(conn: &Connection, list: &str, view: &str, v: &Value) -> Result<Value> {
    let col = v["group_by"].as_str().unwrap_or_default();
    let mut st = conn.prepare_cached(
        "SELECT o.group_key, o.row_id, r.cells_json FROM list_card_order o
         JOIN list_rows r ON r.id = o.row_id
         WHERE o.list = ?1 AND o.view_id = ?2 ORDER BY o.group_key, o.pos, o.row_id",
    )?;
    let rows: Vec<(String, String, String)> = st
        .query_map([list, view], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, row, cj) in rows {
        let cells: Value = serde_json::from_str(&cj).unwrap_or(json!({}));
        if group_of(&cells, col) == key {
            groups.entry(key).or_default().push(row);
        }
    }
    Ok(json!({ "groups": groups }))
}

impl SqliteStorage {
    pub fn create_list(
        &self,
        ws: &str,
        user: &str,
        title: &str,
        conv: Option<&str>,
        columns: Option<&Value>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let title = check_title(title)?;
            let cols = check_columns(columns.unwrap_or(&json!([])))?;
            let n: i64 = t.conn.query_row("SELECT COUNT(*) FROM lists WHERE workspace = ?1", [ws], |r| r.get(0))?;
            if n >= MAX_LISTS {
                return Err(StoreError::TooLarge(format!("at most {MAX_LISTS} lists")));
            }
            if let Some(c) = conv {
                let row = ops::require_member(t.conn, ws, user, c)?;
                if row.archived {
                    return Err(StoreError::Conflict("the conversation is archived".into()));
                }
            }
            let id = new_id("lst_");
            t.conn.execute(
                "INSERT INTO lists (id, workspace, title, conversation, author, created, updated, updated_by, revision, columns_json, views_json, uuid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?5, 1, ?7, '[]', ?8)",
                params![id, ws, title, conv, user, i(t.now), cols.to_string(), new_id("lu_")],
            )?;
            index_list(t.conn, &id, &title)?;
            changed(t, ws, &id)?;
            let l = load(t.conn, ws, &id)?;
            summary(t.conn, ws, user, &l)
        })
    }

    pub fn get_list(&self, ws: &str, user: &str, id: &str) -> Result<Value> {
        self.read(|c| {
            let l = require(c, ws, user, id, Perm::Read)?;
            summary(c, ws, user, &l)
        })
    }

    pub fn list_lists(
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
            let (cond, args): (&str, Vec<String>) = match scope {
                "mine" => ("workspace = ?1 AND author = ?2", vec![ws.into(), user.into()]),
                "shared" => (
                    "workspace = ?1 AND conversation IS NULL AND author <> ?2 AND (
                       EXISTS(SELECT 1 FROM list_shares s WHERE s.list = lists.id AND s.user = ?2)
                       OR EXISTS(SELECT 1 FROM list_shares s JOIN conversation_members cm
                                 ON cm.conversation = s.conversation AND cm.user = ?2 WHERE s.list = lists.id))",
                    vec![ws.into(), user.into()],
                ),
                "conversation" => {
                    let conv = conv.ok_or_else(|| bad("conversation is required"))?;
                    ops::require_read(c, ws, user, conv)?;
                    (
                        "workspace = ?1 AND (conversation = ?2 OR EXISTS(SELECT 1 FROM list_shares s WHERE s.list = lists.id AND s.conversation = ?2))",
                        vec![ws.into(), conv.into()],
                    )
                }
                _ => return Err(bad("scope is mine, shared or conversation")),
            };
            let skip: usize = cursor.map_or(Ok(0), |c| c.parse().map_err(|_| bad("cursor is not valid")))?;
            let n = limit.unwrap_or(50).clamp(1, 200) as usize;
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM lists WHERE {cond} ORDER BY updated DESC, id DESC LIMIT {} OFFSET {skip}",
                n + 1
            ))?;
            let mut rows: Vec<ListRow> = st
                .query_map(crate::store::db::params_from_iter(args), row_of)?
                .collect::<std::result::Result<_, _>>()?;
            let next = (rows.len() > n).then(|| (skip + n).to_string());
            rows.truncate(n);
            let mut items = vec![];
            for l in &rows {
                if perm(c, ws, user, l)? != Perm::None {
                    items.push(summary(c, ws, user, l)?);
                }
            }
            Ok((items, next))
        })
    }

    pub fn rename_list(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        title: &str,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            let title = check_title(title)?;
            t.conn.execute(
                "UPDATE lists SET title = ?2 WHERE id = ?1",
                params![id, title],
            )?;
            index_list(t.conn, id, &title)?;
            touch(t, ws, &l, user, false)?;
            summary(t.conn, ws, user, &load(t.conn, ws, id)?)
        })
    }

    pub fn delete_list(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let l = load(t.conn, ws, id)?;
            let can_see = perm(t.conn, ws, user, &l)? != Perm::None;
            let admin = admin_ok && is_admin(t.conn, ws, user)?;
            if !can_see && !admin {
                return Err(StoreError::NotFound("list".into()));
            }
            if l.author != user && !admin {
                return Err(StoreError::Forbidden(
                    "only the author or an admin may delete it".into(),
                ));
            }
            let to = readers(t.conn, ws, &l)?;
            delete_rows(t.conn, id)?;
            removed(t, ws, id, &to)
        })
    }

    pub fn put_list_columns(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        revision: u64,
        columns: &Value,
    ) -> Result<Committed<ColsSaved>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            if l.revision != revision {
                return Ok(ColsSaved::Conflict(l.revision));
            }
            let cols = check_columns(columns)?;
            t.conn.execute(
                "UPDATE lists SET columns_json = ?2 WHERE id = ?1",
                params![id, cols.to_string()],
            )?;
            // A column dropped loses its cells; a retyped column keeps only cells that still fit.
            let ids: Vec<String> = cols
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                .collect();
            let rows: Vec<(String, String)> = {
                let mut st = t
                    .conn
                    .prepare("SELECT id, cells_json FROM list_rows WHERE list = ?1")?;
                st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for (rid, cj) in rows {
                let cur: Value = serde_json::from_str(&cj).unwrap_or(json!({}));
                let mut kept = Map::new();
                for (k, v) in cur.as_object().cloned().unwrap_or_default() {
                    if ids.contains(&k)
                        && let Some(col) = cols
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|c| c["id"] == k.as_str())
                        && check_cell(t.conn, ws, None, col, &v).is_ok()
                    {
                        kept.insert(k, v);
                    }
                }
                let (j, body) =
                    merge_cells(t.conn, ws, user, &cols, &Value::Object(kept), &json!({}))?;
                t.conn.execute(
                    "UPDATE list_rows SET cells_json = ?2, body = ?3 WHERE id = ?1",
                    params![rid, j.to_string(), body],
                )?;
                index_row(t.conn, &rid, &body)?;
                due_sync(t, ws, id, &cols, &rid, &j)?;
            }
            // Views naming dropped columns go.
            let (views, dropped): (Vec<Value>, Vec<Value>) = l
                .views
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .partition(|v| view_ok(v, &cols).is_ok());
            for v in dropped {
                t.conn.execute(
                    "DELETE FROM list_card_order WHERE list = ?1 AND view_id = ?2",
                    params![id, v["id"].as_str().unwrap_or_default()],
                )?;
            }
            t.conn.execute(
                "UPDATE lists SET views_json = ?2 WHERE id = ?1",
                params![id, Value::Array(views).to_string()],
            )?;
            touch(t, ws, &l, user, true)?;
            Ok(ColsSaved::List(summary(
                t.conn,
                ws,
                user,
                &load(t.conn, ws, id)?,
            )?))
        })
    }

    pub fn put_list_view(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        view: &str,
        spec: &Value,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            if view.is_empty()
                || view.len() > 20
                || !view
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(bad("a view id is up to 20 letters, digits, - and _"));
            }
            let name = spec["name"].as_str().map(str::trim).unwrap_or_default();
            if name.is_empty() || name.chars().count() > 60 {
                return Err(bad("a view name is 1 to 60 characters"));
            }
            view_ok(spec, &l.columns)?;
            let mut v = json!({
                "id": view, "name": name,
                "layout": if is_board(spec) { "board" } else { "table" },
            });
            if is_board(spec) {
                v["group_by"] = spec["group_by"].clone();
            }
            if !spec["sort"].is_null() {
                v["sort"] = spec["sort"].clone();
            }
            if !spec["filter"].is_null() {
                v["filter"] = spec["filter"].clone();
            }
            let mut views = l.views.as_array().cloned().unwrap_or_default();
            match views.iter().position(|x| x["id"] == view) {
                Some(p) => views[p] = v,
                None => {
                    if views.len() >= MAX_VIEWS {
                        return Err(StoreError::TooLarge(format!("at most {MAX_VIEWS} views")));
                    }
                    views.push(v);
                }
            }
            t.conn.execute(
                "UPDATE lists SET views_json = ?2 WHERE id = ?1",
                params![id, Value::Array(views).to_string()],
            )?;
            touch(t, ws, &l, user, false)?;
            summary(t.conn, ws, user, &load(t.conn, ws, id)?)
        })
    }

    /// `GET /lists/{id}/views/{view}/order`: the stored order of the cards of
    /// a board, by group.
    pub fn get_list_view_order(&self, ws: &str, user: &str, id: &str, view: &str) -> Result<Value> {
        self.read(|c| {
            let l = require(c, ws, user, id, Perm::Read)?;
            let v = board_of(&l, view)?;
            order_json(c, id, view, &v)
        })
    }

    /// `PUT /lists/{id}/views/{view}/order`: sets the order of the cards of
    /// one group (`None` is the group of rows with no value). An empty list
    /// forgets it.
    pub fn put_list_view_order(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        view: &str,
        group: Option<&str>,
        rows: &[String],
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            let v = board_of(&l, view)?;
            let key = group.unwrap_or_default();
            if rows.len() > MAX_ORDER_ROWS {
                return Err(StoreError::TooLarge(format!(
                    "at most {MAX_ORDER_ROWS} cards in a group"
                )));
            }
            let col = v["group_by"].as_str().unwrap_or_default();
            match (type_of(&l.columns, &v["group_by"]), key) {
                (_, "") => {}
                (Some("select"), k) => {
                    let col = l.columns.as_array().into_iter().flatten().find(|c| c["id"] == col);
                    if !col.is_some_and(|c| c["options"].as_array().is_some_and(|o| o.iter().any(|x| x == key))) {
                        return Err(bad("the group is not one of the options"));
                    }
                    let _ = k;
                }
                (Some("person"), k) => {
                    if ops::workspace_role(t.conn, ws, k)?.is_none() {
                        return Err(bad("the group is not a member"));
                    }
                }
                _ => return Err(bad("the view has no such group")),
            }
            let mut seen = BTreeSet::new();
            for r in rows {
                if !seen.insert(r.as_str()) {
                    return Err(bad("a card is listed twice"));
                }
                let cj: Option<String> = t
                    .conn
                    .query_row(
                        "SELECT cells_json FROM list_rows WHERE id = ?1 AND list = ?2",
                        [r.as_str(), id],
                        |x| x.get(0),
                    )
                    .optional()?;
                let cells: Value = serde_json::from_str(&cj.ok_or_else(|| bad("a card is not a row of the list"))?)
                    .unwrap_or(json!({}));
                if group_of(&cells, col) != key {
                    return Err(bad("a card is not in that group"));
                }
            }
            t.conn.execute(
                "DELETE FROM list_card_order WHERE list = ?1 AND view_id = ?2 AND group_key = ?3",
                [id, view, key],
            )?;
            for (pos, r) in rows.iter().enumerate() {
                t.conn.execute(
                    "DELETE FROM list_card_order WHERE list = ?1 AND view_id = ?2 AND row_id = ?3",
                    [id, view, r.as_str()],
                )?;
                t.conn.execute(
                    "INSERT INTO list_card_order (list, view_id, group_key, row_id, pos) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, view, key, r, pos as i64],
                )?;
            }
            touch(t, ws, &l, user, false)?;
            order_json(t.conn, id, view, &v)
        })
    }

    pub fn delete_list_view(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        view: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            let mut views = l.views.as_array().cloned().unwrap_or_default();
            let before = views.len();
            views.retain(|x| x["id"] != view);
            if views.len() == before {
                return Err(StoreError::NotFound("view".into()));
            }
            t.conn.execute(
                "DELETE FROM list_card_order WHERE list = ?1 AND view_id = ?2",
                [id, view],
            )?;
            t.conn.execute(
                "UPDATE lists SET views_json = ?2 WHERE id = ?1",
                params![id, Value::Array(views).to_string()],
            )?;
            touch(t, ws, &l, user, false)
        })
    }

    pub fn create_list_row(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        cells: &Value,
    ) -> Result<Committed<Value>> {
        self.create_list_row_by(ws, user, id, cells, None)
    }

    /// [`create_list_row`](Self::create_list_row) for a workflow run
    /// (`origin` is the workflow and the depth of its run).
    pub fn create_list_row_by(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        cells: &Value,
        origin: Option<(&str, u64)>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            if l.row_count >= MAX_ROWS {
                return Err(StoreError::TooLarge(format!("at most {MAX_ROWS} rows")));
            }
            let (j, body) = merge_cells(t.conn, ws, user, &l.columns, &json!({}), cells)?;
            let rid = new_id("row_");
            t.conn.execute(
                "INSERT INTO list_rows (id, list, cells_json, body, revision, created, updated, updated_by, created_by)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5, ?6, ?6)",
                params![rid, id, j.to_string(), body, i(t.now), user],
            )?;
            index_row(t.conn, &rid, &body)?;
            touch(t, ws, &l, user, false)?;
            row_saved(t, ws, &l, user, &rid, &json!({}), &j, true, origin)?;
            row_view(t.conn, ws, user, &l, &rid)
        })
    }

    /// The `update_list_row` step: merges `cells` into the row as it is now
    /// (no revision check), with the owner's edit right on the list.
    pub fn wf_patch_list_row(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
        cells: &Value,
        origin: Option<(&str, u64)>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            let cj: String = t
                .conn
                .query_row(
                    "SELECT cells_json FROM list_rows WHERE id = ?1 AND list = ?2",
                    [row, id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("row".into()))?;
            let cur: Value = serde_json::from_str(&cj).unwrap_or(json!({}));
            let (j, body) = merge_cells(t.conn, ws, user, &l.columns, &cur, cells)?;
            t.conn.execute(
                "UPDATE list_rows SET cells_json = ?2, body = ?3, revision = revision + 1, updated = ?4, updated_by = ?5 WHERE id = ?1",
                params![row, j.to_string(), body, i(t.now), user],
            )?;
            index_row(t.conn, row, &body)?;
            touch(t, ws, &l, user, false)?;
            row_saved(t, ws, &l, user, row, &cur, &j, false, origin)?;
            Ok(())
        })
    }

    pub fn patch_list_row(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
        revision: u64,
        cells: &Value,
    ) -> Result<Committed<RowSaved>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            let (cj, rev): (String, i64) = t
                .conn
                .query_row("SELECT cells_json, revision FROM list_rows WHERE id = ?1 AND list = ?2", [row, id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
                .ok_or_else(|| StoreError::NotFound("row".into()))?;
            if u(rev) != revision {
                return Ok(RowSaved::Conflict(u(rev)));
            }
            let cur: Value = serde_json::from_str(&cj).unwrap_or(json!({}));
            let (j, body) = merge_cells(t.conn, ws, user, &l.columns, &cur, cells)?;
            t.conn.execute(
                "UPDATE list_rows SET cells_json = ?2, body = ?3, revision = revision + 1, updated = ?4, updated_by = ?5 WHERE id = ?1",
                params![row, j.to_string(), body, i(t.now), user],
            )?;
            index_row(t.conn, row, &body)?;
            touch(t, ws, &l, user, false)?;
            row_saved(t, ws, &l, user, row, &cur, &j, false, None)?;
            Ok(RowSaved::Row(row_view(t.conn, ws, user, &l, row)?))
        })
    }

    pub fn delete_list_row(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Edit)?;
            t.conn.execute(
                "DELETE FROM list_rows_fts WHERE rowid = (SELECT rowid FROM list_rows WHERE id = ?1 AND list = ?2)",
                [row, id],
            )?;
            let n = t.conn.execute("DELETE FROM list_rows WHERE id = ?1 AND list = ?2", [row, id])?;
            if n == 0 {
                return Err(StoreError::NotFound("row".into()));
            }
            t.conn
                .execute("DELETE FROM list_row_comments WHERE row_id = ?1", [row])?;
            t.conn
                .execute("DELETE FROM list_card_order WHERE row_id = ?1", [row])?;
            super::jobs::disarm(t.conn, &due_key(row))?;
            for f in followers(t.conn, row)? {
                if f != user && hears(t.conn, ws, &l, &f)? {
                    super::activity::add_list(
                        t, ws, &f, "list_row_changed", id, row, None, Some(user), Some("deleted"),
                    )?;
                }
            }
            t.conn
                .execute("DELETE FROM list_row_follows WHERE row_id = ?1", [row])?;
            row_event(t, ws, id, row, "deleted", user, None)?;
            touch(t, ws, &l, user, false)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_list_rows(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        sort: Option<&str>,
        dir: Option<&str>,
        filter: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            let l = require(c, ws, user, id, Perm::Read)?;
            let known = |col: &str| {
                l.columns
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x["id"] == col))
            };
            let mut args: Vec<rusqlite::types::Value> = vec![id.to_owned().into()];
            let mut cond = String::from("list = ?1");
            if let Some(f) = filter {
                let (col, val) = f
                    .split_once(':')
                    .ok_or_else(|| bad("filter is column:value"))?;
                if !known(col) {
                    return Err(bad("filter names an unknown column"));
                }
                cond.push_str(&format!(" AND CAST({} AS TEXT) = ?2", cell_expr(&l, col)));
                args.push(val.to_owned().into());
            }
            let order = match sort {
                Some(col) => {
                    if !known(col) {
                        return Err(bad("sort names an unknown column"));
                    }
                    let d = match dir {
                        None | Some("asc") => "ASC",
                        Some("desc") => "DESC",
                        Some(_) => return Err(bad("dir is asc or desc")),
                    };
                    let e = cell_expr(&l, col);
                    format!("{e} IS NULL, {e} {d}, created, id")
                }
                None => "created, id".to_owned(),
            };
            let skip: usize =
                cursor.map_or(Ok(0), |c| c.parse().map_err(|_| bad("cursor is not valid")))?;
            let n = limit.unwrap_or(50).clamp(1, 200) as usize;
            let mut st = c.prepare(&format!(
                "SELECT id FROM list_rows WHERE {cond} ORDER BY {order} LIMIT {} OFFSET {skip}",
                n + 1
            ))?;
            let mut ids: Vec<String> = st
                .query_map(crate::store::db::params_from_iter(args), |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            let next = (ids.len() > n).then(|| (skip + n).to_string());
            ids.truncate(n);
            let mut items = ids
                .iter()
                .map(|r| row_json(c, r))
                .collect::<Result<Vec<_>>>()?;
            let mut seen = Seen::new(c, ws, user);
            for v in &mut items {
                present(&l, &mut seen, v);
                v["following"] = json!(c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM list_row_follows WHERE row_id = ?1 AND user = ?2)",
                    params![v["id"].as_str().unwrap_or_default(), user],
                    |r| r.get::<_, bool>(0),
                )?);
            }
            Ok((items, next))
        })
    }

    pub fn list_list_shares(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        admin_ok: bool,
    ) -> Result<Vec<Value>> {
        self.read(|c| {
            let l = require(c, ws, user, id, Perm::Read)?;
            if l.author != user && !(admin_ok && is_admin(c, ws, user)?) {
                return Err(StoreError::Forbidden("only the author or an admin sees the shares".into()));
            }
            let mut st = c.prepare("SELECT id, user, conversation, permission FROM list_shares WHERE list = ?1 ORDER BY created, id")?;
            Ok(st
                .query_map([id], |r| Ok(json!({ "id": r.get::<_, String>(0)?, "user": r.get::<_, Option<String>>(1)?, "conversation": r.get::<_, Option<String>>(2)?, "permission": r.get::<_, String>(3)? })))?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Adds or changes a share; `true` when new.
    #[allow(clippy::too_many_arguments)]
    pub fn share_list(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        target_user: Option<&str>,
        target_conv: Option<&str>,
        permission: &str,
        admin_ok: bool,
    ) -> Result<Committed<(Value, bool)>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Read)?;
            if l.author != user && !(admin_ok && is_admin(t.conn, ws, user)?) {
                return Err(StoreError::Forbidden("only the author or an admin shares it".into()));
            }
            if l.conversation.is_some() {
                return Err(bad("a channel list follows its conversation"));
            }
            if !matches!(permission, "read" | "edit") {
                return Err(bad("permission is read or edit"));
            }
            match (target_user, target_conv) {
                (Some(u2), None) => {
                    let ok = ops::workspace_role(t.conn, ws, u2)?.is_some() && !super::people::is_deactivated(t.conn, u2)?;
                    if !ok {
                        return Err(bad("user is not an active member"));
                    }
                }
                (None, Some(c)) => {
                    ops::require_member(t.conn, ws, user, c)?;
                }
                _ => return Err(bad("name one user or one conversation")),
            }
            let existing: Option<String> = t
                .conn
                .query_row("SELECT id FROM list_shares WHERE list = ?1 AND (user = ?2 OR conversation = ?3)", params![id, target_user, target_conv], |r| r.get(0))
                .optional()?;
            let (sid, new) = match existing {
                Some(sid) => {
                    t.conn.execute("UPDATE list_shares SET permission = ?2 WHERE id = ?1", [&sid, permission])?;
                    (sid, false)
                }
                None => {
                    let n: i64 = t.conn.query_row("SELECT COUNT(*) FROM list_shares WHERE list = ?1", [id], |r| r.get(0))?;
                    if n >= MAX_SHARES {
                        return Err(StoreError::TooLarge(format!("at most {MAX_SHARES} shares")));
                    }
                    let sid = new_id("shr_");
                    t.conn.execute(
                        "INSERT INTO list_shares (id, list, user, conversation, permission, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![sid, id, target_user, target_conv, permission, i(t.now)],
                    )?;
                    (sid, true)
                }
            };
            changed(t, ws, id)?;
            let v = t.conn.query_row(
                "SELECT id, user, conversation, permission FROM list_shares WHERE id = ?1",
                [&sid],
                |r| Ok(json!({ "id": r.get::<_, String>(0)?, "user": r.get::<_, Option<String>>(1)?, "conversation": r.get::<_, Option<String>>(2)?, "permission": r.get::<_, String>(3)? })),
            )?;
            Ok((v, new))
        })
    }

    pub fn unshare_list(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        share: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Read)?;
            if l.author != user && !(admin_ok && is_admin(t.conn, ws, user)?) {
                return Err(StoreError::Forbidden(
                    "only the author or an admin unshares it".into(),
                ));
            }
            let (u2, c2): (Option<String>, Option<String>) = t
                .conn
                .query_row(
                    "SELECT user, conversation FROM list_shares WHERE id = ?1 AND list = ?2",
                    [share, id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("share".into()))?;
            let affected: Vec<String> = match (&u2, &c2) {
                (Some(u3), _) => vec![u3.clone()],
                (_, Some(c)) => ops::conversation_audience(t.conn, c)?,
                _ => vec![],
            };
            t.conn
                .execute("DELETE FROM list_shares WHERE id = ?1", [share])?;
            let mut to = vec![];
            for a in affected {
                if perm(t.conn, ws, &a, &l)? == Perm::None {
                    to.push(a);
                }
            }
            removed(t, ws, id, &to)?;
            changed(t, ws, id)
        })
    }

    pub fn search_lists(
        &self,
        ws: &str,
        user: &str,
        q: &str,
        limit: Option<u32>,
    ) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let Parsed::Expr(expr) = parse_q(q)? else {
                return Ok(vec![]);
            };
            let n = limit.unwrap_or(25).clamp(1, 100) as usize;
            let mut out: Vec<Value> = vec![];
            let pg = c.is_postgres();
            let expr = if pg { super::fts::tsquery(&expr) } else { expr };
            let mut st = c.prepare(if pg {
                "SELECT l.id FROM lists_fts JOIN lists l ON l.rowid = lists_fts.rowid,
                        (SELECT to_tsquery('simple', ?1) AS q) qq
                 WHERE lists_fts.tsv @@ qq.q AND l.workspace = ?2
                 ORDER BY ts_rank_cd(lists_fts.tsv, qq.q) DESC, l.id LIMIT 200"
            } else {
                "SELECT l.id FROM lists_fts JOIN lists l ON l.rowid = lists_fts.rowid
                 WHERE lists_fts MATCH ?1 AND l.workspace = ?2 ORDER BY bm25(lists_fts), l.id LIMIT 200"
            })?;
            let ids: Vec<String> = st.query_map(params![expr, ws], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
            for id in ids {
                let l = load(c, ws, &id)?;
                if perm(c, ws, user, &l)? != Perm::None {
                    out.push(json!({ "list": summary(c, ws, user, &l)?, "snippet": l.title }));
                }
            }
            let pg_rows = format!(
                "SELECT r.id, r.list, {} FROM list_rows_fts
                 JOIN list_rows r ON r.rowid = list_rows_fts.rowid JOIN lists l ON l.id = r.list,
                      (SELECT to_tsquery('simple', ?1) AS q) qq
                 WHERE list_rows_fts.tsv @@ qq.q AND l.workspace = ?2
                 ORDER BY ts_rank_cd(list_rows_fts.tsv, qq.q) DESC, r.id LIMIT 500",
                super::fts::plain_headline("list_rows_fts.body", "qq.q")
            );
            let mut st = c.prepare(if pg {
                pg_rows.as_str()
            } else {
                "SELECT r.id, r.list, snippet(list_rows_fts, 0, '', '', '…', 16) FROM list_rows_fts
                 JOIN list_rows r ON r.rowid = list_rows_fts.rowid JOIN lists l ON l.id = r.list
                 WHERE list_rows_fts MATCH ?1 AND l.workspace = ?2 ORDER BY bm25(list_rows_fts), r.id LIMIT 500"
            })?;
            let rows: Vec<(String, String, String)> = st
                .query_map(params![expr, ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<std::result::Result<_, _>>()?;
            for (rid, lid, snip) in rows {
                let l = load(c, ws, &lid)?;
                if perm(c, ws, user, &l)? != Perm::None {
                    out.push(json!({ "list": summary(c, ws, user, &l)?, "row": row_view(c, ws, user, &l, &rid)?, "snippet": snip }));
                }
            }
            out.truncate(n);
            Ok(out)
        })
    }
}

// ---------------------------------------------------------------- comments

const COMMENT_COLS: &str = "seq, id, list, row_id, author, text, created, edited, content_json";

fn comment_row(r: &crate::store::db::Row) -> rusqlite::Result<(i64, Value)> {
    let mut v = json!({
        "id": r.get::<_, String>(1)?, "list": r.get::<_, String>(2)?,
        "row": r.get::<_, String>(3)?, "author": r.get::<_, String>(4)?,
        "text": r.get::<_, String>(5)?, "created": u(r.get(6)?),
    });
    if let Some(e) = r.get::<_, Option<i64>>(7)? {
        v["edited"] = json!(u(e));
    }
    if let Some(c) = r.get::<_, Option<String>>(8)?
        && let Ok(c) = serde_json::from_str::<Value>(&c)
    {
        v["content"] = c;
    }
    Ok((r.get(0)?, v))
}

fn load_comment(conn: &Connection, list: &str, row: &str, id: &str) -> Result<Value> {
    conn.query_row(
        &format!(
            "SELECT {COMMENT_COLS} FROM list_row_comments WHERE id = ?1 AND list = ?2 AND row_id = ?3"
        ),
        [id, list, row],
        comment_row,
    )
    .optional()?
    .map(|(_, v)| v)
    .ok_or_else(|| StoreError::NotFound("comment".into()))
}

fn require_row(conn: &Connection, list: &str, row: &str) -> Result<()> {
    conn.query_row(
        "SELECT 1 FROM list_rows WHERE id = ?1 AND list = ?2",
        [row, list],
        |_| Ok(()),
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("row".into()))
}

fn comment_event(
    tx: &mut Tx,
    ws: &str,
    list: &str,
    row: &str,
    action: &str,
    comment: Value,
) -> Result<()> {
    let count: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM list_row_comments WHERE row_id = ?1",
        [row],
        |r| r.get(0),
    )?;
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "list_row_comment",
        json!({
            "list": list, "row": row, "action": action,
            "comment": comment, "comment_count": count,
        }),
    )
}

impl SqliteStorage {
    /// `GET /lists/{id}/rows/{row}/comments`: oldest first, readers only.
    pub fn list_row_comments(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        self.read(|c| {
            require(c, ws, user, id, Perm::Read)?;
            require_row(c, id, row)?;
            let n = limit.unwrap_or(50).clamp(1, 200) as usize;
            let after: i64 = match cursor {
                Some(c) => c.parse().map_err(|_| bad("cursor is not valid"))?,
                None => 0,
            };
            let mut st = c.prepare(&format!(
                "SELECT {COMMENT_COLS} FROM list_row_comments
                 WHERE row_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3"
            ))?;
            let rows: Vec<(i64, Value)> = st
                .query_map(params![row, after, (n + 1) as i64], comment_row)?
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

    /// `POST /lists/{id}/rows/{row}/comments`: any reader.
    pub fn add_list_row_comment(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
        text: Option<&str>,
        content: Option<&Value>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            let l = require(t.conn, ws, user, id, Perm::Read)?;
            require_row(t.conn, id, row)?;
            // Mentions come from `user` inlines of a content, as in a message.
            let (text, content, named) = match (text, content) {
                (Some(x), None) => (super::documents::check_comment(x)?, None, BTreeSet::new()),
                (None, Some(c)) => {
                    let parsed: parla_protocol::Content = serde_json::from_value(c.clone())
                        .map_err(|_| bad("content is not valid"))?;
                    if parsed.blocks.is_empty() || parsed.blocks.len() > 50 {
                        return Err(bad("content has 1 to 50 blocks"));
                    }
                    let plain = super::content::plain_text(&parsed);
                    let text = super::documents::check_comment(&plain)?;
                    let named = super::mentions::scan(&parsed).users;
                    (text, Some(serde_json::to_string(&parsed)?), named)
                }
                _ => return Err(bad("give text or content, not both")),
            };
            let count: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM list_row_comments WHERE row_id = ?1",
                [row],
                |r| r.get(0),
            )?;
            if count >= MAX_ROW_COMMENTS {
                return Err(bad("a row holds at most 500 comments"));
            }
            let cid = new_id("lrc_");
            t.conn.execute(
                "INSERT INTO list_row_comments (id, list, row_id, author, text, created, content_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![cid, id, row, user, text, i(t.now), content],
            )?;
            let v = load_comment(t.conn, id, row, &cid)?;
            comment_event(t, ws, id, row, "created", v.clone())?;
            for who in named.iter().take(MENTIONS_CAP) {
                if who != user && hears(t.conn, ws, &l, who)? {
                    super::activity::add_list(
                        t, ws, who, "list_comment_mention", id, row, Some(&cid), Some(user), None,
                    )?;
                }
            }
            Ok(v)
        })
    }

    /// `PATCH /lists/{id}/rows/{row}/comments/{cid}`: the author only.
    pub fn update_list_row_comment(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
        cid: &str,
        text: &str,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            require(t.conn, ws, user, id, Perm::Read)?;
            let current = load_comment(t.conn, id, row, cid)?;
            if current["author"] != json!(user) {
                return Err(StoreError::Forbidden(
                    "you may only edit your own comments".into(),
                ));
            }
            let text = super::documents::check_comment(text)?;
            t.conn.execute(
                "UPDATE list_row_comments SET text = ?2, edited = ?3, content_json = NULL WHERE id = ?1",
                params![cid, text, i(t.now)],
            )?;
            let v = load_comment(t.conn, id, row, cid)?;
            comment_event(t, ws, id, row, "edited", v.clone())?;
            Ok(v)
        })
    }

    /// `DELETE /lists/{id}/rows/{row}/comments/{cid}`: the author, or an
    /// admin whose token carries the admin scope (`admin_ok`).
    pub fn delete_list_row_comment(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
        cid: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let l = load(t.conn, ws, id)?;
            let admin = admin_ok && is_admin(t.conn, ws, user)?;
            if perm(t.conn, ws, user, &l)? == Perm::None && !admin {
                return Err(StoreError::NotFound("list".into()));
            }
            require_row(t.conn, id, row)?;
            let current = load_comment(t.conn, id, row, cid)?;
            if current["author"] != json!(user) && !admin {
                return Err(StoreError::Forbidden(
                    "only the author or an admin may delete it".into(),
                ));
            }
            t.conn
                .execute("DELETE FROM list_row_comments WHERE id = ?1", [cid])?;
            comment_event(
                t,
                ws,
                id,
                row,
                "deleted",
                json!({ "id": cid, "list": id, "row": row }),
            )?;
            Ok(())
        })
    }
}

impl SqliteStorage {
    /// `PUT /lists/{id}/rows/{row}/follow`: idempotent; a member follows at
    /// most [`MAX_FOLLOWED`] rows.
    pub fn follow_list_row(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            require(t.conn, ws, user, id, Perm::Read)?;
            require_row(t.conn, id, row)?;
            let already: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM list_row_follows WHERE row_id = ?1 AND user = ?2)",
                params![row, user],
                |r| r.get(0),
            )?;
            if already {
                return Ok(());
            }
            let mut n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM list_row_follows WHERE user = ?1",
                [user],
                |r| r.get(0),
            )?;
            if n >= MAX_FOLLOWED {
                // Follows of lists the person can no longer read do not count.
                n -= drop_blind_follows(t.conn, ws, user)?;
            }
            if n >= MAX_FOLLOWED {
                return Err(StoreError::TooLarge(format!(
                    "you may follow at most {MAX_FOLLOWED} rows"
                )));
            }
            t.conn.execute(
                "INSERT INTO list_row_follows (workspace, list, row_id, user, created) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![ws, id, row, user, i(t.now)],
            )?;
            Ok(())
        })
    }

    /// `DELETE /lists/{id}/rows/{row}/follow`: never needs the right to read
    /// the list (a person who lost it may still drop what they follow).
    pub fn unfollow_list_row(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        row: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            t.conn.execute(
                "DELETE FROM list_row_follows WHERE row_id = ?1 AND user = ?2 AND list = ?3",
                params![row, user, id],
            )?;
            Ok(())
        })
    }

    /// Rows `user` follows (tests read it).
    pub fn list_follow_count(&self, user: &str) -> Result<i64> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM list_row_follows WHERE user = ?1",
                [user],
                |r| r.get(0),
            )?)
        })
    }

    pub fn fire_list_due(&self, p: &Value) -> Result<Committed<bool>> {
        self.write(|t| fire_list_due(t, p))
    }
}

/// The job handler: a row is due. Once per date; a moved, done or deleted row
/// does nothing.
pub(crate) fn fire_list_due(tx: &mut Tx, p: &Value) -> Result<bool> {
    let (ws, list, row) = (
        p["ws"].as_str().unwrap_or_default(),
        p["list"].as_str().unwrap_or_default(),
        p["row"].as_str().unwrap_or_default(),
    );
    let Ok(l) = load(tx.conn, ws, list) else {
        return Ok(false);
    };
    let cj: Option<String> = tx
        .conn
        .query_row(
            "SELECT cells_json FROM list_rows WHERE id = ?1 AND list = ?2",
            [row, list],
            |r| r.get(0),
        )
        .optional()?;
    let Some(cj) = cj else { return Ok(false) };
    let cells: Value = serde_json::from_str(&cj).unwrap_or(json!({}));
    let Some(date) = due_date(&l.columns, &cells) else {
        return Ok(false);
    };
    if is_done(&l.columns, &cells) || p["date"].as_str() != Some(date.as_str()) {
        return Ok(false);
    }
    let told: Option<String> = tx
        .conn
        .query_row(
            "SELECT due_notified FROM list_rows WHERE id = ?1",
            [row],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if told.as_deref() == Some(date.as_str()) {
        return Ok(false);
    }
    if due_time(tx.conn, ws, row, &cells, &l.columns, &date)? > tx.now {
        // The people changed since the job was armed: wait for the new time.
        due_sync(tx, ws, list, &l.columns, row, &cells)?;
        return Ok(false);
    }
    tx.conn.execute(
        "UPDATE list_rows SET due_notified = ?2 WHERE id = ?1",
        params![row, date],
    )?;
    let mut who = assignees(&l.columns, &cells);
    who.extend(followers(tx.conn, row)?);
    for u in who {
        if hears(tx.conn, ws, &l, &u)? {
            super::activity::add_list(tx, ws, &u, "list_due", list, row, None, None, None)?;
        }
    }
    Ok(true)
}
