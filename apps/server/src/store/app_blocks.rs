//! The blocks only apps use (protocol 9.9.8, 9.12): `section` (text, fields
//! and one accessory), `context` and images by address, and the blocks of a
//! modal view. Pure checks of JSON; what is stored is the JSON as sent.

use std::collections::HashSet;

use parla_protocol::{Inline, app_blocks as lim, views};
use serde_json::{Map, Value};

use super::content::{inline_text, text_len, validate_control, validate_inlines};
use super::error::{Result, StoreError};

fn bad(m: &str) -> StoreError {
    StoreError::InvalidRequest(m.to_owned())
}

/// Whether `v` is one of the blocks this module owns (`section`, `context`,
/// or an `image` that names an address instead of a file).
pub(crate) fn is_app_block(v: &Value) -> bool {
    match v["type"].as_str() {
        Some("section" | "context") => true,
        Some("image") => v.get("url").is_some() && v.get("file").is_none(),
        _ => false,
    }
}

fn only(o: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<()> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(bad(&format!("{what}: unknown field `{k}`"))),
        None => Ok(()),
    }
}

/// An `http` or `https` address without credentials, at most 2000 characters.
pub(crate) fn valid_image_url(u: &str) -> bool {
    if u.len() > lim::MAX_IMAGE_URL || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    url::Url::parse(u).is_ok_and(|p| {
        matches!(p.scheme(), "http" | "https")
            && p.host_str().is_some()
            && p.username().is_empty()
            && p.password().is_none()
    })
}

/// `{ type: "image", url, alt? }`; returns nothing, the caller counts it.
fn image_by_url(v: &Value, what: &str) -> Result<()> {
    let o = v.as_object().ok_or_else(|| bad("an image is an object"))?;
    only(o, &["type", "url", "alt"], what)?;
    match v["url"].as_str() {
        Some(u) if valid_image_url(u) => {}
        _ => {
            return Err(bad(&format!(
                "{what}: url is an http or https address of at most {} characters without credentials",
                lim::MAX_IMAGE_URL
            )));
        }
    }
    text_len(v, "alt", lim::MAX_IMAGE_ALT, false)
}

/// The most inlines in one text of a section, a field or a context.
const MAX_TEXT_INLINES: usize = 100;

/// Parses a text given as a list of inlines (§8.7). `None` when `v` is not a
/// list.
fn inlines_of(v: &Value) -> Option<Result<Vec<Inline>>> {
    let a = v.as_array()?;
    Some(
        serde_json::from_value::<Vec<Inline>>(Value::Array(a.clone()))
            .map_err(|_| bad("a text list holds inlines")),
    )
}

/// A text of a section, a field or a context: a plain string, or a list of
/// inlines (styles, links, mentions of people, conversations and groups,
/// broadcasts, emoji and dates) checked like the text of a message. `max`
/// counts the characters of the plain form.
fn app_text(v: &Value, key: &str, max: usize, required: bool) -> Result<()> {
    let Some(parsed) = v.get(key).and_then(inlines_of) else {
        return text_len(v, key, max, required);
    };
    let inl = parsed?;
    if inl.len() > MAX_TEXT_INLINES {
        return Err(bad(&format!(
            "{key} holds at most {MAX_TEXT_INLINES} inlines"
        )));
    }
    validate_inlines(&inl)?;
    let mut plain = String::new();
    inline_text(&inl, &mut plain);
    if plain.chars().count() > max || (required && plain.trim().is_empty()) {
        return Err(bad(&format!("{key} is a text of at most {max} characters")));
    }
    Ok(())
}

/// The inlines of every text list of an app block (section text, fields,
/// context elements), for mentions.
pub(crate) fn text_inlines(v: &Value) -> Vec<Vec<Inline>> {
    let mut out = vec![];
    let mut take = |t: &Value| {
        if let Some(Ok(i)) = inlines_of(t) {
            out.push(i);
        }
    };
    match v["type"].as_str() {
        Some("section") => {
            take(&v["text"]);
            for f in v["fields"].as_array().into_iter().flatten() {
                take(&f["text"]);
            }
        }
        Some("context") => {
            for e in v["elements"].as_array().into_iter().flatten() {
                take(&e["text"]);
            }
        }
        _ => {}
    }
    out
}

/// What one pass over the blocks of a message or a view counted.
#[derive(Default)]
pub(crate) struct Counts {
    pub blocks: usize,
    pub images: usize,
}

fn validate_section(
    v: &Value,
    seen: &mut HashSet<String>,
    allow_query: bool,
    counts: &mut Counts,
) -> Result<()> {
    let o = v.as_object().ok_or_else(|| bad("a section is an object"))?;
    only(o, &["type", "text", "fields", "accessory"], "section")?;
    let has_text = match o.get("text") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) if !s.trim().is_empty() => {
            text_len(v, "text", lim::MAX_SECTION_TEXT, true)?;
            true
        }
        Some(Value::Array(_)) => {
            app_text(v, "text", lim::MAX_SECTION_TEXT, true)?;
            true
        }
        _ => {
            return Err(bad(&format!(
                "section.text is a text of 1 to {} characters",
                lim::MAX_SECTION_TEXT
            )));
        }
    };
    let has_fields = match o.get("fields") {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= lim::MAX_SECTION_FIELDS => {
            for f in a {
                let fo = f
                    .as_object()
                    .ok_or_else(|| bad("a section field is an object with text"))?;
                only(fo, &["text"], "section field")?;
                app_text(f, "text", lim::MAX_FIELD_TEXT, true)?;
            }
            true
        }
        _ => {
            return Err(bad(&format!(
                "section.fields holds 1 to {} fields",
                lim::MAX_SECTION_FIELDS
            )));
        }
    };
    if !has_text && !has_fields {
        return Err(bad("a section needs text or fields"));
    }
    match o.get("accessory") {
        None | Some(Value::Null) => {}
        Some(a) if a.is_object() => {
            if a["type"] == "image" {
                image_by_url(a, "section.accessory")?;
                counts.images += 1;
            } else {
                validate_control(a, seen, allow_query)?;
            }
        }
        Some(_) => return Err(bad("a section has one accessory element")),
    }
    Ok(())
}

fn validate_context(v: &Value, counts: &mut Counts) -> Result<()> {
    let o = v.as_object().ok_or_else(|| bad("a context is an object"))?;
    only(o, &["type", "elements"], "context")?;
    let els = v["elements"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= lim::MAX_CONTEXT_ELEMENTS)
        .ok_or_else(|| {
            bad(&format!(
                "context.elements holds 1 to {} elements",
                lim::MAX_CONTEXT_ELEMENTS
            ))
        })?;
    for e in els {
        let eo = e
            .as_object()
            .ok_or_else(|| bad("a context element is an object"))?;
        match e["type"].as_str() {
            Some("text") => {
                only(eo, &["type", "text"], "context element")?;
                app_text(e, "text", lim::MAX_CONTEXT_TEXT, true)?;
            }
            Some("image") => {
                image_by_url(e, "context element")?;
                counts.images += 1;
            }
            _ => return Err(bad("a context element is a text or an image")),
        }
    }
    Ok(())
}

/// Validates one block of this module; `seen` holds the control ids of the
/// message or view so far.
pub(crate) fn validate_block(
    v: &Value,
    seen: &mut HashSet<String>,
    allow_query: bool,
    counts: &mut Counts,
) -> Result<()> {
    counts.blocks += 1;
    match v["type"].as_str() {
        Some("section") => validate_section(v, seen, allow_query, counts),
        Some("context") => validate_context(v, counts),
        _ => {
            image_by_url(v, "image")?;
            counts.images += 1;
            Ok(())
        }
    }
}

/// The limits of one message: 20 of these blocks and 10 images by address.
pub(crate) fn check_counts(c: &Counts) -> Result<()> {
    if c.blocks > lim::MAX_BLOCKS {
        return Err(bad(&format!(
            "a message holds at most {} section, context and image blocks",
            lim::MAX_BLOCKS
        )));
    }
    if c.images > lim::MAX_IMAGES {
        return Err(bad(&format!(
            "a message holds at most {} images by address",
            lim::MAX_IMAGES
        )));
    }
    Ok(())
}

/// The blocks of a modal view: `section`, `context`, `divider`, `image` by
/// address and `actions`, at most 50, control ids unique. Selects may load
/// their options from the bot (`options_query`).
pub(crate) fn validate_view_blocks(blocks: &Value) -> Result<()> {
    let list = blocks
        .as_array()
        .ok_or_else(|| bad("modal.blocks is a list"))?;
    if list.len() > views::MAX_VIEW_BLOCKS {
        return Err(bad(&format!(
            "a view holds at most {} blocks",
            views::MAX_VIEW_BLOCKS
        )));
    }
    let mut seen = HashSet::new();
    let mut counts = Counts::default();
    for b in list {
        let o = b.as_object().ok_or_else(|| bad("a block is an object"))?;
        match b["type"].as_str() {
            Some("divider") => only(o, &["type"], "divider")?,
            Some("actions") => {
                only(o, &["type", "elements"], "actions")?;
                let els = b["elements"]
                    .as_array()
                    .ok_or_else(|| bad("actions needs elements"))?;
                for e in els {
                    validate_control(e, &mut seen, true)?;
                }
            }
            Some("section" | "context") => validate_block(b, &mut seen, true, &mut counts)?,
            Some("image") => {
                validate_block(b, &mut seen, true, &mut counts)?;
            }
            _ => {
                return Err(bad(
                    "a view block is a section, context, divider, image or actions",
                ));
            }
        }
    }
    if seen.len() > super::content::MAX_ACTIONS {
        return Err(bad("a view holds at most 25 controls"));
    }
    if counts.images > lim::MAX_IMAGES {
        return Err(bad(&format!(
            "a view holds at most {} images by address",
            lim::MAX_IMAGES
        )));
    }
    Ok(())
}

/// The addresses of the images of a list of blocks, in document order: image
/// blocks, section accessories and context elements.
pub(crate) fn image_urls(blocks: &[Value]) -> Vec<String> {
    let mut out = vec![];
    for b in blocks {
        match b["type"].as_str() {
            Some("image") => {
                if let Some(u) = b["url"].as_str() {
                    out.push(u.to_owned());
                }
            }
            Some("section") => {
                let a = &b["accessory"];
                if a["type"] == "image"
                    && let Some(u) = a["url"].as_str()
                {
                    out.push(u.to_owned());
                }
            }
            Some("context") => {
                for e in b["elements"].as_array().into_iter().flatten() {
                    if e["type"] == "image"
                        && let Some(u) = e["url"].as_str()
                    {
                        out.push(u.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The text of a section or context, for the plain-text form of a message.
pub(crate) fn plain(v: &Value, out: &mut String) {
    let mut push = |s: &str| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(s);
    };
    let text = |t: &Value| -> Option<String> {
        match t {
            Value::String(s) => Some(s.clone()),
            other => inlines_of(other)?.ok().map(|i| {
                let mut s = String::new();
                inline_text(&i, &mut s);
                s
            }),
        }
    };
    match v["type"].as_str() {
        Some("section") => {
            if let Some(t) = text(&v["text"]) {
                push(&t);
            }
            for f in v["fields"].as_array().into_iter().flatten() {
                if let Some(t) = text(&f["text"]) {
                    push(&t);
                }
            }
        }
        Some("context") => {
            for e in v["elements"].as_array().into_iter().flatten() {
                if let Some(t) = text(&e["text"]) {
                    push(&t);
                }
            }
        }
        Some("image") => {
            if let Some(t) = v["alt"].as_str() {
                push(t);
            }
        }
        _ => {}
    }
}

/// A name folded for comparison: lower case, white space collapsed.
fn fold(n: &str) -> String {
    n.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Names no app may give a message: words of authority and the product name.
const RESERVED_NAMES: &[&str] = &["admin", "owner", "administrator", "system", "parla"];

/// A name an app gives a message is not the name of an active member of the
/// workspace (display or real name; the app's own bot excepted) and not a word
/// of authority.
fn check_not_impersonating(
    conn: &super::db::Connection,
    ws: &str,
    actor: Option<&str>,
    name: &str,
) -> Result<()> {
    let f = fold(name);
    if RESERVED_NAMES.contains(&f.as_str()) {
        return Err(bad("display_name may not be a name of authority"));
    }
    let first = f.split(' ').next().unwrap_or_default().to_owned();
    let mut st = conn.prepare(
        "SELECT u.display_name, u.real_name FROM memberships m JOIN users u ON u.id = m.user
         WHERE m.workspace = ?1 AND (m.expires IS NULL OR m.expires > parla_now())
           AND u.deactivated = 0 AND (?2 IS NULL OR u.id <> ?2)
           AND (instr(lower(u.display_name), ?3) = 1 OR instr(lower(u.real_name), ?3) = 1)",
    )?;
    let rows = st.query_map(super::db::params![ws, actor, first], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
        ))
    })?;
    for r in rows {
        let (d, real) = r?;
        if [d, real].into_iter().flatten().any(|x| fold(&x) == f) {
            return Err(bad(
                "display_name is the name of a member of this workspace",
            ));
        }
    }
    Ok(())
}

/// The name and icon an app gave one message, after the checks: the
/// workspace allows it (`app_name_override`), the name is a short text like a
/// display name and the icon is a Unicode emoji or a custom emoji of the
/// workspace. `None` when neither was given.
pub(crate) fn check_override(
    conn: &super::db::Connection,
    ws: &str,
    actor: Option<&str>,
    name: Option<&str>,
    icon: Option<&str>,
) -> Result<Option<(Option<String>, Option<String>)>> {
    use super::db::{OptionalExtension, params};
    if name.is_none() && icon.is_none() {
        return Ok(None);
    }
    if !super::admin::settings_flag(conn, ws, "app_name_override", true)? {
        return Err(StoreError::PolicyForbidden {
            policy: "app_name_override",
            message: "This workspace does not let apps name their own messages.".into(),
        });
    }
    let name = match name {
        None => None,
        Some(n) => {
            let n = n.trim();
            if n.is_empty() || n.chars().count() > 100 || n.chars().any(char::is_control) {
                return Err(bad(
                    "display_name is 1 to 100 characters without control characters",
                ));
            }
            check_not_impersonating(conn, ws, actor, n)?;
            Some(n.to_owned())
        }
    };
    let icon = match icon {
        None => None,
        Some(e) => {
            super::reactions::validate_emoji(e)?;
            if let Some(custom) = e.strip_prefix(':').and_then(|r| r.strip_suffix(':')) {
                let known: Option<i64> = conn
                    .query_row(
                        "SELECT 1 FROM emoji WHERE workspace = ?1 AND name = ?2",
                        params![ws, custom],
                        |r| r.get(0),
                    )
                    .optional()?;
                if known.is_none() {
                    return Err(bad(
                        "icon_emoji names an emoji this workspace does not have",
                    ));
                }
            }
            Some(e.to_owned())
        }
    };
    Ok(Some((name, icon)))
}

/// The extra blocks of a workflow `send_message` step: display blocks only
/// (no controls, since nothing answers them), at most 20.
pub(crate) fn validate_display_blocks(v: &Value) -> Result<()> {
    let list = v.as_array().ok_or_else(|| bad("blocks is a list"))?;
    if list.len() > lim::MAX_BLOCKS {
        return Err(bad(&format!(
            "blocks holds at most {} blocks",
            lim::MAX_BLOCKS
        )));
    }
    for b in list {
        match b["type"].as_str() {
            Some("divider" | "context" | "image") => {}
            Some("section") => {
                let a = &b["accessory"];
                if !a.is_null() && a["type"] != "image" {
                    return Err(bad(
                        "a section of a workflow message has an image accessory only",
                    ));
                }
            }
            _ => {
                return Err(bad(
                    "a block of a workflow message is a section, context, divider or image",
                ));
            }
        }
    }
    validate_view_blocks(v)
}

/// The metadata an app attached to a message: a short event type and a JSON
/// object of at most 8 KiB.
pub(crate) fn check_metadata(m: &parla_protocol::MessageMetadata) -> Result<()> {
    let t = &m.event_type;
    if !(1..=64).contains(&t.len())
        || !t.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
    {
        return Err(bad(
            "metadata.event_type is 1 to 64 characters of a-z, 0-9, _, . and -",
        ));
    }
    if !m.payload.is_object() {
        return Err(bad("metadata.payload is an object"));
    }
    if serde_json::to_string(&m.payload)?.len() > parla_protocol::MAX_METADATA_PAYLOAD {
        return Err(bad("metadata.payload is at most 8 KiB"));
    }
    Ok(())
}
