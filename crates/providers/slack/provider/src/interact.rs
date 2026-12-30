//! Interactive content from apps: pressed controls, dialogs (views) and
//! shortcuts, mapped to and from the neutral `domain` types
//! (docs/providers/slack/web-client/interactivity.md).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use domain::{
    AppShortcut, Block, ContextItem, ControlInput, ControlOption, ControlRef, Form, FormField,
    FormFieldKind, FormFieldValue, FormId, FormOutcome, FormValue, Inline, Message, MessageId,
    PickKind, ProviderError, RichText, ShortcutScope, TextFormat,
};
use serde_json::{Value, json, value::RawValue};
use slack_api::{AppActionsRaw, ViewSubmitted};
use slack_realtime::event::SlackEvent;

use crate::ext::SlackMessageExt;

/// Tokens of Parla's own requests kept to match `view_opened` frames.
const MAX_TOKENS: usize = 16;
/// Raw views kept for echoing their options back on submit.
const MAX_VIEWS: usize = 4;

/// What Parla remembers of its own interactions (all bounded, oldest dropped):
/// the `client_token`s it sent, so only dialogs it caused are shown, and the
/// raw views it showed, so a submit echoes the options as the app defined them.
#[derive(Default)]
pub struct SentTokens(Mutex<Sent>);

#[derive(Default)]
struct Sent {
    tokens: VecDeque<String>,
    views: VecDeque<(String, Value)>,
}

impl SentTokens {
    /// Remembers the `client_token` of a request that may open a dialog.
    pub fn note(&self, token: &str) {
        let mut s = self.0.lock().unwrap();
        if s.tokens.len() == MAX_TOKENS {
            s.tokens.pop_front();
        }
        s.tokens.push_back(token.to_string());
    }

    /// Whether `e` is to be shown: a `view_opened` only when its token is one
    /// Parla sent (the token is consumed); a `view_updated` is let through, the
    /// reducer ignores forms it does not have open. Everything else passes.
    pub fn admits(&self, e: &SlackEvent) -> bool {
        match e {
            SlackEvent::ViewOpened { view, client_token } => {
                let mut s = self.0.lock().unwrap();
                let Some(i) = client_token
                    .as_deref()
                    .and_then(|t| s.tokens.iter().position(|x| x == t))
                else {
                    return false;
                };
                s.tokens.remove(i);
                drop(s);
                self.remember_view(view.get());
                true
            }
            SlackEvent::ViewUpdated { view } => {
                self.remember_view(view.get());
                true
            }
            _ => true,
        }
    }

    /// Keeps the raw `view` under its id (a replacement of the same id wins).
    pub fn remember_view(&self, view: &str) {
        let Ok(v) = serde_json::from_str::<Value>(view) else {
            return;
        };
        let Some(id) = v.get("id").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        let mut s = self.0.lock().unwrap();
        s.views.retain(|(i, _)| *i != id);
        if s.views.len() == MAX_VIEWS {
            s.views.pop_front();
        }
        s.views.push_back((id, v));
    }

    /// The raw view `id`, when still remembered.
    pub(crate) fn view(&self, id: &str) -> Option<Value> {
        let s = self.0.lock().unwrap();
        s.views
            .iter()
            .find(|(i, _)| i == id)
            .map(|(_, v)| v.clone())
    }
}

fn text_of(v: Option<&Value>) -> Option<Arc<str>> {
    v?.get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(Arc::from)
}

/// Whether a text object asks for its emoji codes as written.
fn emoji_off(v: &Value) -> bool {
    v.get("emoji").and_then(Value::as_bool) == Some(false)
}

/// What a dialog's labels say about emoji: the custom ones they use, to be
/// drawn as images, and the texts that keep their codes.
#[derive(Default)]
struct Codes {
    custom: Vec<Arc<str>>,
    literal: Vec<Arc<str>>,
}

/// A plain text object's text with standard emoji as glyphs; custom ones keep
/// their `:name:` and are noted in `codes`, as are texts with emoji off.
fn label_of(v: Option<&Value>, codes: &mut Codes) -> Option<Arc<str>> {
    let text = text_of(v)?;
    if v.is_some_and(emoji_off) {
        if text.contains(':') && !codes.literal.contains(&text) {
            codes.literal.push(text.clone());
        }
        return Some(text);
    }
    let inlines = slack_markup::emoji_inlines(&text);
    for i in &inlines {
        if let Inline::Emoji(e) = i
            && e.unicode.is_none()
            && !codes.custom.contains(&e.shortcode)
        {
            codes.custom.push(e.shortcode.clone());
        }
    }
    Some(
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(inlines)]),
        }
        .plain_text()
        .into(),
    )
}

/// Emoji codes still in text runs (those of plain text objects) as emoji.
fn split_emoji(inlines: &mut Vec<Inline>) {
    *inlines = std::mem::take(inlines)
        .into_iter()
        .flat_map(|i| match i {
            Inline::Text { text, style } if text.contains(':') => {
                let mut parts = slack_markup::emoji_inlines(&text);
                for p in &mut parts {
                    if let Inline::Text { style: s, .. } = p {
                        *s = style;
                    }
                }
                parts
            }
            other => vec![other],
        })
        .collect();
}

/// [`split_emoji`] through the blocks a `section`, `context` or `header` makes.
fn show_emoji(blocks: &mut [Block]) {
    for b in blocks {
        match b {
            Block::Paragraph(i) | Block::Heading(i) => split_emoji(i),
            Block::Section { text, fields, .. } => {
                show_emoji(text);
                fields.iter_mut().for_each(split_emoji);
            }
            Block::Context(items) => {
                for i in items {
                    if let ContextItem::Text(t) = i {
                        split_emoji(t);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether any text object of a layout block turned emoji off.
fn any_emoji_off(v: &Value) -> bool {
    match v {
        Value::Object(o) => emoji_off(v) || o.values().any(any_emoji_off),
        Value::Array(a) => a.iter().any(any_emoji_off),
        _ => false,
    }
}

fn str_of(v: &Value, k: &str) -> Option<Arc<str>> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(Arc::from)
}

/// Read-only text of a layout block (`section`, `context`, `header`), parsed
/// like message blocks.
fn info(block: &Value) -> Option<FormField> {
    let raw = RawValue::from_string(Value::Array(vec![block.clone()]).to_string()).ok()?;
    let mut blocks: Vec<Block> = slack_markup::parse_blocks(&raw);
    if !any_emoji_off(block) {
        show_emoji(&mut blocks);
    }
    (!blocks.is_empty()).then(|| FormField {
        block_id: str_of(block, "block_id").unwrap_or_else(|| "".into()),
        action_id: "".into(),
        label: "".into(),
        optional: true,
        hint: None,
        kind: FormFieldKind::Info(blocks),
    })
}

fn strings(v: &Value, k: &str) -> Vec<Arc<str>> {
    v.get(k)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(Arc::from)
        .collect()
}

/// An element's options, their labels showing emoji.
fn labelled_options(element: &Value, codes: &mut Codes) -> Vec<ControlOption> {
    let mut options = slack_markup::element_options(element, &mut Vec::new(), &mut Vec::new());
    for o in &mut options {
        let text = element
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|x| x.get("value").and_then(Value::as_str) == Some(&*o.value))
            .and_then(|x| x.get("text"));
        if let Some(label) = label_of(text, codes) {
            o.label = label;
        }
    }
    options
}

/// The options of a select, and where each option group starts.
fn options_of(el: &Value, codes: &mut Codes) -> (Vec<ControlOption>, Vec<(usize, Arc<str>)>) {
    let Some(groups) = el.get("option_groups").and_then(Value::as_array) else {
        return (labelled_options(el, codes), Vec::new());
    };
    let (mut options, mut headings) = (Vec::new(), Vec::new());
    for g in groups {
        headings.push((
            options.len(),
            label_of(g.get("label"), codes).unwrap_or_else(|| "".into()),
        ));
        options.extend(labelled_options(g, codes));
    }
    (options, headings)
}

fn initial_value_of(el: &Value) -> Option<Arc<str>> {
    el.pointer("/initial_option/value")
        .and_then(Value::as_str)
        .map(Arc::from)
}

fn initial_values_of(el: &Value) -> Vec<Arc<str>> {
    el.get("initial_options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| str_of(o, "value"))
        .collect()
}

/// The neutral kind of an element; `Unsupported` for one that needs a call
/// Parla does not make (options from the app's server, files, buttons).
fn kind_of(el: &Value, codes: &mut Codes) -> FormFieldKind {
    let ty = el.get("type").and_then(Value::as_str).unwrap_or("");
    let placeholder = label_of(el.get("placeholder"), codes);
    let text = |format| FormFieldKind::Text {
        multiline: el
            .get("multiline")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        format,
        placeholder: placeholder.clone(),
        initial: str_of(el, "initial_value"),
    };
    let pick = |what, key: &str| {
        let multiple = ty.starts_with("multi_");
        let current = el
            .get("default_to_current_conversation")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // For many conversations the current one replaces the listed ones.
        let initial = if current && ty == "multi_conversations_select" {
            Vec::new()
        } else if multiple {
            strings(el, &format!("initial_{key}s"))
        } else {
            str_of(el, &format!("initial_{key}")).into_iter().collect()
        };
        FormFieldKind::Pick {
            what,
            multiple,
            placeholder: placeholder.clone(),
            initial,
            current,
        }
    };
    match ty {
        "plain_text_input" => text(TextFormat::Plain),
        "email_text_input" => text(TextFormat::Email),
        "url_text_input" => text(TextFormat::Link),
        "number_input" => text(TextFormat::Number),
        "static_select" => {
            let (options, headings) = options_of(el, codes);
            FormFieldKind::Select {
                options,
                headings,
                placeholder: placeholder.clone(),
                initial: initial_value_of(el),
            }
        }
        "multi_static_select" => {
            let (options, headings) = options_of(el, codes);
            FormFieldKind::MultiSelect {
                options,
                headings,
                placeholder: placeholder.clone(),
                initial: initial_values_of(el),
            }
        }
        "radio_buttons" => FormFieldKind::Radio {
            options: labelled_options(el, codes),
            initial: initial_value_of(el),
        },
        "checkboxes" => FormFieldKind::Checkboxes {
            options: labelled_options(el, codes),
            initial: initial_values_of(el),
        },
        "datepicker" => FormFieldKind::Date {
            initial: str_of(el, "initial_date"),
        },
        "timepicker" => FormFieldKind::Time {
            initial: str_of(el, "initial_time"),
        },
        "users_select" | "multi_users_select" => pick(PickKind::Person, "user"),
        "conversations_select" | "multi_conversations_select" => {
            pick(PickKind::Conversation, "conversation")
        }
        "channels_select" | "multi_channels_select" => pick(PickKind::Channel, "channel"),
        _ => FormFieldKind::Unsupported,
    }
}

/// An `input` block. One that must tell the app the moment it changes
/// (`dispatch_action`) cannot be shown: that call is not captured.
fn input(block: &Value, codes: &mut Codes) -> Option<FormField> {
    let el = block.get("element")?;
    let dispatches = block
        .get("dispatch_action")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kind = if dispatches {
        FormFieldKind::Unsupported
    } else {
        kind_of(el, codes)
    };
    Some(FormField {
        block_id: str_of(block, "block_id").unwrap_or_else(|| "".into()),
        action_id: str_of(el, "action_id").unwrap_or_else(|| "".into()),
        label: label_of(block.get("label"), codes).unwrap_or_else(|| "".into()),
        optional: block
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        hint: label_of(block.get("hint"), codes),
        kind,
    })
}

/// A control outside an input: beside a section's text or in an actions row.
/// Never required; its text is the section's, so it has no label of its own.
fn control(block: &Value, el: &Value, codes: &mut Codes) -> Option<FormField> {
    let kind = kind_of(el, codes);
    let label = match kind {
        FormFieldKind::Unsupported => {
            label_of(el.get("text"), codes).or_else(|| label_of(el.get("placeholder"), codes))
        }
        _ => None,
    };
    Some(FormField {
        block_id: str_of(block, "block_id")?,
        action_id: str_of(el, "action_id")?,
        label: label.unwrap_or_else(|| "".into()),
        optional: true,
        hint: None,
        kind,
    })
}

fn fields_of(block: &Value, codes: &mut Codes) -> Vec<FormField> {
    match block.get("type").and_then(Value::as_str) {
        Some("input") => input(block, codes).into_iter().collect(),
        Some("section") => {
            let mut text = block.clone();
            let accessory = text
                .as_object_mut()
                .and_then(|o| o.remove("accessory"))
                .filter(|a| a.get("type").and_then(Value::as_str) != Some("image"));
            info(&text)
                .into_iter()
                .chain(accessory.and_then(|a| control(block, &a, codes)))
                .collect()
        }
        Some("context" | "header") => info(block).into_iter().collect(),
        Some("actions") => block
            .get("elements")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|e| control(block, e, codes))
            .collect(),
        _ => Vec::new(),
    }
}

/// A dialog (`view`) as a neutral form; `None` without an id.
pub(crate) fn map_view(view: &str) -> Option<Form> {
    let v: Value = serde_json::from_str(view).ok()?;
    let mut codes = Codes::default();
    let fields = v
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|b| fields_of(b, &mut codes))
        .collect();
    Some(Form {
        id: FormId(str_of(&v, "id")?),
        title: label_of(v.get("title"), &mut codes).unwrap_or_else(|| "".into()),
        submit: label_of(v.get("submit"), &mut codes),
        close: label_of(v.get("close"), &mut codes),
        fields,
        custom_emoji: codes.custom,
        literal_texts: codes.literal,
        app_name: None,
    })
}

/// The element `action` of block `block` in a raw view: an input's, a
/// section's accessory or one of an actions row.
fn view_element<'a>(view: Option<&'a Value>, block: &str, action: &str) -> Option<&'a Value> {
    let b = view?
        .get("blocks")?
        .as_array()?
        .iter()
        .find(|b| b.get("block_id").and_then(Value::as_str) == Some(block))?;
    b.get("element")
        .into_iter()
        .chain(b.get("accessory"))
        .chain(
            b.get("elements")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        )
        .find(|e| e.get("action_id").and_then(Value::as_str) == Some(action))
}

/// `{"values":{block:{action:{type, ...}}}}`; empty values are left out. The
/// `type` is the element's in `view` (the raw view), and a chosen option is
/// echoed as the app defined it there.
pub(crate) fn state_json(values: &[FormValue], view: Option<&Value>) -> String {
    let mut by_block: BTreeMap<&str, BTreeMap<&str, Value>> = BTreeMap::new();
    for v in values {
        let el = view_element(view, &v.block_id, &v.action_id);
        let ty = |fallback: &'static str| {
            el.and_then(|e| e.get("type")?.as_str())
                .unwrap_or(fallback)
                .to_string()
        };
        let entry = match &v.value {
            FormFieldValue::Text(t) => json!({ "type": ty("plain_text_input"), "value": &**t }),
            FormFieldValue::Option(o) => {
                json!({ "type": ty("static_select"), "selected_option": option_json(o, el) })
            }
            FormFieldValue::Options(os) => json!({
                "type": ty("multi_static_select"),
                "selected_options": os.iter().map(|o| option_json(o, el)).collect::<Vec<_>>(),
            }),
            FormFieldValue::Date(d) => json!({ "type": ty("datepicker"), "selected_date": &**d }),
            FormFieldValue::Time(t) => json!({ "type": ty("timepicker"), "selected_time": &**t }),
            FormFieldValue::Picked(ids) => picked_json(&ty("users_select"), ids),
            FormFieldValue::Empty => continue,
        };
        by_block
            .entry(&v.block_id)
            .or_default()
            .insert(&v.action_id, entry);
    }
    json!({ "values": by_block }).to_string()
}

/// `selected_user(s)`, `selected_conversation(s)` or `selected_channel(s)`.
fn picked_json(ty: &str, ids: &[Arc<str>]) -> Value {
    let multiple = ty.starts_with("multi_");
    let what = ty.trim_start_matches("multi_").trim_end_matches("s_select");
    let mut entry = json!({ "type": ty });
    if multiple {
        let ids: Vec<&str> = ids.iter().map(|i| &**i).collect();
        entry[format!("selected_{what}s")] = json!(ids);
    } else {
        entry[format!("selected_{what}")] = json!(ids.first().map(|i| &**i));
    }
    entry
}

/// The option as the app defined it in `element` when it is there, else as plain text.
fn option_json<'a>(o: &ControlOption, element: Option<&'a Value>) -> Value {
    let list = |v: &'a Value| v.get("options").and_then(Value::as_array);
    element
        .into_iter()
        .flat_map(|e| {
            let groups = e.get("option_groups").and_then(Value::as_array);
            list(e)
                .into_iter()
                .chain(groups.into_iter().flatten().filter_map(list))
        })
        .flatten()
        .find(|x| x.get("value").and_then(Value::as_str) == Some(&*o.value))
        .cloned()
        .unwrap_or_else(
            || json!({ "text": { "type": "plain_text", "text": &*o.label }, "value": &*o.value }),
        )
}

pub(crate) fn outcome(r: ViewSubmitted) -> FormOutcome {
    match r.response_action.as_deref() {
        Some("errors") => FormOutcome::Errors(
            r.errors
                .into_iter()
                .map(|(b, m)| (Arc::from(b), Arc::from(m)))
                .collect(),
        ),
        Some("update" | "push") => match r.view.as_deref().and_then(|v| map_view(v.get())) {
            Some(f) => FormOutcome::Replaced(f),
            None => FormOutcome::Closed,
        },
        _ => FormOutcome::Closed,
    }
}

/// Everything `blocks.actions` needs besides the message ids.
pub(crate) struct Press {
    pub service_id: String,
    /// The team of the sending app, when the message named it.
    pub service_team_id: Option<String>,
    pub selected_option: Option<String>,
    pub selected_date: Option<String>,
}

pub(crate) fn press(control: &ControlRef, input: &ControlInput) -> Result<Press, ProviderError> {
    let container: Value = serde_json::from_str(&control.container)
        .map_err(|_| ProviderError::Other("control without a container".into()))?;
    let service_id = container
        .get("bot_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ProviderError::Other("control of a message without an app".into()))?
        .to_string();
    let service_team_id = container
        .get("bot_team_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let element: Option<Value> = serde_json::from_str(&control.payload).ok();
    let (selected_option, selected_date) = match input {
        ControlInput::Press => (None, None),
        ControlInput::Option(o) => (Some(option_json(o, element.as_ref()).to_string()), None),
        ControlInput::Date(d) => (None, Some(d.to_string())),
    };
    Ok(Press {
        service_id,
        service_team_id,
        selected_option,
        selected_date,
    })
}

const LEGACY: &str = "legacy_attachment";

/// Adds to each old-style attachment control what only the message knows: its
/// thread and, for its own sender, the app and the bot's user.
pub(crate) fn address_attachment_actions(rich: &mut RichText, m: &Message, e: &SlackMessageExt) {
    let mut blocks = rich.blocks.to_vec();
    for block in &mut blocks {
        let Block::Actions(controls) = block else {
            continue;
        };
        for c in controls {
            let Some(action) = c.action.as_mut() else {
                continue;
            };
            let Ok(Value::Object(mut to)) = serde_json::from_str(&action.container) else {
                continue;
            };
            if to.get("type").and_then(Value::as_str) != Some(LEGACY) {
                continue;
            }
            if let Some(root) = &m.thread_root {
                to.insert("thread_ts".into(), Value::from(&*root.0));
            }
            // An attachment may name a bot of its own.
            if to.get("bot_id").and_then(Value::as_str) == e.bot_id.as_deref() {
                if let Some(app) = &e.app_id {
                    to.insert("app_id".into(), app.as_str().into());
                }
                let user = m.author.as_ref().map(|u| &*u.0);
                if let Some(user) = user.filter(|u| Some(*u) != e.bot_id.as_deref()) {
                    to.insert("bot_user_id".into(), user.into());
                }
            }
            Arc::make_mut(action).container = Value::Object(to).to_string().into();
        }
    }
    rich.blocks = blocks.into();
}

/// What `chat.attachmentAction` needs.
pub(crate) struct AttachmentPress {
    pub payload: String,
    pub service_id: String,
    pub app_id: Option<String>,
    pub bot_user_id: Option<String>,
}

/// `None`: the control is not from an old-style attachment.
pub(crate) fn attachment_press(
    control: &ControlRef,
    input: &ControlInput,
    msg: &MessageId,
    team_id: &str,
) -> Result<Option<AttachmentPress>, ProviderError> {
    let Ok(to) = serde_json::from_str::<Value>(&control.container) else {
        return Ok(None);
    };
    if to.get("type").and_then(Value::as_str) != Some(LEGACY) {
        return Ok(None);
    }
    let bad = || ProviderError::Other("unreadable attachment action".into());
    let text = |k: &str| to.get(k).and_then(Value::as_str).map(str::to_string);
    let mut action: Value = serde_json::from_str(&control.payload).map_err(|_| bad())?;
    let el = action.as_object_mut().ok_or_else(bad)?;
    if let ControlInput::Option(o) = input {
        el.insert("selected_options".into(), json!([{ "value": &*o.value }]));
    }
    let mut payload = json!({
        "actions": [action],
        "attachment_id": to.get("attachment_id").ok_or_else(bad)?,
        "channel_id": &*msg.conversation.0,
        "is_ephemeral": false,
        "message_ts": &*msg.ts.0,
        "team_id": team_id,
    });
    for k in ["callback_id", "thread_ts"] {
        if let Some(v) = to.get(k) {
            payload[k] = v.clone();
        }
    }
    Ok(Some(AttachmentPress {
        payload: payload.to_string(),
        service_id: text("bot_id").ok_or_else(bad)?,
        app_id: text("app_id"),
        bot_user_id: text("bot_user_id"),
    }))
}

/// The shortcuts of every app, in the order the server lists them.
pub(crate) fn map_shortcuts(apps: Vec<AppActionsRaw>) -> Vec<AppShortcut> {
    apps.into_iter()
        .flat_map(|app| {
            let (id, name) = (Arc::<str>::from(app.app_id), Arc::<str>::from(app.app_name));
            app.actions.into_iter().filter_map(move |a| {
                let scope = match a.kind.as_str() {
                    "message_action" => ShortcutScope::Message,
                    "global_action" => ShortcutScope::Global,
                    _ => return None,
                };
                Some(AppShortcut {
                    id: Arc::from(a.action_id),
                    app_id: id.clone(),
                    app_name: name.clone(),
                    name: Arc::from(a.name),
                    description: Some(a.desc).filter(|d| !d.is_empty()).map(Arc::from),
                    scope,
                })
            })
        })
        .collect()
}
