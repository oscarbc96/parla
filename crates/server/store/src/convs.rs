//! Conversation management: system messages, channel changes,
//! deletion, conversation groups, browsing and paging, default channels.
//! Every mutation runs in one write transaction and appends its events there.

use crate::db::{Connection, params};
use protocol::{Conversation, Group, Id, PatchConversation, PatchGroup, Policies, PostingRule};
use serde_json::json;

use super::Storage;
use super::clock::{new_id, prefix};
use super::cursor;
use super::error::{Result, StoreError, is_unique_violation};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// The SQLite storage behind a `dyn Storage`, for the operations of this module
/// and of `people`.
pub fn sql(s: &dyn Storage) -> &SqliteStorage {
    s.as_any()
        .downcast_ref()
        .expect("this build serves SQLite storage")
}

pub fn is_admin(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

/// The most managers one conversation has.
const MAX_MANAGERS: i64 = 50;
/// The most people and user groups of one posting allow list.
const MAX_POSTERS: usize = 100;

pub(crate) fn is_manager(conn: &Connection, conv: &str, user: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_members
         WHERE conversation = ?1 AND user = ?2 AND role = 'manager')",
        [conv, user],
        |r| r.get(0),
    )?)
}

/// Whether `user` manages `conv`: an admin (when `admin`, the caller's admin
/// role counted), or a manager of it while the workspace setting
/// `manage_channels` is `managers` (the default; `admins` keeps it to admins).
pub(crate) fn may_manage(
    conn: &Connection,
    ws: &str,
    conv: &str,
    user: &str,
    admin: bool,
) -> Result<bool> {
    if admin {
        return Ok(true);
    }
    let s = super::admin::settings_value(conn, ws)?;
    if s["manage_channels"].as_str() == Some("admins") {
        return Ok(false);
    }
    is_manager(conn, conv, user)
}

/// Makes `user` a manager of `conv` (the creator, at creation).
pub(crate) fn make_manager(conn: &Connection, conv: &str, user: &str) -> Result<()> {
    conn.execute(
        "UPDATE conversation_members SET role = 'manager' WHERE conversation = ?1 AND user = ?2",
        [conv, user],
    )?;
    Ok(())
}

/// Whether `user` (workspace role `role`) may post in `conv` under its posting
/// rule `posting`; `reply` is a reply in a thread.
pub(crate) fn can_post(
    conn: &Connection,
    role: &str,
    user: &str,
    conv: &str,
    posting: &str,
    reply: bool,
) -> Result<bool> {
    if posting == "everyone" || is_admin(role) {
        return Ok(true);
    }
    let replies: bool = conn.query_row(
        "SELECT thread_replies FROM conversations WHERE id = ?1",
        [conv],
        |r| r.get(0),
    )?;
    if reply && replies {
        return Ok(true);
    }
    Ok(match posting {
        "managers" => is_manager(conn, conv, user)?,
        "list" => {
            is_manager(conn, conv, user)?
                || conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM conversation_posters p
                     WHERE p.conversation = ?1
                       AND ((p.kind = 'user' AND p.subject = ?2)
                         OR (p.kind = 'group' AND EXISTS (SELECT 1 FROM user_group_members g
                               JOIN user_groups ug ON ug.id = g.\"group\"
                               WHERE g.\"group\" = p.subject AND g.user = ?2
                                 AND ug.disabled = 0))))",
                    [conv, user],
                    |r| r.get(0),
                )?
        }
        _ => false,
    })
}

/// The `post` refusal for `user`, or `Ok` when they may post.
pub(crate) fn require_can_post(
    conn: &Connection,
    role: &str,
    user: &str,
    conv: &str,
    posting: &str,
    reply: bool,
) -> Result<()> {
    if can_post(conn, role, user, conv, posting, reply)? {
        return Ok(());
    }
    Err(StoreError::PolicyForbidden {
        policy: "post",
        message: match posting {
            "admins" => "Only admins may post in this channel.",
            "managers" => "Only managers may post in this channel.",
            _ => "You may not post in this channel.",
        }
        .into(),
    })
}

/// Channel names: lower case letters, digits, `-` and `_`, 1 to 80 bytes.
/// Upper case input is lower-cased.
pub(crate) fn channel_name(raw: &str) -> Result<String> {
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty()
        || name.len() > 80
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(StoreError::InvalidRequest(
            "name must be 1 to 80 characters of a to z, 0 to 9, - and _".into(),
        ));
    }
    Ok(name)
}

// ---------------------------------------------------------------- system messages

/// A piece of a system message: a person or plain text.
pub(crate) enum Part<'a> {
    User(&'a str),
    Text(&'a str),
}

fn display_of(conn: &Connection, user: &str) -> String {
    conn.query_row(
        "SELECT CASE WHEN display_name <> '' THEN display_name ELSE handle END FROM users WHERE id = ?1",
        [user],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// Posts a system message (`kind: system`, no author): its `content` is one
/// paragraph of `user` and `text` inlines, its `text` the same in plain words.
/// `actor` stays caught up when they were: a system message of their own
/// action is never unread to them.
pub(crate) fn system_message(
    tx: &mut Tx,
    ws: &str,
    conv: &str,
    actor: &str,
    parts: &[Part],
) -> Result<u64> {
    let mut inlines = vec![];
    let mut text = String::new();
    for p in parts {
        match p {
            Part::User(id) => {
                inlines.push(json!({ "type": "user", "id": id }));
                text.push_str(&display_of(tx.conn, id));
            }
            Part::Text(t) => {
                inlines.push(json!({ "type": "text", "text": t }));
                text.push_str(t);
            }
        }
    }
    let content = json!({ "blocks": [{ "type": "paragraph", "inlines": inlines }] });
    let last_ts: i64 = tx.conn.query_row(
        "SELECT last_ts FROM conversations WHERE id = ?1",
        [conv],
        |r| r.get(0),
    )?;
    let prior_latest = ops::latest_ts(tx.conn, conv)?.unwrap_or(0);
    let ts = tx.now.max(u(last_ts) + 1);
    tx.conn.execute(
        "INSERT INTO messages (conversation, ts, uuid, author, kind, content_json, text)
         VALUES (?1, ?2, ?3, NULL, 'system', ?4, ?5)",
        params![
            conv,
            i(ts),
            new_id(prefix::MESSAGE),
            content.to_string(),
            text
        ],
    )?;
    tx.conn.execute(
        "UPDATE conversations SET last_ts = ?1 WHERE id = ?2",
        params![i(ts), conv],
    )?;
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_posted",
        json!({ "conversation": conv, "ts": ts }),
    )?;
    let moved = tx.conn.execute(
        "UPDATE conversation_members SET last_read = ?3
         WHERE conversation = ?1 AND user = ?2 AND last_read >= ?4",
        params![conv, actor, i(ts), i(prior_latest)],
    )?;
    if moved > 0 {
        tx.emit(
            ws,
            Some(conv),
            Audience::User(actor.to_owned()),
            "read_marker",
            json!({ "conversation": conv, "user": actor }),
        )?;
    }
    Ok(ts)
}

// ---------------------------------------------------------------- helpers

/// A guest sees only the conversations they were added to.
pub(crate) fn require_not_guest(conn: &Connection, ws: &str, user: &str) -> Result<String> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if role == "guest" {
        return Err(StoreError::Forbidden("guests cannot do that".into()));
    }
    Ok(role)
}

fn conv_audience(kind: &str) -> Audience {
    if kind == "channel" {
        Audience::Workspace
    } else {
        Audience::Conversation
    }
}

pub(crate) fn changed_conversation(tx: &mut Tx, ws: &str, conv: &str, kind: &str) -> Result<()> {
    tx.emit(
        ws,
        Some(conv),
        conv_audience(kind),
        "conversation_updated",
        json!({ "conversation": conv }),
    )
}

fn page_limit(asked: Option<u32>, default: u32, max: u32) -> usize {
    asked.unwrap_or(default).clamp(1, max) as usize
}

// ---------------------------------------------------------------- patch

fn dedup(ids: &[Id]) -> Vec<Id> {
    let mut v = ids.to_vec();
    v.sort();
    v.dedup();
    v
}

/// The people and the user groups allowed to post under `list`, sorted.
fn posters(conn: &Connection, conv: &str) -> Result<(Vec<Id>, Vec<Id>)> {
    let mut st = conn.prepare_cached(
        "SELECT kind, subject FROM conversation_posters WHERE conversation = ?1 ORDER BY subject",
    )?;
    let rows: Vec<(String, String)> = st
        .query_map([conv], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut users = vec![];
    let mut groups = vec![];
    for (k, s) in rows {
        if k == "group" {
            groups.push(s);
        } else {
            users.push(s);
        }
    }
    Ok((users, groups))
}

/// Managing a conversation never reaches a person of a higher workspace rank
/// than the actor's: a manager cannot remove or demote an admin.
pub(crate) fn require_not_above(
    conn: &Connection,
    ws: &str,
    actor: &str,
    target: &str,
) -> Result<()> {
    if actor == target {
        return Ok(());
    }
    let rank_of = |u: &str| -> Result<u8> {
        Ok(super::admin::rank(
            &ops::workspace_role(conn, ws, u)?.unwrap_or_default(),
        ))
    };
    if rank_of(target)? > rank_of(actor)? {
        return Err(StoreError::Forbidden(
            "you cannot act on a member of a higher rank".into(),
        ));
    }
    Ok(())
}

/// The record of a member who became a manager of `conv` or stopped being one.
pub(crate) fn record_role(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    target: &str,
    old: &str,
    new: &str,
) -> Result<()> {
    tx.record_admin(
        "conversation.role_changed",
        actor,
        Some(ws),
        ("member", target),
        &[("conversation", conv), ("old_role", old), ("new_role", new)],
    )
}

/// `PATCH /conversations/{c}/members/{u}`: a member becomes a manager or
/// stops being one. Whoever may manage the conversation may do it.
pub(crate) fn set_member_role(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    target: &str,
    role: &str,
    admin_ok: bool,
) -> Result<Conversation> {
    let wsrole = ops::require_ws_member(tx.conn, ws, actor)?;
    let row = ops::conv_row(tx.conn, ws, conv)?;
    if row.kind != "channel" && row.kind != "private" {
        return Err(StoreError::Forbidden("only channels have managers".into()));
    }
    let member = ops::is_conv_member(tx.conn, conv, actor)?;
    let admin = admin_ok && is_admin(&wsrole);
    if !member && !admin {
        return Err(if row.kind == "channel" {
            StoreError::NotMember("conversation".into())
        } else {
            StoreError::NotFound("conversation".into())
        });
    }
    if role != "manager" && role != "member" {
        return Err(StoreError::InvalidRequest(
            "role is manager or member".into(),
        ));
    }
    if !may_manage(tx.conn, ws, conv, actor, admin)? {
        return Err(StoreError::Forbidden(
            "only a manager or an admin may do that".into(),
        ));
    }
    if !ops::is_conv_member(tx.conn, conv, target)? {
        return Err(StoreError::NotFound("member".into()));
    }
    if role == "member" {
        require_not_above(tx.conn, ws, actor, target)?;
    }
    if role == "member" && is_manager(tx.conn, conv, target)? {
        let n: i64 = tx.conn.query_row(
            "SELECT COUNT(*) FROM conversation_members WHERE conversation = ?1 AND role = 'manager'",
            [conv],
            |r| r.get(0),
        )?;
        if n <= 1 {
            return Err(StoreError::Conflict(
                "a conversation keeps at least one manager; appoint another first".into(),
            ));
        }
    }
    if role == "manager" {
        if ops::workspace_role(tx.conn, ws, target)?.as_deref() == Some("guest") {
            return Err(StoreError::InvalidRequest(
                "a guest cannot manage a channel".into(),
            ));
        }
        let n: i64 = tx.conn.query_row(
            "SELECT COUNT(*) FROM conversation_members WHERE conversation = ?1 AND role = 'manager'",
            [conv],
            |r| r.get(0),
        )?;
        if n >= MAX_MANAGERS && !is_manager(tx.conn, conv, target)? {
            return Err(StoreError::InvalidRequest(format!(
                "at most {MAX_MANAGERS} managers"
            )));
        }
    }
    let moved = tx.conn.execute(
        "UPDATE conversation_members SET role = ?3 WHERE conversation = ?1 AND user = ?2 AND role <> ?3",
        params![conv, target, role],
    )?;
    if moved > 0 {
        changed_conversation(tx, ws, conv, &row.kind)?;
        let was = if role == "manager" {
            "member"
        } else {
            "manager"
        };
        record_role(tx, ws, actor, conv, target, was, role)?;
    }
    ops::conversation_for(tx.conn, actor, &row)
}

pub(crate) fn patch_conversation(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    patch: PatchConversation,
    admin_ok: bool,
) -> Result<Conversation> {
    let role = ops::require_ws_member(tx.conn, ws, actor)?;
    let row = ops::conv_row(tx.conn, ws, conv)?;
    let member = ops::is_conv_member(tx.conn, conv, actor)?;
    let admin = admin_ok && is_admin(&role);
    if !member && !admin {
        return Err(if row.kind == "channel" {
            StoreError::NotMember("conversation".into())
        } else {
            StoreError::NotFound("conversation".into())
        });
    }
    if row.kind == "group" && !member {
        // Only a member of a group conversation converts or changes it; the
        // admin override does not reach conversations that are private to
        // their members.
        return Err(StoreError::NotFound("conversation".into()));
    }
    if role == "guest" {
        return Err(StoreError::Forbidden(
            "guests cannot change channels".into(),
        ));
    }
    let converting =
        row.kind == "group" && patch.kind.as_ref().is_some_and(|k| k.as_str() == "private");
    if row.kind == "direct" || (row.kind == "group" && !converting) {
        return Err(StoreError::Forbidden(
            "direct conversations cannot be changed".into(),
        ));
    }
    let manage = may_manage(tx.conn, ws, conv, actor, admin)?;
    let need_manage = || StoreError::Forbidden("only a manager or an admin may do that".into());
    let (cur_name, cur_topic, cur_purpose, cur_posting, cur_default): (
        String,
        String,
        String,
        String,
        bool,
    ) = tx.conn.query_row(
        "SELECT COALESCE(name, ''), topic, purpose, posting, is_default FROM conversations WHERE id = ?1",
        [conv],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let mut kind = row.kind.clone();
    let mut messages: Vec<Vec<String>> = vec![];
    let mut changed = false;

    let other_changes = patch.name.is_some()
        || patch.topic.is_some()
        || patch.purpose.is_some()
        || patch.posting.is_some()
        || patch.posting_users.is_some()
        || patch.posting_groups.is_some()
        || patch.thread_replies.is_some()
        || patch.kind.is_some()
        || patch.is_default.is_some()
        || patch.retention_days.is_some()
        || patch.calls_allowed.is_some()
        || patch.broadcast.is_some()
        || patch.group_id.is_some();
    if row.archived && other_changes && patch.is_archived != Some(false) {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }

    if let Some(archive) = patch.is_archived
        && archive != row.archived
    {
        if !manage {
            return Err(need_manage());
        }
        super::admin::require_policy(tx.conn, ws, actor, "archive")?;
        if archive && row.is_general {
            return Err(StoreError::Forbidden(
                "the general channel cannot be archived".into(),
            ));
        }
        tx.conn.execute(
            "UPDATE conversations SET archived = ?2 WHERE id = ?1",
            params![conv, archive],
        )?;
        super::app_events::emit(
            tx,
            ws,
            Some(conv),
            if archive {
                "conversation_archived"
            } else {
                "conversation_unarchived"
            },
            json!({ "by": actor }),
        )?;
        let name = if archive {
            "conversation.archived"
        } else {
            "conversation.unarchived"
        };
        tx.record_admin(name, actor, Some(ws), ("conversation", conv), &[])?;
        messages.push(vec![if archive {
            " archived the channel".into()
        } else {
            " unarchived the channel".into()
        }]);
        changed = true;
    }
    if converting {
        super::admin::require_policy(tx.conn, ws, actor, "create_private")?;
        let name = patch
            .name
            .as_deref()
            .map(channel_name)
            .transpose()?
            .ok_or_else(|| {
                StoreError::InvalidRequest("name is required to convert a group".into())
            })?;
        let r = tx.conn.execute(
            "UPDATE conversations SET kind = 'private', name = ?2, is_default = 0,
               creator = COALESCE(creator, ?3) WHERE id = ?1",
            params![conv, name, actor],
        );
        if let Err(e) = r {
            return Err(if is_unique_violation(&e) {
                StoreError::Conflict("a conversation with this name already exists".into())
            } else {
                e.into()
            });
        }
        kind = "private".into();
        record_converted(tx, ws, actor, conv, &row.kind, &kind)?;
        messages.push(vec![format!(
            " turned this conversation into the private channel #{name}"
        )]);
        changed = true;
    }
    if let Some(raw) = patch.name.as_ref().filter(|_| !converting) {
        let name = channel_name(raw)?;
        if name != cur_name {
            if !manage {
                return Err(need_manage());
            }
            let r = tx.conn.execute(
                "UPDATE conversations SET name = ?2 WHERE id = ?1",
                params![conv, name],
            );
            if let Err(e) = r {
                return Err(if is_unique_violation(&e) {
                    StoreError::Conflict("a conversation with this name already exists".into())
                } else {
                    e.into()
                });
            }
            super::app_events::emit(
                tx,
                ws,
                Some(conv),
                "conversation_renamed",
                json!({ "name": name, "previous_name": cur_name, "by": actor }),
            )?;
            let target = ("conversation", conv);
            tx.record_admin("conversation.renamed", actor, Some(ws), target, &[])?;
            messages.push(vec![format!(
                " renamed the channel from #{cur_name} to #{name}"
            )]);
            changed = true;
        }
    }
    if let Some(topic) = &patch.topic
        && *topic != cur_topic
    {
        if topic.len() > 2000 {
            return Err(StoreError::TooLarge("topic is too long".into()));
        }
        tx.conn.execute(
            "UPDATE conversations SET topic = ?2 WHERE id = ?1",
            params![conv, topic],
        )?;
        super::app_events::emit(
            tx,
            ws,
            Some(conv),
            "conversation_topic_changed",
            json!({ "field": "topic", "by": actor }),
        )?;
        messages.push(vec![if topic.is_empty() {
            " cleared the channel topic".into()
        } else {
            format!(" set the channel topic: {topic}")
        }]);
        changed = true;
    }
    if let Some(purpose) = &patch.purpose
        && *purpose != cur_purpose
    {
        if purpose.len() > 2000 {
            return Err(StoreError::TooLarge("purpose is too long".into()));
        }
        tx.conn.execute(
            "UPDATE conversations SET purpose = ?2 WHERE id = ?1",
            params![conv, purpose],
        )?;
        super::app_events::emit(
            tx,
            ws,
            Some(conv),
            "conversation_topic_changed",
            json!({ "field": "purpose", "by": actor }),
        )?;
        messages.push(vec![if purpose.is_empty() {
            " cleared the channel purpose".into()
        } else {
            format!(" set the channel purpose: {purpose}")
        }]);
        changed = true;
    }
    if let Some(p) = &patch.posting
        && *p != cur_posting
    {
        if !matches!(p.as_str(), "everyone" | "admins" | "managers" | "list") {
            return Err(StoreError::InvalidRequest(
                "posting must be everyone, admins, managers or list".into(),
            ));
        }
        if !manage {
            return Err(need_manage());
        }
        tx.conn.execute(
            "UPDATE conversations SET posting = ?2 WHERE id = ?1",
            params![conv, p],
        )?;
        changed = true;
    }
    if patch.posting_users.is_some() || patch.posting_groups.is_some() {
        if !manage {
            return Err(need_manage());
        }
        let (cur_users, cur_groups) = posters(tx.conn, conv)?;
        let users = match &patch.posting_users {
            Some(u) => dedup(u),
            None => cur_users.clone(),
        };
        let groups = match &patch.posting_groups {
            Some(g) => dedup(g),
            None => cur_groups.clone(),
        };
        if users.len() + groups.len() > MAX_POSTERS {
            return Err(StoreError::InvalidRequest(format!(
                "at most {MAX_POSTERS} people and groups may be allowed to post"
            )));
        }
        for u in &users {
            if ops::workspace_role(tx.conn, ws, u)?.is_none() {
                return Err(StoreError::InvalidRequest(
                    "posting_users must be workspace members".into(),
                ));
            }
        }
        for g in &groups {
            let ok: bool = tx.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM user_groups WHERE id = ?1 AND workspace = ?2)",
                [g, ws],
                |r| r.get(0),
            )?;
            if !ok {
                return Err(StoreError::InvalidRequest(
                    "posting_groups holds an unknown user group".into(),
                ));
            }
        }
        if users != cur_users || groups != cur_groups {
            tx.conn.execute(
                "DELETE FROM conversation_posters WHERE conversation = ?1",
                [conv],
            )?;
            for (kind, subjects) in [("user", &users), ("group", &groups)] {
                for sub in subjects {
                    tx.conn.execute(
                        "INSERT INTO conversation_posters (conversation, kind, subject) VALUES (?1, ?2, ?3)",
                        params![conv, kind, sub],
                    )?;
                }
            }
            changed = true;
        }
    }
    if let Some(allowed) = patch.calls_allowed {
        if !manage {
            return Err(need_manage());
        }
        let cur: bool = tx.conn.query_row(
            "SELECT calls_allowed FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        if cur != allowed {
            tx.conn.execute(
                "UPDATE conversations SET calls_allowed = ?2 WHERE id = ?1",
                params![conv, allowed],
            )?;
            if !allowed {
                // The call that is running ends with the switch.
                super::calls::end_active(tx, ws, Some(conv))?;
            }
            changed = true;
        }
    }
    if let Some(who) = &patch.broadcast {
        if !matches!(who.as_str(), "everyone" | "managers" | "admins") {
            return Err(StoreError::InvalidRequest(
                "broadcast must be everyone, managers or admins".into(),
            ));
        }
        if !manage {
            return Err(need_manage());
        }
        let cur: String = tx.conn.query_row(
            "SELECT broadcast FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        if cur != *who {
            tx.conn.execute(
                "UPDATE conversations SET broadcast = ?2 WHERE id = ?1",
                params![conv, who],
            )?;
            changed = true;
        }
    }
    if let Some(t) = patch.thread_replies {
        if !manage {
            return Err(need_manage());
        }
        let cur: bool = tx.conn.query_row(
            "SELECT thread_replies FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        if cur != t {
            tx.conn.execute(
                "UPDATE conversations SET thread_replies = ?2 WHERE id = ?1",
                params![conv, t],
            )?;
            changed = true;
        }
    }
    if let Some(k) = &patch.kind {
        match k.as_str() {
            "private" if kind == "channel" => {
                if !manage {
                    return Err(need_manage());
                }
                if row.is_general {
                    return Err(StoreError::Forbidden(
                        "the general channel cannot be made private".into(),
                    ));
                }
                tx.conn.execute(
                    "UPDATE conversations SET kind = 'private', is_default = 0 WHERE id = ?1",
                    [conv],
                )?;
                kind = "private".into();
                record_converted(tx, ws, actor, conv, &row.kind, &kind)?;
                messages.push(vec![" made the channel private".into()]);
                changed = true;
            }
            "channel" if kind == "private" => {
                // An admin only: a manager cannot expose a private history,
                // and nor can an admin who is not a member of the channel.
                if !admin || !member {
                    return Err(StoreError::Forbidden("only an admin may do that".into()));
                }
                tx.conn.execute(
                    "UPDATE conversations SET kind = 'channel' WHERE id = ?1",
                    [conv],
                )?;
                kind = "channel".into();
                record_converted(tx, ws, actor, conv, &row.kind, &kind)?;
                messages.push(vec![" made the channel public".into()]);
                changed = true;
            }
            "private" if converting => {}
            "private" | "channel" if kind == k.as_str() => {}
            _ => {
                return Err(StoreError::InvalidRequest(
                    "only a channel becomes private or a private channel public".into(),
                ));
            }
        }
    }
    if let Some(days) = patch.retention_days {
        if !manage {
            return Err(need_manage());
        }
        super::admin::require_policy_scoped(
            tx.conn,
            ws,
            actor,
            admin_ok,
            "set_conversation_retention",
        )?;
        if days.is_some_and(|d| !(1..=36500).contains(&d)) {
            return Err(StoreError::InvalidRequest(
                "retention_days is 1 to 36500 or null".into(),
            ));
        }
        let cur: Option<i64> = tx.conn.query_row(
            "SELECT retention_days FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        if cur != days.map(i64::from) {
            tx.conn.execute(
                "UPDATE conversations SET retention_days = ?2 WHERE id = ?1",
                params![conv, days.map(i64::from)],
            )?;
            changed = true;
        }
    }
    if let Some(d) = patch.is_default
        && d != cur_default
    {
        if !admin {
            return Err(StoreError::Forbidden("only an admin may do that".into()));
        }
        if kind != "channel" {
            return Err(StoreError::InvalidRequest(
                "only public channels can be default channels".into(),
            ));
        }
        if !d && row.is_general {
            return Err(StoreError::Forbidden(
                "the general channel is always a default channel".into(),
            ));
        }
        tx.conn.execute(
            "UPDATE conversations SET is_default = ?2 WHERE id = ?1",
            params![conv, d],
        )?;
        changed = true;
    }
    if let Some(g) = &patch.group_id {
        if !manage {
            return Err(need_manage());
        }
        if let Some(g) = g {
            let ok: bool = tx.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM groups WHERE id = ?1 AND workspace = ?2)",
                [g, ws],
                |r| r.get(0),
            )?;
            if !ok {
                return Err(StoreError::InvalidRequest("unknown group_id".into()));
            }
        }
        let cur: Option<String> = tx.conn.query_row(
            "SELECT group_id FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        )?;
        if cur != *g {
            tx.conn.execute(
                "UPDATE conversations SET group_id = ?2 WHERE id = ?1",
                params![conv, g],
            )?;
            changed = true;
        }
    }
    if changed {
        changed_conversation(tx, ws, conv, &kind)?;
    }
    for m in &messages {
        let parts = [Part::User(actor), Part::Text(m[0].as_str())];
        system_message(tx, ws, conv, actor, &parts)?;
    }
    let row = ops::conv_row(tx.conn, ws, conv)?;
    ops::conversation_for(tx.conn, actor, &row)
}

// ---------------------------------------------------------------- mark all read

/// Marks every conversation of `ws` the user belongs to, and every thread they
/// follow, as read, in this one transaction. Each conversation that was unread
/// (or had mentions) gets one `read_marker` for the user, and a single
/// `thread_inbox_changed` tells their other sessions that threads moved.
/// Returns the number of conversations and threads that changed.
pub(crate) fn mark_all_read(tx: &mut Tx, ws: &str, user: &str) -> Result<(usize, usize)> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let moved: Vec<String> = {
        let mut st = tx.conn.prepare(
            "UPDATE conversation_members
             SET last_read = (SELECT c.last_ts FROM conversations c WHERE c.id = conversation_members.conversation)
             WHERE user = ?1
               AND conversation IN (SELECT c.id FROM conversations c WHERE c.workspace = ?2)
               AND (mentions > 0 OR last_read < COALESCE((SELECT MAX(x.ts) FROM messages x
                      WHERE x.conversation = conversation_members.conversation
                        AND (x.thread_root IS NULL OR x.broadcast = 1) AND x.deleted = 0), 0))
             RETURNING conversation",
        )?;
        st.query_map(params![user, ws], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for conv in &moved {
        super::mentions::recount(tx.conn, conv, user)?;
        tx.emit(
            ws,
            Some(conv),
            Audience::User(user.to_owned()),
            "read_marker",
            json!({ "conversation": conv, "user": user }),
        )?;
    }
    let threads = tx.conn.execute(
        "UPDATE thread_followers
         SET last_read = (SELECT m.latest_reply FROM messages m
                          WHERE m.conversation = thread_followers.conversation AND m.ts = thread_followers.root_ts)
         WHERE user = ?1 AND following = 1
           AND conversation IN (SELECT c.id FROM conversations c WHERE c.workspace = ?2)
           AND last_read < COALESCE((SELECT m.latest_reply FROM messages m
                          WHERE m.conversation = thread_followers.conversation AND m.ts = thread_followers.root_ts), 0)",
        params![user, ws],
    )?;
    if threads > 0 {
        tx.emit(
            ws,
            None,
            Audience::User(user.to_owned()),
            "thread_inbox_changed",
            json!({ "user": user }),
        )?;
    }
    Ok((moved.len(), threads))
}

// ---------------------------------------------------------------- delete

pub(crate) fn delete_conversation(tx: &mut Tx, ws: &str, actor: &str, conv: &str) -> Result<()> {
    let role = ops::require_ws_member(tx.conn, ws, actor)?;
    let row = ops::conv_row(tx.conn, ws, conv)?;
    let member = ops::is_conv_member(tx.conn, conv, actor)?;
    if !is_admin(&role) {
        return Err(if member || row.kind == "channel" {
            StoreError::Forbidden("only an admin may delete a conversation".into())
        } else {
            StoreError::NotFound("conversation".into())
        });
    }
    if row.is_general {
        return Err(StoreError::Forbidden(
            "the general channel cannot be deleted".into(),
        ));
    }
    let members = ops::conversation_audience(tx.conn, conv)?;
    // Told while the conversation still exists: what the app may see of it is
    // read from its row and members.
    super::app_events::emit(
        tx,
        ws,
        Some(conv),
        "conversation_deleted",
        json!({ "kind": row.kind, "by": actor }),
    )?;
    super::files::on_conversation_deleting(tx, ws, conv, true)?;
    super::kept::on_conversation_deleting(tx, ws, conv)?;
    super::extras::on_conversation_deleting(tx, ws, conv)?;
    for sql in [
        "DELETE FROM message_mentions WHERE conversation = ?1",
        "DELETE FROM reactions WHERE conversation = ?1",
        "DELETE FROM thread_followers WHERE conversation = ?1",
        "DELETE FROM message_files WHERE conversation = ?1",
        "DELETE FROM pins WHERE conversation = ?1",
        "DELETE FROM bookmarks WHERE conversation = ?1",
        "DELETE FROM saved WHERE conversation = ?1",
        "DELETE FROM scheduled WHERE conversation = ?1",
        "DELETE FROM reminders WHERE conversation = ?1",
        "DELETE FROM reminders WHERE target_conversation = ?1",
        "DELETE FROM webhooks WHERE conversation = ?1",
        "DELETE FROM messages WHERE conversation = ?1",
        "DELETE FROM conversation_members WHERE conversation = ?1",
        "DELETE FROM conversation_posters WHERE conversation = ?1",
        "DELETE FROM user_group_channels WHERE conversation = ?1",
        "DELETE FROM conversations WHERE id = ?1",
    ] {
        tx.conn.execute(sql, [conv])?;
    }
    if row.kind == "channel" {
        tx.emit(
            ws,
            Some(conv),
            Audience::Workspace,
            "conversation_removed",
            json!({ "conversation": conv }),
        )?;
    } else {
        for m in members {
            tx.emit(
                ws,
                Some(conv),
                Audience::User(m),
                "conversation_removed",
                json!({ "conversation": conv }),
            )?;
        }
    }
    let target = ("conversation", conv);
    let ids = [("kind", &*row.kind)];
    tx.record_admin("conversation.deleted", actor, Some(ws), target, &ids)
}

/// The record of a conversation whose kind changed.
fn record_converted(
    tx: &mut Tx,
    ws: &str,
    by: &str,
    conv: &str,
    old: &str,
    new: &str,
) -> Result<()> {
    let ids = [("old_kind", old), ("new_kind", new)];
    let target = ("conversation", conv);
    tx.record_admin("conversation.converted", by, Some(ws), target, &ids)
}

// ---------------------------------------------------------------- default channels

/// Joins `user` to the workspace's default channels (a new member).
pub(crate) fn join_defaults(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    let ids: Vec<String> = {
        let mut st = tx.conn.prepare(
            "SELECT id FROM conversations
             WHERE workspace = ?1 AND (is_default = 1 OR is_general = 1) AND kind = 'channel' AND archived = 0
             ORDER BY created, id",
        )?;
        st.query_map([ws], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in ids {
        if ops::is_conv_member(tx.conn, &id, user)? {
            continue;
        }
        let latest = ops::latest_ts(tx.conn, &id)?.unwrap_or(0);
        ops::insert_member(tx, &id, user, latest)?;
        changed_conversation(tx, ws, &id, "private")?;
    }
    Ok(())
}

/// Joins `user` to the conversations an invite names.
pub(crate) fn join_listed(tx: &mut Tx, ws: &str, user: &str, ids: &[String]) -> Result<()> {
    for id in ids {
        if ops::is_conv_member(tx.conn, id, user)? {
            continue;
        }
        let latest = ops::latest_ts(tx.conn, id)?.unwrap_or(0);
        ops::insert_member(tx, id, user, latest)?;
        changed_conversation(tx, ws, id, "private")?;
    }
    Ok(())
}

/// Reopens a closed direct or group conversation for every member it is closed
/// for, telling each of them.
pub(crate) fn reopen_closed(tx: &mut Tx, ws: &str, conv: &str, kind: &str) -> Result<()> {
    if kind != "direct" && kind != "group" {
        return Ok(());
    }
    let users: Vec<String> = {
        let mut st = tx.conn.prepare(
            "UPDATE conversation_members SET is_open = 1
             WHERE conversation = ?1 AND is_open = 0 RETURNING user",
        )?;
        st.query_map([conv], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for user in users {
        tx.emit(
            ws,
            Some(conv),
            Audience::User(user),
            "conversation_updated",
            json!({ "conversation": conv }),
        )?;
    }
    Ok(())
}

/// Whether `user` (workspace role `role`) may use `@channel` and `@here` in
/// `conv` under its `broadcast` rule: `everyone`, `managers` (the channel's
/// managers and admins) or `admins`.
pub(crate) fn broadcast_allowed(
    conn: &Connection,
    role: &str,
    user: &str,
    conv: &str,
    rule: &str,
) -> Result<bool> {
    Ok(match rule {
        "managers" => is_admin(role) || is_manager(conn, conv, user)?,
        "admins" => is_admin(role),
        _ => true,
    })
}

/// Per-viewer policy overrides: a restricted posting rule says who may post;
/// the managers of channels are listed.
pub(crate) fn apply_overrides(
    conn: &Connection,
    viewer: &str,
    convs: &mut [Conversation],
) -> Result<()> {
    let chans: Vec<&str> = convs
        .iter()
        .filter(|c| matches!(c.kind.as_str(), "channel" | "private"))
        .map(|c| c.id.as_str())
        .collect();
    if !chans.is_empty() {
        let ids = serde_json::to_string(&chans)?;
        let mut st = conn.prepare_cached(
            "SELECT conversation, user FROM conversation_members
             WHERE role = 'manager' AND conversation IN (SELECT value FROM json_each(?1))
             ORDER BY conversation, joined, user",
        )?;
        let rows: Vec<(String, String)> = st
            .query_map([ids], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        for (conv, user) in rows {
            if let Some(c) = convs.iter_mut().find(|c| c.id == conv) {
                c.manager_ids.push(user);
            }
        }
    }
    // The reader marked the restricted channels with an empty override.
    let marked: Vec<&str> = convs
        .iter()
        .filter(|c| c.policies.is_some())
        .map(|c| c.id.as_str())
        .collect();
    if marked.is_empty() {
        return Ok(());
    }
    let ids = serde_json::to_string(&marked)?;
    let mut st = conn.prepare_cached(
        "SELECT c.id, COALESCE(m.role, ''), c.posting, c.retention_days, c.thread_replies,
                c.calls_allowed, c.broadcast FROM conversations c
         LEFT JOIN memberships m ON m.workspace = c.workspace AND m.user = ?1
         WHERE (c.posting <> 'everyone' OR c.retention_days IS NOT NULL
                OR c.calls_allowed = 0 OR c.broadcast <> 'everyone')
           AND c.id IN (SELECT value FROM json_each(?2))",
    )?;
    type Restricted = (String, String, String, Option<u32>, bool, bool, String);
    let rows: Vec<Restricted> = st
        .query_map(params![viewer, ids], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })?
        .collect::<std::result::Result<_, _>>()?;
    for (id, role, posting, retention, replies, calls, broadcast) in rows {
        let Some(c) = convs.iter_mut().find(|c| c.id == id) else {
            continue;
        };
        let mut p = Policies::default();
        if posting != "everyone" {
            p.can.insert(
                "post".into(),
                can_post(conn, &role, viewer, &id, &posting, false)?,
            );
            if replies {
                p.can.insert(
                    "reply".into(),
                    can_post(conn, &role, viewer, &id, &posting, true)?,
                );
            }
            let (users, groups) = if posting == "list" {
                posters(conn, &id)?
            } else {
                (vec![], vec![])
            };
            c.posting = Some(PostingRule {
                mode: posting.clone(),
                users,
                groups,
                thread_replies: replies,
            });
        }
        p.retention_days = retention;
        if !calls {
            p.can.insert("calls".into(), false);
            p.extra.insert("calls_allowed".into(), json!(false));
        }
        if broadcast != "everyone" {
            p.extra.insert("broadcast".into(), json!(broadcast));
            if !broadcast_allowed(conn, &role, viewer, &id, &broadcast)? {
                p.can.insert("use_broadcast".into(), false);
            }
        }
        c.policies = Some(p);
    }
    Ok(())
}

// ---------------------------------------------------------------- groups

fn group_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(StoreError::InvalidRequest(
            "group name must be 1 to 100 bytes".into(),
        ));
    }
    Ok(name.to_owned())
}

fn require_admin(conn: &Connection, ws: &str, user: &str) -> Result<()> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if is_admin(&role) {
        Ok(())
    } else {
        Err(StoreError::Forbidden("only an admin may do that".into()))
    }
}

fn group_in(conn: &Connection, ws: &str, id: &str) -> Result<Group> {
    ops::group(conn, id)?
        .filter(|_| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM groups WHERE id = ?1 AND workspace = ?2)",
                [id, ws],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
        })
        .ok_or_else(|| StoreError::NotFound("group".into()))
}

pub(crate) fn make_group(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    name: &str,
    position: Option<i64>,
) -> Result<Group> {
    require_admin(tx.conn, ws, actor)?;
    let name = group_name(name)?;
    let position = match position {
        Some(p) => p,
        None => tx.conn.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM groups WHERE workspace = ?1",
            [ws],
            |r| r.get(0),
        )?,
    };
    ops::create_group(tx, ws, &name, position)
}

pub(crate) fn edit_group(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    patch: PatchGroup,
) -> Result<Group> {
    require_admin(tx.conn, ws, actor)?;
    let cur = group_in(tx.conn, ws, id)?;
    let name = match &patch.name {
        Some(n) => group_name(n)?,
        None => cur.name.clone(),
    };
    let position = patch.position.unwrap_or(cur.position);
    if name != cur.name || position != cur.position {
        tx.conn.execute(
            "UPDATE groups SET name = ?2, position = ?3 WHERE id = ?1",
            params![id, name, position],
        )?;
        tx.emit(
            ws,
            None,
            Audience::Workspace,
            "group_updated",
            json!({ "group": id }),
        )?;
    }
    Ok(Group {
        id: id.to_owned(),
        name,
        position,
    })
}

pub(crate) fn remove_group(tx: &mut Tx, ws: &str, actor: &str, id: &str) -> Result<()> {
    require_admin(tx.conn, ws, actor)?;
    group_in(tx.conn, ws, id)?;
    let moved: Vec<(String, String)> = {
        let mut st = tx.conn.prepare(
            "UPDATE conversations SET group_id = NULL WHERE group_id = ?1 RETURNING id, kind",
        )?;
        st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    tx.conn.execute("DELETE FROM groups WHERE id = ?1", [id])?;
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "group_removed",
        json!({ "group": id }),
    )?;
    for (conv, kind) in moved {
        changed_conversation(tx, ws, &conv, &kind)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- browse and paging

/// How the channel browser orders and filters (`archived`, `sort`, `order`).
#[derive(Clone, Copy, Debug, Default)]
pub struct BrowseOptions<'a> {
    /// `exclude` (default), `include` or `only`.
    pub archived: Option<&'a str>,
    /// `name` (default), `members` or `created`.
    pub sort: Option<&'a str>,
    /// `asc` or `desc`; names ascend by default, counts and dates descend.
    pub order: Option<&'a str>,
}

/// Public channels the user has not joined, `limit` at a time.
pub(crate) fn browse(
    conn: &Connection,
    ws: &str,
    user: &str,
    query: Option<&str>,
    opts: BrowseOptions<'_>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<(Vec<Conversation>, Option<String>)> {
    require_not_guest(conn, ws, user)?;
    // A bot sees only the conversations it is in.
    if super::automation::is_bot(conn, user)? {
        return Ok((vec![], None));
    }
    let bad = |m: &str| StoreError::InvalidRequest(m.into());
    let archived = match opts.archived.unwrap_or("exclude") {
        "exclude" => "AND c.archived = 0",
        "include" => "",
        "only" => "AND c.archived = 1",
        _ => return Err(bad("archived is exclude, include or only")),
    };
    let sort = opts.sort.unwrap_or("name");
    let (key, numeric) = match sort {
        "name" => ("lower(c.name)", false),
        "members" => ("COALESCE(cnt.n, 0)", true),
        "created" => ("c.created", true),
        _ => return Err(bad("sort is name, members or created")),
    };
    let desc = match opts.order {
        None => sort != "name",
        Some("asc") => false,
        Some("desc") => true,
        Some(_) => return Err(bad("order is asc or desc")),
    };
    let limit = page_limit(limit, 50, 200);
    let bad_cursor = || StoreError::InvalidRequest("bad cursor".into());
    let after: Option<(String, String)> = match cursor {
        Some(c) => {
            let raw = cursor::decode(c).ok_or_else(bad_cursor)?;
            let (n, id) = raw.split_once('\u{1}').ok_or_else(bad_cursor)?;
            Some((n.to_owned(), id.to_owned()))
        }
        None => None,
    };
    let like = query
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(|q| {
            let esc = q
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{esc}%")
        })
        .unwrap_or_else(|| "%".to_owned());
    let (op, dir) = if desc { ("<", "DESC") } else { (">", "ASC") };
    // Member counts come from one grouped count joined once, not a
    // subquery per channel.
    let count_join = if sort == "members" {
        "LEFT JOIN (SELECT x.conversation AS conv, COUNT(*) AS n
                    FROM conversation_members x JOIN conversations cc ON cc.id = x.conversation
                    WHERE cc.workspace = ?1 GROUP BY x.conversation) cnt ON cnt.conv = c.id"
    } else {
        ""
    };
    let sql = format!(
        "SELECT c.id, {key} FROM conversations c
         LEFT JOIN conversation_members m ON m.conversation = c.id AND m.user = ?2
         {count_join}
         WHERE c.workspace = ?1 AND c.kind = 'channel' {archived} AND m.user IS NULL
           AND (?7 = 0 OR ({key}, c.id) {op} (?3, ?4))
           AND (lower(c.name) LIKE ?5 ESCAPE '\\' OR lower(c.topic) LIKE ?5 ESCAPE '\\'
                OR lower(c.purpose) LIKE ?5 ESCAPE '\\')
         ORDER BY {key} {dir}, c.id {dir} LIMIT ?6"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let (use_after, key_text, key_num, id_after) = match &after {
        Some((k, id)) => (
            1_i64,
            k.clone(),
            if numeric {
                k.parse::<i64>().map_err(|_| bad_cursor())?
            } else {
                0
            },
            id.clone(),
        ),
        None => (0, String::new(), 0, String::new()),
    };
    let row = |r: &crate::db::Row| -> rusqlite::Result<(String, String)> {
        Ok((
            r.get(0)?,
            if numeric {
                r.get::<_, i64>(1)?.to_string()
            } else {
                r.get(1)?
            },
        ))
    };
    let found: Vec<(String, String)> = if numeric {
        st.query_map(
            params![
                ws,
                user,
                key_num,
                id_after,
                like,
                (limit + 1) as i64,
                use_after
            ],
            row,
        )?
        .collect::<std::result::Result<_, _>>()?
    } else {
        st.query_map(
            params![
                ws,
                user,
                key_text,
                id_after,
                like,
                (limit + 1) as i64,
                use_after
            ],
            row,
        )?
        .collect::<std::result::Result<_, _>>()?
    };
    let more = found.len() > limit;
    let page: Vec<&(String, String)> = found.iter().take(limit).collect();
    let next = if more {
        page.last()
            .map(|(id, n)| cursor::encode(&format!("{n}\u{1}{id}")))
    } else {
        None
    };
    let ids: Vec<&str> = page.iter().map(|(id, _)| id.as_str()).collect();
    let mut items = ops::conversations_in(conn, user, &ids)?;
    items.sort_by_key(|c| ids.iter().position(|i| *i == c.id));
    Ok((items, next))
}

/// Member ids of a conversation, `limit` at a time in join order.
pub(crate) fn members_page(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    cursor: Option<&str>,
    limit: Option<u32>,
    admin_ok: bool,
) -> Result<(Vec<Id>, Option<String>)> {
    // An admin may see who is in a channel they are not in (names only).
    if !ops::outside_admin(conn, ws, user, conv, admin_ok)? {
        ops::require_read(conn, ws, user, conv)?;
    }
    let limit = page_limit(limit, 100, 500);
    let (joined, after) = match cursor {
        Some(c) => {
            let raw =
                cursor::decode(c).ok_or_else(|| StoreError::InvalidRequest("bad cursor".into()))?;
            let (j, id) = raw
                .split_once('\u{1}')
                .ok_or_else(|| StoreError::InvalidRequest("bad cursor".into()))?;
            (
                j.parse::<i64>()
                    .map_err(|_| StoreError::InvalidRequest("bad cursor".into()))?,
                id.to_owned(),
            )
        }
        None => (i64::MIN, String::new()),
    };
    let mut st = conn.prepare_cached(
        "SELECT user, joined FROM conversation_members
         WHERE conversation = ?1 AND (joined, user) > (?2, ?3)
         ORDER BY joined, user LIMIT ?4",
    )?;
    let rows: Vec<(String, i64)> = st
        .query_map(params![conv, joined, after, (limit + 1) as i64], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() > limit;
    let next = if more {
        rows.get(limit - 1)
            .map(|(u, j)| cursor::encode(&format!("{j}\u{1}{u}")))
    } else {
        None
    };
    Ok((rows.into_iter().take(limit).map(|(u, _)| u).collect(), next))
}

// ---------------------------------------------------------------- SqliteStorage API

impl SqliteStorage {
    /// `POST /conversations/{c}/members`; an admin outside the channel may when `admin_ok`.
    pub fn add_members_scoped(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        ids: &[Id],
        admin_ok: bool,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| ops::add_members_scoped(t, ws, actor, conv, ids, admin_ok))
    }

    /// `PATCH /conversations/{c}`.
    pub fn patch_conversation(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        patch: PatchConversation,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| patch_conversation(t, ws, actor, conv, patch, true))
    }

    /// [`patch_conversation`](Self::patch_conversation) where the admin role
    /// counts only when `admin_ok` (a token without the admin scope).
    pub fn patch_conversation_scoped(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        patch: PatchConversation,
        admin_ok: bool,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| patch_conversation(t, ws, actor, conv, patch, admin_ok))
    }

    /// Removes a member; an admin outside a public or private channel may
    /// when `admin_ok` (see `ops::remove_member`).
    pub fn remove_member_scoped(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        target: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| ops::remove_member(t, ws, actor, conv, target, admin_ok))
    }

    /// `POST .../messages/{ts}/notify-anyway`.
    pub fn notify_anyway(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        ts: u64,
    ) -> Result<Committed<()>> {
        self.write(|t| super::push::notify_anyway(t, ws, actor, conv, ts))
    }

    /// `POST /read-all`: the number of conversations and threads marked read.
    pub fn mark_all_read(&self, ws: &str, user: &str) -> Result<Committed<(usize, usize)>> {
        self.write(|t| mark_all_read(t, ws, user))
    }

    /// `PATCH /conversations/{c}/members/{u}`.
    pub fn set_member_role(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        target: &str,
        role: &str,
        admin_ok: bool,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| set_member_role(t, ws, actor, conv, target, role, admin_ok))
    }

    /// Deletes a conversation for good (admins only).
    pub fn delete_conversation(&self, ws: &str, actor: &str, conv: &str) -> Result<Committed<()>> {
        self.write(|t| delete_conversation(t, ws, actor, conv))
    }

    pub fn browse_channels(
        &self,
        ws: &str,
        user: &str,
        query: Option<&str>,
        opts: BrowseOptions<'_>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Conversation>, Option<String>)> {
        self.read(|c| browse(c, ws, user, query, opts, cursor, limit))
    }

    pub fn conversation_members_page(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
        admin_ok: bool,
    ) -> Result<(Vec<Id>, Option<String>)> {
        self.read(|c| members_page(c, ws, user, conv, cursor, limit, admin_ok))
    }

    pub fn create_conversation_group(
        &self,
        ws: &str,
        actor: &str,
        name: &str,
        position: Option<i64>,
    ) -> Result<Committed<Group>> {
        self.write(|t| make_group(t, ws, actor, name, position))
    }

    pub fn patch_conversation_group(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        patch: PatchGroup,
    ) -> Result<Committed<Group>> {
        self.write(|t| edit_group(t, ws, actor, id, patch))
    }

    pub fn delete_conversation_group(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| remove_group(t, ws, actor, id))
    }

    pub fn conversation_groups(&self, ws: &str, user: &str) -> Result<Vec<Group>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            ops::list_groups(c, ws)
        })
    }
}

// ---------------------------------------------------------------- admin channel list

/// What the admin channel list asks for.
#[derive(Clone, Copy, Debug, Default)]
pub struct AdminChannelQuery<'a> {
    pub query: Option<&'a str>,
    /// `all` (default), `public` or `private`.
    pub kind: Option<&'a str>,
    /// `include` (default), `exclude` or `only`.
    pub archived: Option<&'a str>,
    /// `name` (default), `members`, `created` or `activity`.
    pub sort: Option<&'a str>,
    /// `asc` or `desc`; names ascend by default, the rest descend.
    pub order: Option<&'a str>,
    pub cursor: Option<&'a str>,
    pub limit: Option<u32>,
}

/// Every channel of the workspace, public or private, archived or not, for an
/// admin. Names, counts and dates only: no message content.
pub(crate) fn admin_channels(
    conn: &Connection,
    ws: &str,
    actor: &str,
    q: AdminChannelQuery<'_>,
) -> Result<(Vec<protocol::AdminChannel>, Option<String>)> {
    super::admin::require_admin(conn, ws, actor)?;
    let bad = |m: &str| StoreError::InvalidRequest(m.into());
    let kind = match q.kind.unwrap_or("all") {
        "all" => "c.kind IN ('channel', 'private')",
        "public" => "c.kind = 'channel'",
        "private" => "c.kind = 'private'",
        _ => return Err(bad("kind is all, public or private")),
    };
    let archived = match q.archived.unwrap_or("include") {
        "include" => "",
        "exclude" => "AND c.archived = 0",
        "only" => "AND c.archived = 1",
        _ => return Err(bad("archived is include, exclude or only")),
    };
    let sort = q.sort.unwrap_or("name");
    let (key, numeric) = match sort {
        "name" => ("lower(c.name)", false),
        "members" => ("COALESCE(cnt.n, 0)", true),
        "created" => ("c.created", true),
        "activity" => ("c.last_ts", true),
        _ => return Err(bad("sort is name, members, created or activity")),
    };
    let desc = match q.order {
        None => sort != "name",
        Some("asc") => false,
        Some("desc") => true,
        Some(_) => return Err(bad("order is asc or desc")),
    };
    let limit = page_limit(q.limit, 50, 200);
    let bad_cursor = || StoreError::InvalidRequest("bad cursor".into());
    let after: Option<(String, String)> = match q.cursor {
        Some(c) => {
            let raw = cursor::decode(c).ok_or_else(bad_cursor)?;
            let (n, id) = raw.split_once('\u{1}').ok_or_else(bad_cursor)?;
            Some((n.to_owned(), id.to_owned()))
        }
        None => None,
    };
    let like = q
        .query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let esc = s
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{esc}%")
        })
        .unwrap_or_else(|| "%".to_owned());
    let (op, dir) = if desc { ("<", "DESC") } else { (">", "ASC") };
    let sql = format!(
        "SELECT c.id, c.name, c.kind, c.topic, c.archived, c.is_general,
                COALESCE(cnt.n, 0),
                c.creator, c.created, c.last_ts,
                EXISTS(SELECT 1 FROM conversation_members y WHERE y.conversation = c.id AND y.user = ?2),
                {key}
         FROM conversations c
         LEFT JOIN (SELECT x.conversation AS conv, COUNT(*) AS n
                    FROM conversation_members x JOIN conversations cc ON cc.id = x.conversation
                    WHERE cc.workspace = ?1 GROUP BY x.conversation) cnt ON cnt.conv = c.id
         WHERE c.workspace = ?1 AND {kind} {archived}
           AND (?7 = 0 OR ({key}, c.id) {op} (?3, ?4))
           AND (lower(c.name) LIKE ?5 ESCAPE '\\' OR lower(c.topic) LIKE ?5 ESCAPE '\\')
         ORDER BY {key} {dir}, c.id {dir} LIMIT ?6"
    );
    let (use_after, key_text, key_num, id_after) = match &after {
        Some((k, id)) => (
            1_i64,
            k.clone(),
            if numeric {
                k.parse::<i64>().map_err(|_| bad_cursor())?
            } else {
                0
            },
            id.clone(),
        ),
        None => (0, String::new(), 0, String::new()),
    };
    let mut st = conn.prepare_cached(&sql)?;
    let row = |r: &crate::db::Row| -> rusqlite::Result<(protocol::AdminChannel, String)> {
        let last: i64 = r.get(9)?;
        let k = if numeric {
            r.get::<_, i64>(11)?.to_string()
        } else {
            r.get::<_, String>(11)?
        };
        Ok((
            protocol::AdminChannel {
                id: r.get(0)?,
                name: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                kind: r.get(2)?,
                topic: r.get(3)?,
                archived: r.get(4)?,
                is_general: r.get(5)?,
                member_count: r.get(6)?,
                creator: r.get(7)?,
                created: u(r.get(8)?),
                last_activity: (last > 0).then(|| u(last)),
                is_member: r.get(10)?,
            },
            k,
        ))
    };
    let found: Vec<(protocol::AdminChannel, String)> = if numeric {
        st.query_map(
            params![
                ws,
                actor,
                key_num,
                id_after,
                like,
                (limit + 1) as i64,
                use_after
            ],
            row,
        )?
        .collect::<std::result::Result<_, _>>()?
    } else {
        st.query_map(
            params![
                ws,
                actor,
                key_text,
                id_after,
                like,
                (limit + 1) as i64,
                use_after
            ],
            row,
        )?
        .collect::<std::result::Result<_, _>>()?
    };
    let more = found.len() > limit;
    let next = if more {
        found
            .get(limit - 1)
            .map(|(c, k)| cursor::encode(&format!("{k}\u{1}{}", c.id)))
    } else {
        None
    };
    Ok((
        found.into_iter().take(limit).map(|(c, _)| c).collect(),
        next,
    ))
}

impl SqliteStorage {
    pub fn admin_channels(
        &self,
        ws: &str,
        actor: &str,
        q: AdminChannelQuery<'_>,
    ) -> Result<(Vec<protocol::AdminChannel>, Option<String>)> {
        self.read(|c| admin_channels(c, ws, actor, q))
    }
}
