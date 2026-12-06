//! Keyword notifications and email notifications (P 9.8).
//!
//! Both run inside the write transaction of the message. Their cost is
//! bounded: [`KEYWORD_SCAN_CAP`] members with keywords are checked per
//! message and [`EMAIL_SCAN_CAP`] members with email preferences are
//! considered for mail; past the caps the rest are left out.

use std::collections::{BTreeMap, BTreeSet};

use crate::store::db::{Connection, OptionalExtension, params};
use serde_json::json;

use super::error::Result;
use super::jobs;
use super::mentions::Recipients;
use super::ops::{ConvRow, Tx, i};
use super::sidebar;
use super::sqlite::SqliteStorage;
use super::types::Committed;

/// Members with keywords checked per message.
pub const KEYWORD_SCAN_CAP: usize = 500;
/// Members with email preferences considered per message.
pub const EMAIL_SCAN_CAP: usize = 1000;
/// Job kind of an email window.
pub const KIND_EMAIL: &str = "email_notify";

impl SqliteStorage {
    /// Test hook: queues a job through the real queuing path of the email
    /// window (the write marks the job armed, as a store path that queues a
    /// job does).
    #[doc(hidden)]
    pub fn queue_probe_job(&self, key: &str) -> Result<Committed<()>> {
        self.write(|tx| {
            super::jobs::enqueue(
                tx.conn,
                KIND_EMAIL,
                tx.now,
                &json!({ "ws": "w_probe", "user": "u_probe" }),
                Some(key),
            )?;
            tx.arm_job();
            Ok(())
        })
    }
}

// ---------------------------------------------------------------- keywords

/// Bytes of a message considered for keywords.
const KEYWORD_TEXT_CAP: usize = 16 * 1024;
/// Words of a keyword phrase that are compared.
const MAX_PHRASE_WORDS: usize = 5;
/// Places a phrase's first word is tried at.
const MAX_PHRASE_STARTS: usize = 256;
/// Keywords of one member that are checked.
const KEYWORDS_PER_MEMBER: usize = 100;

fn words_of(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// A message prepared once for keyword matching: its lower-cased words (the
/// first [`KEYWORD_TEXT_CAP`] bytes), looked up by set, so the cost of a
/// keyword does not depend on the length of the message.
pub(crate) struct Words {
    seq: Vec<String>,
    /// Word to the positions it occurs at (the first few).
    index: std::collections::HashMap<String, Vec<u32>>,
}

impl Words {
    pub(crate) fn new(text: &str) -> Self {
        let mut end = text.len().min(KEYWORD_TEXT_CAP);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let lc = text[..end].to_lowercase();
        let seq: Vec<String> = words_of(&lc).map(str::to_owned).collect();
        let mut index: std::collections::HashMap<String, Vec<u32>> = Default::default();
        for (pos, w) in seq.iter().enumerate() {
            let v = index.entry(w.clone()).or_default();
            if v.len() < MAX_PHRASE_STARTS {
                v.push(pos as u32);
            }
        }
        Self { seq, index }
    }

    /// Whether `keyword` occurs as whole words (a phrase of up to
    /// [`MAX_PHRASE_WORDS`] words, in order).
    pub(crate) fn matches(&self, keyword: &str) -> bool {
        let kw = keyword.to_lowercase();
        let toks: Vec<&str> = words_of(&kw).take(MAX_PHRASE_WORDS + 1).collect();
        if toks.is_empty() || toks.len() > MAX_PHRASE_WORDS {
            return false;
        }
        let Some(starts) = self.index.get(toks[0]) else {
            return false;
        };
        starts.iter().any(|&p| {
            let p = p as usize;
            p + toks.len() <= self.seq.len()
                && toks.iter().enumerate().all(|(j, t)| self.seq[p + j] == *t)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A long message of one repeated word against many long keywords: the
    /// cost must not grow with message length times keyword length times
    /// keyword count.
    #[test]
    fn a_pathological_message_is_matched_in_bounded_time() {
        let text = "a".repeat(200_000);
        let words = Words::new(&text);
        let keywords: Vec<String> = (1..=2000).map(|k| "a".repeat(k)).collect();
        let start = Instant::now();
        let hits = keywords.iter().filter(|k| words.matches(k)).count();
        assert_eq!(hits, 0);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "took {:?}",
            start.elapsed()
        );
        // Plain matches still work, whole words only, also across a phrase.
        let w = Words::new("Deploy the Blue-Green release, not the greenhouse");
        assert!(w.matches("deploy"));
        assert!(w.matches("blue green"));
        assert!(w.matches("blue-green"));
        assert!(w.matches("the greenhouse"));
        assert!(!w.matches("green house"));
        assert!(!w.matches("gree"));
        assert!(!w.matches(""));
    }
}

/// Adds to `rec.all` the members whose keywords the message `text` contains:
/// not the author, not people who muted the conversation.
pub(crate) fn add_keywords(
    conn: &Connection,
    ws: &str,
    row: &ConvRow,
    author: &str,
    text: &str,
    rec: &mut Recipients,
) -> Result<()> {
    let mut st = conn.prepare_cached(
        "SELECT s.user, s.value_json FROM conversation_members m
         JOIN user_settings s ON s.workspace = ?1 AND s.user = m.user AND s.key = 'keywords'
         WHERE m.conversation = ?2 AND m.is_muted = 0 AND m.user <> ?3 LIMIT ?4",
    )?;
    let rows = st.query_map(params![ws, row.id, author, KEYWORD_SCAN_CAP as i64], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let words = Words::new(text);
    for r in rows {
        let (user, json) = r?;
        let list: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
        if list
            .iter()
            .take(KEYWORDS_PER_MEMBER)
            .any(|k| words.matches(k))
        {
            rec.all.insert(user);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- email
//
// The rule for the digest, the one mainstream products follow: a digest is
// delayed mail, so do-not-disturb (a snooze or a schedule) does not hold it
// back; it is not an interruption. What does stop it is what turns the
// notification itself off: a muted conversation, a conversation level of
// `none`, and an email mode that does not ask for it (`off`, or `mentions`
// for plain direct messages). All of that is checked when the notification is
// queued and again when the digest is built, so a change made during the
// window counts. A VIP's message counts as a direct notification.

/// The email preferences of `user`, when they have any.
fn email_prefs(
    conn: &Connection,
    ws: &str,
    user: &str,
) -> Result<Option<parla_protocol::EmailPrefs>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT value_json FROM user_settings WHERE workspace = ?1 AND user = ?2 AND key = 'email'",
            params![ws, user],
            |r| r.get(0),
        )
        .optional()?;
    Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
}

/// Whether the mode `mode` asks for a notification of `kind`.
fn mode_wants(mode: &str, kind: &str) -> bool {
    match mode {
        "mentions" => matches!(
            kind,
            "mention" | "document_mention" | "list_comment_mention"
        ),
        "all_direct" => true,
        _ => false,
    }
}

/// Queues one pending row for `user` and arms the window's job when it is the
/// first.
fn queue(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    conversation: &str,
    ts: u64,
    kind: &str,
    delay_s: u64,
) -> Result<()> {
    tx.conn.execute(
        "INSERT OR IGNORE INTO email_pending (workspace, user, conversation, ts, kind)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![ws, user, conversation, i(ts), kind],
    )?;
    let key = format!("email:{ws}:{user}");
    let exists: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs WHERE dedupe_key = ?1)",
        [&key],
        |r| r.get(0),
    )?;
    if !exists {
        let due = tx.now + delay_s.max(1) * 1_000_000;
        jobs::enqueue(
            tx.conn,
            KIND_EMAIL,
            due,
            &json!({ "ws": ws, "user": user }),
            Some(&key),
        )?;
        tx.arm_job();
    }
    Ok(())
}

/// A notifying message was written: people whose email preference asks for
/// it get a pending row, and the first one of a window arms the job.
pub(crate) fn on_post(
    tx: &mut Tx,
    ws: &str,
    row: &ConvRow,
    author: &str,
    ts: u64,
    mentioned: &BTreeSet<String>,
) -> Result<()> {
    let direct = row.kind == "direct" || row.kind == "group";
    let mut st = tx.conn.prepare_cached(
        "SELECT s.user, s.value_json, m.is_muted, m.notify_level FROM conversation_members m
         JOIN user_settings s ON s.workspace = ?1 AND s.user = m.user AND s.key = 'email'
         JOIN users u ON u.id = m.user AND u.deactivated = 0
         WHERE m.conversation = ?2 AND m.user <> ?3 LIMIT ?4",
    )?;
    let found: Vec<(String, String, bool, String)> = st
        .query_map(params![ws, row.id, author, EMAIL_SCAN_CAP as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for (user, json, muted, level) in found {
        let Ok(p) = serde_json::from_str::<parla_protocol::EmailPrefs>(&json) else {
            continue;
        };
        if muted || level == "none" {
            continue;
        }
        let is_mention = mentioned.contains(&user);
        // A VIP's message counts as a direct notification.
        let vip = !is_mention && !direct && super::people::is_vip(tx.conn, &user, author)?;
        let kind = if is_mention { "mention" } else { "direct" };
        let wanted = match p.mode.as_str() {
            "mentions" => is_mention,
            "all_direct" => is_mention || direct || vip,
            _ => false,
        };
        if !wanted {
            continue;
        }
        queue(tx, ws, &user, &row.id, ts, kind, p.delay_s)?;
    }
    Ok(())
}

/// A mention of `user` in a document, or a comment they follow: the same
/// email preferences apply as for messages. A mention is a `mention`; a
/// comment is a direct notification (mode `all_direct`).
pub(crate) fn on_document(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    d: &super::documents::DocRow,
    ty: &str,
) -> Result<()> {
    let Some(p) = email_prefs(tx.conn, ws, user)? else {
        return Ok(());
    };
    if !mode_wants(&p.mode, ty) {
        return Ok(());
    }
    let off: bool = tx
        .conn
        .query_row("SELECT deactivated FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(true);
    if off {
        return Ok(());
    }
    if let Some(conv) = &d.conversation {
        let m: Option<(bool, String)> = tx
            .conn
            .query_row(
                "SELECT is_muted, notify_level FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                params![conv, user],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if m.is_some_and(|(muted, level)| muted || level == "none") {
            return Ok(());
        }
    }
    queue(
        tx,
        ws,
        user,
        &format!("doc:{}", d.id),
        tx.now,
        ty,
        p.delay_s,
    )
}

/// Whether `user` muted the conversation of `list` or set it to level `none`.
fn list_silent(conn: &Connection, list: &str, user: &str) -> Result<bool> {
    let m: Option<(bool, String)> = conn
        .query_row(
            "SELECT m.is_muted, m.notify_level FROM lists l
             JOIN conversation_members m ON m.conversation = l.conversation AND m.user = ?2
             WHERE l.id = ?1",
            params![list, user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(m.is_some_and(|(muted, level)| muted || level == "none"))
}

/// A list activity item was written for `user`: when their email preference
/// asks for it, queue one pending row for the digest. The item's visibility,
/// its conversation's mute and the preference are checked again when the
/// digest is built.
pub(crate) fn on_activity(tx: &mut Tx, ws: &str, user: &str, act: &str) -> Result<()> {
    let row: Option<(String, Option<String>)> = tx
        .conn
        .query_row(
            "SELECT type, list FROM activity WHERE id = ?1 AND user = ?2 AND workspace = ?3",
            params![act, user, ws],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((ty, list)) = row else {
        return Ok(());
    };
    let Some(p) = email_prefs(tx.conn, ws, user)? else {
        return Ok(());
    };
    if !mode_wants(&p.mode, &ty) {
        return Ok(());
    }
    let off: bool = tx
        .conn
        .query_row("SELECT deactivated FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(true);
    if off {
        return Ok(());
    }
    if let Some(list) = list
        && list_silent(tx.conn, &list, user)?
    {
        return Ok(());
    }
    queue(tx, ws, user, &format!("act:{act}"), tx.now, &ty, p.delay_s)
}

/// One conversation of a digest.
#[derive(Clone, Debug, PartialEq)]
pub struct DigestLine {
    pub name: String,
    pub mentions: u32,
    pub directs: u32,
    /// Items about list rows (assignments, due dates, comments, changes).
    pub list_items: u32,
    /// Message texts, only when the workspace allows them.
    pub texts: Vec<String>,
}

/// What an email says.
#[derive(Clone, Debug, PartialEq)]
pub struct Digest {
    pub to: Option<String>,
    pub token: Option<String>,
    pub lines: Vec<DigestLine>,
}

pub(crate) fn display(conn: &Connection, user: &str) -> String {
    conn.query_row(
        "SELECT CASE WHEN display_name <> '' THEN display_name ELSE handle END FROM users WHERE id = ?1",
        [user],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// Takes the pending rows of `user`, drops the ones that no longer matter
/// (read, muted, left, deleted) and describes the rest.
pub(crate) fn collect(tx: &mut Tx, ws: &str, user: &str) -> Result<Digest> {
    let mut st = tx.conn.prepare_cached(
        "SELECT conversation, ts, kind FROM email_pending WHERE workspace = ?1 AND user = ?2
         ORDER BY conversation, ts",
    )?;
    let rows: Vec<(String, i64, String)> = st
        .query_map(params![ws, user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    tx.conn.execute(
        "DELETE FROM email_pending WHERE workspace = ?1 AND user = ?2",
        params![ws, user],
    )?;
    // Nothing goes to an account that was switched off since the window began.
    let off: bool = tx
        .conn
        .query_row("SELECT deactivated FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(true);
    if off {
        return Ok(Digest {
            to: None,
            token: None,
            lines: vec![],
        });
    }
    // The mode counts as of now: a user who switched mail off, or to a mode
    // that no longer asks for a kind, is not sent what was queued before.
    let mode = email_prefs(tx.conn, ws, user)?.map_or_else(|| "off".to_owned(), |p| p.mode);
    let with_text = super::admin::settings_value(tx.conn, ws)
        .ok()
        .and_then(|s| s["email_include_text"].as_bool())
        .unwrap_or(false);
    let mut by: BTreeMap<String, DigestLine> = BTreeMap::new();
    for (conv, ts, kind) in rows {
        if !mode_wants(&mode, &kind) {
            continue;
        }
        if let Some(doc) = conv.strip_prefix("doc:") {
            document_line(tx.conn, ws, user, doc, &kind, ts, &mut by)?;
            continue;
        }
        if let Some(act) = conv.strip_prefix("act:") {
            list_line(tx.conn, ws, user, act, &kind, &mut by)?;
            continue;
        }
        let state: Option<(i64, bool, String, Option<String>, String)> = tx
            .conn
            .query_row(
                "SELECT m.last_read, m.is_muted, c.kind, c.name, m.notify_level FROM conversation_members m
                 JOIN conversations c ON c.id = m.conversation
                 WHERE m.conversation = ?1 AND m.user = ?2",
                params![conv, user],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((last_read, muted, ckind, cname, level)) = state else {
            continue;
        };
        if muted || level == "none" || ts <= last_read {
            continue;
        }
        let text: Option<String> = tx
            .conn
            .query_row(
                "SELECT text FROM messages WHERE conversation = ?1 AND ts = ?2 AND deleted = 0",
                params![conv, ts],
                |r| r.get(0),
            )
            .optional()?;
        let Some(text) = text else { continue };
        let line = match by.get_mut(&conv) {
            Some(l) => l,
            None => {
                let name = if ckind == "direct" || ckind == "group" {
                    let mut st = tx.conn.prepare_cached(
                        "SELECT user FROM conversation_members WHERE conversation = ?1 AND user <> ?2 ORDER BY user",
                    )?;
                    let others: Vec<String> = st
                        .query_map(params![conv, user], |r| r.get(0))?
                        .collect::<std::result::Result<_, _>>()?;
                    others
                        .iter()
                        .map(|o| display(tx.conn, o))
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    format!("#{}", cname.unwrap_or_default())
                };
                by.entry(conv.clone()).or_insert(DigestLine {
                    name,
                    mentions: 0,
                    directs: 0,
                    list_items: 0,
                    texts: vec![],
                })
            }
        };
        if kind == "mention" {
            line.mentions += 1;
        } else {
            line.directs += 1;
        }
        if with_text && line.texts.len() < 5 {
            line.texts.push(text);
        }
    }
    let to: Option<String> = tx
        .conn
        .query_row("SELECT email FROM users WHERE id = ?1", [user], |r| {
            r.get(0)
        })
        .optional()?
        .flatten();
    Ok(Digest {
        to,
        token: sidebar::unsubscribe_token(tx.conn, ws, user)?,
        lines: by.into_values().collect(),
    })
}

/// One pending document notification of a digest: dropped when the document
/// is gone or no longer readable, the activity item was read, or the
/// conversation of a channel document is muted or at level `none`.
fn document_line(
    conn: &Connection,
    ws: &str,
    user: &str,
    doc: &str,
    kind: &str,
    ts: i64,
    by: &mut BTreeMap<String, DigestLine>,
) -> Result<()> {
    let d: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT title, conversation FROM documents WHERE id = ?1 AND workspace = ?2",
            params![doc, ws],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((title, conv)) = d else {
        return Ok(());
    };
    if !super::doc_notify::may_hear_id(conn, ws, doc, user)? {
        return Ok(());
    }
    let unread: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM activity WHERE user = ?1 AND document = ?2 AND type = ?3
                       AND is_read = 0 AND created >= ?4)",
        params![user, doc, kind, ts],
        |r| r.get(0),
    )?;
    if !unread {
        return Ok(());
    }
    if let Some(conv) = conv {
        let m: Option<(bool, String)> = conn
            .query_row(
                "SELECT is_muted, notify_level FROM conversation_members WHERE conversation = ?1 AND user = ?2",
                params![conv, user],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if m.is_some_and(|(muted, level)| muted || level == "none") {
            return Ok(());
        }
    }
    let line = by.entry(format!("doc:{doc}")).or_insert(DigestLine {
        name: format!("document {title}"),
        mentions: 0,
        directs: 0,
        list_items: 0,
        texts: vec![],
    });
    if kind == "document_mention" {
        line.mentions += 1;
    } else {
        line.directs += 1;
    }
    Ok(())
}

/// One pending list item of a digest: dropped when the item was read or is
/// gone, the list is no longer readable, or its conversation is muted or at
/// level `none`.
fn list_line(
    conn: &Connection,
    ws: &str,
    user: &str,
    act: &str,
    kind: &str,
    by: &mut BTreeMap<String, DigestLine>,
) -> Result<()> {
    let row: Option<(Option<String>, String, bool)> = conn
        .query_row(
            "SELECT list, type, is_read FROM activity
             WHERE id = ?1 AND user = ?2 AND workspace = ?3",
            params![act, user, ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((Some(list), ty, read)) = row else {
        return Ok(());
    };
    if ty != kind || read {
        return Ok(());
    }
    let visible: bool = conn.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 {} AND a.id = ?3)",
            super::activity::visible_sql()
        ),
        params![user, ws, act],
        |r| r.get(0),
    )?;
    if !visible || list_silent(conn, &list, user)? {
        return Ok(());
    }
    let title: String = conn
        .query_row("SELECT title FROM lists WHERE id = ?1", [&list], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_default();
    let line = by.entry(format!("list:{list}")).or_insert(DigestLine {
        name: title,
        mentions: 0,
        directs: 0,
        list_items: 0,
        texts: vec![],
    });
    line.list_items += 1;
    Ok(())
}

impl SqliteStorage {
    /// Takes the notifications waiting for `user`'s email (the job handler).
    pub fn collect_email(&self, ws: &str, user: &str) -> Result<Committed<Digest>> {
        self.write(|t| collect(t, ws, user))
    }
}
