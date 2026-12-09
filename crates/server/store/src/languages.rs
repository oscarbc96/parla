//! Languages of the server's pages and mail (protocol 6.4a): the
//! organisation default, and each member's own preference (`users.locale`).

use serde_json::Value;

use super::db::{Connection, OptionalExtension, params};
use super::error::{Result, StoreError};
use super::sqlite::SqliteStorage;
use crate::lang::{self, Lang};

/// The organisation's default language, when one is set.
pub(crate) fn default_language(conn: &Connection) -> Result<Option<Lang>> {
    let v = super::admin::org_settings_value(conn)?;
    Ok(v["default_language"].as_str().and_then(Lang::from_code))
}

/// A member's stored preference (`en`, `es` or `ca`), none when unset or when
/// the stored value is a language the server has no texts for.
pub(crate) fn stored_language(conn: &Connection, user: &str) -> Result<Option<String>> {
    let l: Option<Option<String>> = conn
        .query_row("SELECT locale FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(lang::from_stored(l.flatten().as_deref()).map(|l| l.code().to_owned()))
}

/// Validates the `language` of a profile patch and stores it.
pub(crate) fn set_language(conn: &Connection, user: &str, v: &Option<String>) -> Result<()> {
    if let Some(l) = v
        && Lang::from_code(l).is_none()
    {
        return Err(StoreError::InvalidRequest(
            "language is en, es or ca".into(),
        ));
    }
    conn.execute(
        "UPDATE users SET locale = ?2 WHERE id = ?1",
        params![user, v],
    )?;
    Ok(())
}

/// The `default_language` of an organisation settings patch: `Some(None)` to
/// clear it, `Some(Some(l))` to set it, `None` when the patch has no such key.
pub(crate) fn patch_default(settings: &mut Value, patch: &Value) -> Result<()> {
    let Some(x) = patch.get("default_language") else {
        return Ok(());
    };
    match x {
        Value::Null => {
            if let Some(o) = settings.as_object_mut() {
                o.remove("default_language");
            }
        }
        Value::String(s) if Lang::from_code(s).is_some() => {
            settings["default_language"] = Value::String(s.clone());
        }
        _ => {
            return Err(StoreError::InvalidRequest(
                "default_language is en, es, ca or null".into(),
            ));
        }
    }
    Ok(())
}

impl SqliteStorage {
    /// The organisation default language.
    pub fn org_default_language(&self) -> Result<Option<Lang>> {
        self.read(default_language)
    }

    /// The language to mail a person: their own preference (found by user id,
    /// else by address), else the organisation default, else English.
    pub fn mail_language(&self, user: Option<&str>, email: Option<&str>) -> Result<Lang> {
        self.read(|c| {
            let mut own: Option<String> = None;
            if let Some(u) = user {
                own = stored_language(c, u)?;
            } else if let Some(e) = email {
                own = c
                    .query_row(
                        "SELECT locale FROM users WHERE lower(email) = lower(?1) AND deactivated = 0 LIMIT 1",
                        [e],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten();
            }
            if let Some(l) = lang::from_stored(own.as_deref()) {
                return Ok(l);
            }
            Ok(default_language(c)?.unwrap_or_default())
        })
    }

    /// Keeps `lang` as the member's preference when they have none.
    pub fn adopt_language(&self, user: &str, lang: Lang) -> Result<()> {
        self.write(|t| {
            t.conn.execute(
                "UPDATE users SET locale = ?2 WHERE id = ?1 AND (locale IS NULL OR locale = '')",
                params![user, lang.code()],
            )?;
            Ok(())
        })
        .map(|_| ())
    }
}
