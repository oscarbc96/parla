//! Administration: roles, the policy object resolved from role and
//! workspace settings, workspace settings, member management, several
//! workspaces in one organisation. Every mutation is one write transaction
//! that appends its events there.

use std::collections::BTreeMap;

use crate::db::{Connection, OptionalExtension, params};
use parla_server_ext::Actor;
use protocol::{
    ConversationKind, CreateConversation, Member, Policies, WebhookAuthor, WorkspaceInfo,
};
use serde_json::{Map, Value, json};

use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, Perms};

/// The roles of a workspace, highest first.
pub const ROLES: [&str; 4] = ["owner", "admin", "member", "guest"];

/// The configurable permissions and their default level: who may do it
/// (`members`, `admins` or `owners`; guests only when a level says so, which
/// none does).
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("create_channel", "members"),
    ("create_private", "members"),
    ("invite", "members"),
    ("invite_workspace", "admins"),
    ("archive", "members"),
    ("manage_user_groups", "admins"),
    ("add_emoji", "members"),
    ("create_webhooks", "admins"),
    ("create_bots", "admins"),
    ("create_workflows", "admins"),
    ("install_integrations", "admins"),
    ("use_broadcast", "members"),
    ("pin", "members"),
    ("set_conversation_retention", "admins"),
];

/// The range of the organisation's session lifetime setting, in hours.
pub const MIN_SESSION_HOURS: u64 = 1;
pub const MAX_SESSION_HOURS: u64 = 2160;

pub const LEVELS: [&str; 3] = ["members", "admins", "owners"];

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn forbidden(m: &str) -> StoreError {
    StoreError::Forbidden(m.into())
}

pub(crate) fn rank(role: &str) -> u8 {
    match role {
        "owner" => 3,
        "admin" => 2,
        "member" => 1,
        _ => 0,
    }
}

fn level_rank(level: &str) -> u8 {
    match level {
        "owners" => 3,
        "admins" => 2,
        _ => 1,
    }
}

fn is_admin_role(role: &str) -> bool {
    rank(role) >= 2
}

// ---------------------------------------------------------------- settings

fn default_level(key: &str) -> &'static str {
    PERMISSIONS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or("admins", |(_, l)| l)
}

pub(crate) fn settings_value(conn: &Connection, ws: &str) -> Result<Value> {
    let json: String = conn
        .query_row(
            "SELECT settings_json FROM workspaces WHERE id = ?1",
            [ws],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("workspace".into()))?;
    Ok(serde_json::from_str(&json).unwrap_or(Value::Null))
}

fn level_of(s: &Value, key: &str) -> String {
    s["permissions"][key]
        .as_str()
        .filter(|l| LEVELS.contains(l))
        .unwrap_or_else(|| default_level(key))
        .to_owned()
}

/// A boolean workspace setting.
/// The workspace's default time zone, when it has one.
pub(crate) fn default_tz(conn: &Connection, ws: &str) -> Result<Option<String>> {
    Ok(settings_value(conn, ws)?["default_tz"]
        .as_str()
        .map(str::to_owned))
}

pub(crate) fn settings_flag(conn: &Connection, ws: &str, key: &str, default: bool) -> Result<bool> {
    Ok(bool_of(&settings_value(conn, ws)?, key, default))
}

fn bool_of(s: &Value, key: &str, default: bool) -> bool {
    s[key].as_bool().unwrap_or(default)
}

fn retention_of(conn: &Connection, ws: &str) -> Result<Option<u32>> {
    Ok(conn
        .query_row(
            "SELECT retention_days FROM workspaces WHERE id = ?1",
            [ws],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
        .map(|d| d.max(0) as u32))
}

/// One of the by-type retention columns (`col` is a literal of this module).
fn type_retention(conn: &Connection, ws: &str, col: &str) -> Result<Option<u32>> {
    Ok(conn
        .query_row(
            &format!("SELECT {col} FROM workspaces WHERE id = ?1"),
            [ws],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
        .map(|d| d.max(0) as u32))
}

/// The `policies` object for a user with `role` under workspace settings `s`.
pub fn compute_policies(role: &str, s: &Value, retention_days: Option<u32>) -> Policies {
    let r = rank(role);
    let mut can: BTreeMap<String, bool> = BTreeMap::new();
    can.insert("post".into(), true);
    can.insert("upload".into(), true);
    can.insert("delete_any".into(), r >= 2);
    can.insert("manage_workspace".into(), r >= 2);
    can.insert("edit_own".into(), bool_of(s, "edit_own", true));
    can.insert("calls".into(), bool_of(s, "calls_enabled", true));
    for (k, _) in PERMISSIONS {
        can.insert((*k).to_owned(), r >= level_rank(&level_of(s, k)));
    }
    Policies {
        can,
        edit_window_s: s["edit_window_minutes"].as_u64().map(|m| m * 60),
        delete_own: Some(bool_of(s, "delete_own", true)),
        retention_days,
        history_days: None,
        external_links: Some("allow".into()),
        extra: BTreeMap::new(),
    }
}

/// The permissions of `can` that administer what belongs to others: the calls
/// count an administrator without the `admin` scope as a member.
const SCOPED_PERMISSIONS: [&str; 3] = [
    "create_webhooks",
    "manage_user_groups",
    "set_conversation_retention",
];

/// What a personal or app token without the `admin` scope is told it may not
/// do, whatever the role: the calls ask it for the scope.
pub fn narrow_token_policies(p: &mut Policies) {
    for key in ["invite_workspace", "manage_workspace"] {
        p.can.insert(key.into(), false);
    }
}

/// [`policies_in`] for a session or token: `can` says what the calls answer to
/// it, so without the `admin` scope (`admin`) an administrator is told a
/// member's right for [`SCOPED_PERMISSIONS`].
pub(crate) fn policies_for(
    conn: &Connection,
    ws: &str,
    role: &str,
    admin: bool,
) -> Result<Policies> {
    let mut p = policies_in(conn, ws, role)?;
    if !admin && is_admin_role(role) {
        let s = settings_value(conn, ws)?;
        for key in SCOPED_PERMISSIONS {
            let member = rank("member") >= level_rank(&level_of(&s, key));
            p.can.insert(key.to_owned(), member);
        }
    }
    Ok(p)
}

/// The policies of a user with `role` in `ws`, from the stored settings.
pub(crate) fn policies_in(conn: &Connection, ws: &str, role: &str) -> Result<Policies> {
    let s = settings_value(conn, ws)?;
    Ok(compute_policies(role, &s, retention_of(conn, ws)?))
}

/// The caller's role when the workspace's level for `key` allows them, else a
/// `403` naming the policy.
pub(crate) fn require_policy(
    conn: &Connection,
    ws: &str,
    user: &str,
    key: &'static str,
) -> Result<String> {
    require_policy_scoped(conn, ws, user, true, key)
}

/// [`require_policy`] for a call that administers besides: without the `admin`
/// scope on the caller's token (`admin`) an administrator counts as a member.
pub(crate) fn require_policy_scoped(
    conn: &Connection,
    ws: &str,
    user: &str,
    admin: bool,
    key: &'static str,
) -> Result<String> {
    let mut role = ops::require_ws_member(conn, ws, user)?;
    if !admin && matches!(role.as_str(), "owner" | "admin") {
        role = "member".into();
    }
    let s = settings_value(conn, ws)?;
    if rank(&role) >= level_rank(&level_of(&s, key)) {
        Ok(role)
    } else {
        Err(StoreError::PolicyForbidden {
            policy: key,
            message: format!("Your role may not do that ({key})."),
        })
    }
}

/// `perms` narrowed or set by the workspace's settings for `user`.
pub(crate) fn refine_perms(
    conn: &Connection,
    ws: &str,
    user: &str,
    perms: &Perms,
) -> Result<Perms> {
    let role = ops::workspace_role(conn, ws, user)?.unwrap_or_default();
    let pol = policies_in(conn, ws, &role)?;
    let mut p = perms.clone();
    p.can_broadcast = pol.can("use_broadcast");
    p.delete_own = pol.delete_own.unwrap_or(true);
    p.edit_own = pol.can("edit_own");
    if let Some(w) = pol.edit_window_s {
        let us = w.saturating_mul(1_000_000);
        p.edit_window_us = Some(p.edit_window_us.map_or(us, |e| e.min(us)));
    }
    Ok(p)
}

/// Whether join and leave system messages are posted.
pub(crate) fn join_leave_messages(conn: &Connection, ws: &str) -> bool {
    settings_value(conn, ws)
        .map(|s| bool_of(&s, "join_leave_messages", true))
        .unwrap_or(true)
}

/// Absolute URL of an uploaded file's content (thumbnail width 64).
pub(crate) fn file_url(conn: &Connection, ws: &str, file: &str) -> Option<String> {
    conn.query_row(
        "SELECT json_extract(json, '$.public_url') FROM file_config WHERE id = 1",
        [],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .map(|base| format!("{base}/v1/workspaces/{ws}/files/{file}/content?w=64"))
}

fn own_file(conn: &Connection, ws: &str, user: &str, file: &str) -> Result<()> {
    let ok: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE id = ?1 AND workspace = ?2 AND uploader = ?3
                       AND deleted = 0 AND state IN ('uploaded', 'attached'))",
        params![file, ws, user],
        |r| r.get(0),
    )?;
    if ok {
        Ok(())
    } else {
        Err(bad("the file must be one of your uploaded files"))
    }
}

/// The webhook's name and icon, for a `webhook` message.
pub(crate) fn fill_webhook(conn: &Connection, w: &mut WebhookAuthor) -> Result<()> {
    let row: Option<(String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT h.name, h.avatar_file, c.workspace FROM webhooks h
             JOIN conversations c ON c.id = h.conversation WHERE h.id = ?1",
            [&w.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((name, avatar, ws)) = row {
        w.name = name;
        w.icon_url = match (avatar, ws) {
            (Some(f), Some(ws)) => file_url(conn, &ws, &f),
            _ => None,
        };
    }
    Ok(())
}

fn default_channels(conn: &Connection, ws: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare(
        "SELECT id FROM conversations WHERE workspace = ?1 AND kind = 'channel'
         AND is_default = 1 AND is_general = 0 AND archived = 0 ORDER BY created, id",
    )?;
    Ok(st
        .query_map([ws], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

fn auth_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM auth_settings WHERE key = ?1",
        [key],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn put_auth_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO auth_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// `GET /settings`: every setting with its default filled in.
pub(crate) fn settings(conn: &Connection, ws: &str, user: &str) -> Result<Value> {
    ops::require_ws_member(conn, ws, user)?;
    let s = settings_value(conn, ws)?;
    let info = ops::workspace_info(conn, ws)?;
    let mut perms = Map::new();
    for (k, _) in PERMISSIONS {
        perms.insert((*k).to_owned(), json!(level_of(&s, k)));
    }
    let domains: Vec<String> = auth_setting(conn, "signup_domains")
        .unwrap_or_default()
        .split(',')
        .map(|d| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
        .collect();
    Ok(json!({
        "name": info.name,
        "icon_url": info.icon_url,
        "description": s["description"].as_str().unwrap_or(""),
        "profile_fields": super::people::defined_fields(conn, ws)?,
        "default_channels": default_channels(conn, ws)?,
        "allowed_email_domains": domains,
        "open_signup": auth_setting(conn, "signup").as_deref() == Some("open"),
        "permissions": perms,
        "edit_own": bool_of(&s, "edit_own", true),
        "delete_own": bool_of(&s, "delete_own", true),
        "edit_window_minutes": s["edit_window_minutes"].as_u64(),
        "retention_days": retention_of(conn, ws)?,
        "retention_public_days": type_retention(conn, ws, "retention_public_days")?,
        "retention_private_days": type_retention(conn, ws, "retention_private_days")?,
        "retention_direct_days": type_retention(conn, ws, "retention_direct_days")?,
        "retention_files_days": type_retention(conn, ws, "retention_files_days")?,
        "display_name_guidelines": bool_of(&s, "display_name_guidelines", false),
        "default_tz": s["default_tz"].as_str(),
        "join_leave_messages": bool_of(&s, "join_leave_messages", true),
        "email_include_text": bool_of(&s, "email_include_text", false),
        "show_phone": bool_of(&s, "show_phone", false),
        "message_seen_enabled": bool_of(&s, "message_seen_enabled", true),
        "app_name_override": bool_of(&s, "app_name_override", true),
        "hide_member_email": bool_of(&s, "hide_member_email", false),
        "manage_channels": s["manage_channels"].as_str().unwrap_or("managers"),
        "suggested_statuses": s["suggested_statuses"].as_array().map_or(json!([]), |_| s["suggested_statuses"].clone()),
        "push_payload": s["push_payload"].as_str().unwrap_or("sender_and_conversation"),
        "public_links": bool_of(&s, "public_links", false),
        "email_posting": super::email_posting::policy_of(conn, ws)?,
        "member_templates": bool_of(&s, "member_templates", false),
        "member_analytics": bool_of(&s, "member_analytics", true),
        "file_content_search": bool_of(&s, "file_content_search", true),
        "app_user_tokens": s["app_user_tokens"].as_str().unwrap_or("members"),
        "calls_enabled": bool_of(&s, "calls_enabled", true),
        "call_guest_links": s["call_guest_links"].as_str().unwrap_or("members"),
        "call_guest_screen": bool_of(&s, "call_guest_screen", true),
        "call_webinars": s["call_webinars"].as_str().unwrap_or("managers"),
        "display_real_names": bool_of(&s, "display_real_names", false),
        "members_edit_names": bool_of(&s, "members_edit_names", true),
        "members_edit_email": bool_of(&s, "members_edit_email", true),
    }))
}

/// The workspace's suggested statuses: at most 20 of `{ emoji, text,
/// expires_in_minutes? }`, the expiry (1 to 525600 minutes) being the default
/// a client offers when the person picks the suggestion.
fn suggested_statuses(v: &Value) -> Result<Value> {
    let items = v
        .as_array()
        .ok_or_else(|| bad("suggested_statuses must be a list"))?;
    if items.len() > 20 {
        return Err(bad("at most 20 suggested statuses"));
    }
    let mut out = vec![];
    for it in items {
        let emoji = it["emoji"].as_str().unwrap_or("");
        let text = it["text"].as_str().unwrap_or("").trim();
        let ok = emoji.len() <= 64
            && !emoji.chars().any(char::is_control)
            && !text.is_empty()
            && text.chars().count() <= 100
            && !text.chars().any(char::is_control);
        if !ok {
            return Err(bad(
                "a suggested status has an emoji (at most 64 bytes) and a text of 1 to 100 characters",
            ));
        }
        let mut o = json!({ "emoji": emoji, "text": text });
        match &it["expires_in_minutes"] {
            Value::Null => {}
            Value::Number(n) => match n.as_u64() {
                Some(m) if (1..=525_600).contains(&m) => o["expires_in_minutes"] = json!(m),
                _ => return Err(bad("expires_in_minutes is 1 to 525600")),
            },
            _ => return Err(bad("expires_in_minutes is a number")),
        }
        out.push(o);
    }
    Ok(Value::Array(out))
}

fn valid_domain(d: &str) -> bool {
    d.len() <= 253
        && d.contains('.')
        && !d.starts_with(['.', '-'])
        && !d.ends_with(['.', '-'])
        && d.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

pub(crate) fn require_admin(conn: &Connection, ws: &str, user: &str) -> Result<String> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if is_admin_role(&role) {
        Ok(role)
    } else {
        Err(forbidden("only an admin may do that"))
    }
}

pub(crate) fn patch_settings(tx: &mut Tx, ws: &str, actor: &str, patch: &Value) -> Result<Value> {
    require_admin(tx.conn, ws, actor)?;
    let Some(obj) = patch.as_object() else {
        return Err(bad("the body must be an object"));
    };
    let events_before = tx.events.len();
    let view_before = settings(tx.conn, ws, actor)?;
    // Name and profile fields keep their own rules.
    let name = match obj.get("name") {
        None => None,
        Some(Value::String(n)) => Some(n.clone()),
        Some(_) => return Err(bad("name must be a string")),
    };
    let fields = match obj.get("profile_fields") {
        None => None,
        Some(v) => Some(
            serde_json::from_value(v.clone()).map_err(|_| bad("profile_fields is not valid"))?,
        ),
    };
    super::people::patch_settings(tx, ws, actor, name.as_deref(), fields)?;
    let mut s = settings_value(tx.conn, ws)?;
    if !s.is_object() {
        s = json!({});
    }
    let before = (
        s["permissions"].clone(),
        s["edit_own"].clone(),
        s["delete_own"].clone(),
        s["edit_window_minutes"].clone(),
        retention_of(tx.conn, ws)?,
        bool_of(&s, "calls_enabled", true),
    );
    let mut ws_changed = false;
    for (k, v) in obj {
        match k.as_str() {
            "description" => {
                let d = v
                    .as_str()
                    .ok_or_else(|| bad("description must be a string"))?;
                if d.chars().count() > 1000 {
                    return Err(bad("description is at most 1000 characters"));
                }
                if s["description"].as_str().unwrap_or("") != d {
                    ws_changed = true;
                }
                s["description"] = json!(d);
            }
            "icon_file" => {
                match v {
                    Value::Null => {
                        tx.conn.execute(
                            "UPDATE workspaces SET icon_file = NULL WHERE id = ?1",
                            [ws],
                        )?;
                    }
                    Value::String(f) => {
                        own_file(tx.conn, ws, actor, f)?;
                        tx.conn.execute(
                            "UPDATE workspaces SET icon_file = ?2 WHERE id = ?1",
                            [ws, f],
                        )?;
                    }
                    _ => return Err(bad("icon_file must be a file id or null")),
                }
                ws_changed = true;
            }
            "default_channels" => {
                let ids: Vec<String> = serde_json::from_value(v.clone())
                    .map_err(|_| bad("default_channels must be a list of ids"))?;
                if ids.len() > 50 {
                    return Err(bad("at most 50 default channels"));
                }
                for id in &ids {
                    let row = ops::conv_row(tx.conn, ws, id)
                        .map_err(|_| bad("default_channels holds an unknown conversation"))?;
                    if row.kind != "channel" || row.archived {
                        return Err(bad("default channels are public channels in use"));
                    }
                }
                tx.conn.execute(
                    "UPDATE conversations SET is_default = 0 WHERE workspace = ?1 AND is_general = 0",
                    [ws],
                )?;
                for id in &ids {
                    tx.conn.execute(
                        "UPDATE conversations SET is_default = 1 WHERE id = ?1",
                        [id],
                    )?;
                }
            }
            "allowed_email_domains" => {
                let ds: Vec<String> = serde_json::from_value(v.clone())
                    .map_err(|_| bad("allowed_email_domains must be a list of domains"))?;
                let ds: Vec<String> = ds.iter().map(|d| d.trim().to_lowercase()).collect();
                if ds.len() > 50 || ds.iter().any(|d| !valid_domain(d)) {
                    return Err(bad("allowed_email_domains holds an invalid domain"));
                }
                put_auth_setting(tx.conn, "signup_domains", &ds.join(","))?;
            }
            "open_signup" => {
                let b = v
                    .as_bool()
                    .ok_or_else(|| bad("open_signup must be a boolean"))?;
                put_auth_setting(tx.conn, "signup", if b { "open" } else { "closed" })?;
            }
            "permissions" => {
                let m = v
                    .as_object()
                    .ok_or_else(|| bad("permissions must be an object"))?;
                let mut cur = s["permissions"].as_object().cloned().unwrap_or_default();
                for (pk, pv) in m {
                    if !PERMISSIONS.iter().any(|(k, _)| k == pk) {
                        return Err(bad("permissions holds an unknown key"));
                    }
                    match pv.as_str() {
                        Some(l) if LEVELS.contains(&l) => {
                            cur.insert(pk.clone(), json!(l));
                        }
                        _ => return Err(bad("a permission is members, admins or owners")),
                    }
                }
                s["permissions"] = Value::Object(cur);
            }
            "edit_own"
            | "delete_own"
            | "display_name_guidelines"
            | "join_leave_messages"
            | "public_links"
            | "member_templates"
            | "member_analytics"
            | "file_content_search"
            | "show_phone"
            | "hide_member_email"
            | "email_include_text"
            | "message_seen_enabled"
            | "calls_enabled"
            | "call_guest_screen"
            | "display_real_names"
            | "members_edit_names"
            | "members_edit_email"
            | "app_name_override" => {
                let b = v.as_bool().ok_or_else(|| bad("a flag must be a boolean"))?;
                if k == "calls_enabled" && !b && bool_of(&s, "calls_enabled", true) {
                    // The running calls end with the switch.
                    super::calls::end_active(tx, ws, None)?;
                }
                s[k.as_str()] = json!(b);
                if k == "member_analytics" && !b {
                    // Per-member rows are not kept once the level is off.
                    tx.conn
                        .execute("DELETE FROM analytics_members WHERE workspace = ?1", [ws])?;
                }
                if k == "file_content_search" {
                    if b {
                        // The files that were not read while it was off are
                        // queued by the next housekeeping run, due now.
                        super::jobs::arm(
                            tx.conn,
                            "hk_file_text",
                            tx.now,
                            &json!({}),
                            "hk_file_text",
                        )?;
                        tx.arm_job();
                    } else {
                        super::file_text::purge_workspace(tx, ws)?;
                    }
                }
            }
            "suggested_statuses" => s["suggested_statuses"] = suggested_statuses(v)?,
            "manage_channels" => match v.as_str() {
                Some(p @ ("managers" | "admins")) => s["manage_channels"] = json!(p),
                _ => return Err(bad("manage_channels is managers or admins")),
            },
            "email_posting" => match v.as_str() {
                Some(p @ ("off" | "admins" | "members")) => s["email_posting"] = json!(p),
                _ => return Err(bad("email_posting is off, admins or members")),
            },
            "call_webinars" => match v.as_str() {
                Some(p @ ("off" | "admins" | "managers" | "members")) => {
                    s["call_webinars"] = json!(p);
                }
                _ => return Err(bad("call_webinars is off, admins, managers or members")),
            },
            "call_guest_links" => match v.as_str() {
                Some(p @ ("off" | "admins" | "members")) => s["call_guest_links"] = json!(p),
                _ => return Err(bad("call_guest_links is off, admins or members")),
            },
            "app_user_tokens" => match v.as_str() {
                Some(p @ ("members" | "approved" | "off")) => s["app_user_tokens"] = json!(p),
                _ => return Err(bad("app_user_tokens is members, approved or off")),
            },
            "email_code_sign_in" => {
                return Err(bad(
                    "email_code_sign_in is an organisation setting (PATCH /admin/org)",
                ));
            }
            "push_payload" => match v.as_str() {
                Some(p @ ("full" | "sender_and_conversation" | "minimal")) => {
                    s["push_payload"] = json!(p)
                }
                _ => {
                    return Err(bad(
                        "push_payload is full, sender_and_conversation or minimal",
                    ));
                }
            },
            "edit_window_minutes" => match v {
                Value::Null => s["edit_window_minutes"] = Value::Null,
                Value::Number(n) => match n.as_u64() {
                    Some(m) if (1..=525_600).contains(&m) => s["edit_window_minutes"] = json!(m),
                    _ => return Err(bad("edit_window_minutes is 1 to 525600 or null")),
                },
                _ => return Err(bad("edit_window_minutes is a number or null")),
            },
            "retention_days" => match v {
                Value::Null => {
                    tx.conn.execute(
                        "UPDATE workspaces SET retention_days = NULL WHERE id = ?1",
                        [ws],
                    )?;
                }
                Value::Number(n) => match n.as_u64() {
                    Some(d) if (1..=36_500).contains(&d) => {
                        tx.conn.execute(
                            "UPDATE workspaces SET retention_days = ?2 WHERE id = ?1",
                            params![ws, d as i64],
                        )?;
                    }
                    _ => return Err(bad("retention_days is 1 to 36500 or null")),
                },
                _ => return Err(bad("retention_days is a number or null")),
            },
            "retention_public_days"
            | "retention_private_days"
            | "retention_direct_days"
            | "retention_files_days" => {
                let col = k.as_str();
                let days = match v {
                    Value::Null => None,
                    Value::Number(n) => match n.as_u64() {
                        Some(d) if (1..=36_500).contains(&d) => Some(d as i64),
                        _ => return Err(bad(&format!("{col} is 1 to 36500 or null"))),
                    },
                    _ => return Err(bad(&format!("{col} is a number or null"))),
                };
                // `col` is one of the four names matched above.
                tx.conn.execute(
                    &format!("UPDATE workspaces SET {col} = ?2 WHERE id = ?1"),
                    params![ws, days],
                )?;
            }
            "default_tz" => match v {
                Value::Null => s["default_tz"] = Value::Null,
                Value::String(z) if super::valid_tz(z) => s["default_tz"] = json!(z),
                _ => return Err(bad("default_tz is an IANA time zone name or null")),
            },
            _ => {}
        }
    }
    tx.conn.execute(
        "UPDATE workspaces SET settings_json = ?2 WHERE id = ?1",
        params![ws, s.to_string()],
    )?;
    let after = (
        s["permissions"].clone(),
        s["edit_own"].clone(),
        s["delete_own"].clone(),
        s["edit_window_minutes"].clone(),
        retention_of(tx.conn, ws)?,
        bool_of(&s, "calls_enabled", true),
    );
    let named = tx.events.len() > events_before;
    if ws_changed && !named {
        tx.emit(
            ws,
            None,
            Audience::Workspace,
            "workspace_updated",
            json!({}),
        )?;
    }
    if before != after {
        tx.emit(ws, None, Audience::Workspace, "policies_changed", json!({}))?;
    }
    let view = settings(tx.conn, ws, actor)?;
    tx.record_settings(actor, Some(ws), &view_before, &view)?;
    Ok(view)
}

// ---------------------------------------------------------------- primary owner and roles

/// The workspace's primary owner: the recorded one while still an owner,
/// else the earliest-joined owner.
pub(crate) fn primary_owner(conn: &Connection, ws: &str) -> Result<Option<String>> {
    // A deleted workspace keeps its members aside until a restore.
    let table = if ops::workspace_is_deleted(conn, ws)? {
        "deleted_memberships"
    } else {
        "memberships"
    };
    let rec: Option<String> = conn
        .query_row(
            "SELECT primary_owner FROM workspaces WHERE id = ?1",
            [ws],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if let Some(p) = rec {
        let role: Option<String> = conn
            .query_row(
                &format!(
                    "SELECT role FROM {table} WHERE workspace = ?1 AND user = ?2
                     AND (expires IS NULL OR expires > parla_now())"
                ),
                [ws, p.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        if role.as_deref() == Some("owner") {
            return Ok(Some(p));
        }
    }
    Ok(conn
        .query_row(
            &format!(
                "SELECT user FROM {table} WHERE workspace = ?1 AND role = 'owner'
                 AND (expires IS NULL OR expires > parla_now()) ORDER BY joined, user LIMIT 1"
            ),
            [ws],
            |r| r.get(0),
        )
        .optional()?)
}

fn changed_member(tx: &mut Tx, ws: &str, user: &str, policies: bool) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "member_updated",
        json!({ "user": user }),
    )?;
    if policies {
        tx.emit(
            ws,
            None,
            Audience::User(user.to_owned()),
            "policies_changed",
            json!({}),
        )?;
    }
    Ok(())
}

/// A request to change a member: any field may be absent.
#[derive(Debug, Default)]
pub struct MemberChange {
    pub role: Option<String>,
    /// `Some(None)` clears the guest expiry.
    pub guest_expires: Option<Option<u64>>,
    /// `single` or `multi` for a guest (only an admin converts).
    pub guest_kind: Option<String>,
    pub deactivated: Option<bool>,
    pub display_name: Option<String>,
    pub real_name: Option<String>,
    pub title: Option<String>,
    pub pronouns: Option<String>,
    pub phone: Option<String>,
    /// A new address, already lower-cased; stored as pending when `email_pending`.
    pub email: Option<String>,
    /// A mailer will ask the owner of the new address to confirm.
    pub email_pending: bool,
}

/// What an address change needs the caller to do afterwards.
#[derive(Debug, Default, Clone)]
pub struct EmailChange {
    pub old: Option<String>,
    pub new: String,
    pub pending: bool,
}

pub(crate) fn change_member(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    target: &str,
    ch: MemberChange,
) -> Result<Member> {
    let actor_role = require_admin(tx.conn, ws, actor)?;
    let target_role = ops::workspace_role(tx.conn, ws, target)?
        .ok_or_else(|| StoreError::NotFound("member".into()))?;
    let primary = primary_owner(tx.conn, ws)?;
    let edits_profile = ch.display_name.is_some()
        || ch.real_name.is_some()
        || ch.title.is_some()
        || ch.pronouns.is_some()
        || ch.phone.is_some()
        || ch.email.is_some();
    // Editing the account (profile fields, address) of someone else follows the
    // rule for account-wide actions; a role or guest setting reaches only this
    // workspace, so only the ranks here count.
    if actor != target {
        if edits_profile {
            super::account_controls::require_account_action(tx.conn, ws, actor, target)?;
        } else if ch.guest_expires.is_some()
            || ch.guest_kind.is_some()
            || ch.role.as_ref().is_some_and(|r| *r != target_role)
        {
            super::account_controls::require_ws_action(tx.conn, ws, actor, target)?;
        }
    }
    if let Some(new_role) = &ch.role
        && *new_role != target_role
    {
        if !ROLES.contains(&new_role.as_str()) {
            return Err(bad("role is owner, admin, member or guest"));
        }
        if matches!(new_role.as_str(), "owner" | "admin")
            && super::automation::is_bot(tx.conn, target)?
        {
            return Err(bad("a bot cannot be an admin or an owner"));
        }
        if primary.as_deref() == Some(target) {
            return Err(forbidden(
                "the primary owner cannot be demoted; transfer ownership first",
            ));
        }
        if actor_role == "admin" {
            let plain = |r: &str| matches!(r, "member" | "guest");
            if !plain(&target_role) || !plain(new_role) {
                return Err(forbidden("only an owner may change admins and owners"));
            }
        } else if (new_role == "owner" || target_role == "owner")
            && primary.as_deref() != Some(actor)
        {
            return Err(forbidden("only the primary owner may change owners"));
        }
        tx.conn.execute(
            "UPDATE memberships SET role = ?3, expires = NULL, guest_kind = 'multi', guest_conv = NULL
             WHERE workspace = ?1 AND user = ?2",
            params![ws, target, new_role],
        )?;
        record_role(tx, ws, actor, target, &target_role, new_role)?;
        if new_role == "guest" {
            // A guest manages nothing.
            let managed: Vec<(String, String)> = {
                let mut st = tx.conn.prepare(
                    "SELECT c.id, c.kind FROM conversation_members m
                     JOIN conversations c ON c.id = m.conversation
                     WHERE m.user = ?1 AND m.role = 'manager' AND c.workspace = ?2",
                )?;
                st.query_map(params![target, ws], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for (conv, kind) in managed {
                tx.conn.execute(
                    "UPDATE conversation_members SET role = 'member' WHERE conversation = ?1 AND user = ?2",
                    params![conv, target],
                )?;
                super::convs::changed_conversation(tx, ws, &conv, &kind)?;
                super::convs::record_role(tx, ws, actor, &conv, target, "manager", "member")?;
            }
        }
    }
    if let Some(exp) = ch.guest_expires {
        let role = ops::workspace_role(tx.conn, ws, target)?.unwrap_or_default();
        if let Some(e) = exp {
            if role != "guest" {
                return Err(bad("only a guest can have an expiry date"));
            }
            if e <= tx.now {
                return Err(bad("guest_expires must be in the future"));
            }
        }
        let old: Option<i64> = tx.conn.query_row(
            "SELECT expires FROM memberships WHERE workspace = ?1 AND user = ?2",
            [ws, target],
            |r| r.get(0),
        )?;
        tx.conn.execute(
            "UPDATE memberships SET expires = ?3 WHERE workspace = ?1 AND user = ?2",
            params![ws, target, exp.map(i)],
        )?;
        arm_guest_expiry(tx, ws, target, exp)?;
        if old != exp.map(i) {
            let member = ("member", target);
            tx.record_admin("member.guest_expiry_changed", actor, Some(ws), member, &[])?;
        }
    }
    if let Some(kind) = &ch.guest_kind {
        let role = ops::workspace_role(tx.conn, ws, target)?.unwrap_or_default();
        if role != "guest" || !matches!(kind.as_str(), "single" | "multi") {
            return Err(bad(
                "guest_kind is single or multi, and only a guest has one",
            ));
        }
        let conv = if kind == "single" {
            let mine: Vec<String> = {
                let mut st = tx.conn.prepare(
                    "SELECT cm.conversation FROM conversation_members cm
                     JOIN conversations c ON c.id = cm.conversation
                     WHERE cm.user = ?1 AND c.workspace = ?2 ORDER BY cm.conversation LIMIT 2",
                )?;
                st.query_map(params![target, ws], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            if mine.len() > 1 {
                return Err(StoreError::Conflict(
                    "the guest is in several conversations; remove them from all but one first"
                        .into(),
                ));
            }
            mine.into_iter().next()
        } else {
            None
        };
        let old: String = tx.conn.query_row(
            "SELECT guest_kind FROM memberships WHERE workspace = ?1 AND user = ?2",
            [ws, target],
            |r| r.get(0),
        )?;
        tx.conn.execute(
            "UPDATE memberships SET guest_kind = ?3, guest_conv = ?4
             WHERE workspace = ?1 AND user = ?2",
            params![ws, target, kind, conv],
        )?;
        if old != *kind {
            tx.record_admin(
                "member.guest_kind_changed",
                actor,
                Some(ws),
                ("member", target),
                &[("old_kind", &old), ("new_kind", kind)],
            )?;
        }
    }
    if edits_profile {
        let plain = |r: &str| matches!(r, "member" | "guest");
        if actor_role == "admin" && !plain(&target_role) {
            return Err(forbidden("only an owner may edit admins and owners"));
        }
        for (col, v, max) in [
            ("display_name", &ch.display_name, 100usize),
            ("real_name", &ch.real_name, 100),
            ("title", &ch.title, 100),
            ("pronouns", &ch.pronouns, 40),
        ] {
            if let Some(s) = v {
                if s.chars().count() > max || s.chars().any(char::is_control) {
                    return Err(bad("a profile field is too long or has control characters"));
                }
                let s = s.trim();
                if col == "display_name" && s.is_empty() {
                    return Err(bad("display_name must not be empty"));
                }
                let val = (!s.is_empty()).then_some(s);
                tx.conn.execute(
                    &format!("UPDATE users SET {col} = ?2 WHERE id = ?1"),
                    params![target, val],
                )?;
            }
        }
        if let Some(p) = &ch.phone {
            let p = p.trim();
            if !p.is_empty() {
                super::people::check_phone(p)?;
            }
            tx.conn.execute(
                "UPDATE users SET phone = ?2 WHERE id = ?1",
                params![target, (!p.is_empty()).then_some(p)],
            )?;
        }
        if let Some(e) = &ch.email {
            // An address is changed only with mail configured, so the new
            // address confirms it and the old one is told.
            if !ch.email_pending {
                return Err(bad(
                    "changing an address needs the server to send mail (to confirm it)",
                ));
            }
            // Who may change another person's address is decided above, with the
            // other organisation-wide actions.
            let taken: bool = tx.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE lower(email) = ?1 AND id <> ?2)",
                params![e, target],
                |r| r.get(0),
            )?;
            if taken {
                return Err(StoreError::Conflict("that email address is in use".into()));
            }
            if ch.email_pending {
                tx.conn.execute(
                    "UPDATE users SET pending_email = ?2 WHERE id = ?1",
                    params![target, e],
                )?;
            } else {
                tx.conn.execute(
                    "UPDATE users SET email = ?2, pending_email = NULL WHERE id = ?1",
                    params![target, e],
                )?;
            }
        }
    }
    if let Some(d) = ch.deactivated {
        super::people::set_deactivated(tx, ws, actor, target, d)?;
    }
    changed_member(tx, ws, target, ch.role.is_some())?;
    ops::member(tx.conn, ws, target)?.ok_or_else(|| StoreError::NotFound("member".into()))
}

/// The record of a member whose workspace role changed.
fn record_role(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    target: &str,
    old: &str,
    new: &str,
) -> Result<()> {
    tx.record_admin(
        "member.role_changed",
        actor,
        Some(ws),
        ("member", target),
        &[("old_role", old), ("new_role", new)],
    )
}

pub(crate) fn transfer_ownership(tx: &mut Tx, ws: &str, actor: &str, target: &str) -> Result<()> {
    let role = ops::require_ws_member(tx.conn, ws, actor)?;
    if role != "owner" || primary_owner(tx.conn, ws)?.as_deref() != Some(actor) {
        return Err(forbidden("only the primary owner may transfer ownership"));
    }
    if actor == target {
        return Err(bad("choose another member"));
    }
    let trole = ops::workspace_role(tx.conn, ws, target)?
        .ok_or_else(|| StoreError::NotFound("member".into()))?;
    if trole == "guest" || super::people::is_deactivated(tx.conn, target)? {
        return Err(bad("ownership goes to an active member who is not a guest"));
    }
    tx.conn.execute(
        "UPDATE memberships SET role = 'owner' WHERE workspace = ?1 AND user = ?2",
        [ws, target],
    )?;
    tx.conn.execute(
        "UPDATE workspaces SET primary_owner = ?2 WHERE id = ?1",
        [ws, target],
    )?;
    changed_member(tx, ws, target, true)?;
    changed_member(tx, ws, actor, false)?;
    if trole != "owner" {
        record_role(tx, ws, actor, target, &trole, "owner")?;
    }
    tx.record_admin(
        "workspace.ownership_transferred",
        actor,
        Some(ws),
        ("member", target),
        &[],
    )
}

/// Drops `target` from the workspace: conversations, user groups, membership.
pub(crate) fn drop_from_workspace(tx: &mut Tx, ws: &str, target: &str) -> Result<()> {
    let convs: Vec<String> = {
        let mut st = tx.conn.prepare(
            "SELECT cm.conversation FROM conversation_members cm
             JOIN conversations c ON c.id = cm.conversation
             WHERE c.workspace = ?1 AND cm.user = ?2",
        )?;
        st.query_map([ws, target], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for c in &convs {
        tx.conn.execute(
            "DELETE FROM conversation_members WHERE conversation = ?1 AND user = ?2",
            [c, target],
        )?;
        // Apps in the conversation hear that the person left it, as when
        // they leave or are removed from it by hand.
        super::app_events::emit(tx, ws, Some(c), "member_left", json!({ "user": target }))?;
    }
    tx.conn.execute(
        "DELETE FROM user_group_members WHERE user = ?2
         AND \"group\" IN (SELECT id FROM user_groups WHERE workspace = ?1)",
        [ws, target],
    )?;
    tx.conn.execute(
        "DELETE FROM memberships WHERE workspace = ?1 AND user = ?2",
        [ws, target],
    )?;
    // Their profile field values of this workspace go with the membership.
    tx.conn.execute(
        "DELETE FROM user_field_values WHERE workspace = ?1 AND user = ?2",
        [ws, target],
    )?;
    // Their push devices of this workspace go, with the pushes queued for them.
    let pushed: Vec<String> = {
        let mut st = tx
            .conn
            .prepare("SELECT id FROM push_devices WHERE workspace = ?1 AND user = ?2")?;
        st.query_map([ws, target], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for d in pushed {
        tx.conn
            .execute("DELETE FROM push_devices WHERE id = ?1", [&d])?;
        super::jobs::disarm_prefix(tx.conn, &format!("push:{d}:"))?;
    }
    // Bots do not outlive the person who owns them.
    super::automation::retire_bots_of(tx, Some(ws), target)?;
    for c in &convs {
        tx.emit(
            ws,
            Some(c),
            Audience::Conversation,
            "conversation_updated",
            json!({ "conversation": c }),
        )?;
    }
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "member_updated",
        json!({ "user": target }),
    )?;
    Ok(())
}

pub(crate) fn remove_from_workspace(
    tx: &mut Tx,
    ws: &str,
    actor: &str,
    target: &str,
) -> Result<()> {
    let actor_role = require_admin(tx.conn, ws, actor)?;
    let trole = ops::workspace_role(tx.conn, ws, target)?
        .ok_or_else(|| StoreError::NotFound("member".into()))?;
    if actor == target {
        return Err(bad("use leave to leave a workspace"));
    }
    let primary = primary_owner(tx.conn, ws)?;
    if primary.as_deref() == Some(target) {
        return Err(forbidden("the primary owner cannot be removed"));
    }
    // A removal reaches only this workspace: ranks elsewhere do not matter.
    super::account_controls::require_ws_action(tx.conn, ws, actor, target)?;
    if actor_role == "admin" && !matches!(trole.as_str(), "member" | "guest") {
        return Err(forbidden("only an owner may remove admins and owners"));
    }
    if trole == "owner" && primary.as_deref() != Some(actor) {
        return Err(forbidden("only the primary owner may remove owners"));
    }
    // Removing an organisation owner from their last workspace would end all
    // their access: nobody does that to them (their role may still change).
    if super::admin::is_org_owner(tx.conn, target)? {
        let n: i64 = tx.conn.query_row(
            "SELECT COUNT(*) FROM memberships WHERE user = ?1",
            [target],
            |r| r.get(0),
        )?;
        if n <= 1 {
            return Err(forbidden(
                "an organisation owner is not removed from their last workspace",
            ));
        }
    }
    drop_from_workspace(tx, ws, target)?;
    // Someone removed from their last workspace has no use for their
    // sessions and tokens: they end here, the account itself stays.
    super::account_controls::end_access_if_unplaced(tx, target, actor)?;
    tx.record_admin("member.removed", actor, Some(ws), ("member", target), &[])
}

pub(crate) fn leave_workspace(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    let role = ops::require_ws_member(tx.conn, ws, user)?;
    if role == "owner" {
        let others: i64 = tx.conn.query_row(
            "SELECT COUNT(*) FROM memberships WHERE workspace = ?1 AND role = 'owner' AND user <> ?2",
            [ws, user],
            |r| r.get(0),
        )?;
        if others == 0 {
            return Err(StoreError::Conflict(
                "the last owner cannot leave; transfer ownership or delete the workspace".into(),
            ));
        }
        if primary_owner(tx.conn, ws)?.as_deref() == Some(user) {
            return Err(StoreError::Conflict(
                "the primary owner cannot leave; transfer ownership first".into(),
            ));
        }
    }
    drop_from_workspace(tx, ws, user)?;
    // Leaving the last workspace ends sessions and tokens like a removal.
    super::account_controls::end_access_if_unplaced(tx, user, user)?;
    tx.record_admin("member.left", user, Some(ws), ("member", user), &[])
}

/// The job kind that ends a guest account at its end date.
pub const KIND_GUEST_EXPIRE: &str = "guest_expire";

fn guest_expiry_key(ws: &str, user: &str) -> String {
    format!("guest_expire:{ws}:{user}")
}

/// Arms the job that removes the guest `user` of `ws` at `end` (cancels it for
/// `None`): the account ends at the date although nobody asks for anything.
pub(crate) fn arm_guest_expiry(tx: &mut Tx, ws: &str, user: &str, end: Option<u64>) -> Result<()> {
    let key = guest_expiry_key(ws, user);
    match end {
        Some(at) => {
            super::jobs::arm(
                tx.conn,
                KIND_GUEST_EXPIRE,
                at,
                &json!({ "workspace": ws, "user": user }),
                &key,
            )?;
            tx.arm_job();
        }
        None => super::jobs::disarm(tx.conn, &key)?,
    }
    Ok(())
}

/// Drops a guest whose end date has come, and records it as the server's own
/// doing.
fn expire_guest(tx: &mut Tx, ws: &str, user: &str) -> Result<()> {
    drop_from_workspace(tx, ws, user)?;
    tx.record(super::actions::only_ids(super::actions::admin_action(
        "member.expired",
        Actor::System,
        Some(ws),
        ("member", user),
        &[],
    )))?;
    Ok(())
}

/// The job: removes the guest from the workspace when their end date has come
/// (a stale job, for a person who was made a member or got a later date, does
/// nothing).
pub(crate) fn fire_guest_expiry(tx: &mut Tx, ws: &str, user: &str) -> Result<bool> {
    let due: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM memberships WHERE workspace = ?1 AND user = ?2
         AND role = 'guest' AND expires IS NOT NULL AND expires <= ?3)",
        params![ws, user, i(tx.now)],
        |r| r.get(0),
    )?;
    if !due {
        return Ok(false);
    }
    expire_guest(tx, ws, user)?;
    super::account_controls::end_access_if_unplaced(tx, user, "system")?;
    Ok(true)
}

/// Removes guests whose expiry has passed (lazily, on administration calls).
pub(crate) fn sweep_guests(tx: &mut Tx, ws: &str) -> Result<usize> {
    let ids: Vec<String> = {
        let mut st = tx.conn.prepare(
            "SELECT user FROM memberships WHERE workspace = ?1 AND role = 'guest'
             AND expires IS NOT NULL AND expires <= ?2",
        )?;
        st.query_map(params![ws, i(tx.now)], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for id in &ids {
        expire_guest(tx, ws, id)?;
        super::account_controls::end_access_if_unplaced(tx, id, "system")?;
    }
    Ok(ids.len())
}

/// Removes the guest memberships of one person whose expiry has passed, in
/// every workspace, and ends their access when that leaves them in none.
/// Returns whether the person is in no workspace afterwards.
pub(crate) fn sweep_guest_of(tx: &mut Tx, user: &str) -> Result<bool> {
    let spaces: Vec<String> = {
        let mut st = tx.conn.prepare(
            "SELECT workspace FROM memberships WHERE user = ?1 AND role = 'guest'
             AND expires IS NOT NULL AND expires <= ?2",
        )?;
        st.query_map(params![user, i(tx.now)], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for ws in &spaces {
        expire_guest(tx, ws, user)?;
    }
    super::account_controls::end_access_if_unplaced(tx, user, "system")
}

/// A user who is no longer in the workspace, as a deleted member (for the
/// `member_updated` event of a removal).
pub(crate) fn removed_member(conn: &Connection, user: &str) -> Result<Option<Member>> {
    let u = match ops::get_user(conn, user) {
        Ok(u) => u,
        Err(StoreError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(Some(Member {
        id: u.id,
        handle: u.handle,
        display_name: u.display_name,
        real_name: u.real_name,
        avatar_url: None,
        is_bot: u.is_bot,
        deleted: true,
        role: "member".into(),
        status: None,
        tz: u.tz,
        in_call: false,
    }))
}

// ---------------------------------------------------------------- member list

#[derive(Debug, Default)]
pub struct MemberFilter {
    pub role: Option<String>,
    /// `active` or `deactivated`.
    pub status: Option<String>,
    pub query: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[allow(clippy::type_complexity)]
fn list_members(
    conn: &Connection,
    ws: &str,
    actor: &str,
    f: &MemberFilter,
) -> Result<(Vec<Value>, Option<String>)> {
    require_admin(conn, ws, actor)?;
    let limit = f.limit.unwrap_or(50).clamp(1, 200) as usize;
    let mut sql = String::from(
        "SELECT u.id, u.handle, u.display_name, u.email, m.role, u.deactivated, m.joined, m.expires,
                m.guest_kind
         FROM memberships m JOIN users u ON u.id = m.user WHERE m.workspace = ?1",
    );
    let mut args: Vec<rusqlite::types::Value> = vec![ws.to_owned().into()];
    if let Some(r) = &f.role {
        if !ROLES.contains(&r.as_str()) {
            return Err(bad("role is owner, admin, member or guest"));
        }
        args.push(r.clone().into());
        sql.push_str(&format!(" AND m.role = ?{}", args.len()));
    }
    match f.status.as_deref() {
        None => {}
        Some("active") => sql.push_str(" AND u.deactivated = 0"),
        Some("deactivated") => sql.push_str(" AND u.deactivated = 1"),
        Some(_) => return Err(bad("status is active or deactivated")),
    }
    if let Some(q) = f.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        args.push(format!("%{}%", like_escape(&q.to_lowercase())).into());
        let n = args.len();
        sql.push_str(&format!(
            " AND (lower(u.handle) LIKE ?{n} ESCAPE '\\' OR lower(u.display_name) LIKE ?{n} ESCAPE '\\'
              OR lower(COALESCE(u.email, '')) LIKE ?{n} ESCAPE '\\')"
        ));
    }
    if let Some(c) = &f.cursor {
        let (j, id) = c.split_once(':').ok_or_else(|| bad("invalid cursor"))?;
        let j: i64 = j.parse().map_err(|_| bad("invalid cursor"))?;
        args.push(j.into());
        args.push(id.to_owned().into());
        let n = args.len();
        sql.push_str(&format!(" AND (m.joined, u.id) > (?{}, ?{n})", n - 1));
    }
    args.push((limit as i64 + 1).into());
    sql.push_str(&format!(" ORDER BY m.joined, u.id LIMIT ?{}", args.len()));
    let mut st = conn.prepare(&sql)?;
    let rows: Vec<(
        String,
        String,
        String,
        Option<String>,
        String,
        bool,
        i64,
        Option<i64>,
        String,
    )> = st
        .query_map(crate::db::params_from_iter(args), |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let primary = primary_owner(conn, ws)?;
    let more = rows.len() > limit;
    let mut next = None;
    let mut items = vec![];
    for (id, handle, name, email, role, off, joined, exp, kind) in rows.into_iter().take(limit) {
        next = more.then(|| format!("{joined}:{id}"));
        items.push(json!({
            "id": id, "handle": handle, "display_name": name, "email": email, "role": role,
            "status": if off { "deactivated" } else { "active" },
            "joined": u(joined), "guest_expires": exp.map(u),
            "guest_kind": (role == "guest").then_some(kind),
            "primary_owner": primary.as_deref() == Some(id.as_str()),
        }));
    }
    Ok((items, next))
}

fn overview(conn: &Connection, ws: &str, actor: &str, now: u64) -> Result<Value> {
    require_admin(conn, ws, actor)?;
    let n = |sql: &str, p: &[&dyn crate::db::ToSql]| -> Result<i64> {
        Ok(conn.query_row(sql, p, |r| r.get(0))?)
    };
    let members = n(
        "SELECT COUNT(*) FROM memberships m JOIN users u ON u.id = m.user
         WHERE m.workspace = ?1 AND u.deactivated = 0 AND u.is_bot = 0",
        &[&ws],
    )?;
    let deactivated = n(
        "SELECT COUNT(*) FROM memberships m JOIN users u ON u.id = m.user
         WHERE m.workspace = ?1 AND u.deactivated = 1",
        &[&ws],
    )?;
    let guests = n(
        "SELECT COUNT(*) FROM memberships WHERE workspace = ?1 AND role = 'guest'",
        &[&ws],
    )?;
    let channels = n(
        "SELECT COUNT(*) FROM conversations WHERE workspace = ?1 AND kind IN ('channel', 'private')
         AND archived = 0",
        &[&ws],
    )?;
    let archived = n(
        "SELECT COUNT(*) FROM conversations WHERE workspace = ?1 AND archived = 1",
        &[&ws],
    )?;
    let messages = n(
        "SELECT COUNT(*) FROM messages m JOIN conversations c ON c.id = m.conversation
         WHERE c.workspace = ?1 AND m.deleted = 0",
        &[&ws],
    )?;
    let invites = n(
        "SELECT COUNT(*) FROM invites WHERE workspace = ?1 AND revoked = 0 AND expires > ?2
         AND uses < max_uses",
        &[&ws, &i(now)],
    )?;
    Ok(json!({
        "members": members, "deactivated": deactivated, "guests": guests,
        "conversations": channels, "archived_conversations": archived,
        "messages": messages, "pending_invites": invites,
    }))
}

// ---------------------------------------------------------------- organisation and workspaces

pub(crate) fn org_settings_value(conn: &Connection) -> Result<Value> {
    let j: String = conn
        .query_row("SELECT settings_json FROM org LIMIT 1", [], |r| r.get(0))
        .optional()?
        .ok_or_else(|| StoreError::NotFound("organisation".into()))?;
    Ok(serde_json::from_str(&j).unwrap_or(Value::Null))
}

pub(crate) fn org_flag(conn: &Connection, key: &str) -> bool {
    org_settings_value(conn)
        .map(|v| v[key].as_bool().unwrap_or(false))
        .unwrap_or(false)
}

pub(crate) fn is_org_owner(conn: &Connection, user: &str) -> Result<bool> {
    Ok(conn
        .query_row("SELECT org_role FROM users WHERE id = ?1", [user], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .is_some_and(|r| r == "owner"))
}

pub(crate) fn org_view(conn: &Connection) -> Result<Value> {
    Ok(json!({
        "name": ops::org(conn)?.name,
        "members_create_workspaces": org_flag(conn, "members_create_workspaces"),
        "allow_admin_tokens": org_flag(conn, "allow_admin_tokens"),
        "email_code_sign_in": org_flag(conn, "email_code_sign_in"),
        "require_two_factor": org_flag(conn, "require_two_factor"),
        "default_language": org_settings_value(conn)
            .ok()
            .and_then(|v| v["default_language"].as_str().map(str::to_owned)),
        "session_lifetime_hours": org_settings_value(conn)
            .ok()
            .and_then(|v| v["session_lifetime_hours"].as_u64()),
    }))
}

/// `admin`: the caller's token carries the `admin` scope; without it an owner
/// may do what a member may.
fn create_workspace_as(
    tx: &mut Tx,
    actor: &str,
    admin: bool,
    name: &str,
) -> Result<(WorkspaceInfo, String)> {
    let user = ops::get_user(tx.conn, actor)?;
    let allowed = (admin && user.org_role == "owner")
        || (org_flag(tx.conn, "members_create_workspaces") && user.org_role != "guest");
    if !allowed {
        return Err(StoreError::PolicyForbidden {
            policy: "create_workspace",
            message: "Only organisation owners may create workspaces.".into(),
        });
    }
    let info = ops::create_workspace(tx, name.trim())?;
    let target = ("workspace", &*info.id);
    tx.record_admin("workspace.created", actor, Some(&info.id), target, &[])?;
    ops::add_workspace_member(tx, &info.id, actor, "owner")?;
    tx.conn.execute(
        "UPDATE workspaces SET primary_owner = ?2 WHERE id = ?1",
        [&info.id, actor],
    )?;
    let general = ops::create_conversation(
        tx,
        &info.id,
        actor,
        CreateConversation {
            kind: Some(ConversationKind::Channel),
            name: Some("general".into()),
            ..Default::default()
        },
    )?;
    ops::set_general(tx, &info.id, &general.id)?;
    Ok((info, "owner".into()))
}

/// Joins `user` to the invite's workspace, with the same limits a new account
/// gets from it (guest kind, listed conversations, no default channels for a
/// guest of listed conversations).
fn accept_invite_as(tx: &mut Tx, user: &str, token_hash: &str) -> Result<(WorkspaceInfo, String)> {
    let inv = tx
        .conn
        .query_row(
            &format!(
                "SELECT {} FROM invites WHERE token_hash = ?1",
                super::identity::INVITE_COLS
            ),
            [token_hash],
            super::identity::invite_row,
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("invite".into()))?;
    let (id, ws, role) = (inv.id.clone(), inv.workspace.clone(), inv.role.clone());
    if inv.revoked || inv.expires < tx.now || inv.uses >= inv.max_uses {
        return Err(StoreError::Gone("invite".into()));
    }
    if ops::workspace_is_deleted(tx.conn, &ws)? {
        return Err(StoreError::Gone("invite".into()));
    }
    let me = ops::get_user(tx.conn, user)?;
    if let Some(e) = &inv.email {
        if me.email.as_deref().map(str::to_lowercase) != Some(e.to_lowercase()) {
            return Err(forbidden("this invite is for another address"));
        }
        let unverified: bool = tx.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM credentials WHERE user = ?1 AND kind = 'email_unverified')",
            [user],
            |r| r.get(0),
        )?;
        if unverified {
            return Err(forbidden("your email address has not been verified"));
        }
    }
    if ops::workspace_role(tx.conn, &ws, user)?.is_some() {
        return Err(StoreError::Conflict(
            "you are already in this workspace".into(),
        ));
    }
    if role == "admin" {
        // An admin invite stands only while its creator is still an owner.
        let owner = match &inv.created_by {
            Some(b) => ops::workspace_role(tx.conn, &ws, b)?.as_deref() == Some("owner"),
            None => false,
        };
        if !owner {
            return Err(StoreError::Gone("invite".into()));
        }
    }
    let plan = super::identity::plan_invite_join(tx.conn, &inv)?;
    ops::add_workspace_member_with(tx, &ws, user, &role, plan.defaults)?;
    super::identity::finish_invite_join(tx, &inv, &plan, user)?;
    tx.conn.execute(
        "UPDATE invites SET uses = uses + 1, used_by = ?2 WHERE id = ?1",
        [&id, user],
    )?;
    tx.record_admin("invite.accepted", user, Some(&ws), ("invite", &id), &[])?;
    Ok((ops::workspace_info(tx.conn, &ws)?, role))
}

fn org_workspaces(conn: &Connection) -> Result<Vec<Value>> {
    let ids: Vec<String> = {
        let mut st = conn.prepare("SELECT id FROM workspaces ORDER BY created, id")?;
        st.query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    ids.into_iter()
        .map(|id| {
            let info = ops::workspace_info(conn, &id)?;
            let (created, deleted): (i64, Option<i64>) = conn.query_row(
                "SELECT created, deleted_at FROM workspaces WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            // A deleted workspace's people wait in their own table.
            let members: i64 = conn.query_row(
                if deleted.is_some() {
                    "SELECT COUNT(*) FROM deleted_memberships WHERE workspace = ?1"
                } else {
                    "SELECT COUNT(*) FROM memberships WHERE workspace = ?1"
                },
                [&id],
                |r| r.get(0),
            )?;
            Ok(json!({
                "id": info.id, "name": info.name, "icon_url": info.icon_url,
                "members": members, "created": u(created),
                "deleted_at": deleted.map(u),
                "purge_at": deleted.map(|d| u(d) + super::ws_delete::GRACE_US),
            }))
        })
        .collect()
}

impl SqliteStorage {
    /// The `guest_expire` job.
    pub fn fire_guest_expiry(&self, ws: &str, user: &str) -> Result<Committed<bool>> {
        self.write(|t| fire_guest_expiry(t, ws, user))
    }

    pub fn workspace_settings_full(&self, ws: &str, user: &str) -> Result<Value> {
        self.read(|c| settings(c, ws, user))
    }

    pub fn patch_workspace_settings_full(
        &self,
        ws: &str,
        actor: &str,
        patch: &Value,
    ) -> Result<Committed<Value>> {
        self.write(|t| patch_settings(t, ws, actor, patch))
    }

    /// The `policies` object of `user` in `ws`, for a session or token with
    /// the `admin` scope or without it (`admin`).
    pub fn policies_of(&self, ws: &str, user: &str, admin: bool) -> Result<Policies> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, user)?;
            policies_for(c, ws, &role, admin)
        })
    }

    /// Makes the `policies_changed` events of `viewer` say what
    /// [`policies_of`](Self::policies_of) says to a session without the
    /// `admin` scope, or, for a `token`, what
    /// [`narrow_token_policies`] leaves of it.
    pub fn unscoped_policies(
        &self,
        ws: &str,
        viewer: &str,
        token: bool,
        events: &mut [protocol::DurableEvent],
    ) -> Result<()> {
        for e in events {
            if let protocol::Event::PoliciesChanged { policies } = &mut e.event {
                *policies = self.policies_of(ws, viewer, false)?;
                if token {
                    narrow_token_policies(policies);
                }
            }
        }
        Ok(())
    }

    pub fn change_member(
        &self,
        ws: &str,
        actor: &str,
        target: &str,
        ch: MemberChange,
    ) -> Result<Committed<Member>> {
        self.write(|t| change_member(t, ws, actor, target, ch))
    }

    pub fn transfer_ownership(&self, ws: &str, actor: &str, target: &str) -> Result<Committed<()>> {
        self.write(|t| transfer_ownership(t, ws, actor, target))
    }

    pub fn remove_from_workspace(
        &self,
        ws: &str,
        actor: &str,
        target: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| remove_from_workspace(t, ws, actor, target))
    }

    pub fn leave_workspace(&self, ws: &str, user: &str) -> Result<Committed<()>> {
        self.write(|t| leave_workspace(t, ws, user))
    }

    /// The admin member list. It first removes guests whose expiry passed.
    pub fn admin_members(
        &self,
        ws: &str,
        actor: &str,
        f: &MemberFilter,
    ) -> Result<Committed<(Vec<Value>, Option<String>)>> {
        self.write(|t| {
            require_admin(t.conn, ws, actor)?;
            sweep_guests(t, ws)?;
            list_members(t.conn, ws, actor, f)
        })
    }

    /// The guest has an expiry that passed: removes those memberships (see
    /// [`sweep_guest_of`]); true when they are in no workspace afterwards.
    pub fn end_expired_guest(&self, user: &str) -> Result<Committed<bool>> {
        self.write(|t| sweep_guest_of(t, user))
    }

    pub fn admin_overview(&self, ws: &str, actor: &str) -> Result<Committed<Value>> {
        self.write(|t| {
            require_admin(t.conn, ws, actor)?;
            sweep_guests(t, ws)?;
            let now = t.now;
            overview(t.conn, ws, actor, now)
        })
    }

    pub fn is_org_owner(&self, user: &str) -> Result<bool> {
        self.read(|c| is_org_owner(c, user))
    }

    pub fn org_settings(&self) -> Result<Value> {
        self.read(org_view)
    }

    pub fn patch_org_settings(&self, actor: &str, patch: &Value) -> Result<Committed<Value>> {
        // Turning the requirement on needs the actor to have a second factor
        // already, so the owner who sets it cannot lock themselves out.
        let enabling = patch.get("require_two_factor").and_then(Value::as_bool) == Some(true);
        let actor_enrolled = if enabling {
            self.has_second_factor(actor)?
        } else {
            true
        };
        self.write(|t| {
            if !is_org_owner(t.conn, actor)? {
                return Err(forbidden("only organisation owners may do that"));
            }
            if !actor_enrolled {
                return Err(StoreError::Conflict(
                    "enrol a second factor yourself before requiring it".into(),
                ));
            }
            let before = org_view(t.conn)?;
            let mut v = org_settings_value(t.conn)?;
            if !v.is_object() {
                v = json!({});
            }
            for k in [
                "members_create_workspaces",
                "allow_admin_tokens",
                "email_code_sign_in",
                "require_two_factor",
            ] {
                if let Some(x) = patch.get(k) {
                    v[k] = json!(x.as_bool().ok_or_else(|| bad("a flag must be a boolean"))?);
                }
            }
            super::languages::patch_default(&mut v, patch)?;
            match patch.get("session_lifetime_hours") {
                None => {}
                Some(Value::Null) => {
                    if let Some(o) = v.as_object_mut() {
                        o.remove("session_lifetime_hours");
                    }
                }
                Some(x) => {
                    let h = x
                        .as_u64()
                        .filter(|h| (MIN_SESSION_HOURS..=MAX_SESSION_HOURS).contains(h))
                        .ok_or_else(|| {
                            bad("session_lifetime_hours is between 1 and 2160, or null")
                        })?;
                    v["session_lifetime_hours"] = json!(h);
                }
            }
            t.conn
                .execute("UPDATE org SET settings_json = ?1", [v.to_string()])?;
            let view = org_view(t.conn)?;
            t.record_settings(actor, None, &before, &view)?;
            Ok(view)
        })
    }

    /// Whether admin tokens may be created, and whether `user` is an admin
    /// of some workspace.
    pub fn admin_token_allowed(&self, user: &str) -> Result<(bool, bool)> {
        self.read(|c| {
            let admin: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM memberships WHERE user = ?1 AND role IN ('owner', 'admin'))",
                [user],
                |r| r.get(0),
            )?;
            Ok((admin, org_flag(c, "allow_admin_tokens")))
        })
    }

    pub fn create_workspace_as(
        &self,
        actor: &str,
        admin: bool,
        name: &str,
    ) -> Result<Committed<(WorkspaceInfo, String)>> {
        self.write(|t| create_workspace_as(t, actor, admin, name))
    }

    /// The organisation's list row of one workspace.
    pub fn list_org_workspaces_of(&self, ws: &str) -> Result<Value> {
        self.read(|c| {
            org_workspaces(c)?
                .into_iter()
                .find(|v| v["id"] == ws)
                .ok_or_else(|| StoreError::NotFound("workspace".into()))
        })
    }

    pub fn list_org_workspaces(&self, actor: &str) -> Result<Vec<Value>> {
        self.read(|c| {
            if !is_org_owner(c, actor)? {
                return Err(forbidden("only organisation owners may do that"));
            }
            org_workspaces(c)
        })
    }

    pub fn accept_invite_as(
        &self,
        user: &str,
        token_hash: &str,
    ) -> Result<Committed<(WorkspaceInfo, String)>> {
        self.write(|t| accept_invite_as(t, user, token_hash))
    }
}

/// Id prefixes of the credentials.
pub(crate) const PAT_PREFIX: &str = "pat_";
pub(crate) const HOOK_PREFIX: &str = "wh_";
