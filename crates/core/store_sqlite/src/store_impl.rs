//! `impl Store for SqliteStore`: writes run as jobs on the writer thread,
//! reads on the reader threads.

use std::collections::HashMap;
use std::sync::Arc;

use domain::{
    ClientMsgId, ComposedText, Conversation, ConversationId, ConversationKind, DeliveryState,
    DraftKey, ExtCodec, ExtKind, Gap, Member, Message, MessageId, MessageTs, OutboxItem, PersistOp,
    SearchHit, UserId, sync,
};
use futures::future::BoxFuture;
use rusqlite::{Connection, Row, params};
use settings::WorkspaceKey;
use store::{Draft, Store, StoreError};

use crate::err::other as db;
use crate::thread::SqliteStore;

type Codec = Arc<dyn ExtCodec>;

/// Ids per `messages_by_ids` statement: two variables each, under SQLite's
/// limit of 999 on old builds.
const BY_IDS_CHUNK: usize = 400;

/// Numeric sort key (`secs * 1e6 + micros`) matching `MessageTs` ordering for
/// well-formed timestamps; unparsable text sorts first.
fn ts_key(ts: &MessageTs) -> i64 {
    let s: &str = &ts.0;
    let (secs, frac) = s.split_once('.').unwrap_or((s, ""));
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if secs.is_empty() || !digits(secs) || !digits(frac) || frac.len() > 6 {
        return 0;
    }
    let Ok(secs) = secs.parse::<i64>() else {
        return 0;
    };
    let micros: i64 = format!("{frac:0<6}").parse().unwrap_or(0);
    secs.saturating_mul(1_000_000).saturating_add(micros)
}

fn t(s: &Option<MessageTs>) -> Option<&str> {
    s.as_ref().map(|t| &*t.0)
}

/// The canonical text a timestamp is stored under, so spellings that compare
/// equal (`1.5` and `1.500000`) are one row in a table keyed by text.
pub(crate) fn ts_text(ts: &MessageTs) -> String {
    ts.normalized().0.to_string()
}

fn ts_opt(s: &Option<MessageTs>) -> Option<String> {
    s.as_ref().map(ts_text)
}

fn mts(s: String) -> MessageTs {
    MessageTs(Arc::from(s))
}

fn kind_to_int(k: ConversationKind) -> i64 {
    match k {
        ConversationKind::Channel => 0,
        ConversationKind::PrivateChannel => 1,
        ConversationKind::Direct => 2,
        ConversationKind::Group => 3,
    }
}

fn kind_from_int(i: i64) -> ConversationKind {
    match i {
        1 => ConversationKind::PrivateChannel,
        2 => ConversationKind::Direct,
        3 => ConversationKind::Group,
        _ => ConversationKind::Channel,
    }
}

const MSG_COLS: &str = "conversation_id, ts, thread_ts, broadcast, author, text, plain, \
    mentions, files, reactions, reply_count, latest_reply, reply_users, edited_ts, \
    client_msg_id, ext, notice";

/// [`MSG_COLS`] qualified with a table alias, for joins where a bare column
/// name is ambiguous.
pub(crate) fn msg_cols(alias: &str) -> String {
    MSG_COLS
        .split(',')
        .map(|c| format!("{alias}.{}", c.trim()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The window query: one conversation's messages older than `(?2, ?4)` in
/// `(ts_key, ts)` order, newest first. `ts_key <= ?2` keeps the plain range
/// seek; the pair keeps messages that share a `ts_key` (unparsable ids all
/// have 0) from being skipped. Shared with the query-plan test.
pub(crate) fn window_sql() -> String {
    format!(
        "SELECT {MSG_COLS} FROM messages WHERE conversation_id = ?1 \
         AND ts_key <= ?2 AND (ts_key < ?2 OR ts < ?4) \
         AND NOT (thread_ts IS NOT NULL AND thread_ts <> ts AND broadcast = 0) \
         ORDER BY ts_key DESC, ts DESC LIMIT ?3"
    )
}

/// The thread query: the root and its replies in `(ts_key, ts)` order. Two
/// index seeks instead of `ts = ?2 OR thread_ts = ?2`, which made SQLite scan
/// the whole conversation through `messages_window`: the replies by
/// `messages_thread` (forced, as the planner otherwise takes a primary key
/// range over the conversation), the root by the primary key. A root that stores its own
/// ts as `thread_ts` is already in the first seek, so the second skips it.
/// Shared with the query-plan test.
pub(crate) fn thread_sql() -> String {
    format!(
        "SELECT {MSG_COLS} FROM (\
           SELECT {MSG_COLS}, ts_key FROM messages INDEXED BY messages_thread \
           WHERE conversation_id = ?1 AND thread_ts = ?2 \
           UNION ALL \
           SELECT {MSG_COLS}, ts_key FROM messages WHERE conversation_id = ?1 AND ts = ?2 \
             AND (thread_ts IS NULL OR thread_ts <> ?2)) \
         ORDER BY ts_key ASC, ts ASC LIMIT ?3"
    )
}

/// The messages holding one file (`?1`), found through `message_files`.
pub(crate) fn file_holders_sql() -> String {
    "SELECT m.conversation_id, m.ts, m.files FROM message_files f \
     JOIN messages m ON m.conversation_id = f.conversation_id AND m.ts = f.ts \
     WHERE f.file_id = ?1"
        .into()
}

/// The Files tab query: one conversation's messages with files before
/// `(?2, ?4)` in `(ts_key, ts)` order, newest first, thread replies included.
/// Comparing the pair keeps messages that share a `ts_key` (unparsable ids
/// all have 0) from being skipped at a page boundary. Served by
/// `messages_files`.
pub(crate) fn files_sql() -> String {
    format!(
        "SELECT {MSG_COLS} FROM messages WHERE conversation_id = ?1 \
         AND (ts_key < ?2 OR (ts_key = ?2 AND ts < ?4)) \
         AND files IS NOT NULL ORDER BY ts_key DESC, ts DESC LIMIT ?3"
    )
}

/// The `latest_all` query: the conversation list from `conversations` and one
/// `messages_window` seek per conversation for its latest channel message
/// (never a scan of the whole messages index). The inner query walks back
/// from the newest and stops at the first channel message. Shared with the
/// query-plan test.
pub(crate) fn latest_sql() -> &'static str {
    "SELECT conversations.id, (SELECT m.ts FROM messages m \
       WHERE m.conversation_id = conversations.id \
       AND NOT (m.thread_ts IS NOT NULL AND m.thread_ts <> m.ts AND m.broadcast = 0) \
       ORDER BY m.ts_key DESC, m.ts DESC LIMIT 1) \
     FROM conversations"
}

pub(crate) fn message_from_row(r: &Row, codec: &Codec) -> Result<Message, StoreError> {
    let s = |i: usize| r.get::<_, String>(i).map_err(db);
    let os = |i: usize| r.get::<_, Option<String>>(i).map_err(db);
    let blob = |i: usize| r.get::<_, Option<Vec<u8>>>(i).map_err(db);
    let text: Arc<str> = Arc::from(s(5)?);
    Ok(Message {
        id: MessageId {
            conversation: ConversationId(Arc::from(s(0)?)),
            ts: mts(s(1)?),
        },
        author: os(4)?.map(|a| UserId(Arc::from(a))),
        text,
        thread_root: os(2)?.map(mts),
        reply_count: r.get::<_, Option<u32>>(10).map_err(db)?.unwrap_or(0),
        edited: os(13)?.map(mts),
        client_msg_id: os(14)?.map(|c| ClientMsgId(Arc::from(c))),
        state: DeliveryState::Delivered,
        ext: store::rows::decode_ext(codec, ExtKind::Message, blob(15)?),
        plain: Arc::from(s(6)?),
        mentions: store::rows::decode_mentions(blob(7)?)?,
        reactions: store::rows::decode_reactions(blob(9)?)?,
        files: store::rows::decode_files(blob(8)?, codec)?,
        latest_reply: os(11)?.map(mts),
        reply_users: store::rows::decode_users(blob(12)?)?,
        broadcast: r.get::<_, i64>(3).map_err(db)? != 0,
        pinned: false,
        saved: false,
        notice: r.get::<_, i64>(16).map_err(db)? != 0,
        // Ephemeral messages are never stored.
        ephemeral: false,
    })
}

fn query_messages(
    c: &Connection,
    codec: &Codec,
    sql: &str,
    p: impl rusqlite::Params,
) -> Result<Vec<Message>, StoreError> {
    let mut st = c.prepare_cached(sql).map_err(db)?;
    let mut rows = st.query(p).map_err(db)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(db)? {
        out.push(message_from_row(r, codec)?);
    }
    Ok(out)
}

fn upsert_message(
    c: &Connection,
    codec: &Codec,
    conversation: &ConversationId,
    m: &Message,
) -> Result<(), StoreError> {
    let mut st = c
        .prepare_cached(
            "INSERT INTO messages (conversation_id, ts, ts_key, thread_ts, broadcast, author, \
             text, plain, mentions, files, reactions, reply_count, latest_reply, reply_users, \
             edited_ts, client_msg_id, ext, notice) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18) \
             ON CONFLICT (conversation_id, ts) DO UPDATE SET \
             thread_ts = excluded.thread_ts, broadcast = excluded.broadcast, \
             author = excluded.author, text = excluded.text, plain = excluded.plain, \
             mentions = excluded.mentions, files = excluded.files, \
             reactions = excluded.reactions, reply_count = excluded.reply_count, \
             latest_reply = excluded.latest_reply, reply_users = excluded.reply_users, \
             edited_ts = excluded.edited_ts, \
             client_msg_id = COALESCE(excluded.client_msg_id, client_msg_id), \
             ext = excluded.ext, notice = excluded.notice",
        )
        .map_err(db)?;
    st.execute(params![
        &*conversation.0,
        ts_text(&m.id.ts),
        ts_key(&m.id.ts),
        ts_opt(&m.thread_root),
        m.broadcast,
        m.author.as_ref().map(|a| &*a.0),
        &*m.text,
        &*m.plain,
        store::rows::encode_mentions(&m.mentions)?,
        store::rows::encode_files(&m.files, codec)?,
        store::rows::encode_reactions(&m.reactions)?,
        m.reply_count,
        ts_opt(&m.latest_reply),
        store::rows::encode_users(&m.reply_users)?,
        ts_opt(&m.edited),
        m.client_msg_id.as_ref().map(|c| &*c.0),
        store::rows::encode_ext(codec, ExtKind::Message, &m.ext),
        m.notice,
    ])
    .map_err(db)?;
    Ok(())
}

fn load_gaps(c: &Connection, conv: &ConversationId) -> Result<Vec<Gap>, StoreError> {
    let mut st = c
        .prepare_cached("SELECT after_ts, before_ts FROM gaps WHERE conversation_id = ?1")
        .map_err(db)?;
    let mut rows = st.query([&*conv.0]).map_err(db)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(db)? {
        out.push(Gap {
            conversation: conv.clone(),
            after: mts(r.get::<_, String>(0).map_err(db)?).normalized(),
            before: mts(r.get::<_, String>(1).map_err(db)?).normalized(),
        });
    }
    Ok(out)
}

fn save_gaps(c: &Connection, conv: &ConversationId, gaps: &[Gap]) -> Result<(), StoreError> {
    c.execute("DELETE FROM gaps WHERE conversation_id = ?1", [&*conv.0])
        .map_err(db)?;
    let mut st = c
        .prepare_cached("INSERT INTO gaps (conversation_id, after_ts, before_ts) VALUES (?1,?2,?3)")
        .map_err(db)?;
    for g in gaps {
        st.execute(params![&*conv.0, ts_text(&g.after), ts_text(&g.before)])
            .map_err(db)?;
    }
    Ok(())
}

/// What is stored around a page's oldest and newest message, in the channel
/// window's `(ts_key, ts)` order and with its thread-reply filter.
fn neighbours(
    c: &Connection,
    conv: &ConversationId,
    oldest: &MessageTs,
    newest: &MessageTs,
) -> Result<sync::Neighbours, StoreError> {
    use rusqlite::OptionalExtension;
    const SHOWN: &str = "NOT (thread_ts IS NOT NULL AND thread_ts <> ts AND broadcast = 0)";
    let one = |sql: &str, t: &MessageTs| {
        c.prepare_cached(sql)
            .and_then(|mut st| {
                st.query_row(params![&*conv.0, ts_key(t), ts_text(t)], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
            })
            .map_err(db)
    };
    let below = one(
        &format!(
            "SELECT ts FROM messages WHERE conversation_id = ?1              AND ts_key <= ?2 AND (ts_key < ?2 OR ts < ?3) AND {SHOWN}              ORDER BY ts_key DESC, ts DESC LIMIT 1"
        ),
        oldest,
    )?;
    let above = one(
        &format!(
            "SELECT ts FROM messages WHERE conversation_id = ?1              AND ts_key >= ?2 AND (ts_key > ?2 OR ts > ?3) AND {SHOWN}              ORDER BY ts_key ASC, ts ASC LIMIT 1"
        ),
        newest,
    )?;
    let stored = |t: &MessageTs| {
        c.prepare_cached("SELECT 1 FROM messages WHERE conversation_id = ?1 AND ts = ?2")
            .and_then(|mut st| st.exists(params![&*conv.0, ts_text(t)]))
            .map_err(db)
    };
    Ok(sync::Neighbours {
        below: below.map(|t| mts(t).normalized()),
        above: above.map(|t| mts(t).normalized()),
        oldest_stored: stored(oldest)?,
        newest_stored: stored(newest)?,
    })
}

fn conversation_from_row(r: &Row, codec: &Codec) -> Result<Conversation, StoreError> {
    let os = |i: usize| r.get::<_, Option<String>>(i).map_err(db);
    let flag = |i: usize| r.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0) != 0);
    Ok(Conversation {
        id: ConversationId(Arc::from(r.get::<_, String>(0).map_err(db)?)),
        kind: kind_from_int(r.get(1).map_err(db)?),
        name: Arc::from(r.get::<_, String>(2).map_err(db)?),
        peer: os(3)?.map(|p| UserId(Arc::from(p))),
        is_member: flag(4).map_err(db)?,
        is_archived: flag(5).map_err(db)?,
        is_open: r
            .get::<_, Option<i64>>(15)
            .map_err(db)?
            .is_none_or(|v| v != 0),
        is_muted: flag(6).map_err(db)?,
        last_read: os(7)?.map(mts),
        latest: os(8)?.map(mts),
        unread: flag(9).map_err(db)?,
        mentions: r.get::<_, Option<u32>>(10).map_err(db)?.unwrap_or(0),
        thread_mentions: r.get::<_, Option<u32>>(17).map_err(db)?.unwrap_or(0),
        participants: os(12)?
            .filter(|p| !p.is_empty())
            .map(|p| p.split('\n').map(Arc::<str>::from).collect())
            .unwrap_or_else(|| Arc::from([])),
        member_ids: Arc::from([]),
        topic: os(13)?.map(Arc::<str>::from).unwrap_or_default(),
        member_count: r.get::<_, Option<u32>>(14).map_err(db)?,
        purpose: os(16)?.map(Arc::<str>::from).unwrap_or_default(),
        external: flag(18).map_err(db)?,
        ext: store::rows::decode_ext(codec, ExtKind::Conversation, r.get(11).map_err(db)?),
    })
}

fn member_from_row(r: &Row, codec: &Codec) -> Result<Member, StoreError> {
    let flag = |i: usize| r.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0) != 0);
    let text = |i: usize| {
        r.get::<_, Option<String>>(i)
            .map(|v| Arc::<str>::from(v.unwrap_or_default()))
    };
    let opt = |i: usize| {
        r.get::<_, Option<String>>(i)
            .map(|v| v.map(Arc::<str>::from))
    };
    Ok(Member {
        id: UserId(Arc::from(r.get::<_, String>(0).map_err(db)?)),
        display_name: text(1).map_err(db)?,
        real_name: text(2).map_err(db)?,
        handle: text(6).map_err(db)?,
        is_bot: flag(3).map_err(db)?,
        deleted: flag(4).map_err(db)?,
        status: None,
        title: opt(7).map_err(db)?,
        tz: opt(8).map_err(db)?,
        avatar: {
            let get = |i| -> Result<Option<domain::ImageRef>, StoreError> {
                Ok(r.get::<_, Option<String>>(i)
                    .map_err(db)?
                    .and_then(|v| store::rows::decode_avatar(&v)))
            };
            domain::Avatar::new(get(9)?, get(10)?)
        },
        external: flag(11).map_err(db)?,
        org: opt(12).map_err(db)?,
        details: None,
        ext: store::rows::decode_ext(codec, ExtKind::Member, r.get(5).map_err(db)?),
    })
}

fn outbox_from_row(r: &Row) -> Result<OutboxItem, StoreError> {
    Ok(OutboxItem {
        id: ClientMsgId(Arc::from(r.get::<_, String>(0).map_err(db)?)),
        conversation: ConversationId(Arc::from(r.get::<_, String>(1).map_err(db)?)),
        thread: r.get::<_, Option<String>>(2).map_err(db)?.map(mts),
        broadcast: r.get::<_, Option<i64>>(3).map_err(db)?.unwrap_or(0) != 0,
        text: Arc::from(r.get::<_, String>(4).map_err(db)?),
        created_ms: r.get(5).map_err(db)?,
        attempts: r.get::<_, Option<u32>>(6).map_err(db)?.unwrap_or(0),
        state: store::rows::decode_outbox_state(r.get(7).map_err(db)?)?,
    })
}

fn apply_op(c: &Connection, codec: &Codec, op: PersistOp) -> Result<(), StoreError> {
    match op {
        PersistOp::Conversations(cs) => {
            // Upsert so `last_opened_ms`, which the model does not carry, survives.
            let mut st = c
                .prepare_cached(
                    "INSERT INTO conversations (id, kind, name, peer, is_member, is_archived, \
                     is_muted, last_read, latest, unread, mentions, ext, participants, topic, \
                     member_count, is_open, purpose, thread_mentions, external) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19) \
                     ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, name = excluded.name, \
                     peer = excluded.peer, is_member = excluded.is_member, \
                     is_archived = excluded.is_archived, is_muted = excluded.is_muted, \
                     last_read = excluded.last_read, latest = excluded.latest, \
                     unread = excluded.unread, mentions = excluded.mentions, ext = excluded.ext, \
                     participants = excluded.participants, topic = excluded.topic, \
                     member_count = excluded.member_count, is_open = excluded.is_open, \
                     purpose = excluded.purpose, thread_mentions = excluded.thread_mentions, \
                     external = excluded.external",
                )
                .map_err(db)?;
            for v in cs {
                st.execute(params![
                    &*v.id.0,
                    kind_to_int(v.kind),
                    &*v.name,
                    v.peer.as_ref().map(|p| &*p.0),
                    v.is_member,
                    v.is_archived,
                    v.is_muted,
                    ts_opt(&v.last_read),
                    ts_opt(&v.latest),
                    v.unread,
                    v.mentions,
                    store::rows::encode_ext(codec, ExtKind::Conversation, &v.ext),
                    v.participants.join("\n"),
                    &*v.topic,
                    v.member_count,
                    v.is_open,
                    &*v.purpose,
                    v.thread_mentions,
                    v.external,
                ])
                .map_err(db)?;
            }
        }
        PersistOp::Members(ms) => {
            let mut st = c
                .prepare_cached(
                    "INSERT OR REPLACE INTO members \
                     (id, display_name, real_name, is_bot, deleted, ext, handle, title, tz, avatar, avatar_lg, external, org) \
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                )
                .map_err(db)?;
            for m in ms {
                st.execute(params![
                    &*m.id.0,
                    &*m.display_name,
                    &*m.real_name,
                    m.is_bot,
                    m.deleted,
                    store::rows::encode_ext(codec, ExtKind::Member, &m.ext),
                    &*m.handle,
                    m.title.as_deref(),
                    m.tz.as_deref(),
                    m.avatar
                        .as_ref()
                        .map(|a| store::rows::encode_avatar(&a.row)),
                    m.avatar
                        .as_ref()
                        .map(|a| store::rows::encode_avatar(&a.large)),
                    m.external,
                    m.org.as_deref(),
                ])
                .map_err(db)?;
            }
        }
        PersistOp::Messages {
            conversation,
            messages,
        } => {
            for m in &messages {
                upsert_message(c, codec, &conversation, m)?;
            }
        }
        PersistOp::EditMessage {
            id,
            text,
            plain,
            edited,
        } => {
            c.execute(
                "UPDATE messages SET text = ?3, edited_ts = ?4, plain = ?5 \
                 WHERE conversation_id = ?1 AND ts = ?2",
                params![
                    &*id.conversation.0,
                    ts_text(&id.ts),
                    &*text,
                    ts_text(&edited),
                    &*plain
                ],
            )
            .map_err(db)?;
        }
        PersistOp::DeleteConversation(conv) => {
            // Messages go first: their delete triggers drop the search and
            // embedding rows. The outbox and local schedules stay (the
            // reducer keeps a conversation that has either).
            for sql in [
                "DELETE FROM messages WHERE conversation_id = ?1",
                "DELETE FROM gaps WHERE conversation_id = ?1",
                "DELETE FROM drafts WHERE conversation_id = ?1",
                "DELETE FROM local_notify_prefs WHERE conversation_id = ?1",
                "DELETE FROM local_notify_extras WHERE conversation_id = ?1",
                "DELETE FROM local_starred WHERE conversation_id = ?1",
                "DELETE FROM local_previews_collapsed WHERE conversation_id = ?1",
                "DELETE FROM opened WHERE conversation_id = ?1",
                "DELETE FROM conversations WHERE id = ?1",
            ] {
                c.execute(sql, params![&*conv.0]).map_err(db)?;
            }
        }
        PersistOp::DeleteMessage(id) => {
            c.execute(
                "DELETE FROM messages WHERE conversation_id = ?1 AND ts = ?2",
                params![&*id.conversation.0, ts_text(&id.ts)],
            )
            .map_err(db)?;
        }
        PersistOp::ReadMarker { conversation, ts } => {
            use rusqlite::OptionalExtension;
            // The stored counts are the last snapshot's: a marker that reaches
            // the stored `latest` leaves nothing unread, so they are cleared
            // with it. Compared as timestamps, not text.
            let latest = c
                .query_row(
                    "SELECT latest FROM conversations WHERE id = ?1",
                    params![&*conversation.0],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(db)?
                .flatten()
                .map(mts);
            let sql = if latest.is_some_and(|l| l > ts) {
                "UPDATE conversations SET last_read = ?2 WHERE id = ?1"
            } else {
                "UPDATE conversations SET last_read = ?2, unread = 0, mentions = 0 WHERE id = ?1"
            };
            c.execute(sql, params![&*conversation.0, ts_text(&ts)])
                .map_err(db)?;
        }
        PersistOp::ReplaceMessage(m) => upsert_message(c, codec, &m.id.conversation, &m)?,
        PersistOp::Reactions { id, reactions } => {
            c.execute(
                "UPDATE messages SET reactions = ?3 WHERE conversation_id = ?1 AND ts = ?2",
                params![
                    &*id.conversation.0,
                    ts_text(&id.ts),
                    store::rows::encode_reactions(&reactions)?
                ],
            )
            .map_err(db)?;
        }
        PersistOp::ThreadSummary {
            root,
            reply_count,
            latest_reply,
            reply_users,
        } => {
            c.execute(
                "UPDATE messages SET reply_count = ?3, latest_reply = ?4, reply_users = ?5 \
                 WHERE conversation_id = ?1 AND ts = ?2",
                params![
                    &*root.conversation.0,
                    ts_text(&root.ts),
                    reply_count,
                    ts_opt(&latest_reply),
                    store::rows::encode_users(&reply_users)?
                ],
            )
            .map_err(db)?;
        }
        PersistOp::Page {
            conversation,
            messages,
            more_before,
            above,
        } => {
            // Read the neighbours before the page's own rows land.
            let plan = match sync::page_span(&messages) {
                Some((o, n)) => {
                    let near = neighbours(c, &conversation, &o, &n)?;
                    Some(sync::page_gaps(
                        &conversation,
                        &o,
                        &n,
                        more_before,
                        &above,
                        &near,
                    ))
                }
                None => None,
            };
            for m in &messages {
                upsert_message(c, codec, &conversation, m)?;
            }
            if let Some(plan) = plan.filter(|p| p.close.is_some() || !p.add.is_empty()) {
                let stored = load_gaps(c, &conversation)?;
                let mut gaps: Vec<Gap> = match &plan.close {
                    Some(closed) => stored.iter().flat_map(|g| g.subtract(closed)).collect(),
                    None => stored.clone(),
                };
                for g in plan.add {
                    if !gaps.contains(&g) {
                        gaps.push(g);
                    }
                }
                if gaps != stored {
                    save_gaps(c, &conversation, &gaps)?;
                }
            }
        }
        PersistOp::AddGap(g) => {
            let mut gaps = load_gaps(c, &g.conversation)?;
            if !gaps.contains(&g) {
                gaps.push(g.clone());
                save_gaps(c, &g.conversation, &gaps)?;
            }
        }
        PersistOp::CloseGap(g) => {
            let (conv, stored) = (&g.conversation, load_gaps(c, &g.conversation)?);
            let gaps: Vec<_> = stored.into_iter().flat_map(|s| s.subtract(&g)).collect();
            save_gaps(c, conv, &gaps)?;
        }
        PersistOp::Opened {
            conversation,
            at_ms,
        } => {
            // Upsert, not an update: the conversation's row may not exist yet
            // (the app can open it before the bootstrap has stored it), and a
            // no-op would let retention prune the page fetched for it.
            c.execute(
                "INSERT INTO opened (conversation_id, at_ms) VALUES (?1, ?2) \
                 ON CONFLICT (conversation_id) DO UPDATE SET at_ms = excluded.at_ms",
                params![&*conversation.0, at_ms],
            )
            .map_err(db)?;
            // Kept for databases and tools that read the column; retention
            // also reads `opened`, so the marker survives the row's absence.
            c.execute(
                "UPDATE conversations SET last_opened_ms = ?2 WHERE id = ?1",
                params![&*conversation.0, at_ms],
            )
            .map_err(db)?;
        }
        PersistOp::LocalSchedulePut(l) => crate::schedules::put_schedule(c, &l)?,
        PersistOp::LocalScheduleRemove(id) => crate::schedules::remove_schedule(c, &id)?,
        PersistOp::LocalNotifyPrefsPut {
            conversation,
            prefs,
        } => crate::notify_prefs::put_notify_prefs(c, &conversation, prefs)?,
        PersistOp::LocalNotifyExtrasPut {
            conversation,
            extras,
        } => crate::notify_prefs::put_notify_extras(c, &conversation, extras)?,
        PersistOp::LocalStarredPut {
            conversation,
            starred,
        } => crate::notify_prefs::put_starred(c, &conversation, starred)?,
        PersistOp::LocalPreviewsCollapsedPut {
            conversation,
            collapsed,
        } => crate::notify_prefs::put_previews_collapsed(c, &conversation, collapsed)?,
        PersistOp::LocalReminderPut(r) => crate::reminders::put_reminder(c, &r)?,
        PersistOp::LocalReminderRemove(id) => crate::reminders::remove_reminder(c, &id)?,
        PersistOp::UserGroups(all) => {
            c.execute("DELETE FROM user_groups", []).map_err(db)?;
            for g in all.iter().take(domain::MAX_USER_GROUPS) {
                put_user_group(c, g)?;
            }
        }
        PersistOp::UserGroupUpsert(g) => {
            let known: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM user_groups WHERE id != ?1",
                    [&*g.id],
                    |r| r.get(0),
                )
                .map_err(db)?;
            // The bound holds for single changes too: a new group past it is dropped.
            if (known as usize) < domain::MAX_USER_GROUPS {
                put_user_group(c, &g)?;
            }
        }
        PersistOp::UserGroupRemove(id) => {
            c.execute("DELETE FROM user_groups WHERE id = ?1", [&*id])
                .map_err(db)?;
        }
        PersistOp::FileDeleted(file) => {
            // `message_files` lists the messages holding the file by primary key, so
            // an event for a file this account never saw costs one index probe.
            let hits: Vec<(String, String, Option<Vec<u8>>)> = {
                let mut st = c.prepare_cached(&file_holders_sql()).map_err(db)?;
                st.query_map([&*file.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(db)?
                    .collect::<Result<_, _>>()
                    .map_err(db)?
            };
            for (conv, ts, blob) in hits {
                let mut files = store::rows::decode_files(blob, codec)?;
                if !domain::tombstone_file(&mut files, &file) {
                    continue;
                }
                c.execute(
                    "UPDATE messages SET files = ?3 WHERE conversation_id = ?1 AND ts = ?2",
                    params![conv, ts, store::rows::encode_files(&files, codec)?],
                )
                .map_err(db)?;
            }
        }
    }
    Ok(())
}

fn latest_rows(c: &Connection) -> Result<HashMap<ConversationId, MessageTs>, StoreError> {
    let mut st = c
        .prepare_cached(crate::store_impl::latest_sql())
        .map_err(db)?;
    let mut rows = st.query([]).map_err(db)?;
    let mut out = HashMap::new();
    while let Some(r) = rows.next().map_err(db)? {
        let Some(ts) = r.get::<_, Option<String>>(1).map_err(db)? else {
            continue;
        };
        out.insert(
            ConversationId(Arc::from(r.get::<_, String>(0).map_err(db)?)),
            mts(ts),
        );
    }
    Ok(out)
}

impl Store for SqliteStore {
    fn apply(&self, ws: &WorkspaceKey, op: PersistOp) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, codec| apply_op(c, codec, op))
    }

    fn conversations(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, StoreError>> {
        self.read(ws, |c, codec| {
            let mut st = c
                .prepare_cached(
                    "SELECT id, kind, name, peer, is_member, is_archived, is_muted, last_read, \
                     latest, unread, mentions, ext, participants, topic, member_count, is_open, \
                     purpose, thread_mentions, external FROM conversations ORDER BY id",
                )
                .map_err(db)?;
            let mut rows = st.query([]).map_err(db)?;
            let mut out = Vec::new();
            while let Some(r) = rows.next().map_err(db)? {
                out.push(conversation_from_row(r, codec)?);
            }
            Ok(out)
        })
    }

    fn members(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<Vec<Member>, StoreError>> {
        self.read(ws, |c, codec| {
            let mut st = c
                .prepare_cached(
                    "SELECT id, display_name, real_name, is_bot, deleted, ext, handle, title, tz, avatar, avatar_lg, external, org \
                     FROM members ORDER BY id",
                )
                .map_err(db)?;
            let mut rows = st.query([]).map_err(db)?;
            let mut out = Vec::new();
            while let Some(r) = rows.next().map_err(db)? {
                out.push(member_from_row(r, codec)?);
            }
            Ok(out)
        })
    }

    fn messages_before(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let conv = c.0.to_string();
        // `i64::MAX` keeps the statement identical for the "newest" window.
        let upper = before.as_ref().map_or(i64::MAX, ts_key);
        let upper_ts = before.as_ref().map(ts_text).unwrap_or_default();
        let sql = window_sql();
        self.read(ws, move |c, codec| {
            query_messages(c, codec, &sql, params![conv, upper, limit as i64, upper_ts])
        })
    }

    #[cfg(feature = "test-support")]
    fn latest_ts(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Option<MessageTs>, StoreError>> {
        use rusqlite::OptionalExtension;
        let conv = c.0.to_string();
        self.read(ws, move |c, _| {
            c.query_row(
                "SELECT ts FROM messages WHERE conversation_id = ?1 \
                 ORDER BY ts_key DESC, ts DESC LIMIT 1",
                [conv],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|v| v.map(mts))
            .map_err(db)
        })
    }

    fn thread(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        root: &MessageTs,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let (conv, root_ts) = (c.0.to_string(), ts_text(root));
        let sql = thread_sql();
        self.read(ws, move |c, codec| {
            query_messages(c, codec, &sql, params![conv, root_ts, limit as i64])
        })
    }

    fn latest_all(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, MessageTs>, StoreError>> {
        self.read(ws, |c, _| latest_rows(c))
    }

    /// Same query, on the writer thread: queued behind the writes before it.
    fn latest_all_ordered(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, MessageTs>, StoreError>> {
        self.write(ws, |c, _| latest_rows(c))
    }

    fn gaps(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<Gap>, StoreError>> {
        let conv = c.clone();
        self.read(ws, move |c, _| {
            let mut v = load_gaps(c, &conv)?;
            v.sort_by(|a, b| a.after.cmp(&b.after));
            Ok(v)
        })
    }

    fn outbox(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<Vec<OutboxItem>, StoreError>> {
        self.read(ws, |c, _| {
            let mut st = c
                .prepare_cached(
                    "SELECT id, conversation_id, thread_ts, broadcast, text, created_ms, \
                     attempts, state FROM outbox ORDER BY created_ms, id",
                )
                .map_err(db)?;
            let mut rows = st.query([]).map_err(db)?;
            let mut out = Vec::new();
            while let Some(r) = rows.next().map_err(db)? {
                out.push(outbox_from_row(r)?);
            }
            Ok(out)
        })
    }

    fn outbox_put(
        &self,
        ws: &WorkspaceKey,
        item: OutboxItem,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| {
            c.execute(
                "INSERT OR REPLACE INTO outbox \
                 (id, conversation_id, thread_ts, broadcast, text, created_ms, attempts, state) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    &*item.id.0,
                    &*item.conversation.0,
                    t(&item.thread),
                    item.broadcast,
                    &*item.text,
                    item.created_ms,
                    item.attempts,
                    store::rows::encode_outbox_state(&item.state)?,
                ],
            )
            .map(|_| ())
            .map_err(db)
        })
    }

    fn outbox_remove(
        &self,
        ws: &WorkspaceKey,
        id: &ClientMsgId,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        let id = id.0.to_string();
        self.write(ws, move |c, _| {
            c.execute("DELETE FROM outbox WHERE id = ?1", [id])
                .map(|_| ())
                .map_err(db)
        })
    }

    fn drafts(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<Vec<Draft>, StoreError>> {
        self.read(ws, |c, _| {
            let mut st = c
                .prepare_cached(
                    "SELECT conversation_id, thread_ts, body, spans, edited_at FROM drafts \
                     ORDER BY conversation_id, thread_ts",
                )
                .map_err(db)?;
            let mut rows = st.query([]).map_err(db)?;
            let mut out = Vec::new();
            while let Some(r) = rows.next().map_err(db)? {
                let thread: String = r.get(1).map_err(db)?;
                out.push((
                    DraftKey {
                        conversation: ConversationId(Arc::from(r.get::<_, String>(0).map_err(db)?)),
                        thread: (!thread.is_empty()).then(|| mts(thread)),
                    },
                    {
                        let body: String = r.get(2).map_err(db)?;
                        let spans = r
                            .get::<_, Option<String>>(3)
                            .map_err(db)?
                            .map(|j| domain::spans_from_json(&j, &body))
                            .unwrap_or_default();
                        ComposedText::new(&body, spans)
                    },
                    r.get::<_, i64>(4).map_err(db)?,
                ));
            }
            Ok(out)
        })
    }

    fn draft_put(
        &self,
        ws: &WorkspaceKey,
        key: DraftKey,
        body: Option<ComposedText>,
        edited: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| {
            // Keyed by the canonical spelling; rows an older build stored under
            // another spelling of the same timestamp go with it.
            let thread = key.thread.as_ref().map_or_else(String::new, ts_text);
            let stale: Vec<String> = {
                let mut q = c
                    .prepare_cached(
                        "SELECT thread_ts FROM drafts WHERE conversation_id = ?1 AND thread_ts <> ''",
                    )
                    .map_err(db)?;
                let rows = q
                    .query_map(params![&*key.conversation.0], |r| r.get::<_, String>(0))
                    .map_err(db)?;
                let mut out = Vec::new();
                for r in rows {
                    let t = r.map_err(db)?;
                    if t != thread && ts_text(&mts(t.clone())) == thread {
                        out.push(t);
                    }
                }
                out
            };
            for t in stale {
                c.execute(
                    "DELETE FROM drafts WHERE conversation_id = ?1 AND thread_ts = ?2",
                    params![&*key.conversation.0, t],
                )
                .map_err(db)?;
            }
            c.execute(
                "DELETE FROM drafts WHERE conversation_id = ?1 AND thread_ts = ?2",
                params![&*key.conversation.0, thread],
            )
            .map_err(db)?;
            match body {
                Some(b) if !b.text.trim().is_empty() => c
                    .execute(
                        "INSERT INTO drafts \
                         (conversation_id, thread_ts, body, spans, edited_at) VALUES (?1,?2,?3,?4,?5)",
                        params![
                            &*key.conversation.0,
                            thread,
                            &*b.text,
                            domain::spans_to_json(&b.spans),
                            edited
                        ],
                    )
                    .map(|_| ())
                    .map_err(db),
                _ => Ok(()),
            }
        })
    }

    fn message(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<Option<Message>, StoreError>> {
        let (conv, ts) = (c.0.to_string(), ts_text(ts));
        let sql = format!("SELECT {MSG_COLS} FROM messages WHERE conversation_id = ?1 AND ts = ?2");
        self.read(ws, move |c, codec| {
            Ok(query_messages(c, codec, &sql, params![conv, ts])?
                .into_iter()
                .next())
        })
    }

    /// One `IN` query per chunk of ids (two variables each), then put the rows
    /// back in the order asked.
    fn messages_by_ids(
        &self,
        ws: &WorkspaceKey,
        ids: &[MessageId],
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let ids: Vec<(String, String)> = ids
            .iter()
            .map(|i| (i.conversation.0.to_string(), ts_text(&i.ts)))
            .collect();
        self.read(ws, move |c, codec| {
            let mut found: HashMap<(String, String), Message> = HashMap::with_capacity(ids.len());
            for chunk in ids.chunks(BY_IDS_CHUNK) {
                let marks = vec!["(?,?)"; chunk.len()].join(",");
                let sql = format!(
                    "SELECT {MSG_COLS} FROM messages WHERE (conversation_id, ts) IN (VALUES {marks})"
                );
                let p = rusqlite::params_from_iter(chunk.iter().flat_map(|(c, t)| [c, t]));
                for m in query_messages(c, codec, &sql, p)? {
                    found.insert((m.id.conversation.0.to_string(), ts_text(&m.id.ts)), m);
                }
            }
            Ok(ids.iter().filter_map(|k| found.get(k).cloned()).collect())
        })
    }

    /// FTS5 match on `plain`, best `bm25` first. `rank` is `-bm25` (higher is better).
    fn search(
        &self,
        ws: &WorkspaceKey,
        query: &str,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<SearchHit>, StoreError>> {
        let q = domain::SearchQuery {
            text: query.into(),
            ..Default::default()
        };
        self.read(ws, move |c, _| {
            // An empty filtered query lists the newest messages; a plain
            // search with nothing to look for finds nothing.
            if crate::search::fts_query(&q.text).is_none() {
                return Ok(Vec::new());
            }
            crate::search::search_filtered(c, &q, limit, |r, snippet, rank| {
                Ok(SearchHit {
                    id: MessageId {
                        conversation: ConversationId(Arc::from(r.get::<_, String>(0).map_err(db)?)),
                        ts: mts(r.get::<_, String>(1).map_err(db)?),
                    },
                    snippet,
                    rank,
                })
            })
        })
    }

    fn local_schedules(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<domain::LocalSchedule>, StoreError>> {
        self.read(ws, |c, _| crate::schedules::load_schedules(c))
    }

    fn messages_after(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        after: &MessageTs,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Message>, StoreError>> {
        let (conv, key, after_ts) = (c.0.to_string(), ts_key(after), ts_text(after));
        let sql = format!(
            "SELECT {MSG_COLS} FROM messages WHERE conversation_id = ?1 \
             AND ts_key >= ?2 AND (ts_key > ?2 OR ts > ?4) \
             AND NOT (thread_ts IS NOT NULL AND thread_ts <> ts AND broadcast = 0) \
             ORDER BY ts_key ASC, ts ASC LIMIT ?3"
        );
        self.read(ws, move |c, codec| {
            query_messages(
                c,
                codec,
                &sql,
                params![
                    conv,
                    key,
                    i64::try_from(limit).unwrap_or(i64::MAX),
                    after_ts
                ],
            )
        })
    }

    fn local_notify_prefs(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<
        '_,
        Result<std::collections::HashMap<ConversationId, domain::ConversationPrefs>, StoreError>,
    > {
        self.read(ws, |c, _| crate::notify_prefs::load_notify_prefs(c))
    }

    fn drafts_synced_at(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Option<i64>, StoreError>> {
        self.read(ws, |c, _| {
            use rusqlite::OptionalExtension;
            c.query_row(
                "SELECT synced_at FROM local_drafts_synced WHERE id = 0",
                [],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(db)
        })
    }

    fn drafts_synced_at_put(
        &self,
        ws: &WorkspaceKey,
        secs: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| {
            c.execute(
                "INSERT INTO local_drafts_synced (id, synced_at) VALUES (0, ?1) \
                 ON CONFLICT (id) DO UPDATE SET synced_at = excluded.synced_at",
                [secs],
            )
            .map(|_| ())
            .map_err(db)
        })
    }

    fn last_open(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Option<ConversationId>, StoreError>> {
        self.read(ws, |c, _| crate::notify_prefs::load_last_open(c))
    }

    fn last_open_put(
        &self,
        ws: &WorkspaceKey,
        conversation: Option<ConversationId>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| {
            crate::notify_prefs::put_last_open(c, conversation.as_ref())
        })
    }

    fn sidebar_collapsed(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<std::collections::BTreeSet<String>, StoreError>> {
        self.read(ws, |c, _| crate::notify_prefs::load_collapsed(c))
    }

    fn sidebar_collapsed_put(
        &self,
        ws: &WorkspaceKey,
        section: String,
        collapsed: bool,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| {
            crate::notify_prefs::put_collapsed(c, &section, collapsed)
        })
    }

    fn local_notify_extras(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<
        '_,
        Result<std::collections::HashMap<ConversationId, domain::NotifyExtras>, StoreError>,
    > {
        self.read(ws, |c, _| crate::notify_prefs::load_notify_extras(c))
    }

    fn local_starred(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<std::collections::HashSet<ConversationId>, StoreError>> {
        self.read(ws, |c, _| crate::notify_prefs::load_starred(c))
    }

    fn local_previews_collapsed(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<std::collections::HashSet<ConversationId>, StoreError>> {
        self.read(ws, |c, _| crate::notify_prefs::load_previews_collapsed(c))
    }

    fn local_reminders(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<domain::Reminder>, StoreError>> {
        self.read(ws, |c, _| crate::reminders::load_reminders(c))
    }

    fn recent_emoji(
        &self,
        ws: &WorkspaceKey,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<domain::EmojiRef>, StoreError>> {
        self.read(ws, move |c, _| crate::emoji::recent_emoji(c, limit))
    }

    fn emoji_used(
        &self,
        ws: &WorkspaceKey,
        e: domain::EmojiRef,
        at_ms: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| crate::emoji::emoji_used(c, &e, at_ms))
    }

    fn recent_searches(
        &self,
        ws: &WorkspaceKey,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<Arc<str>>, StoreError>> {
        self.read(ws, move |c, _| crate::emoji::recent_searches(c, limit))
    }

    fn search_used(
        &self,
        ws: &WorkspaceKey,
        query: Arc<str>,
        at_ms: i64,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, move |c, _| crate::emoji::search_used(c, &query, at_ms))
    }

    fn clear_recent_searches(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, |c, _| crate::emoji::clear_recent_searches(c))
    }

    fn search_filtered(
        &self,
        ws: &WorkspaceKey,
        q: &domain::SearchQuery,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<domain::MessageHit>, StoreError>> {
        let q = q.clone();
        self.read(ws, move |c, codec| {
            crate::search::search_filtered(c, &q, limit, |r, snippet, _| {
                Ok(domain::MessageHit {
                    message: message_from_row(r, codec)?,
                    snippet,
                    source: domain::HitSource::Local,
                })
            })
        })
    }

    fn user_groups(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Vec<domain::UserGroup>, StoreError>> {
        self.read(ws, |c, _| {
            let mut st = c
                .prepare_cached(
                    "SELECT id, handle, name, member_count, is_member, description FROM user_groups \
                     ORDER BY handle, id LIMIT ?1",
                )
                .map_err(db)?;
            let rows = st
                .query_map([domain::MAX_USER_GROUPS as i64], |r| {
                    Ok(domain::UserGroup {
                        id: r.get::<_, String>(0)?.into(),
                        handle: r.get::<_, String>(1)?.into(),
                        name: r.get::<_, String>(2)?.into(),
                        member_count: r.get(3)?,
                        is_member: r.get(4)?,
                        description: r.get::<_, String>(5)?.into(),
                    })
                })
                .map_err(db)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(db)
        })
    }

    fn conversation_files(
        &self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: usize,
    ) -> BoxFuture<'_, Result<domain::Page<domain::FileHit>, StoreError>> {
        let conv = c.0.to_string();
        let upper = before.as_ref().map_or(i64::MAX, ts_key);
        let upper_ts = before.as_ref().map(ts_text).unwrap_or_default();
        let limit = limit.clamp(1, store::FILES_PAGE_MAX);
        let sql = files_sql();
        self.read(ws, move |c, codec| {
            query_messages(c, codec, &sql, params![conv, upper, limit as i64, upper_ts])
                .map(|v| store::files_page(v, limit))
        })
    }

    fn wipe(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), StoreError>> {
        self.write(ws, |c, _| {
            c.execute_batch(
                "DELETE FROM messages; DELETE FROM conversations; DELETE FROM members; \
                 DELETE FROM gaps; DELETE FROM outbox; DELETE FROM drafts; \
                 DELETE FROM opened; DELETE FROM local_schedules; DELETE FROM recent_emoji; DELETE FROM recent_searches; \
                 DELETE FROM local_notify_prefs; DELETE FROM local_notify_extras; DELETE FROM local_starred; DELETE FROM local_previews_collapsed; \
                 DELETE FROM local_sidebar_collapsed; DELETE FROM local_last_open; DELETE FROM local_drafts_synced; \
                 DELETE FROM local_reminders; \
                 DELETE FROM user_groups;",
            )
            .map_err(db)
        })
    }
}

fn put_user_group(c: &rusqlite::Connection, g: &domain::UserGroup) -> Result<(), StoreError> {
    c.prepare_cached(
        "INSERT OR REPLACE INTO user_groups \
         (id, handle, name, member_count, is_member, description) VALUES (?1,?2,?3,?4,?5,?6)",
    )
    .map_err(db)?
    .execute(params![
        &*g.id,
        &*g.handle,
        &*g.name,
        g.member_count,
        g.is_member,
        &*g.description
    ])
    .map_err(db)?;
    Ok(())
}
