//! Block Kit layout blocks into neutral blocks. Never panics.

use std::sync::Arc;

use domain::{
    Block, ContextItem, Control, ControlKind, ControlOption, ControlRef, ControlStyle, ImageRef,
    Inline, RemoteUrl, RichText, Style,
};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::{mrkdwn, rich_text};

pub fn parse_blocks(json: &RawValue) -> Vec<Block> {
    match serde_json::from_str::<Value>(json.get()) {
        Ok(v) => crate::tidy::blocks(blocks_from_value(&v, &Ctx::message(None, None))),
        Err(_) => Vec::new(),
    }
}

/// Where the blocks being parsed sit: what a pressed control sends back.
pub(crate) struct Ctx {
    /// JSON of the container; `None`: controls here are shown disabled.
    container: Option<String>,
}

impl Ctx {
    /// Blocks copied from elsewhere (a forwarded message): their controls
    /// belong to the original, so they are shown disabled.
    pub(crate) fn inert() -> Self {
        Ctx { container: None }
    }

    /// Top-level blocks of a message; `bot_id` is the app that sent it.
    pub(crate) fn message(bot_id: Option<&str>, bot_team_id: Option<&str>) -> Self {
        let mut c = serde_json::json!({ "type": "message" });
        if let Some(b) = bot_id {
            c["bot_id"] = b.into();
        }
        if let Some(t) = bot_team_id {
            c["bot_team_id"] = t.into();
        }
        Ctx {
            container: Some(c.to_string()),
        }
    }

    /// Blocks of the legacy attachment `id`; without the app that owns it
    /// (`bot_id`) a press has nobody to go to, so they are shown disabled.
    pub(crate) fn attachment(
        id: Option<u64>,
        bot_id: Option<&str>,
        bot_team_id: Option<&str>,
    ) -> Self {
        let container = id.zip(bot_id).map(|(id, b)| {
            let mut c = serde_json::json!({
                "type": "message_attachment",
                "attachment_id": id,
                "bot_id": b,
            });
            if let Some(t) = bot_team_id {
                c["bot_team_id"] = t.into();
            }
            c.to_string()
        });
        Ctx { container }
    }
}

pub(crate) fn blocks_from_value(v: &Value, ctx: &Ctx) -> Vec<Block> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for b in arr {
        block(b, &mut out, ctx);
    }
    out
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// Text of a `{type, text}` composition object (or a bare string).
fn text_of(v: Option<&Value>) -> Option<&str> {
    match v? {
        Value::String(s) => Some(s),
        o => o.get("text").and_then(Value::as_str),
    }
}

fn plain_inline(s: &str) -> Vec<Inline> {
    vec![Inline::Text {
        text: s.into(),
        style: Style::default(),
    }]
}

/// Inlines of a text object: mrkdwn is parsed, plain_text kept literal.
pub(crate) fn text_object_inlines(v: Option<&Value>) -> Vec<Inline> {
    let Some(t) = text_of(v) else {
        return Vec::new();
    };
    let is_md = v
        .and_then(|o| o.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|t| t == "mrkdwn");
    if is_md {
        flatten(&mrkdwn::parse(t).blocks)
    } else {
        plain_inline(t)
    }
}

/// Collapse blocks into one inline run, paragraphs separated by line breaks.
pub(crate) fn flatten(blocks: &[Block]) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for b in blocks {
        let part = match b {
            Block::Paragraph(i) | Block::Heading(i) => i.clone(),
            Block::Code { text, .. } => vec![Inline::Code(text.clone())],
            Block::List { items, .. } => items
                .iter()
                .flat_map(|i| i.iter().cloned().chain([Inline::LineBreak]))
                .collect(),
            Block::Quote(bs) => flatten(bs),
            _ => continue,
        };
        if !out.is_empty() {
            out.push(Inline::LineBreak);
        }
        out.extend(part);
    }
    out
}

pub(crate) fn image_ref(v: &Value) -> Option<ImageRef> {
    if let Some(u) = str_of(v, "image_url") {
        return Some(ImageRef::Web(u.into()));
    }
    let f = v.get("slack_file")?;
    let u = str_of(f, "url").or_else(|| str_of(f, "id"))?;
    Some(ImageRef::Provider(RemoteUrl(u.into())))
}

fn fallback_text(v: &Value) -> Arc<str> {
    let t = text_of(v.get("text"))
        .or_else(|| text_of(v.get("title")))
        .or_else(|| str_of(v, "alt_text"))
        .or_else(|| str_of(v, "fallback"))
        .unwrap_or("");
    t.into()
}

fn control_kind(ty: &str) -> ControlKind {
    match ty {
        "button" => ControlKind::Button,
        "datepicker" => ControlKind::DatePicker,
        "overflow" => ControlKind::Overflow,
        t if t.ends_with("_select") => ControlKind::Select,
        t if t.contains("_select_") => ControlKind::Select,
        _ => ControlKind::Other,
    }
}

/// Text of an option label: plain text, or the flattened text of a rich_text block.
fn option_label(t: Option<&Value>) -> String {
    match t {
        Some(o) if str_of(o, "type") == Some("rich_text") => RichText {
            blocks: rich_text::parse(o).into(),
        }
        .plain_text(),
        t => text_of(t).unwrap_or("").to_string(),
    }
}

/// The `options` of a select or overflow element (rich_text labels flattened).
pub fn element_options(v: &Value) -> Vec<ControlOption> {
    v.get("options")
        .and_then(Value::as_array)
        .map(|os| {
            os.iter()
                .filter_map(|o| {
                    Some(ControlOption {
                        label: option_label(o.get("text")).into(),
                        value: str_of(o, "value")?.into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `block` is the id of the block the element sits in; `None` shows it disabled.
fn control(v: &Value, label_fallback: Option<&str>, ctx: &Ctx, block: Option<&str>) -> Control {
    let ty = str_of(v, "type").unwrap_or("");
    let label = text_of(v.get("text"))
        .or_else(|| text_of(v.get("placeholder")))
        .or(label_fallback)
        .unwrap_or("");
    let kind = control_kind(ty);
    let mut c = Control::inert(label, kind);
    c.style = match str_of(v, "style") {
        Some("primary") => ControlStyle::Primary,
        Some("danger") => ControlStyle::Danger,
        _ => ControlStyle::Default,
    };
    if matches!(kind, ControlKind::Select | ControlKind::Overflow) {
        c.options = element_options(v);
    }
    c.initial = v
        .pointer("/initial_option/value")
        .and_then(Value::as_str)
        .or_else(|| str_of(v, "initial_date"))
        .map(Into::into);
    // Selects whose choices are not in the message (users, channels, external)
    // and multi-selects stay disabled.
    let actionable = match kind {
        ControlKind::Button | ControlKind::DatePicker => true,
        ControlKind::Overflow => !c.options.is_empty(),
        ControlKind::Select => !ty.starts_with("multi_") && !c.options.is_empty(),
        ControlKind::Other => false,
    };
    if let (true, Some(container), Some(block), Some(action)) = (
        actionable,
        ctx.container.as_deref(),
        block.filter(|b| !b.is_empty()),
        str_of(v, "action_id").filter(|a| !a.is_empty()),
    ) {
        c.action = Some(Arc::new(ControlRef {
            action_id: action.into(),
            block_id: block.into(),
            payload: v.to_string().into(),
            container: container.into(),
        }));
    }
    c
}

fn block(b: &Value, out: &mut Vec<Block>, ctx: &Ctx) {
    let Some(ty) = str_of(b, "type") else {
        out.push(Block::Unsupported {
            fallback: fallback_text(b),
        });
        return;
    };
    match ty {
        "section" => out.push(section(b, ctx)),
        "header" => out.push(Block::Heading(text_object_inlines(b.get("text")))),
        "divider" => out.push(Block::Divider),
        "call" => out.push(Block::Call(crate::calls::call_block_card(b))),
        "image" => out.push(image(b)),
        "context" => out.push(Block::Context(
            b.get("elements")
                .and_then(Value::as_array)
                .map(|els| els.iter().filter_map(context_item).collect())
                .unwrap_or_default(),
        )),
        "actions" => out.push(Block::Actions(
            b.get("elements")
                .and_then(Value::as_array)
                .map(|els| {
                    let id = str_of(b, "block_id");
                    els.iter().map(|e| control(e, None, ctx, id)).collect()
                })
                .unwrap_or_default(),
        )),
        "input" => {
            let label = text_of(b.get("label"));
            let c = match b.get("element") {
                Some(e) => control(e, label, ctx, None),
                None => Control::inert(label.unwrap_or(""), ControlKind::Other),
            };
            let label = label
                .map(Arc::<str>::from)
                .unwrap_or_else(|| c.label.clone());
            out.push(Block::Actions(vec![Control { label, ..c }]));
        }
        "rich_text" => out.extend(rich_text::parse(b)),
        "table" => out.push(table(b)),
        _ => out.push(Block::Unsupported {
            fallback: fallback_text(b),
        }),
    }
}

fn section(b: &Value, ctx: &Ctx) -> Block {
    let text = match text_of(b.get("text")) {
        Some(_) => {
            let inl = text_object_inlines(b.get("text"));
            // Keep mrkdwn paragraph structure.
            let is_md = b.pointer("/text/type").and_then(Value::as_str) == Some("mrkdwn");
            if is_md {
                mrkdwn::parse(text_of(b.get("text")).unwrap_or(""))
                    .blocks
                    .to_vec()
            } else {
                vec![Block::Paragraph(inl)]
            }
        }
        None => Vec::new(),
    };
    let fields = b
        .get("fields")
        .and_then(Value::as_array)
        .map(|fs| fs.iter().map(|f| text_object_inlines(Some(f))).collect())
        .unwrap_or_default();
    let accessory = b.get("accessory").map(|a| {
        Box::new(match str_of(a, "type") {
            Some("image") => image(a),
            Some(_) => Block::Actions(vec![control(a, None, ctx, str_of(b, "block_id"))]),
            None => Block::Unsupported {
                fallback: fallback_text(a),
            },
        })
    });
    Block::Section {
        text,
        fields,
        accessory,
    }
}

fn image(b: &Value) -> Block {
    match image_ref(b) {
        Some(source) => Block::Image {
            source,
            alt: str_of(b, "alt_text").unwrap_or("").into(),
            title: text_of(b.get("title")).map(Into::into),
        },
        None => Block::Unsupported {
            fallback: fallback_text(b),
        },
    }
}

fn context_item(e: &Value) -> Option<ContextItem> {
    match str_of(e, "type")? {
        "image" => Some(ContextItem::Image {
            source: image_ref(e)?,
            alt: str_of(e, "alt_text").unwrap_or("").into(),
        }),
        "mrkdwn" | "plain_text" => Some(ContextItem::Text(text_object_inlines(Some(e)))),
        _ => None,
    }
}

fn table(b: &Value) -> Block {
    let rows = b
        .get("rows")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .map(|r| {
                    r.as_array()
                        .map(|cells| cells.iter().map(cell).collect())
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    Block::Table {
        header: b.get("header").and_then(Value::as_bool).unwrap_or(false),
        rows,
    }
}

fn cell(c: &Value) -> Vec<Inline> {
    match str_of(c, "type") {
        Some("rich_text") => flatten(&rich_text::parse(c)),
        _ => text_of(Some(c)).map(plain_inline).unwrap_or_default(),
    }
}
