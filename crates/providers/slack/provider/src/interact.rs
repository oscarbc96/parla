//! Interactive content from apps: pressed controls, dialogs (views) and
//! shortcuts, mapped to and from the neutral `domain` types
//! (docs/providers/slack/web-client/interactivity.md).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use domain::{
    AppShortcut, Block, ContextItem, ControlInput, ControlOption, ControlRef, Form, FormField,
    FormFieldKind, FormFieldValue, FormId, FormOutcome, FormValue, Inline, ProviderError, RichText,
    ShortcutScope,
};
use serde_json::{Value, json, value::RawValue};
use slack_api::{AppActionsRaw, ViewSubmitted};
use slack_realtime::event::SlackEvent;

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

fn input(block: &Value, codes: &mut Codes) -> Option<FormField> {
    let el = block.get("element")?;
    let label = label_of(block.get("label"), codes).unwrap_or_else(|| "".into());
    let kind = match el.get("type").and_then(Value::as_str)? {
        "plain_text_input" => FormFieldKind::Text {
            multiline: el
                .get("multiline")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            placeholder: label_of(el.get("placeholder"), codes),
            initial: str_of(el, "initial_value"),
        },
        "static_select" => FormFieldKind::Select {
            options: options_of(el, codes),
            placeholder: label_of(el.get("placeholder"), codes),
            initial: el
                .pointer("/initial_option/value")
                .and_then(Value::as_str)
                .map(Arc::from),
        },
        "datepicker" => FormFieldKind::Date {
            initial: str_of(el, "initial_date"),
        },
        // An input this client cannot show: its label stays, as text.
        _ => {
            let mut inlines = vec![Inline::Text {
                text: label.clone(),
                style: domain::Style::default(),
            }];
            if !block.get("label").is_some_and(emoji_off) {
                split_emoji(&mut inlines);
            }
            return Some(FormField {
                block_id: str_of(block, "block_id").unwrap_or_else(|| "".into()),
                action_id: "".into(),
                label: "".into(),
                optional: true,
                hint: None,
                kind: FormFieldKind::Info(vec![Block::Paragraph(inlines)]),
            });
        }
    };
    Some(FormField {
        block_id: str_of(block, "block_id")?,
        action_id: str_of(el, "action_id")?,
        label,
        optional: block
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        hint: label_of(block.get("hint"), codes),
        kind,
    })
}

/// A select's options, their labels showing emoji.
fn options_of(element: &Value, codes: &mut Codes) -> Vec<ControlOption> {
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

/// A dialog (`view`) as a neutral form; `None` without an id.
pub(crate) fn map_view(view: &str) -> Option<Form> {
    let v: Value = serde_json::from_str(view).ok()?;
    let mut codes = Codes::default();
    let fields = v
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| match b.get("type").and_then(Value::as_str)? {
            "input" => input(b, &mut codes),
            "section" | "context" | "header" => info(b),
            _ => None,
        })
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

/// The input element `action` of block `block` in a raw view.
fn view_element<'a>(view: Option<&'a Value>, block: &str, action: &str) -> Option<&'a Value> {
    view?
        .get("blocks")?
        .as_array()?
        .iter()
        .find(|b| b.get("block_id").and_then(Value::as_str) == Some(block))?
        .get("element")
        .filter(|e| e.get("action_id").and_then(Value::as_str) == Some(action))
}

/// `{"values":{block:{action:{type, ...}}}}`; empty values are left out. A
/// chosen option is echoed as the app defined it in `view` (the raw view).
pub(crate) fn state_json(values: &[FormValue], view: Option<&Value>) -> String {
    let mut by_block: BTreeMap<&str, BTreeMap<&str, Value>> = BTreeMap::new();
    for v in values {
        let entry = match &v.value {
            FormFieldValue::Text(t) => json!({ "type": "plain_text_input", "value": &**t }),
            FormFieldValue::Option(o) => {
                let el = view_element(view, &v.block_id, &v.action_id);
                json!({ "type": "static_select", "selected_option": option_json(o, el) })
            }
            FormFieldValue::Date(d) => json!({ "type": "datepicker", "selected_date": &**d }),
            FormFieldValue::Empty => continue,
        };
        by_block
            .entry(&v.block_id)
            .or_default()
            .insert(&v.action_id, entry);
    }
    json!({ "values": by_block }).to_string()
}

/// The option as the app defined it in `element` when it is there, else as plain text.
fn option_json(o: &ControlOption, element: Option<&Value>) -> Value {
    element
        .and_then(|e| e.get("options")?.as_array())
        .and_then(|os| {
            os.iter()
                .find(|x| x.get("value").and_then(Value::as_str) == Some(&*o.value))
        })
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
