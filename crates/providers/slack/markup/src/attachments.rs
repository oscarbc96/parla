//! Legacy attachments and link unfurls into `Block::Card`.

use domain::{
    Block, Card, Control, ControlConfirm, ControlKind, ControlRef, ControlStyle, ImageRef, Inline,
    Style,
};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::blocks::{Ctx, blocks_from_value, element_options, flatten, label_text, renders};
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

/// Who the old-style `actions` of an attachment belong to.
struct Sender<'a> {
    bot_id: Option<&'a str>,
    bot_team_id: Option<&'a str>,
}

/// The buttons and menus of an attachment from before Block Kit
/// (`attachments[].actions`), in order. A press needs the sender's bot, the
/// attachment's id and the action's name; without them they are drawn disabled.
fn legacy_actions(a: &Value, from: &Sender) -> Option<Block> {
    let id = a.get("id").and_then(Value::as_i64);
    // A forwarded copy is not the app's own message.
    let shared = a.get("is_share").and_then(Value::as_bool) == Some(true);
    let target = id.zip(from.bot_id).filter(|_| !shared);
    let controls: Vec<Control> = a
        .get("actions")?
        .as_array()?
        .iter()
        .filter_map(|v| legacy_control(a, v, target, from.bot_team_id))
        .collect();
    (!controls.is_empty()).then_some(Block::Actions(controls))
}

fn legacy_control(
    a: &Value,
    v: &Value,
    target: Option<(i64, &str)>,
    bot_team_id: Option<&str>,
) -> Option<Control> {
    let kind = match s(v, "type")? {
        "button" => ControlKind::Button,
        "select" => ControlKind::Select,
        _ => return None,
    };
    let (mut custom, mut literal) = (Vec::new(), Vec::new());
    // Legacy texts are entity escaped, as the rest of an attachment is.
    let text = s(v, "text").map(|t| Value::String(crate::entities::decode(t)));
    let label = label_text(text.as_ref(), &mut custom, &mut literal)?;
    let mut c = Control::inert(label, kind);
    c.style = match s(v, "style") {
        Some("primary") => ControlStyle::Primary,
        Some("danger") => ControlStyle::Danger,
        _ => ControlStyle::Default,
    };
    c.url = (kind == ControlKind::Button)
        .then(|| s(v, "url").map(Into::into))
        .flatten();
    // Menus of people, channels or an app's own search (`data_source`) have no
    // choices here: they stay disabled.
    let listed = matches!(s(v, "data_source"), None | Some("static" | "default"));
    if kind == ControlKind::Select && listed {
        let groups = v.get("option_groups").and_then(Value::as_array);
        match groups {
            Some(groups) => {
                for g in groups {
                    let options = element_options(g, &mut custom, &mut literal);
                    if options.is_empty() {
                        continue;
                    }
                    let heading = s(g, "text").map(|t| Value::String(crate::entities::decode(t)));
                    if let Some(heading) = label_text(heading.as_ref(), &mut custom, &mut literal) {
                        c.headings.push((c.options.len(), heading));
                    }
                    c.options.extend(options);
                }
            }
            None => c.options = element_options(v, &mut custom, &mut literal),
        }
        for o in &mut c.options {
            o.label = crate::entities::decode(&o.label).into();
        }
        c.initial = v
            .pointer("/selected_options/0/value")
            .and_then(Value::as_str)
            .map(Into::into);
    }
    c.confirm = v.get("confirm").filter(|q| q.is_object()).map(|q| {
        let text = |k: &str| s(q, k).map(crate::entities::decode);
        std::sync::Arc::new(ControlConfirm {
            title: text("title").unwrap_or_default().into(),
            text: text("text").unwrap_or_default().into(),
            ok: text("ok_text").map(Into::into),
            dismiss: text("dismiss_text").map(Into::into),
            danger: false,
        })
    });
    c.custom_emoji = custom;
    c.literal_texts = literal;
    let usable = match kind {
        ControlKind::Select => !c.options.is_empty(),
        _ => c.url.is_none(),
    };
    if let (true, Some((attachment_id, bot_id)), Some(name)) = (usable, target, s(v, "name")) {
        let mut container = serde_json::json!({
            "type": "legacy_attachment",
            "attachment_id": attachment_id,
            "bot_id": bot_id,
        });
        if let Some(team) = bot_team_id {
            container["bot_team_id"] = team.into();
        }
        if let Some(callback) = s(a, "callback_id") {
            container["callback_id"] = callback.into();
        }
        c.action = Some(std::sync::Arc::new(ControlRef {
            action_id: name.into(),
            block_id: attachment_id.to_string().into(),
            payload: v.to_string().into(),
            container: container.to_string().into(),
        }));
    }
    Some(c)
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
    let actions = legacy_actions(
        a,
        &Sender {
            bot_id,
            bot_team_id,
        },
    );
    // `fallback` is for clients that cannot show the blocks or buttons.
    if !renders(&inner)
        && actions.is_none()
        && author.is_none()
        && title.is_none()
        && body.is_empty()
        && fields.is_empty()
        && let Some(fb) = s(a, "fallback")
        && !is_placeholder(fb)
    {
        body.push(Block::Paragraph(plain(fb)));
    }
    let mut after = inner;
    after.extend(actions);
    // An unfurl with nothing to show (only the placeholder fallback) is hidden.
    if author.is_none()
        && title.is_none()
        && body.is_empty()
        && fields.is_empty()
        && image.is_none()
        && thumb.is_none()
        && footer.is_none()
    {
        out.extend(after);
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
    out.extend(after);
}
