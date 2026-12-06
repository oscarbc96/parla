//! Threads: followers, per-thread read state and the thread inbox (P§8.4).
//!
//! A user follows a thread when they wrote its root, replied to it, were
//! named in it by a `user` or `user_group` mention, or asked to. Leaving
//! keeps the row with `following = 0`, so a later reply by someone else does
//! not follow them again; replying or being named again does.

use std::collections::BTreeSet;

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Page, ThreadInboxItem};
use serde_json::json;

use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::types::Audience;

/// What a thread looked like before a reply.
pub(crate) struct ThreadState {
    pub root_ts: u64,
    pub author: Option<String>,
    pub latest_reply: Option<u64>,
}

impl ThreadState {
    /// The point a follower who has seen everything so far has read to.
    pub fn caught_up(&self) -> u64 {
        self.latest_reply.unwrap_or(self.root_ts)
    }
}

pub(crate) fn state(conn: &Connection, conv: &str, root: u64) -> Result<ThreadState> {
    conn.query_row(
        "SELECT author, latest_reply FROM messages WHERE conversation = ?1 AND ts = ?2 AND thread_root IS NULL",
        params![conv, i(root)],
        |r| {
            Ok(ThreadState {
                root_ts: root,
                author: r.get(0)?,
                latest_reply: r.get::<_, Option<i64>>(1)?.map(u),
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("thread".into()))
}

/// Users following the thread who are still in the conversation.
pub(crate) fn followers(conn: &Connection, conv: &str, root: u64) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT f.user FROM thread_followers f
         JOIN conversation_members m ON m.conversation = f.conversation AND m.user = f.user
         WHERE f.conversation = ?1 AND f.root_ts = ?2 AND f.following = 1 ORDER BY f.user",
    )?;
    Ok(st
        .query_map(params![conv, i(root)], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn emit_inbox_changed(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    users: &[String],
) -> Result<()> {
    for u in users {
        tx.emit(
            ws,
            Some(conv),
            Audience::User(u.clone()),
            "thread_inbox_changed",
            json!({ "conversation": conv, "user": u }),
        )?;
    }
    Ok(())
}

/// Bookkeeping for a reply `ts` by `replier` to the thread `root` (`(root, ts)`): the root's
/// author, the replier and the explicitly mentioned follow it, and every
/// follower is told their inbox moved.
pub(crate) fn on_reply(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    (root, ts): (u64, u64),
    replier: &str,
    before: &ThreadState,
    mentioned: &BTreeSet<String>,
) -> Result<()> {
    let prior = before.caught_up();
    if let Some(a) = before.author.as_deref()
        && a != replier
        && ops::is_conv_member(tx.conn, conv, a)?
    {
        tx.conn.execute(
            "INSERT OR IGNORE INTO thread_followers (conversation, root_ts, user, last_read, following)
             VALUES (?1, ?2, ?3, ?4, 1)",
            params![conv, i(root), a, i(prior)],
        )?;
    }
    // The replier has seen the thread up to their own reply when they were caught up.
    tx.conn.execute(
        "INSERT INTO thread_followers (conversation, root_ts, user, last_read, following)
         VALUES (?1, ?2, ?3, ?4, 1)
         ON CONFLICT (conversation, root_ts, user) DO UPDATE SET following = 1,
           last_read = CASE WHEN last_read >= ?5 THEN ?4 ELSE last_read END",
        params![conv, i(root), replier, i(ts), i(prior)],
    )?;
    follow_mentioned(tx, conv, root, prior, mentioned)?;
    let who = followers(tx.conn, conv, root)?;
    emit_inbox_changed(tx, ws, conv, &who)
}

/// People named in an edited reply start following the thread; their
/// inbox changes.
pub(crate) fn on_mention(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    root: u64,
    last_read: u64,
    mentioned: &BTreeSet<String>,
) -> Result<()> {
    follow_mentioned(tx, conv, root, last_read, mentioned)?;
    let who: Vec<String> = followers(tx.conn, conv, root)?
        .into_iter()
        .filter(|u| mentioned.contains(u))
        .collect();
    emit_inbox_changed(tx, ws, conv, &who)
}

fn follow_mentioned(
    tx: &mut Tx,
    conv: &str,
    root: u64,
    last_read: u64,
    mentioned: &BTreeSet<String>,
) -> Result<()> {
    for m in mentioned {
        tx.conn.execute(
            "INSERT INTO thread_followers (conversation, root_ts, user, last_read, following)
             VALUES (?1, ?2, ?3, ?4, 1)
             ON CONFLICT (conversation, root_ts, user) DO UPDATE SET following = 1",
            params![conv, i(root), m, i(last_read)],
        )?;
    }
    Ok(())
}

pub(crate) fn follow(tx: &mut Tx, ws: &str, user: &str, conv: &str, root: u64) -> Result<()> {
    ops::require_member(tx.conn, ws, user, conv)?;
    let st = state(tx.conn, conv, root)?;
    let was: Option<bool> = tx
        .conn
        .query_row(
            "SELECT following FROM thread_followers WHERE conversation = ?1 AND root_ts = ?2 AND user = ?3",
            params![conv, i(root), user],
            |r| r.get(0),
        )
        .optional()?;
    if was == Some(true) {
        return Ok(());
    }
    tx.conn.execute(
        "INSERT INTO thread_followers (conversation, root_ts, user, last_read, following)
         VALUES (?1, ?2, ?3, ?4, 1)
         ON CONFLICT (conversation, root_ts, user) DO UPDATE SET following = 1",
        params![conv, i(root), user, i(st.caught_up())],
    )?;
    emit_inbox_changed(tx, ws, conv, &[user.to_owned()])
}

pub(crate) fn unfollow(tx: &mut Tx, ws: &str, user: &str, conv: &str, root: u64) -> Result<()> {
    ops::require_member(tx.conn, ws, user, conv)?;
    state(tx.conn, conv, root)?;
    let n = tx.conn.execute(
        "UPDATE thread_followers SET following = 0
         WHERE conversation = ?1 AND root_ts = ?2 AND user = ?3 AND following = 1",
        params![conv, i(root), user],
    )?;
    if n == 0 {
        return Ok(());
    }
    emit_inbox_changed(tx, ws, conv, &[user.to_owned()])
}

/// Moves the user's marker in one thread (backwards too). A marker never
/// points past the newest message of the conversation.
pub(crate) fn set_read(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    root: u64,
    ts: u64,
) -> Result<()> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    state(tx.conn, conv, root)?;
    let ts = ts.min(row.last_ts);
    tx.conn.execute(
        "INSERT INTO thread_followers (conversation, root_ts, user, last_read, following)
         VALUES (?1, ?2, ?3, ?4, 0)
         ON CONFLICT (conversation, root_ts, user) DO UPDATE SET last_read = ?4",
        params![conv, i(root), user, i(ts)],
    )?;
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "thread_read_marker",
        json!({ "conversation": conv, "root_ts": root, "user": user }),
    )
}

/// The marker of `user` in a thread, for the event frame.
pub(crate) fn read_marker(conn: &Connection, conv: &str, root: u64, user: &str) -> Result<u64> {
    Ok(conn
        .query_row(
            "SELECT last_read FROM thread_followers WHERE conversation = ?1 AND root_ts = ?2 AND user = ?3",
            params![conv, i(root), user],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .map(u)
        .unwrap_or(0))
}

fn parse_cursor(c: &str) -> Result<(i64, String, i64)> {
    let bad = || StoreError::InvalidRequest("invalid cursor".into());
    let mut it = c.splitn(3, '.');
    let latest = it.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    let conv = it.next().filter(|v| !v.is_empty()).ok_or_else(bad)?;
    let root = it.next().and_then(|v| v.parse().ok()).ok_or_else(bad)?;
    Ok((latest, conv.to_owned(), root))
}

/// The threads the user follows that have replies, newest activity first.
pub(crate) fn inbox(
    conn: &Connection,
    ws: &str,
    user: &str,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<Page<ThreadInboxItem>> {
    ops::require_ws_member(conn, ws, user)?;
    let limit = limit.unwrap_or(20).clamp(1, 100) as usize;
    let (use_cursor, c_latest, c_conv, c_root) = match cursor {
        Some(c) => {
            let (l, c, r) = parse_cursor(c)?;
            (1, l, c, r)
        }
        None => (0, 0, String::new(), 0),
    };
    let mut st = conn.prepare_cached(
        "SELECT f.conversation, f.root_ts, f.last_read, m.latest_reply
         FROM thread_followers f
         JOIN messages m ON m.conversation = f.conversation AND m.ts = f.root_ts
         JOIN conversations c ON c.id = f.conversation
         JOIN conversation_members cm ON cm.conversation = f.conversation AND cm.user = f.user
         WHERE f.user = ?1 AND f.following = 1 AND m.reply_count > 0 AND c.workspace = ?2
           AND (?3 = 0 OR (m.latest_reply, f.conversation, f.root_ts) < (?4, ?5, ?6))
         ORDER BY m.latest_reply DESC, f.conversation DESC, f.root_ts DESC LIMIT ?7",
    )?;
    let rows: Vec<(String, i64, i64, i64)> = st
        .query_map(
            params![
                user,
                ws,
                use_cursor,
                c_latest,
                c_conv,
                c_root,
                (limit + 1) as i64
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() > limit;
    let mut items = Vec::with_capacity(rows.len().min(limit));
    let mut next = None;
    for (conv, root, last_read, latest) in rows.into_iter().take(limit) {
        let Some(root_msg) = ops::load_message(conn, user, &conv, u(root))? else {
            continue;
        };
        let unread_count: u32 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE conversation = ?1 AND thread_root = ?2
               AND deleted = 0 AND ts > ?3 AND (author IS NULL OR author <> ?4)",
            params![conv, root, last_read, user],
            |r| r.get(0),
        )?;
        if more {
            next = Some(format!("{latest}.{conv}.{root}"));
        }
        items.push(ThreadInboxItem {
            conversation: conv,
            root: root_msg,
            unread_count,
            last_read: Some(u(last_read)),
        });
    }
    Ok(Page {
        items,
        next_cursor: next,
    })
}
