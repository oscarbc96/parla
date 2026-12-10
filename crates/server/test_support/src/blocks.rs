//! Message content and blocks as JSON: paragraphs, text, buttons, sections
//! and app metadata.

use serde_json::{Value, json};

pub fn para(t: &str) -> Value {
    json!({ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] })
}

pub fn meta() -> Value {
    json!({ "event_type": "deploy.finished", "payload": { "build": 42, "ok": true } })
}

pub fn t(s: &str) -> Value {
    json!({ "type": "text", "text": s })
}

pub fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap().to_owned()
}

pub fn button(id: &str) -> Value {
    json!({ "type": "button", "id": id, "label": "Go", "value": "v" })
}

pub fn section() -> Value {
    json!({ "type": "section", "text": "Deploy *done*",
        "fields": [{ "text": "Env: prod" }, { "text": "Took: 4m" }],
        "accessory": { "type": "button", "id": "acc", "label": "Open", "value": "x" } })
}

pub fn context() -> Value {
    json!({ "type": "context", "elements": [
        { "type": "text", "text": "by CI" },
        { "type": "image", "url": "https://img.example.org/a.png", "alt": "logo" }] })
}

pub fn image_url() -> Value {
    json!({ "type": "image", "url": "https://img.example.org/b.png", "alt": "chart" })
}

pub fn button_block(id: &str) -> Value {
    json!({ "type": "actions", "elements": [button(id)] })
}
