//! Mentions (P§8.7): derived from the `user`, `user_group` and `broadcast`
//! inlines of a message and from nothing else. Recipients are stored in
//! `message_mentions`; the per-user count in `conversation_members.mentions`
//! is always recounted from those rows (unread means `ts > last_read`), so
//! posts, edits, deletes and read markers cannot drift apart.

use std::collections::BTreeSet;

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Block, BroadcastScope, Content, Inline};
use serde_json::json;

use super::error::{Result, StoreError};
use super::ops::{self, ConvRow, Tx, i};
use super::types::{Audience, Perms};

/// What a message mentions, before it is resolved to people.
#[derive(Default, Debug)]
pub(crate) struct Scan {
    pub users: BTreeSet<String>,
    pub groups: BTreeSet<String>,
    pub here: bool,
    pub channel: bool,
    pub everyone: bool,
}

impl Scan {
    pub fn has_broadcast(&self) -> bool {
        self.here || self.channel || self.everyone
    }
}

pub(crate) fn scan(content: &Content) -> Scan {
    let mut s = Scan::default();
    blocks(&content.blocks, &mut s);
    s
}

fn blocks(bs: &[Block], s: &mut Scan) {
    for b in bs {
        match b {
            Block::Paragraph { inlines } | Block::Heading { inlines, .. } => inlines_of(inlines, s),
            Block::Quote { blocks: inner } => blocks(inner, s),
            Block::List { items, .. } => items.iter().for_each(|it| inlines_of(&it.inlines, s)),
            Block::Table { rows, .. } => rows.iter().flatten().for_each(|c| inlines_of(c, s)),
            // The text of an app's section, fields and context.
            Block::Unknown(v) => {
                for list in super::app_blocks::text_inlines(v) {
                    inlines_of(&list, s);
                }
            }
            _ => {}
        }
    }
}

fn inlines_of(inl: &[Inline], s: &mut Scan) {
    for i in inl {
        match i {
            Inline::User { id } => {
                s.users.insert(id.clone());
            }
            Inline::UserGroup { id } => {
                s.groups.insert(id.clone());
            }
            Inline::Broadcast { scope } => match scope {
                BroadcastScope::Here => s.here = true,
                BroadcastScope::Channel => s.channel = true,
                BroadcastScope::Everyone => s.everyone = true,
                BroadcastScope::Other(_) => {}
            },
            Inline::Link { inlines, .. } => inlines_of(inlines, s),
            _ => {}
        }
    }
}

/// What an edited message notified before the edit.
#[derive(Clone, Copy, Default)]
pub(crate) struct Prior<'a> {
    pub recipients: &'a [String],
    /// The message already held `@here`.
    pub had_here: bool,
}

/// The people a message notifies.
#[derive(Default, Debug)]
pub(crate) struct Recipients {
    /// Everyone notified, the author excluded.
    pub all: BTreeSet<String>,
    /// Those named by a `user` or `user_group` inline: they also follow the
    /// thread when the message is a reply.
    pub explicit: BTreeSet<String>,
}

/// Resolves `scan` for a message of `author` in `row`'s conversation.
/// Refuses broadcasts the author may not use (`policy: use_broadcast`) and
/// `@everyone` outside the general channel. `existing` are the recipients
/// already stored (`prior`, an edit): with `@here` still present they stay, so an edit
/// does not drop someone only because they went offline since; `prior.had_here`
/// says the message already had `@here` before the edit.
pub(crate) fn resolve(
    conn: &Connection,
    ws: &str,
    row: &ConvRow,
    author: &str,
    scan: &Scan,
    perms: &Perms,
    prior: Prior<'_>,
) -> Result<Recipients> {
    if scan.has_broadcast() && !perms.can_broadcast {
        return Err(StoreError::PolicyForbidden {
            policy: "use_broadcast",
            message: "You may not use @here, @channel or @everyone.".into(),
        });
    }
    if scan.has_broadcast() {
        // The channel may keep these mentions to its managers or to admins.
        let rule: String = conn.query_row(
            "SELECT broadcast FROM conversations WHERE id = ?1",
            [&row.id],
            |r| r.get(0),
        )?;
        if rule != "everyone" {
            let role = ops::workspace_role(conn, ws, author)?.unwrap_or_default();
            if !super::convs::broadcast_allowed(conn, &role, author, &row.id, &rule)? {
                return Err(StoreError::PolicyForbidden {
                    policy: "broadcast",
                    message: "This channel limits who may use @here, @channel and @everyone."
                        .into(),
                });
            }
        }
    }
    if scan.everyone && !row.is_general {
        return Err(StoreError::InvalidRequest(
            "@everyone only works in the general channel".into(),
        ));
    }
    let members: BTreeSet<String> = ops::conversation_audience(conn, &row.id)?
        .into_iter()
        .collect();
    let mut r = Recipients::default();
    for u in &scan.users {
        if members.contains(u) {
            r.explicit.insert(u.clone());
        }
    }
    for g in &scan.groups {
        let off: bool = conn
            .query_row(
                "SELECT disabled FROM user_groups WHERE id = ?1 AND workspace = ?2",
                params![g, ws],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if off {
            return Err(StoreError::InvalidRequest(
                "a disabled user group cannot be mentioned".into(),
            ));
        }
        let mut st = conn.prepare_cached(
            "SELECT m.user FROM user_group_members m JOIN user_groups g ON g.id = m.\"group\"
             WHERE g.id = ?1 AND g.workspace = ?2",
        )?;
        let users: Vec<String> = st
            .query_map(params![g, ws], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        r.explicit
            .extend(users.into_iter().filter(|u| members.contains(u)));
    }
    r.all = r.explicit.clone();
    if scan.channel || scan.everyone {
        r.all.extend(members.iter().cloned());
    }
    if scan.here {
        // Active people only: a socket that is open, a person who is not idle
        // and has not set themselves away. Presence counts when `@here` is first written, not when it is
        // edited later, or an edit would notify people who came online since.
        if !prior.had_here
            && let Some(live) = &perms.live
        {
            r.all
                .extend(members.iter().filter(|u| live.0.is_active(ws, u)).cloned());
        }
        r.all.extend(
            prior
                .recipients
                .iter()
                .filter(|u| members.contains(*u))
                .cloned(),
        );
    }
    if scan.channel || scan.everyone || scan.here {
        // Bots are not counted in broadcasts; a `user` inline naming one still is.
        let mut st = conn.prepare_cached(
            "SELECT cm.user FROM conversation_members cm JOIN users u ON u.id = cm.user
             WHERE cm.conversation = ?1 AND u.is_bot = 1",
        )?;
        let bots: Vec<String> = st
            .query_map([&row.id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for b in bots {
            if !r.explicit.contains(&b) {
                r.all.remove(&b);
            }
        }
    }
    if scan.channel || scan.everyone || scan.here {
        // Members who ignore channel-wide mentions here hear only the ones
        // that name them or one of their groups.
        let mut st = conn.prepare_cached(
            "SELECT user FROM conversation_members WHERE conversation = ?1 AND ignore_broadcasts = 1",
        )?;
        let ignoring: Vec<String> = st
            .query_map([&row.id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for u in ignoring {
            if !r.explicit.contains(&u) {
                r.all.remove(&u);
            }
        }
    }
    r.all.remove(author);
    r.explicit.remove(author);
    Ok(r)
}

/// Users recorded as mentioned by the message at `(conv, ts)`.
pub(crate) fn stored(conn: &Connection, conv: &str, ts: u64) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT user FROM message_mentions WHERE conversation = ?1 AND ts = ?2 ORDER BY user",
    )?;
    Ok(st
        .query_map(params![conv, i(ts)], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Recounts the unread mentions of `user` in `conv` into the member row.
/// Returns `(old, new)`, or `None` when the user is not a member.
pub(crate) fn recount(conn: &Connection, conv: &str, user: &str) -> Result<Option<(u32, u32)>> {
    let old: Option<u32> = conn
        .query_row(
            "SELECT mentions FROM conversation_members WHERE conversation = ?1 AND user = ?2",
            params![conv, user],
            |r| r.get(0),
        )
        .optional()?;
    let Some(old) = old else { return Ok(None) };
    let new: u32 = conn.query_row(
        "SELECT COUNT(*) FROM message_mentions
         WHERE conversation = ?1 AND user = ?2
           AND ts > (SELECT last_read FROM conversation_members WHERE conversation = ?1 AND user = ?2)",
        params![conv, user],
        |r| r.get(0),
    )?;
    if new != old {
        conn.execute(
            "UPDATE conversation_members SET mentions = ?3 WHERE conversation = ?1 AND user = ?2",
            params![conv, user, new],
        )?;
    }
    Ok(Some((old, new)))
}

/// Recounts `users` and tells each one whose count changed.
pub(crate) fn recount_all(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    users: &[String],
) -> Result<()> {
    for u in users {
        if let Some((old, new)) = recount(tx.conn, conv, u)?
            && old != new
        {
            tx.emit(
                ws,
                Some(conv),
                Audience::User(u.clone()),
                "mentions_changed",
                json!({ "conversation": conv, "user": u, "ts": ts }),
            )?;
        }
    }
    Ok(())
}

/// Makes the stored recipients of `(conv, ts)` equal `now`, given they were
/// `existing`: inserts and deletes the difference, recounts and notifies the
/// affected users. Returns the users added.
pub(crate) fn record(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    now: &BTreeSet<String>,
    existing: &[String],
) -> Result<BTreeSet<String>> {
    let before: BTreeSet<&String> = existing.iter().collect();
    let added: BTreeSet<String> = now
        .iter()
        .filter(|u| !before.contains(u))
        .cloned()
        .collect();
    let removed: Vec<String> = existing
        .iter()
        .filter(|u| !now.contains(*u))
        .cloned()
        .collect();
    for u in &added {
        tx.conn.execute(
            "INSERT OR IGNORE INTO message_mentions (conversation, ts, user) VALUES (?1, ?2, ?3)",
            params![conv, i(ts), u],
        )?;
    }
    for u in &removed {
        tx.conn.execute(
            "DELETE FROM message_mentions WHERE conversation = ?1 AND ts = ?2 AND user = ?3",
            params![conv, i(ts), u],
        )?;
    }
    let touched: Vec<String> = added.iter().cloned().chain(removed).collect();
    recount_all(tx, ws, conv, ts, &touched)?;
    Ok(added)
}

/// Rebuilds the mention rows of the messages of the temp table `imp_msg`
/// (`conversation`, `ts`) from their content, then recounts the unread
/// mention counters of every member of the conversations they are in. Used by
/// the archive import, which writes no events. `@here` is presence-bound and
/// is not rebuilt.
pub(crate) fn rebuild_imported(conn: &Connection) -> Result<()> {
    let mut convs = conn.prepare("SELECT DISTINCT conversation FROM imp_msg")?;
    let convs: Vec<String> = convs
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for conv in &convs {
        let ws: String = conn.query_row(
            "SELECT workspace FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        let is_general: bool = conn.query_row(
            "SELECT is_general FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        let members: BTreeSet<String> = ops::conversation_audience(conn, conv)?
            .into_iter()
            .collect();
        let bots: BTreeSet<String> = {
            let mut st = conn.prepare_cached(
                "SELECT cm.user FROM conversation_members cm JOIN users u ON u.id = cm.user
                 WHERE cm.conversation = ?1 AND u.is_bot = 1",
            )?;
            st.query_map([conv], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        let mut st = conn.prepare(
            "SELECT m.ts, m.author, m.content_json FROM messages m
             JOIN imp_msg i ON i.conversation = m.conversation AND i.ts = m.ts
             WHERE m.conversation = ?1 AND m.deleted = 0 AND m.kind IN ('user', 'webhook')
               AND m.content_json IS NOT NULL",
        )?;
        let rows: Vec<(i64, Option<String>, String)> = st
            .query_map([conv], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        for (ts, author, json) in rows {
            let Ok(content) = serde_json::from_str::<Content>(&json) else {
                continue;
            };
            let scan = scan(&content);
            let mut explicit: BTreeSet<String> = scan
                .users
                .iter()
                .filter(|u| members.contains(*u))
                .cloned()
                .collect();
            for g in &scan.groups {
                let mut st = conn.prepare_cached(
                    "SELECT m.user FROM user_group_members m JOIN user_groups g ON g.id = m.\"group\"
                     WHERE g.id = ?1 AND g.workspace = ?2",
                )?;
                let users: Vec<String> = st
                    .query_map(params![g, ws], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?;
                explicit.extend(users.into_iter().filter(|u| members.contains(u)));
            }
            let mut all = explicit.clone();
            if scan.channel || (scan.everyone && is_general) {
                all.extend(members.iter().filter(|u| !bots.contains(*u)).cloned());
            }
            if let Some(a) = &author {
                all.remove(a);
            }
            for u in all {
                conn.execute(
                    "INSERT OR IGNORE INTO message_mentions (conversation, ts, user) VALUES (?1, ?2, ?3)",
                    params![conv, ts, u],
                )?;
            }
        }
        conn.execute(
            "UPDATE conversation_members SET mentions = (
               SELECT COUNT(*) FROM message_mentions mm
               WHERE mm.conversation = conversation_members.conversation
                 AND mm.user = conversation_members.user
                 AND mm.ts > conversation_members.last_read)
             WHERE conversation = ?1",
            [conv],
        )?;
    }
    Ok(())
}
