//! Legacy attachments and link unfurls into `Block::Card`.

use domain::{Block, Card, ImageRef, Inline, Style};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::blocks::{Ctx, blocks_from_value, flatten, renders};
use crate::mrkdwn;

pub fn parse_attachments(json: &RawValue) -> Vec<Block> {
    match serde_json::from_str::<Value>(json.get()) {
        Ok(v) => crate::tidy::blocks(attachments_from_value(&v, None, None)),
        Err(_) => Vec::new(),
    }
}

pub(crate) fn attachments_from_value(
    v: &Value,
    bot_id: Option<&str>,
    bot_team_id: Option<&str>,
) -> Vec<Block> {
    let mut out = Vec::new();
    for a in v.as_array().into_iter().flatten() {
        if a.is_object() {
            attachment(a, &mut out, bot_id, bot_team_id);
        }
    }
    out
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).filter(|t| !t.is_empty())
}

fn color(v: &Value) -> Option<u32> {
    let c = s(v, "color")?.trim_start_matches('#');
    match c {
        "good" => Some(0x2eb886),
        "warning" => Some(0xdaa038),
        "danger" => Some(0xa30200),
        _ if c.len() == 6 => u32::from_str_radix(c, 16).ok(),
        _ => None,
    }
}

/// Unformatted text: links, mentions and entities still decode.
fn plain(t: &str) -> Vec<Inline> {
    crate::entities::literal(t)
}

fn rich(t: &str, md: bool) -> Vec<Inline> {
    if md {
        flatten(&mrkdwn::parse(t).blocks)
    } else {
        plain(t)
    }
}

fn linked(label: &str, url: Option<&str>) -> Inline {
    let label = crate::entities::decode(label);
    match url {
        Some(u) => Inline::Link {
            url: u.into(),
            label: Some(label.as_str().into()),
            style: Style::default(),
        },
        None => Inline::Text {
            text: label.as_str().into(),
            style: Style::default(),
        },
    }
}

/// A title may carry its own `<url|label>` markup: the label loses the angle
/// brackets, and the first link is the target unless `title_link` gives one.
fn title_inline(t: &str, url: Option<&str>) -> Inline {
    if !t.contains('<') {
        return linked(t, url);
    }
    let mut label = String::new();
    let mut inner = None;
    for part in plain(t) {
        match part {
            Inline::Text { text, .. } => label.push_str(&text),
            Inline::Link { url, label: l, .. } => {
                label.push_str(l.as_deref().unwrap_or(&url));
                inner.get_or_insert(url);
            }
            // Anything else has no plain form here: keep the title as written.
            _ => return linked(t, url),
        }
    }
    let target = url.map(Into::into).or(inner);
    match target {
        Some(url) => Inline::Link {
            url,
            label: Some(label.as_str().into()),
            style: Style::default(),
        },
        None => Inline::Text {
            text: label.as_str().into(),
            style: Style::default(),
        },
    }
}

/// The text the platform puts in `fallback` when it has no preview.
fn is_placeholder(t: &str) -> bool {
    t.trim().eq_ignore_ascii_case("[no preview available]")
}

/// An attachment's controls belong to its own `bot_id` when it has one, else to
/// the message's app; with neither they stay inert.
fn attachment(a: &Value, out: &mut Vec<Block>, bot_id: Option<&str>, bot_team_id: Option<&str>) {
    let (bot_id, bot_team_id) = match s(a, "bot_id") {
        Some(own) if Some(own) != bot_id => (Some(own), None),
        _ => (bot_id, bot_team_id),
    };
    // Without `mrkdwn_in`, text, pretext and fields are parsed as mrkdwn.
    let md: Vec<&str> = a
        .get("mrkdwn_in")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_else(|| vec!["text", "pretext", "fields"]);
    let in_md = |k: &str| md.contains(&k);

    if let Some(p) = s(a, "pretext") {
        out.push(Block::Paragraph(rich(p, in_md("pretext"))));
    }
    let author = s(a, "author_name").map(|n| vec![linked(n, s(a, "author_link"))]);
    let title = s(a, "title").map(|t| title_inline(t, s(a, "title_link")));
    let mut body = Vec::new();
    // A forwarded message carries the original's rich text in `blocks`; it
    // shows inside the card, in place of the flattened `text`, and nowhere else.
    let shared = a.get("is_share").and_then(Value::as_bool) == Some(true);
    if shared && let Some(b) = a.get("blocks") {
        body = crate::tidy::blocks(crate::blocks::blocks_from_value(
            b,
            &crate::blocks::Ctx::inert(),
        ));
    }
    if !renders(&body)
        && let Some(t) = s(a, "text")
    {
        let text = if in_md("text") {
            mrkdwn::parse(t).blocks.to_vec()
        } else {
            vec![Block::Paragraph(plain(t))]
        };
        body.splice(0..0, text);
    }
    let fields: Vec<_> = a
        .get("fields")
        .and_then(Value::as_array)
        .map(|fs| {
            fs.iter()
                .filter_map(|f| {
                    let title = s(f, "title").unwrap_or("");
                    let value = s(f, "value")?;
                    Some((title.into(), rich(value, in_md("fields"))))
                })
                .collect()
        })
        .unwrap_or_default();
    let image = s(a, "image_url").map(|u| ImageRef::Web(u.into()));
    let thumb = s(a, "thumb_url").map(|u| ImageRef::Web(u.into()));
    let footer = s(a, "footer").map(|f| flatten(&mrkdwn::parse(f).blocks));
    // Block Kit blocks of the attachment; they replace its fallback text.
    let inner = a
        .get("blocks")
        .filter(|_| !shared)
        .map(|b| {
            let ctx = Ctx::attachment(a.get("id").and_then(Value::as_u64), bot_id, bot_team_id);
            blocks_from_value(b, &ctx)
        })
        .unwrap_or_default();
    if !renders(&inner)
        && author.is_none()
        && title.is_none()
        && body.is_empty()
        && fields.is_empty()
        && let Some(fb) = s(a, "fallback")
        && !is_placeholder(fb)
    {
        body.push(Block::Paragraph(plain(fb)));
    }
    // An unfurl with nothing to show (only the placeholder fallback) is hidden.
    if author.is_none()
        && title.is_none()
        && body.is_empty()
        && fields.is_empty()
        && image.is_none()
        && thumb.is_none()
        && footer.is_none()
    {
        out.extend(inner);
        return;
    }
    out.push(Block::Card(Card {
        color: color(a),
        author,
        title,
        body,
        fields,
        image,
        thumb,
        footer,
    }));
    out.extend(inner);
}
