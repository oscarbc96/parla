//! Reactions (P§8.3): one row per `(message, emoji, user)`.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{Micros, Page, Reaction, Reactor};
use serde_json::json;

use super::error::{Result, StoreError};
use super::ops::{self, Tx, i};
use super::sqlite::SqliteStorage;
use super::types::Audience;

const MAX_NAME: usize = 64;
const MAX_UNICODE_SCALARS: usize = 24;

fn bad() -> StoreError {
    StoreError::InvalidRequest(
        "emoji must be `:name:` (a-z, 0-9, _, + or -) or a Unicode emoji".into(),
    )
}

/// A reaction is `:name:` with `[a-z0-9_+-]`, 1 to 64 characters, or a
/// Unicode emoji sequence (pictographs, flags, keycaps, joiners, variation
/// selectors, skin tones and tags; letters and punctuation are not emoji).
pub(crate) fn validate_emoji(e: &str) -> Result<()> {
    if let Some(name) = e.strip_prefix(':').and_then(|r| r.strip_suffix(':')) {
        let ok = !name.is_empty()
            && name.len() <= MAX_NAME
            && name
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'+' | b'-'));
        return if ok { Ok(()) } else { Err(bad()) };
    }
    let n = e.chars().count();
    if n == 0 || n > MAX_UNICODE_SCALARS {
        return Err(bad());
    }
    let keycap = e.contains('\u{20E3}');
    let mut pictograph = false;
    for c in e.chars() {
        let cp = c as u32;
        let ok = match cp {
            0x23 | 0x2A | 0x30..=0x39 => keycap,
            0xA9 | 0xAE | 0x200D | 0x20E3 | 0xFE0E | 0xFE0F | 0x3030 | 0x303D | 0x3297 | 0x3299 => {
                true
            }
            0x203C | 0x2049 | 0x2122 | 0x2139 | 0x24C2 | 0x2934 | 0x2935 => true,
            0x2190..=0x21FF | 0x2300..=0x23FF | 0x25A0..=0x27BF | 0x2B00..=0x2BFF => true,
            0x1F000..=0x1FAFF => true,
            0xE0020..=0xE007F => true,
            _ => false,
        };
        if !ok {
            return Err(bad());
        }
        if !matches!(cp, 0x23 | 0x2A | 0x30..=0x39 | 0x200D | 0x20E3 | 0xFE0E | 0xFE0F | 0xE0020..=0xE007F)
        {
            pictograph = true;
        }
    }
    if pictograph || keycap {
        Ok(())
    } else {
        Err(bad())
    }
}

fn live_message(conn: &Connection, conv: &str, ts: u64) -> Result<()> {
    let found: Option<bool> = conn
        .query_row(
            "SELECT deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .optional()?;
    match found {
        Some(false) => Ok(()),
        _ => Err(StoreError::NotFound("message".into())),
    }
}

fn exists(conn: &Connection, conv: &str, ts: u64, emoji: &str, user: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM reactions WHERE conversation = ?1 AND ts = ?2 AND emoji = ?3 AND user = ?4)",
        params![conv, i(ts), emoji, user],
        |r| r.get(0),
    )?)
}

pub(crate) fn add(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    emoji: &str,
) -> Result<()> {
    add_chain(tx, ws, user, conv, ts, emoji, None)
}

/// [`add`] for a step of a workflow run of depth `chain`: the event carries
/// it (`wf_depth`) so a workflow the reaction starts continues the chain.
pub(crate) fn add_chain(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    emoji: &str,
    chain: Option<u64>,
) -> Result<()> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    live_message(tx.conn, conv, ts)?;
    validate_emoji(emoji)?;
    if exists(tx.conn, conv, ts, emoji, user)? {
        return Ok(());
    }
    let kinds: u32 = tx.conn.query_row(
        "SELECT COUNT(DISTINCT emoji) FROM reactions WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts)],
        |r| r.get(0),
    )?;
    let known: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM reactions WHERE conversation = ?1 AND ts = ?2 AND emoji = ?3)",
        params![conv, i(ts), emoji],
        |r| r.get(0),
    )?;
    if !known && kinds >= tx.limits.reactions_per_message {
        return Err(StoreError::TooLarge(format!(
            "a message has at most {} different reactions",
            tx.limits.reactions_per_message
        )));
    }
    tx.conn.execute(
        "INSERT INTO reactions (conversation, ts, emoji, user, created) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![conv, i(ts), emoji, user, i(tx.now)],
    )?;
    changed(tx, ws, conv, ts, emoji, user, true, chain)?;
    super::activity::on_reaction(tx, ws, conv, ts, user, emoji)
}

pub(crate) fn remove(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    emoji: &str,
) -> Result<()> {
    let row = ops::require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    live_message(tx.conn, conv, ts)?;
    validate_emoji(emoji)?;
    let n = tx.conn.execute(
        "DELETE FROM reactions WHERE conversation = ?1 AND ts = ?2 AND emoji = ?3 AND user = ?4",
        params![conv, i(ts), emoji, user],
    )?;
    if n == 0 {
        return Ok(());
    }
    changed(tx, ws, conv, ts, emoji, user, false, None)
}

#[allow(clippy::too_many_arguments)]
fn changed(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    emoji: &str,
    user: &str,
    added: bool,
    chain: Option<u64>,
) -> Result<()> {
    let mut payload =
        json!({ "conversation": conv, "ts": ts, "emoji": emoji, "user": user, "added": added });
    if let Some(d) = chain {
        payload["wf_depth"] = json!(d);
    }
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "reaction_changed",
        payload,
    )
}

// `COLLATE BINARY`: ids of the same time compare by byte on both back ends,
// as in history. The page cursor compares as the sort does.
pub(crate) const ENTRY_USERS_SQL: &str = "SELECT user FROM reactions
     WHERE conversation = ?1 AND ts = ?2 AND emoji = ?3
     ORDER BY created, user COLLATE BINARY LIMIT 20";
pub(crate) const REACTORS_SQL: &str = "SELECT user, created FROM reactions
     WHERE conversation = ?1 AND ts = ?2 AND emoji = ?3
       AND (created, user COLLATE BINARY) > (?4, ?5)
     ORDER BY created, user COLLATE BINARY LIMIT ?6";

/// The whole entry for `emoji` on a message as `viewer` sees it; `count` 0
/// when nobody reacts with it any more.
pub(crate) fn entry(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    ts: u64,
    emoji: &str,
) -> Result<Reaction> {
    let (count, me): (u32, bool) = conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(user = ?4), 0) FROM reactions
         WHERE conversation = ?1 AND ts = ?2 AND emoji = ?3",
        params![conv, i(ts), emoji, viewer],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut st = conn.prepare_cached(ENTRY_USERS_SQL)?;
    let users = st
        .query_map(params![conv, i(ts), emoji], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(Reaction {
        emoji: emoji.to_owned(),
        users,
        count,
        me,
    })
}

/// Everyone who reacted to a message with `emoji`, oldest first (`limit`
/// default 50, at most 200; the cursor is `created.user`).
pub(crate) fn list_reactors(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    conv: &str,
    ts: Micros,
    emoji: &str,
    (cursor, limit): (Option<&str>, Option<u32>),
) -> Result<Page<Reactor>> {
    ops::require_read(conn, ws, viewer, conv)?;
    validate_emoji(emoji)?;
    live_message(conn, conv, ts)?;
    let limit = limit.unwrap_or(50).clamp(1, 200) as usize;
    let (at, after) = match cursor {
        None => (-1_i64, String::new()),
        Some(c) => {
            let (a, u) = c.split_once('.').ok_or_else(cursor_bad)?;
            (a.parse().map_err(|_| cursor_bad())?, u.to_owned())
        }
    };
    let mut st = conn.prepare_cached(REACTORS_SQL)?;
    let rows: Vec<(String, i64)> = st
        .query_map(
            params![conv, i(ts), emoji, at, after, (limit + 1) as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<std::result::Result<_, _>>()?;
    let next_cursor = if rows.len() > limit {
        rows.get(limit - 1).map(|(u, c)| format!("{c}.{u}"))
    } else {
        None
    };
    let items = rows
        .into_iter()
        .take(limit)
        .map(|(user, at)| Reactor {
            user,
            at: at.max(0) as u64,
        })
        .collect();
    Ok(Page { items, next_cursor })
}

fn cursor_bad() -> StoreError {
    StoreError::InvalidRequest("bad cursor".into())
}

impl SqliteStorage {
    #[allow(clippy::too_many_arguments)]
    pub fn list_reactors(
        &self,
        ws: &str,
        viewer: &str,
        conv: &str,
        ts: Micros,
        emoji: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<Reactor>> {
        self.read(|c| list_reactors(c, ws, viewer, conv, ts, emoji, (cursor, limit)))
    }
}
