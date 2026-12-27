//! The records of administrative requests that were refused: the same action
//! name and target as the change would have given, with the outcome `denied`.
//!
//! The caller was refused, so nothing they sent is trusted. A person, a
//! conversation or a workspace is named only when it exists and the caller is
//! in that workspace, and a request that would have changed nothing gives no
//! record.

use std::net::IpAddr;

use parla_server_ext::{NewAction, Outcome};
use serde_json::Value;

use super::actions::{actor_of, admin_action, changed_settings, only_ids, settings_target};
use super::admin::{self, ROLES};
use super::db::{Connection, OptionalExtension};
use super::error::Result;
use super::ops;
use super::people::user_workspaces;
use super::sign_in_records::UNKNOWN;
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// Most settings compared for one refused request, and the longest name.
const MAX_SETTINGS: usize = 128;
const MAX_NAME: usize = 64;

/// Who made a refused request, and from where.
pub struct RefusedCaller {
    pub user: String,
    pub device: String,
    pub source_ip: Option<IpAddr>,
}

/// A request that writes an administrative record when it is allowed.
pub enum AdminRequest {
    Role {
        ws: String,
        user: String,
        role: String,
    },
    ConversationRole {
        ws: String,
        conversation: String,
        user: String,
        role: String,
    },
    /// `ws`: none for the organisation's own list of accounts.
    Deactivation {
        ws: Option<String>,
        user: String,
        deactivated: bool,
    },
    Removal {
        ws: String,
        user: String,
    },
    Leaving {
        ws: String,
    },
    Transfer {
        ws: String,
        user: String,
    },
    WorkspaceSettings {
        ws: String,
        asked: AskedSettings,
    },
    OrgSettings {
        asked: AskedSettings,
    },
    /// A change to the security of someone's account, by the name of its
    /// record. `ws`: `unknown` when the request named none.
    Account {
        action: &'static str,
        ws: String,
        user: String,
    },
}

/// The settings a refused request asked for: their names and a digest of each
/// value, enough to tell which would have changed without keeping a value.
pub struct AskedSettings {
    digests: Value,
    /// There were more than are ever compared.
    too_many: bool,
}

impl AskedSettings {
    pub fn of(patch: &Value) -> Self {
        let count = |v: &Value| v.as_object().map_or(0, |o| o.len());
        let too_many = count(patch) + count(&patch["permissions"]) > MAX_SETTINGS;
        let digests = if too_many {
            Value::Null
        } else {
            digests(patch)
        };
        Self { digests, too_many }
    }

    fn is_empty(&self) -> bool {
        !self.too_many && self.digests.as_object().is_none_or(|d| d.is_empty())
    }
}

/// `settings` with a digest for each value, the permissions one by one.
fn digests(settings: &Value) -> Value {
    let Some(settings) = settings.as_object() else {
        return Value::Null;
    };
    settings
        .iter()
        .filter(|(name, _)| name.len() <= MAX_NAME)
        .map(|(name, value)| {
            let digest = if name == "permissions" && value.is_object() {
                digests(value)
            } else {
                Value::from(ops::hash_of(value))
            };
            (name.clone(), digest)
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

impl SqliteStorage {
    /// Writes the record of each of `requests` that would have changed
    /// something, in one transaction of its own.
    pub fn record_refused(
        &self,
        caller: &RefusedCaller,
        requests: &[AdminRequest],
    ) -> Result<Committed<()>> {
        self.write(|t| {
            for request in requests {
                if let Some(mut a) = describe(t.conn, &caller.user, request)? {
                    a.source_ip = caller.source_ip;
                    a.device = Some(caller.device.clone());
                    t.record(only_ids(a))?;
                }
            }
            Ok(())
        })
    }
}

/// The record `request` would have given, or `None` when it would have
/// changed nothing.
fn describe(conn: &Connection, caller: &str, request: &AdminRequest) -> Result<Option<NewAction>> {
    // The workspace, when the caller is in it.
    let inside =
        |ws: &str| -> Result<bool> { Ok(ops::workspace_role(conn, ws, caller)?.is_some()) };
    // The role of `user` there, when the record may name them.
    let role_in = |ws: &str, user: &str| -> Result<Option<String>> {
        if inside(ws)? {
            ops::workspace_role(conn, ws, user)
        } else {
            Ok(None)
        }
    };
    let action = |name: &str,
                  ws: Option<&str>,
                  target: (&str, &str),
                  ids: &[(&str, &str)]|
     -> Result<Option<NewAction>> {
        let mut a = admin_action(name, actor_of(conn, caller)?, ws, target, ids);
        a.outcome = Outcome::Denied;
        Ok(Some(a))
    };
    let on_member =
        |name: &str, ws: &str, user: &str, ids: &[(&str, &str)]| -> Result<Option<NewAction>> {
            let known = role_in(ws, user)?.is_some();
            let ws = inside(ws)?.then_some(ws);
            action(
                name,
                ws,
                ("member", if known { user } else { UNKNOWN }),
                ids,
            )
        };
    let share_workspace = |user: &str| -> Result<bool> {
        let theirs = user_workspaces(conn, user)?;
        Ok(user_workspaces(conn, caller)?
            .iter()
            .any(|w| theirs.contains(w)))
    };
    match request {
        AdminRequest::Role { ws, user, role } => {
            let old = role_in(ws, user)?;
            if !ROLES.contains(&role.as_str()) || old.as_ref() == Some(role) {
                return Ok(None);
            }
            let mut ids = vec![("new_role", role.as_str())];
            ids.extend(old.as_deref().map(|r| ("old_role", r)));
            on_member("member.role_changed", ws, user, &ids)
        }
        AdminRequest::ConversationRole {
            ws,
            conversation,
            user,
            role,
        } => {
            if role != "manager" && role != "member" {
                return Ok(None);
            }
            let kind: Option<String> = if inside(ws)? {
                conn.query_row(
                    "SELECT kind FROM conversations WHERE id = ?1 AND workspace = ?2",
                    [conversation.as_str(), ws.as_str()],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                None
            };
            let mut ids = vec![("new_role", role.as_str())];
            let mut old: Option<String> = None;
            if let Some(kind) = kind {
                // Only channels have managers.
                if kind != "channel" && kind != "private" {
                    return Ok(None);
                }
                ids.push(("conversation", conversation.as_str()));
                old = conn
                    .query_row(
                        "SELECT role FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                        [conversation.as_str(), user.as_str()],
                        |r| r.get(0),
                    )
                    .optional()?;
            }
            if old.as_ref() == Some(role) {
                return Ok(None);
            }
            ids.extend(old.as_deref().map(|r| ("old_role", r)));
            on_member("conversation.role_changed", ws, user, &ids)
        }
        AdminRequest::Deactivation {
            ws,
            user,
            deactivated,
        } => {
            let known = match ws {
                Some(ws) => role_in(ws, user)?.is_some(),
                None => share_workspace(user)?,
            };
            if known && ops::get_user(conn, user)?.deactivated == *deactivated {
                return Ok(None);
            }
            let name = if *deactivated {
                "member.deactivated"
            } else {
                "member.reactivated"
            };
            match ws {
                Some(ws) => on_member(name, ws, user, &[]),
                None => action(
                    name,
                    None,
                    ("member", if known { user.as_str() } else { UNKNOWN }),
                    &[],
                ),
            }
        }
        AdminRequest::Removal { ws, user } => on_member("member.removed", ws, user, &[]),
        AdminRequest::Leaving { ws } => {
            if inside(ws)? {
                on_member("member.left", ws, caller, &[])
            } else {
                Ok(None)
            }
        }
        AdminRequest::Transfer { ws, user } => {
            if inside(ws)? && admin::primary_owner(conn, ws)?.as_ref() == Some(user) {
                return Ok(None);
            }
            on_member("workspace.ownership_transferred", ws, user, &[])
        }
        AdminRequest::WorkspaceSettings { ws, asked } => {
            if !inside(ws)? {
                if asked.is_empty() {
                    return Ok(None);
                }
                let (name, (kind, _)) = settings_target(Some(ws), "");
                return action(name, None, (kind, UNKNOWN), &[]);
            }
            let mut now = admin::settings(conn, ws, caller)?;
            // A request names the picture, the view shows its address.
            if let Some(n) = now.as_object_mut()
                && let Some(icon) = n.remove("icon_url")
            {
                n.insert("icon_file".into(), icon);
            }
            let (name, target) = settings_target(Some(ws), "");
            let record = action(name, Some(ws), target, &[])?;
            Ok(with_settings(record, &now, asked))
        }
        AdminRequest::OrgSettings { asked } => {
            let org = ops::org(conn)?.id;
            let (name, target) = settings_target(None, &org);
            let record = action(name, None, target, &[])?;
            let mut now = admin::org_view(conn)?;
            // Shown there, but no setting: a request cannot change it.
            if let Some(n) = now.as_object_mut() {
                n.remove("name");
            }
            Ok(with_settings(record, &now, asked))
        }
        AdminRequest::Account {
            action: name,
            ws,
            user,
        } => {
            let user = if share_workspace(user)? {
                user.as_str()
            } else {
                UNKNOWN
            };
            let ws = inside(ws)?.then_some(ws.as_str());
            action(name, ws, ("account", user), &[])
        }
    }
}

/// One record for the whole request: it names the setting when there is one,
/// counts them when there are more, and says neither when there were too many
/// to compare.
fn with_settings(
    record: Option<NewAction>,
    now: &Value,
    asked: &AskedSettings,
) -> Option<NewAction> {
    let mut a = record?;
    if asked.too_many {
        return Some(a);
    }
    match changed_settings(&digests(now), &asked.digests).as_slice() {
        [] => return None,
        [one] => {
            a.ids = one
                .iter()
                // The record of the change names the picture as the view does.
                .map(|(k, v)| (*k, if *v == "icon_file" { "icon_url" } else { *v }))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
        }
        many => {
            a.counts.insert("settings".into(), many.len() as u64);
        }
    }
    Some(a)
}
