//! What apps hear and say beyond messages (protocol 9.9.3, 9.9.6 to 9.9.8):
//! the wider set of subscription events, link domains with unfurling, and
//! messages only one person sees that an app sends on its own.
//!
//! An event reaches a subscription only when the app's bot user could see
//! the thing it is about: members only for what happens inside a
//! conversation, and members or anyone for the facts about a public channel
//! that every workspace member sees (its creation, name and archive state).
//! Deliveries go through the ordinary delivery queue.

use std::collections::BTreeSet;

use crate::db::{Connection, OptionalExtension, params};
use protocol::Content;
use serde_json::{Value, json};

use super::automation::{
    SUB_EVENTS, administers, bot_may_hear, check_text, enqueue_delivery, is_admin_role, is_bot,
    manage,
};
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i, u};
use super::previews::{StoredCard, links_of};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Link domains one app registers.
pub const MAX_LINK_DOMAINS: usize = 10;
/// Links of one message an app may attach a preview to, and links in one
/// `link_shared` event.
pub const MAX_APP_LINKS: usize = 5;
/// Characters of a preview title and of its text.
pub const TITLE_MAX: usize = 120;
pub const TEXT_MAX: usize = 500;

/// The token scope an event type needs when it is subscribed to (§9.9.6).
pub fn event_scope(event: &str) -> &'static str {
    crate::auth::scopes::event_scope(event)
}

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// How much of a conversation an event shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    /// What happens inside: members only.
    Inside,
    /// Facts every workspace member sees about a public channel.
    Public,
}

fn bot_sees(
    conn: &Connection,
    ws: &str,
    bot: &str,
    conv: Option<&str>,
    level: Level,
) -> Result<bool> {
    match ops::workspace_role(conn, ws, bot)?.as_deref() {
        None | Some("guest") => return Ok(false),
        Some(_) => {}
    }
    let Some(conv) = conv else {
        return Ok(true);
    };
    if ops::is_conv_member(conn, conv, bot)? {
        return Ok(true);
    }
    if level == Level::Inside {
        return Ok(false);
    }
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM conversations WHERE id = ?1 AND workspace = ?2",
            [conv, ws],
            |r| r.get(0),
        )
        .optional()?;
    Ok(kind.as_deref() == Some("channel"))
}

fn level_of(kind: &str) -> Level {
    match kind {
        "conversation_created"
        | "conversation_renamed"
        | "conversation_archived"
        | "conversation_unarchived"
        | "conversation_topic_changed"
        | "conversation_deleted" => Level::Public,
        _ => Level::Inside,
    }
}

/// Active subscriptions of `ws` that listen for `kind` (of `only` when set).
fn listeners(
    conn: &Connection,
    ws: &str,
    kind: &str,
    only: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let mut st = conn.prepare_cached(
        "SELECT s.id, s.bot FROM subscriptions s
         WHERE s.workspace = ?1 AND s.state = 'active'
           AND instr(' ' || s.events || ' ', ' ' || ?2 || ' ') > 0
           AND (?3 IS NULL OR s.bot = ?3)",
    )?;
    let all: Vec<(String, String)> = st
        .query_map(params![ws, kind, only], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    // A token narrowed below the scope of the event stops hearing it.
    let mut out = Vec::with_capacity(all.len());
    for (sid, bot) in all {
        if bot_may_hear(conn, &bot, kind)? {
            out.push((sid, bot));
        }
    }
    Ok(out)
}

/// Queues `kind` for the subscriptions that listen and whose bot may see it.
/// `conv` is the conversation it happened in, if any; `data` holds ids and
/// short names only.
pub(crate) fn emit(tx: &Tx, ws: &str, conv: Option<&str>, kind: &str, data: Value) -> Result<()> {
    emit_inner(tx, ws, conv, kind, data, None)
}

/// [`emit`] for the subscriptions of one app (its own lifecycle).
pub(crate) fn emit_to_bot(tx: &Tx, ws: &str, bot: &str, kind: &str, data: Value) -> Result<()> {
    emit_inner(tx, ws, None, kind, data, Some(bot))
}

fn emit_inner(
    tx: &Tx,
    ws: &str,
    conv: Option<&str>,
    kind: &str,
    mut data: Value,
    only: Option<&str>,
) -> Result<()> {
    debug_assert!(SUB_EVENTS.contains(&kind));
    let subs = listeners(tx.conn, ws, kind, only)?;
    if subs.is_empty() {
        return Ok(());
    }
    data["type"] = json!(kind);
    if let Some(c) = conv {
        data["conversation"] = json!(c);
    }
    for (sid, bot) in subs {
        if !bot_sees(tx.conn, ws, &bot, conv, level_of(kind))? {
            continue;
        }
        enqueue_delivery(
            tx,
            &sid,
            "payload",
            &json!({ "workspace": ws, "data": data }),
        )?;
    }
    Ok(())
}

/// The events derived from a posted message: a file, a mention of the app,
/// links an app unfurls. `author` is the poster and `by_bot` whether a bot
/// or a webhook wrote it. Called once the post has committed.
pub(crate) fn from_post(
    tx: &Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    author: Option<&str>,
    by_bot: bool,
) -> Result<()> {
    let wants: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM subscriptions WHERE workspace = ?1 AND state = 'active'
           AND (instr(' ' || events || ' ', ' file_shared ') > 0
             OR instr(' ' || events || ' ', ' app_mentioned ') > 0
             OR instr(' ' || events || ' ', ' link_shared ') > 0
             OR instr(' ' || events || ' ', ' message_metadata_posted ') > 0))",
        [ws],
        |r| r.get(0),
    )?;
    if !wants {
        return Ok(());
    }
    type Row = (Option<String>, String, Option<i64>, bool, Option<String>);
    let row: Option<Row> = tx
        .conn
        .query_row(
            "SELECT content_json, text, thread_root, deleted, metadata FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((content_json, text, root, false, metadata)) = row else {
        return Ok(());
    };
    let metadata: Option<Value> = metadata.and_then(|m| serde_json::from_str(&m).ok());
    let root: Option<u64> = root.map(u);
    let base = json!({ "ts": ts, "user": author, "thread_root": root });
    let files: Vec<String> = {
        let mut st = tx.conn.prepare_cached(
            "SELECT file FROM message_files WHERE conversation = ?1 AND ts = ?2 ORDER BY position",
        )?;
        st.query_map(params![conv, i(ts)], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    let content: Option<Content> = content_json.and_then(|j| serde_json::from_str(&j).ok());
    let links = content
        .as_ref()
        .map(|c| links_of(c, MAX_APP_LINKS))
        .unwrap_or_default();
    // Who is subscribed to each kind, once.
    for kind in [
        "file_shared",
        "app_mentioned",
        "link_shared",
        "message_metadata_posted",
    ] {
        if kind == "message_metadata_posted" && metadata.is_none() {
            continue;
        }
        for (sid, bot) in listeners(tx.conn, ws, kind, None)? {
            if author == Some(bot.as_str()) {
                continue;
            }
            let include_bots: bool = tx.conn.query_row(
                "SELECT include_bots FROM subscriptions WHERE id = ?1",
                [&sid],
                |r| r.get::<_, i64>(0).map(|v| v != 0),
            )?;
            if by_bot && !include_bots {
                continue;
            }
            if !bot_sees(tx.conn, ws, &bot, Some(conv), Level::Inside)? {
                continue;
            }
            let mut data = base.clone();
            data["type"] = json!(kind);
            data["conversation"] = json!(conv);
            match kind {
                "file_shared" => {
                    if files.is_empty() {
                        continue;
                    }
                    data["files"] = json!(files);
                }
                "message_metadata_posted" => {
                    let m = metadata.clone().unwrap_or(Value::Null);
                    data["event_type"] = m["event_type"].clone();
                    data["payload"] = m["payload"].clone();
                }
                "app_mentioned" => {
                    let mentioned: bool = tx.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM message_mentions WHERE conversation = ?1 AND ts = ?2 AND user = ?3)",
                        params![conv, i(ts), bot],
                        |r| r.get(0),
                    )?;
                    if !mentioned {
                        continue;
                    }
                    data["text"] = json!(text.chars().take(4000).collect::<String>());
                }
                _ => {
                    let domains = approved_domains(tx.conn, ws, &bot)?;
                    let matched: Vec<Value> = links
                        .iter()
                        .filter_map(|l| host_of(l).map(|h| (l, h)))
                        .filter(|(_, h)| domains.iter().any(|d| host_matches(h, d)))
                        .take(MAX_APP_LINKS)
                        .map(|(l, h)| json!({ "url": l, "domain": h }))
                        .collect();
                    if matched.is_empty() {
                        continue;
                    }
                    data["message_ts"] = json!(ts);
                    data["links"] = json!(matched);
                }
            }
            enqueue_delivery(
                tx,
                &sid,
                "payload",
                &json!({ "workspace": ws, "data": data }),
            )?;
        }
    }
    Ok(())
}

/// The files an edit brought into a message: the files named by its image
/// blocks (a quote's included) that the earlier content did not name.
fn image_files(c: &Content) -> Vec<String> {
    fn walk(blocks: &[protocol::Block], out: &mut Vec<String>) {
        for b in blocks {
            match b {
                protocol::Block::Image { file, .. } => out.push(file.clone()),
                protocol::Block::Quote { blocks } => walk(blocks, out),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    walk(&c.blocks, &mut out);
    out
}

/// Most links and files one message remembers as announced.
const MAX_ANNOUNCED: usize = 200;
/// Characters of a hash that name one of them.
const ANNOUNCED_KEY: usize = 16;

fn announced(conn: &Connection, conv: &str, ts: u64) -> Result<Vec<String>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT announced FROM messages WHERE conversation = ?1 AND ts = ?2",
            params![conv, i(ts)],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(raw
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

/// The events an edit raises: `file_shared` for a file and `link_shared` for
/// a link (on an approved domain of the app) that the edit added to the
/// message, with the same visibility checks as for a post. A file or link
/// that was already there raises nothing; `edited` is true in the data.
/// `old` is the content before the edit, `new` the content after it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn from_edit(
    tx: &Tx,
    ws: &str,
    conv: &str,
    ts: u64,
    author: Option<&str>,
    root: Option<u64>,
    old: Option<&Content>,
    new: &Content,
) -> Result<()> {
    let wants: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM subscriptions WHERE workspace = ?1 AND state = 'active'
           AND (instr(' ' || events || ' ', ' file_shared ') > 0
             OR instr(' ' || events || ' ', ' link_shared ') > 0))",
        [ws],
        |r| r.get(0),
    )?;
    if !wants {
        return Ok(());
    }
    let had_files = old.map(image_files).unwrap_or_default();
    let now_files = image_files(new);
    let had_links = old.map(|c| links_of(c, 100)).unwrap_or_default();
    let now_links = links_of(new, MAX_APP_LINKS);
    // What this message already announced (or already carried): an edit that
    // takes a link away and puts it back is not news. The record is bounded;
    // what does not fit in it is not announced.
    let mut seen = announced(tx.conn, conv, ts)?;
    let key = |kind: &str, v: &str| {
        format!(
            "{kind}{}",
            &crate::auth::tokens::sha256_hex(v)[..ANNOUNCED_KEY]
        )
    };
    let mut keep = |kind: &str, v: &String, announce: bool| -> bool {
        let k = key(kind, v);
        if seen.contains(&k) {
            return false;
        }
        if seen.len() >= MAX_ANNOUNCED {
            return false;
        }
        seen.push(k);
        announce
    };
    for f in &had_files {
        keep("f", f, false);
    }
    for l in &had_links {
        keep("l", l, false);
    }
    let files: Vec<String> = now_files
        .into_iter()
        .filter(|f| !had_files.contains(f))
        .filter(|f| keep("f", f, true))
        .collect();
    let links: Vec<String> = now_links
        .into_iter()
        .filter(|l| !had_links.contains(l))
        .filter(|l| keep("l", l, true))
        .collect();
    tx.conn.execute(
        "UPDATE messages SET announced = ?3 WHERE conversation = ?1 AND ts = ?2",
        params![conv, i(ts), serde_json::to_string(&seen)?],
    )?;
    if files.is_empty() && links.is_empty() {
        return Ok(());
    }
    let by_bot = match author {
        Some(a) => is_bot(tx.conn, a)?,
        None => false,
    };
    let base = json!({ "ts": ts, "user": author, "thread_root": root, "edited": true });
    for kind in ["file_shared", "link_shared"] {
        if (kind == "file_shared" && files.is_empty())
            || (kind == "link_shared" && links.is_empty())
        {
            continue;
        }
        for (sid, bot) in listeners(tx.conn, ws, kind, None)? {
            if author == Some(bot.as_str()) {
                continue;
            }
            let include_bots: bool = tx.conn.query_row(
                "SELECT include_bots FROM subscriptions WHERE id = ?1",
                [&sid],
                |r| r.get::<_, i64>(0).map(|v| v != 0),
            )?;
            if by_bot && !include_bots {
                continue;
            }
            if !bot_sees(tx.conn, ws, &bot, Some(conv), Level::Inside)? {
                continue;
            }
            let mut data = base.clone();
            data["type"] = json!(kind);
            data["conversation"] = json!(conv);
            if kind == "file_shared" {
                data["files"] = json!(files);
            } else {
                let domains = approved_domains(tx.conn, ws, &bot)?;
                let matched: Vec<Value> = links
                    .iter()
                    .filter_map(|l| host_of(l).map(|h| (l, h)))
                    .filter(|(_, h)| domains.iter().any(|d| host_matches(h, d)))
                    .take(MAX_APP_LINKS)
                    .map(|(l, h)| json!({ "url": l, "domain": h }))
                    .collect();
                if matched.is_empty() {
                    continue;
                }
                data["message_ts"] = json!(ts);
                data["links"] = json!(matched);
            }
            enqueue_delivery(
                tx,
                &sid,
                "payload",
                &json!({ "workspace": ws, "data": data }),
            )?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- link domains

/// A plain host name: two or more labels of `a-z`, `0-9` and `-`, the last
/// one alphabetic, at most 100 characters. No wildcard, port or address.
pub fn valid_domain(d: &str) -> bool {
    if d.len() > 100 || d.is_empty() {
        return false;
    }
    let labels: Vec<&str> = d.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let good = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    labels.iter().all(good)
        && labels
            .last()
            .is_some_and(|t| t.len() >= 2 && t.bytes().all(|b| b.is_ascii_lowercase()))
}

fn host_of(link: &str) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    match url.host()? {
        url::Host::Domain(d) => Some(d.trim_end_matches('.').to_ascii_lowercase()),
        _ => None,
    }
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

fn approved_domains(conn: &Connection, ws: &str, bot: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT domain FROM link_domains WHERE workspace = ?1 AND bot = ?2 AND state = 'approved'",
    )?;
    Ok(st
        .query_map([ws, bot], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

fn domain_rows(conn: &Connection, ws: &str, bot: Option<&str>) -> Result<Vec<Value>> {
    let mut st = conn.prepare(
        "SELECT bot, domain, state, created FROM link_domains
         WHERE workspace = ?1 AND (?2 IS NULL OR bot = ?2) ORDER BY bot, domain",
    )?;
    Ok(st
        .query_map(params![ws, bot], |r| {
            Ok(json!({
                "bot": r.get::<_, String>(0)?, "domain": r.get::<_, String>(1)?,
                "state": r.get::<_, String>(2)?, "created": u(r.get(3)?),
            }))
        })?
        .collect::<std::result::Result<_, _>>()?)
}

/// The preview a bot attaches to one link.
#[derive(Clone, Debug)]
pub struct AppCard {
    pub url: String,
    pub title: Option<String>,
    pub text: Option<String>,
    /// The server URL of an image already stored by the preview machinery.
    pub image_url: Option<String>,
}

fn clean_field(v: &Option<String>, what: &str, max: usize) -> Result<Option<String>> {
    match v.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(t) => {
            check_text(t, what, 1, max)?;
            Ok(Some(t.to_owned()))
        }
    }
}

impl SqliteStorage {
    /// An app (or whoever manages its bot) replaces its link domains. The new
    /// ones of an admin whose token has the `admin` scope (`admin`) are approved
    /// at once; anyone else's wait for an admin. Domains already registered keep
    /// their state.
    pub fn set_link_domains(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: &str,
        domains: &[String],
    ) -> Result<Committed<Vec<Value>>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            if actor != bot {
                manage(t.conn, ws, actor, admin, bot)?;
            } else {
                super::automation::bot_row(t.conn, ws, bot)?;
            }
            let mut want: BTreeSet<String> = BTreeSet::new();
            for d in domains {
                let d = d.trim().to_ascii_lowercase();
                if !valid_domain(&d) {
                    return Err(bad("a link domain is a plain host name such as example.com"));
                }
                want.insert(d);
            }
            if want.len() > MAX_LINK_DOMAINS {
                return Err(StoreError::TooLarge(format!(
                    "at most {MAX_LINK_DOMAINS} link domains per app"
                )));
            }
            let have: BTreeSet<String> = {
                let mut st = t
                    .conn
                    .prepare("SELECT domain FROM link_domains WHERE workspace = ?1 AND bot = ?2")?;
                st.query_map([ws, bot], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for d in have.difference(&want) {
                t.conn.execute(
                    "DELETE FROM link_domains WHERE workspace = ?1 AND bot = ?2 AND domain = ?3",
                    [ws, bot, d],
                )?;
            }
            let approves = administers(&role, admin);
            let state = if approves { "approved" } else { "pending" };
            for d in want.difference(&have) {
                t.conn.execute(
                    "INSERT INTO link_domains (workspace, bot, domain, state, created) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![ws, bot, d, state, i(t.now)],
                )?;
            }
            domain_rows(t.conn, ws, Some(bot))
        })
    }

    /// The link domains of one app (the app and its managers) or, for an
    /// admin with the `admin` scope and without `bot`, of the whole workspace.
    pub fn list_link_domains(
        &self,
        ws: &str,
        actor: &str,
        admin: bool,
        bot: Option<&str>,
    ) -> Result<Vec<Value>> {
        self.read(|c| {
            let role = ops::require_ws_member(c, ws, actor)?;
            match bot {
                Some(b) if b == actor => {}
                Some(b) => {
                    manage(c, ws, actor, admin, b)?;
                }
                None if administers(&role, admin) => {}
                None => {
                    return Err(StoreError::Forbidden(
                        "only an admin lists every app".into(),
                    ));
                }
            }
            domain_rows(c, ws, bot)
        })
    }

    /// An admin approves a pending link domain.
    pub fn approve_link_domain(
        &self,
        ws: &str,
        actor: &str,
        bot: &str,
        domain: &str,
    ) -> Result<Committed<Vec<Value>>> {
        self.write(|t| {
            let role = ops::require_ws_member(t.conn, ws, actor)?;
            if !is_admin_role(&role) {
                return Err(StoreError::Forbidden("only an admin approves link domains".into()));
            }
            let n = t.conn.execute(
                "UPDATE link_domains SET state = 'approved' WHERE workspace = ?1 AND bot = ?2 AND domain = ?3",
                [ws, bot, &domain.to_ascii_lowercase()],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("link domain".into()));
            }
            domain_rows(t.conn, ws, Some(bot))
        })
    }

    /// The checks that need no data from the app, so an image is fetched only
    /// for a request that can succeed: a bot in the conversation, a message
    /// with these links among its first five, each on an approved domain.
    pub fn check_unfurl(
        &self,
        ws: &str,
        bot: &str,
        conv: &str,
        ts: u64,
        links: &[String],
    ) -> Result<()> {
        self.read(|c| {
            if !is_bot(c, bot)? {
                return Err(StoreError::Forbidden("only apps attach previews".into()));
            }
            ops::require_member(c, ws, bot, conv)?;
            let urls = super::previews::message_links(c, conv, ts, MAX_APP_LINKS)?
                .ok_or_else(|| StoreError::NotFound("message".into()))?
                .0;
            let domains = approved_domains(c, ws, bot)?;
            for l in links {
                if !urls.contains(l) {
                    return Err(bad("a link is not one of the message's first five"));
                }
                if !host_of(l).is_some_and(|h| domains.iter().any(|d| host_matches(&h, d))) {
                    return Err(StoreError::Forbidden(
                        "that link is not on an approved domain of this app".into(),
                    ));
                }
            }
            Ok(())
        })
    }

    /// Attaches an app's previews to the links of a message, replacing the
    /// server-made card of each link. The app must be in the conversation
    /// and each link must be one of the message's, on an approved domain.
    pub fn unfurl_links(
        &self,
        ws: &str,
        bot: &str,
        conv: &str,
        ts: u64,
        cards: &[AppCard],
    ) -> Result<Committed<Vec<String>>> {
        self.write(|t| {
            if !is_bot(t.conn, bot)? {
                return Err(StoreError::Forbidden("only apps attach previews".into()));
            }
            ops::require_member(t.conn, ws, bot, conv)?;
            if cards.is_empty() || cards.len() > MAX_APP_LINKS {
                return Err(bad("links holds 1 to 5 previews"));
            }
            let urls = super::previews::message_links(t.conn, conv, ts, MAX_APP_LINKS)?
                .ok_or_else(|| StoreError::NotFound("message".into()))?
                .0;
            let domains = approved_domains(t.conn, ws, bot)?;
            let name: String = t.conn.query_row(
                "SELECT display_name FROM users WHERE id = ?1",
                [bot],
                |r| r.get(0),
            )?;
            let mut done: Vec<String> = vec![];
            for c in cards {
                let Some(pos) = urls.iter().position(|x| *x == c.url) else {
                    return Err(bad("a link is not one of the message's first five"));
                };
                let ok = host_of(&c.url).is_some_and(|h| domains.iter().any(|d| host_matches(&h, d)));
                if !ok {
                    return Err(StoreError::Forbidden(
                        "that link is not on an approved domain of this app".into(),
                    ));
                }
                let title = clean_field(&c.title, "title", TITLE_MAX)?;
                let text = clean_field(&c.text, "text", TEXT_MAX)?;
                if title.is_none() && text.is_none() {
                    return Err(bad("a preview needs a title or a text"));
                }
                let card = StoredCard {
                    title,
                    description: text,
                    site: Some(name.chars().take(60).collect()),
                    image_url: c.image_url.clone(),
                    internal: None,
                };
                let json = serde_json::to_string(&card)?;
                let existing: Option<(Option<String>, bool)> = t
                    .conn
                    .query_row(
                        "SELECT app_bot, hidden FROM link_cards WHERE conversation = ?1 AND ts = ?2 AND url = ?3",
                        params![conv, i(ts), c.url],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match existing {
                    Some((_, true)) => {
                        return Err(StoreError::Conflict(
                            "the preview of that link was removed".into(),
                        ));
                    }
                    Some((Some(other), _)) if other != bot => {
                        return Err(StoreError::Conflict(
                            "another app already attached a preview to that link".into(),
                        ));
                    }
                    Some(_) => {
                        t.conn.execute(
                            "UPDATE link_cards SET card_json = ?4, app_bot = ?5, fetched = ?6
                             WHERE conversation = ?1 AND ts = ?2 AND url = ?3",
                            params![conv, i(ts), c.url, json, bot, i(t.now)],
                        )?;
                    }
                    None => {
                        t.conn.execute(
                            "INSERT INTO link_cards (conversation, ts, url, pos, card_json, hidden, fetched, app_bot)
                             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
                            params![conv, i(ts), c.url, pos as i64, json, i(t.now), bot],
                        )?;
                    }
                }
                done.push(c.url.clone());
            }
            t.emit(
                ws,
                Some(conv),
                Audience::Conversation,
                "message_updated",
                json!({ "conversation": conv, "ts": ts }),
            )?;
            Ok(done)
        })
    }

    /// Checks everything about a message an app sends to one person on its
    /// own initiative, and returns what to show. Nothing is written.
    #[allow(clippy::too_many_arguments)]
    pub fn check_app_ephemeral(
        &self,
        ws: &str,
        bot: &str,
        conv: &str,
        user: &str,
        thread_root: Option<u64>,
        text: Option<String>,
        content: Option<Content>,
    ) -> Result<(Content, String)> {
        self.write(|t| {
            let c = t.conn;
            if !is_bot(c, bot)? {
                return Err(StoreError::Forbidden("only apps send these".into()));
            }
            if bot == user {
                return Err(bad("user is a person"));
            }
            ops::require_member(c, ws, bot, conv)?;
            // The person must be in the conversation too, or the message
            // would reveal a conversation they cannot see.
            if ops::require_ws_member(c, ws, user).is_err() || !ops::is_conv_member(c, conv, user)?
            {
                return Err(StoreError::NotFound("user".into()));
            }
            if let Some(root) = thread_root {
                ops::get_message(c, ws, bot, conv, root)?;
            }
            let (content, plain) = super::content::normalize(content, text, t.limits)?;
            super::automation::require_actions_right(c, bot, &content)?;
            Ok((content, plain))
        })
        .map(|c| c.value)
    }
}
