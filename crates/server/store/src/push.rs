//! Push devices and the decision to send (protocol 9.60.3). A notifying
//! message queues one job per device, collapsed per conversation; the job
//! re-checks everything when it runs.

use crate::db::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::notify_settings::{self, Reason};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::Committed;

pub const KIND_PUSH: &str = "push";
/// The one job per person that turns them away after [`IDLE_AWAY_US`] without
/// an `active` frame from any of their session devices.
pub const KIND_IDLE_AWAY: &str = "idle_away";
/// How long a person may stay silent before they show as away.
pub const IDLE_AWAY_US: u64 = 10 * 60 * 1_000_000;
const MAX_DEVICES: i64 = 20;
/// Wait before a push is sent, so a message read at once sends nothing.
const PUSH_DELAY_US: u64 = 3_000_000;
const SCAN_CAP: i64 = 500;
const SEAL_PURPOSE: &str = "push.token";

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// A client reports activity at most this often (microseconds); a mobile
/// device that reported inside this span is in the foreground.
pub const ACTIVE_GRAIN_US: u64 = 30_000_000;
/// A held push that is held again and again is given up after this long.
pub const HOLD_LIMIT_US: u64 = 24 * 3_600 * 1_000_000;
/// Per organisation: bumped whenever a push of that organisation is held;
/// its sockets then report their next `active` frame whatever the write window
/// says (see `touch_device_active`). One entry per organisation served, never
/// more.
static HOLD_EPOCHS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
    std::sync::LazyLock::new(Default::default);

/// The hold epoch of `org` (0 until a push of it is held).
pub fn hold_epoch(org: &str) -> u64 {
    HOLD_EPOCHS
        .lock()
        .map_or(0, |m| m.get(org).copied().unwrap_or(0))
}

/// A push of `org` was held.
pub fn bump_hold_epoch(org: &str) {
    if let Ok(mut m) = HOLD_EPOCHS.lock() {
        *m.entry(org.to_owned()).or_insert(0) += 1;
    }
}

/// What to do with a push job that is about to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushGate {
    /// Send now (the plan still re-checks the message and preferences).
    Send,
    /// Send nothing: the person is looking at it.
    Skip,
    /// The desktop is active: run again at `until`, and send only if it was
    /// not active after `since`.
    Hold { until: u64, since: u64 },
}

/// A device ready to receive one notification.
#[derive(Clone, Debug)]
pub struct PushPlan {
    pub device: String,
    pub platform: String,
    pub app_id: String,
    pub token: String,
    pub locale: Option<String>,
    pub payload: Value,
}

fn device_json(r: &crate::db::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "platform": r.get::<_, String>(1)?,
        "app_id": r.get::<_, String>(2)?,
        "locale": r.get::<_, Option<String>>(3)?,
        "device_class": r.get::<_, String>(4)?,
        "created": u(r.get(5)?),
    }))
}

const COLS: &str = "id, platform, app_id, locale, device_class, created";

/// A message of `author` in `row` was written; `items` are the people the
/// activity view already concerns, with the reason.
pub(crate) fn on_post(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    author: &str,
    ts: u64,
    items: &[(String, &'static str)],
) -> Result<()> {
    let mut st = tx.conn.prepare_cached(
        "SELECT d.id, d.user, d.device_class FROM push_devices d
         JOIN conversation_members m ON m.conversation = ?1 AND m.user = d.user
         WHERE d.workspace = ?2 AND d.user <> ?3 LIMIT ?4",
    )?;
    let found: Vec<(String, String, String)> = st
        .query_map(params![conv, ws, author, SCAN_CAP], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    let direct: bool = tx.conn.query_row(
        "SELECT kind = 'direct' FROM conversations WHERE id = ?1",
        [conv],
        |r| r.get(0),
    )?;
    for (device, user, class) in found {
        let ty = items.iter().find(|(u, _)| *u == user).map(|(_, t)| *t);
        let mut reason = Reason {
            mention: matches!(ty, Some("mention" | "group_mention" | "broadcast")),
            keyword: ty == Some("keyword"),
            thread_reply: ty == Some("thread_reply"),
            breakthrough: false,
        };
        // A VIP's direct message or personal mention is never held back by
        // do-not-disturb.
        reason.breakthrough =
            (ty == Some("mention") || direct) && super::people::is_vip(tx.conn, &user, author)?;
        if !notify_settings::notifies(tx.conn, ws, &user, conv, &class, reason, tx.now)? {
            continue;
        }
        let key = format!("push:{device}:{conv}");
        super::jobs::disarm(tx.conn, &key)?;
        super::jobs::enqueue(
            tx.conn,
            KIND_PUSH,
            tx.now + PUSH_DELAY_US,
            &json!({ "device": device, "ws": ws, "conv": conv, "ts": ts, "user": user,
                     "mention": reason.mention, "keyword": reason.keyword, "thread": reason.thread_reply,
                     "anyway": reason.breakthrough }),
            Some(&key),
        )?;
        tx.arm_job();
    }
    Ok(())
}

/// A mention of `user` in the document `d`, or a comment they follow, was
/// written by `actor`; `ty` is the activity type. The same preferences as for
/// a message decide, per device: a mention is a mention, a comment a thread
/// reply, and a VIP's mention breaks through do-not-disturb. The job
/// re-checks everything when it runs.
pub(crate) fn on_document(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    d: &super::documents::DocRow,
    ty: &'static str,
    actor: &str,
    comment: Option<&str>,
) -> Result<()> {
    let mut st = tx.conn.prepare_cached(
        "SELECT id, device_class FROM push_devices WHERE workspace = ?1 AND user = ?2 LIMIT ?3",
    )?;
    let devices: Vec<(String, String)> = st
        .query_map(params![ws, user, SCAN_CAP], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    let reason = Reason {
        mention: ty == "document_mention",
        thread_reply: ty == "document_comment",
        breakthrough: ty == "document_mention" && super::people::is_vip(tx.conn, user, actor)?,
        ..Reason::default()
    };
    for (device, class) in devices {
        if !notify_settings::notifies_doc(
            tx.conn,
            ws,
            user,
            d.conversation.as_deref(),
            &class,
            reason,
            tx.now,
        )? {
            continue;
        }
        let key = format!("push:{device}:doc:{}", d.id);
        super::jobs::disarm(tx.conn, &key)?;
        super::jobs::enqueue(
            tx.conn,
            KIND_PUSH,
            tx.now + PUSH_DELAY_US,
            &json!({ "device": device, "ws": ws, "doc": d.id, "comment": comment, "user": user,
                     "type": ty, "actor": actor, "mention": reason.mention,
                     "thread": reason.thread_reply, "anyway": reason.breakthrough }),
            Some(&key),
        )?;
        tx.arm_job();
    }
    Ok(())
}

/// The activity types that also push to a phone (besides messages and
/// documents), with the reason they notify.
fn item_reason(ty: &str) -> Option<Reason> {
    match ty {
        "reminder_due" | "reminder" | "list_assigned" | "list_due" | "list_comment_mention" => {
            Some(Reason {
                mention: true,
                ..Reason::default()
            })
        }
        // A change to a row the person follows is a reply in a thread they follow.
        "list_row_changed" => Some(Reason {
            thread_reply: true,
            ..Reason::default()
        }),
        _ => None,
    }
}

fn devices_of(conn: &Connection, ws: &str, user: &str) -> Result<Vec<(String, String)>> {
    let mut st = conn.prepare_cached(
        "SELECT id, device_class FROM push_devices WHERE workspace = ?1 AND user = ?2 LIMIT ?3",
    )?;
    Ok(st
        .query_map(params![ws, user, SCAN_CAP], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?)
}

/// The activity item `act` of `user` was written: when its type pushes, one
/// job per device, under the same preferences as a message (do-not-disturb,
/// level, schedule). The job re-checks everything when it runs, and sends
/// nothing once the item is read.
pub(crate) fn on_activity(tx: &mut Tx, ws: &str, user: &str, act: &str) -> Result<()> {
    let row: Option<(String, String)> = tx
        .conn
        .query_row(
            "SELECT type, conversation FROM activity WHERE id = ?1",
            [act],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((ty, conv)) = row else {
        return Ok(());
    };
    let Some(reason) = item_reason(&ty) else {
        return Ok(());
    };
    let conv = (!conv.is_empty()).then_some(conv);
    for (device, class) in devices_of(tx.conn, ws, user)? {
        if !notify_settings::notifies_doc(
            tx.conn,
            ws,
            user,
            conv.as_deref(),
            &class,
            reason,
            tx.now,
        )? {
            continue;
        }
        let key = format!("push:{device}:act:{act}");
        super::jobs::disarm(tx.conn, &key)?;
        super::jobs::enqueue(
            tx.conn,
            KIND_PUSH,
            tx.now + PUSH_DELAY_US,
            &json!({ "device": device, "ws": ws, "user": user, "item": ty, "act": act }),
            Some(&key),
        )?;
        tx.arm_job();
    }
    Ok(())
}

/// `user` is rung into `call` of `conv`: one job per device, due at once. It
/// goes with the ring (see [`cancel_ring`]) and is judged again when it runs.
pub(crate) fn on_ring(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    call: &str,
    user: &str,
    from: &str,
) -> Result<()> {
    let reason = Reason {
        mention: true,
        ..Reason::default()
    };
    for (device, class) in devices_of(tx.conn, ws, user)? {
        if !notify_settings::notifies_doc(tx.conn, ws, user, Some(conv), &class, reason, tx.now)? {
            continue;
        }
        let key = format!("push:{device}:ring:{call}");
        super::jobs::disarm(tx.conn, &key)?;
        super::jobs::enqueue(
            tx.conn,
            KIND_PUSH,
            tx.now,
            &json!({ "device": device, "ws": ws, "user": user, "item": "call_ring",
                     "call": call, "conv": conv, "from": from }),
            Some(&key),
        )?;
        tx.arm_job();
    }
    Ok(())
}

/// The ring of `user` in `call` ended (answered, declined, missed or
/// withdrawn): the pushes still waiting for it go too.
pub(crate) fn cancel_ring(conn: &Connection, call: &str, user: &str) -> Result<()> {
    let mut st = conn.prepare_cached("SELECT id FROM push_devices WHERE user = ?1")?;
    let ids: Vec<String> = st
        .query_map([user], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for d in ids {
        super::jobs::disarm(conn, &format!("push:{d}:ring:{call}"))?;
    }
    Ok(())
}

fn badge_of(c: &Connection, ws: &str, user: &str) -> Result<i64> {
    Ok(c.query_row(
        "SELECT COUNT(*) FROM conversation_members m JOIN conversations cv ON cv.id = m.conversation
         WHERE m.user = ?1 AND cv.workspace = ?2 AND m.is_muted = 0 AND cv.last_ts > m.last_read",
        params![user, ws],
        |r| r.get(0),
    )?)
}

/// The payload of a queued push about an activity item or a call ring, or
/// `None` when it no longer applies: the item was read, removed or is out of
/// sight, the ring ended, or the preferences changed.
fn plan_item(
    c: &Connection,
    ws: &str,
    p: &Value,
    user: &str,
    class: &str,
    now: u64,
) -> Result<Option<Value>> {
    let ty = p["item"].as_str().unwrap_or_default();
    if ty == "call_ring" {
        return plan_ring(c, ws, p, user, class, now);
    }
    let Some(reason) = item_reason(ty) else {
        return Ok(None);
    };
    let act = p["act"].as_str().unwrap_or_default();
    let visible: bool = c.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 {} AND a.id = ?3 AND a.type = ?4 AND a.is_read = 0)",
            super::activity::visible_sql()
        ),
        params![user, ws, act, ty],
        |r| r.get(0),
    )?;
    if !visible {
        return Ok(None);
    }
    #[allow(clippy::type_complexity)]
    let (conv, actor, detail, list, row, reminder, ts): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    ) = c.query_row(
        "SELECT conversation, actor, detail, list, list_row, reminder, ts FROM activity WHERE id = ?1",
        [act],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        },
    )?;
    let conv_opt = (!conv.is_empty()).then_some(conv.as_str());
    if !notify_settings::notifies_doc(c, ws, user, conv_opt, class, reason, now)? {
        return Ok(None);
    }
    let who = actor
        .as_deref()
        .map(|a| super::notify::display(c, a))
        .unwrap_or_default();
    let list_title: String = match &list {
        Some(l) => c
            .query_row("SELECT title FROM lists WHERE id = ?1", [l], |r| r.get(0))
            .optional()?
            .unwrap_or_default(),
        None => String::new(),
    };
    let mode = privacy(c, ws)?;
    let full = mode == "full";
    let named = full || mode == "sender_and_conversation";
    let (title, body) = if !named {
        ("Parla".to_owned(), "You have a new notification".to_owned())
    } else {
        match ty {
            "reminder_due" => (
                "Reminder".to_owned(),
                if full {
                    detail
                        .clone()
                        .unwrap_or_default()
                        .chars()
                        .take(100)
                        .collect()
                } else {
                    "You have a reminder".to_owned()
                },
            ),
            "reminder" => (
                "Saved item due".to_owned(),
                "A saved message is due".to_owned(),
            ),
            "list_assigned" => (list_title, format!("{who} assigned you a row")),
            "list_due" => (list_title, "A row is due".to_owned()),
            "list_comment_mention" => (list_title, format!("{who} mentioned you in a comment")),
            _ => (
                list_title,
                format!("{who} {} a row", detail.as_deref().unwrap_or("changed")),
            ),
        }
    };
    Ok(Some(json!({
        "collapse_key": format!("act:{act}"), "badge": badge_of(c, ws, user)?,
        "title": title, "body": body, "item": ty, "activity": act,
        "conversation": conv_opt, "ts": (ts > 0).then_some(ts), "list": list, "row": row,
        "reminder": reminder,
    })))
}

/// The payload of a queued ring push while the person is still being rung.
fn plan_ring(
    c: &Connection,
    ws: &str,
    p: &Value,
    user: &str,
    class: &str,
    now: u64,
) -> Result<Option<Value>> {
    let (call, conv) = (
        p["call"].as_str().unwrap_or_default(),
        p["conv"].as_str().unwrap_or_default(),
    );
    let ringing: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM call_rings r JOIN calls k ON k.id = r.call
         WHERE r.call = ?1 AND r.user = ?2 AND r.state = 'ringing' AND k.ended IS NULL)",
        params![call, user],
        |r| r.get(0),
    )?;
    if !ringing {
        return Ok(None);
    }
    let reason = Reason {
        mention: true,
        ..Reason::default()
    };
    if !notify_settings::notifies_doc(c, ws, user, Some(conv), class, reason, now)? {
        return Ok(None);
    }
    let from = p["from"].as_str().unwrap_or_default();
    let (title, body) = match privacy(c, ws)?.as_str() {
        "full" | "sender_and_conversation" => {
            (super::notify::display(c, from), "is calling you".to_owned())
        }
        _ => ("Parla".to_owned(), "You have a new notification".to_owned()),
    };
    Ok(Some(json!({
        "collapse_key": format!("ring:{call}"), "badge": badge_of(c, ws, user)?,
        "title": title, "body": body, "item": "call_ring", "call": call, "conversation": conv,
    })))
}

/// The payload of a queued document push, or `None` when it no longer
/// applies: the document is gone or unreadable, the activity item was read
/// or removed, or the preferences changed.
fn plan_doc(
    c: &Connection,
    ws: &str,
    p: &Value,
    user: &str,
    class: &str,
    now: u64,
) -> Result<Option<Value>> {
    let doc = p["doc"].as_str().unwrap_or_default();
    let ty = p["type"].as_str().unwrap_or_default();
    let comment = p["comment"].as_str();
    let d: Option<(String, Option<String>)> = c
        .query_row(
            "SELECT title, conversation FROM documents WHERE id = ?1 AND workspace = ?2",
            params![doc, ws],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((title, conv)) = d else {
        return Ok(None);
    };
    // Access is checked again now: someone removed from the channel or the
    // share since the notification was queued gets no title.
    if !super::doc_notify::may_hear_id(c, ws, doc, user)? {
        return Ok(None);
    }
    let unread: bool = match comment {
        Some(cid) => c.query_row(
            "SELECT EXISTS(SELECT 1 FROM activity WHERE user = ?1 AND document = ?2 AND type = ?3
                           AND comment = ?4 AND is_read = 0)",
            params![user, doc, ty, cid],
            |r| r.get(0),
        )?,
        None => c.query_row(
            "SELECT EXISTS(SELECT 1 FROM activity WHERE user = ?1 AND document = ?2 AND type = ?3
                           AND comment IS NULL AND is_read = 0)",
            params![user, doc, ty],
            |r| r.get(0),
        )?,
    };
    if !unread {
        return Ok(None);
    }
    let reason = Reason {
        mention: p["mention"].as_bool().unwrap_or(false),
        thread_reply: p["thread"].as_bool().unwrap_or(false),
        breakthrough: p["anyway"].as_bool().unwrap_or(false),
        ..Reason::default()
    };
    if !notify_settings::notifies_doc(c, ws, user, conv.as_deref(), class, reason, now)? {
        return Ok(None);
    }
    let actor = p["actor"]
        .as_str()
        .map(|a| super::notify::display(c, a))
        .unwrap_or_default();
    let what = if ty == "document_mention" {
        "mentioned you in"
    } else {
        "commented on"
    };
    let (title_out, body) = match privacy(c, ws)?.as_str() {
        "full" | "sender_and_conversation" => {
            (title.clone(), format!("{actor} {what} this document"))
        }
        _ => ("Parla".to_owned(), "You have a new notification".to_owned()),
    };
    let badge: i64 = c.query_row(
        "SELECT COUNT(*) FROM conversation_members m JOIN conversations cv ON cv.id = m.conversation
         WHERE m.user = ?1 AND cv.workspace = ?2 AND m.is_muted = 0 AND cv.last_ts > m.last_read",
        params![user, ws],
        |r| r.get(0),
    )?;
    Ok(Some(json!({
        "collapse_key": format!("doc:{doc}"), "badge": badge, "title": title_out, "body": body,
        "document": doc, "comment": comment,
    })))
}

/// How long a do-not-disturb window is taken to last when it has no known
/// end (the retention of the once-per-window record), and how far back a
/// snooze set before its start was recorded is taken to reach.
const NOTIFY_ANYWAY_MAX_AGE_US: u64 = 3_600_000_000;

/// The sender of a direct message pushes it through the recipient's
/// do-not-disturb, once per message and once per do-not-disturb window, when the recipient allows it. Only
/// the sender may, only while the recipient is in do-not-disturb.
pub(crate) fn notify_anyway(tx: &mut Tx, ws: &str, actor: &str, conv: &str, ts: u64) -> Result<()> {
    use super::error::{StoreError, is_unique_violation};
    let row = super::ops::require_member(tx.conn, ws, actor, conv)?;
    if row.kind != "direct" {
        return Err(StoreError::Forbidden(
            "notify anyway works in direct messages".into(),
        ));
    }
    let author: Option<Option<String>> = tx
        .conn
        .query_row(
            "SELECT author FROM messages WHERE conversation = ?1 AND ts = ?2 AND deleted = 0 AND kind = 'user'",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(author) = author else {
        return Err(StoreError::NotFound("message".into()));
    };
    if author.as_deref() != Some(actor) {
        return Err(StoreError::Forbidden(
            "only the sender may notify anyway".into(),
        ));
    }
    let peer: Option<String> = tx
        .conn
        .query_row(
            "SELECT user FROM conversation_members WHERE conversation = ?1 AND user <> ?2 LIMIT 1",
            params![conv, actor],
            |r| r.get(0),
        )
        .optional()?;
    let Some(peer) = peer else {
        return Err(StoreError::InvalidRequest("nobody to notify".into()));
    };
    let dnd = super::people::dnd_of(tx.conn, &peer, tx.now, false)?;
    if dnd.allow_notify_anyway == Some(false) {
        return Err(StoreError::Forbidden(
            "this person does not allow notify anyway".into(),
        ));
    }
    if dnd.enabled != Some(true) {
        return Err(StoreError::Conflict(
            "the person is not in do not disturb".into(),
        ));
    }
    // Only a message sent inside this do-not-disturb: one sent before it
    // began was not held back. A snooze set before its start was recorded
    // falls back to the last hour.
    let began = super::people::dnd_window_start(tx.conn, &peer, tx.now)?
        .unwrap_or(tx.now.saturating_sub(NOTIFY_ANYWAY_MAX_AGE_US));
    if ts < began {
        return Err(StoreError::Conflict(
            "this message was sent before do not disturb began".into(),
        ));
    }
    // Once per sender and recipient in each do-not-disturb window.
    let window_end = dnd
        .next_end
        .unwrap_or(tx.now + NOTIFY_ANYWAY_MAX_AGE_US)
        .max(tx.now + 1);
    tx.conn.execute(
        "DELETE FROM notify_anyway_windows WHERE sender = ?1 AND recipient = ?2 AND window_end <= ?3",
        params![actor, peer, i(tx.now)],
    )?;
    let used: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM notify_anyway_windows WHERE sender = ?1 AND recipient = ?2)",
        params![actor, peer],
        |r| r.get(0),
    )?;
    if used {
        return Err(StoreError::Conflict(
            "you already notified this person anyway during this do not disturb".into(),
        ));
    }
    tx.conn.execute(
        "INSERT INTO notify_anyway_windows (sender, recipient, window_end) VALUES (?1, ?2, ?3)",
        params![actor, peer, i(window_end)],
    )?;
    let r = tx.conn.execute(
        "INSERT INTO notified_anyway (conversation, ts) VALUES (?1, ?2)",
        params![conv, i(ts)],
    );
    if let Err(e) = r {
        return Err(if is_unique_violation(&e) {
            StoreError::Conflict("this message was already notified anyway".into())
        } else {
            e.into()
        });
    }
    let devices: Vec<(String, String)> = {
        let mut st = tx.conn.prepare_cached(
            "SELECT id, device_class FROM push_devices WHERE workspace = ?1 AND user = ?2 LIMIT ?3",
        )?;
        st.query_map(params![ws, peer, SCAN_CAP], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    let reason = Reason {
        breakthrough: true,
        ..Reason::default()
    };
    for (device, class) in devices {
        if !notify_settings::notifies(tx.conn, ws, &peer, conv, &class, reason, tx.now)? {
            continue;
        }
        let key = format!("push:{device}:{conv}");
        super::jobs::disarm(tx.conn, &key)?;
        super::jobs::enqueue(
            tx.conn,
            KIND_PUSH,
            tx.now + PUSH_DELAY_US,
            &json!({ "device": device, "ws": ws, "conv": conv, "ts": ts, "user": peer,
                     "mention": false, "keyword": false, "thread": false, "anyway": true }),
            Some(&key),
        )?;
        tx.arm_job();
    }
    Ok(())
}

fn privacy(conn: &Connection, ws: &str) -> Result<String> {
    Ok(super::admin::settings_value(conn, ws)?["push_payload"]
        .as_str()
        .unwrap_or("sender_and_conversation")
        .to_owned())
}

fn idle_key(user: &str) -> String {
    format!("{KIND_IDLE_AWAY}:{user}")
}

/// The last time any session device of `user` reported activity.
fn any_active(c: &Connection, user: &str) -> Result<Option<u64>> {
    let last: Option<i64> = c.query_row(
        "SELECT MAX(active) FROM device_activity WHERE user = ?1",
        [user],
        |r| r.get(0),
    )?;
    Ok(last.map(u))
}

/// The last time a desktop (not mobile) device of `user` reported activity.
fn desktop_active(c: &Connection, user: &str, mobile: &[String]) -> Result<Option<u64>> {
    let mut st = c.prepare_cached("SELECT device, active FROM device_activity WHERE user = ?1")?;
    let rows: Vec<(String, i64)> = st
        .query_map([user], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|(d, _)| !mobile.contains(d))
        .map(|(_, a)| u(a))
        .max())
}

/// Moves the idle job of `user` to ten minutes from now.
fn arm_idle(t: &mut Tx, user: &str) -> Result<()> {
    super::jobs::arm(
        t.conn,
        KIND_IDLE_AWAY,
        t.now + IDLE_AWAY_US,
        &json!({ "user": user }),
        &idle_key(user),
    )?;
    t.arm_job();
    Ok(())
}

impl SqliteStorage {
    /// A socket of `user` opened: the person has an idle job (one per
    /// person), due ten minutes from now unless one is already queued. True
    /// when it queued one.
    pub fn ensure_idle_away(&self, user: &str) -> Result<bool> {
        let queued: bool = self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM jobs WHERE dedupe_key = ?1)",
                [idle_key(user)],
                |r| r.get(0),
            )?)
        })?;
        if queued {
            return Ok(false);
        }
        self.write(|t| {
            let first = t.now + IDLE_AWAY_US;
            super::jobs::enqueue(
                t.conn,
                KIND_IDLE_AWAY,
                first,
                &json!({ "user": user }),
                Some(&idle_key(user)),
            )?;
            t.arm_job();
            Ok(())
        })?;
        Ok(true)
    }

    /// The idle job of `user` runs. True when they have been silent for the
    /// whole span (the job is done); otherwise it moves to the time they
    /// would be, from the latest `active` of any of their devices.
    pub fn fire_idle_away(&self, user: &str) -> Result<Committed<bool>> {
        self.write(|t| {
            let last = any_active(t.conn, user)?;
            match last {
                Some(l) if l + IDLE_AWAY_US > t.now => {
                    super::jobs::arm(
                        t.conn,
                        KIND_IDLE_AWAY,
                        l + IDLE_AWAY_US,
                        &json!({ "user": user }),
                        &idle_key(user),
                    )?;
                    t.arm_job();
                    Ok(false)
                }
                _ => Ok(true),
            }
        })
    }

    /// Records that `user` is using `device` now; at most one write per
    /// [`ACTIVE_GRAIN_US`] for a device. True when it wrote.
    pub fn touch_device_active(&self, device: &str, user: &str) -> Result<bool> {
        // Only a session device is a desktop or a phone: personal tokens and
        // app user tokens are not, and they never report activity.
        if device.is_empty()
            || device.starts_with(crate::auth::pat::ID_PREFIX)
            || device.starts_with(super::app_grants::ID_PREFIX)
        {
            return Ok(false);
        }
        Ok(self
            .write(|t| {
                let old: Option<i64> = t
                    .conn
                    .query_row(
                        "SELECT active FROM device_activity WHERE device = ?1",
                        [device],
                        |r| r.get(0),
                    )
                    .optional()?;
                // While a push of this person is held, the next report is
                // written whatever the window says: the held push waits on it.
                let waiting = |conn: &Connection| -> Result<bool> {
                    Ok(conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM jobs WHERE held_user = ?1 AND kind = ?2)",
                        params![user, KIND_PUSH],
                        |r| r.get(0),
                    )?)
                };
                match old {
                    Some(a) if u(a) + ACTIVE_GRAIN_US > t.now && !waiting(t.conn)? => Ok(false),
                    Some(_) => {
                        t.conn.execute(
                            "UPDATE device_activity SET active = ?2, user = ?3 WHERE device = ?1",
                            params![device, i(t.now), user],
                        )?;
                        arm_idle(t, user)?;
                        Ok(true)
                    }
                    None => {
                        t.conn.execute(
                            "INSERT INTO device_activity (device, user, active) VALUES (?1, ?2, ?3)",
                            params![device, user, i(t.now)],
                        )?;
                        arm_idle(t, user)?;
                        Ok(true)
                    }
                }
            })?
            .value)
    }

    /// When `device` last reported activity.
    pub fn device_last_active(&self, device: &str) -> Result<Option<u64>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT active FROM device_activity WHERE device = ?1",
                [device],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(u))
        })
    }

    /// Decides what the push job `p` does now. `live` are the devices that
    /// have a connected socket of the person. A device with a push
    /// registration is a mobile one, any other a desktop or web one.
    pub fn push_gate(&self, p: &Value, live: &[String]) -> Result<PushGate> {
        let (ws, user) = (
            p["ws"].as_str().unwrap_or_default(),
            p["user"].as_str().unwrap_or_default(),
        );
        let push_dev = p["device"].as_str().unwrap_or_default();
        let now = self.clock.now_us();
        self.read(|c| {
            let mobile: Vec<String> = {
                let mut st = c.prepare_cached(
                    "SELECT DISTINCT session FROM push_devices WHERE user = ?1 AND session IS NOT NULL",
                )?;
                st.query_map([user], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            // This phone is in the foreground: it shows the message itself.
            let own: Option<Option<String>> = c
                .query_row(
                    "SELECT session FROM push_devices WHERE id = ?1",
                    [push_dev],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(Some(session)) = own
                && live.contains(&session)
                && let Some(a) = c
                    .query_row(
                        "SELECT active FROM device_activity WHERE device = ?1",
                        [&session],
                        |r| r.get::<_, i64>(0),
                    )
                    .optional()?
                && u(a) + ACTIVE_GRAIN_US > now
            {
                return Ok(PushGate::Skip);
            }
            let last = desktop_active(c, user, &mobile)?;
            // Held before: it is judged again from the desktop's last activity
            // and the setting as they are now, up to a day after the first
            // hold. Activity is not proof the message was seen, so it moves
            // the time instead of dropping the push.
            let held = p["since"].as_u64().is_some();
            if held && now >= p["held_at"].as_u64().unwrap_or(now) + HOLD_LIMIT_US {
                return Ok(PushGate::Skip);
            }
            if !held && !live.iter().any(|d| !mobile.contains(d)) {
                return Ok(PushGate::Send);
            }
            let away: bool = c
                .query_row(
                    "SELECT presence_setting = 'away' FROM users WHERE id = ?1",
                    [user],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(false);
            let minutes = notify_settings::load(c, ws, user)?["mobile_after_idle_minutes"]
                .as_u64()
                .unwrap_or(notify_settings::DEFAULT_IDLE_MINUTES);
            let Some(last) = last else {
                return Ok(PushGate::Send);
            };
            if away || minutes == 0 {
                return Ok(PushGate::Send);
            }
            let until = last + minutes * 60_000_000;
            Ok(if until <= now {
                PushGate::Send
            } else {
                PushGate::Hold { until, since: last }
            })
        })
    }

    /// The user a held push job waits for (`None` when it is not held).
    pub fn held_user_of(&self, id: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(
                c.query_row("SELECT held_user FROM jobs WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .flatten(),
            )
        })
    }

    /// Keeps the claimed push job `id` for later: it runs again at `until`
    /// and remembers the activity it saw (`since`). Only the holder of `claim`
    /// can hold it; false when nothing was changed.
    pub fn hold_push(&self, id: &str, claim: &str, until: u64, since: u64) -> Result<bool> {
        Ok(self
            .write(|t| {
                let payload: Option<String> = t
                    .conn
                    .query_row(
                        "SELECT payload_json FROM jobs
                         WHERE id = ?1 AND lease_owner = ?2 AND lease_until IS NOT NULL",
                        params![id, claim],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(payload) = payload else {
                    return Ok(false);
                };
                let mut v: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
                v["since"] = json!(since);
                if v["held_at"].as_u64().is_none() {
                    v["held_at"] = json!(i(t.now));
                }
                let user = v["user"].as_str().map(str::to_owned);
                Ok(t.conn.execute(
                    "UPDATE jobs SET due = ?3, payload_json = ?4, attempts = 0, lease_owner = NULL,
                            lease_until = NULL, last_error = NULL, held_user = ?5
                     WHERE id = ?1 AND lease_owner = ?2 AND lease_until IS NOT NULL",
                    params![id, claim, i(until), v.to_string(), user],
                )? > 0)
            })?
            .value)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_push_device(
        &self,
        ws: &str,
        user: &str,
        platform: &str,
        token: &str,
        app_id: &str,
        locale: Option<&str>,
        device_class: &str,
        session: &str,
    ) -> Result<(Value, bool)> {
        if platform.is_empty()
            || platform.len() > 32
            || !platform
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            return Err(bad("platform is a short lower case name"));
        }
        if token.is_empty() || token.len() > 4096 || token.chars().any(char::is_control) {
            return Err(bad("token is 1 to 4096 characters"));
        }
        if crate::crypt::Sealer::is_sealed(token) {
            return Err(bad("token is not a push token"));
        }
        if app_id.is_empty() || app_id.len() > 128 || app_id.chars().any(char::is_control) {
            return Err(bad("app_id is 1 to 128 characters"));
        }
        if !matches!(device_class, "mobile" | "desktop") {
            return Err(bad("device_class is mobile or desktop"));
        }
        if locale.is_some_and(|l| l.len() > 35 || l.chars().any(char::is_control)) {
            return Err(bad("locale is at most 35 characters"));
        }
        let hash = crate::auth::tokens::sha256_hex(token);
        let id = new_id("pd_");
        let stored = match self.active_sealer() {
            Some(s) => s
                .seal(SEAL_PURPOSE, &id, token)
                .map_err(StoreError::Internal)?,
            None => token.to_owned(),
        };
        let c = self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            // A token belongs to one person: whoever registers it takes it
            // over from anyone else (a device handed on must not keep
            // receiving the previous person's pushes).
            let others: Vec<String> = {
                let mut st = t
                    .conn
                    .prepare("SELECT id FROM push_devices WHERE token_hash = ?1 AND user <> ?2")?;
                st.query_map(params![hash, user], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for d in others {
                t.conn.execute("DELETE FROM push_devices WHERE id = ?1", [&d])?;
                super::jobs::disarm_prefix(t.conn, &format!("push:{d}:"))?;
            }
            let existing: Option<Value> = t
                .conn
                .query_row(
                    &format!("SELECT {COLS} FROM push_devices WHERE user = ?1 AND token_hash = ?2"),
                    params![user, hash],
                    device_json,
                )
                .optional()?;
            if let Some(v) = existing {
                t.conn.execute(
                    "UPDATE push_devices SET session = ?3 WHERE user = ?1 AND token_hash = ?2",
                    params![user, hash, session],
                )?;
                return Ok((v, false));
            }
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM push_devices WHERE user = ?1",
                [user],
                |r| r.get(0),
            )?;
            if n >= MAX_DEVICES {
                return Err(StoreError::TooLarge("at most 20 push devices".into()));
            }
            t.conn.execute(
                "INSERT INTO push_devices (id, workspace, user, platform, token_hash, token, app_id, locale, device_class, created, session)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![id, ws, user, platform, hash, stored, app_id, locale, device_class, i(t.now), session],
            )?;
            let v = t.conn.query_row(
                &format!("SELECT {COLS} FROM push_devices WHERE id = ?1"),
                [&id],
                device_json,
            )?;
            Ok((v, true))
        })?;
        Ok(c.value)
    }

    pub fn list_push_devices(&self, user: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLS} FROM push_devices WHERE user = ?1 ORDER BY created"
            ))?;
            let rows = st
                .query_map([user], device_json)?
                .collect::<std::result::Result<_, _>>()?;
            Ok(rows)
        })
    }

    pub fn delete_push_device(&self, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let n = t.conn.execute(
                "DELETE FROM push_devices WHERE id = ?1 AND user = ?2",
                params![id, user],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("device".into()));
            }
            super::jobs::disarm_prefix(t.conn, &format!("push:{id}:"))?;
            Ok(())
        })
    }

    /// Forgets a device the push service rejected.
    pub fn drop_push_device(&self, id: &str) -> Result<Committed<()>> {
        self.write(|t| {
            t.conn
                .execute("DELETE FROM push_devices WHERE id = ?1", [id])?;
            super::jobs::disarm_prefix(t.conn, &format!("push:{id}:"))?;
            Ok(())
        })
    }

    /// What to send for the queued job `p`, or `None` when it no longer
    /// applies: the device or message is gone, the user has read the
    /// message, or notifications are off now (do-not-disturb, schedule).
    pub fn push_plan(&self, p: &Value) -> Result<Option<PushPlan>> {
        let (device, ws, conv) = (
            p["device"].as_str().unwrap_or_default(),
            p["ws"].as_str().unwrap_or_default(),
            p["conv"].as_str().unwrap_or_default(),
        );
        let ts = p["ts"].as_u64().unwrap_or(0);
        let now = self.clock.now_us();
        let found = self.read(|c| {
            #[allow(clippy::type_complexity)]
            let d: Option<(String, String, String, String, Option<String>, String, String)> = c
                .query_row(
                    "SELECT user, platform, token, app_id, locale, device_class, id FROM push_devices WHERE id = ?1",
                    [device],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                )
                .optional()?;
            let Some((user, platform, stored, app_id, locale, class, id)) = d else {
                return Ok(None);
            };
            if p["item"].is_string() {
                return Ok(plan_item(c, ws, p, &user, &class, now)?.map(|payload| {
                    (id, platform, stored, app_id, locale, user, payload)
                }));
            }
            if p["doc"].is_string() {
                return Ok(plan_doc(c, ws, p, &user, &class, now)?.map(|payload| {
                    (id, platform, stored, app_id, locale, user, payload)
                }));
            }
            let msg: Option<(Option<String>, String, bool)> = c
                .query_row(
                    "SELECT author, text, deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
                    params![conv, i(ts)],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((author, text, false)) = msg else {
                return Ok(None);
            };
            let last_read: Option<i64> = c
                .query_row(
                    "SELECT last_read FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                    params![conv, user],
                    |r| r.get(0),
                )
                .optional()?;
            if last_read.is_none_or(|l| u(l) >= ts) {
                return Ok(None);
            }
            let reason = Reason {
                mention: p["mention"].as_bool().unwrap_or(false),
                keyword: p["keyword"].as_bool().unwrap_or(false),
                thread_reply: p["thread"].as_bool().unwrap_or(false),
                breakthrough: p["anyway"].as_bool().unwrap_or(false),
            };
            if !notify_settings::notifies(c, ws, &user, conv, &class, reason, now)? {
                return Ok(None);
            }
            let sender = author
                .as_deref()
                .map(|a| super::notify::display(c, a))
                .unwrap_or_default();
            let (kind, name): (String, Option<String>) = c.query_row(
                "SELECT kind, name FROM conversations WHERE id = ?1",
                [conv],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let label = if kind == "direct" || kind == "group" {
                sender.clone()
            } else {
                format!("#{}", name.unwrap_or_default())
            };
            let badge: i64 = c.query_row(
                "SELECT COUNT(*) FROM conversation_members m JOIN conversations cv ON cv.id = m.conversation
                 WHERE m.user = ?1 AND cv.workspace = ?2 AND m.is_muted = 0 AND cv.last_ts > m.last_read",
                params![user, ws],
                |r| r.get(0),
            )?;
            let snippet: String = text.chars().take(100).collect();
            let (title, body) = match privacy(c, ws)?.as_str() {
                "full" => (label.clone(), format!("{sender}: {snippet}")),
                "minimal" => ("Parla".to_owned(), "You have a new message".to_owned()),
                _ => (label.clone(), format!("{sender} sent a message")),
            };
            Ok(Some((
                id, platform, stored, app_id, locale, user,
                json!({ "collapse_key": conv, "badge": badge, "title": title, "body": body,
                        "conversation": conv, "ts": ts }),
            )))
        })?;
        let Some((id, platform, stored, app_id, locale, user, payload)) = found else {
            return Ok(None);
        };
        let _ = user;
        let token = if crate::crypt::Sealer::is_sealed(&stored) {
            self.sealer
                .get()
                .ok_or_else(|| StoreError::Internal("a sealed token needs the key".into()))?
                .open(SEAL_PURPOSE, &id, &stored)
                .map_err(StoreError::Internal)?
        } else {
            stored
        };
        Ok(Some(PushPlan {
            device: id,
            platform,
            app_id,
            token,
            locale,
            payload,
        }))
    }
}
