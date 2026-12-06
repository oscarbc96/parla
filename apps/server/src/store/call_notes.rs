//! Call notes (protocol 9.40.7): a notes document attached to a call, made on
//! first use and shared with the call's conversation.

use crate::store::db::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::clock::new_id;
use super::documents::{self, Created};
use super::error::{Result, StoreError};
use super::ops::{self, i};
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// `{ call, participants }` of the notes document `doc`, when it is one.
pub(crate) fn extra(conn: &Connection, doc: &str) -> Result<Option<Value>> {
    let call: Option<String> = conn
        .query_row(
            "SELECT call FROM call_notes WHERE document = ?1",
            [doc],
            |r| r.get(0),
        )
        .optional()?;
    let Some(call) = call else {
        return Ok(None);
    };
    let mut st = conn.prepare_cached(
        "SELECT user FROM call_participants WHERE call = ?1 ORDER BY joined, user",
    )?;
    let who: Vec<String> = st
        .query_map([&call], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(Some(json!({ "call": call, "participants": who })))
}

/// The block that links a finished call's message to its notes.
pub(crate) fn link_block(conn: &Connection, call: &str) -> Result<Option<Value>> {
    let found: Option<(String, String)> = conn
        .query_row(
            "SELECT d.id, d.title FROM call_notes n JOIN documents d ON d.id = n.document WHERE n.call = ?1",
            [call],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(found.map(|(id, title)| json!({ "type": "document_link", "document": id, "title": title })))
}

fn date_of(us: u64) -> String {
    let days = (us / 86_400_000_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

impl SqliteStorage {
    /// The notes document of `call` as `user` sees it; created on first use.
    pub fn call_notes(&self, ws: &str, user: &str, call: &str) -> Result<Committed<Value>> {
        self.write(|t| {
            let (conv, started): (String, u64) = t
                .conn
                .query_row(
                    "SELECT conversation, started FROM calls WHERE id = ?1 AND workspace = ?2",
                    [call, ws],
                    |r| Ok((r.get(0)?, ops::u(r.get(1)?))),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("call".into()))?;
            ops::require_member(t.conn, ws, user, &conv)?;
            let existing: Option<String> = t
                .conn
                .query_row("SELECT document FROM call_notes WHERE call = ?1", [call], |r| r.get(0))
                .optional()?;
            let id = match existing {
                Some(id) => id,
                None => {
                    let title = format!("Call notes {}", date_of(started));
                    let Created::Doc(d) = documents::create_in(t, ws, user, &title, None, None)?
                    else {
                        return Err(StoreError::Internal("a standalone document exists".into()));
                    };
                    t.conn.execute(
                        "INSERT INTO document_shares (id, document, user, conversation, permission, created)
                         VALUES (?1, ?2, NULL, ?3, 'edit', ?4)",
                        params![new_id("shr_"), d.id, conv, i(t.now)],
                    )?;
                    t.conn.execute(
                        "INSERT INTO call_notes (call, document) VALUES (?1, ?2)",
                        params![call, d.id],
                    )?;
                    // The share changes who may read it: announce again.
                    documents::announce(t, ws, &d.id)?;
                    d.id.clone()
                }
            };
            let d = documents::load_row(t.conn, ws, &id)?;
            documents::summary(t.conn, ws, user, &d)
        })
    }
}
