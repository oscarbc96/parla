//! Validation and plain-text form of rich text (P§8.7).

use parla_protocol::{Block, Content, Inline, ListItem};

use super::error::{Result, StoreError};
use super::types::StoreLimits;

const MAX_DEPTH: usize = 8;

fn bad(msg: &str) -> StoreError {
    StoreError::InvalidRequest(msg.to_owned())
}

/// Validates `content` or builds it from `text`, and returns it with its
/// plain-text form.
pub(crate) fn normalize(
    content: Option<Content>,
    text: Option<String>,
    limits: &StoreLimits,
) -> Result<(Content, String)> {
    let content = match (content, text) {
        (Some(c), _) => c,
        (None, Some(t)) => {
            if t.len() > limits.max_text_bytes {
                return Err(StoreError::TooLarge("message text is too large".into()));
            }
            if t.trim().is_empty() {
                return Err(bad("text is empty"));
            }
            Content::text(&t)
        }
        (None, None) => return Err(bad("content or text is required")),
    };
    if content.blocks.is_empty() {
        return Err(bad("content has no blocks"));
    }
    validate_blocks(&content.blocks, 0)?;
    validate_actions(&content)?;
    let plain = plain_text(&content);
    if plain.len() > limits.max_text_bytes {
        return Err(StoreError::TooLarge("message text is too large".into()));
    }
    let json_len = serde_json::to_string(&content)?.len();
    if json_len > limits.max_text_bytes * 4 {
        return Err(StoreError::TooLarge("message content is too large".into()));
    }
    Ok((content, plain))
}

fn validate_blocks(blocks: &[Block], depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(bad("blocks are nested too deeply"));
    }
    for b in blocks {
        match b {
            Block::Paragraph { inlines } => validate_inlines(inlines)?,
            Block::Heading { inlines, level } => {
                if !(1..=3).contains(level) {
                    return Err(bad("heading level must be 1 to 3"));
                }
                validate_inlines(inlines)?;
            }
            Block::Quote { blocks } => validate_blocks(blocks, depth + 1)?,
            Block::Code { .. } | Block::Divider {} | Block::Image { .. } => {}
            Block::List { items, .. } => {
                for ListItem { inlines, .. } in items {
                    validate_inlines(inlines)?;
                }
            }
            Block::Table { rows, .. } => {
                for cell in rows.iter().flatten() {
                    validate_inlines(cell)?;
                }
            }
            Block::Card { .. } | Block::Call { .. } => {
                return Err(bad("card and call blocks are set by the server"));
            }
            Block::Unknown(v)
                if depth == 0 && (v["type"] == "actions" || super::app_blocks::is_app_block(v)) => {
            }
            Block::Unknown(_) => return Err(bad("unknown block type")),
        }
    }
    Ok(())
}

/// Elements in one message.
pub(crate) const MAX_ACTIONS: usize = 25;

pub(crate) fn text_len(v: &serde_json::Value, key: &str, max: usize, required: bool) -> Result<()> {
    match v.get(key) {
        None | Some(serde_json::Value::Null) if !required => Ok(()),
        Some(serde_json::Value::String(s))
            if s.chars().count() <= max && (!required || !s.trim().is_empty()) =>
        {
            Ok(())
        }
        _ => Err(bad(&format!("{key} is a text of at most {max} characters"))),
    }
}

/// Whether `id` is a valid control id: 1 to 64 letters, digits, `_`, `-`, `.`.
pub(crate) fn valid_action_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Checks one control (a button, a select or one of the newer kinds): its id
/// is valid and not in `seen`, and its fields are within bounds. A `select`
/// or `multi_select` may name `options_query` instead of listing its options
/// (`allow_query`).
pub(crate) fn validate_control(
    e: &serde_json::Value,
    seen: &mut std::collections::HashSet<String>,
    allow_query: bool,
) -> Result<()> {
    let id = e["id"].as_str().unwrap_or_default();
    if !valid_action_id(id) || !seen.insert(id.to_owned()) {
        return Err(bad(
            "a control id is 1 to 64 letters, digits, _ - . and unique",
        ));
    }
    text_len(e, "confirm", 200, false)?;
    let kind = e["type"].as_str();
    let query = e.get("options_query").filter(|q| !q.is_null());
    if query.is_some() && !(allow_query && matches!(kind, Some("select" | "multi_select"))) {
        return Err(bad("options_query is for selects and multi selects"));
    }
    if let Some(q) = query {
        let o = q
            .as_object()
            .ok_or_else(|| bad("options_query is an object"))?;
        if o.keys().any(|k| k != "min_length") {
            return Err(bad("options_query takes only min_length"));
        }
        let ok = match o.get("min_length") {
            None | Some(serde_json::Value::Null) => true,
            Some(n) => n
                .as_u64()
                .is_some_and(|n| (1..=parla_protocol::views::MAX_MIN_LENGTH).contains(&n)),
        };
        if !ok {
            return Err(bad(&format!(
                "options_query.min_length is 1 to {}",
                parla_protocol::views::MAX_MIN_LENGTH
            )));
        }
    }
    match kind {
        Some("button") => {
            text_len(e, "label", 75, true)?;
            text_len(e, "value", 200, false)?;
            if !matches!(e["style"].as_str(), None | Some("primary" | "danger")) {
                return Err(bad("style is primary or danger"));
            }
        }
        Some("select") => {
            text_len(e, "placeholder", 75, false)?;
            let opts = e["options"].as_array().map_or(&[][..], |a| a.as_slice());
            let min = usize::from(query.is_none());
            if opts.len() < min || opts.len() > 100 {
                return Err(bad("a select has 1 to 100 options"));
            }
            for o in opts {
                text_len(o, "label", 75, true)?;
                text_len(o, "value", 200, true)?;
            }
        }
        Some("multi_select") if query.is_some() => {
            // Options come from the bot; any listed ones are a first page.
            let mut plain = e.clone();
            if let Some(o) = plain.as_object_mut() {
                o.remove("options_query");
                if o.get("options")
                    .and_then(|v| v.as_array())
                    .is_none_or(|a| a.is_empty())
                {
                    o.insert(
                        "options".into(),
                        serde_json::json!([{ "value": "_", "label": "_" }]),
                    );
                }
                o.remove("initial");
            }
            crate::workflows::elements::validate_element(&plain, &format!("control `{id}`"))
                .map_err(|m| bad(&m))?;
        }
        Some(k) if crate::workflows::elements::is_new_kind(k) => {
            crate::workflows::elements::validate_element(e, &format!("control `{id}`"))
                .map_err(|m| bad(&m))?;
        }
        other => return Err(bad(&crate::workflows::elements::unknown_kind(other))),
    }
    Ok(())
}

/// Checks the `actions`, `section`, `context` and image-by-address blocks of
/// a message: element kinds, id rules, sizes and counts.
fn validate_actions(content: &Content) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    let mut counts = super::app_blocks::Counts::default();
    for b in &content.blocks {
        let Block::Unknown(v) = b else { continue };
        if v["type"] == "actions" {
            let els = v["elements"]
                .as_array()
                .ok_or_else(|| bad("actions needs elements"))?;
            for e in els {
                validate_control(e, &mut seen, true)?;
            }
        } else if super::app_blocks::is_app_block(v) {
            super::app_blocks::validate_block(v, &mut seen, true, &mut counts)?;
        }
        if seen.len() > MAX_ACTIONS {
            return Err(bad("a message holds at most 25 controls"));
        }
    }
    super::app_blocks::check_counts(&counts)
}

/// Whether the content carries interactive controls.
pub(crate) fn has_actions(content: &Content) -> bool {
    content
        .blocks
        .iter()
        .any(|b| matches!(b, Block::Unknown(v) if v["type"] == "actions" || super::app_blocks::is_app_block(v)))
}

pub(crate) fn validate_inlines(inlines: &[Inline]) -> Result<()> {
    for i in inlines {
        match i {
            Inline::Link { url, inlines } => {
                let ok = ["http://", "https://", "mailto:"].iter().any(|p| {
                    url.len() > p.len()
                        && url
                            .get(..p.len())
                            .is_some_and(|h| h.eq_ignore_ascii_case(p))
                });
                if !ok {
                    return Err(bad("link scheme must be http, https or mailto"));
                }
                validate_inlines(inlines)?;
            }
            Inline::Unknown(_) => return Err(bad("unknown inline type")),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn inline_text(inlines: &[Inline], out: &mut String) {
    for i in inlines {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { url, inlines } => {
                if inlines.is_empty() {
                    out.push_str(url);
                } else {
                    inline_text(inlines, out);
                }
            }
            Inline::User { id } => {
                out.push('@');
                out.push_str(id);
            }
            Inline::Conversation { id } => {
                out.push('#');
                out.push_str(id);
            }
            Inline::UserGroup { id } => {
                out.push('@');
                out.push_str(id);
            }
            Inline::Broadcast { scope } => {
                out.push('@');
                out.push_str(scope.as_str());
            }
            Inline::Emoji { name, unicode } => {
                if let Some(u) = unicode {
                    out.push_str(u);
                } else if let Some(n) = name {
                    out.push_str(n);
                }
            }
            Inline::Date { ts, .. } => out.push_str(&ts.to_string()),
            Inline::LineBreak {} => out.push('\n'),
            Inline::Unknown(_) => {}
        }
    }
}

fn block_text(blocks: &[Block], out: &mut String) {
    for (n, b) in blocks.iter().enumerate() {
        if n > 0 && !out.ends_with('\n') {
            out.push('\n');
        }
        match b {
            Block::Paragraph { inlines } | Block::Heading { inlines, .. } => {
                inline_text(inlines, out)
            }
            Block::Quote { blocks } => block_text(blocks, out),
            Block::Code { text, .. } => out.push_str(text),
            Block::List { items, .. } => {
                for (k, it) in items.iter().enumerate() {
                    if k > 0 {
                        out.push('\n');
                    }
                    out.push_str("- ");
                    inline_text(&it.inlines, out);
                }
            }
            Block::Table { rows, .. } => {
                for (r, row) in rows.iter().enumerate() {
                    if r > 0 {
                        out.push('\n');
                    }
                    for (c, cell) in row.iter().enumerate() {
                        if c > 0 {
                            out.push('\t');
                        }
                        inline_text(cell, out);
                    }
                }
            }
            Block::Image { alt, .. } => {
                if let Some(a) = alt {
                    out.push_str(a);
                }
            }
            Block::Unknown(v) => super::app_blocks::plain(v, out),
            Block::Divider {} | Block::Call { .. } => {}
            Block::Card { title, url, .. } => out.push_str(title.as_deref().unwrap_or(url)),
        }
    }
}

/// The server-produced plain-text form of `content`.
pub fn plain_text(content: &Content) -> String {
    let mut out = String::new();
    block_text(&content.blocks, &mut out);
    out
}

/// Blocks in one document.
pub(crate) const MAX_DOC_BLOCKS: usize = 5000;

fn checklist_items(v: &serde_json::Value) -> Result<Vec<(Vec<Inline>, bool)>> {
    let items = v["items"]
        .as_array()
        .ok_or_else(|| bad("a checklist needs items"))?;
    let mut out = vec![];
    for it in items {
        let inlines: Vec<Inline> = serde_json::from_value(it["inlines"].clone())
            .map_err(|_| bad("a checklist item needs inlines"))?;
        let checked = it["checked"].as_bool().unwrap_or(false);
        out.push((inlines, checked));
    }
    Ok(out)
}

fn document_blocks(blocks: &[Block], depth: usize, files: &mut Vec<String>) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(bad("blocks are nested too deeply"));
    }
    for b in blocks {
        match b {
            Block::Image { file, .. } => files.push(file.clone()),
            Block::Quote { blocks } => document_blocks(blocks, depth + 1, files)?,
            Block::Card { .. } | Block::Call { .. } => {
                return Err(bad("card and call blocks are not part of documents"));
            }
            Block::Unknown(v) if v["type"] == "checklist" => {
                for (inlines, _) in checklist_items(v)? {
                    validate_inlines(&inlines)?;
                }
            }
            Block::Unknown(_) => return Err(bad("unknown block type")),
            other => validate_blocks(std::slice::from_ref(other), depth)?,
        }
    }
    Ok(())
}

/// Validates a document body and returns its plain text and the files it
/// shows (to be checked by the caller).
pub(crate) fn validate_document(content: &Content) -> Result<(String, Vec<String>)> {
    if content.blocks.len() > MAX_DOC_BLOCKS {
        return Err(StoreError::TooLarge(format!(
            "a document holds at most {MAX_DOC_BLOCKS} blocks"
        )));
    }
    let mut files = vec![];
    document_blocks(&content.blocks, 0, &mut files)?;
    let mut text = plain_text(content);
    for b in &content.blocks {
        if let Block::Unknown(v) = b
            && v["type"] == "checklist"
        {
            for (inlines, _) in checklist_items(v)? {
                if !text.is_empty() {
                    text.push('\n');
                }
                inline_text(&inlines, &mut text);
            }
        }
    }
    Ok((text, files))
}
