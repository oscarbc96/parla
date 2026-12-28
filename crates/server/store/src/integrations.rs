//! Installable integrations (protocol 9.13): OAuth clients, installs as bot
//! users with limited tokens, and uninstalls.

use crate::db::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::admin;
use super::automation::{administers, check_text, insert_pat, is_admin_role, remove_bot};
use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::sqlite::SqliteStorage;
use super::types::{Committed, NewUser};
use crate::auth::pat;
use crate::auth::tokens::{ct_eq_str, random_token, sha256_hex};

pub const MAX_CLIENTS: i64 = 20;
fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

#[derive(Clone, Debug)]
pub struct ClientRow {
    pub id: String,
    pub workspace: String,
    pub name: String,
    pub description: String,
    pub redirect_uris: Vec<String>,
    pub scopes: Vec<String>,
    pub created: u64,
    /// What the app may ask a member for (protocol 9.13a).
    pub user_scopes: Vec<String>,
    /// An administrator approved the app for members' user tokens.
    pub approved: bool,
}

impl ClientRow {
    pub fn json(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "description": self.description,
            "redirect_uris": self.redirect_uris, "scopes": self.scopes, "created": self.created,
            "user_scopes": self.user_scopes, "approved": self.approved,
            "scope_descriptions": crate::lang::scope_descriptions(&self.scopes),
        })
    }
}

/// What an install produced.
#[derive(Clone, Debug)]
pub struct Installed {
    pub workspace: String,
    pub bot: String,
    pub installation: String,
    pub token: String,
    /// The id of the token row (for linking it to the code it came from).
    pub token_id: String,
    pub scope: String,
}

const CLIENT_COLS: &str =
    "id, workspace, name, description, redirect_uris, scopes, created, user_scopes, approved";

fn client_of(r: &crate::db::Row) -> rusqlite::Result<ClientRow> {
    let uris: String = r.get(4)?;
    let scopes: String = r.get(5)?;
    Ok(ClientRow {
        id: r.get(0)?,
        workspace: r.get(1)?,
        name: r.get(2)?,
        description: r.get(3)?,
        redirect_uris: serde_json::from_str(&uris).unwrap_or_default(),
        scopes: scopes.split_whitespace().map(str::to_owned).collect(),
        created: u(r.get(6)?),
        user_scopes: r
            .get::<_, String>(7)?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        approved: r.get::<_, i64>(8)? != 0,
    })
}

fn require_admin(conn: &Connection, ws: &str, actor: &str) -> Result<()> {
    let role = ops::require_ws_member(conn, ws, actor)?;
    if is_admin_role(&role) {
        Ok(())
    } else {
        Err(StoreError::Forbidden(
            "only workspace administrators do that".into(),
        ))
    }
}

/// An absolute `https` URL without credentials or fragment (or an `http`
/// loopback address when `allow_loopback`).
pub fn valid_redirect(uri: &str, allow_loopback: bool) -> bool {
    if uri.len() > 512
        || uri
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let Ok(p) = url::Url::parse(uri) else {
        return false;
    };
    if p.fragment().is_some()
        || !p.username().is_empty()
        || p.password().is_some()
        || p.host_str().is_none()
    {
        return false;
    }
    match p.scheme() {
        "https" => true,
        "http" => allow_loopback && p.host_str() == Some("127.0.0.1"),
        _ => false,
    }
}

pub(crate) fn client_row(conn: &Connection, id: &str) -> Result<Option<ClientRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {CLIENT_COLS} FROM integration_clients WHERE id = ?1"),
            [id],
            client_of,
        )
        .optional()?)
}

fn uninstall_tx(t: &mut Tx, ws: &str, integration: &str) -> Result<Vec<String>> {
    let bot: Option<String> = t
        .conn
        .query_row(
            "SELECT bot FROM integrations WHERE id = ?1 AND workspace = ?2",
            [integration, ws],
            |r| r.get(0),
        )
        .optional()?;
    let Some(bot) = bot else {
        return Err(StoreError::NotFound("integration".into()));
    };
    let toks: Vec<String> = {
        let mut st = t.conn.prepare("SELECT id FROM pats WHERE user = ?1")?;
        st.query_map([&bot], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    super::automation::announce_uninstall(t, ws, &bot)?;
    remove_bot(t, ws, &bot)?;
    t.conn
        .execute("DELETE FROM integrations WHERE id = ?1", [integration])?;
    Ok(toks)
}

fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_owned();
    let s: String = s.chars().take(24).collect();
    if s.is_empty() {
        "integration".into()
    } else {
        s
    }
}

/// The body of an install, inside the caller's transaction. The installation
/// is `installer`'s; `actor` is who made it happen, which its record names.
pub(crate) fn install_tx(
    t: &mut Tx,
    actor: &str,
    client: &str,
    installer: &str,
    scope: &str,
) -> Result<Installed> {
    let c = client_row(t.conn, client)?.ok_or_else(|| StoreError::NotFound("client".into()))?;
    let ws = c.workspace.clone();
    let requested: Vec<String> = scope.split_whitespace().map(str::to_owned).collect();
    let scopes = pat::normalize(&requested).map_err(|m| bad(&m))?;
    if scopes.iter().any(|s| !c.scopes.contains(s)) {
        return Err(bad("scope is wider than the client's"));
    }
    let existing: Option<(String, String)> = t
        .conn
        .query_row(
            "SELECT id, bot FROM integrations WHERE client = ?1 AND workspace = ?2",
            [client, &ws],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (installation, bot) = match existing {
        Some((id, bot)) => {
            // Only the installer reinstalls: it hands them a token of the
            // bot. The consent page has no `admin` scope to ask for, so an
            // admin replaces another member's install by uninstalling it
            // first. Widening the scopes needs an admin besides.
            let role = ops::require_ws_member(t.conn, &ws, installer)?;
            let (by, old): (String, String) = t.conn.query_row(
                "SELECT installed_by, scopes FROM integrations WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let admin = is_admin_role(&role);
            if by != installer {
                return Err(StoreError::Forbidden(
                    "someone else installed this integration; only they reinstall it".into(),
                ));
            }
            let had: Vec<&str> = old.split_whitespace().collect();
            if !admin && scopes.iter().any(|s| !had.contains(&s.as_str())) {
                return Err(StoreError::Forbidden(
                    "only an admin widens the scopes of an integration".into(),
                ));
            }
            t.conn
                .execute("UPDATE pats SET revoked = 1 WHERE user = ?1", [&bot])?;
            t.conn.execute(
                "UPDATE integrations SET scopes = ?2 WHERE id = ?1",
                [&id, &scopes.join(" ")],
            )?;
            (id, bot)
        }
        None => {
            let base = slug(&c.name);
            let mut bot = None;
            for n in 0..20 {
                let handle = if n == 0 {
                    base.clone()
                } else {
                    format!("{base}-{}", n + 1)
                };
                match ops::create_user(
                    t,
                    NewUser {
                        handle,
                        email: None,
                        display_name: c.name.clone(),
                        real_name: None,
                        is_bot: true,
                        org_role: "member".into(),
                    },
                ) {
                    Ok(u) => {
                        bot = Some(u.id);
                        break;
                    }
                    Err(StoreError::Conflict(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            let bot = bot.ok_or_else(|| StoreError::Conflict("no free handle".into()))?;
            ops::add_workspace_member(t, &ws, &bot, "member")?;
            t.conn.execute(
                        "INSERT INTO bots (id, workspace, owner, description, created) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![bot, ws, installer, c.description, i(t.now)],
                    )?;
            let id = new_id("in_");
            t.conn.execute(
                        "INSERT INTO integrations (id, workspace, client, bot, scopes, installed_by, created)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![id, ws, client, bot, scopes.join(" "), installer, i(t.now)],
                    )?;
            (id, bot)
        }
    };
    let token = format!("{}{}", pat::TOKEN_PREFIX, random_token(32));
    let shown = token[..pat::SHOWN_PREFIX].to_owned();
    let pat = insert_pat(t, &bot, &c.name, &shown, &sha256_hex(&token), &scopes, None)?;
    super::access_logs::log_integration(
        t.conn,
        t.now,
        &ws,
        installer,
        "app_installed",
        "app",
        &c.id,
        &c.name,
    )?;
    let ids = [("bot", &*bot), ("installation", &*installation)];
    t.record_admin("app.installed", actor, Some(&ws), ("app", client), &ids)?;
    Ok(Installed {
        workspace: ws,
        bot,
        installation,
        token,
        token_id: pat.id,
        scope: scopes.join(" "),
    })
}

impl SqliteStorage {
    #[allow(clippy::too_many_arguments)]
    pub fn create_client(
        &self,
        ws: &str,
        actor: &str,
        name: &str,
        description: &str,
        redirect_uris: &[String],
        scopes: &[String],
        user_scopes: &[String],
        allow_loopback: bool,
    ) -> Result<Committed<(ClientRow, String)>> {
        self.write(|t| {
            require_admin(t.conn, ws, actor)?;
            check_text(name, "name", 1, 80)?;
            check_text(description, "description", 0, 300)?;
            if redirect_uris.is_empty()
                || redirect_uris.len() > 5
                || redirect_uris.iter().any(|r| !valid_redirect(r, allow_loopback))
            {
                return Err(bad("redirect_uris are 1 to 5 absolute https URLs without fragment or credentials"));
            }
            if (scopes.is_empty() && user_scopes.is_empty())
                || scopes.iter().any(|s| s == "admin" || !crate::auth::scopes::known(s))
            {
                return Err(bad("scopes are named scopes"));
            }
            let user_scopes = super::app_grants::normalize(user_scopes)?;
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM integration_clients WHERE workspace = ?1",
                [ws],
                |r| r.get(0),
            )?;
            if n >= MAX_CLIENTS {
                return Err(StoreError::TooLarge(format!("at most {MAX_CLIENTS} clients")));
            }
            // Writing implies reading, as for tokens.
            let norm = if scopes.is_empty() {
                vec![]
            } else {
                pat::normalize(scopes).map_err(|m| bad(&m))?
            };
            let id = new_id("ic_");
            let secret = format!("ics_{}", random_token(32));
            t.conn.execute(
                "INSERT INTO integration_clients (id, workspace, name, description, redirect_uris, scopes, secret_hash, created_by, created, user_scopes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id, ws, name.trim(), description.trim(), json!(redirect_uris).to_string(),
                    norm.join(" "), sha256_hex(&secret), actor, i(t.now), user_scopes.join(" ")
                ],
            )?;
            super::access_logs::log_integration(
                t.conn, t.now, ws, actor, "app_created", "app", &id, name.trim(),
            )?;
            t.record_admin("app.created", actor, Some(ws), ("app", &id), &[])?;
            Ok((client_row(t.conn, &id)?.expect("just inserted"), secret))
        })
    }

    /// Narrows the scopes of a client: it, its installations and their bots'
    /// tokens keep only what `keep` names. Adding a scope is refused (a new
    /// client or an install approval does that). Returns the client and the
    /// tokens revoked for having nothing left.
    pub fn narrow_client_scopes(
        &self,
        ws: &str,
        actor: &str,
        client: &str,
        keep: &[String],
    ) -> Result<Committed<(ClientRow, super::automation::Narrowed)>> {
        self.write(|t| {
            require_admin(t.conn, ws, actor)?;
            let c = client_row(t.conn, client)?
                .filter(|c| c.workspace == ws)
                .ok_or_else(|| StoreError::NotFound("client".into()))?;
            if keep.iter().any(|k| !c.scopes.contains(k)) {
                return Err(bad(
                    "scopes can only be removed here; adding one needs a new install approval",
                ));
            }
            let left = super::automation::narrowed(&c.scopes.join(" "), keep);
            t.conn.execute(
                "UPDATE integration_clients SET scopes = ?2 WHERE id = ?1",
                [client, &left.join(" ")],
            )?;
            let bots: Vec<String> = {
                let mut st = t
                    .conn
                    .prepare("SELECT bot FROM integrations WHERE client = ?1 AND workspace = ?2")?;
                st.query_map([client, ws], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            let mut all = super::automation::Narrowed::default();
            for b in bots {
                let n = super::automation::narrow_scopes_of(t, &b, &left)?;
                all.revoked.extend(n.revoked);
                all.narrowed.extend(n.narrowed);
            }
            if left != c.scopes {
                t.record_admin("app.scopes_narrowed", actor, Some(ws), ("app", client), &[])?;
            }
            Ok((client_row(t.conn, client)?.expect("just updated"), all))
        })
    }

    pub fn list_clients(&self, ws: &str, actor: &str) -> Result<Vec<ClientRow>> {
        self.read(|c| {
            require_admin(c, ws, actor)?;
            let mut st = c.prepare(&format!(
                "SELECT {CLIENT_COLS} FROM integration_clients WHERE workspace = ?1 ORDER BY created, id"
            ))?;
            Ok(st.query_map([ws], client_of)?.collect::<std::result::Result<_, _>>()?)
        })
    }

    pub fn rotate_client_secret(
        &self,
        ws: &str,
        actor: &str,
        id: &str,
    ) -> Result<Committed<String>> {
        self.write(|t| {
            require_admin(t.conn, ws, actor)?;
            let secret = format!("ics_{}", random_token(32));
            let n = t.conn.execute(
                "UPDATE integration_clients SET secret_hash = ?3 WHERE id = ?1 AND workspace = ?2",
                [id, ws, &sha256_hex(&secret)],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("client".into()));
            }
            let name = client_row(t.conn, id)?.map(|c| c.name).unwrap_or_default();
            super::access_logs::log_integration(
                t.conn,
                t.now,
                ws,
                actor,
                "app_secret_rotated",
                "app",
                id,
                &name,
            )?;
            t.record_admin("app.secret_rotated", actor, Some(ws), ("app", id), &[])?;
            Ok(secret)
        })
    }

    /// Deletes a client and uninstalls what it installed. The token ids that
    /// were revoked, to close their sockets.
    pub fn delete_client(&self, ws: &str, actor: &str, id: &str) -> Result<Committed<Vec<String>>> {
        self.write(|t| {
            require_admin(t.conn, ws, actor)?;
            if client_row(t.conn, id)?.is_none_or(|c| c.workspace != ws) {
                return Err(StoreError::NotFound("client".into()));
            }
            let installs: Vec<String> = {
                let mut st = t
                    .conn
                    .prepare("SELECT id FROM integrations WHERE client = ?1")?;
                st.query_map([id], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            let mut toks = vec![];
            for x in installs {
                toks.extend(uninstall_tx(t, ws, &x)?);
            }
            let name = client_row(t.conn, id)?.map(|c| c.name).unwrap_or_default();
            // Grants of the app end with it.
            super::app_grants::revoke_client_tx(t, ws, actor, id)?;
            t.conn
                .execute("DELETE FROM integration_clients WHERE id = ?1", [id])?;
            super::access_logs::log_integration(
                t.conn,
                t.now,
                ws,
                actor,
                "app_removed",
                "app",
                id,
                &name,
            )?;
            t.record_admin("app.deleted", actor, Some(ws), ("app", id), &[])?;
            Ok(toks)
        })
    }

    pub fn client_by_id(&self, id: &str) -> Result<Option<ClientRow>> {
        self.read(|c| client_row(c, id))
    }

    /// Compares the secret in constant time (a missing client costs the same).
    pub fn client_secret_ok(&self, id: &str, secret: &str) -> Result<bool> {
        self.read(|c| {
            let h: Option<String> = c
                .query_row(
                    "SELECT secret_hash FROM integration_clients WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            let given = sha256_hex(secret);
            let ok = ct_eq_str(&given, h.as_deref().unwrap_or(&"0".repeat(64)));
            Ok(ok && h.is_some())
        })
    }

    /// May `user` approve an install in `ws`: admins, or members when the
    /// permission `install_integrations` allows.
    pub fn may_install(&self, ws: &str, user: &str) -> Result<bool> {
        self.read(
            |c| match admin::require_policy(c, ws, user, "install_integrations") {
                Ok(_) => Ok(true),
                Err(StoreError::PolicyForbidden { .. } | StoreError::NotFound(_)) => Ok(false),
                Err(e) => Err(e),
            },
        )
    }

    pub fn workspace_name(&self, ws: &str) -> Result<String> {
        self.read(|c| Ok(ops::workspace_info(c, ws)?.name))
    }

    /// Installs (or reinstalls) the client's integration for `installer`, who
    /// approved it with the code of `code_hash`. `Gone` when their access
    /// ended since.
    pub fn install_integration(
        &self,
        client: &str,
        installer: &str,
        scope: &str,
        code_hash: &str,
    ) -> Result<Committed<Installed>> {
        self.write(|t| {
            let c =
                client_row(t.conn, client)?.ok_or_else(|| StoreError::NotFound("client".into()))?;
            super::identity::require_app_approver(t.conn, &c.workspace, installer, code_hash)?;
            install_tx(t, installer, client, installer, scope)
        })
    }

    /// May `user` approve an install of `client` in `ws`: as `may_install`, or
    /// because the user already holds the integration (an admin approved a
    /// request, and the app's consent page completes the install).
    pub fn may_install_client(&self, ws: &str, user: &str, client: &str) -> Result<bool> {
        if self.may_install(ws, user)? {
            return Ok(true);
        }
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM integrations
                 WHERE workspace = ?1 AND client = ?2 AND installed_by = ?3)",
                [ws, client, user],
                |r| r.get(0),
            )?)
        })
    }

    /// Whether another member than `user` holds the install of `client` in
    /// `ws`: the consent page then refuses, whatever the role of `user`.
    pub fn installed_by_other(&self, ws: &str, user: &str, client: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM integrations
                 WHERE workspace = ?1 AND client = ?2 AND installed_by <> ?3)",
                [ws, client, user],
                |r| r.get(0),
            )?)
        })
    }

    /// An administrator sees every installation, a member their own. `admin`
    /// says whether the caller's token carries the `admin` scope; without it
    /// an administrator counts as a member (here and below).
    pub fn list_integrations(&self, ws: &str, actor: &str, admin: bool) -> Result<Vec<Value>> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, actor)?;
            let mut st = c.prepare(
                "SELECT i.id, i.client, c.name, i.bot, i.scopes, i.installed_by, i.created
                 FROM integrations i LEFT JOIN integration_clients c ON c.id = i.client
                 WHERE i.workspace = ?1 AND (?3 OR i.installed_by = ?2) ORDER BY i.created, i.id",
            )?;
            let rows = st.query_map(params![ws, actor, administers(&role, admin)], |r| {
                let scopes: String = r.get(4)?;
                let list: Vec<String> = scopes.split_whitespace().map(str::to_owned).collect();
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "client": r.get::<_, String>(1)?,
                    "name": r.get::<_, Option<String>>(2)?, "bot": r.get::<_, String>(3)?,
                    "scopes": list, "scope_descriptions": crate::lang::scope_descriptions(&list),
                    "installed_by": r.get::<_, String>(5)?, "created": u(r.get(6)?),
                }))
            })?;
            Ok(rows.collect::<std::result::Result<_, _>>()?)
        })
    }

    /// Uninstalls: administrators and the installer. The revoked token ids.
    pub fn uninstall_integration(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        id: &str,
    ) -> Result<Committed<Vec<String>>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            let by: Option<String> = t
                .conn
                .query_row(
                    "SELECT installed_by FROM integrations WHERE id = ?1 AND workspace = ?2",
                    [id, ws],
                    |r| r.get(0),
                )
                .optional()?;
            let by = by.ok_or_else(|| StoreError::NotFound("integration".into()))?;
            if by != actor && !administers(&role, admin) {
                return Err(StoreError::Forbidden(
                    "only the installer or an admin removes it".into(),
                ));
            }
            let (name, client, bot): (String, String, String) = t.conn.query_row(
                "SELECT COALESCE(c.name, ''), i.client, i.bot FROM integrations i LEFT JOIN integration_clients c ON c.id = i.client WHERE i.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            super::access_logs::log_integration(
                t.conn, t.now, ws, actor, "app_uninstalled", "app", id, &name,
            )?;
            let ids = [("bot", &*bot), ("installation", id)];
            let app = ("app", &*client);
            t.record_admin("app.uninstalled", actor, Some(ws), app, &ids)?;
            uninstall_tx(t, ws, id)
        })
    }
}
