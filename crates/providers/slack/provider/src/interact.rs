//! Interactive content from apps: pressed controls, dialogs (views) and
//! shortcuts, mapped to and from the neutral `domain` types
//! (docs/providers/slack/web-client/interactivity.md).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use domain::{
    AppShortcut, Block, ControlInput, ControlOption, ControlRef, Form, FormField, FormFieldKind,
    FormFieldValue, FormId, FormOutcome, FormValue, PickKind, ProviderError, ShortcutScope,
    TextFormat,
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
    let blocks: Vec<Block> = slack_markup::parse_blocks(&raw);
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

/// The options of a select, and where each option group starts.
fn options_of(el: &Value) -> (Vec<ControlOption>, Vec<(usize, Arc<str>)>) {
    let Some(groups) = el.get("option_groups").and_then(Value::as_array) else {
        return (slack_markup::element_options(el), Vec::new());
    };
    let (mut options, mut headings) = (Vec::new(), Vec::new());
    for g in groups {
        headings.push((
            options.len(),
            text_of(g.get("label")).unwrap_or_else(|| "".into()),
        ));
        options.extend(slack_markup::element_options(g));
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
fn kind_of(el: &Value) -> FormFieldKind {
    let ty = el.get("type").and_then(Value::as_str).unwrap_or("");
    let placeholder = || text_of(el.get("placeholder"));
    let text = |format| FormFieldKind::Text {
        multiline: el
            .get("multiline")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        format,
        placeholder: text_of(el.get("placeholder")),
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
            placeholder: text_of(el.get("placeholder")),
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
            let (options, headings) = options_of(el);
            FormFieldKind::Select {
                options,
                headings,
                placeholder: placeholder(),
                initial: initial_value_of(el),
            }
        }
        "multi_static_select" => {
            let (options, headings) = options_of(el);
            FormFieldKind::MultiSelect {
                options,
                headings,
                placeholder: placeholder(),
                initial: initial_values_of(el),
            }
        }
        "radio_buttons" => FormFieldKind::Radio {
            options: slack_markup::element_options(el),
            initial: initial_value_of(el),
        },
        "checkboxes" => FormFieldKind::Checkboxes {
            options: slack_markup::element_options(el),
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
fn input(block: &Value) -> Option<FormField> {
    let el = block.get("element")?;
    let dispatches = block
        .get("dispatch_action")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kind = if dispatches {
        FormFieldKind::Unsupported
    } else {
        kind_of(el)
    };
    Some(FormField {
        block_id: str_of(block, "block_id").unwrap_or_else(|| "".into()),
        action_id: str_of(el, "action_id").unwrap_or_else(|| "".into()),
        label: text_of(block.get("label")).unwrap_or_else(|| "".into()),
        optional: block
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        hint: text_of(block.get("hint")),
        kind,
    })
}

/// A control outside an input: beside a section's text or in an actions row.
/// Never required; its text is the section's, so it has no label of its own.
fn control(block: &Value, el: &Value) -> Option<FormField> {
    let kind = kind_of(el);
    let label = match kind {
        FormFieldKind::Unsupported => {
            text_of(el.get("text")).or_else(|| text_of(el.get("placeholder")))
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

fn fields_of(block: &Value) -> Vec<FormField> {
    match block.get("type").and_then(Value::as_str) {
        Some("input") => input(block).into_iter().collect(),
        Some("section") => {
            let mut text = block.clone();
            let accessory = text
                .as_object_mut()
                .and_then(|o| o.remove("accessory"))
                .filter(|a| a.get("type").and_then(Value::as_str) != Some("image"));
            info(&text)
                .into_iter()
                .chain(accessory.and_then(|a| control(block, &a)))
                .collect()
        }
        Some("context" | "header") => info(block).into_iter().collect(),
        Some("actions") => block
            .get("elements")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|e| control(block, e))
            .collect(),
        _ => Vec::new(),
    }
}

/// A dialog (`view`) as a neutral form; `None` without an id.
pub(crate) fn map_view(view: &str) -> Option<Form> {
    let v: Value = serde_json::from_str(view).ok()?;
    let fields = v
        .get("blocks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(fields_of)
        .collect();
    Some(Form {
        id: FormId(str_of(&v, "id")?),
        title: text_of(v.get("title")).unwrap_or_else(|| "".into()),
        submit: text_of(v.get("submit")),
        close: text_of(v.get("close")),
        fields,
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
