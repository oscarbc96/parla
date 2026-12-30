//! Block Kit layout blocks into neutral blocks. Never panics.

use std::sync::Arc;

use domain::{
    Block, CellControl, Chart, ChartKind, ChartSeries, Column, ColumnAlign, Columns, ContextItem,
    Control, ControlConfirm, ControlKind, ControlOption, ControlRef, ControlStyle, GridLines,
    ImageRef, Inline, Picture, RemoteUrl, RichText, Style, Tile,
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

/// Whether the blocks show anything of the message, not only that something
/// is missing: they then replace its plain text.
pub(crate) fn renders(blocks: &[Block]) -> bool {
    blocks.iter().any(|b| match b {
        Block::Unsupported { .. } => false,
        Block::Columns(c) => c.rows.iter().flatten().any(|c| renders(&c.blocks)),
        Block::Tiles(tiles) => tiles.iter().any(|t| {
            t.picture.is_some() || !t.title.is_empty() || !t.subtitle.is_empty() || renders(&t.body)
        }),
        Block::Table { rows, .. } => rows.iter().flatten().any(|c| !c.is_empty()),
        _ => true,
    })
}

/// `made`, or that a block with nothing to show is missing.
fn or_unsupported(made: Block, b: &Value) -> Block {
    if renders(std::slice::from_ref(&made)) {
        made
    } else {
        Block::Unsupported {
            fallback: fallback_text(b),
        }
    }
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

/// Whether a text object asks for its emoji codes as written.
pub fn emoji_off(v: &Value) -> bool {
    v.get("emoji").and_then(Value::as_bool) == Some(false)
}

/// `text` with standard emoji as glyphs; custom ones keep their `:name:` and
/// are noted in `custom`, to be drawn as images. An unknown code with a skin
/// tone stays as written.
fn with_glyphs(text: &str, custom: &mut Vec<Arc<str>>) -> String {
    let mut inlines = crate::emoji_inlines(text);
    for i in &mut inlines {
        let Inline::Emoji(e) = i else { continue };
        if e.unicode.is_some() {
            continue;
        }
        if let Some(tone) = e.skin_tone {
            // Custom emoji have no tones, and plain text would drop it.
            *i = Inline::Text {
                text: format!(":{}::skin-tone-{}:", e.shortcode, tone + 1).into(),
                style: Style::default(),
            };
        } else if !custom.contains(&e.shortcode) {
            custom.push(e.shortcode.clone());
        }
    }
    RichText {
        blocks: vec![Block::Paragraph(inlines)].into(),
    }
    .plain_text()
}

/// The text of a plain text object as a label shows it (see [`with_glyphs`]),
/// as written when the object turned emoji off and then, if it holds a code,
/// noted in `literal`. `None` without any text.
pub fn label_text(
    v: Option<&Value>,
    custom: &mut Vec<Arc<str>>,
    literal: &mut Vec<Arc<str>>,
) -> Option<Arc<str>> {
    let text = text_of(v).filter(|t| !t.is_empty())?;
    if v.is_some_and(emoji_off) {
        let text: Arc<str> = text.into();
        if text.contains(':') && !literal.contains(&text) {
            literal.push(text.clone());
        }
        return Some(text);
    }
    Some(with_glyphs(text, custom).into())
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
            Block::Unsupported { fallback } if !fallback.is_empty() => plain_inline(fallback),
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

/// Text of an option label: a text object, or the flattened text of a
/// rich_text block.
fn option_label(
    t: Option<&Value>,
    custom: &mut Vec<Arc<str>>,
    literal: &mut Vec<Arc<str>>,
) -> Arc<str> {
    match t {
        Some(o) if str_of(o, "type") == Some("rich_text") => {
            let rich = RichText {
                blocks: rich_text::parse(o).into(),
            };
            with_glyphs(&rich.plain_text(), custom).into()
        }
        t => label_text(t, custom, literal).unwrap_or_else(|| "".into()),
    }
}

/// The `options` of a select or overflow element (rich_text labels flattened),
/// emoji as in [`label_text`].
pub fn element_options(
    v: &Value,
    custom: &mut Vec<Arc<str>>,
    literal: &mut Vec<Arc<str>>,
) -> Vec<ControlOption> {
    v.get("options")
        .and_then(Value::as_array)
        .map(|os| {
            os.iter()
                .filter_map(|o| {
                    let value = str_of(o, "value")?.into();
                    Some(ControlOption {
                        label: option_label(o.get("text"), custom, literal),
                        value,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The question of an element's `confirm` object; its text may be mrkdwn.
fn confirm_of(element: &Value) -> Option<Arc<ControlConfirm>> {
    let q = element.get("confirm").filter(|q| q.is_object())?;
    let text = |k: &str| {
        let inlines = text_object_inlines(q.get(k));
        let plain = RichText {
            blocks: Arc::from(vec![Block::Paragraph(inlines)]),
        }
        .plain_text();
        (!plain.is_empty()).then(|| Arc::<str>::from(plain))
    };
    Some(Arc::new(ControlConfirm {
        title: text("title").unwrap_or_else(|| "".into()),
        text: text("text").unwrap_or_else(|| "".into()),
        ok: text("confirm"),
        dismiss: text("deny"),
        danger: str_of(q, "style") == Some("danger"),
    }))
}

/// `block` is the id of the block the element sits in; `None` shows it disabled.
fn control(v: &Value, label_fallback: Option<&Value>, ctx: &Ctx, block: Option<&str>) -> Control {
    let ty = str_of(v, "type").unwrap_or("");
    let (mut custom, mut literal) = (Vec::new(), Vec::new());
    let label = [v.get("text"), v.get("placeholder"), label_fallback]
        .into_iter()
        .find_map(|t| label_text(t, &mut custom, &mut literal))
        .unwrap_or_else(|| "".into());
    let kind = control_kind(ty);
    let mut c = Control::inert(label, kind);
    c.style = match str_of(v, "style") {
        Some("primary") => ControlStyle::Primary,
        Some("danger") => ControlStyle::Danger,
        _ => ControlStyle::Default,
    };
    if matches!(kind, ControlKind::Select | ControlKind::Overflow) {
        c.options = element_options(v, &mut custom, &mut literal);
    }
    c.custom_emoji = custom;
    c.literal_texts = literal;
    c.confirm = confirm_of(v);
    // A link button: it opens its address and is still pressed.
    c.url = (kind == ControlKind::Button)
        .then(|| str_of(v, "url").filter(|u| !u.is_empty()).map(Into::into))
        .flatten();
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
            let label = b.get("label");
            let mut c = match b.get("element") {
                Some(e) => control(e, label, ctx, None),
                None => Control::inert("", ControlKind::Other),
            };
            if let Some(l) = label_text(label, &mut c.custom_emoji, &mut c.literal_texts) {
                c.label = l;
            }
            out.push(Block::Actions(vec![c]));
        }
        "rich_text" => out.extend(rich_text::parse(b)),
        "table" => out.push(table(b, ctx)),
        "layout" => layout(b, out, ctx),
        "card" => out.push(or_unsupported(Block::Tiles(vec![tile(b, ctx)]), b)),
        "carousel" => {
            let tiles = array(b, "elements").map(|c| tile(c, ctx)).collect();
            out.push(or_unsupported(Block::Tiles(tiles), b));
        }
        "data_table" => data_table(b, out, ctx),
        "data_visualization" => out.push(match chart(b) {
            Some(c) => Block::Chart(Arc::new(c)),
            None => Block::Unsupported {
                fallback: fallback_text(b),
            },
        }),
        _ => out.push(Block::Unsupported {
            fallback: fallback_text(b),
        }),
    }
}

fn array<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// Rows of blocks side by side; when none of them shows, the fallback blocks.
fn layout(b: &Value, out: &mut Vec<Block>, ctx: &Ctx) {
    let rows: Vec<Vec<Column>> = array(b, "rows")
        .map(|r| array(r, "items").map(|i| column(i, ctx)).collect())
        .filter(|r: &Vec<Column>| !r.is_empty())
        .collect();
    if !rows.iter().flatten().any(|c| renders(&c.blocks)) {
        let fallback = b.get("fallback").map(|f| blocks_from_value(f, ctx));
        if let Some(f) = fallback.filter(|f| renders(f)) {
            out.extend(f);
            return;
        }
    }
    if rows.is_empty() {
        out.push(Block::Unsupported {
            fallback: text_of(b.get("label")).unwrap_or("").into(),
        });
        return;
    }
    let visible = b.get("is_label_visible").and_then(Value::as_bool) == Some(true);
    out.push(Block::Columns(Columns {
        label: text_of(b.get("label"))
            .filter(|l| visible && !l.is_empty())
            .map(Into::into),
        lines: match str_of(b, "grid_lines") {
            Some("rows") => GridLines::Rows,
            Some("outer") => GridLines::Outer,
            _ => GridLines::None,
        },
        rows,
    }));
}

fn column(item: &Value, ctx: &Ctx) -> Column {
    let mut blocks = Vec::new();
    block(item.get("block").unwrap_or(&Value::Null), &mut blocks, ctx);
    Column {
        share: match str_of(item, "width") {
            Some("narrow") => 1,
            Some("wide") => 3,
            _ => 2,
        },
        align: match str_of(item, "horizontal_alignment") {
            Some("center") => ColumnAlign::Center,
            Some("end") => ColumnAlign::End,
            _ => ColumnAlign::Start,
        },
        blocks,
    }
}

/// A card, alone or in a carousel.
fn tile(c: &Value, ctx: &Ctx) -> Tile {
    let picture = |key: &str| {
        let i = c.get(key)?;
        Some(Picture {
            source: image_ref(i)?,
            alt: str_of(i, "alt_text").unwrap_or("").into(),
        })
    };
    let mut subtitle = text_object_inlines(c.get("subtitle"));
    let mut body = Vec::new();
    // An icon stands before the subtitle, on its line.
    if let Some(i) = picture("icon") {
        let mut line = vec![ContextItem::Image {
            source: i.source,
            alt: i.alt,
        }];
        if !subtitle.is_empty() {
            line.push(ContextItem::Text(std::mem::take(&mut subtitle)));
        }
        body.push(Block::Context(line));
    }
    let text = text_object_inlines(c.get("body"));
    if !text.is_empty() {
        body.push(Block::Paragraph(text));
    }
    let subtext = text_object_inlines(c.get("subtext"));
    if !subtext.is_empty() {
        body.push(Block::Context(vec![ContextItem::Text(subtext)]));
    }
    let id = str_of(c, "block_id");
    let actions: Vec<Control> = array(c, "actions")
        .map(|e| control(e, None, ctx, id))
        .collect();
    if !actions.is_empty() {
        body.push(Block::Actions(actions));
    }
    Tile {
        picture: picture("hero_image"),
        title: text_object_inlines(c.get("title")),
        subtitle,
        body,
    }
}

/// A caption and a table whose first row is always the header.
fn data_table(b: &Value, out: &mut Vec<Block>, ctx: &Ctx) {
    let caption = text_of(b.get("caption")).unwrap_or("");
    let (rows, controls) = match table(b, ctx) {
        Block::Table { rows, controls, .. } if rows.iter().flatten().any(|c| !c.is_empty()) => {
            (rows, controls)
        }
        _ => {
            out.push(Block::Unsupported {
                fallback: caption.into(),
            });
            return;
        }
    };
    if !caption.is_empty() {
        out.push(Block::Paragraph(vec![Inline::Text {
            text: caption.into(),
            style: Style {
                bold: true,
                ..Default::default()
            },
        }]));
    }
    out.push(Block::Table {
        header: true,
        rows,
        controls,
    });
}

/// `None` when there is nothing Parla can draw: an unknown chart type or no
/// data.
fn chart(b: &Value) -> Option<Chart> {
    let c = b.get("chart")?;
    let kind = match str_of(c, "type")? {
        "line" => ChartKind::Line,
        "area" => ChartKind::Area,
        "bar" => ChartKind::Bar,
        "pie" => ChartKind::Pie,
        _ => return None,
    };
    let title: Arc<str> = text_of(b.get("title")).unwrap_or("").into();
    let axis = c.get("axis_config");
    let mut categories: Vec<Arc<str>> = axis
        .map(|a| {
            array(a, "categories")
                .filter_map(|c| c.as_str())
                .map(Into::into)
        })
        .into_iter()
        .flatten()
        .collect();
    let series: Vec<(Arc<str>, &Value)> = match kind {
        ChartKind::Pie => vec![(title.clone(), c.get("segments")?)],
        _ => array(c, "series")
            .filter_map(|s| Some((str_of(s, "name").unwrap_or("").into(), s.get("data")?)))
            .collect(),
    };
    let mut out: Vec<ChartSeries> = Vec::with_capacity(series.len());
    for (name, points) in series {
        let mut values = vec![None; categories.len()];
        let mut taken = vec![false; categories.len()];
        for p in points.as_array().into_iter().flatten() {
            let label = str_of(p, "label").unwrap_or("");
            let value = p.get("value").and_then(Value::as_f64);
            // Slices, and categories, may share a label.
            let at = match kind {
                ChartKind::Pie => None,
                _ => (0..categories.len()).find(|&i| !taken[i] && &*categories[i] == label),
            };
            match at {
                Some(i) => {
                    values[i] = value;
                    taken[i] = true;
                }
                None => {
                    categories.push(label.into());
                    values.push(value);
                    taken.push(true);
                }
            }
        }
        out.push(ChartSeries { name, values });
    }
    // A later series can add categories.
    for s in &mut out {
        s.values.resize(categories.len(), None);
    }
    if !out.iter().any(|s| s.values.iter().any(Option::is_some)) {
        return None;
    }
    let label = |key: &str| str_of(axis?, key).filter(|l| !l.is_empty()).map(Into::into);
    Some(Chart {
        title,
        kind,
        x_label: label("x_label"),
        y_label: label("y_label"),
        categories,
        series: out,
    })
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

fn table(b: &Value, ctx: &Ctx) -> Block {
    let mut controls = Vec::new();
    let block_id = str_of(b, "block_id");
    let rows = b
        .get("rows")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .enumerate()
                .map(|(row, r)| {
                    let Some(cells) = r.as_array() else {
                        return Vec::new();
                    };
                    for (column, c) in cells.iter().enumerate() {
                        if let Some(control) = cell_button(c, ctx, block_id) {
                            controls.push(CellControl {
                                row,
                                cell: column,
                                control,
                            });
                        }
                    }
                    cells.iter().map(cell).collect()
                })
                .collect()
        })
        .unwrap_or_default();
    Block::Table {
        header: b.get("header").and_then(Value::as_bool).unwrap_or(false),
        rows,
        controls,
    }
}

/// The button of an `action_cell`, pressed as one in the table's own block.
fn cell_button(c: &Value, ctx: &Ctx, block: Option<&str>) -> Option<Control> {
    let element = c.get("element")?;
    (str_of(c, "type") == Some("action_cell") && str_of(element, "type") == Some("button"))
        .then(|| control(element, c.get("fallback"), ctx, block))
}

fn cell(c: &Value) -> Vec<Inline> {
    match str_of(c, "type") {
        Some("rich_text") => flatten(&rich_text::parse(c)),
        Some("raw_number") if text_of(Some(c)).is_none() => c
            .get("value")
            .filter(|v| v.is_number())
            .map(|v| plain_inline(&v.to_string()))
            .unwrap_or_default(),
        // The text of a control in a cell: its link, or its label. A button
        // is drawn in its place ([`cell_button`]) where the host can.
        Some("action_cell") => {
            let e = c.get("element");
            let text = e
                .and_then(|e| e.get("text"))
                .filter(|t| text_of(Some(t)).is_some())
                .or_else(|| c.get("fallback"));
            let label = text_of(text).unwrap_or("");
            let off = text.is_some_and(emoji_off);
            match e.and_then(|e| str_of(e, "url")) {
                Some(url) => vec![Inline::Link {
                    url: url.into(),
                    label: label_text(text, &mut Vec::new(), &mut Vec::new())
                        .filter(|l| !l.is_empty()),
                    style: Style::default(),
                }],
                None if off => plain_inline(label),
                None => crate::emoji_inlines(label),
            }
        }
        _ => text_of(Some(c)).map(plain_inline).unwrap_or_default(),
    }
}
