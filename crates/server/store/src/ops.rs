//! SQL operations. Mutations take a [`Tx`] (one open write transaction);
//! reads take a plain connection. Nothing here logs content.

use crate::db::{Connection, OptionalExtension, Row, params};
use parla_server_ext::ActionRecord;
use protocol::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::clock::{new_id, prefix};
use super::content::normalize;
use super::error::{Result, StoreError, is_unique_violation};
use super::types::*;
use super::{convs, files, kept, mentions, previews, threads};

pub(crate) fn i(v: u64) -> i64 {
    v.min(i64::MAX as u64) as i64
}
pub(crate) fn u(v: i64) -> u64 {
    v.max(0) as u64
}

/// An open write transaction plus what it has appended so far.
pub struct Tx<'a> {
    pub conn: &'a Connection<'a>,
    pub now: u64,
    pub events: Vec<EventRow>,
    pub replayed: bool,
    pub limits: &'a StoreLimits,
    /// See [`Committed::job_armed`](super::types::Committed::job_armed).
    pub job_armed: std::cell::Cell<bool>,
    /// See [`Committed::ended_access`](super::types::Committed::ended_access).
    pub ended_access: std::cell::RefCell<Vec<(String, Vec<String>)>>,
    /// See [`Committed::audience`](super::types::Committed::audience).
    pub audience: std::cell::RefCell<Vec<String>>,
    /// See [`Committed::actions`](super::types::Committed::actions).
    pub actions: Vec<ActionRecord>,
    /// Where the request that makes this change came from.
    pub(crate) source: super::actions::RecordSource,
}

impl Tx<'_> {
    /// Marks that the write queued a job.
    pub fn arm_job(&self) {
        self.job_armed.set(true);
    }

    /// Records a person whose access the write ended, with the ids revoked.
    pub fn note_ended_access(&self, user: &str, ids: Vec<String>) {
        self.ended_access.borrow_mut().push((user.to_owned(), ids));
    }

    /// Records a webinar whose audience numbers may have changed.
    pub fn note_audience(&self, call: &str) {
        let mut a = self.audience.borrow_mut();
        if !a.iter().any(|c| c == call) {
            a.push(call.to_owned());
        }
    }
}

impl Tx<'_> {
    /// Appends an event row with the next `seq` of the workspace.
    pub fn emit(
        &mut self,
        ws: &str,
        conv: Option<&str>,
        audience: Audience,
        kind: &str,
        payload: Value,
    ) -> Result<()> {
        let seq: i64 = self.conn.query_row(
            "UPDATE workspaces SET head_seq = head_seq + 1 WHERE id = ?1 RETURNING head_seq",
            [ws],
            |r| r.get(0),
        )?;
        self.conn.prepare_cached(
            "INSERT INTO events (workspace, seq, conversation, audience, type, payload_json, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?.execute(params![
            ws, seq, conv, audience.to_db(), kind, payload.to_string(), i(self.now)
        ])?;
        self.events.push(EventRow {
            workspace: ws.to_owned(),
            seq: u(seq),
            conversation: conv.map(str::to_owned),
            audience,
            kind: kind.to_owned(),
            payload,
            created: self.now,
        });
        Ok(())
    }
}

// ---------------------------------------------------------------- org

pub(crate) fn org(conn: &Connection) -> Result<OrgInfo> {
    let (id, name, created, settings): (String, String, i64, String) = conn
        .query_row(
            "SELECT id, name, created, settings_json FROM org LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("organisation".into()))?;
    let v: Value = serde_json::from_str(&settings)?;
    let epoch = v["epoch"].as_str().unwrap_or_default().to_owned();
    Ok(OrgInfo {
        id,
        name,
        created: u(created),
        epoch,
    })
}

pub(crate) fn create_org(tx: &mut Tx, name: &str) -> Result<OrgInfo> {
    let exists: bool = tx
        .conn
        .query_row("SELECT EXISTS(SELECT 1 FROM org)", [], |r| r.get(0))?;
    if exists {
        return Err(StoreError::Conflict(
            "the organisation already exists".into(),
        ));
    }
    let settings = json!({ "epoch": new_id(prefix::EPOCH) });
    tx.conn.execute(
        "INSERT INTO org (id, name, created, settings_json) VALUES (?1, ?2, ?3, ?4)",
        params![new_id(prefix::ORG), name, i(tx.now), settings.to_string()],
    )?;
    org(tx.conn)
}

pub(crate) fn rotate_epoch(tx: &mut Tx) -> Result<String> {
    let o = org(tx.conn)?;
    let epoch = new_id(prefix::EPOCH);
    tx.conn.execute(
        "UPDATE org SET settings_json = json_set(settings_json, '$.epoch', ?1) WHERE id = ?2",
        params![epoch, o.id],
    )?;
    Ok(epoch)
}

// ---------------------------------------------------------------- workspaces, users

pub(crate) fn create_workspace(tx: &mut Tx, name: &str) -> Result<WorkspaceInfo> {
    if name.trim().is_empty() || name.len() > 100 {
        return Err(StoreError::InvalidRequest(
            "workspace name must be 1 to 100 bytes".into(),
        ));
    }
    let id = new_id(prefix::WORKSPACE);
    tx.conn.execute(
        "INSERT INTO workspaces (id, name, created) VALUES (?1, ?2, ?3)",
        params![id, name, i(tx.now)],
    )?;
    Ok(WorkspaceInfo {
        id,
        name: name.to_owned(),
        icon_url: None,
    })
}

pub(crate) fn workspace_info(conn: &Connection, ws: &str) -> Result<WorkspaceInfo> {
    let (id, name, icon): (String, String, Option<String>) = conn
        .query_row(
            "SELECT id, name, icon_file FROM workspaces WHERE id = ?1",
            [ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("workspace".into()))?;
    Ok(WorkspaceInfo {
        icon_url: icon.and_then(|f| super::admin::file_url(conn, &id, &f)),
        id,
        name,
    })
}

/// Whether the workspace is in its deletion grace period.
pub(crate) fn workspace_is_deleted(conn: &Connection, ws: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT deleted_at IS NOT NULL FROM workspaces WHERE id = ?1",
            [ws],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

pub(crate) fn list_workspaces(conn: &Connection) -> Result<Vec<WorkspaceInfo>> {
    let ids: Vec<String> = {
        let mut st =
            conn.prepare("SELECT id FROM workspaces WHERE archived = 0 AND deleted_at IS NULL ORDER BY created, id")?;
        st.query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    ids.iter().map(|id| workspace_info(conn, id)).collect()
}

const USER_COLS: &str = "id, handle, email, display_name, real_name, title, pronouns, tz, locale, is_bot, org_role, deactivated, created";

fn user_row(r: &Row) -> rusqlite::Result<User> {
    Ok(User {
        id: r.get(0)?,
        handle: r.get(1)?,
        email: r.get(2)?,
        display_name: r.get(3)?,
        real_name: r.get(4)?,
        title: r.get(5)?,
        pronouns: r.get(6)?,
        tz: r.get(7)?,
        locale: r.get(8)?,
        is_bot: r.get(9)?,
        org_role: r.get(10)?,
        deactivated: r.get(11)?,
        created: u(r.get(12)?),
    })
}

pub(crate) fn create_user(tx: &mut Tx, new: NewUser) -> Result<User> {
    let handle = new.handle.trim().to_owned();
    if handle.is_empty()
        || handle.len() > 64
        || handle.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(StoreError::InvalidRequest("invalid handle".into()));
    }
    let email = new
        .email
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty());
    let role = if new.org_role.is_empty() {
        "member".to_owned()
    } else {
        new.org_role
    };
    let id = new_id(prefix::USER);
    let r = tx.conn.execute(
        "INSERT INTO users (id, handle, email, display_name, real_name, is_bot, org_role, created)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            handle,
            email,
            new.display_name,
            new.real_name,
            new.is_bot,
            role,
            i(tx.now)
        ],
    );
    match r {
        Err(e) if is_unique_violation(&e) => Err(StoreError::Conflict(
            "handle or email is already taken".into(),
        )),
        other => {
            other?;
            get_user(tx.conn, &id)
        }
    }
}

pub(crate) fn get_user(conn: &Connection, id: &str) -> Result<User> {
    conn.query_row(
        &format!("SELECT {USER_COLS} FROM users WHERE id = ?1"),
        [id],
        user_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("user".into()))
}

pub(crate) fn list_users(conn: &Connection) -> Result<Vec<User>> {
    let mut st = conn.prepare(&format!(
        "SELECT {USER_COLS} FROM users ORDER BY created, id"
    ))?;
    let rows = st.query_map([], user_row)?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn workspace_role(conn: &Connection, ws: &str, user: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT role FROM memberships WHERE workspace = ?1 AND user = ?2
             AND (expires IS NULL OR expires > parla_now())",
            [ws, user],
            |r| r.get(0),
        )
        .optional()?)
}

/// The caller's role, or `not_found` for an unknown workspace and `not_member`.
pub(crate) fn require_ws_member(conn: &Connection, ws: &str, user: &str) -> Result<String> {
    if let Some(r) = workspace_role(conn, ws, user)? {
        return Ok(r);
    }
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = ?1)",
        [ws],
        |r| r.get(0),
    )?;
    Err(if exists {
        StoreError::NotMember("workspace".into())
    } else {
        StoreError::NotFound("workspace".into())
    })
}

/// Columns `member_row` reads. The avatar is the absolute URL of the file's
/// content with a thumbnail width; `parla_now()` is the store's clock, so a
/// status past its expiry is never returned, whether or not the timer ran.
pub(crate) const MEMBER_COLS: &str = "u.id, u.handle, u.display_name, u.real_name, u.is_bot, u.deactivated, m.role, u.tz,
    s.emoji, s.text, s.expires,
    (CASE WHEN u.avatar_file IS NULL THEN NULL
          ELSE (SELECT json_extract(json, '$.public_url') FROM file_config WHERE id = 1)
               || '/v1/workspaces/' || m.workspace || '/files/' || u.avatar_file || '/content?w=64' END),
    EXISTS (SELECT 1 FROM call_participants cp JOIN calls c ON c.id = cp.call
            WHERE cp.user = u.id AND cp.left IS NULL AND c.ended IS NULL)";
pub(crate) const STATUS_JOIN: &str =
    "LEFT JOIN status s ON s.user = u.id AND (s.expires IS NULL OR s.expires > parla_now())";

/// SQL that keeps a guest's view of the directory to people who share a
/// conversation of the workspace (`m.workspace`) with them. `viewer` and
/// `guest` are parameter numbers.
pub(crate) fn directory_scope(viewer: usize, guest: usize) -> String {
    format!(
        "AND (?{guest} = 0 OR u.id = ?{viewer} OR EXISTS (
            SELECT 1 FROM conversation_members a JOIN conversation_members b ON b.conversation = a.conversation
            JOIN conversations sc ON sc.id = a.conversation AND sc.workspace = m.workspace
            WHERE a.user = ?{viewer} AND b.user = u.id))"
    )
}

/// Whether `id` is an active member of the workspace that `viewer` may see in
/// a picker: a guest sees only themselves and the people they share a
/// conversation with (the directory scope).
pub(crate) fn pickable_person(conn: &Connection, ws: &str, viewer: &str, id: &str) -> bool {
    let active = workspace_role(conn, ws, id).ok().flatten().is_some()
        && get_user(conn, id).is_ok_and(|u| !u.deactivated);
    if !active || viewer == id {
        return active;
    }
    if workspace_role(conn, ws, viewer).ok().flatten().as_deref() != Some("guest") {
        return true;
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM conversation_members a
           JOIN conversation_members b ON b.conversation = a.conversation
           JOIN conversations c ON c.id = a.conversation
           WHERE a.user = ?1 AND b.user = ?2 AND c.workspace = ?3)",
        [viewer, id, ws],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

pub(crate) fn member(conn: &Connection, ws: &str, user: &str) -> Result<Option<Member>> {
    let m = conn
        .query_row(
            &format!(
                "SELECT {MEMBER_COLS} FROM memberships m JOIN users u ON u.id = m.user
                 {STATUS_JOIN} WHERE m.workspace = ?1 AND m.user = ?2"
            ),
            [ws, user],
            member_row,
        )
        .optional()?;
    Ok(m)
}

pub(crate) fn member_row(r: &Row) -> rusqlite::Result<Member> {
    let emoji: Option<String> = r.get(8)?;
    let status = match emoji {
        Some(emoji) => Some(Status {
            emoji,
            text: r.get(9)?,
            expires: r.get::<_, Option<i64>>(10)?.map(u),
        }),
        None => None,
    };
    Ok(Member {
        id: r.get(0)?,
        handle: r.get(1)?,
        display_name: r.get(2)?,
        real_name: r.get(3)?,
        avatar_url: r.get(11)?,
        is_bot: r.get(4)?,
        deleted: r.get(5)?,
        role: r.get(6)?,
        status,
        tz: r.get(7)?,
        in_call: r.get(12)?,
    })
}

pub(crate) fn list_members(conn: &Connection, ws: &str) -> Result<Vec<Member>> {
    list_members_for(conn, ws, None)
}

/// The members `viewer` may see: everyone, or for a guest the people who
/// share a conversation with them.
pub(crate) fn list_members_for(
    conn: &Connection,
    ws: &str,
    viewer: Option<&str>,
) -> Result<Vec<Member>> {
    let guest = match viewer {
        Some(v) => workspace_role(conn, ws, v)?.as_deref() == Some("guest"),
        None => false,
    };
    let scope = directory_scope(2, 3);
    let mut st = conn.prepare(&format!(
        "SELECT {MEMBER_COLS} FROM memberships m JOIN users u ON u.id = m.user {STATUS_JOIN}
         WHERE m.workspace = ?1 {scope} ORDER BY m.joined, u.id"
    ))?;
    let rows = st.query_map(params![ws, viewer.unwrap_or(""), guest], member_row)?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn add_workspace_member(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    role: &str,
) -> Result<Member> {
    add_workspace_member_with(tx, ws, user, role, true)
}

/// `add_workspace_member`; `defaults` false skips the default channels (an
/// invite that names the conversations of a guest).
pub(crate) fn add_workspace_member_with(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    role: &str,
    defaults: bool,
) -> Result<Member> {
    workspace_info(tx.conn, ws)?;
    // Nobody joins a deleted workspace: its member list is kept aside and put
    // back whole by a restore.
    if workspace_is_deleted(tx.conn, ws)? {
        return Err(StoreError::Gone("workspace".into()));
    }
    let who = get_user(tx.conn, user)?;
    let role = if role.is_empty() { "member" } else { role };
    if who.is_bot && role != "member" {
        return Err(StoreError::InvalidRequest(
            "a bot is a plain member of a workspace".into(),
        ));
    }
    let existed = workspace_role(tx.conn, ws, user)?.is_some();
    tx.conn.execute(
        "INSERT INTO memberships (workspace, user, role, joined) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (workspace, user) DO UPDATE SET role = excluded.role",
        params![ws, user, role, i(tx.now)],
    )?;
    if !existed && !who.is_bot && defaults {
        convs::join_defaults(tx, ws, user)?;
    }
    if !existed && !who.is_bot {
        super::app_events::emit(tx, ws, None, "user_joined", json!({ "user": user }))?;
        tx.record_admin(
            "member.joined",
            user,
            Some(ws),
            ("member", user),
            &[("role", role)],
        )?;
    }
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "member_updated",
        json!({ "user": user }),
    )?;
    Ok(member(tx.conn, ws, user)?.expect("just inserted"))
}

pub(crate) fn create_group(tx: &mut Tx, ws: &str, name: &str, position: i64) -> Result<Group> {
    workspace_info(tx.conn, ws)?;
    if name.trim().is_empty() || name.len() > 100 {
        return Err(StoreError::InvalidRequest(
            "group name must be 1 to 100 bytes".into(),
        ));
    }
    let id = new_id(prefix::GROUP);
    tx.conn.execute(
        "INSERT INTO groups (id, workspace, name, position) VALUES (?1, ?2, ?3, ?4)",
        params![id, ws, name, position],
    )?;
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "group_updated",
        json!({ "group": id }),
    )?;
    Ok(Group {
        id,
        name: name.to_owned(),
        position,
    })
}

pub(crate) fn group(conn: &Connection, id: &str) -> Result<Option<Group>> {
    Ok(conn
        .query_row(
            "SELECT id, name, position FROM groups WHERE id = ?1",
            [id],
            |r| {
                Ok(Group {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    position: r.get(2)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn list_groups(conn: &Connection, ws: &str) -> Result<Vec<Group>> {
    let mut st = conn.prepare(
        "SELECT id, name, position FROM groups WHERE workspace = ?1 ORDER BY position, id",
    )?;
    let rows = st.query_map([ws], |r| {
        Ok(Group {
            id: r.get(0)?,
            name: r.get(1)?,
            position: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

// ---------------------------------------------------------------- conversations

pub(crate) struct ConvRow {
    pub id: String,
    pub kind: String,
    pub archived: bool,
    pub last_ts: u64,
    pub is_general: bool,
    pub posting: String,
}

pub(crate) fn conv_row(conn: &Connection, ws: &str, conv: &str) -> Result<ConvRow> {
    conn.query_row(
        "SELECT id, kind, archived, last_ts, is_general, posting
         FROM conversations WHERE id = ?1 AND workspace = ?2",
        [conv, ws],
        |r| {
            Ok(ConvRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                archived: r.get(2)?,
                last_ts: u(r.get(3)?),
                is_general: r.get(4)?,
                posting: r.get(5)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("conversation".into()))
}

pub(crate) fn is_conv_member(conn: &Connection, conv: &str, user: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_members WHERE conversation = ?1 AND user = ?2)",
        [conv, user],
        |r| r.get(0),
    )?)
}

/// Reading access: members, and anyone in the workspace for a public channel.
pub(crate) fn require_read(conn: &Connection, ws: &str, user: &str, conv: &str) -> Result<ConvRow> {
    let role = require_ws_member(conn, ws, user)?;
    let row = conv_row(conn, ws, conv)?;
    if is_conv_member(conn, conv, user)?
        || (row.kind == "channel" && role != "guest" && !super::automation::is_bot(conn, user)?)
    {
        Ok(row)
    } else {
        Err(StoreError::NotFound("conversation".into()))
    }
}

/// Writing access: members only (`not_member` for a public channel, `not_found` otherwise).
pub(crate) fn require_member(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
) -> Result<ConvRow> {
    require_ws_member(conn, ws, user)?;
    let row = conv_row(conn, ws, conv)?;
    if is_conv_member(conn, conv, user)? {
        Ok(row)
    } else if row.kind == "channel" {
        Err(StoreError::NotMember("conversation".into()))
    } else {
        Err(StoreError::NotFound("conversation".into()))
    }
}

/// Newest top-level or broadcast, non-deleted message.
pub(crate) fn latest_ts(conn: &Connection, conv: &str) -> Result<Option<u64>> {
    let v: Option<i64> = conn.query_row(
        "SELECT MAX(ts) FROM messages
         WHERE conversation = ?1 AND (thread_root IS NULL OR broadcast = 1) AND deleted = 0",
        [conv],
        |r| r.get(0),
    )?;
    Ok(v.map(u))
}

const CONV_SELECT: &str = "SELECT c.id, c.kind, c.name, c.topic, c.purpose, c.group_id, c.created,
        c.archived, c.is_general,
        m.last_read, m.mentions, m.is_open, m.is_muted, m.notify_level, m.user IS NOT NULL,
        (SELECT COUNT(*) FROM conversation_members x WHERE x.conversation = c.id),
        (SELECT MAX(ts) FROM messages WHERE conversation = c.id
           AND (thread_root IS NULL OR broadcast = 1) AND deleted = 0),
        CASE WHEN c.kind = 'direct' THEN
          COALESCE((SELECT p.user FROM conversation_members p WHERE p.conversation = c.id AND p.user <> ?1 LIMIT 1), ?1)
        END,
        (c.posting <> 'everyone' OR c.retention_days IS NOT NULL
         OR c.calls_allowed = 0 OR c.broadcast <> 'everyone'),
        COALESCE(m.push_level, 'default'), COALESCE(m.ignore_broadcasts, 0)
     FROM conversations c
     LEFT JOIN conversation_members m ON m.conversation = c.id AND m.user = ?1";

/// Conversations matching `cond` as `viewer` sees them, oldest first, in two
/// statements however many there are. `?1` is the viewer; `cond` may use
/// `?2` and up, bound from `args`.
fn conversations_where(
    conn: &Connection,
    viewer: &str,
    cond: &str,
    args: &[&dyn crate::db::ToSql],
) -> Result<Vec<Conversation>> {
    let mut bound: Vec<&dyn crate::db::ToSql> = vec![&viewer];
    bound.extend_from_slice(args);
    let mut out: Vec<Conversation> = {
        let mut st = conn.prepare_cached(&format!(
            "{CONV_SELECT} WHERE {cond} ORDER BY c.created, c.id"
        ))?;
        st.query_map(bound.as_slice(), |r| {
            let is_member: bool = r.get(14)?;
            let last_read = if is_member {
                Some(u(r.get::<_, i64>(9)?))
            } else {
                None
            };
            let latest: Option<u64> = r.get::<_, Option<i64>>(16)?.map(u);
            Ok(Conversation {
                id: r.get(0)?,
                kind: ConversationKind::from(r.get::<_, String>(1)?.as_str()),
                name: r.get(2)?,
                topic: r.get(3)?,
                purpose: r.get(4)?,
                is_member,
                is_archived: r.get(7)?,
                is_open: r.get::<_, Option<bool>>(11)?.unwrap_or(true),
                is_muted: r.get::<_, Option<bool>>(12)?.unwrap_or(false),
                peer: r.get(17)?,
                member_ids: vec![],
                member_count: Some(r.get(15)?),
                notify_level: NotifyLevel::from(
                    r.get::<_, Option<String>>(13)?
                        .unwrap_or_else(|| "default".to_owned())
                        .as_str(),
                ),
                push_level: NotifyLevel::from(r.get::<_, String>(19)?.as_str()),
                ignore_channel_mentions: r.get::<_, i64>(20)? != 0,
                // A placeholder for `apply_overrides`: set only for announcement channels.
                policies: if r.get::<_, bool>(18)? {
                    Some(Policies::default())
                } else {
                    None
                },
                group_id: r.get(5)?,
                created: u(r.get(6)?),
                last_read,
                latest,
                unread: is_member && latest.unwrap_or(0) > last_read.unwrap_or(0),
                mentions: if is_member { r.get(10)? } else { 0 },
                is_general: r.get(8)?,
                manager_ids: vec![],
                posting: None,
            })
        })?
        .collect::<std::result::Result<_, _>>()?
    };
    if out.iter().any(|c| c.kind == ConversationKind::Group) {
        let mut st = conn.prepare_cached(&format!(
            "SELECT x.conversation, x.user,
                    CASE WHEN u.display_name <> '' THEN u.display_name ELSE u.handle END
             FROM conversation_members x
             JOIN users u ON u.id = x.user
             JOIN conversations c ON c.id = x.conversation
             LEFT JOIN conversation_members m ON m.conversation = c.id AND m.user = ?1
             WHERE ({cond}) AND c.kind = 'group' ORDER BY x.conversation, x.joined, x.user"
        ))?;
        let rows: Vec<(String, String, String)> = st
            .query_map(bound.as_slice(), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut names: std::collections::HashMap<String, Vec<String>> = Default::default();
        for (conv, user, name) in rows {
            if let Some(c) = out.iter_mut().find(|c| c.id == conv) {
                if user != viewer {
                    names.entry(conv).or_default().push(name);
                }
                c.member_ids.push(user);
            }
        }
        // A group conversation's name is its other participants' names.
        for c in out.iter_mut().filter(|c| c.kind == ConversationKind::Group) {
            let mut n = names.remove(&c.id).unwrap_or_default();
            n.sort_by_key(|x| x.to_lowercase());
            c.name = Some(n.join(", ").chars().take(80).collect());
        }
    }
    convs::apply_overrides(conn, viewer, &mut out)?;
    Ok(out)
}

/// The conversations with these ids as `viewer` sees them (oldest first).
pub(crate) fn conversations_in(
    conn: &Connection,
    viewer: &str,
    ids: &[&str],
) -> Result<Vec<Conversation>> {
    let json = serde_json::to_string(ids)?;
    conversations_where(
        conn,
        viewer,
        "c.id IN (SELECT value FROM json_each(?2))",
        &[&json],
    )
}

pub(crate) fn conversation_for(
    conn: &Connection,
    viewer: &str,
    row: &ConvRow,
) -> Result<Conversation> {
    conversations_where(conn, viewer, "c.id = ?2", &[&row.id])?
        .pop()
        .ok_or_else(|| StoreError::NotFound("conversation".into()))
}

pub(crate) fn conversation(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    conv: &str,
) -> Result<Conversation> {
    let row = require_read(conn, ws, viewer, conv)?;
    conversation_for(conn, viewer, &row)
}

pub(crate) fn list_conversations(
    conn: &Connection,
    ws: &str,
    user: &str,
) -> Result<Vec<Conversation>> {
    require_ws_member(conn, ws, user)?;
    conversations_where(
        conn,
        user,
        "c.workspace = ?2 AND m.user IS NOT NULL
         AND (c.kind IN ('channel','private') OR m.is_open = 1)",
        &[&ws],
    )
}

/// Every conversation the user is in, open or not (`GET /counts`).
pub(crate) fn member_conversations(
    conn: &Connection,
    ws: &str,
    user: &str,
) -> Result<Vec<Conversation>> {
    require_ws_member(conn, ws, user)?;
    conversations_where(
        conn,
        user,
        "c.workspace = ?2 AND m.user IS NOT NULL",
        &[&ws],
    )
}

pub(crate) fn list_joinable(conn: &Connection, ws: &str, user: &str) -> Result<Vec<Conversation>> {
    convs::require_not_guest(conn, ws, user)?;
    conversations_where(
        conn,
        user,
        "c.workspace = ?2 AND c.kind = 'channel' AND c.archived = 0 AND m.user IS NULL",
        &[&ws],
    )
}

/// A guest of kind `single` belongs to one conversation: any other is refused
/// until an admin converts the guest. Every path that adds a person to a
/// conversation goes through `insert_member`.
fn check_single_guest(conn: &Connection, conv: &str, user: &str) -> Result<()> {
    let kind: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT m.guest_kind, m.guest_conv FROM memberships m
             JOIN conversations c ON c.workspace = m.workspace
             WHERE c.id = ?1 AND m.user = ?2 AND m.role = 'guest'",
            [conv, user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((k, allowed)) = kind
        && k == "single"
        && allowed.as_deref() != Some(conv)
    {
        return Err(StoreError::Forbidden(
            "a single-conversation guest cannot be added to another conversation".into(),
        ));
    }
    Ok(())
}

pub(crate) fn insert_member(tx: &Tx, conv: &str, user: &str, last_read: u64) -> Result<()> {
    check_single_guest(tx.conn, conv, user)?;
    tx.conn.execute(
        "INSERT OR IGNORE INTO conversation_members (conversation, user, joined, last_read)
         VALUES (?1, ?2, ?3, ?4)",
        params![conv, user, i(tx.now), i(last_read)],
    )?;
    Ok(())
}

fn conv_event_audience(kind: &str) -> Audience {
    if kind == "channel" {
        Audience::Workspace
    } else {
        Audience::Conversation
    }
}

pub(crate) fn idem_lookup(
    conn: &Connection,
    user: &str,
    key: &str,
    hash: &str,
) -> Result<Option<Value>> {
    let found: Option<(String, String)> = conn
        .query_row(
            "SELECT request_hash, response_json FROM idempotency WHERE user = ?1 AND key = ?2",
            [user, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match found {
        None => Ok(None),
        Some((h, resp)) if h == hash => Ok(Some(serde_json::from_str(&resp)?)),
        Some(_) => Err(StoreError::IdempotencyMismatch),
    }
}

pub(crate) fn idem_store(tx: &Tx, user: &str, key: &str, hash: &str, resp: &Value) -> Result<()> {
    tx.conn.execute(
        "INSERT INTO idempotency (user, key, request_hash, response_json, created) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![user, key, hash, resp.to_string(), i(tx.now)],
    )?;
    Ok(())
}

pub(crate) fn hash_of(v: &Value) -> String {
    crate::auth::tokens::hex(&Sha256::digest(v.to_string().as_bytes()))
}

pub(crate) fn create_conversation(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    req: CreateConversation,
) -> Result<Conversation> {
    create_conversation_chain(tx, ws, actor, req, None)
}

/// [`create_conversation`] for a step of a workflow run of depth `chain`: the
/// creation event carries it (`wf_depth`) so a `channel_created` workflow it
/// starts continues the chain instead of starting a new one.
pub(crate) fn create_conversation_chain(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    req: CreateConversation,
    chain: Option<u64>,
) -> Result<Conversation> {
    if require_ws_member(tx.conn, ws, actor)? == "guest" {
        return Err(StoreError::Forbidden(
            "guests cannot create channels".into(),
        ));
    }
    let kind = match req.kind.clone().unwrap_or(ConversationKind::Channel) {
        ConversationKind::Channel => "channel",
        ConversationKind::Private => "private",
        _ => {
            return Err(StoreError::InvalidRequest(
                "use the direct endpoint for direct and group conversations".into(),
            ));
        }
    };
    super::admin::require_policy(
        tx.conn,
        ws,
        actor,
        if kind == "private" {
            "create_private"
        } else {
            "create_channel"
        },
    )?;
    let name = convs::channel_name(req.name.as_deref().unwrap_or_default())?;
    let topic = req.topic.clone().unwrap_or_default();
    if topic.len() > 2000 {
        return Err(StoreError::TooLarge("topic is too long".into()));
    }
    let mut members: Vec<String> = req.member_ids.clone();
    members.sort();
    members.dedup();
    let idem = match &req.idempotency_key {
        Some(k) => {
            let key = format!("conv:{k}");
            let h = hash_of(
                &json!({ "ws": ws, "kind": kind, "name": name, "topic": topic, "members": members, "group": req.group_id }),
            );
            if let Some(v) = idem_lookup(tx.conn, actor, &key, &h)?
                && let Some(id) = v["conversation"].as_str()
            {
                tx.replayed = true;
                return conversation(tx.conn, ws, actor, id);
            }
            Some((key, h))
        }
        None => None,
    };
    if let Some(g) = &req.group_id {
        let ok: bool = tx.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM groups WHERE id = ?1 AND workspace = ?2)",
            [g, ws],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(StoreError::InvalidRequest("unknown group_id".into()));
        }
    }
    for m in &members {
        if workspace_role(tx.conn, ws, m)?.is_none() {
            return Err(StoreError::InvalidRequest(
                "member_ids must be workspace members".into(),
            ));
        }
    }
    let id = new_id(prefix::CONVERSATION);
    let r = tx.conn.execute(
        "INSERT INTO conversations (id, workspace, kind, name, topic, group_id, created, creator)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![id, ws, kind, name, topic, req.group_id, i(tx.now), actor],
    );
    if let Err(e) = r {
        return Err(if is_unique_violation(&e) {
            StoreError::Conflict("a conversation with this name already exists".into())
        } else {
            e.into()
        });
    }
    insert_member(tx, &id, actor, 0)?;
    convs::make_manager(tx.conn, &id, actor)?;
    for m in &members {
        insert_member(tx, &id, m, 0)?;
    }
    if let Some((key, h)) = idem {
        idem_store(tx, actor, &key, &h, &json!({ "conversation": id }))?;
    }
    // Its creator is its first manager, which has no record of its own.
    let target = ("conversation", &*id);
    let ids = [("kind", kind)];
    tx.record_admin("conversation.created", actor, Some(ws), target, &ids)?;
    super::app_events::emit(
        tx,
        ws,
        Some(&id),
        "conversation_created",
        json!({ "name": name, "kind": kind, "creator": actor }),
    )?;
    // `created` marks the first update of a new channel: the `channel_created`
    // trigger of workflows reads it (clients ignore it).
    let mut payload = json!({ "conversation": id, "created": true, "creator": actor });
    if let Some(d) = chain {
        payload["wf_depth"] = json!(d);
    }
    tx.emit(
        ws,
        Some(&id),
        conv_event_audience(kind),
        "conversation_updated",
        payload,
    )?;
    conversation(tx.conn, ws, actor, &id)
}

pub(crate) fn open_direct(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    user_ids: &[Id],
) -> Result<Conversation> {
    require_ws_member(tx.conn, ws, actor)?;
    // One other person is a direct conversation, two to eight a group, nobody
    // else a conversation with yourself (notes to self).
    let mut all: Vec<String> = user_ids.iter().filter(|u| *u != actor).cloned().collect();
    all.sort();
    all.dedup();
    if all.len() > 8 {
        return Err(StoreError::InvalidRequest(
            "a group conversation has at most 8 other people".into(),
        ));
    }
    all.push(actor.to_owned());
    all.sort();
    for m in &all {
        if workspace_role(tx.conn, ws, m)?.is_none() {
            return Err(StoreError::InvalidRequest(
                "user_ids must be workspace members".into(),
            ));
        }
    }
    let key = format!("{ws}:{}", all.join(","));
    let existing: Option<String> = tx
        .conn
        .query_row(
            "SELECT id FROM conversations WHERE direct_key = ?1",
            [&key],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        let open: bool = tx.conn.query_row(
            "SELECT is_open FROM conversation_members WHERE conversation = ?1 AND user = ?2",
            [id.as_str(), actor],
            |r| r.get(0),
        )?;
        if !open {
            tx.conn.execute(
                "UPDATE conversation_members SET is_open = 1 WHERE conversation = ?1 AND user = ?2",
                [id.as_str(), actor],
            )?;
            tx.emit(
                ws,
                Some(&id),
                Audience::User(actor.to_owned()),
                "conversation_updated",
                json!({ "conversation": id }),
            )?;
        }
        return conversation(tx.conn, ws, actor, &id);
    }
    let kind = if all.len() <= 2 { "direct" } else { "group" };
    let id = new_id(prefix::CONVERSATION);
    tx.conn.execute(
        "INSERT INTO conversations (id, workspace, kind, created, creator, direct_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, ws, kind, i(tx.now), actor, key],
    )?;
    for m in &all {
        insert_member(tx, &id, m, 0)?;
    }
    // The creator of a group conversation keeps the rights over it once it
    // becomes a private channel.
    convs::make_manager(tx.conn, &id, actor)?;
    tx.emit(
        ws,
        Some(&id),
        Audience::Conversation,
        "conversation_updated",
        json!({ "conversation": id }),
    )?;
    conversation(tx.conn, ws, actor, &id)
}

pub(crate) fn join_conversation(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
) -> Result<Conversation> {
    if require_ws_member(tx.conn, ws, user)? == "guest" {
        return Err(StoreError::Forbidden("guests cannot join channels".into()));
    }
    let row = conv_row(tx.conn, ws, conv)?;
    if is_conv_member(tx.conn, conv, user)? {
        return conversation_for(tx.conn, user, &row);
    }
    if row.kind != "channel" {
        return Err(StoreError::NotFound("conversation".into()));
    }
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    let latest = latest_ts(tx.conn, conv)?.unwrap_or(0);
    insert_member(tx, conv, user, latest)?;
    super::app_events::emit(tx, ws, Some(conv), "member_joined", json!({ "user": user }))?;
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "member_joined",
        json!({ "conversation": conv, "user": user }),
    )?;
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "conversation_updated",
        json!({ "conversation": conv }),
    )?;
    if super::admin::join_leave_messages(tx.conn, ws) {
        convs::system_message(
            tx,
            ws,
            conv,
            user,
            &[
                convs::Part::User(user),
                convs::Part::Text(" joined the channel"),
            ],
        )?;
    }
    conversation_for(tx.conn, user, &row)
}

fn drop_member(tx: &mut Tx, ws: &str, conv: &str, user: &str) -> Result<()> {
    tx.conn.execute(
        "DELETE FROM conversation_members WHERE conversation = ?1 AND user = ?2",
        [conv, user],
    )?;
    super::app_events::emit(tx, ws, Some(conv), "member_left", json!({ "user": user }))?;
    super::extras::on_member_dropped(tx, ws, conv, user)?;
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "conversation_removed",
        json!({ "conversation": conv }),
    )?;
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "conversation_updated",
        json!({ "conversation": conv }),
    )?;
    Ok(())
}

pub(crate) fn leave_conversation(tx: &mut Tx, ws: &str, user: &str, conv: &str) -> Result<()> {
    let row = require_member(tx.conn, ws, user, conv)?;
    if row.kind == "direct" || row.kind == "group" {
        return Err(StoreError::Forbidden(
            "cannot leave a direct conversation".into(),
        ));
    }
    if row.is_general {
        return Err(StoreError::Forbidden(
            "the general channel cannot be left".into(),
        ));
    }
    drop_member(tx, ws, conv, user)?;
    if super::admin::join_leave_messages(tx.conn, ws) {
        convs::system_message(
            tx,
            ws,
            conv,
            user,
            &[
                convs::Part::User(user),
                convs::Part::Text(" left the channel"),
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn add_members(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    ids: &[Id],
) -> Result<Conversation> {
    add_members_chain(tx, ws, actor, conv, ids, None)
}

/// A workspace admin (with the admin scope) outside a public or private
/// channel may manage its members; anyone else needs to be in it.
pub(crate) fn outside_admin(
    conn: &Connection,
    ws: &str,
    actor: &str,
    conv: &str,
    admin_ok: bool,
) -> Result<bool> {
    if !admin_ok {
        return Ok(false);
    }
    let role = workspace_role(conn, ws, actor)?.unwrap_or_default();
    Ok(convs::is_admin(&role)
        && !is_conv_member(conn, conv, actor)?
        && conv_row(conn, ws, conv).is_ok_and(|r| r.kind == "channel" || r.kind == "private"))
}

/// [`add_members`] where an admin outside the channel may add people when
/// `admin_ok` (a token with the admin scope).
pub(crate) fn add_members_scoped(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    ids: &[Id],
    admin_ok: bool,
) -> Result<Conversation> {
    add_members_inner(tx, ws, actor, conv, ids, None, admin_ok)
}

/// `add_members` for a step of a workflow run of depth `chain`: the
/// `member_joined` events carry it (`wf_depth`) so a workflow they start
/// continues the chain instead of starting a new one.
pub(crate) fn add_members_chain(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    ids: &[Id],
    chain: Option<u64>,
) -> Result<Conversation> {
    add_members_inner(tx, ws, actor, conv, ids, chain, false)
}

fn add_members_inner(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    ids: &[Id],
    chain: Option<u64>,
    admin_ok: bool,
) -> Result<Conversation> {
    let outside = outside_admin(tx.conn, ws, actor, conv, admin_ok)?;
    let row = if outside {
        conv_row(tx.conn, ws, conv)?
    } else {
        require_member(tx.conn, ws, actor, conv)?
    };
    // Only a member of a private channel adds anyone to it, whatever their
    // role: an outside administrator could otherwise read its history through
    // a bot or a second account.
    if outside && row.kind == "private" {
        return Err(StoreError::Forbidden(
            "only a member of a private channel adds people to it".into(),
        ));
    }
    if row.kind == "direct" || row.kind == "group" {
        return Err(StoreError::Forbidden(
            "cannot add people to a direct conversation".into(),
        ));
    }
    if workspace_role(tx.conn, ws, actor)?.as_deref() == Some("guest") {
        return Err(StoreError::PolicyForbidden {
            policy: "invite",
            message: "guests cannot invite people".into(),
        });
    }
    if row.kind == "private" {
        super::admin::require_policy(tx.conn, ws, actor, "invite")?;
    }
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    let latest = latest_ts(tx.conn, conv)?.unwrap_or(0);
    let mut added_ids: Vec<String> = vec![];
    for id in ids {
        if workspace_role(tx.conn, ws, id)?.is_none() {
            return Err(StoreError::InvalidRequest(
                "user_ids must be workspace members".into(),
            ));
        }
        if !is_conv_member(tx.conn, conv, id)? {
            insert_member(tx, conv, id, latest)?;
            super::activity::on_invite(tx, ws, conv, id, actor)?;
            added_ids.push(id.clone());
        }
    }
    for id in &added_ids {
        super::app_events::emit(
            tx,
            ws,
            Some(conv),
            "member_joined",
            json!({ "user": id, "by": actor }),
        )?;
        let mut payload = json!({ "conversation": conv, "user": id });
        if let Some(d) = chain {
            payload["wf_depth"] = json!(d);
        }
        tx.emit(
            ws,
            Some(conv),
            Audience::User(id.clone()),
            "member_joined",
            payload,
        )?;
    }
    if !added_ids.is_empty() {
        tx.emit(
            ws,
            Some(conv),
            Audience::Conversation,
            "conversation_updated",
            json!({ "conversation": conv }),
        )?;
        let mut parts = vec![convs::Part::User(actor), convs::Part::Text(" added ")];
        for (k, id) in added_ids.iter().enumerate() {
            if k > 0 {
                parts.push(convs::Part::Text(", "));
            }
            parts.push(convs::Part::User(id));
        }
        parts.push(convs::Part::Text(" to the channel"));
        convs::system_message(tx, ws, conv, actor, &parts)?;
    }
    conversation_for(tx.conn, actor, &row)
}

/// Removes `target` from `conv`. A workspace admin who is not in the
/// conversation may do it for a public or a private channel when `admin_ok`
/// (a token with the admin scope), as for the other changes an admin makes to
/// a channel; direct and group conversations stay private to their members.
pub(crate) fn remove_member(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    conv: &str,
    target: &str,
    admin_ok: bool,
) -> Result<()> {
    if actor == target {
        return leave_conversation(tx, ws, actor, conv);
    }
    let role = workspace_role(tx.conn, ws, actor)?.unwrap_or_default();
    let outside_admin = admin_ok
        && convs::is_admin(&role)
        && !is_conv_member(tx.conn, conv, actor)?
        && conv_row(tx.conn, ws, conv).is_ok_and(|r| r.kind == "channel" || r.kind == "private");
    let row = if outside_admin {
        conv_row(tx.conn, ws, conv)?
    } else {
        require_member(tx.conn, ws, actor, conv)?
    };
    if row.kind == "direct" || row.kind == "group" {
        return Err(StoreError::Forbidden(
            "cannot remove people from a direct conversation".into(),
        ));
    }
    if !convs::may_manage(tx.conn, ws, conv, actor, convs::is_admin(&role))? {
        return Err(StoreError::Forbidden(
            "not allowed to remove members".into(),
        ));
    }
    // The rank check comes first: whoever is above the actor gets the same
    // answer whether or not they are in the channel, so an admin outside a
    // private channel learns nothing about its members.
    convs::require_not_above(tx.conn, ws, actor, target)?;
    if !is_conv_member(tx.conn, conv, target)? {
        return Err(StoreError::NotFound("member".into()));
    }
    if row.is_general {
        return Err(StoreError::Forbidden(
            "nobody can be removed from the general channel".into(),
        ));
    }
    drop_member(tx, ws, conv, target)?;
    convs::system_message(
        tx,
        ws,
        conv,
        actor,
        &[
            convs::Part::User(actor),
            convs::Part::Text(" removed "),
            convs::Part::User(target),
            convs::Part::Text(" from the channel"),
        ],
    )?;
    Ok(())
}

pub(crate) fn conversation_members(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
) -> Result<Vec<Id>> {
    require_read(conn, ws, user, conv)?;
    let mut st = conn.prepare(
        "SELECT user FROM conversation_members WHERE conversation = ?1 ORDER BY joined, user",
    )?;
    Ok(st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Current members of a conversation without any viewer check (fan-out).
pub(crate) fn conversation_audience(conn: &Connection, conv: &str) -> Result<Vec<Id>> {
    let mut st =
        conn.prepare_cached("SELECT user FROM conversation_members WHERE conversation = ?1")?;
    Ok(st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

// ---------------------------------------------------------------- messages

/// Gives `messages` their app metadata when `viewer` is an app (a bot). A
/// person's view of a message never carries it.
fn fill_metadata(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    messages: &mut [Message],
) -> Result<()> {
    if messages.is_empty() || !super::automation::is_bot(conn, viewer)? {
        return Ok(());
    }
    let tss: Vec<u64> = messages.iter().map(|m| m.ts).collect();
    let json = serde_json::to_string(&tss)?;
    let mut st = conn.prepare_cached(
        "SELECT ts, metadata FROM messages
         WHERE conversation = ?1 AND metadata IS NOT NULL AND deleted = 0
           AND ts IN (SELECT CAST(value AS INTEGER) FROM json_each(?2))",
    )?;
    let rows: Vec<(i64, String)> = st
        .query_map(params![conv, json], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (ts, raw) in rows {
        if let Some(m) = messages.iter_mut().find(|m| m.ts == u(ts))
            && let Ok(meta) = serde_json::from_str::<protocol::MessageMetadata>(&raw)
        {
            m.metadata = Some(Box::new(meta));
        }
    }
    Ok(())
}

const MSG_COLS: &str = "ts, uuid, author, kind, content_json, text, thread_root, broadcast, edited, deleted, client_msg_id, reply_count, latest_reply, webhook, override_name, override_icon";

fn message_row(r: &Row, conv: &str) -> rusqlite::Result<Message> {
    let deleted: bool = r.get(9)?;
    let kind: String = r.get(3)?;
    let content_json: Option<String> = r.get(4)?;
    let content = if deleted {
        None
    } else {
        content_json.and_then(|j| serde_json::from_str::<Content>(&j).ok())
    };
    Ok(Message {
        conversation: conv.to_owned(),
        ts: u(r.get(0)?),
        uuid: r.get(1)?,
        author: if deleted { None } else { r.get(2)? },
        content,
        text: if deleted { String::new() } else { r.get(5)? },
        thread_root: r.get::<_, Option<i64>>(6)?.map(u),
        broadcast: r.get(7)?,
        reply_count: r.get(11)?,
        latest_reply: r.get::<_, Option<i64>>(12)?.map(u),
        reply_users: vec![],
        edited: if deleted {
            None
        } else {
            r.get::<_, Option<i64>>(8)?.map(u)
        },
        client_msg_id: if deleted { None } else { r.get(10)? },
        reactions: vec![],
        files: vec![],
        pinned: false,
        saved: false,
        forwarded: None,
        metadata: None,
        app_override: if deleted {
            None
        } else {
            let name: Option<String> = r.get(14)?;
            let icon: Option<String> = r.get(15)?;
            (name.is_some() || icon.is_some()).then_some(protocol::AppOverride {
                app: true,
                display_name: name,
                icon_emoji: icon,
            })
        },
        kind: if deleted {
            MessageKind::Deleted
        } else {
            MessageKind::from(kind.as_str())
        },
        webhook: if deleted {
            None
        } else {
            r.get::<_, Option<String>>(13)?.map(|id| WebhookAuthor {
                id,
                name: String::new(),
                icon_url: None,
            })
        },
    })
}

/// Fills `reply_users` and the webhook author of `msgs` (all in one
/// conversation). One statement for the reply users of any number of threads
/// and one per distinct webhook.
fn fill_reply_users(conn: &Connection, msgs: &mut [Message]) -> Result<()> {
    let mut hooks: std::collections::HashMap<String, WebhookAuthor> = Default::default();
    for m in msgs.iter_mut() {
        if let Some(w) = &mut m.webhook {
            if let Some(done) = hooks.get(&w.id) {
                *w = done.clone();
            } else {
                super::admin::fill_webhook(conn, w)?;
                hooks.insert(w.id.clone(), w.clone());
            }
        }
    }
    let threaded = || msgs.iter().filter(|m| m.reply_count > 0);
    let (Some(lo), Some(hi)) = (
        threaded().map(|m| m.ts).min(),
        threaded().map(|m| m.ts).max(),
    ) else {
        return Ok(());
    };
    let conv = msgs[0].conversation.clone();
    let mut by_root: std::collections::HashMap<u64, Vec<String>> = Default::default();
    let mut st = conn.prepare_cached(
        "SELECT thread_root, author FROM (
           SELECT thread_root, author,
                  ROW_NUMBER() OVER (PARTITION BY thread_root ORDER BY MAX(ts) DESC) AS rn
           FROM messages
           WHERE conversation = ?1 AND thread_root BETWEEN ?2 AND ?3 AND deleted = 0
                 AND author IS NOT NULL
           GROUP BY thread_root, author) ranked
         WHERE rn <= 5 ORDER BY thread_root, rn",
    )?;
    for row in st.query_map(params![conv, i(lo), i(hi)], |r| {
        Ok((u(r.get::<_, i64>(0)?), r.get::<_, String>(1)?))
    })? {
        let (root, author) = row?;
        by_root.entry(root).or_default().push(author);
    }
    for m in msgs.iter_mut().filter(|m| m.reply_count > 0) {
        if let Some(users) = by_root.remove(&m.ts) {
            m.reply_users = users;
        }
    }
    Ok(())
}

const REACTION_USERS_MAX: i64 = 20;

// `COLLATE BINARY`: emoji and ids of the same time compare by byte on both
// back ends.
const REACTION_COUNTS_SQL: &str = "SELECT ts, emoji, COUNT(*), MAX(user = ?4) FROM reactions
     WHERE conversation = ?1 AND ts BETWEEN ?2 AND ?3
     GROUP BY ts, emoji ORDER BY ts, MIN(created), emoji COLLATE BINARY";
const REACTION_USERS_SQL: &str = "SELECT ts, emoji, user FROM (
       SELECT ts, emoji, user,
              ROW_NUMBER() OVER (PARTITION BY ts, emoji
                                 ORDER BY created, user COLLATE BINARY) AS rn
       FROM reactions WHERE conversation = ?1 AND ts BETWEEN ?2 AND ?3) ranked
     WHERE rn <= ?4 ORDER BY ts, emoji, rn";

/// Fills `reactions` of the live messages of `msgs` (all in `conv`) as
/// `viewer` sees them: entries in order of first use, `users` the first 20,
/// `count` and `me` over everyone. Two statements for any number of messages.
pub(crate) fn fill_reactions(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    msgs: &mut [Message],
) -> Result<()> {
    let live = || msgs.iter().filter(|m| m.kind != MessageKind::Deleted);
    let (Some(lo), Some(hi)) = (live().map(|m| m.ts).min(), live().map(|m| m.ts).max()) else {
        return Ok(());
    };
    let mut by_ts: std::collections::HashMap<u64, Vec<Reaction>> = Default::default();
    {
        let mut st = conn.prepare_cached(REACTION_COUNTS_SQL)?;
        let rows = st.query_map(params![conv, i(lo), i(hi), viewer], |r| {
            Ok((
                u(r.get::<_, i64>(0)?),
                Reaction {
                    emoji: r.get(1)?,
                    users: vec![],
                    count: r.get(2)?,
                    me: r.get(3)?,
                },
            ))
        })?;
        for row in rows {
            let (ts, reaction) = row?;
            by_ts.entry(ts).or_default().push(reaction);
        }
    }
    if by_ts.is_empty() {
        return Ok(());
    }
    {
        let mut st = conn.prepare_cached(REACTION_USERS_SQL)?;
        let rows = st.query_map(params![conv, i(lo), i(hi), REACTION_USERS_MAX], |r| {
            Ok((
                u(r.get::<_, i64>(0)?),
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (ts, emoji, user) = row?;
            if let Some(entry) = by_ts
                .get_mut(&ts)
                .and_then(|v| v.iter_mut().find(|e| e.emoji == emoji))
            {
                entry.users.push(user);
            }
        }
    }
    for m in msgs.iter_mut() {
        if let Some(v) = by_ts.remove(&m.ts) {
            m.reactions = v;
        }
    }
    Ok(())
}

/// The message at `(conv, ts)` as stored now and as `viewer` sees it;
/// tombstones included.
pub(crate) fn load_message(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    ts: u64,
) -> Result<Option<Message>> {
    let m = conn
        .query_row(
            &format!("SELECT {MSG_COLS} FROM messages WHERE conversation = ?1 AND ts = ?2"),
            params![conv, i(ts)],
            |r| message_row(r, conv),
        )
        .optional()?;
    match m {
        Some(mut m) => {
            fill_reply_users(conn, std::slice::from_mut(&mut m))?;
            fill_reactions(conn, viewer, conv, std::slice::from_mut(&mut m))?;
            files::fill_files(conn, conv, std::slice::from_mut(&mut m))?;
            previews::fill_cards(conn, viewer, conv, std::slice::from_mut(&mut m))?;
            fill_metadata(conn, viewer, conv, std::slice::from_mut(&mut m))?;
            kept::fill_flags(conn, viewer, conv, std::slice::from_mut(&mut m))?;
            super::share::fill_forwarded(conn, viewer, conv, std::slice::from_mut(&mut m))?;
            super::polls::fill(conn, viewer, std::slice::from_mut(&mut m))?;
            Ok(Some(m))
        }
        None => Ok(None),
    }
}

/// The messages of `conv` at `tss` as `viewer` sees them (tombstones
/// included, `forwarded` left empty), found with a constant number of
/// statements.
pub(crate) fn load_messages(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    tss: &[u64],
) -> Result<Vec<Message>> {
    if tss.is_empty() {
        return Ok(vec![]);
    }
    let marks = vec!["?"; tss.len()].join(",");
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages WHERE conversation = ? AND ts IN ({marks}) ORDER BY ts"
    );
    let mut args: Vec<rusqlite::types::Value> = vec![conv.to_owned().into()];
    args.extend(tss.iter().map(|t| rusqlite::types::Value::Integer(i(*t))));
    let mut st = conn.prepare(&sql)?;
    let mut v: Vec<Message> = st
        .query_map(crate::db::params_from_iter(args), |r| message_row(r, conv))?
        .collect::<std::result::Result<_, _>>()?;
    fill_reply_users(conn, &mut v)?;
    fill_reactions(conn, viewer, conv, &mut v)?;
    files::fill_files(conn, conv, &mut v)?;
    previews::fill_cards(conn, viewer, conv, &mut v)?;
    fill_metadata(conn, viewer, conv, &mut v)?;
    kept::fill_flags(conn, viewer, conv, &mut v)?;
    super::polls::fill(conn, viewer, &mut v)?;
    Ok(v)
}

pub(crate) fn get_message(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
) -> Result<Message> {
    require_read(conn, ws, user, conv)?;
    load_message(conn, user, conv, ts)?
        .filter(|m| m.kind != MessageKind::Deleted || m.reply_count > 0)
        .ok_or_else(|| StoreError::NotFound("message".into()))
}

/// The thread a reply to `ts` belongs to: `ts` itself when it is a top-level
/// message, its root when it is a reply. A tombstone root still takes replies.
pub(crate) fn resolve_root(conn: &Connection, conv: &str, ts: u64) -> Result<u64> {
    let found: Option<Option<i64>> = conn
        .query_row(
            "SELECT thread_root FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .optional()?;
    match found {
        None => Err(StoreError::NotFound("thread root".into())),
        Some(None) => Ok(ts),
        Some(Some(root)) => Ok(u(root)),
    }
}

pub(crate) fn post_message(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    post: PostMessage,
    perms: &Perms,
) -> Result<Message> {
    post_message_ex(tx, ws, user, conv, post, perms, &PostExtras::default())
}

/// [`post_message`] with the optional `forwarded` and `draft_id` fields of
/// the request body.
pub(crate) fn post_message_ex(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    post: PostMessage,
    perms: &Perms,
    extras: &PostExtras,
) -> Result<Message> {
    post_message_via(tx, ws, user, conv, post, perms, extras, None)
}

/// [`post_message_ex`] where `invoker` is the person a command or a click
/// came from: `user` (an app) may post in the conversation without being a
/// member, because `invoker`'s presence there is the authority, and only as
/// long as `invoker` is still a member.
#[allow(clippy::too_many_arguments)]
pub(crate) fn post_message_via(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    post: PostMessage,
    perms: &Perms,
    extras: &PostExtras,
    invoker: Option<&str>,
) -> Result<Message> {
    let perms = &super::admin::refine_perms(tx.conn, ws, user, perms)?;
    let row = match invoker {
        None => require_member(tx.conn, ws, user, conv)?,
        Some(inv) => {
            require_member(tx.conn, ws, inv, conv)?;
            require_ws_member(tx.conn, ws, user)?;
            conv_row(tx.conn, ws, conv)?
        }
    };
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    if row.posting != "everyone" {
        let role = workspace_role(tx.conn, ws, user)?.unwrap_or_default();
        convs::require_can_post(
            tx.conn,
            &role,
            user,
            conv,
            &row.posting,
            // A reply broadcast to the channel is a channel post.
            post.thread_root.is_some() && !post.broadcast,
        )?;
    }
    let file_ids = files::validate_attach(tx, ws, user, &post.files)?;
    if post.broadcast && post.thread_root.is_none() {
        return Err(StoreError::InvalidRequest(
            "broadcast needs thread_root".into(),
        ));
    }
    if post
        .client_msg_id
        .as_ref()
        .is_some_and(|c| c.is_empty() || c.len() > 128)
    {
        return Err(StoreError::InvalidRequest(
            "client_msg_id must be 1 to 128 bytes".into(),
        ));
    }
    // A message of files only may have no text.
    let (in_content, in_text) = match (&post.content, &post.text) {
        (None, t)
            if (!file_ids.is_empty() || extras.forwarded.is_some())
                && t.as_deref().is_none_or(|t| t.trim().is_empty()) =>
        {
            (
                Some(Content {
                    blocks: vec![Block::Paragraph { inlines: vec![] }],
                }),
                None,
            )
        }
        _ => (post.content.clone(), post.text.clone()),
    };
    let (content, plain) = normalize(in_content, in_text, tx.limits)?;
    check_image_blocks(tx, ws, user, &content)?;
    super::automation::require_actions_right(tx.conn, user, &content)?;
    if let Some(m) = &extras.metadata {
        if !super::automation::is_bot(tx.conn, user)? {
            return Err(StoreError::Forbidden(
                "only apps may attach metadata to a message".into(),
            ));
        }
        super::app_blocks::check_metadata(m)?;
    }
    let ov = if extras.display_name.is_some() || extras.icon_emoji.is_some() {
        if !super::automation::is_bot(tx.conn, user)? {
            return Err(StoreError::Forbidden(
                "only bots and webhooks may set a name or an icon for a message".into(),
            ));
        }
        super::app_blocks::check_override(
            tx.conn,
            ws,
            Some(user),
            extras.display_name.as_deref(),
            extras.icon_emoji.as_deref(),
        )?
    } else {
        None
    };
    let idem = match &post.client_msg_id {
        Some(k) => {
            let key = format!("msg:{k}");
            let h = hash_of(
                &json!({ "c": conv, "t": post.thread_root, "b": post.broadcast, "content": content, "files": file_ids, "o": ov, "m": extras.metadata }),
            );
            if let Some(v) = idem_lookup(tx.conn, user, &key, &h)? {
                let ts = v["ts"].as_u64().unwrap_or(0);
                let c = v["conversation"].as_str().unwrap_or(conv).to_owned();
                return match load_message(tx.conn, user, &c, ts)? {
                    Some(m) if m.kind != MessageKind::Deleted => {
                        tx.replayed = true;
                        Ok(m)
                    }
                    _ => Err(StoreError::Gone("message".into())),
                };
            }
            Some((key, h))
        }
        None => None,
    };
    let root = match post.thread_root {
        Some(r) => Some(resolve_root(tx.conn, conv, r)?),
        None => None,
    };
    let forward_source = match &extras.forwarded {
        Some(f) => Some(super::share::resolve_source(tx.conn, ws, user, f)?),
        None => None,
    };
    let scan = mentions::scan(&content);
    let mut recipients =
        mentions::resolve(tx.conn, ws, &row, user, &scan, perms, Default::default())?;
    super::notify::add_keywords(tx.conn, ws, &row, user, &plain, &mut recipients)?;
    let ts = tx.now.max(row.last_ts + 1);
    let top = root.is_none() || post.broadcast;
    let prior_latest = if top {
        latest_ts(tx.conn, conv)?.unwrap_or(0)
    } else {
        0
    };
    let thread_before = match root {
        Some(r) => Some(threads::state(tx.conn, conv, r)?),
        None => None,
    };
    tx.conn.execute(
        "INSERT INTO messages (conversation, ts, uuid, author, kind, content_json, text, thread_root, broadcast, client_msg_id, override_name, override_icon)
         VALUES (?1, ?2, ?3, ?4, 'user', ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            conv, i(ts), new_id(prefix::MESSAGE), user, serde_json::to_string(&content)?, plain,
            root.map(i), post.broadcast, post.client_msg_id,
            ov.as_ref().and_then(|o| o.0.clone()), ov.as_ref().and_then(|o| o.1.clone())
        ],
    )?;
    tx.conn.execute(
        "UPDATE conversations SET last_ts = ?1 WHERE id = ?2",
        params![i(ts), conv],
    )?;
    if let Some(root) = root {
        tx.conn.execute(
            "UPDATE messages SET reply_count = reply_count + 1, latest_reply = ?3 WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(root), i(ts)],
        )?;
    }
    if let Some(m) = &extras.metadata {
        tx.conn.execute(
            "UPDATE messages SET metadata = ?3 WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts), serde_json::to_string(m)?],
        )?;
    }
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_posted",
        json!({ "conversation": conv, "ts": ts }),
    )?;
    if let Some(root) = root {
        tx.emit(
            ws,
            Some(conv),
            Audience::Conversation,
            "thread_updated",
            json!({ "conversation": conv, "root_ts": root }),
        )?;
    }
    if top {
        // The author's own post is never unread to them if they were caught up.
        let moved = tx.conn.execute(
            "UPDATE conversation_members SET last_read = ?3 WHERE conversation = ?1 AND user = ?2 AND last_read >= ?4",
            params![conv, user, i(ts), i(prior_latest)],
        )?;
        if moved > 0 {
            tx.emit(
                ws,
                Some(conv),
                Audience::User(user.to_owned()),
                "read_marker",
                json!({ "conversation": conv, "user": user }),
            )?;
        }
    }
    files::attach(tx, conv, ts, &file_ids)?;
    super::analytics::on_post(tx, ws, user, conv, &row.kind)?;
    if let Some(src) = &forward_source {
        super::share::attach(tx, conv, ts, src)?;
    }
    mentions::record(tx, ws, conv, ts, &recipients.all, &[])?;
    super::notify::on_post(tx, ws, &row, user, ts, &recipients.all)?;
    let notified = super::activity::on_post(tx, ws, &row, user, ts, root, &scan, &recipients)?;
    super::push::on_post(tx, ws, conv, user, ts, &notified)?;
    if let Some(d) = &extras.draft_id {
        let roots: Vec<u64> = post.thread_root.into_iter().chain(root).collect();
        super::drafts::on_post(tx, ws, user, conv, &roots, d)?;
    }
    if let (Some(root), Some(before)) = (root, thread_before) {
        threads::on_reply(
            tx,
            ws,
            conv,
            (root, ts),
            user,
            &before,
            &recipients.explicit,
        )?;
    }
    if let Some((key, h)) = idem {
        idem_store(
            tx,
            user,
            &key,
            &h,
            &json!({ "conversation": conv, "ts": ts }),
        )?;
    }
    convs::reopen_closed(tx, ws, conv, &row.kind)?;
    Ok(load_message(tx.conn, user, conv, ts)?.expect("just inserted"))
}

/// P§8.7: an `image` block must name one of the author's uploaded files
/// (found by the conformance suite, P8.7-reject-foreign-image).
fn check_image_blocks(tx: &Tx, ws: &str, owner: &str, content: &Content) -> Result<()> {
    fn walk(blocks: &[Block], out: &mut Vec<String>) {
        for b in blocks {
            match b {
                Block::Image { file, .. } => out.push(file.clone()),
                Block::Quote { blocks } => walk(blocks, out),
                _ => {}
            }
        }
    }
    let mut ids = vec![];
    walk(&content.blocks, &mut ids);
    for id in ids {
        let ok = files::find(tx.conn, &id)?.is_some_and(|r| {
            r.workspace.as_deref() == Some(ws)
                && r.uploader.as_deref() == Some(owner)
                && !r.deleted
                && matches!(r.state.as_str(), "uploaded" | "attached")
        });
        if !ok {
            return Err(StoreError::InvalidRequest(
                "an image block must name one of your uploaded files".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn edit_message(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    edit: EditMessage,
    perms: &Perms,
) -> Result<Message> {
    let perms = &super::admin::refine_perms(tx.conn, ws, user, perms)?;
    let row = require_member(tx.conn, ws, user, conv)?;
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    let (author, kind, deleted, root): (Option<String>, String, bool, Option<i64>) = tx
        .conn
        .query_row(
            "SELECT author, kind, deleted, thread_root FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("message".into()))?;
    if deleted {
        return Err(StoreError::NotFound("message".into()));
    }
    if kind != "user" {
        return Err(StoreError::Forbidden(
            "only user messages can be edited".into(),
        ));
    }
    if author.as_deref() != Some(user) && !perms.can_edit_any {
        return Err(StoreError::Forbidden(
            "only the author can edit this message".into(),
        ));
    }
    if !perms.can_edit_any && !perms.edit_own {
        return Err(StoreError::PolicyForbidden {
            policy: "edit_own",
            message: "Editing your own messages is turned off.".into(),
        });
    }
    if !perms.can_edit_any
        && let Some(w) = perms.edit_window_us
        && tx.now > ts.saturating_add(w)
    {
        return Err(StoreError::Forbidden("the edit window has passed".into()));
    }
    let (content, plain) = normalize(edit.content, edit.text, tx.limits)?;
    check_image_blocks(tx, ws, author.as_deref().unwrap_or(user), &content)?;
    super::automation::require_actions_right(tx.conn, user, &content)?;
    let scan = mentions::scan(&content);
    let existing = mentions::stored(tx.conn, conv, ts)?;
    let old: Option<String> = tx.conn.query_row(
        "SELECT content_json FROM messages WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts)],
        |r| r.get(0),
    )?;
    let old_content: Option<Content> = old.and_then(|j| serde_json::from_str::<Content>(&j).ok());
    let had_here = old_content.as_ref().is_some_and(|c| mentions::scan(c).here);
    let mut recipients = mentions::resolve(
        tx.conn,
        ws,
        &row,
        author.as_deref().unwrap_or_default(),
        &scan,
        perms,
        mentions::Prior {
            recipients: &existing,
            had_here,
        },
    )?;
    super::notify::add_keywords(
        tx.conn,
        ws,
        &row,
        author.as_deref().unwrap_or_default(),
        &plain,
        &mut recipients,
    )?;
    tx.conn.execute(
        "UPDATE messages SET content_json = ?3, text = ?4, edited = ?5 WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts), serde_json::to_string(&content)?, plain, i(tx.now)],
    )?;
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_updated",
        json!({ "conversation": conv, "ts": ts }),
    )?;
    // A file or link the edit added reaches the apps that listen for them.
    super::app_events::from_edit(
        tx,
        ws,
        conv,
        ts,
        author.as_deref(),
        root.map(u),
        old_content.as_ref(),
        &content,
    )?;
    let added = mentions::record(tx, ws, conv, ts, &recipients.all, &existing)?;
    if let Some(root) = root {
        let root = u(root);
        let explicit: std::collections::BTreeSet<String> = recipients
            .explicit
            .iter()
            .filter(|m| added.contains(*m))
            .cloned()
            .collect();
        if !explicit.is_empty() {
            threads::on_mention(tx, ws, conv, root, ts.saturating_sub(1), &explicit)?;
        }
    }
    Ok(load_message(tx.conn, user, conv, ts)?.expect("exists"))
}

pub(crate) fn purge_side_rows(conn: &Connection, conv: &str, ts: u64) -> Result<()> {
    for t in [
        "message_mentions",
        "reactions",
        "message_files",
        "pins",
        "link_cards",
    ] {
        conn.execute(
            &format!("DELETE FROM {t} WHERE conversation = ?1 AND ts = ?2"),
            params![conv, i(ts)],
        )?;
    }
    Ok(())
}

pub(crate) fn delete_message(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
    perms: &Perms,
) -> Result<()> {
    let perms = &super::admin::refine_perms(tx.conn, ws, user, perms)?;
    let row = require_member(tx.conn, ws, user, conv)?;
    if row.archived && !perms.can_delete_any {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    let (author, root, replies, deleted): (Option<String>, Option<i64>, u32, bool) = tx
        .conn
        .query_row(
            "SELECT author, thread_root, reply_count, deleted FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("message".into()))?;
    if deleted {
        return Err(StoreError::NotFound("message".into()));
    }
    let own = author.as_deref() == Some(user);
    if !(own && perms.delete_own) && !perms.can_delete_any {
        return Err(if own {
            StoreError::PolicyForbidden {
                policy: "delete_own",
                message: "Deleting your own messages is turned off.".into(),
            }
        } else {
            StoreError::Forbidden("not allowed to delete this message".into())
        });
    }
    let mentioned = mentions::stored(tx.conn, conv, ts)?;
    files::on_message_deleting(tx, ws, conv, ts)?;
    super::polls::on_message_deleting(tx.conn, conv, ts)?;
    kept::on_message_deleting(tx, ws, conv, ts, true)?;
    purge_side_rows(tx.conn, conv, ts)?;
    if replies > 0 {
        tx.conn.execute(
            "UPDATE messages SET deleted = 1, content_json = NULL, text = '' WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
        )?;
    } else {
        tx.conn.execute(
            "DELETE FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
        )?;
        if root.is_none() {
            tx.conn.execute(
                "DELETE FROM thread_followers WHERE conversation = ?1 AND root_ts = ?2",
                params![conv, i(ts)],
            )?;
        }
    }
    tx.emit(
        ws,
        Some(conv),
        Audience::Conversation,
        "message_deleted",
        json!({ "conversation": conv, "ts": ts }),
    )?;
    mentions::recount_all(tx, ws, conv, ts, &mentioned)?;
    if let Some(root) = root {
        tx.conn.execute(
            "UPDATE messages SET reply_count = MAX(reply_count - 1, 0),
               latest_reply = (SELECT MAX(ts) FROM messages WHERE conversation = ?1 AND thread_root = ?2 AND deleted = 0)
             WHERE conversation = ?1 AND ts = ?2",
            params![conv, root],
        )?;
        let (rdel, rcount): (bool, u32) = tx.conn.query_row(
            "SELECT deleted, reply_count FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, root],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if rdel && rcount == 0 {
            let followers = threads::followers(tx.conn, conv, u(root))?;
            tx.conn.execute(
                "DELETE FROM messages WHERE conversation = ?1 AND ts = ?2",
                params![conv, root],
            )?;
            tx.conn.execute(
                "DELETE FROM thread_followers WHERE conversation = ?1 AND root_ts = ?2",
                params![conv, root],
            )?;
            threads::emit_inbox_changed(tx, ws, conv, &followers)?;
        } else {
            tx.emit(
                ws,
                Some(conv),
                Audience::Conversation,
                "thread_updated",
                json!({ "conversation": conv, "root_ts": u(root) }),
            )?;
            let followers = threads::followers(tx.conn, conv, u(root))?;
            threads::emit_inbox_changed(tx, ws, conv, &followers)?;
        }
    }
    Ok(())
}

const TOP_LEVEL: &str =
    "(thread_root IS NULL OR broadcast = 1) AND (deleted = 0 OR reply_count > 0)";

fn page_limit(limits: &StoreLimits, asked: Option<u32>) -> usize {
    asked
        .unwrap_or(limits.history_default)
        .clamp(1, limits.history_max) as usize
}

fn query_messages(
    conn: &Connection,
    viewer: &str,
    conv: &str,
    cond: &str,
    order: &str,
    bound: i64,
    limit: usize,
) -> Result<Vec<Message>> {
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages WHERE conversation = ?1 AND {TOP_LEVEL} AND {cond} ORDER BY ts {order} LIMIT ?3"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map(params![conv, bound, limit as i64], |r| message_row(r, conv))?;
    let mut v: Vec<Message> = rows.collect::<std::result::Result<_, _>>()?;
    fill_reply_users(conn, &mut v)?;
    fill_reactions(conn, viewer, conv, &mut v)?;
    files::fill_files(conn, conv, &mut v)?;
    previews::fill_cards(conn, viewer, conv, &mut v)?;
    fill_metadata(conn, viewer, conv, &mut v)?;
    kept::fill_flags(conn, viewer, conv, &mut v)?;
    super::share::fill_forwarded(conn, viewer, conv, &mut v)?;
    Ok(v)
}

pub(crate) fn history(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    q: &HistoryQuery,
    limits: &StoreLimits,
) -> Result<HistoryPage> {
    require_read(conn, ws, user, conv)?;
    let limit = page_limit(limits, q.limit);
    let before = q.before.map(i).unwrap_or(i64::MAX);
    let after = q.after.map(i).unwrap_or(-1);
    let sql = format!(
        "SELECT {MSG_COLS} FROM messages WHERE conversation = ?1 AND {TOP_LEVEL} AND ts < ?2 AND ts > ?3
         ORDER BY ts DESC LIMIT ?4"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map(params![conv, before, after, (limit + 1) as i64], |r| {
        message_row(r, conv)
    })?;
    let mut messages: Vec<Message> = rows.collect::<std::result::Result<_, _>>()?;
    let has_more = messages.len() > limit;
    messages.truncate(limit);
    fill_reply_users(conn, &mut messages)?;
    fill_reactions(conn, user, conv, &mut messages)?;
    files::fill_files(conn, conv, &mut messages)?;
    previews::fill_cards(conn, user, conv, &mut messages)?;
    fill_metadata(conn, user, conv, &mut messages)?;
    kept::fill_flags(conn, user, conv, &mut messages)?;
    super::share::fill_forwarded(conn, user, conv, &mut messages)?;
    Ok(HistoryPage { messages, has_more })
}

pub(crate) fn history_around(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    around: u64,
    limit: Option<u32>,
    limits: &StoreLimits,
) -> Result<AroundPage> {
    require_read(conn, ws, user, conv)?;
    let limit = page_limit(limits, limit);
    let center = query_messages(conn, user, conv, "ts = ?2", "ASC", i(around), 1)?;
    let slots = limit - center.len();
    let older = query_messages(conn, user, conv, "ts < ?2", "DESC", i(around), limit + 1)?;
    let newer = query_messages(conn, user, conv, "ts > ?2", "ASC", i(around), limit + 1)?;
    let (a, b) = (older.len().min(limit), newer.len().min(limit));
    let take_before = a.min((slots / 2).max(slots.saturating_sub(b)));
    let take_after = b.min(slots - take_before);
    let mut messages: Vec<Message> = newer.iter().take(take_after).cloned().collect();
    messages.reverse();
    messages.extend(center);
    messages.extend(older.iter().take(take_before).cloned());
    Ok(AroundPage {
        messages,
        has_more_before: older.len() > take_before,
        has_more_after: newer.len() > take_after,
    })
}

/// Replies of the thread rooted at `root`, oldest first (`after` exclusive);
/// the root comes first when `after` is absent.
pub(crate) fn thread_replies(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    root: u64,
    q: &ThreadQuery,
    limits: &StoreLimits,
) -> Result<HistoryPage> {
    require_read(conn, ws, user, conv)?;
    let root_msg = load_message(conn, user, conv, root)?
        .filter(|m| {
            m.thread_root.is_none() && (m.kind != MessageKind::Deleted || m.reply_count > 0)
        })
        .ok_or_else(|| StoreError::NotFound("thread".into()))?;
    let limit = page_limit(limits, q.limit);
    let after = q.after.map(i).unwrap_or(-1);
    let mut st = conn.prepare_cached(&format!(
        "SELECT {MSG_COLS} FROM messages WHERE conversation = ?1 AND thread_root = ?2 AND deleted = 0
         AND ts > ?3 ORDER BY ts ASC LIMIT ?4"
    ))?;
    let rows = st.query_map(params![conv, i(root), after, (limit + 1) as i64], |r| {
        message_row(r, conv)
    })?;
    let mut messages: Vec<Message> = rows.collect::<std::result::Result<_, _>>()?;
    let has_more = messages.len() > limit;
    messages.truncate(limit);
    fill_reply_users(conn, &mut messages)?;
    fill_reactions(conn, user, conv, &mut messages)?;
    files::fill_files(conn, conv, &mut messages)?;
    previews::fill_cards(conn, user, conv, &mut messages)?;
    fill_metadata(conn, user, conv, &mut messages)?;
    kept::fill_flags(conn, user, conv, &mut messages)?;
    super::share::fill_forwarded(conn, user, conv, &mut messages)?;
    if q.after.is_none() {
        messages.insert(0, root_msg);
    }
    Ok(HistoryPage { messages, has_more })
}

// ---------------------------------------------------------------- read state

pub(crate) fn read_state(conn: &Connection, ws: &str, user: &str, conv: &str) -> Result<ReadState> {
    require_member(conn, ws, user, conv)?;
    let (lr, mentions): (i64, u32) = conn.query_row(
        "SELECT last_read, mentions FROM conversation_members WHERE conversation = ?1 AND user = ?2",
        [conv, user],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let latest = latest_ts(conn, conv)?.unwrap_or(0);
    Ok(ReadState {
        conversation: conv.to_owned(),
        ts: u(lr),
        unread: latest > u(lr),
        mentions,
    })
}

pub(crate) fn set_read_marker(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    ts: u64,
) -> Result<ReadState> {
    let row = require_member(tx.conn, ws, user, conv)?;
    // A marker cannot point past the newest message the conversation has had,
    // or it would silently mark messages not yet posted as read.
    let ts = ts.min(row.last_ts);
    tx.conn.execute(
        "UPDATE conversation_members SET last_read = ?3 WHERE conversation = ?1 AND user = ?2",
        params![conv, user, i(ts)],
    )?;
    mentions::recount(tx.conn, conv, user)?;
    tx.emit(
        ws,
        Some(conv),
        Audience::User(user.to_owned()),
        "read_marker",
        json!({ "conversation": conv, "user": user }),
    )?;
    read_state(tx.conn, ws, user, conv)
}

pub(crate) fn counts(conn: &Connection, ws: &str, user: &str) -> Result<Vec<CountsEntry>> {
    Ok(member_conversations(conn, ws, user)?
        .into_iter()
        .map(|c| CountsEntry {
            conversation: c.id,
            latest: c.latest,
            last_read: c.last_read,
            unread: c.unread,
            mentions: c.mentions,
        })
        .collect())
}

// ---------------------------------------------------------------- prefs and general channel

/// The user's own notification settings for a conversation, as `prefs_changed` carries them.
pub(crate) fn prefs_of(
    conn: &Connection,
    user: &str,
    conv: &str,
) -> Result<Option<ConversationPrefs>> {
    Ok(conn
        .query_row(
            "SELECT is_muted, is_open, notify_level, push_level, ignore_broadcasts
             FROM conversation_members WHERE conversation = ?1 AND user = ?2",
            [conv, user],
            |r| {
                Ok(ConversationPrefs {
                    is_muted: Some(r.get(0)?),
                    is_open: Some(r.get(1)?),
                    notify_level: Some(NotifyLevel::from(r.get::<_, String>(2)?.as_str())),
                    push_level: Some(NotifyLevel::from(r.get::<_, String>(3)?.as_str())),
                    ignore_channel_mentions: Some(r.get::<_, i64>(4)? != 0),
                })
            },
        )
        .optional()?)
}

pub(crate) fn set_prefs(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conv: &str,
    prefs: ConversationPrefs,
) -> Result<Conversation> {
    let row = require_member(tx.conn, ws, user, conv)?;
    let level = match &prefs.notify_level {
        Some(NotifyLevel::Other(_)) => {
            return Err(StoreError::InvalidRequest(
                "notify_level must be default, all, mentions or none".into(),
            ));
        }
        Some(l) => Some(l.as_str().to_owned()),
        None => None,
    };
    let push = match &prefs.push_level {
        Some(NotifyLevel::Other(_)) => {
            return Err(StoreError::InvalidRequest(
                "push_level must be default, all, mentions or none".into(),
            ));
        }
        Some(l) => Some(l.as_str().to_owned()),
        None => None,
    };
    if prefs.is_muted.is_some()
        || prefs.is_open.is_some()
        || level.is_some()
        || push.is_some()
        || prefs.ignore_channel_mentions.is_some()
    {
        let ignore = prefs.ignore_channel_mentions.map(i64::from);
        let changed = tx.conn.execute(
            "UPDATE conversation_members SET
               is_muted = COALESCE(?3, is_muted), is_open = COALESCE(?4, is_open),
               notify_level = COALESCE(?5, notify_level),
               push_level = COALESCE(?6, push_level),
               ignore_broadcasts = COALESCE(?7, ignore_broadcasts)
             WHERE conversation = ?1 AND user = ?2
               AND (is_muted IS NOT COALESCE(?3, is_muted) OR is_open IS NOT COALESCE(?4, is_open)
                    OR notify_level IS NOT COALESCE(?5, notify_level)
                    OR push_level IS NOT COALESCE(?6, push_level)
                    OR ignore_broadcasts IS NOT COALESCE(?7, ignore_broadcasts))",
            params![
                conv,
                user,
                prefs.is_muted,
                prefs.is_open,
                level,
                push,
                ignore
            ],
        )?;
        if changed > 0 {
            tx.emit(
                ws,
                Some(conv),
                Audience::User(user.to_owned()),
                "prefs_changed",
                json!({ "conversation": conv, "user": user }),
            )?;
        }
    }
    conversation_for(tx.conn, user, &row)
}

/// Makes `conv` (a public channel) the workspace's general channel.
pub(crate) fn set_general(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    let row = conv_row(tx.conn, ws, conv)?;
    if row.kind != "channel" {
        return Err(StoreError::InvalidRequest(
            "the general channel must be a public channel".into(),
        ));
    }
    let old: Vec<String> = {
        let mut st = tx.conn.prepare(
            "SELECT id FROM conversations WHERE workspace = ?1 AND is_general = 1 AND id <> ?2",
        )?;
        st.query_map([ws, conv], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    tx.conn.execute(
        "UPDATE conversations SET is_general = 0 WHERE workspace = ?1 AND is_general = 1 AND id <> ?2",
        [ws, conv],
    )?;
    if !row.is_general {
        tx.conn.execute(
            "UPDATE conversations SET is_general = 1, is_default = 1 WHERE id = ?1",
            [conv],
        )?;
    }
    for id in old
        .iter()
        .map(String::as_str)
        .chain((!row.is_general).then_some(conv))
    {
        tx.emit(
            ws,
            Some(id),
            Audience::Workspace,
            "conversation_updated",
            json!({ "conversation": id }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------- bootstrap and log

pub(crate) fn head_seq(conn: &Connection, ws: &str) -> Result<u64> {
    conn.query_row("SELECT head_seq FROM workspaces WHERE id = ?1", [ws], |r| {
        r.get::<_, i64>(0)
    })
    .optional()?
    .map(u)
    .ok_or_else(|| StoreError::NotFound("workspace".into()))
}

pub(crate) fn bootstrap(conn: &Connection, ws: &str, user: &str) -> Result<Bootstrap> {
    require_ws_member(conn, ws, user)?;
    Ok(Bootstrap {
        self_id: user.to_owned(),
        workspace: workspace_info(conn, ws)?,
        conversations: list_conversations(conn, ws, user)?,
        members: list_members_for(conn, ws, Some(user))?,
        groups: list_groups(conn, ws)?,
        capabilities: vec![],
        policies: Policies::default(),
        prefs: Prefs::default(),
        epoch: org(conn)?.epoch,
        seq: head_seq(conn, ws)?,
    })
}

fn event_row(ws: &str, r: &Row) -> rusqlite::Result<EventRow> {
    let payload: String = r.get(4)?;
    Ok(EventRow {
        workspace: ws.to_owned(),
        seq: u(r.get(0)?),
        conversation: r.get(1)?,
        audience: Audience::from_db(&r.get::<_, String>(2)?),
        kind: r.get(3)?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        created: u(r.get(5)?),
    })
}

pub(crate) fn events_raw(
    conn: &Connection,
    ws: &str,
    after: u64,
    limit: usize,
) -> Result<Vec<EventRow>> {
    let mut st = conn.prepare_cached(
        "SELECT seq, conversation, audience, type, payload_json, created FROM events
         WHERE workspace = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
    )?;
    let rows = st.query_map(params![ws, i(after), limit as i64], |r| event_row(ws, r))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn events_after(
    conn: &Connection,
    ws: &str,
    user: &str,
    after: u64,
    limit: usize,
) -> Result<EventPage> {
    require_ws_member(conn, ws, user)?;
    let head = head_seq(conn, ws)?;
    let mut st = conn.prepare_cached(
        "SELECT e.seq, e.conversation, e.audience, e.type, e.payload_json, e.created FROM events e
         WHERE e.workspace = ?1 AND e.seq > ?2 AND (
           e.audience = 'w'
           OR e.audience = 'u:' || ?3
           OR (e.audience = 'c' AND EXISTS (
                 SELECT 1 FROM conversation_members m WHERE m.conversation = e.conversation AND m.user = ?3)))
         ORDER BY e.seq LIMIT ?4",
    )?;
    let rows = st.query_map(params![ws, i(after), user, (limit + 1) as i64], |r| {
        event_row(ws, r)
    })?;
    let mut events: Vec<EventRow> = rows.collect::<std::result::Result<_, _>>()?;
    let has_more = events.len() > limit;
    events.truncate(limit);
    let last_seq = if has_more {
        events.last().map(|e| e.seq).unwrap_or(after)
    } else {
        head.max(after)
    };
    Ok(EventPage {
        events,
        last_seq,
        has_more,
    })
}

pub(crate) fn oldest_retained(conn: &Connection, ws: &str) -> Result<u64> {
    let head = head_seq(conn, ws)?;
    let min: Option<i64> = conn.query_row(
        "SELECT MIN(seq) FROM events WHERE workspace = ?1",
        [ws],
        |r| r.get(0),
    )?;
    Ok(min.map(u).unwrap_or(head + 1))
}

pub(crate) fn resume_decision(
    conn: &Connection,
    ws: &str,
    after: u64,
    epoch: Option<&str>,
) -> Result<Resume> {
    let head = head_seq(conn, ws)?;
    if let Some(e) = epoch
        && e != org(conn)?.epoch
    {
        return Ok(Resume::Reset("epoch_changed".into()));
    }
    if after > head {
        return Ok(Resume::Reset("epoch_changed".into()));
    }
    if after + 1 < oldest_retained(conn, ws)? {
        return Ok(Resume::Reset("log_trimmed".into()));
    }
    Ok(Resume::Ok)
}

pub(crate) fn trim_events(tx: &mut Tx, ws: &str, policy: &TrimPolicy) -> Result<TrimStats> {
    let head = head_seq(tx.conn, ws)?;
    let mut cutoff: u64 = 0;
    if let Some(n) = policy.max_events {
        cutoff = cutoff.max(head.saturating_sub(n));
    }
    if let Some(age) = policy.max_age_us {
        let limit = tx.now.saturating_sub(age);
        let m: Option<i64> = tx.conn.query_row(
            "SELECT MAX(seq) FROM events WHERE workspace = ?1 AND created < ?2",
            params![ws, i(limit)],
            |r| r.get(0),
        )?;
        cutoff = cutoff.max(m.map(u).unwrap_or(0));
    }
    let removed = tx.conn.execute(
        "DELETE FROM events WHERE workspace = ?1 AND seq <= ?2",
        params![ws, i(cutoff)],
    )?;
    Ok(TrimStats {
        removed: removed as u64,
    })
}

#[cfg(test)]
mod reaction_plan_tests {
    use super::{REACTION_COUNTS_SQL, REACTION_USERS_SQL};
    use crate::db::dialect::translate;
    use crate::reactions::{ENTRY_USERS_SQL, REACTORS_SQL};
    use crate::{OpenOptions, PostgresConfig, SqlStorage};

    /// Each query with its arguments, as literals both back ends take.
    const SQL: [(&str, &str); 4] = [
        (REACTION_COUNTS_SQL, "'c', 0, 1, 'u'"),
        (REACTION_USERS_SQL, "'c', 0, 1, 20"),
        (ENTRY_USERS_SQL, "'c', 0, 'e'"),
        (REACTORS_SQL, "'c', 0, 'e', 0, 'u', 20"),
    ];

    #[test]
    fn sqlite_reads_reactions_through_the_primary_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("org.db");
        drop(SqlStorage::open(&path, OpenOptions::default()).unwrap());
        let db = rusqlite::Connection::open(&path).unwrap();
        for (sql, _) in SQL {
            let mut st = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            // The plan does not depend on the values; unbound ones are NULL.
            let plan = st
                .raw_query()
                .mapped(|r| r.get::<_, String>(3))
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .join("\n");
            assert!(plan.contains("SEARCH reactions USING"), "{plan}");
            assert!(!plan.contains("SCAN reactions"), "{plan}");
        }
    }

    /// With sequential scans off the planner still takes one when no index
    /// serves the query.
    #[test]
    fn postgres_reads_reactions_through_the_primary_key() {
        let Some(temp) = test_support::pg::TempDb::create() else {
            return;
        };
        let url = std::env::var("PARLA_TEST_POSTGRES_URL").unwrap();
        let cfg = PostgresConfig::new(&url, 8, false)
            .unwrap()
            .with_database(&temp.name)
            .unwrap();
        drop(SqlStorage::open_pg(&cfg, OpenOptions::default()).unwrap());
        let mut c = cfg.connect().unwrap();
        c.batch_execute("SET enable_seqscan = off").unwrap();
        for (n, (sql, args)) in SQL.into_iter().enumerate() {
            let sql = translate(sql).unwrap();
            c.batch_execute(&format!("PREPARE q{n} AS {sql}")).unwrap();
            let plan = c
                .simple_query(&format!("EXPLAIN EXECUTE q{n}({args})"))
                .unwrap()
                .iter()
                .filter_map(|m| match m {
                    postgres::SimpleQueryMessage::Row(r) => r.get(0).map(str::to_owned),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(plan.contains("reactions_pkey"), "{plan}");
            assert!(!plan.contains("Seq Scan"), "{plan}");
        }
    }
}
