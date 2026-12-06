//! Mentions and comments in documents notify people through activity items
//! (`document_mention`, `document_comment`). Only a `user` inline of a body
//! (or the `mentions` list of a comment) names a person; text is never
//! parsed. Nobody is told who cannot read the document, nobody twice for the
//! same mention (even when it is removed and added back), and the author of the change is never told.

use std::collections::BTreeSet;

use crate::store::db::{Connection, params};
use parla_protocol::Content;

use super::activity;
use super::documents::DocRow;
use super::error::{Result, StoreError};
use super::ops::{self, Tx};

/// People one body edit tells, and mentions one comment may carry.
pub const MAX_MENTIONS: usize = 20;
/// Earlier commenters one comment tells.
const COMMENTERS_CAP: usize = 100;

/// A comment's `mentions`: at most [`MAX_MENTIONS`] distinct ids.
pub(crate) fn check_mentions(ids: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for id in ids {
        if id.is_empty() || id.len() > 100 || id.chars().any(char::is_control) {
            return Err(StoreError::InvalidRequest("mentions are user ids".into()));
        }
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    if out.len() > MAX_MENTIONS {
        return Err(StoreError::InvalidRequest(format!(
            "a comment names at most {MAX_MENTIONS} people"
        )));
    }
    Ok(out)
}

/// Whether `user` is an active member who can still see the document.
pub(crate) fn may_hear(conn: &Connection, ws: &str, d: &DocRow, user: &str) -> Result<bool> {
    may_hear_id(conn, ws, &d.id, user)
}

/// [`may_hear`] by document id, for the push and the digest that are built
/// later than the notification: access is checked again at delivery.
pub(crate) fn may_hear_id(conn: &Connection, ws: &str, doc: &str, user: &str) -> Result<bool> {
    if ops::workspace_role(conn, ws, user)?.is_none() || super::people::is_deactivated(conn, user)?
    {
        return Ok(false);
    }
    let sql = format!(
        "SELECT {}",
        activity::document_visible_sql("?1", "?2", "?3")
    );
    Ok(conn.query_row(&sql, params![doc, user, ws], |r| r.get(0))?)
}

fn told(conn: &Connection, doc: &str, source: &str) -> Result<BTreeSet<String>> {
    let mut st = conn
        .prepare_cached("SELECT user FROM document_mentions WHERE document = ?1 AND source = ?2")?;
    Ok(st
        .query_map(params![doc, source], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Tells the people in `now` who were not told for `source` before. Nobody is
/// told twice for one source, even when the mention is removed and added back. `except` is who made the change.
#[allow(clippy::too_many_arguments)]
fn sync(
    tx: &mut Tx,
    ws: &str,
    d: &DocRow,
    source: &str,
    comment: Option<&str>,
    now: &BTreeSet<String>,
    actor: &str,
    skip: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    // Records stay when a mention is removed: putting it back is not news.
    let before = told(tx.conn, &d.id, source)?;
    let mut notified = BTreeSet::new();
    for user in now.difference(&before).take(MAX_MENTIONS) {
        if user == actor {
            continue;
        }
        if !may_hear(tx.conn, ws, d, user)? {
            continue;
        }
        tx.conn.execute(
            "INSERT OR IGNORE INTO document_mentions (document, source, user) VALUES (?1, ?2, ?3)",
            params![d.id, source, user],
        )?;
        if !skip.contains(user) {
            activity::add_document(tx, ws, user, "document_mention", &d.id, comment, actor)?;
            super::push::on_document(tx, ws, user, d, "document_mention", actor, comment)?;
            super::notify::on_document(tx, ws, user, d, "document_mention")?;
        }
        notified.insert(user.clone());
    }
    Ok(notified)
}

/// The body of `d` was written (a new document or a new revision).
pub(crate) fn on_body(tx: &mut Tx, ws: &str, d: &DocRow, actor: &str) -> Result<()> {
    // Cheap exit: no `user` inline in the body, so nobody is named (the
    // records of earlier mentions stay).
    if !d.content_json.contains("\"user\"") {
        return Ok(());
    }
    let content: Content = serde_json::from_str(&d.content_json)?;
    let now = super::mentions::scan(&content).users;
    sync(tx, ws, d, "body", None, &now, actor, &BTreeSet::new())?;
    Ok(())
}

/// A comment was added: mentioned readers hear once, and the author of the
/// document and the earlier commenters hear of the comment.
pub(crate) fn on_comment(
    tx: &mut Tx,
    ws: &str,
    d: &DocRow,
    cid: &str,
    author: &str,
    mentions: &[String],
) -> Result<()> {
    let named: BTreeSet<String> = mentions.iter().cloned().collect();
    let told_now = sync(tx, ws, d, cid, Some(cid), &named, author, &BTreeSet::new())?;
    let mut who: BTreeSet<String> = BTreeSet::new();
    who.insert(d.author.clone());
    let mut st = tx.conn.prepare_cached(
        "SELECT DISTINCT author FROM document_comments WHERE document = ?1 AND id <> ?2 LIMIT ?3",
    )?;
    let earlier: Vec<String> = st
        .query_map(params![d.id, cid, COMMENTERS_CAP as i64], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    who.extend(earlier);
    who.remove(author);
    for user in who {
        // One item per person and comment: a mention already told them.
        if told_now.contains(&user) || !may_hear(tx.conn, ws, d, &user)? {
            continue;
        }
        activity::add_document(tx, ws, &user, "document_comment", &d.id, Some(cid), author)?;
        super::push::on_document(tx, ws, &user, d, "document_comment", author, Some(cid))?;
        super::notify::on_document(tx, ws, &user, d, "document_comment")?;
    }
    Ok(())
}

/// A comment's mentions changed: only the people newly named hear.
pub(crate) fn on_comment_edited(
    tx: &mut Tx,
    ws: &str,
    d: &DocRow,
    cid: &str,
    author: &str,
    mentions: &[String],
) -> Result<()> {
    let named: BTreeSet<String> = mentions.iter().cloned().collect();
    sync(tx, ws, d, cid, Some(cid), &named, author, &BTreeSet::new())?;
    Ok(())
}

/// A comment is gone: its mention records go with it.
pub(crate) fn on_comment_deleted(conn: &Connection, doc: &str, cid: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM document_mentions WHERE document = ?1 AND source = ?2",
        params![doc, cid],
    )?;
    Ok(())
}
