//! The records of administrative requests that were refused: the same action
//! name and target as the change would have given, with the outcome `denied`.
//!
//! The caller was refused, so nothing they sent is trusted. A person, a
//! conversation or a workspace is named only when it exists and the caller is
//! in that workspace, and a request that would have changed nothing gives no
//! record.

use std::collections::BTreeSet;
use std::net::IpAddr;

use parla_server_ext::{NewAction, Outcome};
use serde_json::{Value, json};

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
    /// When a guest's access ends, or whether one conversation is all they see.
    Guest {
        ws: String,
        user: String,
        expires: Option<Option<u64>>,
        kind: Option<String>,
    },
    /// `asked`: none for the deletion of the conversation.
    Conversation {
        ws: String,
        conversation: String,
        asked: Option<AskedConversation>,
    },
    Thing(Thing),
}

/// Something a workspace has, by the kind of its id: an invite, a request, an
/// app, an installation or a grant of one, a bot, a token of a bot, a webhook,
/// a subscription, a new conversation or the workspace itself.
pub struct Thing {
    pub action: &'static str,
    pub kind: &'static str,
    /// None when the request does not say: it is the thing's own.
    pub ws: Option<String>,
    /// None when the request would have made it.
    pub id: Option<String>,
    /// The bot of a token, or the conversation of a new webhook.
    pub of: Option<(&'static str, String)>,
    /// The role of a new invite, or the kind of a new conversation.
    pub word: Option<(&'static str, String)>,
    /// The values asked for, as [`digest`]s: when it has them all already,
    /// there is no record.
    pub asked: Vec<(&'static str, String)>,
}

/// Enough to tell whether a value would have changed, without keeping it.
pub fn digest(value: &Value) -> String {
    match value.as_str() {
        Some(s) => ops::hash_of(&s.trim().into()),
        None => ops::hash_of(value),
    }
}

/// What a refused request asked of a conversation, its name as a digest.
pub struct AskedConversation {
    archived: Option<bool>,
    kind: Option<String>,
    name: Option<String>,
}

impl AskedConversation {
    pub fn of(patch: &Value) -> Self {
        let name = patch["name"].as_str();
        let name = name.and_then(|n| super::convs::channel_name(n).ok());
        let kind = patch["kind"].as_str();
        Self {
            archived: patch["is_archived"].as_bool(),
            kind: kind
                .filter(|k| ["channel", "private"].contains(k))
                .map(str::to_owned),
            name: name.map(|n| digest(&n.into())),
        }
    }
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
        AdminRequest::Guest {
            ws,
            user,
            expires,
            kind,
        } => {
            let role = role_in(ws, user)?;
            let known = role.is_some();
            if role.is_some_and(|r| r != "guest") {
                return Ok(None);
            }
            let (until, old): (Option<i64>, String) = if known {
                conn.query_row(
                    "SELECT expires, guest_kind FROM memberships WHERE workspace = ?1 AND user = ?2",
                    [ws.as_str(), user.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
            } else {
                (None, UNKNOWN.into())
            };
            if expires.is_some_and(|e| !known || e.map(ops::i) != until) {
                return on_member("member.guest_expiry_changed", ws, user, &[]);
            }
            let kind = kind.as_deref().unwrap_or(&old);
            if kind == old || !["single", "multi"].contains(&kind) {
                return Ok(None);
            }
            let mut ids = vec![("new_kind", kind)];
            if known {
                ids.push(("old_kind", old.as_str()));
            }
            on_member("member.guest_kind_changed", ws, user, &ids)
        }
        AdminRequest::Conversation {
            ws,
            conversation,
            asked,
        } => {
            let ws = inside(ws)?.then_some(ws.as_str());
            let row: Option<(String, bool, String)> = conn
                .query_row(
                    "SELECT kind, archived, COALESCE(name, '') FROM conversations
                     WHERE id = ?1 AND workspace = ?2",
                    [conversation.as_str(), ws.unwrap_or_default()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let id = row.as_ref().map_or(UNKNOWN, |_| conversation.as_str());
            let target = ("conversation", id);
            let old = row.as_ref().map(|r| r.0.as_str());
            let Some(asked) = asked else {
                let ids: Vec<_> = old.map(|k| ("kind", k)).into_iter().collect();
                return action("conversation.deleted", ws, target, &ids);
            };
            // A direct conversation never changes, a group only its kind.
            let channel = !matches!(old, Some("direct" | "group"));
            let other = |a: &bool| row.as_ref().is_none_or(|r| r.1 != *a);
            if let Some(archive) = asked.archived.filter(|a| channel && other(a)) {
                let name = if archive {
                    "conversation.archived"
                } else {
                    "conversation.unarchived"
                };
                return action(name, ws, target, &[]);
            }
            let converts = |k: &&str| match old {
                Some("direct") => false,
                Some("group") => *k == "private",
                old => old != Some(*k),
            };
            if let Some(kind) = asked.kind.as_deref().filter(converts) {
                let mut ids = vec![("new_kind", kind)];
                ids.extend(old.map(|k| ("old_kind", k)));
                return action("conversation.converted", ws, target, &ids);
            }
            let same = |n: &String| {
                row.as_ref()
                    .is_some_and(|r| digest(&r.2.as_str().into()) == *n)
            };
            if !channel || asked.name.as_ref().is_none_or(same) {
                return Ok(None);
            }
            action("conversation.renamed", ws, target, &[])
        }
        AdminRequest::Thing(asked) => {
            let found = match &asked.id {
                Some(id) => place(conn, asked.kind, id)?,
                None => None,
            };
            let ws = asked.ws.as_ref().or(found.as_ref().map(|f| &f.0));
            let ws = match ws {
                Some(w) if inside(w)? => Some(w.as_str()),
                _ => None,
            };
            let here = |f: &(String, String)| Some(f.0.as_str()) == ws;
            let found = found.as_ref().filter(|f| here(f));
            if let (Some(ws), Some((_, id))) = (ws, found)
                && !asked.asked.is_empty()
            {
                let now = values(conn, ws, asked.kind, id)?;
                if asked.asked.iter().all(|(k, d)| digest(&now[*k]) == *d) {
                    return Ok(None);
                }
            }
            let mut ids: Vec<(&str, &str)> = vec![];
            ids.extend(asked.word.as_ref().map(|(k, v)| (*k, v.as_str())));
            if let Some((kind, id)) = &asked.of
                && place(conn, kind, id)?.as_ref().is_some_and(here)
            {
                // A token is of an account, here the bot's.
                ids.push((if *kind == "bot" { "account" } else { *kind }, id));
            }
            let mut kind = asked.kind;
            if matches!(kind, "installation" | "grant") {
                // The target is the app: the thing itself goes with it.
                ids.extend(found.and(asked.id.as_deref()).map(|id| (kind, id)));
                kind = "app";
            }
            let id = found.map_or(UNKNOWN, |f| f.1.as_str());
            action(asked.action, ws, (kind, id), &ids)
        }
    }
}

/// The workspace that has the thing `id`, and the id a record names it by:
/// its own, or the app's for an installation and a grant.
fn place(conn: &Connection, kind: &str, id: &str) -> Result<Option<(String, String)>> {
    let from = match kind {
        "workspace" => "id, id FROM workspaces WHERE deleted_at IS NULL AND id = ?1",
        "conversation" => "workspace, id FROM conversations WHERE id = ?1",
        "invite" => "workspace, id FROM invites WHERE id = ?1",
        "invite_request" => "workspace, id FROM invite_requests WHERE id = ?1",
        "app" => "workspace, id FROM integration_clients WHERE id = ?1",
        "app_request" => "workspace, id FROM integration_requests WHERE id = ?1",
        "installation" => "workspace, client FROM integrations WHERE id = ?1",
        "grant" => "workspace, client FROM app_grants WHERE id = ?1",
        "bot" => "workspace, id FROM bots WHERE deleted = 0 AND id = ?1",
        "token" => "b.workspace, p.id FROM pats p JOIN bots b ON b.id = p.user WHERE p.id = ?1",
        "subscription" => "workspace, id FROM subscriptions WHERE id = ?1",
        "webhook" => {
            "c.workspace, h.id FROM webhooks h JOIN conversations c ON c.id = h.conversation
             WHERE h.revoked = 0 AND h.id = ?1"
        }
        _ => return Ok(None),
    };
    Ok(conn
        .query_row(&format!("SELECT {from}"), [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?)
}

/// Every scope the live tokens and the installation of `bot` hold, sorted. To
/// keep all of them changes nothing.
fn held_scopes(conn: &Connection, bot: &str) -> Result<BTreeSet<String>> {
    let mut held = BTreeSet::new();
    for sql in [
        "SELECT scopes FROM pats WHERE user = ?1 AND revoked = 0",
        "SELECT scopes FROM integrations WHERE bot = ?1",
    ] {
        let mut st = conn.prepare(sql)?;
        for scopes in st.query_map([bot], |r| r.get::<_, String>(0))? {
            held.extend(scopes?.split_whitespace().map(str::to_owned));
        }
    }
    Ok(held)
}

/// The values of a thing that a request can change, by the names it uses.
fn values(conn: &Connection, ws: &str, kind: &str, id: &str) -> Result<Value> {
    Ok(match kind {
        "workspace" => json!({ "deleted": false }),
        "bot" => {
            let mut v = super::automation::bot_row(conn, ws, id)?.json();
            let sql = "SELECT avatar_file FROM bots WHERE id = ?1";
            let avatar: Option<String> = conn.query_row(sql, [id], |r| r.get(0))?;
            v["avatar_file"] = avatar.into();
            v["scopes"] = json!(held_scopes(conn, id)?);
            v
        }
        "app" => super::integrations::client_row(conn, id)?.map_or(Value::Null, |c| c.json()),
        "webhook" => json!({ "name": super::creds::webhook_row(conn, id)?.name }),
        "subscription" => {
            let mut v = super::automation::sub_by_id(conn, id)?.json();
            v["enabled"] = (v["state"] == "active").into();
            v
        }
        _ => Value::Null,
    })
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
