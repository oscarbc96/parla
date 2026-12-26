//! Lists the user keeps (P 9.4): pins, bookmarks, saved for later
//! and custom emoji. Every mutation runs in one write transaction and
//! appends its events there; events hold ids only.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{
    Bookmark, CreateBookmark, CreateEmoji, Emoji, Message, MessageKind, Micros, Page,
    PatchBookmark, Pin, PutSaved, SavedItem, SavedState,
};
use serde_json::json;

use super::clock::new_id;
use super::convs::{self, Part};
use super::error::{Result, StoreError};
use super::files;
use super::ops::{self, Tx, i, u};
use super::reactions::validate_emoji;
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Pins per conversation.
pub const MAX_PINS: i64 = 100;
/// Bookmarks per conversation.
pub const MAX_BOOKMARKS: i64 = 100;
/// Saved items per user.
pub const MAX_SAVED: i64 = 1000;
/// Largest custom emoji image, bytes.
pub const EMOJI_MAX_BYTES: u64 = 256 * 1024;
/// Largest custom emoji image, pixels per side.
pub const EMOJI_MAX_SIDE: u32 = 512;

fn bad(msg: &str) -> StoreError {
    StoreError::InvalidRequest(msg.to_owned())
}

fn archived() -> StoreError {
    StoreError::Conflict("the conversation is archived".into())
}

fn page_size(asked: Option<u32>) -> usize {
    asked.unwrap_or(50).clamp(1, 200) as usize
}

/// Sets `flags`: which of `msgs` (all in `conv`) are pinned, and saved by
/// `viewer`. Two statements for any number of messages.
pub(crate) fn fill_flags(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    msgs: &mut [Message],
) -> Result<()> {
    let live = || msgs.iter().filter(|m| m.kind != MessageKind::Deleted);
    let (Some(lo), Some(hi)) = (live().map(|m| m.ts).min(), live().map(|m| m.ts).max()) else {
        return Ok(());
    };
    let mut pinned = std::collections::HashSet::new();
    let mut st = conn
        .prepare_cached("SELECT ts FROM pins WHERE conversation = ?1 AND ts BETWEEN ?2 AND ?3")?;
    for r in st.query_map(params![conv, i(lo), i(hi)], |r| r.get::<_, i64>(0))? {
        pinned.insert(u(r?));
    }
    let mut saved = std::collections::HashSet::new();
    let mut st = conn.prepare_cached(
        "SELECT ts FROM saved WHERE user = ?1 AND conversation = ?2 AND ts BETWEEN ?3 AND ?4",
    )?;
    for r in st.query_map(params![viewer, conv, i(lo), i(hi)], |r| r.get::<_, i64>(0))? {
        saved.insert(u(r?));
    }
    for m in msgs.iter_mut() {
        m.pinned = pinned.contains(&m.ts);
        m.saved = saved.contains(&m.ts);
    }
    Ok(())
}

/// A message is about to be removed: its pin and everyone's saved item go.
/// With `announce`, the conversation hears `pins_changed` and each owner
/// `saved_changed`.
pub(crate) fn on_message_deleting(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    announce: bool,
) -> Result<()> {
    let pins = tx.conn.execute(
        "DELETE FROM pins WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts)],
    )?;
    let mut st = tx
        .conn
        .prepare_cached("SELECT user FROM saved WHERE conversation = ?1 AND ts = ?2")?;
    let owners: Vec<String> = st
        .query_map(params![conv, i(ts)], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    tx.conn.execute(
        "DELETE FROM saved WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts)],
    )?;
    if announce {
        if pins > 0 {
            pins_changed(tx, ws, conv)?;
        }
        for o in owners {
            saved_changed(tx, ws, &o)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- pins

fn pins_changed(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "pins_changed",
        json!({ "conversation": conv }),
    )
}

/// Tells the conversation that message `ts` changed.
pub(crate) fn message_updated(tx: &mut Tx, ws: &str, conv: &str, ts: u64) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_updated",
        json!({ "conversation": conv, "ts": ts }),
    )
}

pub(crate) fn pin(tx: &mut Tx, ws: &str, user: &str, conv: &str, ts: u64) -> Result<()> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(archived());
    }
    let found: Option<(String, bool)> = tx
        .conn
        .query_row(
            "SELECT kind, deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match found {
        None | Some((_, true)) => return Err(StoreError::NotFound("message".into())),
        Some((kind, _)) if kind != "user" && kind != "webhook" => {
            return Err(bad("only user messages can be pinned"));
        }
        _ => {}
    }
    let pinned: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pins WHERE conversation = ?1 AND ts = ?2)",
        params![conv, i(ts)],
        |r| r.get(0),
    )?;
    if pinned {
        return Ok(());
    }
    let count: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM pins WHERE conversation = ?1",
        [conv],
        |r| r.get(0),
    )?;
    if count >= MAX_PINS {
        return Err(StoreError::TooLarge(format!(
            "a conversation has at most {MAX_PINS} pins"
        )));
    }
    tx.conn.execute(
        "INSERT INTO pins (conversation, ts, pinned_by, pinned_at) VALUES (?1, ?2, ?3, ?4)",
        params![conv, i(ts), user, i(tx.now)],
    )?;
    message_updated(tx, ws, conv, ts)?;
    pins_changed(tx, ws, conv)?;
    super::app_events::emit(
        tx,
        ws,
        Some(conv),
        "pin_added",
        json!({ "ts": ts, "user": user }),
    )?;
    convs::system_message(
        tx,
        ws,
        conv,
        user,
        &[
            Part::User(user),
            Part::Text(" pinned a message to this conversation."),
        ],
    )?;
    Ok(())
}

pub(crate) fn unpin(tx: &mut Tx, ws: &str, user: &str, conv: &str, ts: u64) -> Result<()> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(archived());
    }
    let n = tx.conn.execute(
        "DELETE FROM pins WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts)],
    )?;
    if n > 0 {
        message_updated(tx, ws, conv, ts)?;
        pins_changed(tx, ws, conv)?;
        super::app_events::emit(
            tx,
            ws,
            Some(conv),
            "pin_removed",
            json!({ "ts": ts, "user": user }),
        )?;
    }
    Ok(())
}

pub(crate) fn list_pins(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Page<Pin>> {
    ops::require_read(conn, ws, user, conv)?;
    let limit = page_size(limit);
    let (at, ts) = match cursor {
        None => (i64::MAX, i64::MAX),
        Some(c) => {
            let (a, t) = c.split_once('.').ok_or_else(|| bad("bad cursor"))?;
            (
                a.parse().map_err(|_| bad("bad cursor"))?,
                t.parse().map_err(|_| bad("bad cursor"))?,
            )
        }
    };
    let mut st = conn.prepare_cached(
        "SELECT ts, pinned_by, pinned_at FROM pins
         WHERE conversation = ?1 AND (pinned_at, ts) < (?2, ?3)
         ORDER BY pinned_at DESC, ts DESC LIMIT ?4",
    )?;
    let rows: Vec<(i64, String, i64)> = st
        .query_map(params![conv, at, ts, (limit + 1) as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() > limit;
    let mut items = vec![];
    for (ts, by, at) in rows.iter().take(limit) {
        if let Some(m) = ops::load_message(conn, user, conv, u(*ts))?
            && m.kind != MessageKind::Deleted
        {
            items.push(Pin {
                message: m,
                pinned_by: by.clone(),
                pinned_at: u(*at),
            });
        }
    }
    let next_cursor = if more {
        rows.get(limit - 1).map(|(ts, _, at)| format!("{at}.{ts}"))
    } else {
        None
    };
    Ok(Page { items, next_cursor })
}

// ---------------------------------------------------------------- bookmarks

fn url_ok(url: &str) -> bool {
    if url.len() > 2000 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = lower.strip_prefix(scheme) {
            return !rest.is_empty() && !rest.starts_with('/');
        }
    }
    lower.strip_prefix("mailto:").is_some_and(|r| !r.is_empty())
}

fn bookmark_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 100 {
        return Err(bad("a bookmark title is 1 to 100 characters"));
    }
    Ok(t.to_owned())
}

fn bookmark_checked(url: &str, emoji: Option<&str>) -> Result<()> {
    if !url_ok(url) {
        return Err(bad("a bookmark url is an http, https or mailto address"));
    }
    if let Some(e) = emoji {
        validate_emoji(e)?;
    }
    Ok(())
}

fn bookmark_row(conn: &Connection, conv: &str, id: &str) -> Result<Bookmark> {
    conn.query_row(
        "SELECT id, title, url, emoji, position FROM bookmarks WHERE id = ?1 AND conversation = ?2",
        [id, conv],
        |r| {
            Ok(Bookmark {
                id: r.get(0)?,
                title: r.get(1)?,
                url: r.get(2)?,
                emoji: r.get(3)?,
                position: r.get(4)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("bookmark".into()))
}

/// Puts `id` at `position` among the conversation's bookmarks and renumbers
/// them 0..n, so positions stay dense.
fn place(conn: &Connection, conv: &str, id: &str, position: i64) -> Result<()> {
    let mut st = conn.prepare_cached(
        "SELECT id FROM bookmarks WHERE conversation = ?1 AND id <> ?2 ORDER BY position, id",
    )?;
    let mut ids: Vec<String> = st
        .query_map(params![conv, id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    let at = position.clamp(0, ids.len() as i64) as usize;
    ids.insert(at, id.to_owned());
    for (n, b) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE bookmarks SET position = ?2 WHERE id = ?1 AND position <> ?2",
            params![b, n as i64],
        )?;
    }
    Ok(())
}

fn renumber(conn: &Connection, conv: &str) -> Result<()> {
    let mut st = conn
        .prepare_cached("SELECT id FROM bookmarks WHERE conversation = ?1 ORDER BY position, id")?;
    let ids: Vec<String> = st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for (n, b) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE bookmarks SET position = ?2 WHERE id = ?1",
            params![b, n as i64],
        )?;
    }
    Ok(())
}

fn bookmarks_changed(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "bookmarks_changed",
        json!({ "conversation": conv }),
    )
}

pub(crate) fn create_bookmark(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    req: CreateBookmark,
) -> Result<Bookmark> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(archived());
    }
    let idem = match &req.idempotency_key {
        Some(k) => {
            let key = format!("bookmark:{k}");
            let h = ops::hash_of(&json!({
                "c": conv, "title": req.title, "url": req.url, "emoji": req.emoji, "position": req.position
            }));
            if let Some(v) = ops::idem_lookup(tx.conn, user, &key, &h)?
                && let Some(id) = v["id"].as_str()
            {
                tx.replayed = true;
                return bookmark_row(tx.conn, conv, id);
            }
            Some((key, h))
        }
        None => None,
    };
    let title = bookmark_title(&req.title)?;
    bookmark_checked(&req.url, req.emoji.as_deref())?;
    let count: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM bookmarks WHERE conversation = ?1",
        [conv],
        |r| r.get(0),
    )?;
    if count >= MAX_BOOKMARKS {
        return Err(StoreError::TooLarge(format!(
            "a conversation has at most {MAX_BOOKMARKS} bookmarks"
        )));
    }
    let id = new_id("bm_");
    tx.conn.execute(
        "INSERT INTO bookmarks (id, conversation, title, url, emoji, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, conv, title, req.url, req.emoji, count],
    )?;
    if let Some(p) = req.position {
        place(tx.conn, conv, &id, p)?;
    }
    if let Some((key, h)) = idem {
        ops::idem_store(tx, user, &key, &h, &json!({ "id": id }))?;
    }
    bookmarks_changed(tx, ws, conv)?;
    bookmark_row(tx.conn, conv, &id)
}

pub(crate) fn patch_bookmark(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    id: &str,
    p: PatchBookmark,
) -> Result<Bookmark> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(archived());
    }
    let cur = bookmark_row(tx.conn, conv, id)?;
    let title = match &p.title {
        Some(t) => bookmark_title(t)?,
        None => cur.title.clone(),
    };
    let url = p.url.clone().unwrap_or_else(|| cur.url.clone());
    let emoji = match &p.emoji {
        Some(e) => e.clone(),
        None => cur.emoji.clone(),
    };
    bookmark_checked(&url, emoji.as_deref())?;
    tx.conn.execute(
        "UPDATE bookmarks SET title = ?2, url = ?3, emoji = ?4 WHERE id = ?1",
        params![id, title, url, emoji],
    )?;
    if let Some(pos) = p.position {
        place(tx.conn, conv, id, pos)?;
    }
    let now = bookmark_row(tx.conn, conv, id)?;
    if now != cur || p.position.is_some_and(|x| x != cur.position) {
        bookmarks_changed(tx, ws, conv)?;
    }
    Ok(now)
}

pub(crate) fn delete_bookmark(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    id: &str,
) -> Result<()> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(archived());
    }
    let n = tx.conn.execute(
        "DELETE FROM bookmarks WHERE id = ?1 AND conversation = ?2",
        [id, conv],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound("bookmark".into()));
    }
    renumber(tx.conn, conv)?;
    bookmarks_changed(tx, ws, conv)
}

pub(crate) fn list_bookmarks(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
) -> Result<Page<Bookmark>> {
    ops::require_read(conn, ws, user, conv)?;
    let mut st = conn.prepare_cached(
        "SELECT id, title, url, emoji, position FROM bookmarks WHERE conversation = ?1
         ORDER BY position, id",
    )?;
    let items = st
        .query_map([conv], |r| {
            Ok(Bookmark {
                id: r.get(0)?,
                title: r.get(1)?,
                url: r.get(2)?,
                emoji: r.get(3)?,
                position: r.get(4)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    Ok(Page {
        items,
        next_cursor: None,
    })
}

// ---------------------------------------------------------------- saved

fn saved_changed(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        "saved_changed",
        json!({ "user": user }),
    )
}

fn saved_state(s: &SavedState) -> Result<&'static str> {
    match s {
        SavedState::Open => Ok("open"),
        SavedState::Done => Ok("done"),
        SavedState::Archived => Ok("archived"),
        SavedState::Other(_) => Err(bad("state is open, done or archived")),
    }
}

fn saved_item(conn: &Connection, user: &str, conv: &str, ts: u64) -> Result<Option<SavedItem>> {
    let row: Option<(i64, Option<i64>, String)> = conn
        .query_row(
            "SELECT saved_at, due, state FROM saved WHERE user = ?1 AND conversation = ?2 AND ts = ?3",
            params![user, conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((at, due, state)) = row else {
        return Ok(None);
    };
    let Some(m) = ops::load_message(conn, user, conv, ts)? else {
        return Ok(None);
    };
    if m.kind == MessageKind::Deleted {
        return Ok(None);
    }
    Ok(Some(SavedItem {
        message: m,
        saved_at: u(at),
        due: due.map(u),
        state: SavedState::from(state.as_str()),
    }))
}

pub(crate) fn put_saved(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    body: PutSaved,
) -> Result<SavedItem> {
    ops::require_read(tx.conn, ws, user, conv)?;
    let live: Option<bool> = tx
        .conn
        .query_row(
            "SELECT deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .optional()?;
    if live != Some(false) {
        return Err(StoreError::NotFound("message".into()));
    }
    let new_state = body.state.as_ref().map(saved_state).transpose()?;
    let cur: Option<(Option<i64>, String)> = tx
        .conn
        .query_row(
            "SELECT due, state FROM saved WHERE user = ?1 AND conversation = ?2 AND ts = ?3",
            params![user, conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match cur {
        None => {
            let count: i64 =
                tx.conn
                    .query_row("SELECT COUNT(*) FROM saved WHERE user = ?1", [user], |r| {
                        r.get(0)
                    })?;
            if count >= MAX_SAVED {
                return Err(StoreError::TooLarge(format!(
                    "at most {MAX_SAVED} saved items"
                )));
            }
            let due = body.due.flatten().map(i);
            tx.conn.execute(
                "INSERT INTO saved (user, conversation, ts, saved_at, due, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![user, conv, i(ts), i(tx.now), due, new_state.unwrap_or("open")],
            )?;
            saved_changed(tx, ws, user)?;
            super::activity::due_sync(tx, ws, user, conv, ts, true)?;
        }
        Some((due, state)) => {
            let due2 = match body.due {
                Some(d) => d.map(i),
                None => due,
            };
            let state2 = new_state.unwrap_or(state.as_str());
            if due2 != due || state2 != state {
                tx.conn.execute(
                    "UPDATE saved SET due = ?4, state = ?5 WHERE user = ?1 AND conversation = ?2 AND ts = ?3",
                    params![user, conv, i(ts), due2, state2],
                )?;
                saved_changed(tx, ws, user)?;
                super::activity::due_sync(tx, ws, user, conv, ts, due2 != due || state2 != state)?;
            }
        }
    }
    saved_item(tx.conn, user, conv, ts)?.ok_or_else(|| StoreError::NotFound("message".into()))
}

pub(crate) fn delete_saved(tx: &mut Tx, ws: &str, user: &str, conv: &str, ts: u64) -> Result<()> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let n = tx.conn.execute(
        "DELETE FROM saved WHERE user = ?1 AND conversation = ?2 AND ts = ?3",
        params![user, conv, i(ts)],
    )?;
    if n > 0 {
        saved_changed(tx, ws, user)?;
        super::activity::due_cancel(tx.conn, user, conv, ts)?;
    }
    Ok(())
}

pub(crate) fn list_saved(
    conn: &Connection,
    ws: &str,
    user: &str,
    state: Option<&str>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Page<SavedItem>> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if let Some(s) = state
        && !matches!(s, "open" | "done" | "archived")
    {
        return Err(bad("state is open, done or archived"));
    }
    let limit = page_size(limit);
    let (at, conv, ts) = match cursor {
        None => (i64::MAX, "\u{10ffff}".to_owned(), i64::MAX),
        Some(c) => {
            let mut p = c.splitn(3, ',');
            let (a, v, t) = (p.next(), p.next(), p.next());
            match (a, v, t) {
                (Some(a), Some(v), Some(t)) => (
                    a.parse().map_err(|_| bad("bad cursor"))?,
                    v.to_owned(),
                    t.parse().map_err(|_| bad("bad cursor"))?,
                ),
                _ => return Err(bad("bad cursor")),
            }
        }
    };
    let mut st = conn.prepare_cached(
        "SELECT s.conversation, s.ts, s.saved_at FROM saved s
         JOIN conversations c ON c.id = s.conversation AND c.workspace = ?1
         WHERE s.user = ?2 AND (?3 IS NULL OR s.state = ?3)
           AND (EXISTS (SELECT 1 FROM conversation_members m
                        WHERE m.conversation = s.conversation AND m.user = ?2)
                OR (c.kind = 'channel' AND ?4 = 0))
           AND (s.saved_at, s.conversation, s.ts) < (?5, ?6, ?7)
         ORDER BY s.saved_at DESC, s.conversation DESC, s.ts DESC LIMIT ?8",
    )?;
    let rows: Vec<(String, i64, i64)> = st
        .query_map(
            params![
                ws,
                user,
                state,
                role == "guest",
                at,
                conv,
                ts,
                (limit + 1) as i64
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() > limit;
    let mut items = vec![];
    for (c, t, _) in rows.iter().take(limit) {
        if let Some(it) = saved_item(conn, user, c, u(*t))? {
            items.push(it);
        }
    }
    let next_cursor = if more {
        rows.get(limit - 1).map(|(c, t, a)| format!("{a},{c},{t}"))
    } else {
        None
    };
    Ok(Page { items, next_cursor })
}

// ---------------------------------------------------------------- emoji

fn emoji_changed(tx: &mut Tx, ws: &str) -> Result<()> {
    super::app_events::emit(tx, ws, None, "emoji_changed", json!({}))?;
    tx.emit(ws, None, Audience::Workspace, "emoji_changed", json!({}))
}

fn emoji_name(n: &str) -> Result<()> {
    let ok = !n.is_empty()
        && n.len() <= 64
        && n.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'+' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(bad(
            "an emoji name is 1 to 64 characters of a-z, 0-9, _, + and -",
        ))
    }
}

fn emoji_wire(conn: &Connection, ws: &str, name: &str) -> Result<Emoji> {
    let (file, alias, creator): (Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT file, alias_for, creator FROM emoji WHERE workspace = ?1 AND name = ?2",
            [ws, name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("emoji".into()))?;
    let file = match (&file, &alias) {
        (Some(f), _) => Some(f.clone()),
        (None, Some(a)) => conn
            .query_row(
                "SELECT file FROM emoji WHERE workspace = ?1 AND name = ?2",
                [ws, a],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten(),
        _ => None,
    };
    let cfg = files::config(conn)?;
    let url = file
        .map(|f| format!("{}/v1/workspaces/{ws}/files/{f}/content", cfg.public_url))
        .unwrap_or_default();
    Ok(Emoji {
        name: name.to_owned(),
        url,
        alias_for: alias,
        creator: creator.unwrap_or_default(),
    })
}

pub(crate) fn create_emoji(tx: &mut Tx, ws: &str, user: &str, req: CreateEmoji) -> Result<Emoji> {
    let role = ops::require_ws_member(tx.conn, ws, user)?;
    if role == "guest" {
        return Err(StoreError::Forbidden("guests cannot add emoji".into()));
    }
    super::admin::require_policy(tx.conn, ws, user, "add_emoji")?;
    let idem = match &req.idempotency_key {
        Some(k) => {
            let key = format!("emoji:{k}");
            let h = ops::hash_of(
                &json!({ "name": req.name, "file": req.file, "alias_for": req.alias_for }),
            );
            if ops::idem_lookup(tx.conn, user, &key, &h)?.is_some() {
                tx.replayed = true;
                return emoji_wire(tx.conn, ws, &req.name);
            }
            Some((key, h))
        }
        None => None,
    };
    emoji_name(&req.name)?;
    let taken: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM emoji WHERE workspace = ?1 AND name = ?2)",
        [ws, req.name.as_str()],
        |r| r.get(0),
    )?;
    match (&req.file, &req.alias_for) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(bad("give either file or alias_for"));
        }
        _ => {}
    }
    if taken {
        return Err(StoreError::Conflict("that emoji name is taken".into()));
    }
    if let Some(file) = &req.file {
        let f = files::find(tx.conn, file)?
            .filter(|f| {
                f.workspace.as_deref() == Some(ws)
                    && f.uploader.as_deref() == Some(user)
                    && !f.deleted
                    && matches!(f.state.as_str(), "uploaded" | "attached")
            })
            .ok_or_else(|| bad("file must be one of your completed uploads"))?;
        if !matches!(
            f.mime.as_str(),
            "image/png" | "image/gif" | "image/jpeg" | "image/webp"
        ) {
            return Err(bad("an emoji image is a PNG, GIF, JPEG or WebP file"));
        }
        let (Some(w), Some(h)) = (f.width, f.height) else {
            return Err(bad("the image has no readable size"));
        };
        if f.size > EMOJI_MAX_BYTES || w > EMOJI_MAX_SIDE || h > EMOJI_MAX_SIDE {
            return Err(StoreError::TooLarge(format!(
                "an emoji image is at most {} KiB and {EMOJI_MAX_SIDE} by {EMOJI_MAX_SIDE} pixels",
                EMOJI_MAX_BYTES / 1024
            )));
        }
        let used: bool = tx.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM emoji WHERE file = ?1)",
            [file],
            |r| r.get(0),
        )?;
        if used {
            return Err(StoreError::Conflict("that file is already an emoji".into()));
        }
        tx.conn.execute(
            "UPDATE files SET state = 'attached' WHERE id = ?1 AND state = 'uploaded'",
            [file],
        )?;
        tx.conn.execute(
            "INSERT INTO emoji (workspace, name, file, alias_for, creator, created) VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
            params![ws, req.name, file, user, i(tx.now)],
        )?;
    } else if let Some(target) = &req.alias_for {
        let t: Option<Option<String>> = tx
            .conn
            .query_row(
                "SELECT alias_for FROM emoji WHERE workspace = ?1 AND name = ?2",
                [ws, target.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(t) = t else {
            return Err(bad("alias_for names an existing custom emoji"));
        };
        let resolved = t.unwrap_or_else(|| target.clone());
        tx.conn.execute(
            "INSERT INTO emoji (workspace, name, file, alias_for, creator, created) VALUES (?1, ?2, NULL, ?3, ?4, ?5)",
            params![ws, req.name, resolved, user, i(tx.now)],
        )?;
    }
    if let Some((key, h)) = idem {
        ops::idem_store(tx, user, &key, &h, &json!({ "name": req.name }))?;
    }
    emoji_changed(tx, ws)?;
    emoji_wire(tx.conn, ws, &req.name)
}

pub(crate) fn delete_emoji(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    name: &str,
    admin_ok: bool,
) -> Result<()> {
    let role = ops::require_ws_member(tx.conn, ws, user)?;
    let row: Option<(Option<String>, Option<String>)> = tx
        .conn
        .query_row(
            "SELECT file, creator FROM emoji WHERE workspace = ?1 AND name = ?2",
            [ws, name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((file, creator)) = row else {
        return Err(StoreError::NotFound("emoji".into()));
    };
    if creator.as_deref() != Some(user) && !(admin_ok && convs::is_admin(&role)) {
        return Err(StoreError::Forbidden(
            "only the creator or an admin may remove an emoji".into(),
        ));
    }
    tx.conn.execute(
        "DELETE FROM emoji WHERE workspace = ?1 AND (name = ?2 OR alias_for = ?2)",
        [ws, name],
    )?;
    if let Some(f) = file {
        files::release_file(tx.conn, &f)?;
    }
    emoji_changed(tx, ws)
}

pub(crate) fn list_emoji(
    conn: &Connection,
    ws: &str,
    user: &str,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Page<Emoji>> {
    ops::require_ws_member(conn, ws, user)?;
    let limit = page_size(limit);
    let mut st = conn.prepare_cached(
        "SELECT name FROM emoji WHERE workspace = ?1 AND name > ?2 ORDER BY name LIMIT ?3",
    )?;
    let names: Vec<String> = st
        .query_map(params![ws, cursor.unwrap_or(""), (limit + 1) as i64], |r| {
            r.get(0)
        })?
        .collect::<std::result::Result<_, _>>()?;
    let more = names.len() > limit;
    let mut items = vec![];
    for n in names.iter().take(limit) {
        items.push(emoji_wire(conn, ws, n)?);
    }
    let next_cursor = if more {
        names.get(limit - 1).cloned()
    } else {
        None
    };
    Ok(Page { items, next_cursor })
}

// ---------------------------------------------------------------- the storage

impl SqliteStorage {
    pub fn pin_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
    ) -> Result<Committed<()>> {
        self.write(|t| pin(t, ws, user, conv, ts))
    }
    pub fn unpin_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
    ) -> Result<Committed<()>> {
        self.write(|t| unpin(t, ws, user, conv, ts))
    }
    pub fn list_pins(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<Pin>> {
        self.read(|c| list_pins(c, ws, user, conv, cursor, limit))
    }

    pub fn create_bookmark(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        req: CreateBookmark,
    ) -> Result<Committed<Bookmark>> {
        self.write(|t| create_bookmark(t, ws, user, conv, req))
    }
    pub fn patch_bookmark(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        id: &str,
        p: PatchBookmark,
    ) -> Result<Committed<Bookmark>> {
        self.write(|t| patch_bookmark(t, ws, user, conv, id, p))
    }
    pub fn delete_bookmark(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| delete_bookmark(t, ws, user, conv, id))
    }
    pub fn list_bookmarks(&self, ws: &str, user: &str, conv: &str) -> Result<Page<Bookmark>> {
        self.read(|c| list_bookmarks(c, ws, user, conv))
    }

    pub fn put_saved(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        body: PutSaved,
    ) -> Result<Committed<SavedItem>> {
        self.write(|t| put_saved(t, ws, user, conv, ts, body))
    }
    pub fn delete_saved(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
    ) -> Result<Committed<()>> {
        self.write(|t| delete_saved(t, ws, user, conv, ts))
    }
    pub fn list_saved(
        &self,
        ws: &str,
        user: &str,
        state: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<SavedItem>> {
        self.read(|c| list_saved(c, ws, user, state, cursor, limit))
    }

    pub fn create_emoji(&self, ws: &str, user: &str, req: CreateEmoji) -> Result<Committed<Emoji>> {
        self.write(|t| create_emoji(t, ws, user, req))
    }
    pub fn delete_emoji(&self, ws: &str, user: &str, name: &str) -> Result<Committed<()>> {
        self.write(|t| delete_emoji(t, ws, user, name, true))
    }
    /// [`delete_emoji`](Self::delete_emoji) where the admin role counts only
    /// when `admin_ok` (a token without the admin scope).
    pub fn delete_emoji_scoped(
        &self,
        ws: &str,
        user: &str,
        name: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| delete_emoji(t, ws, user, name, admin_ok))
    }
    pub fn list_emoji(
        &self,
        ws: &str,
        user: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<Emoji>> {
        self.read(|c| list_emoji(c, ws, user, cursor, limit))
    }
}

/// A conversation is about to be deleted: owners of saved items in it hear
/// `saved_changed` (the rows go with the conversation).
pub(crate) fn on_conversation_deleting(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    let mut st = tx
        .conn
        .prepare_cached("SELECT DISTINCT user FROM saved WHERE conversation = ?1")?;
    let owners: Vec<String> = st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for o in owners {
        saved_changed(tx, ws, &o)?;
    }
    Ok(())
}
