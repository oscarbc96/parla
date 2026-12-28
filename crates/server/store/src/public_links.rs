//! Public file links (protocol 9.40.3): an unguessable token per file that
//! serves the bytes without a bearer token while the workspace allows it.

use crate::db::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::error::{Result, StoreError};
use super::files::{FileBlob, carriers, find, visible};
use super::ops::{self, i, u};
use super::sqlite::SqliteStorage;
use super::types::Committed;
use crate::auth::tokens::sha256_hex;

fn enabled(conn: &Connection, ws: &str) -> Result<bool> {
    Ok(super::admin::settings_value(conn, ws)?["public_links"]
        .as_bool()
        .unwrap_or(false))
}

fn token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// The file the caller may manage a link for.
fn manageable(conn: &Connection, ws: &str, user: &str, file: &str) -> Result<()> {
    let role = ops::require_ws_member(conn, ws, user)?;
    let row = find(conn, file)?
        .filter(|r| r.workspace.as_deref() == Some(ws) && !r.deleted)
        .ok_or_else(|| StoreError::NotFound("file".into()))?;
    if row.uploader.as_deref() != Some(user) && !matches!(role.as_str(), "owner" | "admin") {
        return Err(StoreError::Forbidden(
            "only the uploader or an admin manages the link".into(),
        ));
    }
    // The file must be visible to the caller: an admin outside the private
    // conversation that carries it, or an uploader who lost access to it,
    // cannot publish it.
    if row.uploader.as_deref() == Some(user) {
        let carried = carriers(conn, file)?;
        if !carried.is_empty()
            && !carried
                .iter()
                .any(|(c, _)| ops::require_read(conn, ws, user, c).is_ok())
        {
            return Err(StoreError::NotFound("file".into()));
        }
    } else {
        visible(conn, ws, user, file)?;
    }
    if !enabled(conn, ws)? {
        return Err(StoreError::PolicyForbidden {
            policy: "public_links",
            message: "Public links are turned off in this workspace.".into(),
        });
    }
    if !matches!(row.state.as_str(), "uploaded" | "attached") {
        return Err(StoreError::Conflict("the file is not complete".into()));
    }
    Ok(())
}

/// The token is shown once, when the link is created; only its hash is stored.
fn link_json(token: Option<&str>, created: u64) -> Value {
    match token {
        Some(t) => json!({ "token": t, "created": created }),
        None => json!({ "created": created }),
    }
}

impl SqliteStorage {
    /// Whether the workspace lets people publish files.
    pub fn public_links_allowed(&self, ws: &str, user: &str) -> Result<bool> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            enabled(c, ws)
        })
    }

    /// Creates the link, or returns the existing one; `true` when new.
    pub fn put_public_link(
        &self,
        ws: &str,
        user: &str,
        file: &str,
    ) -> Result<Committed<(Value, bool)>> {
        self.write(|t| {
            manageable(t.conn, ws, user, file)?;
            let found: Option<(String, i64)> = t
                .conn
                .query_row(
                    "SELECT token, created FROM public_links WHERE file = ?1",
                    [file],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((_, created)) = found {
                return Ok((link_json(None, u(created)), false));
            }
            let tok = token();
            t.conn.execute(
                "INSERT INTO public_links (token, file, workspace, created, created_by) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![sha256_hex(&tok), file, ws, i(t.now), user],
            )?;
            Ok((link_json(Some(&tok), t.now), true))
        })
    }

    pub fn get_public_link(&self, ws: &str, user: &str, file: &str) -> Result<Value> {
        self.read(|c| {
            manageable(c, ws, user, file)?;
            let (_, created): (String, i64) = c
                .query_row(
                    "SELECT token, created FROM public_links WHERE file = ?1",
                    [file],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("public link".into()))?;
            Ok(link_json(None, u(created)))
        })
    }

    pub fn delete_public_link(&self, ws: &str, user: &str, file: &str) -> Result<Committed<()>> {
        self.write(|t| {
            // Revoking works even when the setting was turned off since.
            let role = ops::require_ws_member(t.conn, ws, user)?;
            let row = find(t.conn, file)?
                .filter(|r| r.workspace.as_deref() == Some(ws))
                .ok_or_else(|| StoreError::NotFound("file".into()))?;
            if row.uploader.as_deref() != Some(user) && !matches!(role.as_str(), "owner" | "admin")
            {
                return Err(StoreError::Forbidden(
                    "only the uploader or an admin manages the link".into(),
                ));
            }
            t.conn
                .execute("DELETE FROM public_links WHERE file = ?1", [file])?;
            Ok(())
        })
    }

    /// The workspace and bytes a token names, when the link is live: not revoked, the file
    /// not deleted and the workspace setting on.
    pub fn public_blob(&self, token: &str) -> Result<Option<(String, FileBlob)>> {
        self.read(|c| {
            let ws_file: Option<(String, String)> = c
                .query_row(
                    "SELECT workspace, file FROM public_links WHERE token = ?1",
                    [sha256_hex(token)],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((ws, file)) = ws_file else {
                return Ok(None);
            };
            if !enabled(c, &ws)? {
                return Ok(None);
            }
            let Some(row) = find(c, &file)? else {
                return Ok(None);
            };
            // The link stops serving when its uploader is deactivated or has
            // left the workspace.
            let live: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM users u JOIN memberships m ON m.user = u.id AND m.workspace = ?2
                               WHERE u.id = ?1 AND u.deactivated = 0)",
                params![row.uploader, ws],
                |r| r.get(0),
            )?;
            if !live {
                return Ok(None);
            }
            match (row.deleted, row.state.as_str(), row.sha256) {
                (false, "uploaded" | "attached", Some(sha256)) => Ok(Some((ws, FileBlob {
                    id: row.id,
                    name: row.name,
                    mime: row.mime,
                    size: row.size,
                    sha256,
                    width: row.width,
                    height: row.height,
                }))),
                _ => Ok(None),
            }
        })
    }
}
