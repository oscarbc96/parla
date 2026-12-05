//! Templates (protocol 9.40.6): workspace templates for new channels and
//! documents, plus a few built-in ones shipped as data.

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Content, Conversation, CreateConversation};
use serde_json::{Value, json};

use super::clock::new_id;
use super::content::validate_document;
use super::documents::{self, Created};
use super::error::{Result, StoreError};
use super::ops::{self, i};
use super::sqlite::SqliteStorage;
use super::types::{Audience, Committed};

/// Workspace templates per workspace.
pub const MAX_TEMPLATES: i64 = 100;
const BUILTIN_PREFIX: &str = "tpl_builtin_";

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.into())
}

/// The built-in templates: `(name, kind, spec)`.
fn builtins() -> Vec<(&'static str, &'static str, Value)> {
    let p = |t: &str| json!({ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] });
    let h = |t: &str| json!({ "type": "heading", "level": 2, "inlines": [{ "type": "text", "text": t }] });
    let check = |items: &[&str]| {
        json!({ "type": "checklist", "items": items.iter()
            .map(|t| json!({ "inlines": [{ "type": "text", "text": t }], "checked": false }))
            .collect::<Vec<_>>() })
    };
    vec![
        (
            "project",
            "channel",
            json!({
                "name_prefix": "proj-", "topic": "Project updates and decisions",
                "purpose": "Coordinate the work of one project.",
                "document": { "title": "Project brief", "blocks": [
                    h("Goal"), p("What are we trying to achieve?"),
                    h("Milestones"), check(&["Kick-off", "First release"]) ] },
                "bookmarks": [{ "title": "Project board", "url": "https://example.org/board" }],
                "posting": "everyone",
            }),
        ),
        (
            "team",
            "channel",
            json!({
                "name_prefix": "team-", "topic": "Team chat", "purpose": "Day-to-day talk for one team.",
                "document": { "title": "Team handbook", "blocks": [
                    h("How we work"), p("Describe the team's habits here.") ] },
                "bookmarks": [], "posting": "everyone",
            }),
        ),
        (
            "announcements",
            "channel",
            json!({
                "name_prefix": "news-", "topic": "Announcements", "purpose": "Read-only news for everyone.",
                "bookmarks": [], "posting": "admins",
            }),
        ),
        (
            "meeting-notes",
            "document",
            json!({ "title": "Meeting notes", "blocks": [
                h("Attendees"), p("Who was there?"), h("Agenda"), p("Topics covered."),
                h("Decisions"), p("What was decided?"), h("Actions"), check(&["Owner and task"]) ] }),
        ),
        (
            "weekly-update",
            "document",
            json!({ "title": "Weekly update", "blocks": [
                h("Done this week"), p("What shipped?"), h("Next week"), p("What is planned?"),
                h("Blockers"), p("Anything in the way?") ] }),
        ),
    ]
}

fn builtin_json(name: &str, kind: &str, spec: &Value) -> Value {
    json!({ "id": format!("{BUILTIN_PREFIX}{name}"), "kind": kind, "name": name, "builtin": true, "spec": spec })
}

fn check_blocks(blocks: &Value, max: usize) -> Result<()> {
    let arr = blocks
        .as_array()
        .ok_or_else(|| bad("blocks must be a list"))?;
    if arr.len() > max {
        return Err(StoreError::TooLarge(format!("at most {max} blocks")));
    }
    let content: Content = serde_json::from_value(json!({ "blocks": blocks }))
        .map_err(|_| bad("blocks are not valid"))?;
    validate_document(&content)?;
    Ok(())
}

fn short(v: &Value, key: &str, max: usize) -> Result<Option<String>> {
    match &v[key] {
        Value::Null => Ok(None),
        Value::String(s) if s.chars().count() <= max && !s.chars().any(char::is_control) => {
            Ok(Some(s.clone()))
        }
        _ => Err(bad(&format!("{key} is text of at most {max} characters"))),
    }
}

/// Validates a spec for `kind` and returns it normalised.
fn check_spec(kind: &str, spec: &Value) -> Result<Value> {
    if !spec.is_object() {
        return Err(bad("spec must be an object"));
    }
    match kind {
        "document" => {
            let title = short(spec, "title", 200)?.filter(|t| !t.trim().is_empty());
            let Some(title) = title else {
                return Err(bad("a document template needs a title"));
            };
            check_blocks(&spec["blocks"], 100)?;
            Ok(json!({ "title": title, "blocks": spec["blocks"] }))
        }
        "channel" => {
            let prefix = short(spec, "name_prefix", 30)?;
            if let Some(p) = &prefix
                && !p
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            {
                return Err(bad("name_prefix uses a-z, 0-9, - and _"));
            }
            let mut out = json!({
                "name_prefix": prefix, "topic": short(spec, "topic", 250)?,
                "purpose": short(spec, "purpose", 250)?,
            });
            match spec["posting"].as_str() {
                None => {}
                Some(p @ ("everyone" | "admins")) => out["posting"] = json!(p),
                Some(_) => return Err(bad("posting is everyone or admins")),
            }
            if !spec["document"].is_null() {
                let d = &spec["document"];
                let title = short(d, "title", 200)?.filter(|t| !t.trim().is_empty());
                let Some(title) = title else {
                    return Err(bad("the starter document needs a title"));
                };
                check_blocks(&d["blocks"], 100)?;
                out["document"] = json!({ "title": title, "blocks": d["blocks"] });
            }
            if !spec["bookmarks"].is_null() {
                let arr = spec["bookmarks"]
                    .as_array()
                    .ok_or_else(|| bad("bookmarks must be a list"))?;
                if arr.len() > 20 {
                    return Err(StoreError::TooLarge("at most 20 bookmarks".into()));
                }
                let mut v = vec![];
                for b in arr {
                    let title = short(b, "title", 100)?.filter(|t| !t.trim().is_empty());
                    let url = short(b, "url", 2000)?;
                    match (title, url) {
                        (Some(t), Some(u))
                            if (u.starts_with("http://")
                                || u.starts_with("https://")
                                || u.starts_with("mailto:"))
                                && !u.contains(' ') =>
                        {
                            v.push(json!({ "title": t, "url": u }));
                        }
                        _ => {
                            return Err(bad(
                                "a bookmark needs a title and an http, https or mailto url",
                            ));
                        }
                    }
                }
                out["bookmarks"] = json!(v);
            }
            Ok(out)
        }
        _ => Err(bad("kind is channel or document")),
    }
}

fn load(conn: &Connection, ws: &str, id: &str) -> Result<(String, String, Value)> {
    if let Some(name) = id.strip_prefix(BUILTIN_PREFIX) {
        return builtins()
            .into_iter()
            .find(|(n, _, _)| *n == name)
            .map(|(n, k, s)| (n.to_owned(), k.to_owned(), s))
            .ok_or_else(|| StoreError::NotFound("template".into()));
    }
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT name, kind, spec_json FROM templates WHERE id = ?1 AND workspace = ?2",
            [id, ws],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (name, kind, spec) = row.ok_or_else(|| StoreError::NotFound("template".into()))?;
    Ok((
        name,
        kind,
        serde_json::from_str(&spec).unwrap_or(Value::Null),
    ))
}

fn can_manage(conn: &Connection, ws: &str, user: &str, admin_ok: bool) -> Result<()> {
    let role = ops::require_ws_member(conn, ws, user)?;
    if admin_ok && matches!(role.as_str(), "owner" | "admin") {
        return Ok(());
    }
    let open = super::admin::settings_value(conn, ws)?["member_templates"]
        .as_bool()
        .unwrap_or(false);
    if open && role != "guest" {
        return Ok(());
    }
    Err(StoreError::PolicyForbidden {
        policy: "member_templates",
        message: "Only admins manage templates here.".into(),
    })
}

fn changed(tx: &mut super::ops::Tx, ws: &str) -> Result<()> {
    tx.emit(
        ws,
        None,
        Audience::Workspace,
        "templates_changed",
        json!({}),
    )
}

fn row_json(id: &str, kind: &str, name: &str, spec: &Value) -> Value {
    json!({ "id": id, "kind": kind, "name": name, "builtin": false, "spec": spec })
}

impl SqliteStorage {
    pub fn list_templates(&self, ws: &str, user: &str, kind: Option<&str>) -> Result<Vec<Value>> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let mut out: Vec<Value> = builtins()
                .iter()
                .filter(|(_, k, _)| kind.is_none_or(|w| w == *k))
                .map(|(n, k, s)| builtin_json(n, k, s))
                .collect();
            let mut st = c.prepare(
                "SELECT id, kind, name, spec_json FROM templates WHERE workspace = ?1 ORDER BY name, id",
            )?;
            let rows = st.query_map([ws], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
            })?;
            for r in rows {
                let (id, k, n, s) = r?;
                if kind.is_none_or(|w| w == k) {
                    out.push(row_json(&id, &k, &n, &serde_json::from_str(&s).unwrap_or(Value::Null)));
                }
            }
            Ok(out)
        })
    }

    pub fn get_template(&self, ws: &str, user: &str, id: &str) -> Result<Value> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let (name, kind, spec) = load(c, ws, id)?;
            Ok(if id.starts_with(BUILTIN_PREFIX) {
                builtin_json(&name, &kind, &spec)
            } else {
                row_json(id, &kind, &name, &spec)
            })
        })
    }

    pub fn create_template(
        &self,
        ws: &str,
        user: &str,
        kind: &str,
        name: &str,
        spec: &Value,
        admin_ok: bool,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            can_manage(t.conn, ws, user, admin_ok)?;
            let name = name.trim();
            if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
                return Err(bad("name is 1 to 60 characters"));
            }
            let spec = check_spec(kind, spec)?;
            let n: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM templates WHERE workspace = ?1",
                [ws],
                |r| r.get(0),
            )?;
            if n >= MAX_TEMPLATES {
                return Err(StoreError::TooLarge(format!(
                    "at most {MAX_TEMPLATES} templates"
                )));
            }
            let id = new_id("tpl_");
            t.conn.execute(
                "INSERT INTO templates (id, workspace, kind, name, spec_json, created_by, created)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, ws, kind, name, spec.to_string(), user, i(t.now)],
            )?;
            changed(t, ws)?;
            Ok(row_json(&id, kind, name, &spec))
        })
    }

    pub fn patch_template(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        name: Option<&str>,
        spec: Option<&Value>,
        admin_ok: bool,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            can_manage(t.conn, ws, user, admin_ok)?;
            if id.starts_with(BUILTIN_PREFIX) {
                return Err(StoreError::Forbidden(
                    "built-in templates are read-only".into(),
                ));
            }
            let (mut n, kind, mut s) = load(t.conn, ws, id)?;
            if let Some(x) = name {
                let x = x.trim();
                if x.is_empty() || x.chars().count() > 60 || x.chars().any(char::is_control) {
                    return Err(bad("name is 1 to 60 characters"));
                }
                n = x.to_owned();
            }
            if let Some(x) = spec {
                s = check_spec(&kind, x)?;
            }
            t.conn.execute(
                "UPDATE templates SET name = ?2, spec_json = ?3 WHERE id = ?1",
                params![id, n, s.to_string()],
            )?;
            changed(t, ws)?;
            Ok(row_json(id, &kind, &n, &s))
        })
    }

    pub fn delete_template(
        &self,
        ws: &str,
        user: &str,
        id: &str,
        admin_ok: bool,
    ) -> Result<Committed<()>> {
        self.write(|t| {
            can_manage(t.conn, ws, user, admin_ok)?;
            if id.starts_with(BUILTIN_PREFIX) {
                return Err(StoreError::Forbidden(
                    "built-in templates are read-only".into(),
                ));
            }
            let n = t.conn.execute(
                "DELETE FROM templates WHERE id = ?1 AND workspace = ?2",
                [id, ws],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound("template".into()));
            }
            changed(t, ws)
        })
    }

    /// The title and blocks of a document template.
    pub fn document_template(&self, ws: &str, user: &str, id: &str) -> Result<(String, Content)> {
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let (_, kind, spec) = load(c, ws, id)?;
            if kind != "document" {
                return Err(bad("this is not a document template"));
            }
            let content: Content = serde_json::from_value(json!({ "blocks": spec["blocks"] }))?;
            Ok((
                spec["title"].as_str().unwrap_or_default().to_owned(),
                content,
            ))
        })
    }

    /// Creates a channel from a channel template in one write.
    pub fn create_conversation_from_template(
        &self,
        ws: &str,
        actor: &str,
        mut req: CreateConversation,
        template: &str,
    ) -> Result<Committed<Conversation>> {
        self.write(|t| {
            let (_, kind, spec) = load(t.conn, ws, template)?;
            if kind != "channel" {
                return Err(bad("this is not a channel template"));
            }
            let base = req.name.clone().unwrap_or_default();
            if let Some(p) = spec["name_prefix"].as_str() {
                req.name = Some(format!("{p}{base}"));
            }
            if req.topic.is_none() {
                req.topic = spec["topic"].as_str().map(str::to_owned);
            }
            let c = ops::create_conversation(t, ws, actor, req)?;
            if t.replayed {
                // A replayed create returns the original and applies nothing again.
                return Ok(c);
            }
            if let Some(p) = spec["purpose"].as_str() {
                t.conn.execute(
                    "UPDATE conversations SET purpose = ?2 WHERE id = ?1",
                    [&c.id, p],
                )?;
            }
            if spec["posting"] == "admins" {
                t.conn.execute(
                    "UPDATE conversations SET posting = 'admins' WHERE id = ?1",
                    [&c.id],
                )?;
            }
            if let Some(bs) = spec["bookmarks"].as_array() {
                for (n, b) in bs.iter().enumerate() {
                    t.conn.execute(
                        "INSERT INTO bookmarks (id, conversation, title, url, position) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![new_id("bm_"), c.id, b["title"].as_str(), b["url"].as_str(), n as i64],
                    )?;
                }
            }
            if !spec["document"].is_null() {
                let content: Content =
                    serde_json::from_value(json!({ "blocks": spec["document"]["blocks"] }))?;
                let Created::Doc(_) = documents::create_in(
                    t,
                    ws,
                    actor,
                    spec["document"]["title"].as_str().unwrap_or("Notes"),
                    Some(content),
                    Some(&c.id),
                )?
                else {
                    return Err(StoreError::Internal("a new channel had a document".into()));
                };
            }
            ops::conversation(t.conn, ws, actor, &c.id)
        })
    }
}
