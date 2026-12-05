//! Per-user sidebar state (P 9.7): stars, sections and the small
//! preferences (sidebar, keywords, email notifications). Every mutation is
//! one write transaction; its events go to that user only and hold ids
//! only: the frame is built from the rows at delivery time.

use std::collections::{BTreeMap, BTreeSet};

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{CreateSection, EmailPrefs, Event, PatchSection, Section, SidebarPrefs};
use serde_json::{Value, json};

use super::clock::new_id;
use super::error::{Result, StoreError};
use super::ops::{self, Tx, i};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Stars per user and workspace.
pub const MAX_STARS: i64 = 500;
/// Sections per user and workspace.
pub const MAX_SECTIONS: i64 = 50;
/// Conversations in one section.
pub const MAX_SECTION_ITEMS: usize = 500;
/// Keywords per user.
pub const MAX_KEYWORDS: usize = 50;
/// Characters of one keyword.
pub const MAX_KEYWORD_CHARS: usize = 50;
/// Default and bounds of the email delay, seconds.
pub const EMAIL_DELAY_DEFAULT_S: u64 = 900;
pub const EMAIL_DELAY_MIN_S: u64 = 60;
pub const EMAIL_DELAY_MAX_S: u64 = 86_400;

fn bad(msg: &str) -> StoreError {
    StoreError::InvalidRequest(msg.to_owned())
}

// ---------------------------------------------------------------- settings

pub(crate) fn setting(conn: &Connection, ws: &str, user: &str, key: &str) -> Result<Option<Value>> {
    let j: Option<String> = conn
        .query_row(
            "SELECT value_json FROM user_settings WHERE workspace = ?1 AND user = ?2 AND key = ?3",
            params![ws, user, key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(j.and_then(|j| serde_json::from_str(&j).ok()))
}

pub(crate) fn put_setting(
    conn: &Connection,
    ws: &str,
    user: &str,
    key: &str,
    v: &Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO user_settings (workspace, user, key, value_json) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(workspace, user, key) DO UPDATE SET value_json = excluded.value_json",
        params![ws, user, key, v.to_string()],
    )?;
    Ok(())
}

fn user_event(tx: &mut Tx, ws: &str, user: &str, kind: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::User(user.to_owned()),
        kind,
        json!({ "user": user }),
    )
}

// ---------------------------------------------------------------- stars

pub(crate) fn starred(conn: &Connection, ws: &str, user: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "SELECT conversation FROM stars WHERE workspace = ?1 AND user = ?2
         ORDER BY created, conversation",
    )?;
    Ok(st
        .query_map(params![ws, user], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

pub(crate) fn star(tx: &mut Tx, ws: &str, user: &str, conv: &str) -> Result<()> {
    ops::require_member(tx.conn, ws, user, conv)?;
    let n: i64 = tx.conn.query_row(
        "SELECT COUNT(*) FROM stars WHERE workspace = ?1 AND user = ?2",
        params![ws, user],
        |r| r.get(0),
    )?;
    let had: bool = tx.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM stars WHERE user = ?1 AND conversation = ?2)",
        params![user, conv],
        |r| r.get(0),
    )?;
    if had {
        return Ok(());
    }
    if n >= MAX_STARS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_STARS} starred conversations"
        )));
    }
    tx.conn.execute(
        "INSERT INTO stars (workspace, user, conversation, created) VALUES (?1, ?2, ?3, ?4)",
        params![ws, user, conv, i(tx.now)],
    )?;
    user_event(tx, ws, user, "stars_changed")
}

pub(crate) fn unstar(tx: &mut Tx, ws: &str, user: &str, conv: &str) -> Result<()> {
    let n = tx.conn.execute(
        "DELETE FROM stars WHERE user = ?1 AND conversation = ?2",
        params![user, conv],
    )?;
    if n > 0 {
        user_event(tx, ws, user, "stars_changed")?;
    }
    Ok(())
}

// ---------------------------------------------------------------- sections

pub(crate) fn sections(conn: &Connection, ws: &str, user: &str) -> Result<Vec<Section>> {
    let mut st = conn.prepare_cached(
        "SELECT id, name, emoji, collapsed, position FROM sections
         WHERE workspace = ?1 AND user = ?2 ORDER BY position, id",
    )?;
    let mut out: Vec<Section> = st
        .query_map(params![ws, user], |r| {
            Ok(Section {
                id: r.get(0)?,
                name: r.get(1)?,
                emoji: r.get(2)?,
                collapsed: r.get(3)?,
                position: r.get(4)?,
                conversations: vec![],
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    if out.is_empty() {
        return Ok(out);
    }
    let mut st = conn.prepare_cached(
        "SELECT i.section, i.conversation FROM section_items i
         JOIN sections s ON s.id = i.section
         WHERE s.workspace = ?1 AND s.user = ?2 ORDER BY i.section, i.position",
    )?;
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in st.query_map(params![ws, user], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (s, c) = row?;
        by.entry(s).or_default().push(c);
    }
    for s in &mut out {
        s.conversations = by.remove(&s.id).unwrap_or_default();
    }
    Ok(out)
}

fn section_row(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<()> {
    let ok: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sections WHERE id = ?1 AND workspace = ?2 AND user = ?3)",
        params![id, ws, user],
        |r| r.get(0),
    )?;
    if ok {
        Ok(())
    } else {
        Err(StoreError::NotFound("section".into()))
    }
}

fn valid_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 40 || n.chars().any(char::is_control) {
        return Err(bad("a section name has 1 to 40 characters"));
    }
    Ok(n.to_owned())
}

fn valid_emoji(e: &str) -> Result<String> {
    let e = e.trim();
    if e.is_empty() || e.len() > 64 || e.chars().any(char::is_control) {
        return Err(bad("an emoji has at most 64 bytes"));
    }
    Ok(e.to_owned())
}

/// Puts `convs` (in order) into `section`, taking them out of any other
/// section of the user. Every one must be a conversation the user is in.
fn assign(tx: &mut Tx, ws: &str, user: &str, section: &str, convs: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    let list: Vec<&String> = convs.iter().filter(|c| seen.insert(*c)).collect();
    if list.len() > MAX_SECTION_ITEMS {
        return Err(StoreError::TooLarge(format!(
            "a section holds at most {MAX_SECTION_ITEMS} conversations"
        )));
    }
    for c in &list {
        let ok: bool = tx.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_members m JOIN conversations c ON c.id = m.conversation
             WHERE m.conversation = ?1 AND m.user = ?2 AND c.workspace = ?3)",
            params![c, user, ws],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(bad("sections hold only conversations you are in"));
        }
    }
    tx.conn
        .execute("DELETE FROM section_items WHERE section = ?1", [section])?;
    for (pos, c) in list.iter().enumerate() {
        tx.conn.execute(
            "DELETE FROM section_items WHERE user = ?1 AND conversation = ?2",
            params![user, c],
        )?;
        tx.conn.execute(
            "INSERT INTO section_items (user, section, conversation, position) VALUES (?1, ?2, ?3, ?4)",
            params![user, section, c, pos as i64],
        )?;
    }
    Ok(())
}

fn load_section(conn: &Connection, ws: &str, user: &str, id: &str) -> Result<Section> {
    sections(conn, ws, user)?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| StoreError::NotFound("section".into()))
}

pub(crate) fn create_section(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    req: CreateSection,
) -> Result<Section> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let name = valid_name(&req.name)?;
    let emoji = req.emoji.as_deref().map(valid_emoji).transpose()?;
    let (n, next): (i64, i64) = tx.conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(position) + 1, 0) FROM sections WHERE workspace = ?1 AND user = ?2",
        params![ws, user],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if n >= MAX_SECTIONS {
        return Err(StoreError::TooLarge(format!(
            "at most {MAX_SECTIONS} sections"
        )));
    }
    let id = new_id("sec_");
    tx.conn.execute(
        "INSERT INTO sections (id, workspace, user, name, emoji, collapsed, position)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
        params![id, ws, user, name, emoji, next],
    )?;
    assign(tx, ws, user, &id, &req.conversations)?;
    user_event(tx, ws, user, "sections_changed")?;
    load_section(tx.conn, ws, user, &id)
}

pub(crate) fn patch_section(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    id: &str,
    p: PatchSection,
) -> Result<Section> {
    section_row(tx.conn, ws, user, id)?;
    if let Some(n) = &p.name {
        let n = valid_name(n)?;
        tx.conn.execute(
            "UPDATE sections SET name = ?2 WHERE id = ?1",
            params![id, n],
        )?;
    }
    if let Some(e) = &p.emoji {
        let e = e.as_deref().map(valid_emoji).transpose()?;
        tx.conn.execute(
            "UPDATE sections SET emoji = ?2 WHERE id = ?1",
            params![id, e],
        )?;
    }
    if let Some(c) = p.collapsed {
        tx.conn.execute(
            "UPDATE sections SET collapsed = ?2 WHERE id = ?1",
            params![id, c],
        )?;
    }
    if let Some(list) = &p.conversations {
        assign(tx, ws, user, id, list)?;
    }
    user_event(tx, ws, user, "sections_changed")?;
    load_section(tx.conn, ws, user, id)
}

pub(crate) fn delete_section(tx: &mut Tx, ws: &str, user: &str, id: &str) -> Result<()> {
    section_row(tx.conn, ws, user, id)?;
    tx.conn
        .execute("DELETE FROM section_items WHERE section = ?1", [id])?;
    tx.conn
        .execute("DELETE FROM sections WHERE id = ?1", [id])?;
    user_event(tx, ws, user, "sections_changed")
}

pub(crate) fn order_sections(tx: &mut Tx, ws: &str, user: &str, ids: &[String]) -> Result<()> {
    let have: BTreeSet<String> = sections(tx.conn, ws, user)?
        .into_iter()
        .map(|s| s.id)
        .collect();
    let want: BTreeSet<String> = ids.iter().cloned().collect();
    if want.len() != ids.len() || want != have {
        return Err(bad("ids must list every section exactly once"));
    }
    for (pos, id) in ids.iter().enumerate() {
        tx.conn.execute(
            "UPDATE sections SET position = ?2 WHERE id = ?1",
            params![id, pos as i64],
        )?;
    }
    user_event(tx, ws, user, "sections_changed")
}

// ---------------------------------------------------------------- preferences

pub(crate) fn sidebar(conn: &Connection, ws: &str, user: &str) -> Result<Option<SidebarPrefs>> {
    Ok(setting(conn, ws, user, "sidebar")?.and_then(|v| serde_json::from_value(v).ok()))
}

pub(crate) fn put_sidebar(tx: &mut Tx, ws: &str, user: &str, body: &Value) -> Result<SidebarPrefs> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let mut cur = sidebar(tx.conn, ws, user)?.unwrap_or_default();
    let before = cur.clone();
    if let Some(s) = body.get("sort") {
        match s.as_str() {
            Some(v @ ("alphabetical" | "recent" | "priority")) => cur.sort = Some(v.to_owned()),
            _ => return Err(bad("sort is alphabetical, recent or priority")),
        }
    }
    if let Some(b) = body.get("only_unreads") {
        cur.only_unreads = b
            .as_bool()
            .ok_or_else(|| bad("only_unreads must be a boolean"))?;
    }
    if cur != before {
        put_setting(tx.conn, ws, user, "sidebar", &serde_json::to_value(&cur)?)?;
        user_event(tx, ws, user, "sidebar_prefs_changed")?;
    }
    Ok(cur)
}

pub(crate) fn keywords(conn: &Connection, ws: &str, user: &str) -> Result<Vec<String>> {
    Ok(setting(conn, ws, user, "keywords")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub(crate) fn put_keywords(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    list: &[String],
) -> Result<Vec<String>> {
    ops::require_ws_member(tx.conn, ws, user)?;
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for k in list {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        if k.chars().count() > MAX_KEYWORD_CHARS || k.chars().any(char::is_control) {
            return Err(bad("a keyword has at most 50 characters"));
        }
        if seen.insert(k.to_lowercase()) {
            out.push(k.to_owned());
        }
    }
    if out.len() > MAX_KEYWORDS {
        return Err(bad("at most 50 keywords"));
    }
    if out != keywords(tx.conn, ws, user)? {
        put_setting(tx.conn, ws, user, "keywords", &json!(out))?;
        user_event(tx, ws, user, "keywords_changed")?;
    }
    Ok(out)
}

pub(crate) fn email_prefs(conn: &Connection, ws: &str, user: &str) -> Result<Option<EmailPrefs>> {
    Ok(setting(conn, ws, user, "email")?.and_then(|v| serde_json::from_value(v).ok()))
}

pub(crate) fn put_email(
    tx: &mut Tx,
    ws: &str,
    user: &str,
    mode: &str,
    delay_s: Option<u64>,
) -> Result<EmailPrefs> {
    ops::require_ws_member(tx.conn, ws, user)?;
    if !matches!(mode, "off" | "mentions" | "all_direct") {
        return Err(bad("mode is off, mentions or all_direct"));
    }
    let old = email_prefs(tx.conn, ws, user)?;
    let delay = match delay_s {
        Some(d) if !(EMAIL_DELAY_MIN_S..=EMAIL_DELAY_MAX_S).contains(&d) => {
            return Err(bad("delay_s is 60 to 86400"));
        }
        Some(d) => d,
        None => old.as_ref().map_or(EMAIL_DELAY_DEFAULT_S, |p| p.delay_s),
    };
    let prefs = EmailPrefs {
        mode: mode.to_owned(),
        delay_s: delay,
    };
    if old.as_ref() != Some(&prefs) {
        put_setting(tx.conn, ws, user, "email", &serde_json::to_value(&prefs)?)?;
        // The unsubscribe token exists from the first time mail is on.
        if setting(tx.conn, ws, user, "email_unsub")?.is_none() {
            put_setting(tx.conn, ws, user, "email_unsub", &json!(random_token()))?;
        }
        user_event(tx, ws, user, "email_prefs_changed")?;
    }
    Ok(prefs)
}

fn random_token() -> String {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("system randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The user's unsubscribe token for `ws`.
pub(crate) fn unsubscribe_token(conn: &Connection, ws: &str, user: &str) -> Result<Option<String>> {
    Ok(setting(conn, ws, user, "email_unsub")?.and_then(|v| v.as_str().map(str::to_owned)))
}

/// Turns email off for the owner of `token`. `NotFound` for an unknown token.
pub(crate) fn unsubscribe(tx: &mut Tx, token: &str) -> Result<()> {
    let found: Option<(String, String)> = tx
        .conn
        .query_row(
            "SELECT workspace, user FROM user_settings WHERE key = 'email_unsub' AND value_json = ?1",
            [json!(token).to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((ws, user)) = found else {
        return Err(StoreError::NotFound("subscription".into()));
    };
    let old = email_prefs(tx.conn, &ws, &user)?;
    if old.as_ref().is_some_and(|p| p.mode != "off") {
        let p = EmailPrefs {
            mode: "off".into(),
            delay_s: old.map_or(EMAIL_DELAY_DEFAULT_S, |p| p.delay_s),
        };
        put_setting(tx.conn, &ws, &user, "email", &serde_json::to_value(&p)?)?;
        user_event(tx, &ws, &user, "email_prefs_changed")?;
    }
    Ok(())
}

/// What bootstrap adds to `prefs` for this user.
pub(crate) fn prefs_extra(
    conn: &Connection,
    ws: &str,
    user: &str,
) -> Result<BTreeMap<String, Value>> {
    let mut m = BTreeMap::new();
    m.insert("starred".into(), json!(starred(conn, ws, user)?));
    m.insert(
        "sections".into(),
        serde_json::to_value(sections(conn, ws, user)?)?,
    );
    m.insert("keywords".into(), json!(keywords(conn, ws, user)?));
    if let Some(s) = sidebar(conn, ws, user)? {
        m.insert("sidebar".into(), serde_json::to_value(s)?);
    }
    if let Some(e) = email_prefs(conn, ws, user)? {
        m.insert("email_notifications".into(), serde_json::to_value(e)?);
    }
    Ok(m)
}

/// Frames of this module's events.
pub(crate) fn build(
    conn: &Connection,
    ws: &str,
    viewer: &str,
    kind: &str,
) -> Result<Option<Event>> {
    Ok(match kind {
        "stars_changed" => Some(Event::StarsChanged {
            starred: starred(conn, ws, viewer)?,
        }),
        "sections_changed" => Some(Event::SectionsChanged {
            sections: sections(conn, ws, viewer)?,
        }),
        "sidebar_prefs_changed" => Some(Event::SidebarPrefsChanged {
            sidebar: sidebar(conn, ws, viewer)?.unwrap_or_default(),
        }),
        "keywords_changed" => Some(Event::KeywordsChanged {
            keywords: keywords(conn, ws, viewer)?,
        }),
        "email_prefs_changed" => {
            email_prefs(conn, ws, viewer)?.map(|email| Event::EmailPrefsChanged { email })
        }
        _ => None,
    })
}

/// A user left or was removed from `conv`: its star and section place go.
pub(crate) fn on_member_dropped(tx: &mut Tx, ws: &str, conv: &str, user: &str) -> Result<()> {
    unstar(tx, ws, user, conv)?;
    let n = tx.conn.execute(
        "DELETE FROM section_items WHERE user = ?1 AND conversation = ?2",
        params![user, conv],
    )?;
    if n > 0 {
        user_event(tx, ws, user, "sections_changed")?;
    }
    Ok(())
}

/// A conversation is being deleted: every user's star and section place go.
pub(crate) fn on_conversation_deleting(tx: &mut Tx, ws: &str, conv: &str) -> Result<()> {
    let mut st = tx.conn.prepare_cached(
        "SELECT user FROM stars WHERE conversation = ?1
         UNION SELECT user FROM section_items WHERE conversation = ?1",
    )?;
    let users: Vec<String> = st
        .query_map([conv], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    drop(st);
    for u in users {
        on_member_dropped(tx, ws, conv, &u)?;
    }
    Ok(())
}

impl SqliteStorage {
    pub fn star_conversation(&self, ws: &str, user: &str, conv: &str) -> Result<Committed<()>> {
        self.write(|t| star(t, ws, user, conv))
    }
    pub fn unstar_conversation(&self, ws: &str, user: &str, conv: &str) -> Result<Committed<()>> {
        self.write(|t| unstar(t, ws, user, conv))
    }
    pub fn list_sections(&self, ws: &str, user: &str) -> Result<Vec<Section>> {
        self.read(|c| sections(c, ws, user))
    }
    pub fn create_section(
        &self,
        ws: &str,
        user: &str,
        req: CreateSection,
    ) -> Result<Committed<Section>> {
        self.write(|t| create_section(t, ws, user, req))
    }
    pub fn patch_section(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        p: PatchSection,
    ) -> Result<Committed<Section>> {
        self.write(|t| patch_section(t, ws, user, id, p))
    }
    pub fn delete_section(&self, ws: &str, user: &str, id: &str) -> Result<Committed<()>> {
        self.write(|t| delete_section(t, ws, user, id))
    }
    pub fn order_sections(&self, ws: &str, user: &str, ids: &[String]) -> Result<Committed<()>> {
        self.write(|t| order_sections(t, ws, user, ids))
    }
    pub fn put_sidebar_prefs(
        &self,
        ws: &str,
        user: &str,
        body: &Value,
    ) -> Result<Committed<SidebarPrefs>> {
        self.write(|t| put_sidebar(t, ws, user, body))
    }
    pub fn put_keywords(
        &self,
        ws: &str,
        user: &str,
        list: &[String],
    ) -> Result<Committed<Vec<String>>> {
        self.write(|t| put_keywords(t, ws, user, list))
    }
    pub fn put_email_prefs(
        &self,
        ws: &str,
        user: &str,
        mode: &str,
        delay_s: Option<u64>,
    ) -> Result<Committed<EmailPrefs>> {
        self.write(|t| put_email(t, ws, user, mode, delay_s))
    }
    pub fn unsubscribe_email(&self, token: &str) -> Result<Committed<()>> {
        self.write(|t| unsubscribe(t, token))
    }
    /// The extra keys of bootstrap `prefs` for this user.
    pub fn bootstrap_prefs(&self, ws: &str, user: &str) -> Result<BTreeMap<String, Value>> {
        self.read(|c| prefs_extra(c, ws, user))
    }
}
