//! A composed message as Slack takes it: mrkdwn `text` (the fallback) and,
//! when everything in it has a faithful form, a `rich_text` block as the web
//! client sends it.
//!
//! The shape follows Slack's public Block Kit reference for `rich_text`
//! (`rich_text_section`, `rich_text_list` with `style`, `indent`, `offset` and
//! `border`, `rich_text_quote`, `rich_text_preformatted`), not a fresh capture.

use domain::{Block, Broadcast, CodeLink, Inline, ListStyle, Style};
use serde_json::{Map, Value, json};

use crate::entities::{Angle, parse_angle};

const MARK: char = '\u{2}';

/// What goes in `text` and `blocks` of a post, reply, edit or schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// Slack mrkdwn without the composer's underline markers.
    pub text: String,
    /// The JSON array for the `blocks` parameter, `None` when the text is
    /// empty or has a part that blocks cannot carry faithfully (text only).
    pub blocks: Option<String>,
}

/// Splits composed `wire` markup (mrkdwn plus [`domain::UNDERLINE_MARK`]) into
/// the `text` and `blocks` parameters.
pub fn outgoing(wire: &str) -> Outgoing {
    let text = if wire.contains(MARK) {
        wire.replace(MARK, "")
    } else {
        wire.to_string()
    };
    let blocks = if text.trim().is_empty() || !faithful(&text) {
        None
    } else {
        rich_text(&crate::mrkdwn::parse_composed(wire).blocks)
    };
    Outgoing { text, blocks }
}

/// False when an angle token has no `rich_text` element: a date or an unknown
/// `<!command>`.
fn faithful(text: &str) -> bool {
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        match after.find(['<', '>']) {
            Some(j) if after.as_bytes()[j] == b'>' => {
                if matches!(
                    parse_angle(&after[..j]),
                    Some(Angle::Label(_) | Angle::Inline(Inline::Date { .. }))
                ) {
                    return false;
                }
                rest = &after[j + 1..];
            }
            Some(j) => rest = &after[j..],
            None => break,
        }
    }
    true
}

fn rich_text(blocks: &[Block]) -> Option<String> {
    let mut elements: Vec<Value> = Vec::new();
    // Paragraphs that follow each other are one section, a blank line apart.
    let mut section: Option<Vec<Value>> = None;
    for b in blocks {
        match b {
            Block::Paragraph(items) => {
                let mut els = inlines(items)?;
                if els.is_empty() {
                    return None;
                }
                match &mut section {
                    Some(s) => {
                        s.push(json!({"type": "text", "text": "\n\n"}));
                        s.append(&mut els);
                    }
                    None => section = Some(els),
                }
                continue;
            }
            _ => {
                if let Some(s) = section.take() {
                    elements.push(json!({"type": "rich_text_section", "elements": s}));
                }
            }
        }
        match b {
            Block::List {
                style,
                indent,
                items,
            } => {
                let mut list = Map::new();
                list.insert("type".into(), "rich_text_list".into());
                let (name, offset) = match style {
                    ListStyle::Bullet | ListStyle::Check { .. } => ("bullet", 0),
                    ListStyle::Ordered { start } => ("ordered", start.saturating_sub(1)),
                };
                list.insert("style".into(), name.into());
                list.insert("indent".into(), (*indent).into());
                if offset > 0 {
                    list.insert("offset".into(), offset.into());
                }
                list.insert("border".into(), 0.into());
                let mut rows = Vec::with_capacity(items.len());
                for item in items {
                    let els = inlines(item)?;
                    if els.is_empty() {
                        return None;
                    }
                    rows.push(json!({"type": "rich_text_section", "elements": els}));
                }
                list.insert("elements".into(), rows.into());
                elements.push(list.into());
            }
            Block::Quote(inner) => {
                let [Block::Paragraph(items)] = inner.as_slice() else {
                    return None;
                };
                let els = inlines(items)?;
                if els.is_empty() {
                    return None;
                }
                elements.push(json!({"type": "rich_text_quote", "elements": els, "border": 0}));
            }
            Block::Code { lang, text, links } if !text.is_empty() => {
                let mut block = json!({
                    "type": "rich_text_preformatted",
                    "elements": code_elements(text, links),
                    "border": 0,
                });
                if let Some(lang) = lang {
                    block["language"] = Value::from(&**lang);
                }
                elements.push(block);
            }
            _ => return None,
        }
    }
    if let Some(s) = section {
        elements.push(json!({"type": "rich_text_section", "elements": s}));
    }
    if elements.is_empty() {
        return None;
    }
    serde_json::to_string(&json!([{"type": "rich_text", "elements": elements}])).ok()
}

/// The text of a code block, with a `link` element over each link.
fn code_elements(text: &str, links: &[CodeLink]) -> Vec<Value> {
    let mut out = Vec::with_capacity(links.len() * 2 + 1);
    let mut at = 0;
    let plain = |part: &str| json!({"type": "text", "text": part});
    for l in links {
        if at < l.range.start {
            out.push(plain(&text[at..l.range.start]));
        }
        let label = &text[l.range.clone()];
        let mut e = json!({"type": "link", "url": &*l.url});
        if label != &*l.url {
            e["text"] = label.into();
        }
        out.push(e);
        at = l.range.end;
    }
    if at < text.len() {
        out.push(plain(&text[at..]));
    }
    out
}

fn style_value(s: Style, code: bool) -> Option<Value> {
    let mut m = Map::new();
    for (on, key) in [
        (s.bold, "bold"),
        (s.italic, "italic"),
        (s.strike, "strike"),
        (s.underline, "underline"),
        (code, "code"),
    ] {
        if on {
            m.insert(key.into(), true.into());
        }
    }
    (!m.is_empty()).then(|| m.into())
}

fn inlines(items: &[Inline]) -> Option<Vec<Value>> {
    let mut out = Vec::with_capacity(items.len());
    for i in items {
        match i {
            Inline::Text { text, style } => push_text(&mut out, text, *style),
            Inline::Code(t) => {
                let mut e = json!({"type": "text", "text": &**t});
                e["style"] = json!({"code": true});
                out.push(e);
            }
            Inline::Link { url, label, style } => {
                let mut e = json!({"type": "link", "url": &**url});
                if let Some(l) = label {
                    e["text"] = (&**l).into();
                }
                if let Some(s) = style_value(*style, false) {
                    e["style"] = s;
                }
                out.push(e);
            }
            Inline::User { id, .. } => out.push(json!({"type": "user", "user_id": &*id.0})),
            Inline::Conversation { id, .. } => {
                out.push(json!({"type": "channel", "channel_id": &*id.0}));
            }
            Inline::Group { id, .. } => {
                out.push(json!({"type": "usergroup", "usergroup_id": &**id}));
            }
            Inline::Broadcast(b) => out.push(json!({
                "type": "broadcast",
                "range": match b {
                    Broadcast::Here => "here",
                    Broadcast::Channel => "channel",
                    Broadcast::Everyone => "everyone",
                },
            })),
            // A skin tone has no certain element form: leave it to the text.
            Inline::Emoji(e) if e.skin_tone.is_none() => {
                out.push(json!({"type": "emoji", "name": crate::emoji::slack_emoji_name(e)}));
            }
            Inline::Emoji(_) | Inline::Date { .. } => return None,
            Inline::LineBreak => out.push(json!({"type": "text", "text": "\n"})),
        }
    }
    Some(out)
}

/// A text run; a bare `http(s)://` address in it becomes a link element, which
/// is how the web client sends it.
fn push_text(out: &mut Vec<Value>, text: &str, style: Style) {
    let mut rest = text;
    let piece = |out: &mut Vec<Value>, s: &str, link: bool| {
        if s.is_empty() {
            return;
        }
        let mut e = if link {
            json!({"type": "link", "url": s})
        } else {
            json!({"type": "text", "text": s})
        };
        if let Some(st) = style_value(style, false) {
            e["style"] = st;
        }
        out.push(e);
    };
    while let Some(at) = next_url(rest) {
        let (start, end) = at;
        piece(out, &rest[..start], false);
        piece(out, &rest[start..end], true);
        rest = &rest[end..];
    }
    piece(out, rest, false);
}

/// Byte range of the first bare address in `s`.
fn next_url(s: &str) -> Option<(usize, usize)> {
    let start = ["https://", "http://"]
        .iter()
        .filter_map(|p| s.find(*p))
        .min()?;
    let len = s[start..]
        .find(char::is_whitespace)
        .unwrap_or(s.len() - start);
    let body = s[start..start + len]
        .trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"', ')', ']', '}']);
    let scheme = if s[start..].starts_with("https://") {
        8
    } else {
        7
    };
    (body.len() > scheme).then_some((start, start + body.len()))
}
