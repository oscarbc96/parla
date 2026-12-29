//! Other credentials: personal access tokens and incoming
//! webhooks. Secrets arrive here already hashed (SHA-256 hex).

use std::net::IpAddr;

use crate::db::{Connection, OptionalExtension, params};
use protocol::{Content, Message};
use serde_json::{Value, json};

use super::admin::{self, HOOK_PREFIX, PAT_PREFIX};
use super::clock::new_id;
use super::content::normalize;
use super::error::{Result, StoreError};
use super::mentions;
use super::ops::{self, Tx, i, u};
use super::sign_in_records;
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed, Perms};

/// A personal access token's last use is written at most this often.
pub const PAT_LAST_USED_GRAIN: u64 = 3600 * 1_000_000;
/// Live tokens one user may hold.
pub const PAT_CAP: i64 = 50;
/// Webhooks one workspace may hold.
pub const WEBHOOK_CAP: i64 = 500;

#[derive(Clone, Debug)]
pub struct PatRow {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<String>,
    pub expires: Option<u64>,
    pub created: u64,
    pub last_used: Option<u64>,
}

/// A personal access token to store.
pub struct NewPat<'a> {
    pub user: &'a str,
    pub name: &'a str,
    /// The start of the token, to tell tokens apart in a list.
    pub prefix: &'a str,
    pub hash: &'a str,
    pub scopes: &'a [String],
    pub expires: Option<u64>,
    /// Where it was made, for the action record.
    pub source_ip: Option<IpAddr>,
}

/// What a token hash stands for, for the validator.
#[derive(Clone, Debug)]
pub struct PatInfo {
    pub id: String,
    pub user: String,
    pub scopes: Vec<String>,
    pub expires: Option<u64>,
    pub revoked: bool,
    pub user_deactivated: bool,
    pub last_used: Option<u64>,
}

fn pat_row(r: &crate::db::Row) -> rusqlite::Result<PatRow> {
    let scopes: String = r.get(3)?;
    Ok(PatRow {
        id: r.get(0)?,
        name: r.get(1)?,
        prefix: r.get(2)?,
        scopes: scopes.split_whitespace().map(str::to_owned).collect(),
        expires: r.get::<_, Option<i64>>(4)?.map(u),
        created: u(r.get(5)?),
        last_used: r.get::<_, Option<i64>>(6)?.map(u),
    })
}

const PAT_COLS: &str = "id, name, prefix, scopes, expires, created, last_used";

#[derive(Clone, Debug)]
pub struct WebhookRow {
    pub id: String,
    pub workspace: String,
    pub conversation: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub can_broadcast: bool,
    pub created_by: Option<String>,
    pub created: u64,
    pub last_used: Option<u64>,
}

/// What a webhook id stands for, for a post.
#[derive(Clone, Debug)]
pub struct WebhookTarget {
    pub id: String,
    pub secret_hash: String,
    pub revoked: bool,
    pub workspace: String,
    pub conversation: String,
}

#[allow(clippy::type_complexity)]
pub(crate) fn webhook_row(conn: &Connection, id: &str) -> Result<WebhookRow> {
    let row: Option<(
        String,
        String,
        String,
        Option<String>,
        bool,
        Option<String>,
        i64,
        Option<i64>,
    )> = conn
        .query_row(
            "SELECT h.conversation, c.workspace, h.name, h.avatar_file, h.can_broadcast,
                    h.created_by, h.created, h.last_used
             FROM webhooks h JOIN conversations c ON c.id = h.conversation
             WHERE h.id = ?1 AND h.revoked = 0",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let (conversation, workspace, name, avatar, can_broadcast, created_by, created, last_used) =
        row.ok_or_else(|| StoreError::NotFound("webhook".into()))?;
    Ok(WebhookRow {
        id: id.to_owned(),
        avatar_url: avatar.and_then(|f| admin::file_url(conn, &workspace, &f)),
        workspace,
        conversation,
        name,
        can_broadcast,
        created_by,
        created: u(created),
        last_used: last_used.map(u),
    })
}

/// Replaces `broadcast` inlines by plain text, for webhooks without the right.
fn drop_broadcasts(v: &mut Value) {
    match v {
        Value::Object(m) => {
            if m.get("type").and_then(Value::as_str) == Some("broadcast") {
                let scope = m.get("scope").and_then(Value::as_str).unwrap_or("channel");
                *v = json!({ "type": "text", "text": format!("@{scope}") });
            } else {
                for x in m.values_mut() {
                    drop_broadcasts(x);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(drop_broadcasts),
        _ => {}
    }
}

/// The webhook's creator, or an administrator whose token carries the `admin`
/// scope (`admin`).
fn require_hook_owner(
    conn: &Connection,
    ws: &str,
    actor: &str,
    admin: bool,
    h: &WebhookRow,
) -> Result<()> {
    let role = ops::require_ws_member(conn, ws, actor)?;
    if h.workspace != ws {
        return Err(StoreError::NotFound("webhook".into()));
    }
    if h.created_by.as_deref() == Some(actor) || super::automation::administers(&role, admin) {
        Ok(())
    } else {
        // Another member's webhook is not visible.
        Err(StoreError::NotFound("webhook".into()))
    }
}

impl SqliteStorage {
    // ---- personal access tokens ----

    /// Stores a personal access token, with its record.
    pub fn create_pat(&self, p: &NewPat<'_>) -> Result<Committed<PatRow>> {
        self.write(|t| {
            let live: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM pats WHERE user = ?1 AND revoked = 0",
                [p.user],
                |r| r.get(0),
            )?;
            if live >= PAT_CAP {
                return Err(StoreError::Conflict(format!(
                    "at most {PAT_CAP} personal access tokens"
                )));
            }
            let id = new_id(PAT_PREFIX);
            t.conn.execute(
                "INSERT INTO pats (id, user, name, prefix, hash, scopes, expires, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    p.user,
                    p.name,
                    p.prefix,
                    p.hash,
                    p.scopes.join(" "),
                    p.expires.map(i),
                    i(t.now)
                ],
            )?;
            // Its expiry is recorded even when no check has run yet.
            sign_in_records::start_expiry_check(t)?;
            t.record(sign_in_records::token_created(p.user, &id, p.source_ip))?;
            Ok(t.conn.query_row(
                &format!("SELECT {PAT_COLS} FROM pats WHERE id = ?1"),
                [&id],
                pat_row,
            )?)
        })
    }

    pub fn list_pats(&self, user: &str) -> Result<Vec<PatRow>> {
        self.read(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {PAT_COLS} FROM pats WHERE user = ?1 AND revoked = 0 ORDER BY created, id"
            ))?;
            Ok(st
                .query_map([user], pat_row)?
                .collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Revokes every live token of the user except `keep`, and every app
    /// grant of the member (an app acts for the member through the sessions
    /// and credentials that ended); returns their ids. `actor` is who did it.
    /// The commit's events (`app_grant_revoked`) and its records (one per
    /// token) are the caller's to publish.
    pub fn revoke_pats_of(
        &self,
        user: &str,
        keep: Option<&str>,
        actor: &str,
    ) -> Result<Committed<Vec<String>>> {
        self.write(|t| {
            let ids: Vec<String> = {
                let mut st = t
                    .conn
                    .prepare("SELECT id FROM pats WHERE user = ?1 AND revoked = 0 AND id <> ?2")?;
                st.query_map([user, keep.unwrap_or("")], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for id in &ids {
                t.conn
                    .execute("UPDATE pats SET revoked = 1 WHERE id = ?1", [id])?;
            }
            sign_in_records::record_revoked(t, user, &ids, actor)?;
            let mut ids = ids;
            ids.extend(super::app_grants::revoke_user_tx(t, user, actor)?);
            Ok(ids)
        })
    }

    /// Revokes the user's own token, with its record; `not_found` for
    /// another's or a gone one.
    pub fn revoke_pat(
        &self,
        user: &str,
        id: &str,
        source_ip: Option<IpAddr>,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let n = t.conn.execute(
                "UPDATE pats SET revoked = 1 WHERE id = ?1 AND user = ?2 AND revoked = 0",
                [id, user],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("token".into()));
            }
            t.record(sign_in_records::token_revoked(user, id, user, source_ip))?;
            Ok(())
        })
    }

    pub fn pat_info(&self, hash: &str) -> Result<Option<PatInfo>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT p.id, p.user, p.scopes, p.expires, p.revoked, u.deactivated, p.last_used
                 FROM pats p JOIN users u ON u.id = p.user WHERE p.hash = ?1",
                [hash],
                |r| {
                    let scopes: String = r.get(2)?;
                    Ok(PatInfo {
                        id: r.get(0)?,
                        user: r.get(1)?,
                        scopes: scopes.split_whitespace().map(str::to_owned).collect(),
                        expires: r.get::<_, Option<i64>>(3)?.map(u),
                        revoked: r.get(4)?,
                        user_deactivated: r.get(5)?,
                        last_used: r.get::<_, Option<i64>>(6)?.map(u),
                    })
                },
            )
            .optional()?)
        })
    }

    /// Records a use, at most once per [`PAT_LAST_USED_GRAIN`].
    pub fn touch_pat(&self, id: &str) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE pats SET last_used = ?2
                 WHERE id = ?1 AND (last_used IS NULL OR last_used + ?3 <= ?2)",
                params![id, i(t.now), i(PAT_LAST_USED_GRAIN)],
            )?;
            Ok(())
        })
        .map(|_| ())
    }

    // ---- incoming webhooks ----

    /// `admin` says whether the caller's token carries the `admin` scope:
    /// without it an administrator counts as a member.
    #[allow(clippy::too_many_arguments)]
    pub fn create_webhook(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        conv: &str,
        name: &str,
        avatar_file: Option<&str>,
        can_broadcast: bool,
        secret_hash: &str,
    ) -> Result<Committed<WebhookRow>> {
        self.write(|t| {
            let role = admin::require_policy_scoped(t.conn, ws, actor, admin, "create_webhooks")?;
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 80 {
                return Err(StoreError::InvalidRequest(
                    "name is 1 to 80 characters".into(),
                ));
            }
            if can_broadcast && !matches!(role.as_str(), "owner" | "admin") {
                return Err(StoreError::Forbidden(
                    "only an admin may allow @channel mentions".into(),
                ));
            }
            let row = ops::conv_row(t.conn, ws, conv)?;
            if row.kind == "direct" || row.kind == "group" {
                return Err(StoreError::InvalidRequest(
                    "a webhook posts to a channel".into(),
                ));
            }
            let visible = ops::is_conv_member(t.conn, conv, actor)?
                || (row.kind == "channel" && role != "guest");
            if !visible {
                return Err(StoreError::NotFound("conversation".into()));
            }
            if row.archived {
                return Err(StoreError::Conflict("the conversation is archived".into()));
            }
            if let Some(f) = avatar_file {
                let ok: bool = t.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM files WHERE id = ?1 AND workspace = ?2
                     AND uploader = ?3 AND deleted = 0 AND state IN ('uploaded', 'attached'))",
                    params![f, ws, actor],
                    |r| r.get(0),
                )?;
                if !ok {
                    return Err(StoreError::InvalidRequest(
                        "avatar_file must be one of your uploaded files".into(),
                    ));
                }
                // The webhook now holds the file: orphan cleanup leaves it.
                t.conn.execute(
                    "UPDATE files SET state = 'attached' WHERE id = ?1 AND state = 'uploaded'",
                    [f],
                )?;
            }
            let live: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM webhooks h JOIN conversations c ON c.id = h.conversation
                 WHERE c.workspace = ?1 AND h.revoked = 0",
                [ws],
                |r| r.get(0),
            )?;
            if live >= WEBHOOK_CAP {
                return Err(StoreError::Conflict(format!(
                    "at most {WEBHOOK_CAP} webhooks per workspace"
                )));
            }
            let id = new_id(HOOK_PREFIX);
            t.conn.execute(
                "INSERT INTO webhooks (id, conversation, name, secret_hash, can_broadcast,
                                       created_by, created, avatar_file)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id,
                    conv,
                    name,
                    secret_hash,
                    can_broadcast,
                    actor,
                    i(t.now),
                    avatar_file
                ],
            )?;
            let ids = [("conversation", conv)];
            t.record_admin("webhook.created", actor, Some(ws), ("webhook", &id), &ids)?;
            webhook_row(t.conn, &id)
        })
    }

    /// An admin with the `admin` scope sees every webhook of the workspace,
    /// everyone else their own.
    pub fn list_webhooks(&self, ws: &str, actor: &str, admin: bool) -> Result<Vec<WebhookRow>> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, actor)?;
            let admin = super::automation::administers(&role, admin);
            let ids: Vec<String> = {
                let mut st = c.prepare(
                    "SELECT h.id FROM webhooks h JOIN conversations cv ON cv.id = h.conversation
                     WHERE cv.workspace = ?1 AND h.revoked = 0 AND (?2 = 1 OR h.created_by = ?3)
                     ORDER BY h.created, h.id",
                )?;
                st.query_map(params![ws, admin, actor], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            ids.iter().map(|id| webhook_row(c, id)).collect()
        })
    }

    pub fn revoke_webhook(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let h = webhook_row(t.conn, id)?;
            require_hook_owner(t.conn, ws, actor, admin, &h)?;
            t.conn.execute(
                "UPDATE webhooks SET revoked = 1, secret_hash = '' WHERE id = ?1",
                [id],
            )?;
            t.record_admin("webhook.revoked", actor, Some(ws), ("webhook", id), &[])
        })
    }

    pub fn rotate_webhook(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        secret_hash: &str,
    ) -> Result<Committed<WebhookRow>> {
        self.write(|t| {
            let h = webhook_row(t.conn, id)?;
            require_hook_owner(t.conn, ws, actor, admin, &h)?;
            t.conn.execute(
                "UPDATE webhooks SET secret_hash = ?2 WHERE id = ?1",
                [id, secret_hash],
            )?;
            let target = ("webhook", id);
            t.record_admin("webhook.secret_rotated", actor, Some(ws), target, &[])?;
            webhook_row(t.conn, id)
        })
    }

    /// Renames a webhook or points it at another conversation or avatar.
    pub fn patch_webhook(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
        name: Option<&str>,
    ) -> Result<Committed<WebhookRow>> {
        self.write(|t| {
            let h = webhook_row(t.conn, id)?;
            require_hook_owner(t.conn, ws, actor, admin, &h)?;
            if let Some(n) = name {
                let n = n.trim();
                if n.is_empty() || n.chars().count() > 80 {
                    return Err(StoreError::InvalidRequest(
                        "name is 1 to 80 characters".into(),
                    ));
                }
                t.conn
                    .execute("UPDATE webhooks SET name = ?2 WHERE id = ?1", [id, n])?;
                if n != h.name {
                    t.record_admin("webhook.renamed", actor, Some(ws), ("webhook", id), &[])?;
                }
            }
            webhook_row(t.conn, id)
        })
    }

    pub fn webhook_target(&self, id: &str) -> Result<Option<WebhookTarget>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT w.id, w.secret_hash, w.revoked, c.workspace, w.conversation
                 FROM webhooks w JOIN conversations c ON c.id = w.conversation
                 WHERE w.id = ?1
                   AND NOT EXISTS (SELECT 1 FROM workspaces x WHERE x.id = c.workspace AND x.deleted_at IS NOT NULL)",
                [id],
                |r| {
                    Ok(WebhookTarget {
                        id: r.get(0)?,
                        secret_hash: r.get(1)?,
                        revoked: r.get(2)?,
                        workspace: r.get(3)?,
                        conversation: r.get(4)?,
                    })
                },
            )
            .optional()?)
        })
    }

    /// Posts a message authored by the webhook (`kind: webhook`, no user).
    pub fn post_webhook(
        &self,
        id: &str,
        content: Option<Content>,
        text: Option<String>,
        perms: &Perms,
        opts: &WebhookOpts,
    ) -> Result<Committed<(String, Message)>> {
        self.write(|t| post_webhook(t, id, content, text, perms, opts))
    }
}

/// What a webhook post may add: a thread to reply in, the name and icon of this
/// one message, and the metadata an app attaches (protocol 9.9.8).
#[derive(Clone, Debug, Default)]
pub struct WebhookOpts {
    pub thread_root: Option<u64>,
    pub display_name: Option<String>,
    pub icon_emoji: Option<String>,
    pub metadata: Option<protocol::MessageMetadata>,
}

fn post_webhook(
    tx: &mut Tx,
    id: &str,
    content: Option<Content>,
    text: Option<String>,
    perms: &Perms,
    opts: &WebhookOpts,
) -> Result<(String, Message)> {
    let h = webhook_row(tx.conn, id)?;
    let ws = h.workspace.clone();
    let conv = h.conversation.clone();
    let row = ops::conv_row(tx.conn, &ws, &conv)?;
    if row.archived {
        return Err(StoreError::Conflict("the conversation is archived".into()));
    }
    if row.posting != "everyone" {
        // The webhook posts as its creator: the channel's posting rule applies.
        let role = match h.created_by.as_deref() {
            Some(by) => ops::workspace_role(tx.conn, &ws, by)?.map(|r| (by.to_owned(), r)),
            None => None,
        };
        match role {
            Some((by, role)) => {
                super::convs::require_can_post(tx.conn, &role, &by, &conv, &row.posting, false)?;
            }
            None => {
                return Err(StoreError::PolicyForbidden {
                    policy: "post",
                    message: "The creator of this webhook may not post in this channel.".into(),
                });
            }
        }
    }
    let (mut content, _) = normalize(content, text, tx.limits)?;
    if !h.can_broadcast {
        let mut v = serde_json::to_value(&content)?;
        drop_broadcasts(&mut v);
        content = serde_json::from_value(v)?;
    }
    let (content, plain) = normalize(Some(content), None, tx.limits)?;
    let ov = super::app_blocks::check_override(
        tx.conn,
        &ws,
        None,
        opts.display_name.as_deref(),
        opts.icon_emoji.as_deref(),
    )?;
    // A webhook is an app: its metadata follows the same rules as a bot's.
    if let Some(m) = &opts.metadata {
        super::app_blocks::check_metadata(m)?;
    }
    let root = match opts.thread_root {
        Some(r) => Some(ops::resolve_root(tx.conn, &conv, r)?),
        None => None,
    };
    let thread_before = match root {
        Some(r) => Some(super::threads::state(tx.conn, &conv, r)?),
        None => None,
    };
    let mut p = perms.clone();
    p.can_broadcast = h.can_broadcast;
    let scan = mentions::scan(&content);
    let recipients = mentions::resolve(tx.conn, &ws, &row, "", &scan, &p, Default::default())?;
    let ts = tx.now.max(row.last_ts + 1);
    tx.conn.execute(
        "INSERT INTO messages (conversation, ts, uuid, author, kind, content_json, text, webhook, thread_root, override_name, override_icon, metadata)
         VALUES (?1, ?2, ?3, NULL, 'webhook', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            conv,
            i(ts),
            new_id(super::clock::prefix::MESSAGE),
            serde_json::to_string(&content)?,
            plain,
            id,
            root.map(i),
            ov.as_ref().and_then(|o| o.0.clone()),
            ov.as_ref().and_then(|o| o.1.clone()),
            opts.metadata.as_ref().map(serde_json::to_string).transpose()?
        ],
    )?;
    tx.conn.execute(
        "UPDATE conversations SET last_ts = ?1 WHERE id = ?2",
        params![i(ts), conv],
    )?;
    tx.conn.execute(
        "UPDATE webhooks SET last_used = ?2 WHERE id = ?1",
        params![id, i(tx.now)],
    )?;
    tx.emit(
        &ws,
        Some(&conv),
        Audience::Conversation,
        "message_posted",
        json!({ "conversation": conv, "ts": ts }),
    )?;
    if let (Some(root), Some(before)) = (root, thread_before) {
        tx.conn.execute(
            "UPDATE messages SET reply_count = reply_count + 1, latest_reply = ?3 WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(root), i(ts)],
        )?;
        tx.emit(
            &ws,
            Some(&conv),
            Audience::Conversation,
            "thread_updated",
            json!({ "conversation": conv, "root_ts": root }),
        )?;
        // The author of the root follows a thread that moved; every follower
        // is told their inbox changed.
        if let Some(a) = before.author.as_deref()
            && ops::is_conv_member(tx.conn, &conv, a)?
        {
            tx.conn.execute(
                "INSERT OR IGNORE INTO thread_followers (conversation, root_ts, user, last_read, following)
                 VALUES (?1, ?2, ?3, ?4, 1)",
                params![conv, i(root), a, i(before.caught_up())],
            )?;
        }
        let who = super::threads::followers(tx.conn, &conv, root)?;
        super::threads::emit_inbox_changed(tx, &ws, &conv, &who)?;
    }
    mentions::record(tx, &ws, &conv, ts, &recipients.all, &[])?;
    let m = ops::load_message(tx.conn, "", &conv, ts)?
        .ok_or_else(|| StoreError::Internal("webhook message vanished".into()))?;
    Ok((ws, m))
}
