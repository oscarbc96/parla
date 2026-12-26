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

use super::actions::{actor_of, admin_action, changed_settings, settings_target};
use super::admin::{self, ROLES};
use super::db::{Connection, OptionalExtension};
use super::error::Result;
use super::ops;
use super::people::user_workspaces;
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// The target of a record that may not say which one it was.
const UNKNOWN: &str = "unknown";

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
        patch: Value,
    },
    OrgSettings {
        patch: Value,
    },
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

/// Drops what is not in the form of an id: a store of the operator's own may
/// use another.
fn only_ids(mut a: NewAction) -> NewAction {
    if a.validate().is_err() {
        a.device = None;
    }
    if a.validate().is_err() {
        a.target.id = UNKNOWN.to_owned();
        a.ids.remove("conversation");
    }
    a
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
                None => {
                    let theirs = user_workspaces(conn, user)?;
                    user_workspaces(conn, caller)?
                        .iter()
                        .any(|w| theirs.contains(w))
                }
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
        AdminRequest::WorkspaceSettings { ws, patch } => {
            if !inside(ws)? {
                if patch.as_object().is_none_or(|p| p.is_empty()) {
                    return Ok(None);
                }
                let (name, (kind, _)) = settings_target(Some(ws), "");
                return action(name, None, (kind, UNKNOWN), &[]);
            }
            let mut patch = patch.clone();
            // The view shows the picture under another name.
            if let Some(p) = patch.as_object_mut()
                && let Some(file) = p.remove("icon_file")
            {
                p.insert("icon_url".into(), file);
            }
            let (name, target) = settings_target(Some(ws), "");
            let asked = action(name, Some(ws), target, &[])?;
            Ok(with_settings(
                asked,
                &admin::settings(conn, ws, caller)?,
                &patch,
            ))
        }
        AdminRequest::OrgSettings { patch } => {
            let org = ops::org(conn)?.id;
            let (name, target) = settings_target(None, &org);
            let asked = action(name, None, target, &[])?;
            let mut now = admin::org_view(conn)?;
            // Shown there, but no setting: a request cannot change it.
            if let Some(n) = now.as_object_mut() {
                n.remove("name");
            }
            Ok(with_settings(asked, &now, patch))
        }
    }
}

/// One record for the whole request: it names the setting when there is one,
/// and counts them otherwise.
fn with_settings(asked: Option<NewAction>, now: &Value, patch: &Value) -> Option<NewAction> {
    let mut a = asked?;
    match changed_settings(now, patch).as_slice() {
        [] => return None,
        [one] => {
            a.ids = one
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
        }
        many => {
            a.counts.insert("settings".into(), many.len() as u64);
        }
    }
    Some(a)
}
