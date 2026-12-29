//! The `rich_text` block and its elements.

use domain::{
    Block, Broadcast, CodeLink, ConversationId, EmojiRef, Inline, ListStyle, Style, UserId,
};
use serde_json::Value;

use crate::emoji_ref;

pub(crate) fn parse(b: &Value) -> Vec<Block> {
    let Some(els) = b.get("elements").and_then(Value::as_array) else {
        return Vec::new();
    };
    els.iter().filter_map(element).collect()
}

fn element(e: &Value) -> Option<Block> {
    let inlines = || inline_run(e.get("elements"));
    match e.get("type")?.as_str()? {
        "rich_text_section" => Some(Block::Paragraph(inlines())),
        "rich_text_quote" => Some(Block::Quote(vec![Block::Paragraph(inlines())])),
        "rich_text_preformatted" => {
            let (text, links) = raw_text(e.get("elements"));
            Some(Block::Code {
                lang: s(e, "language")
                    .filter(|l| !l.is_empty())
                    .map(|l| domain::code_fence::language_id(l).unwrap_or(l).into()),
                text: text.into(),
                links: links.into(),
            })
        }
        "rich_text_list" => {
            let style = match e.get("style").and_then(Value::as_str) {
                Some("ordered") => ListStyle::Ordered {
                    start: u32::try_from(e.get("offset").and_then(Value::as_u64).unwrap_or(0))
                        .unwrap_or(u32::MAX)
                        .saturating_add(1),
                },
                _ => ListStyle::Bullet,
            };
            let indent = e
                .get("indent")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(255) as u8;
            let items = e
                .get("elements")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|i| inline_run(i.get("elements")))
                        .collect()
                })
                .unwrap_or_default();
            Some(Block::List {
                style,
                indent,
                items,
            })
        }
        // Never dropped: the reader must see that something is missing.
        _ => Some(Block::Unsupported {
            fallback: raw_text(e.get("elements")).0.into(),
        }),
    }
}

/// Plain text of a preformatted block: text and links as written, other
/// elements as the raw token a person would have typed; and where each link
/// is in it.
fn raw_text(els: Option<&Value>) -> (String, Vec<CodeLink>) {
    let mut out = String::new();
    let mut links = Vec::new();
    for e in els.and_then(Value::as_array).into_iter().flatten() {
        let ty = s(e, "type").unwrap_or("");
        let part = match ty {
            "link" => {
                let url = s(e, "url");
                let shown = s(e, "text").filter(|t| !t.is_empty()).or(url);
                if let (Some(shown), Some(url)) = (shown, url) {
                    links.push(CodeLink {
                        range: out.len()..out.len() + shown.len(),
                        url: url.into(),
                    });
                }
                shown
            }
            "user" | "usergroup" | "channel" => {
                let (mark, key) = match ty {
                    "user" => ('@', "user_id"),
                    "usergroup" => ('@', "usergroup_id"),
                    _ => ('#', "channel_id"),
                };
                if let Some(id) = s(e, key) {
                    out.push(mark);
                    out.push_str(id);
                }
                None
            }
            "broadcast" => {
                if let Some(r) = s(e, "range") {
                    out.push('@');
                    out.push_str(r);
                }
                None
            }
            "emoji" => {
                if let Some(n) = s(e, "name") {
                    out.push(':');
                    out.push_str(n.trim_matches(':'));
                    out.push(':');
                }
                None
            }
            "date" => s(e, "fallback"),
            _ => s(e, "text"),
        };
        out.extend(part);
    }
    (out, links)
}

fn inline_run(els: Option<&Value>) -> Vec<Inline> {
    els.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(inline).collect())
        .unwrap_or_default()
}

fn style_of(e: &Value) -> (Style, bool) {
    let s = e.get("style");
    let flag = |k: &str| {
        s.and_then(|s| s.get(k))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    (
        Style {
            bold: flag("bold"),
            italic: flag("italic"),
            strike: flag("strike"),
            underline: flag("underline"),
        },
        flag("code"),
    )
}

fn s<'a>(e: &'a Value, k: &str) -> Option<&'a str> {
    e.get(k).and_then(Value::as_str)
}

fn inline(e: &Value) -> Option<Inline> {
    match s(e, "type")? {
        "text" => {
            let text = s(e, "text")?;
            let (style, code) = style_of(e);
            Some(if code {
                Inline::Code(text.into())
            } else {
                Inline::Text {
                    text: text.into(),
                    style,
                }
            })
        }
        "link" => {
            let (style, _) = style_of(e);
            Some(Inline::Link {
                url: s(e, "url")?.into(),
                label: s(e, "text").filter(|t| !t.is_empty()).map(Into::into),
                style,
            })
        }
        "user" => Some(Inline::User {
            id: UserId(s(e, "user_id")?.into()),
            label: None,
        }),
        "channel" => Some(Inline::Conversation {
            id: ConversationId(s(e, "channel_id")?.into()),
            label: None,
        }),
        "usergroup" => Some(Inline::Group {
            id: s(e, "usergroup_id")?.into(),
            label: None,
        }),
        "broadcast" => Some(Inline::Broadcast(match s(e, "range")? {
            "here" => Broadcast::Here,
            "channel" => Broadcast::Channel,
            "everyone" => Broadcast::Everyone,
            _ => return None,
        })),
        "emoji" => Some(Inline::Emoji(emoji(e)?)),
        "date" => Some(Inline::Date {
            unix: e.get("timestamp").and_then(Value::as_i64)?,
            fallback: s(e, "fallback").unwrap_or("").into(),
        }),
        "color" => Some(Inline::Text {
            text: s(e, "value")?.into(),
            style: Style::default(),
        }),
        _ => None,
    }
}

fn emoji(e: &Value) -> Option<EmojiRef> {
    let mut r = emoji_ref(s(e, "name")?);
    if let Some(hex) = s(e, "unicode") {
        let chars: Option<String> = hex
            .split('-')
            .map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32))
            .collect();
        if let Some(c) = chars.filter(|c| !c.is_empty()) {
            r.unicode = Some(c.into());
        }
    }
    Some(r)
}
