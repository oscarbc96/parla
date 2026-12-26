//! Posting to a conversation by email: forwarding addresses and delivery.
//!
//! An address is a random local part; only its SHA-256 (hex) is kept here and
//! the HTTP layer shows the address once, at creation. A delivery posts one
//! `kind: system` message (no author) whose content names the sender and the
//! subject and says on whose behalf it was posted; files uploaded for it
//! belong to the creator. The creator must still be allowed to post when the
//! mail arrives, or the address is disabled.

use crate::db::{Connection, OptionalExtension, params};
use protocol::{Content, Message};
use serde_json::{Value, json};

use super::clock::new_id;
use super::content::normalize;
use super::error::{Result, StoreError};
use super::files;
use super::ops::{self, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Live addresses one person may hold.
pub const ADDRESS_CAP: i64 = 50;
/// Message-IDs of an address are remembered this long (microseconds).
pub const SEEN_WINDOW_US: u64 = 7 * 24 * 3600 * 1_000_000;

const ID_PREFIX: &str = "ea_";

/// An address as listed: never the address itself.
#[derive(Clone, Debug)]
pub struct EmailAddressRow {
    pub id: String,
    pub workspace: String,
    pub conversation: String,
    pub created_by: String,
    pub allow_bulk: bool,
    pub disabled: bool,
    pub created: u64,
    pub last_used: Option<u64>,
}

/// What a delivery needs to know about an address.
#[derive(Clone, Debug)]
pub struct EmailTarget {
    pub id: String,
    pub workspace: String,
    pub conversation: String,
    pub created_by: String,
    /// Display name (or handle) of the creator, for "on behalf of".
    pub creator_name: String,
    pub allow_bulk: bool,
    pub disabled: bool,
    pub revoked: bool,
}

const ROW_COLS: &str =
    "id, workspace, conversation, created_by, allow_bulk, disabled, created, last_used";

fn row_of(r: &crate::db::Row) -> rusqlite::Result<EmailAddressRow> {
    Ok(EmailAddressRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        conversation: r.get(2)?,
        created_by: r.get(3)?,
        allow_bulk: r.get(4)?,
        disabled: r.get(5)?,
        created: u(r.get(6)?),
        last_used: r.get::<_, Option<i64>>(7)?.map(u),
    })
}

fn find(conn: &Connection, id: &str) -> Result<Option<EmailAddressRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {ROW_COLS} FROM email_addresses WHERE id = ?1 AND revoked = 0
                 AND NOT EXISTS (SELECT 1 FROM workspaces x WHERE x.id = email_addresses.workspace AND x.deleted_at IS NOT NULL)"),
            [id],
            row_of,
        )
        .optional()?)
}

/// The workspace setting: `off`, `admins` or `members` (the default).
pub(crate) fn policy_of(conn: &Connection, ws: &str) -> Result<String> {
    let s = super::admin::settings_value(conn, ws)?;
    Ok(match s["email_posting"].as_str() {
        Some(p @ ("off" | "admins" | "members")) => p.to_owned(),
        _ => "members".to_owned(),
    })
}

/// Why a mail may not be posted now.
enum Refusal {
    /// The workspace setting or the conversation state: drop the mail, keep
    /// the address.
    Drop,
    /// The creator may no longer post: drop the mail, disable the address.
    Disable,
}

fn is_admin(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

/// The rules shared by creating an address and delivering to it. The error
/// is what creation answers; delivery only looks at which kind of refusal it
/// is.
fn check_may_post(
    conn: &Connection,
    ws: &str,
    user: &str,
    conv: &str,
) -> std::result::Result<ops::ConvRow, (Refusal, StoreError)> {
    let disable = |e: StoreError| (Refusal::Disable, e);
    let drop_ = |e: StoreError| (Refusal::Drop, e);
    let role = ops::require_ws_member(conn, ws, user).map_err(disable)?;
    if super::people::is_deactivated(conn, user).map_err(disable)? {
        return Err(disable(StoreError::Forbidden("the account is off".into())));
    }
    match policy_of(conn, ws).map_err(drop_)?.as_str() {
        "off" => {
            return Err(drop_(StoreError::PolicyForbidden {
                policy: "email_posting",
                message: "Posting by email is turned off in this workspace.".into(),
            }));
        }
        "admins" if !is_admin(&role) => {
            return Err(drop_(StoreError::PolicyForbidden {
                policy: "email_posting",
                message: "Only admins may post by email in this workspace.".into(),
            }));
        }
        "members" if role == "guest" => {
            return Err(disable(StoreError::PolicyForbidden {
                policy: "email_posting",
                message: "Guests may not post by email.".into(),
            }));
        }
        _ => {}
    }
    let row = ops::require_member(conn, ws, user, conv).map_err(disable)?;
    if row.archived {
        return Err(drop_(StoreError::Conflict(
            "the conversation is archived".into(),
        )));
    }
    if row.posting != "everyone" {
        super::convs::require_can_post(conn, &role, user, conv, &row.posting, false)
            .map_err(disable)?;
    }
    Ok(row)
}

fn seen_exists(conn: &Connection, id: &str, mid: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM email_post_seen WHERE address = ?1 AND message_id = ?2)",
        [id, mid],
        |r| r.get(0),
    )?)
}

impl SqliteStorage {
    /// Creates the caller's address for `conv`; `secret_hash` is the hash of
    /// the local part the HTTP layer generated.
    pub fn create_email_address(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        allow_bulk: bool,
        secret_hash: &str,
    ) -> Result<Committed<EmailAddressRow>> {
        self.write(|t| {
            check_may_post(t.conn, ws, actor, conv).map_err(|(_, e)| e)?;
            let live: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM email_addresses WHERE created_by = ?1 AND revoked = 0",
                [actor],
                |r| r.get(0),
            )?;
            let mine: bool = t.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM email_addresses
                 WHERE conversation = ?1 AND created_by = ?2 AND revoked = 0)",
                [conv, actor],
                |r| r.get(0),
            )?;
            if mine {
                return Err(StoreError::Conflict(
                    "you already have an address for this conversation; revoke it first".into(),
                ));
            }
            if live >= ADDRESS_CAP {
                return Err(StoreError::Conflict(format!(
                    "at most {ADDRESS_CAP} addresses per person"
                )));
            }
            let id = new_id(ID_PREFIX);
            t.conn.execute(
                "INSERT INTO email_addresses
                   (id, workspace, conversation, created_by, secret_hash, allow_bulk, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, ws, conv, actor, secret_hash, allow_bulk, i(t.now)],
            )?;
            find(t.conn, &id)?.ok_or_else(|| StoreError::Internal("address vanished".into()))
        })
    }

    /// An admin with the `admin` scope sees every live address of the
    /// workspace, everyone else their own.
    pub fn list_email_addresses(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        conv: Option<&str>,
    ) -> Result<Vec<EmailAddressRow>> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, actor)?;
            let admin = super::automation::administers(&role, admin);
            let mut st = c.prepare(&format!(
                "SELECT {ROW_COLS} FROM email_addresses
                 WHERE workspace = ?1 AND revoked = 0 AND (?2 = 1 OR created_by = ?3)
                 ORDER BY created, id"
            ))?;
            let rows: Vec<EmailAddressRow> = st
                .query_map(params![ws, admin, actor], row_of)?
                .collect::<std::result::Result<_, _>>()?;
            Ok(rows
                .into_iter()
                .filter(|r| conv.is_none_or(|c| r.conversation == c))
                .collect())
        })
    }

    /// The creator or an admin with the `admin` scope revokes; anyone else does not see the address.
    pub fn revoke_email_address(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            let row = find(t.conn, id)?
                .filter(|r| r.workspace == ws)
                .ok_or_else(|| StoreError::NotFound("email address".into()))?;
            if row.created_by != actor && !super::automation::administers(&role, admin) {
                return Err(StoreError::NotFound("email address".into()));
            }
            // Nothing needs a revoked address: its row and its remembered
            // Message-IDs go, so they cannot pile up.
            t.conn
                .execute("DELETE FROM email_post_seen WHERE address = ?1", [id])?;
            t.conn
                .execute("DELETE FROM email_addresses WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// Forgets the Message-IDs older than the window, for every address: the
    /// hourly housekeeping, so rows of an address that gets no more mail do
    /// not stay.
    pub fn purge_email_seen(&self, now: u64) -> Result<u64> {
        self.write(|t| {
            Ok(t.conn.execute(
                "DELETE FROM email_post_seen WHERE seen < ?1",
                [i(now.saturating_sub(SEEN_WINDOW_US))],
            )? as u64)
        })
        .map(|c| c.value)
    }

    /// The address a local part hash stands for (revoked ones do not match).
    pub fn email_address_by_hash(&self, hash: &str) -> Result<Option<EmailTarget>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT a.id, a.workspace, a.conversation, a.created_by,
                        CASE WHEN u.display_name <> '' THEN u.display_name ELSE u.handle END,
                        a.allow_bulk, a.disabled, a.revoked
                 FROM email_addresses a LEFT JOIN users u ON u.id = a.created_by
                 WHERE a.secret_hash = ?1",
                [hash],
                |r| {
                    Ok(EmailTarget {
                        id: r.get(0)?,
                        workspace: r.get(1)?,
                        conversation: r.get(2)?,
                        created_by: r.get(3)?,
                        creator_name: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                        allow_bulk: r.get(5)?,
                        disabled: r.get(6)?,
                        revoked: r.get(7)?,
                    })
                },
            )
            .optional()?)
        })
    }

    /// Rows kept: addresses (live and revoked) and remembered Message-IDs.
    /// For tests and the operator's diagnostics.
    #[doc(hidden)]
    pub fn email_row_counts(&self) -> Result<(i64, i64)> {
        self.read(|c| {
            Ok((
                c.query_row("SELECT COUNT(*) FROM email_addresses", [], |r| r.get(0))?,
                c.query_row("SELECT COUNT(*) FROM email_post_seen", [], |r| r.get(0))?,
            ))
        })
    }

    /// Whether `message_id` (a hash) was already posted through the address.
    pub fn email_seen(&self, id: &str, message_id: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM email_post_seen
                 WHERE address = ?1 AND message_id = ?2 AND seen > parla_now() - ?3)",
                params![id, message_id, i(SEEN_WINDOW_US)],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether the creator may post now. When they may not because they lost
    /// their place (not a member, a guest, deactivated), the address is
    /// disabled for good; a turned-off setting or an archived conversation
    /// only drops the mail.
    pub fn email_gate(&self, id: &str) -> Result<Committed<bool>> {
        self.write(|t| gate(t.conn, id).map(|g| g.is_some()))
    }

    /// Posts the mail's message through the address: re-checks the creator,
    /// remembers the Message-ID, attaches `files` (uploaded by the creator)
    /// and emits `message_posted`. `None` when the mail is dropped.
    pub fn deliver_email(
        &self,
        id: &str,
        message_id: Option<&str>,
        content: Content,
        files_ids: &[String],
    ) -> Result<Committed<Option<(String, Message)>>> {
        self.write(|t| {
            let Some((addr, _row)) = gate(t.conn, id)? else {
                return Ok(None);
            };
            if let Some(mid) = message_id {
                t.conn.execute(
                    "DELETE FROM email_post_seen WHERE address = ?1 AND seen < ?2",
                    params![id, i(t.now.saturating_sub(SEEN_WINDOW_US))],
                )?;
                if seen_exists(t.conn, id, mid)? {
                    return Ok(None);
                }
                t.conn.execute(
                    "INSERT INTO email_post_seen (address, message_id, seen) VALUES (?1, ?2, ?3)",
                    params![id, mid, i(t.now)],
                )?;
            }
            let (ws, conv, creator) = (&addr.workspace, &addr.conversation, &addr.created_by);
            let file_ids = files::validate_attach(t, ws, creator, files_ids)?;
            let (content, plain) = normalize(Some(content), None, t.limits)?;
            let row = ops::conv_row(t.conn, ws, conv)?;
            let ts = t.now.max(row.last_ts + 1);
            t.conn.execute(
                "INSERT INTO messages (conversation, ts, uuid, author, kind, content_json, text)
                 VALUES (?1, ?2, ?3, NULL, 'system', ?4, ?5)",
                params![
                    conv,
                    i(ts),
                    new_id(super::clock::prefix::MESSAGE),
                    serde_json::to_string(&content)?,
                    plain
                ],
            )?;
            t.conn.execute(
                "UPDATE conversations SET last_ts = ?1 WHERE id = ?2",
                params![i(ts), conv],
            )?;
            files::attach(t, conv, ts, &file_ids)?;
            t.conn.execute(
                "UPDATE email_addresses SET last_used = ?2 WHERE id = ?1",
                params![id, i(t.now)],
            )?;
            t.emit(
                ws,
                Some(conv),
                Audience::Conversation,
                "message_posted",
                json!({ "conversation": conv, "ts": ts }),
            )?;
            let m = ops::load_message(t.conn, "", conv, ts)?
                .ok_or_else(|| StoreError::Internal("email message vanished".into()))?;
            Ok(Some((ws.clone(), m)))
        })
    }
}

/// The live address when its creator may post now. Otherwise `None`, after
/// disabling the address when the refusal is for good.
fn gate(conn: &Connection, id: &str) -> Result<Option<(EmailAddressRow, ops::ConvRow)>> {
    let Some(addr) = find(conn, id)? else {
        return Ok(None);
    };
    if addr.disabled {
        return Ok(None);
    }
    match check_may_post(conn, &addr.workspace, &addr.created_by, &addr.conversation) {
        Ok(row) => Ok(Some((addr, row))),
        Err((Refusal::Disable, _)) => {
            conn.execute(
                "UPDATE email_addresses SET disabled = 1 WHERE id = ?1",
                [id],
            )?;
            Ok(None)
        }
        Err((Refusal::Drop, _)) => Ok(None),
    }
}

/// The JSON of an address row (never the address).
pub fn address_json(r: &EmailAddressRow) -> Value {
    json!({
        "id": r.id, "conversation": r.conversation, "created_by": r.created_by,
        "allow_bulk": r.allow_bulk, "disabled": r.disabled,
        "created": r.created, "last_used": r.last_used,
    })
}
