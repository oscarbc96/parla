//! Polls (protocol 9.40.4): a message with a `poll` block. The block stored
//! in the message holds only the poll id; every frame renders it from the
//! tables for its viewer, so `my_votes` differs between viewers.

use std::collections::HashMap;

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Block, Content, Inline, Message, MessageKind, PostMessage, TextStyle};
use serde_json::{Value, json};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, Perms};

pub const KIND_POLL_CLOSE: &str = "poll_close";
const MAX_YEAR_US: u64 = 366 * 86_400 * 1_000_000;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// A poll to create.
pub struct NewPoll {
    pub question: String,
    pub options: Vec<String>,
    pub multiple: bool,
    pub anonymous: bool,
    pub closes_at: Option<u64>,
}

fn job_key(id: &str) -> String {
    format!("poll:{id}")
}

fn updated(tx: &mut Tx, ws: &str, conv: &str, ts: u64) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_updated",
        json!({ "conversation": conv, "ts": ts }),
    )
}

struct PollRow {
    id: String,
    author: String,
    multiple: bool,
    closes_at: Option<u64>,
    closed: bool,
}

fn poll_at(conn: &Connection, conv: &str, ts: u64) -> Result<PollRow> {
    conn.query_row(
        "SELECT id, author, multiple, closes_at, closed FROM polls
         WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts)],
        |r| {
            Ok(PollRow {
                id: r.get(0)?,
                author: r.get(1)?,
                multiple: r.get(2)?,
                closes_at: r.get::<_, Option<i64>>(3)?.map(u),
                closed: r.get(4)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("poll".into()))
}

fn is_closed(p: &PollRow, now: u64) -> bool {
    p.closed || p.closes_at.is_some_and(|c| c <= now)
}

/// The block of poll `id` as `viewer` sees it.
fn render(conn: &Connection, viewer: &str, id: &str) -> Result<Option<Value>> {
    let row: Option<(String, bool, bool, Option<i64>, bool)> = conn
        .query_row(
            "SELECT question, multiple, anonymous, closes_at, closed FROM polls WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((question, multiple, anonymous, closes_at, closed)) = row else {
        return Ok(None);
    };
    let mut votes: HashMap<String, Vec<String>> = HashMap::new();
    let mut mine = vec![];
    let mut voters = std::collections::BTreeSet::new();
    let mut st =
        conn.prepare_cached("SELECT option, user FROM poll_votes WHERE poll = ?1 ORDER BY user")?;
    for r in st.query_map([id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (o, user) = r?;
        if user == viewer {
            mine.push(o.clone());
        }
        voters.insert(user.clone());
        votes.entry(o).or_default().push(user);
    }
    let mut st =
        conn.prepare_cached("SELECT id, text FROM poll_options WHERE poll = ?1 ORDER BY position")?;
    let options: Vec<Value> = st
        .query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .map(|r| {
            let (oid, text) = r?;
            let who = votes.get(&oid).cloned().unwrap_or_default();
            let mut o = json!({ "id": oid, "text": text, "votes": who.len() });
            if !anonymous {
                o["voters"] = json!(who);
            }
            Ok(o)
        })
        .collect::<Result<_>>()?;
    let mut b = json!({
        "type": "poll", "id": id, "question": question, "options": options,
        "multiple": multiple, "anonymous": anonymous, "closed": closed,
        "total_voters": voters.len(), "my_votes": mine,
    });
    if let Some(c) = closes_at {
        b["closes_at"] = json!(u(c));
    }
    Ok(Some(b))
}

/// Renders the poll blocks of `msgs` for `viewer`.
pub(crate) fn fill(conn: &Connection, viewer: &str, msgs: &mut [Message]) -> Result<()> {
    for m in msgs.iter_mut() {
        if m.kind == MessageKind::Deleted {
            continue;
        }
        let Some(c) = m.content.as_mut() else {
            continue;
        };
        for b in &mut c.blocks {
            if let Block::Unknown(v) = b
                && v["type"] == "poll"
                && let Some(id) = v["id"].as_str().map(str::to_owned)
                && let Some(full) = render(conn, viewer, &id)?
            {
                *v = full;
            }
        }
    }
    Ok(())
}

/// A message is being deleted: its poll goes with it.
pub(crate) fn on_message_deleting(conn: &Connection, conv: &str, ts: u64) -> Result<()> {
    let id: Option<String> = conn
        .query_row(
            "SELECT id FROM polls WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = id {
        conn.execute("DELETE FROM poll_votes WHERE poll = ?1", [&id])?;
        conn.execute("DELETE FROM poll_options WHERE poll = ?1", [&id])?;
        conn.execute("DELETE FROM polls WHERE id = ?1", [&id])?;
        super::jobs::disarm(conn, &job_key(&id))?;
    }
    Ok(())
}

fn close(tx: &mut Tx, ws: &str, conv: &str, ts: u64, p: &PollRow) -> Result<()> {
    tx.conn.execute(
        "UPDATE polls SET closed = 1, closed_at = ?2 WHERE id = ?1",
        params![p.id, i(tx.now)],
    )?;
    super::jobs::disarm(tx.conn, &job_key(&p.id))?;
    updated(tx, ws, conv, ts)
}

impl SqliteStorage {
    pub fn create_poll(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        req: &NewPoll,
        perms: &Perms,
    ) -> Result<Committed<Message>> {
        self.write(|t| {
            let q = req.question.trim();
            if q.is_empty() || q.chars().count() > 300 || q.chars().any(char::is_control) {
                return Err(bad("question is 1 to 300 characters"));
            }
            if !(2..=10).contains(&req.options.len()) {
                return Err(bad("a poll has 2 to 10 options"));
            }
            let mut texts: Vec<String> = vec![];
            for o in &req.options {
                let o = o.trim();
                if o.is_empty() || o.chars().count() > 100 || o.chars().any(char::is_control) {
                    return Err(bad("an option is 1 to 100 characters"));
                }
                if texts.iter().any(|x| x == o) {
                    return Err(bad("options must differ"));
                }
                texts.push(o.to_owned());
            }
            if let Some(c) = req.closes_at
                && (c <= t.now || c > t.now + MAX_YEAR_US)
            {
                return Err(bad("closes_at is in the future, at most a year ahead"));
            }
            let m = ops::post_message(t, ws, user, conv, PostMessage::text(q), perms)?;
            let id = new_id("pl_");
            t.conn.execute(
                "INSERT INTO polls (id, workspace, conversation, ts, author, question, multiple, anonymous, closes_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![id, ws, conv, i(m.ts), user, q, req.multiple, req.anonymous, req.closes_at.map(i)],
            )?;
            for (n, text) in texts.iter().enumerate() {
                t.conn.execute(
                    "INSERT INTO poll_options (poll, id, position, text) VALUES (?1, ?2, ?3, ?4)",
                    params![id, format!("o{}", n + 1), n as i64, text],
                )?;
            }
            let content = Content {
                blocks: vec![
                    Block::Paragraph {
                        inlines: vec![Inline::Text {
                            text: q.to_owned(),
                            style: TextStyle::default(),
                        }],
                    },
                    Block::Unknown(json!({ "type": "poll", "id": id })),
                ],
            };
            t.conn.execute(
                "UPDATE messages SET content_json = ?3 WHERE conversation = ?1 AND ts = ?2",
                params![conv, i(m.ts), serde_json::to_string(&content)?],
            )?;
            if let Some(c) = req.closes_at {
                super::jobs::arm(t.conn, KIND_POLL_CLOSE, c, &json!({ "id": id }), &job_key(&id))?;
                t.arm_job();
            }
            Ok(ops::load_message(t.conn, user, conv, m.ts)?.expect("just posted"))
        })
    }

    /// Records, changes (`options` replaces the vote) or retracts (empty) the
    /// caller's vote.
    pub fn vote_poll(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: u64,
        options: &[String],
    ) -> Result<Committed<Message>> {
        self.write(|t| {
            let row = ops::require_member(t.conn, ws, user, conv)?;
            if row.archived {
                return Err(StoreError::Conflict("the conversation is archived".into()));
            }
            let p = poll_at(t.conn, conv, ts)?;
            if is_closed(&p, t.now) {
                return Err(StoreError::Conflict("the poll is closed".into()));
            }
            let mut seen = std::collections::BTreeSet::new();
            for o in options {
                if !seen.insert(o.clone()) {
                    return Err(bad("an option is listed twice"));
                }
                let known: bool = t.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM poll_options WHERE poll = ?1 AND id = ?2)",
                    params![p.id, o],
                    |r| r.get(0),
                )?;
                if !known {
                    return Err(bad("an option does not exist"));
                }
            }
            if !p.multiple && options.len() > 1 {
                return Err(bad("this poll takes one option"));
            }
            t.conn.execute(
                "DELETE FROM poll_votes WHERE poll = ?1 AND user = ?2",
                params![p.id, user],
            )?;
            for o in options {
                t.conn.execute(
                    "INSERT INTO poll_votes (poll, user, option) VALUES (?1, ?2, ?3)",
                    params![p.id, user, o],
                )?;
            }
            updated(t, ws, conv, ts)?;
            ops::get_message(t.conn, ws, user, conv, ts)
        })
    }

    /// Closes a poll: its author or an admin.
    pub fn close_poll(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: u64,
        admin_ok: bool,
    ) -> Result<Committed<Message>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, user)?;
            ops::require_read(t.conn, ws, user, conv)?;
            let p = poll_at(t.conn, conv, ts)?;
            if p.author != user && !(admin_ok && matches!(role.as_str(), "owner" | "admin")) {
                return Err(StoreError::Forbidden(
                    "only the author or an admin closes a poll".into(),
                ));
            }
            if is_closed(&p, t.now) {
                return Err(StoreError::Conflict("the poll is closed".into()));
            }
            close(t, ws, conv, ts, &p)?;
            ops::get_message(t.conn, ws, user, conv, ts)
        })
    }

    /// The scheduler: closes poll `id` when its time has come.
    pub fn close_poll_due(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let found: Option<(String, String, u64, String)> = t
                .conn
                .query_row(
                    "SELECT workspace, conversation, ts, id FROM polls WHERE id = ?1 AND closed = 0",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, u(r.get(2)?), r.get(3)?)),
                )
                .optional()?;
            let Some((ws, conv, ts, _)) = found else {
                return Ok(());
            };
            let p = poll_at(t.conn, &conv, ts)?;
            if p.closes_at.is_some_and(|c| c > t.now) {
                return Ok(());
            }
            close(t, &ws, &conv, ts, &p)
        })
    }
}
