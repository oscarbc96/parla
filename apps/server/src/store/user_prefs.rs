//! Synced general user preferences (P 9.1): one small bounded JSON object per
//! person, shared by all their devices and workspaces. Two keys are known
//! (`skin_tone`, `frequent_emoji`); any other key is the client's own.

use crate::store::db::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use super::error::{Result, StoreError};
use super::ops::{Tx, i};
use super::people::user_workspaces;
use super::reactions::validate_emoji;
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Most keys in the document.
pub const MAX_KEYS: usize = 64;
/// Largest serialized document, bytes.
pub const MAX_BYTES: usize = 16 * 1024;
/// Most emoji in `frequent_emoji`.
pub const MAX_FREQUENT: usize = 42;

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

fn valid_key(k: &str) -> bool {
    (1..=48).contains(&k.len())
        && k.bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

fn check(key: &str, v: &Value) -> Result<()> {
    match key {
        "skin_tone" => match v.as_u64() {
            Some(0..=5) => Ok(()),
            _ => Err(bad("skin_tone is a whole number from 0 to 5")),
        },
        "frequent_emoji" => {
            let ok = v.as_array().is_some_and(|a| {
                a.len() <= MAX_FREQUENT
                    && a.iter()
                        .all(|e| e.as_str().is_some_and(|s| validate_emoji(s).is_ok()))
            });
            if ok {
                Ok(())
            } else {
                Err(bad(&format!(
                    "frequent_emoji is a list of at most {MAX_FREQUENT} emoji"
                )))
            }
        }
        _ => Ok(()),
    }
}

pub(crate) fn load(conn: &Connection, user: &str) -> Result<Map<String, Value>> {
    let doc: Option<String> = conn
        .query_row(
            "SELECT doc_json FROM user_prefs WHERE user = ?1",
            [user],
            |r| r.get(0),
        )
        .optional()?;
    Ok(doc
        .and_then(|d| serde_json::from_str::<Value>(&d).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default())
}

/// Whether a whole document (an imported one) is what `patch` would accept:
/// valid keys and values, at most [`MAX_KEYS`] keys and [`MAX_BYTES`] bytes.
pub(crate) fn validate_document(doc: &Map<String, Value>) -> Result<()> {
    for (k, v) in doc {
        if !valid_key(k) {
            return Err(bad(
                "a key is 1 to 48 characters of a to z, 0 to 9, _ . and -",
            ));
        }
        check(k, v)?;
    }
    if doc.len() > MAX_KEYS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_KEYS} preference keys"
        )));
    }
    if serde_json::to_string(doc)?.len() > MAX_BYTES {
        return Err(StoreError::TooLarge(format!(
            "preferences are at most {MAX_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Merges `patch` (`null` removes a key) into the stored document.
pub(crate) fn patch(tx: &mut Tx, user: &str, patch: &Value) -> Result<Map<String, Value>> {
    let Value::Object(p) = patch else {
        return Err(bad("the body is an object"));
    };
    let mut cur = load(tx.conn, user)?;
    let before = cur.clone();
    for (k, v) in p {
        if !valid_key(k) {
            return Err(bad(
                "a key is 1 to 48 characters of a to z, 0 to 9, _ . and -",
            ));
        }
        if v.is_null() {
            cur.remove(k);
        } else {
            check(k, v)?;
            cur.insert(k.clone(), v.clone());
        }
    }
    if cur.len() > MAX_KEYS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_KEYS} preference keys"
        )));
    }
    let doc = serde_json::to_string(&cur)?;
    if doc.len() > MAX_BYTES {
        return Err(StoreError::TooLarge(format!(
            "preferences are at most {MAX_BYTES} bytes"
        )));
    }
    if cur != before {
        tx.conn.execute(
            "INSERT INTO user_prefs (user, doc_json, updated) VALUES (?1, ?2, ?3)
             ON CONFLICT (user) DO UPDATE SET doc_json = excluded.doc_json, updated = excluded.updated",
            params![user, doc, i(tx.now)],
        )?;
        for ws in user_workspaces(tx.conn, user)? {
            tx.emit(
                &ws,
                None,
                Audience::User(user.to_owned()),
                "preferences_changed",
                json!({ "user": user }),
            )?;
        }
    }
    Ok(cur)
}

impl SqliteStorage {
    pub fn user_preferences(&self, user: &str) -> Result<Map<String, Value>> {
        self.read(|c| load(c, user))
    }

    pub fn patch_user_preferences(
        &self,
        user: &str,
        p: &Value,
    ) -> Result<Committed<Map<String, Value>>> {
        self.write(|t| patch(t, user, p))
    }
}
