//! Account level notification settings (protocol 9.60.2) and the one place
//! that decides whether a message notifies a user on a device class.

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::DndSchedule;
use serde_json::{Value, json};

use super::dnd::{compute_dnd, valid_tz, validate_schedule};
use super::error::{Result, StoreError};
use super::ops::{self, Tx};
use super::sidebar;
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

const KEY: &str = "notify";
const LEVELS: [&str; 3] = ["all", "mentions", "none"];
const HINT_MAX: usize = 256;
/// Minutes the desktop must be idle before a push goes to the phone: the
/// values a member may choose and the default (0 pushes at once).
pub(crate) const IDLE_MINUTES: [u64; 6] = [0, 1, 2, 5, 10, 30];
pub(crate) const DEFAULT_IDLE_MINUTES: u64 = 1;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// The defaults, merged under what the user stored.
pub(crate) fn load(conn: &Connection, ws: &str, user: &str) -> Result<Value> {
    let mut v = json!({
        "level": "mentions", "desktop": null, "mobile": null,
        "thread_replies": true, "keywords": true,
        "mobile_after_idle_minutes": DEFAULT_IDLE_MINUTES,
        "schedule": null, "sound": null, "badge": null,
    });
    if let Some(Value::Object(stored)) = sidebar::setting(conn, ws, user, KEY)? {
        for (k, x) in stored {
            v[k] = x;
        }
    }
    Ok(v)
}

fn check_level(v: &Value, nullable: bool) -> Result<()> {
    match v.as_str() {
        Some(l) if LEVELS.contains(&l) => Ok(()),
        None if nullable && v.is_null() => Ok(()),
        _ => Err(bad("a level is all, mentions or none")),
    }
}

/// Merges `patch` into the stored settings, validating each field.
pub(crate) fn put(tx: &mut Tx, ws: &str, user: &str, patch: &Value) -> Result<Value> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let Value::Object(p) = patch else {
        return Err(bad("the body is an object"));
    };
    let mut cur = load(tx.conn, ws, user)?;
    for (k, v) in p {
        match k.as_str() {
            "level" => check_level(v, false)?,
            "desktop" | "mobile" => check_level(v, true)?,
            "thread_replies" | "keywords" => {
                if !v.is_boolean() {
                    return Err(bad("thread_replies and keywords are booleans"));
                }
            }
            "mobile_after_idle_minutes" => {
                if !v.as_u64().is_some_and(|m| IDLE_MINUTES.contains(&m)) {
                    return Err(bad("mobile_after_idle_minutes is 0, 1, 2, 5, 10 or 30"));
                }
            }
            "schedule" => {
                if !v.is_null() {
                    let s: DndSchedule = serde_json::from_value(v.clone())
                        .map_err(|_| bad("schedule is { start, end, days }"))?;
                    validate_schedule(&s).map_err(bad)?;
                }
            }
            "sound" | "badge" => {
                if v.to_string().len() > HINT_MAX {
                    return Err(bad("sound and badge are at most 256 bytes"));
                }
            }
            "tz" => {
                if !v.as_str().is_some_and(valid_tz) {
                    return Err(bad("unknown time zone"));
                }
            }
            _ => return Err(bad("unknown notification setting")),
        }
        cur[k] = v.clone();
    }
    if cur != load(tx.conn, ws, user)? {
        sidebar::put_setting(tx.conn, ws, user, KEY, &cur)?;
        tx.emit(
            ws,
            None,
            Audience::User(user.to_owned()),
            "notification_settings_changed",
            json!({ "user": user }),
        )?;
    }
    Ok(cur)
}

/// What kind of reason a message has to notify.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Reason {
    pub mention: bool,
    pub keyword: bool,
    pub thread_reply: bool,
    /// The message breaks through do-not-disturb: a VIP's direct message or
    /// mention, or one the sender chose to notify anyway.
    pub breakthrough: bool,
}

/// Whether a message in `conv` with `reason` notifies `user` on `device`
/// (`desktop` or `mobile`) now. The author is excluded by the caller.
pub(crate) fn notifies(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
    device: &str,
    reason: Reason,
    now: u64,
) -> Result<bool> {
    let row: Option<(bool, String, String, String)> = conn
        .query_row(
            "SELECT m.is_muted, m.notify_level, c.kind, m.push_level FROM conversation_members m
             JOIN conversations c ON c.id = m.conversation
             WHERE m.conversation = ?1 AND m.user = ?2",
            params![conv, user],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((muted, mut conv_level, kind, push_level)) = row else {
        return Ok(false);
    };
    if muted {
        return Ok(false);
    }
    // A phone has its own level for the conversation when one is set.
    if device == "mobile" && LEVELS.contains(&push_level.as_str()) {
        conv_level = push_level;
    }
    let direct = kind == "direct" || kind == "group";
    decide(conn, ws, user, device, &conv_level, direct, reason, now)
}

/// Whether a document mention or comment notifies `user` on `device` now.
/// The preferences are those of a message: do-not-disturb, the notification
/// schedule and the account level apply, and a document that belongs to a
/// conversation the user muted, or set to `none`, tells them nothing. A
/// mention counts as a mention, a comment on a document they follow as a
/// thread reply.
pub(crate) fn notifies_doc(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: Option<&str>,
    device: &str,
    reason: Reason,
    now: u64,
) -> Result<bool> {
    let mut level = "default".to_owned();
    if let Some(conv) = conv {
        let row: Option<(bool, String)> = conn
            .query_row(
                "SELECT is_muted, notify_level FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                params![conv, user],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((muted, l)) = row {
            if muted {
                return Ok(false);
            }
            level = l;
        }
    }
    decide(conn, ws, user, device, &level, false, reason, now)
}

/// The shared part of the decision once the conversation (if any) is known.
#[allow(clippy::too_many_arguments)]
fn decide(
    conn: &Connection,
    ws: &str,
    user: &str,
    device: &str,
    conv_level: &str,
    direct: bool,
    reason: Reason,
    now: u64,
) -> Result<bool> {
    if !reason.breakthrough && super::people::dnd_of(conn, user, now, false)?.enabled == Some(true)
    {
        return Ok(false);
    }
    let s = load(conn, ws, user)?;
    if let Some(sch) = s["schedule"]
        .as_object()
        .filter(|_| !reason.breakthrough)
        .and_then(|_| serde_json::from_value::<DndSchedule>(s["schedule"].clone()).ok())
    {
        let tz: Option<String> = conn
            .query_row("SELECT tz FROM users WHERE id = ?1", [user], |r| r.get(0))
            .optional()?
            .flatten();
        if !compute_dnd(now, tz.as_deref(), None, Some(&sch)).enabled {
            return Ok(false);
        }
    }
    let level = if LEVELS.contains(&conv_level) {
        conv_level.to_owned()
    } else {
        s[device]
            .as_str()
            .or(s["level"].as_str())
            .unwrap_or("mentions")
            .to_owned()
    };
    let keyword = reason.keyword && s["keywords"].as_bool().unwrap_or(true);
    let thread = reason.thread_reply && s["thread_replies"].as_bool().unwrap_or(true);
    Ok(match level.as_str() {
        "none" => false,
        "all" => true,
        _ => reason.mention || keyword || direct || thread,
    })
}

impl SqliteStorage {
    /// A boolean workspace setting of the first workspace (single-organisation
    /// pages that have no workspace in their path).
    /// An organisation-level flag (`org.settings_json`), false when unset.
    pub fn org_flag(&self, key: &str) -> Result<bool> {
        self.read(|c| Ok(super::admin::org_flag(c, key)))
    }

    pub fn notification_settings(&self, ws: &str, user: &str) -> Result<Value> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            load(c, ws, user)
        })
    }

    pub fn put_notification_settings(
        &self,
        ws: &str,
        user: &str,
        patch: &Value,
    ) -> Result<Committed<Value>> {
        self.write(|t| put(t, ws, user, patch))
    }

    /// Whether a message notifies `user` on `device` (see [`notifies`]).
    #[allow(clippy::too_many_arguments)]
    pub fn would_notify(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        device: &str,
        mention: bool,
        keyword: bool,
        thread_reply: bool,
    ) -> Result<bool> {
        let now = self.clock.now_us();
        self.read(|c| {
            notifies(
                c,
                ws,
                user,
                conv,
                device,
                Reason {
                    mention,
                    keyword,
                    thread_reply,
                    breakthrough: false,
                },
                now,
            )
        })
    }
}
