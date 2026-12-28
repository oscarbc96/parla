//! People: directory, profiles, custom fields, status with expiry,
//! presence setting, do not disturb, user groups, workspace profile settings
//! and deactivation. Every change is one write transaction with its events.
//!
//! Directory data belongs to the organisation: a change to a user is written
//! to the event log of every workspace the user is in (P section 7.1).

use std::collections::BTreeMap;

use crate::db::{Connection, OptionalExtension, params};
use protocol::{
    CreateUserGroup, Dnd, DndSchedule, Id, Member, MemberProfile, PatchProfile, PatchUserGroup,
    ProfileField, PutDnd, Status, UserGroup, WorkspaceSettings,
};
use serde_json::{Value, json};

use super::clock::new_id;
use super::convs::is_admin;
use super::cursor;
use super::dnd::{compute_dnd, valid_tz, validate_schedule};
use super::error::{Result, StoreError, is_unique_violation};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// A status the expiry timer cleared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpiredStatus {
    pub user: Id,
}

fn bad(msg: &str) -> StoreError {
    StoreError::InvalidRequest(msg.to_owned())
}

pub(crate) fn user_workspaces(conn: &Connection, user: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT workspace FROM memberships WHERE user = ?1 ORDER BY joined, workspace",
    )?;
    Ok(st
        .query_map([user], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Tells every workspace the user is in that their member object changed.
pub(crate) fn member_changed(tx: &mut Tx, user: &str) -> Result<()> {
    for ws in user_workspaces(tx.conn, user)? {
        member_changed_in(tx, &ws, user)?;
    }
    Ok(())
}

/// Tells one workspace that the user's member object changed.
pub(crate) fn member_changed_in(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    super::app_events::emit(
        tx,
        ws,
        None,
        "user_profile_changed",
        json!({ "user": user }),
    )?;
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "member_updated",
        json!({ "user": user }),
    )?;
    Ok(())
}

// ---------------------------------------------------------------- directory

fn member_select() -> String {
    format!(
        "SELECT {} FROM memberships m JOIN users u ON u.id = m.user {}",
        ops::MEMBER_COLS,
        ops::STATUS_JOIN
    )
}

fn is_guest(conn: &Connection, ws: &str, user: &str) -> Result<bool> {
    Ok(ops::workspace_role(conn, ws, user)?.as_deref() == Some("guest"))
}

pub(crate) fn lookup_members(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    ids: &[String],
) -> Result<Vec<Member>> {
    ops::require_ws_member(conn, ws, viewer)?;
    if ids.len() > 100 {
        return Err(bad("at most 100 ids"));
    }
    let json = serde_json::to_string(ids)?;
    let guest = is_guest(conn, ws, viewer)?;
    let mut st = conn.prepare_cached(&format!(
        "{} WHERE m.workspace = ?1 AND m.user IN (SELECT value FROM json_each(?2)) {}
         ORDER BY m.joined, u.id",
        member_select(),
        ops::directory_scope(3, 4)
    ))?;
    let rows = st.query_map(params![ws, json, viewer, guest], ops::member_row)?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// How a caller may use email addresses to find members.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum EmailAccess {
    /// Never (a token without `users_email_read`).
    #[default]
    Never,
    /// By the workspace's visibility rule (a person's own session).
    ByRule,
    /// Always (a token with `users_email_read`).
    Granted,
}

/// What a directory search asks for beyond the page: a user group and a role.
#[derive(Default, Clone, Copy)]
pub struct PeopleFilter<'a> {
    pub group: Option<&'a str>,
    pub role: Option<&'a str>,
    /// Whether the query may match email addresses.
    pub email: EmailAccess,
}

/// Whether `viewer` may use email addresses to find members, by `access`.
fn email_usable(conn: &Connection, ws: &str, viewer: &str, access: EmailAccess) -> Result<bool> {
    Ok(match access {
        EmailAccess::Never => false,
        EmailAccess::Granted => true,
        EmailAccess::ByRule => {
            super::convs::is_admin(&ops::workspace_role(conn, ws, viewer)?.unwrap_or_default())
                || !super::admin::settings_value(conn, ws)?["hide_member_email"]
                    .as_bool()
                    .unwrap_or(false)
        }
    })
}

/// The member with exactly this email address, if `viewer` may find people by
/// email. The lookup runs the same way whatever the access, so the answer
/// does not tell whether the address exists.
pub(crate) fn find_by_email(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    email: &str,
    access: EmailAccess,
) -> Result<Vec<Member>> {
    ops::require_ws_member(conn, ws, viewer)?;
    let allowed = email_usable(conn, ws, viewer, access)?;
    let guest = is_guest(conn, ws, viewer)?;
    let mut st = conn.prepare_cached(&format!(
        "{} WHERE m.workspace = ?1 AND u.deactivated = 0 AND lower(COALESCE(u.email, '')) = ?2 {}
         ORDER BY u.id",
        member_select(),
        ops::directory_scope(3, 4)
    ))?;
    let rows: Vec<Member> = st
        .query_map(
            params![ws, email.trim().to_lowercase(), viewer, guest],
            ops::member_row,
        )?
        .collect::<std::result::Result<_, _>>()?;
    Ok(if allowed && !email.trim().is_empty() {
        rows
    } else {
        vec![]
    })
}

/// The values of `user`'s custom fields in workspace `ws`: only the fields the
/// workspace defines, as typed.
pub(crate) fn field_values(
    conn: &Connection,
    ws: &str,
    user: &str,
) -> Result<BTreeMap<String, Value>> {
    let defined: Vec<String> = defined_fields(conn, ws)?
        .into_iter()
        .map(|f| f.id)
        .collect();
    let mut st = conn.prepare_cached(
        "SELECT field, value FROM user_field_values WHERE workspace = ?1 AND user = ?2",
    )?;
    let rows = st.query_map([ws, user], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (k, v) = row?;
        if defined.contains(&k) {
            out.insert(k, Value::String(v));
        }
    }
    Ok(out)
}

/// Sets (or, with `None`, removes) one value of `user` in workspace `ws`. The
/// searchable text is the value lower-cased the way the migration folds it.
/// Returns whether the stored value changed.
fn stored_field_value(
    conn: &Connection,
    ws: &str,
    user: &str,
    field: &str,
) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM user_field_values WHERE workspace = ?1 AND user = ?2 AND field = ?3",
            params![ws, user, field],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn set_field_value(
    conn: &Connection,
    ws: &str,
    user: &str,
    field: &str,
    value: Option<&str>,
) -> Result<bool> {
    let old: Option<String> = conn
        .query_row(
            "SELECT value FROM user_field_values WHERE workspace = ?1 AND user = ?2 AND field = ?3",
            params![ws, user, field],
            |r| r.get(0),
        )
        .optional()?;
    if old.as_deref() == value {
        return Ok(false);
    }
    match value {
        Some(v) => {
            conn.execute(
                "INSERT INTO user_field_values (workspace, user, field, value, folded)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (workspace, user, field)
                 DO UPDATE SET value = excluded.value, folded = excluded.folded",
                params![ws, user, field, v, super::migrate::fold(v)],
            )?;
        }
        None => {
            conn.execute(
                "DELETE FROM user_field_values WHERE workspace = ?1 AND user = ?2 AND field = ?3",
                params![ws, user, field],
            )?;
        }
    }
    Ok(true)
}

pub(crate) fn search_members(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    query: &str,
    filter: PeopleFilter<'_>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<(Vec<Member>, Option<String>)> {
    ops::require_ws_member(conn, ws, viewer)?;
    if let Some(r) = filter.role
        && !matches!(r, "owner" | "admin" | "member" | "guest")
    {
        return Err(bad("role is owner, admin, member or guest"));
    }
    let limit = limit.unwrap_or(50).clamp(1, 200) as usize;
    let (after_key, after_id) = match cursor {
        Some(c) => {
            let raw = cursor::decode(c).ok_or_else(|| bad("bad cursor"))?;
            let (k, id) = raw.split_once('\u{1}').ok_or_else(|| bad("bad cursor"))?;
            (k.to_owned(), id.to_owned())
        }
        None => (String::new(), String::new()),
    };
    let esc = query
        .trim()
        .to_lowercase()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let word = format!("% {esc}%");
    let prefix = format!("{esc}%");
    let key = "lower(CASE WHEN u.display_name <> '' THEN u.display_name ELSE u.handle END)";
    let guest = is_guest(conn, ws, viewer)?;
    // Only the values of the fields this workspace defines are searched.
    let defined: Vec<String> = defined_fields(conn, ws)?
        .into_iter()
        .map(|f| f.id)
        .collect();
    let defined = serde_json::to_string(&defined)?;
    let email_ok = email_usable(conn, ws, viewer, filter.email)?;
    let sql = format!(
        "{} WHERE m.workspace = ?1 AND u.deactivated = 0
           AND ({key}, u.id) > (?2, ?3)
           AND (?4 = '' OR lower(u.handle) LIKE ?5 ESCAPE '\\'
                OR lower(u.display_name) LIKE ?5 ESCAPE '\\' OR lower(u.display_name) LIKE ?6 ESCAPE '\\'
                OR lower(COALESCE(u.real_name, '')) LIKE ?5 ESCAPE '\\'
                OR lower(COALESCE(u.real_name, '')) LIKE ?6 ESCAPE '\\'
                OR lower(u.title) LIKE ?5 ESCAPE '\\' OR lower(u.title) LIKE ?6 ESCAPE '\\'
                OR (?13 <> 0 AND lower(COALESCE(u.email, '')) LIKE ?5 ESCAPE '\\')
                OR EXISTS (SELECT 1 FROM user_field_values fv
                           WHERE fv.workspace = m.workspace AND fv.user = u.id
                             AND fv.field IN (SELECT value FROM json_each(?12))
                             AND (fv.folded LIKE ?5 ESCAPE '\\' OR fv.folded LIKE ?6 ESCAPE '\\')))
           AND (?10 = '' OR EXISTS (SELECT 1 FROM user_group_members g
                  WHERE g.\"group\" = ?10 AND g.user = u.id))
           AND (?11 = '' OR m.role = ?11) {}
         ORDER BY {key}, u.id LIMIT ?7",
        member_select(),
        ops::directory_scope(8, 9)
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows: Vec<Member> = st
        .query_map(
            params![
                ws,
                after_key,
                after_id,
                esc,
                prefix,
                word,
                (limit + 1) as i64,
                viewer,
                guest,
                filter.group.unwrap_or(""),
                filter.role.unwrap_or(""),
                defined,
                email_ok
            ],
            ops::member_row,
        )?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() > limit;
    let sort_key = |m: &Member| {
        let n = if m.display_name.is_empty() {
            &m.handle
        } else {
            &m.display_name
        };
        format!("{}\u{1}{}", n.to_lowercase(), m.id)
    };
    let next = if more {
        rows.get(limit - 1).map(|m| cursor::encode(&sort_key(m)))
    } else {
        None
    };
    Ok((rows.into_iter().take(limit).collect(), next))
}

pub fn defined_fields(conn: &Connection, ws: &str) -> Result<Vec<ProfileField>> {
    let json: String = conn.query_row(
        "SELECT settings_json FROM workspaces WHERE id = ?1",
        [ws],
        |r| r.get(0),
    )?;
    let v: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
    let mut fields: Vec<ProfileField> =
        serde_json::from_value(v["profile_fields"].clone()).unwrap_or_default();
    fields.sort_by_key(|f| f.order);
    Ok(fields)
}

pub(crate) fn profile(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    user: &str,
) -> Result<MemberProfile> {
    ops::require_ws_member(conn, ws, viewer)?;
    let member =
        ops::member(conn, ws, user)?.ok_or_else(|| StoreError::NotFound("member".into()))?;
    if viewer != user && is_guest(conn, ws, viewer)? {
        let shared: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM conversation_members a
               JOIN conversation_members b ON b.conversation = a.conversation
               JOIN conversations c ON c.id = a.conversation
               WHERE a.user = ?1 AND b.user = ?2 AND c.workspace = ?3)",
            [viewer, user, ws],
            |r| r.get(0),
        )?;
        if !shared {
            return Err(StoreError::NotFound("member".into()));
        }
    }
    let (title, pronouns, email, phone, pronunciation) = conn.query_row(
        "SELECT title, pronouns, email, phone, pronunciation FROM users WHERE id = ?1",
        [user],
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        },
    )?;
    let show_phone = viewer == user
        || super::convs::is_admin(&ops::workspace_role(conn, ws, viewer)?.unwrap_or_default())
        || super::admin::settings_value(conn, ws)?["show_phone"]
            .as_bool()
            .unwrap_or(false);
    let phone = phone.filter(|_| show_phone);
    let language = if viewer == user {
        super::languages::stored_language(conn, user)?
    } else {
        None
    };
    // The setting `hide_member_email` keeps addresses to their owner and admins.
    let show_email = viewer == user
        || super::convs::is_admin(&ops::workspace_role(conn, ws, viewer)?.unwrap_or_default())
        || !super::admin::settings_value(conn, ws)?["hide_member_email"]
            .as_bool()
            .unwrap_or(false);
    let email = email.filter(|_| show_email);
    let fields = field_values(conn, ws, user)?;
    Ok(MemberProfile {
        member,
        title,
        pronouns,
        pronunciation,
        email,
        phone,
        language,
        fields,
    })
}

// ---------------------------------------------------------------- own profile

pub(crate) fn valid_handle(h: &str) -> bool {
    let b = h.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
}

/// A phone number, loosely: 3 to 32 characters of digits, spaces and `+-().`.
pub(crate) fn check_phone(v: &str) -> Result<()> {
    let ok = (3..=32).contains(&v.len())
        && v.chars()
            .all(|c| c.is_ascii_digit() || " +-().".contains(c))
        && v.chars().any(|c| c.is_ascii_digit());
    if ok {
        Ok(())
    } else {
        Err(bad("phone is 3 to 32 digits, spaces and + - ( ) ."))
    }
}

fn text_field(v: &str, name: &str, max: usize) -> Result<()> {
    if v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(StoreError::InvalidRequest(format!(
            "{name} is at most {max} characters without control characters"
        )));
    }
    Ok(())
}

/// The profile of a user: the account's own columns, and the custom field
/// values of workspace `ws` only (none when no workspace is named).
fn self_profile(conn: &Connection, user: &str, ws: Option<&str>) -> Result<MemberProfile> {
    let (m, title, pronouns, email, phone, pronunciation) = conn
        .query_row(
            "SELECT u.id, u.handle, u.display_name, u.real_name, u.is_bot, u.deactivated, u.org_role, u.tz,
                s.emoji, s.text, s.expires,
                (CASE WHEN u.avatar_file IS NULL THEN NULL
                      ELSE (SELECT json_extract(json, '$.public_url') FROM file_config WHERE id = 1)
                           || '/v1/workspaces/' || (SELECT workspace FROM memberships WHERE user = u.id ORDER BY joined, workspace LIMIT 1)
                           || '/files/' || u.avatar_file || '/content?w=64' END),
                EXISTS (SELECT 1 FROM call_participants cp JOIN calls c ON c.id = cp.call
                        WHERE cp.user = u.id AND cp.left IS NULL AND c.ended IS NULL),
                u.title, u.pronouns, u.email, u.phone, u.pronunciation
         FROM users u LEFT JOIN status s ON s.user = u.id AND (s.expires IS NULL OR s.expires > parla_now())
         WHERE u.id = ?1",
        [user],
        |r| {
            Ok((
                ops::member_row(r)?,
                r.get::<_, Option<String>>(13)?,
                r.get::<_, Option<String>>(14)?,
                r.get::<_, Option<String>>(15)?,
                r.get::<_, Option<String>>(16)?,
                r.get::<_, Option<String>>(17)?,
            ))
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("user".into()))?;
    // Values belong to one workspace: never a merge of several.
    let fields = match ws {
        Some(ws) => field_values(conn, ws, user)?,
        None => BTreeMap::new(),
    };
    Ok(MemberProfile {
        member: m,
        title,
        pronouns,
        pronunciation,
        email,
        phone,
        language: None,
        fields,
    })
}

/// A workspace that locks `key` (`members_edit_names` or `members_edit_email`)
/// refuses its plain members and guests; an administrator of the workspace is
/// exempt there. A person in several workspaces is held by any that locks
/// them.
pub(crate) fn check_profile_lock(conn: &Connection, user: &str, key: &'static str) -> Result<()> {
    for ws in user_workspaces(conn, user)? {
        let role = ops::workspace_role(conn, &ws, user)?.unwrap_or_default();
        if super::admin::rank(&role) >= 2 {
            continue;
        }
        if !super::admin::settings_flag(conn, &ws, key, true)? {
            return Err(StoreError::PolicyForbidden {
                policy: key,
                message: "Your workspace does not let members change that.".into(),
            });
        }
    }
    Ok(())
}

pub(crate) fn patch_profile(tx: &mut Tx, user: &str, p: PatchProfile) -> Result<MemberProfile> {
    // A named workspace must be one the person belongs to.
    if let Some(ws) = p.workspace.as_deref()
        && ops::workspace_role(tx.conn, ws, user)?.is_none()
    {
        return Err(StoreError::Forbidden(
            "not a member of that workspace".into(),
        ));
    }
    let before = self_profile(tx.conn, user, None)?;
    let (handle0, avatar0): (String, Option<String>) = tx.conn.query_row(
        "SELECT handle, avatar_file FROM users WHERE id = ?1",
        [user],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if let Some(h) = &p.handle {
        if !valid_handle(h) {
            return Err(StoreError::InvalidRequest(
                "handle is 1 to 32 characters of a to z, 0 to 9, . _ and -, not starting with a symbol".into(),
            ));
        }
        if *h != handle0 {
            let r = tx.conn.execute(
                "UPDATE users SET handle = ?2 WHERE id = ?1",
                params![user, h],
            );
            if let Err(e) = r {
                return Err(if is_unique_violation(&e) {
                    StoreError::Conflict("that handle is taken".into())
                } else {
                    e.into()
                });
            }
        }
    }
    // A workspace may lock the names: a change is refused, a repeat is not.
    if p.display_name.is_some() || p.real_name.is_some() {
        let (dn, rn): (String, Option<String>) = tx.conn.query_row(
            "SELECT display_name, real_name FROM users WHERE id = ?1",
            [user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let new_rn = p
            .real_name
            .as_ref()
            .map(|v| v.as_deref().map(str::trim).filter(|s| !s.is_empty()));
        let changed = p.display_name.as_deref().is_some_and(|n| n.trim() != dn)
            || new_rn.is_some_and(|n| n != rn.as_deref().filter(|s| !s.is_empty()));
        if changed {
            check_profile_lock(tx.conn, user, "members_edit_names")?;
        }
    }
    if let Some(n) = &p.display_name {
        text_field(n, "display_name", 100)?;
        tx.conn.execute(
            "UPDATE users SET display_name = ?2 WHERE id = ?1",
            params![user, n.trim()],
        )?;
    }
    for (col, v, max) in [
        ("real_name", &p.real_name, 100usize),
        ("title", &p.title, 100),
        ("pronouns", &p.pronouns, 40),
        ("pronunciation", &p.pronunciation, 100),
    ] {
        if let Some(v) = v {
            if let Some(s) = v {
                text_field(s, col, max)?;
            }
            let v = v.as_deref().map(str::trim).filter(|s| !s.is_empty());
            tx.conn.execute(
                &format!("UPDATE users SET {col} = ?2 WHERE id = ?1"),
                params![user, v],
            )?;
        }
    }
    if let Some(ph) = &p.phone {
        let v = ph.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(v) = v {
            check_phone(v)?;
        }
        tx.conn.execute(
            "UPDATE users SET phone = ?2 WHERE id = ?1",
            params![user, v],
        )?;
    }
    if let Some(tz) = &p.tz {
        if let Some(name) = tz
            && !valid_tz(name)
        {
            return Err(bad("tz is not a time zone name"));
        }
        tx.conn
            .execute("UPDATE users SET tz = ?2 WHERE id = ?1", params![user, tz])?;
    }
    let mut avatar_changed = false;
    if let Some(a) = &p.avatar_file {
        if let Some(id) = a {
            let ok: bool = tx.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE id = ?1 AND uploader = ?2 AND deleted = 0
                 AND state IN ('uploaded', 'attached'))",
                [id, user],
                |r| r.get(0),
            )?;
            if !ok {
                return Err(bad("avatar_file must be one of your uploaded files"));
            }
        }
        avatar_changed = *a != avatar0;
        if let Some(id) = a {
            tx.conn.execute(
                "UPDATE files SET state = 'attached' WHERE id = ?1 AND state = 'uploaded'",
                [id],
            )?;
        }
        tx.conn.execute(
            "UPDATE users SET avatar_file = ?2 WHERE id = ?1",
            params![user, a],
        )?;
    }
    let mut fields_changed = false;
    if let Some(f) = &p.fields {
        // The values belong to the one workspace the request names, checked
        // against its definitions.
        let Some(ws) = p.workspace.as_deref() else {
            return Err(bad("workspace is required with fields"));
        };
        let defs = defined_fields(tx.conn, ws)?;
        for (k, v) in f {
            let Some(def) = defs.iter().find(|d| &d.id == k) else {
                return Err(bad("fields names a field the workspace does not define"));
            };
            match v {
                Value::Null => fields_changed |= set_field_value(tx.conn, ws, user, k, None)?,
                Value::String(s)
                    if s.chars().count() <= 500 && !s.chars().any(char::is_control) =>
                {
                    // A value sent back unchanged is not checked again: the
                    // person it names may have been deactivated since.
                    let unchanged = stored_field_value(tx.conn, ws, user, k)?.as_deref() == Some(s);
                    if !unchanged {
                        check_field_value(tx.conn, ws, user, def, s)?;
                    }
                    fields_changed |= set_field_value(tx.conn, ws, user, k, Some(s))?;
                }
                _ => return Err(bad("a field value is a string of at most 500 characters")),
            }
        }
    }
    if let Some(l) = &p.language {
        super::languages::set_language(tx.conn, user, l)?;
    }
    // The account's own columns changed: every workspace hears of it. Only
    // field values changed: just the workspace they were written in.
    let mut after = self_profile(tx.conn, user, p.workspace.as_deref())?;
    let mut base_after = after.clone();
    base_after.fields.clear();
    if base_after != before || avatar_changed {
        member_changed(tx, user)?;
    } else if fields_changed && let Some(ws) = p.workspace.as_deref() {
        member_changed_in(tx, ws, user)?;
    }
    // The language is private to the member: kept out of the comparison above
    // (no event to others) and shown only here.
    after.language = super::languages::stored_language(tx.conn, user)?;
    Ok(after)
}

/// A calendar date `YYYY-MM-DD`.
fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| s[r].parse::<u32>().ok();
    let (Some(y), Some(m), Some(d)) = (num(0..4), num(5..7), num(8..10)) else {
        return false;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return false,
    };
    s.bytes().filter(|c| *c != b'-').all(|c| c.is_ascii_digit()) && (1..=days).contains(&d)
}

/// An http or https URL with a host and no whitespace.
fn valid_link(s: &str) -> bool {
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"));
    rest.is_some_and(|r| {
        !r.is_empty()
            && !r.starts_with(['/', '?', '#'])
            && !s.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

/// A value of a custom profile field must fit its type.
fn check_field_value(
    conn: &Connection,
    ws: &str,
    writer: &str,
    def: &ProfileField,
    v: &str,
) -> Result<()> {
    let ok = match def.kind.as_str() {
        "date" => valid_date(v),
        "link" => valid_link(v),
        "choice" => def.options.iter().any(|o| o == v),
        // A person the writer could pick: active, not a bot, and visible to
        // them (a guest sees only those they share a conversation with).
        "person" => ops::pickable_person(conn, ws, writer, v) && !ops::get_user(conn, v)?.is_bot,
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(bad(&format!(
            "the value of {} is not a valid {}",
            def.id, def.kind
        )))
    }
}

// ---------------------------------------------------------------- status

fn valid_emoji(e: &str) -> bool {
    e.len() <= 64 && !e.chars().any(char::is_control)
}

/// Sets (`Some`) or clears (`None`) the user's status; no event when nothing changes.
pub(crate) fn set_status(tx: &mut Tx, user: &str, status: Option<Status>) -> Result<()> {
    let status = status.filter(|s| !(s.emoji.is_empty() && s.text.is_empty()));
    let before: Option<(String, String, Option<i64>)> = tx
        .conn
        .query_row(
            "SELECT emoji, text, expires FROM status WHERE user = ?1",
            [user],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let after = match &status {
        Some(s) => {
            if s.text.chars().count() > 100 || s.text.chars().any(char::is_control) {
                return Err(bad("status text is at most 100 characters"));
            }
            if !valid_emoji(&s.emoji) {
                return Err(bad("status emoji is invalid"));
            }
            if let Some(e) = s.expires
                && e <= tx.now
            {
                return Err(bad("status expires must be in the future"));
            }
            Some((s.emoji.clone(), s.text.clone(), s.expires.map(i)))
        }
        None => None,
    };
    if before == after {
        return Ok(());
    }
    match after {
        Some((e, t, x)) => {
            tx.conn.execute(
                "INSERT INTO status (user, emoji, text, expires) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (user) DO UPDATE SET emoji = excluded.emoji, text = excluded.text,
                   expires = excluded.expires",
                params![user, e, t, x],
            )?;
        }
        None => {
            tx.conn
                .execute("DELETE FROM status WHERE user = ?1", [user])?;
        }
    }
    status_changed(tx, user)?;
    member_changed(tx, user)
}

/// Tells the apps of every workspace the user is in that their status changed.
fn status_changed(tx: &mut Tx, user: &str) -> Result<()> {
    for ws in user_workspaces(tx.conn, user)? {
        super::app_events::emit(
            tx,
            &ws,
            None,
            "user_status_changed",
            json!({ "user": user }),
        )?;
    }
    Ok(())
}

pub(crate) fn expire_statuses(tx: &mut Tx) -> Result<Vec<ExpiredStatus>> {
    let users: Vec<String> = {
        let mut st = tx.conn.prepare(
            "DELETE FROM status WHERE expires IS NOT NULL AND expires <= ?1 RETURNING user",
        )?;
        st.query_map([i(tx.now)], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for user in &users {
        status_changed(tx, user)?;
        member_changed(tx, user)?;
    }
    Ok(users
        .into_iter()
        .map(|user| ExpiredStatus { user })
        .collect())
}

// ---------------------------------------------------------------- presence setting

pub(crate) fn presence_setting(conn: &Connection, user: &str) -> Result<String> {
    Ok(conn
        .query_row(
            "SELECT presence_setting FROM users WHERE id = ?1",
            [user],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "auto".into()))
}

// ---------------------------------------------------------------- do not disturb

struct DndRow {
    snooze_until: Option<u64>,
    snooze_started: Option<u64>,
    schedule: Option<DndSchedule>,
    allow_notify_anyway: bool,
}

/// The most people on one VIP list.
const MAX_VIPS: usize = 50;

fn vips_of(conn: &Connection, user: &str) -> Result<Vec<Id>> {
    let mut st = conn.prepare_cached("SELECT vip FROM dnd_vips WHERE user = ?1 ORDER BY vip")?;
    Ok(st
        .query_map([user], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Whether `author`'s direct messages and mentions bypass `user`'s do-not-disturb.
pub(crate) fn is_vip(conn: &Connection, user: &str, author: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM dnd_vips WHERE user = ?1 AND vip = ?2)",
        [user, author],
        |r| r.get(0),
    )?)
}

fn dnd_row(conn: &Connection, user: &str) -> Result<DndRow> {
    type DndCols = (Option<i64>, Option<String>, bool, Option<i64>);
    let r: Option<DndCols> = conn
        .query_row(
            "SELECT snooze_until, schedule_json, allow_notify_anyway, snooze_started FROM dnd WHERE user = ?1",
            [user],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    Ok(match r {
        Some((s, j, allow, started)) => DndRow {
            snooze_until: s.map(u),
            snooze_started: started.map(u),
            schedule: j.and_then(|j| serde_json::from_str(&j).ok()),
            allow_notify_anyway: allow,
        },
        None => DndRow {
            snooze_until: None,
            snooze_started: None,
            schedule: None,
            allow_notify_anyway: true,
        },
    })
}

fn user_tz(conn: &Connection, user: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT tz FROM users WHERE id = ?1", [user], |r| r.get(0))
        .optional()?
        .flatten())
}

/// When the do-not-disturb of `user` that is on at `now` began (see
/// [`window_start`](super::dnd::window_start)).
pub(crate) fn dnd_window_start(conn: &Connection, user: &str, now: u64) -> Result<Option<u64>> {
    let row = dnd_row(conn, user)?;
    let tz = user_tz(conn, user)?;
    Ok(super::dnd::window_start(
        now,
        tz.as_deref(),
        row.snooze_until,
        row.snooze_started,
        row.schedule.as_ref(),
    ))
}

/// The do-not-disturb object of `user` at `now`; `own` adds the schedule.
pub(crate) fn dnd_of(conn: &Connection, user: &str, now: u64, own: bool) -> Result<Dnd> {
    let row = dnd_row(conn, user)?;
    let tz = user_tz(conn, user)?;
    let st = compute_dnd(now, tz.as_deref(), row.snooze_until, row.schedule.as_ref());
    Ok(Dnd {
        enabled: Some(st.enabled),
        next_start: st.next_start,
        next_end: st.next_end,
        snooze_until: row.snooze_until.filter(|&s| s > now),
        schedule: if own {
            row.schedule.and_then(|s| serde_json::to_value(s).ok())
        } else {
            None
        },
        allow_notify_anyway: (!row.allow_notify_anyway).then_some(false).or(Some(true)),
        vips: if own { vips_of(conn, user)? } else { vec![] },
    })
}

/// The `dnd_changed` frame for `viewer`: the schedule is the user's own business.
pub(crate) fn dnd_event(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    user: &str,
    now: u64,
) -> Result<Option<protocol::Event>> {
    if ops::workspace_role(conn, ws, user)?.is_none() {
        return Ok(None);
    }
    Ok(Some(protocol::Event::DndChanged {
        user: user.to_owned(),
        dnd: dnd_of(conn, user, now, viewer == user)?,
    }))
}

pub(crate) fn put_dnd(tx: &mut Tx, user: &str, p: PutDnd) -> Result<Dnd> {
    let cur = dnd_row(tx.conn, user)?;
    let mut snooze = cur.snooze_until;
    let mut schedule = cur.schedule.clone();
    if let Some(s) = p.snooze_until {
        snooze = match s {
            Some(t) if t <= tx.now => return Err(bad("snooze_until must be in the future")),
            other => other,
        };
    }
    if let Some(s) = p.schedule {
        if let Some(sc) = &s {
            validate_schedule(sc).map_err(bad)?;
        }
        schedule = s;
    }
    let allow = p.allow_notify_anyway.unwrap_or(cur.allow_notify_anyway);
    let mut vips_changed = false;
    if let Some(ids) = &p.vips {
        let mut ids = ids.clone();
        ids.sort();
        ids.dedup();
        if ids.len() > MAX_VIPS {
            return Err(bad("at most 50 VIPs"));
        }
        let mut shared = vec![];
        for ws in user_workspaces(tx.conn, user)? {
            shared.push(ws);
        }
        for id in &ids {
            if id == user {
                return Err(bad("you cannot be your own VIP"));
            }
            let mut known = false;
            for ws in &shared {
                if ops::workspace_role(tx.conn, ws, id)?.is_some() {
                    known = true;
                    break;
                }
            }
            if !known {
                return Err(bad("vips must be members of your workspace"));
            }
        }
        if ids != vips_of(tx.conn, user)? {
            tx.conn
                .execute("DELETE FROM dnd_vips WHERE user = ?1", [user])?;
            for id in &ids {
                tx.conn.execute(
                    "INSERT INTO dnd_vips (user, vip) VALUES (?1, ?2)",
                    [user, id.as_str()],
                )?;
            }
            vips_changed = true;
        }
    }
    let schedule_json = schedule.as_ref().map(serde_json::to_string).transpose()?;
    // A snooze that is new (or set again after it ran out) begins now.
    let started = match snooze {
        None => None,
        Some(t) if Some(t) == cur.snooze_until && cur.snooze_until.is_some_and(|c| c > tx.now) => {
            cur.snooze_started
        }
        Some(_) => Some(tx.now),
    };
    let changed = snooze != cur.snooze_until
        || schedule != cur.schedule
        || allow != cur.allow_notify_anyway
        || vips_changed;
    if changed {
        tx.conn.execute(
            "INSERT INTO dnd (user, snooze_until, schedule_json, allow_notify_anyway, snooze_started) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (user) DO UPDATE SET snooze_until = excluded.snooze_until,
               schedule_json = excluded.schedule_json,
               allow_notify_anyway = excluded.allow_notify_anyway,
               snooze_started = excluded.snooze_started",
            params![user, snooze.map(i), schedule_json, allow, started.map(i)],
        )?;
        for ws in user_workspaces(tx.conn, user)? {
            tx.emit(
                &ws,
                None,
                Audience::Workspace,
                "dnd_changed",
                json!({ "user": user }),
            )?;
        }
    }
    dnd_of(tx.conn, user, tx.now, true)
}

pub(crate) fn dnd_many(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    ids: &[String],
    now: u64,
) -> Result<BTreeMap<Id, Dnd>> {
    ops::require_ws_member(conn, ws, viewer)?;
    if ids.is_empty() || ids.len() > 100 {
        return Err(bad("users takes 1 to 100 ids"));
    }
    let mut out = BTreeMap::new();
    for id in ids {
        if ops::workspace_role(conn, ws, id)?.is_some() {
            out.insert(id.clone(), dnd_of(conn, id, now, id == viewer)?);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- user groups

fn valid_group_handle(h: &str) -> bool {
    valid_handle(h) && !matches!(h, "here" | "channel" | "everyone")
}

fn group_members(conn: &Connection, group: &str) -> Result<Vec<Id>> {
    let mut st = conn
        .prepare_cached("SELECT user FROM user_group_members WHERE \"group\" = ?1 ORDER BY user")?;
    Ok(st
        .query_map([group], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn user_group(conn: &Connection, ws: &str, id: &str) -> Result<UserGroup> {
    let (handle, name, description, disabled): (String, String, String, bool) = conn
        .query_row(
            "SELECT handle, name, description, disabled FROM user_groups WHERE id = ?1 AND workspace = ?2",
            [id, ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("user group".into()))?;
    let mut st = conn.prepare_cached(
        "SELECT conversation FROM user_group_channels WHERE \"group\" = ?1 ORDER BY conversation",
    )?;
    let default_conversation_ids = st
        .query_map([id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(UserGroup {
        id: id.to_owned(),
        handle,
        name,
        member_ids: group_members(conn, id)?,
        description,
        default_conversation_ids,
        disabled,
    })
}

/// `user_group` as `viewer` may see it: default channels only when the viewer
/// can read them (private conversations are not revealed by their ids).
pub(crate) fn user_group_for(
    conn: &Connection,
    ws: &str,
    id: &str,
    viewer: &str,
) -> Result<UserGroup> {
    view_group(conn, ws, viewer, user_group(conn, ws, id)?)
}

fn view_group(conn: &Connection, ws: &str, viewer: &str, mut g: UserGroup) -> Result<UserGroup> {
    let mut keep = vec![];
    for c in std::mem::take(&mut g.default_conversation_ids) {
        if ops::require_read(conn, ws, viewer, &c).is_ok() {
            keep.push(c);
        }
    }
    g.default_conversation_ids = keep;
    Ok(g)
}

pub(crate) fn user_groups(conn: &Connection, ws: &str, viewer: &str) -> Result<Vec<UserGroup>> {
    ops::require_ws_member(conn, ws, viewer)?;
    let ids: Vec<String> = {
        let mut st = conn.prepare_cached(
            "SELECT id FROM user_groups WHERE workspace = ?1 ORDER BY handle, id",
        )?;
        st.query_map([ws], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    ids.iter()
        .map(|id| user_group_for(conn, ws, id, viewer))
        .collect()
}

fn require_admin(conn: &Connection, ws: &str, user: &str) -> Result<String> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if is_admin(&role) {
        Ok(role)
    } else {
        Err(StoreError::Forbidden("only an admin may do that".into()))
    }
}

/// The most default channels of a user group, and the longest description.
const MAX_GROUP_CHANNELS: usize = 20;
const MAX_GROUP_DESCRIPTION: usize = 500;

fn group_description(d: &str) -> Result<String> {
    if d.chars().count() > MAX_GROUP_DESCRIPTION {
        return Err(bad("description is at most 500 characters"));
    }
    Ok(d.trim().to_owned())
}

/// A group's default channels add people to them. For a private channel that
/// is the right to invite: the actor is in it and holds the `invite` policy;
/// a channel the actor cannot see is `not found`.
fn may_hand_out(conn: &Connection, ws: &str, actor: &str, conv: &str, kind: &str) -> Result<()> {
    if kind != "private" {
        return Ok(());
    }
    if !ops::is_conv_member(conn, conv, actor)? {
        return Err(StoreError::NotFound("conversation".into()));
    }
    super::admin::require_policy(conn, ws, actor, "invite")?;
    Ok(())
}

/// Whoever puts people into a group hands out what the group carries: the
/// private default channels (as above) and the right to post where the group
/// is on an allow list (which needs a manager of that channel or an admin).
fn may_add_to_group(
    conn: &Connection,
    ws: &str,
    actor: &str,
    group: &str,
    admin_ok: bool,
) -> Result<()> {
    let privates: Vec<String> = {
        let mut st = conn.prepare_cached(
            "SELECT c.id FROM user_group_channels g JOIN conversations c ON c.id = g.conversation
             WHERE g.\"group\" = ?1 AND c.kind = 'private'",
        )?;
        st.query_map([group], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for c in &privates {
        may_hand_out(conn, ws, actor, c, "private")?;
    }
    // The admin role counts only on a token that carries the admin scope.
    let admin = admin_ok && is_admin(&ops::require_ws_member(conn, ws, actor)?);
    if admin {
        return Ok(());
    }
    let posting: Vec<String> = {
        let mut st = conn.prepare_cached(
            "SELECT conversation FROM conversation_posters WHERE kind = 'group' AND subject = ?1",
        )?;
        st.query_map([group], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for c in &posting {
        if !super::convs::is_manager(conn, c, actor)? {
            return Err(StoreError::Forbidden(
                "this group may post in a channel you do not manage".into(),
            ));
        }
    }
    Ok(())
}

/// Replaces the default channels of a group: channels or private channels of
/// the workspace, at most 20.
fn set_group_channels(tx: &mut Tx, ws: &str, actor: &str, group: &str, ids: &[Id]) -> Result<()> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids.dedup();
    if ids.len() > MAX_GROUP_CHANNELS {
        return Err(bad("at most 20 default conversations"));
    }
    for id in &ids {
        let row = ops::conv_row(tx.conn, ws, id)
            .map_err(|_| bad("default_conversation_ids holds an unknown conversation"))?;
        if row.kind != "channel" && row.kind != "private" {
            return Err(bad("default conversations are channels"));
        }
        may_hand_out(tx.conn, ws, actor, id, &row.kind)?;
    }
    tx.conn.execute(
        "DELETE FROM user_group_channels WHERE \"group\" = ?1",
        [group],
    )?;
    for id in &ids {
        tx.conn.execute(
            "INSERT INTO user_group_channels (\"group\", conversation) VALUES (?1, ?2)",
            [group, id],
        )?;
    }
    Ok(())
}

/// Adds `users` who just joined `group` to its default channels (guests and
/// archived channels excepted); each member_joined is announced to apps, and everyone sees the conversation change.
fn join_group_channels(tx: &mut Tx, ws: &str, group: &str, users: &[Id]) -> Result<()> {
    if users.is_empty() {
        return Ok(());
    }
    let convs: Vec<(String, String)> = {
        let mut st = tx.conn.prepare(
            "SELECT c.id, c.kind FROM user_group_channels g
               JOIN conversations c ON c.id = g.conversation
               JOIN user_groups ug ON ug.id = g.\"group\"
             WHERE g.\"group\" = ?1 AND c.archived = 0 AND c.workspace = ?2
               AND ug.disabled = 0
             ORDER BY c.created, c.id",
        )?;
        st.query_map(params![group, ws], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?
    };
    for (conv, kind) in convs {
        let latest = ops::latest_ts(tx.conn, &conv)?.unwrap_or(0);
        let mut any = false;
        for user in users {
            if ops::workspace_role(tx.conn, ws, user)?.as_deref() == Some("guest")
                || ops::is_conv_member(tx.conn, &conv, user)?
            {
                continue;
            }
            ops::insert_member(tx, &conv, user, latest)?;
            super::app_events::emit(
                tx,
                ws,
                Some(&conv),
                "member_joined",
                json!({ "user": user }),
            )?;
            tx.emit(
                ws,
                Some(&conv),
                Audience::User(user.clone()),
                "member_joined",
                json!({ "conversation": conv, "user": user }),
            )?;
            any = true;
        }
        if any {
            super::convs::changed_conversation(tx, ws, &conv, &kind)?;
        }
    }
    Ok(())
}

fn set_group_members(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    group: &str,
    ids: &[Id],
    admin_ok: bool,
) -> Result<()> {
    for id in ids {
        if ops::workspace_role(tx.conn, ws, id)?.is_none() {
            return Err(bad("member_ids must be workspace members"));
        }
    }
    let before = group_members(tx.conn, group)?;
    tx.conn.execute(
        "DELETE FROM user_group_members WHERE \"group\" = ?1",
        [group],
    )?;
    for id in ids {
        tx.conn.execute(
            "INSERT OR IGNORE INTO user_group_members (\"group\", user) VALUES (?1, ?2)",
            [group, id],
        )?;
    }
    let joined: Vec<Id> = ids
        .iter()
        .filter(|id| !before.contains(id))
        .cloned()
        .collect();
    if !joined.is_empty() {
        may_add_to_group(tx.conn, ws, actor, group, admin_ok)?;
    }
    join_group_channels(tx, ws, group, &joined)?;
    Ok(())
}

fn groups_changed(tx: &mut Tx, ws: &str, group: &str, change: &str) -> Result<()> {
    super::app_events::emit(
        tx,
        ws,
        None,
        "user_group_changed",
        json!({ "group": group, "change": change }),
    )?;
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "user_groups_changed",
        json!({}),
    )
}

fn group_name(n: &str) -> Result<String> {
    let n = n.trim();
    if n.is_empty() || n.chars().count() > 100 {
        return Err(bad("name is 1 to 100 characters"));
    }
    Ok(n.to_owned())
}

pub(crate) fn create_user_group(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    req: CreateUserGroup,
    admin_ok: bool,
) -> Result<UserGroup> {
    super::admin::require_policy_scoped(tx.conn, ws, actor, admin_ok, "manage_user_groups")?;
    if !valid_group_handle(&req.handle) {
        return Err(bad(
            "handle is 1 to 32 characters of a to z, 0 to 9, . _ and -",
        ));
    }
    let name = group_name(&req.name)?;
    let description = group_description(req.description.as_deref().unwrap_or(""))?;
    let id = new_id("ug_");
    let r = tx.conn.execute(
        "INSERT INTO user_groups (id, workspace, handle, name, description, disabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, ws, req.handle, name, description, req.disabled],
    );
    if let Err(e) = r {
        return Err(if is_unique_violation(&e) {
            StoreError::Conflict("a user group with this handle exists".into())
        } else {
            e.into()
        });
    }
    set_group_channels(tx, ws, actor, &id, &req.default_conversation_ids)?;
    let mut ids = req.member_ids.clone();
    ids.sort();
    ids.dedup();
    set_group_members(tx, ws, actor, &id, &ids, admin_ok)?;
    groups_changed(tx, ws, &id, "created")?;
    user_group_for(tx.conn, ws, &id, actor)
}

pub(crate) fn patch_user_group(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    p: PatchUserGroup,
    admin_ok: bool,
) -> Result<UserGroup> {
    super::admin::require_policy_scoped(tx.conn, ws, actor, admin_ok, "manage_user_groups")?;
    let cur = user_group(tx.conn, ws, id)?;
    if let Some(h) = &p.handle {
        if !valid_group_handle(h) {
            return Err(bad(
                "handle is 1 to 32 characters of a to z, 0 to 9, . _ and -",
            ));
        }
        if *h != cur.handle {
            let r = tx.conn.execute(
                "UPDATE user_groups SET handle = ?2 WHERE id = ?1",
                params![id, h],
            );
            if let Err(e) = r {
                return Err(if is_unique_violation(&e) {
                    StoreError::Conflict("a user group with this handle exists".into())
                } else {
                    e.into()
                });
            }
        }
    }
    if let Some(n) = &p.name {
        tx.conn.execute(
            "UPDATE user_groups SET name = ?2 WHERE id = ?1",
            params![id, group_name(n)?],
        )?;
    }
    if let Some(d) = &p.description {
        tx.conn.execute(
            "UPDATE user_groups SET description = ?2 WHERE id = ?1",
            params![id, group_description(d)?],
        )?;
    }
    if let Some(off) = p.disabled {
        // Switching a group back on gives its members their posting rights
        // and private defaults again: the same right as adding them.
        if cur.disabled && !off {
            may_add_to_group(tx.conn, ws, actor, id, admin_ok)?;
        }
        tx.conn.execute(
            "UPDATE user_groups SET disabled = ?2 WHERE id = ?1",
            params![id, off],
        )?;
    }
    if let Some(ids) = &p.default_conversation_ids {
        set_group_channels(tx, ws, actor, id, ids)?;
    }
    if let Some(ids) = &p.member_ids {
        let mut ids = ids.clone();
        ids.sort();
        ids.dedup();
        set_group_members(tx, ws, actor, id, &ids, admin_ok)?;
    }
    let after = user_group(tx.conn, ws, id)?;
    if after != cur {
        groups_changed(tx, ws, id, "updated")?;
    }
    view_group(tx.conn, ws, actor, after)
}

pub(crate) fn add_user_group_members(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    add: &[Id],
    admin_ok: bool,
) -> Result<UserGroup> {
    super::admin::require_policy_scoped(tx.conn, ws, actor, admin_ok, "manage_user_groups")?;
    let cur = user_group(tx.conn, ws, id)?;
    let mut ids = cur.member_ids.clone();
    ids.extend(add.iter().cloned());
    ids.sort();
    ids.dedup();
    set_group_members(tx, ws, actor, id, &ids, admin_ok)?;
    let after = user_group(tx.conn, ws, id)?;
    if after != cur {
        groups_changed(tx, ws, id, "updated")?;
    }
    view_group(tx.conn, ws, actor, after)
}

pub(crate) fn remove_user_group_member(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    user: &str,
    admin_ok: bool,
) -> Result<UserGroup> {
    super::admin::require_policy_scoped(tx.conn, ws, actor, admin_ok, "manage_user_groups")?;
    let cur = user_group(tx.conn, ws, id)?;
    let n = tx.conn.execute(
        "DELETE FROM user_group_members WHERE \"group\" = ?1 AND user = ?2",
        [id, user],
    )?;
    if n > 0 {
        groups_changed(tx, ws, id, "updated")?;
    }
    let _ = cur;
    user_group_for(tx.conn, ws, id, actor)
}

pub(crate) fn delete_user_group(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    id: &str,
    admin_ok: bool,
) -> Result<()> {
    super::admin::require_policy_scoped(tx.conn, ws, actor, admin_ok, "manage_user_groups")?;
    user_group(tx.conn, ws, id)?;
    tx.conn
        .execute("DELETE FROM user_group_members WHERE \"group\" = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM user_group_channels WHERE \"group\" = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM user_groups WHERE id = ?1", [id])?;
    groups_changed(tx, ws, id, "deleted")
}

// ---------------------------------------------------------------- workspace settings

pub(crate) fn settings(conn: &Connection, ws: &str, user: &str) -> Result<WorkspaceSettings> {
    ops::require_ws_member(conn, ws, user)?;
    Ok(WorkspaceSettings {
        name: ops::workspace_info(conn, ws)?.name,
        profile_fields: defined_fields(conn, ws)?,
    })
}

pub(crate) fn patch_settings(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    name: Option<&str>,
    fields: Option<Vec<ProfileField>>,
) -> Result<WorkspaceSettings> {
    require_admin(tx.conn, ws, actor)?;
    let mut changed = false;
    if let Some(n) = name {
        let n = n.trim();
        if n.is_empty() || n.chars().count() > 100 {
            return Err(bad("name is 1 to 100 characters"));
        }
        let n = n.to_owned();
        if n != ops::workspace_info(tx.conn, ws)?.name {
            tx.conn.execute(
                "UPDATE workspaces SET name = ?2 WHERE id = ?1",
                params![ws, n],
            )?;
            changed = true;
        }
    }
    if let Some(fs) = fields {
        if fs.len() > 20 {
            return Err(bad("at most 20 profile fields"));
        }
        let mut seen = std::collections::HashSet::new();
        for f in &fs {
            let ok = !f.id.is_empty()
                && f.id.len() <= 32
                && f.id.as_bytes()[0].is_ascii_lowercase()
                && f.id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
            if !ok || !seen.insert(f.id.clone()) {
                return Err(bad(
                    "a field id is unique, a to z, 0 to 9 and _, up to 32 characters",
                ));
            }
            if f.label.trim().is_empty() || f.label.chars().count() > 60 {
                return Err(bad("a field label is 1 to 60 characters"));
            }
            if !matches!(
                f.kind.as_str(),
                "text" | "date" | "link" | "choice" | "person"
            ) {
                return Err(bad("a field type is text, date, link, choice or person"));
            }
            if f.hint.chars().count() > 200 || f.hint.chars().any(char::is_control) {
                return Err(bad("a field hint is at most 200 characters"));
            }
            if !(0..=10_000).contains(&f.order) {
                return Err(bad("a field order is 0 to 10000"));
            }
            if f.kind == "choice" {
                let mut once = std::collections::HashSet::new();
                if f.options.is_empty()
                    || f.options.len() > 20
                    || f.options.iter().any(|o| {
                        o.trim().is_empty()
                            || o.chars().count() > 60
                            || o.chars().any(char::is_control)
                            || !once.insert(o)
                    })
                {
                    return Err(bad(
                        "a choice field has 1 to 20 distinct options of 1 to 60 characters",
                    ));
                }
            } else if !f.options.is_empty() {
                return Err(bad("only a choice field has options"));
            }
        }
        let mut fs = fs;
        fs.sort_by_key(|f| f.order);
        let before_fields = defined_fields(tx.conn, ws)?;
        if fs != before_fields {
            // A field that is no longer defined takes its values with it, so
            // defining the id again later starts empty.
            for gone in before_fields
                .iter()
                .filter(|b| !fs.iter().any(|f| f.id == b.id))
            {
                tx.conn.execute(
                    "DELETE FROM user_field_values WHERE workspace = ?1 AND field = ?2",
                    params![ws, gone.id],
                )?;
            }
            let mut json = super::admin::settings_value(tx.conn, ws)?;
            if !json.is_object() {
                json = json!({});
            }
            json["profile_fields"] = serde_json::to_value(&fs)?;
            tx.conn.execute(
                "UPDATE workspaces SET settings_json = ?2 WHERE id = ?1",
                params![ws, json.to_string()],
            )?;
            changed = true;
        }
    }
    if changed {
        tx.emit(
            ws,
            None,
            Audience::Workspace,
            "workspace_updated",
            json!({ "workspace": ws }),
        )?;
    }
    settings(tx.conn, ws, actor)
}

// ---------------------------------------------------------------- deactivation

pub(crate) fn is_deactivated(conn: &Connection, user: &str) -> Result<bool> {
    Ok(deactivation(conn, user)?.unwrap_or(false))
}

/// Whether the user is deactivated; `None` when there is no such user.
pub(crate) fn deactivation(conn: &Connection, user: &str) -> Result<Option<bool>> {
    Ok(conn
        .query_row("SELECT deactivated FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?)
}

/// The record of an account that was switched off or on, from the workspace
/// `ws` or for the whole organisation.
pub(crate) fn record_deactivated(
    tx: &mut Tx,
    ws: Option<&str>,
    actor: &str,
    target: &str,
    deactivated: bool,
) -> Result<()> {
    let name = if deactivated {
        "member.deactivated"
    } else {
        "member.reactivated"
    };
    tx.record_admin(name, actor, ws, ("member", target), &[])
}

pub(crate) fn set_deactivated(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    target: &str,
    deactivated: bool,
) -> Result<Member> {
    require_admin(tx.conn, ws, actor)?;
    if ops::workspace_role(tx.conn, ws, target)?.is_none() {
        return Err(StoreError::NotFound("member".into()));
    }
    if actor == target {
        return Err(StoreError::Forbidden(
            "you cannot deactivate yourself".into(),
        ));
    }
    if super::admin::primary_owner(tx.conn, ws)?.as_deref() == Some(target) {
        return Err(StoreError::Forbidden(
            "the primary owner cannot be deactivated".into(),
        ));
    }
    // Deactivation reaches the whole account: the shared rule for such actions.
    super::account_controls::require_account_action(tx.conn, ws, actor, target)?;
    let n = tx.conn.execute(
        "UPDATE users SET deactivated = ?2 WHERE id = ?1 AND deactivated <> ?2",
        params![target, deactivated],
    )?;
    if n > 0 {
        if deactivated {
            super::automation::retire_bots_of(tx, None, target)?;
        }
        member_changed(tx, target)?;
        record_deactivated(tx, Some(ws), actor, target, deactivated)?;
    }
    ops::member(tx.conn, ws, target)?.ok_or_else(|| StoreError::NotFound("member".into()))
}

// ---------------------------------------------------------------- SqliteStorage API

impl SqliteStorage {
    /// Applies the address an administrator set once its owner proved it.
    pub fn confirm_email_change(&self, user: &str, new: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let n = t.conn.execute(
                "UPDATE users SET email = ?2, pending_email = NULL WHERE id = ?1 AND pending_email = ?2",
                params![user, new],
            )?;
            if n == 0 {
                return Err(StoreError::Gone("the change is no longer pending".into()));
            }
            for ws in user_workspaces(t.conn, user)? {
                t.emit(&ws, None, Audience::Workspace, "member_updated", json!({ "user": user }))?;
            }
            Ok(())
        })
    }

    pub fn lookup_members(&self, ws: &str, viewer: &str, ids: &[String]) -> Result<Vec<Member>> {
        self.read(|c| lookup_members(c, ws, viewer, ids))
    }

    pub fn search_members(
        &self,
        ws: &str,
        viewer: &str,
        query: &str,
        filter: PeopleFilter<'_>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<(Vec<Member>, Option<String>)> {
        self.read(|c| search_members(c, ws, viewer, query, filter, cursor, limit))
    }

    /// The member with exactly this email address, for a caller allowed to
    /// look people up by email (`GET /members?email=`).
    pub fn find_member_by_email(
        &self,
        ws: &str,
        viewer: &str,
        email: &str,
        access: EmailAccess,
    ) -> Result<Vec<Member>> {
        self.read(|c| find_by_email(c, ws, viewer, email, access))
    }

    pub fn member_profile(&self, ws: &str, viewer: &str, user: &str) -> Result<MemberProfile> {
        self.read(|c| profile(c, ws, viewer, user))
    }

    /// Fails with the lock's policy when a workspace of the person locks `key`.
    pub fn check_profile_lock(&self, user: &str, key: &'static str) -> Result<()> {
        self.read(|c| check_profile_lock(c, user, key))
    }

    /// Records the address `user` asked to use (it changes once the code sent
    /// there comes back) and returns the address in use now.
    pub fn request_email_change(&self, user: &str, new: &str) -> Result<Committed<Option<String>>> {
        self.write(|t| {
            let taken: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE lower(email) = ?1 AND id <> ?2)",
                params![new, user],
                |r| r.get(0),
            )?;
            if taken {
                return Err(StoreError::Conflict("that email address is in use".into()));
            }
            let old: Option<String> =
                t.conn
                    .query_row("SELECT email FROM users WHERE id = ?1", [user], |r| {
                        r.get(0)
                    })?;
            t.conn.execute(
                "UPDATE users SET pending_email = ?2 WHERE id = ?1",
                params![user, new],
            )?;
            Ok(old)
        })
    }

    pub fn patch_profile(&self, user: &str, p: PatchProfile) -> Result<Committed<MemberProfile>> {
        self.write(|t| patch_profile(t, user, p))
    }

    /// Whether the status is set after the call (`None` clears it).
    pub fn set_status(&self, user: &str, status: Option<Status>) -> Result<Committed<()>> {
        self.write(|t| set_status(t, user, status))
    }

    /// Clears every status whose time has come (clock of the store).
    pub fn expire_statuses(&self) -> Result<Committed<Vec<ExpiredStatus>>> {
        self.write(expire_statuses)
    }

    /// The earliest status expiry still pending: the timer sleeps until it.
    pub fn next_status_expiry(&self) -> Result<Option<u64>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT MIN(expires) FROM status WHERE expires IS NOT NULL",
                [],
                |r| r.get::<_, Option<i64>>(0),
            )?
            .map(u))
        })
    }

    pub fn presence_setting(&self, user: &str) -> Result<String> {
        self.read(|c| presence_setting(c, user))
    }

    /// Stores `auto` or `away`; true when it changed.
    pub fn set_presence_setting(&self, user: &str, setting: &str) -> Result<bool> {
        if setting != "auto" && setting != "away" {
            return Err(bad("setting is auto or away"));
        }
        Ok(self
            .write(|t| {
                Ok(t.conn.execute(
                    "UPDATE users SET presence_setting = ?2 WHERE id = ?1 AND presence_setting <> ?2",
                    params![user, setting],
                )? > 0)
            })?
            .value)
    }

    pub fn dnd(&self, user: &str) -> Result<Dnd> {
        let now = self.now_us();
        self.read(|c| dnd_of(c, user, now, true))
    }

    pub fn put_dnd(&self, user: &str, p: PutDnd) -> Result<Committed<Dnd>> {
        self.write(|t| put_dnd(t, user, p))
    }

    pub fn dnd_of_users(
        &self,
        ws: &str,
        viewer: &str,
        ids: &[String],
    ) -> Result<BTreeMap<Id, Dnd>> {
        let now = self.now_us();
        self.read(|c| dnd_many(c, ws, viewer, ids, now))
    }

    pub fn user_groups(&self, ws: &str, viewer: &str) -> Result<Vec<UserGroup>> {
        self.read(|c| user_groups(c, ws, viewer))
    }

    pub fn user_group(&self, ws: &str, viewer: &str, id: &str) -> Result<UserGroup> {
        self.read(|c| {
            ops::require_ws_member(c, ws, viewer)?;
            user_group_for(c, ws, id, viewer)
        })
    }

    pub fn create_user_group(
        &self,
        ws: &str,
        actor: &str,
        req: CreateUserGroup,
        admin_ok: bool,
    ) -> Result<Committed<UserGroup>> {
        self.write(|t| create_user_group(t, ws, actor, req, admin_ok))
    }

    pub fn patch_user_group(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        p: PatchUserGroup,
        admin_ok: bool,
    ) -> Result<Committed<UserGroup>> {
        self.write(|t| patch_user_group(t, ws, actor, id, p, admin_ok))
    }

    pub fn add_user_group_members(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        add: &[Id],
        admin_ok: bool,
    ) -> Result<Committed<UserGroup>> {
        self.write(|t| add_user_group_members(t, ws, actor, id, add, admin_ok))
    }

    pub fn remove_user_group_member(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        user: &str,
        admin_ok: bool,
    ) -> Result<Committed<UserGroup>> {
        self.write(|t| remove_user_group_member(t, ws, actor, id, user, admin_ok))
    }

    pub fn delete_user_group(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| delete_user_group(t, ws, actor, id, admin_ok))
    }

    pub fn set_deactivated(
        &self,
        ws: &str,
        actor: &str,
        target: &str,
        deactivated: bool,
    ) -> Result<Committed<Member>> {
        self.write(|t| set_deactivated(t, ws, actor, target, deactivated))
    }

    pub fn is_deactivated(&self, user: &str) -> Result<bool> {
        self.read(|c| is_deactivated(c, user))
    }

    /// Workspaces the user is in (for presence and sockets).
    pub fn workspaces_of(&self, user: &str) -> Result<Vec<String>> {
        self.read(|c| user_workspaces(c, user))
    }

    /// When `user`'s membership of `ws` ends (a guest with an expiry date).
    pub fn member_expiry(&self, ws: &str, user: &str) -> Result<Option<u64>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT expires FROM memberships WHERE workspace = ?1 AND user = ?2",
                [ws, user],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten()
            .map(|e| e as u64))
        })
    }

    /// Users whose membership of `ws` has run out but is not yet tidied.
    pub fn expired_members(&self, ws: &str) -> Result<std::collections::HashSet<String>> {
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT user FROM memberships WHERE workspace = ?1
                 AND expires IS NOT NULL AND expires <= parla_now()",
            )?;
            Ok(st
                .query_map([ws], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// The guests of `ws`.
    pub fn guest_users(&self, ws: &str) -> Result<std::collections::HashSet<String>> {
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT user FROM memberships WHERE workspace = ?1 AND role = 'guest'",
            )?;
            Ok(st
                .query_map([ws], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Whether anyone has saved the message (so its frames differ per viewer).
    pub fn message_saved_by_anyone(&self, conv: &str, ts: u64) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM saved WHERE conversation = ?1 AND ts = ?2)",
                params![conv, ts as i64],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether `user` is a member of `ws`.
    pub fn is_workspace_member(&self, ws: &str, user: &str) -> Result<bool> {
        self.read(|c| Ok(ops::workspace_role(c, ws, user)?.is_some()))
    }
}
