//! Sharing (P 9.8): forwarded messages and permalinks. A forward
//! stores a pointer to the original message, never a copy; the pointer is
//! resolved for each viewer whenever the message is read.

use std::collections::HashMap;

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{ForwardRef, Forwarded, Message, MessageKind, PermalinkTarget};

use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;

fn not_found() -> StoreError {
    StoreError::NotFound("message".into())
}

/// The message a post may forward: readable by `user`, live, written by a
/// person or a webhook. A forward of a forward points at the original.
pub(crate) fn resolve_source(
    conn: &Connection,
    ws: &str,
    user: &str,
    r: &ForwardRef,
) -> Result<(String, u64)> {
    ops::require_read(conn, ws, user, &r.conversation).map_err(|_| not_found())?;
    let found: Option<(String, bool, Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT kind, deleted, fwd_conversation, fwd_ts FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![r.conversation, i(r.ts)],
            |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?)),
        )
        .optional()?;
    match found {
        Some((kind, false, fc, ft)) if kind == "user" || kind == "webhook" => Ok(match (fc, ft) {
            (Some(c), Some(t)) => (c, u(t)),
            _ => (r.conversation.clone(), r.ts),
        }),
        _ => Err(not_found()),
    }
}

/// Records on the message just inserted what it forwards.
pub(crate) fn attach(tx: &Tx, conv: &str, ts: u64, source: &(String, u64)) -> Result<()> {
    tx.conn.execute(
        "UPDATE messages SET fwd_conversation = ?3, fwd_ts = ?4 WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts), source.0, i(source.1)],
    )?;
    Ok(())
}

fn stub(state: &str, conversation: &str, ts: u64) -> Forwarded {
    Forwarded {
        conversation: conversation.to_owned(),
        ts,
        state: state.to_owned(),
        message: None,
    }
}

/// Sets `forwarded` on the messages of `msgs` (all in `conv`) that forward
/// something, as `viewer` sees the source. One statement for any number of
/// messages, plus one read of each source.
pub(crate) fn fill_forwarded(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    msgs: &mut [Message],
) -> Result<()> {
    let live = || msgs.iter().filter(|m| m.kind != MessageKind::Deleted);
    let (Some(lo), Some(hi)) = (live().map(|m| m.ts).min(), live().map(|m| m.ts).max()) else {
        return Ok(());
    };
    let mut refs: HashMap<u64, (String, u64)> = HashMap::new();
    let mut st = conn.prepare_cached(
        "SELECT ts, fwd_conversation, fwd_ts FROM messages
         WHERE conversation = ?1 AND ts BETWEEN ?2 AND ?3 AND fwd_conversation IS NOT NULL",
    )?;
    for r in st.query_map(params![conv, i(lo), i(hi)], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (ts, c, t) = r?;
        refs.insert(u(ts), (c, u(t)));
    }
    if refs.is_empty() {
        return Ok(());
    }
    // One read of the sources per distinct source conversation.
    let mut convs: Vec<&String> = refs.values().map(|(c, _)| c).collect();
    convs.sort();
    convs.dedup();
    let mut loaded: HashMap<(String, u64), Message> = HashMap::new();
    let mut readable: HashMap<String, bool> = HashMap::new();
    for c in convs {
        let ws: Option<String> = conn
            .query_row(
                "SELECT workspace FROM conversations WHERE id = ?1",
                [c],
                |r| r.get(0),
            )
            .optional()?;
        let can = ws.is_some_and(|ws| ops::require_read(conn, &ws, viewer, c).is_ok());
        readable.insert(c.clone(), can);
        if can {
            let mut tss: Vec<u64> = refs
                .values()
                .filter(|(rc, _)| rc == c)
                .map(|(_, t)| *t)
                .collect();
            tss.sort_unstable();
            tss.dedup();
            for inner in ops::load_messages(conn, viewer, c, &tss)? {
                loaded.insert((c.clone(), inner.ts), inner);
            }
        }
    }
    for m in msgs.iter_mut() {
        let Some((c, t)) = refs.get(&m.ts) else {
            continue;
        };
        if m.kind == MessageKind::Deleted {
            continue;
        }
        m.forwarded = Some(if !readable.get(c).copied().unwrap_or(false) {
            // Neutral: no ids, no content, no hint whether it still exists.
            stub("no_access", "", 0)
        } else {
            match loaded.get(&(c.clone(), *t)) {
                Some(inner) if inner.kind != MessageKind::Deleted => Forwarded {
                    conversation: c.clone(),
                    ts: *t,
                    state: "ok".into(),
                    message: Some(Box::new(inner.clone())),
                },
                _ => stub("deleted", c, *t),
            }
        });
    }
    Ok(())
}

/// Where the message, document or list with this `uuid` is, for a viewer who
/// can read it. Anything else is `404`, whatever the reason.
pub(crate) fn permalink(conn: &Connection, viewer: &str, uuid: &str) -> Result<PermalinkTarget> {
    let found: Option<(String, String, i64, Option<i64>)> = conn
        .query_row(
            "SELECT c.workspace, m.conversation, m.ts, m.thread_root
             FROM messages m JOIN conversations c ON c.id = m.conversation
             WHERE m.uuid = ?1 AND m.deleted = 0",
            [uuid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((ws, conv, ts, root)) = found {
        ops::require_read(conn, &ws, viewer, &conv).map_err(|_| not_found())?;
        return Ok(PermalinkTarget {
            kind: "message".into(),
            workspace: ws,
            conversation: Some(conv),
            ts: Some(u(ts)),
            thread_root: root.map(u),
            document: None,
            list: None,
            title: None,
        });
    }
    if let Some(d) = super::documents::by_uuid(conn, viewer, uuid)? {
        return Ok(PermalinkTarget {
            kind: "document".into(),
            workspace: d.0,
            conversation: None,
            ts: None,
            thread_root: None,
            document: Some(d.1),
            list: None,
            title: Some(d.2),
        });
    }
    if let Some(l) = super::lists::by_uuid(conn, viewer, uuid)? {
        return Ok(PermalinkTarget {
            kind: "list".into(),
            workspace: l.0,
            conversation: None,
            ts: None,
            thread_root: None,
            document: None,
            list: Some(l.1),
            title: Some(l.2),
        });
    }
    Err(not_found())
}

impl SqliteStorage {
    /// [`Storage::post_message_as`](super::Storage::post_message_as) with the
    /// `forwarded` and `draft_id` fields of the request body.
    pub fn post_message_ext(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        post: parla_protocol::PostMessage,
        perms: &super::types::Perms,
        extras: &parla_protocol::PostExtras,
    ) -> Result<super::types::Committed<Message>> {
        self.write(|t| ops::post_message_ex(t, ws, user, conv, post, perms, extras))
    }

    /// `GET /v1/permalinks/{uuid}`.
    pub fn permalink_target(&self, viewer: &str, uuid: &str) -> Result<PermalinkTarget> {
        self.read(|c| permalink(c, viewer, uuid))
    }
}
