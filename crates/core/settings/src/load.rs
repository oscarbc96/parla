use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::{Settings, SettingsError, WorkspaceKey};

/// One settings source. Earlier layers have lower precedence.
#[derive(Debug, Clone, Copy)]
pub struct Layer<'a> {
    pub path: &'a Path,
    pub text: &'a str,
}

const DEFAULT_TEXT: &str = include_str!("../../../../assets/settings/default.json");

/// The embedded built-in defaults as a layer.
pub fn default_layer() -> Layer<'static> {
    Layer {
        path: Path::new("default.json"),
        text: DEFAULT_TEXT,
    }
}

/// Merge `layers` (lowest precedence first) over nothing and type-check the result.
/// Objects merge, everything else (including arrays) replaces.
pub fn parse_layers(layers: &[Layer<'_>]) -> Result<Settings, SettingsError> {
    let mut merged = Value::Object(Map::new());
    for layer in layers {
        let mut value = parse_value(layer)?;
        carry_sound_off(&mut value);
        // Check each layer alone so a type error names the file that caused it.
        // Every section has `#[serde(default)]`, so a partial layer is valid.
        deserialize(layer.path, value.clone())?;
        merge(&mut merged, value);
    }
    let path = layers.last().map(|l| l.path).unwrap_or(Path::new(""));
    let mut settings = deserialize(path, merged)?;
    settings.ai.withhold_unconsented();
    Ok(settings)
}

/// Before per-event sounds, `notifications.sound: "none"` silenced every
/// sound, the ring included. A layer that says so and has not chosen the newer
/// sounds keeps them off too.
fn carry_sound_off(layer: &mut Value) {
    let off = layer
        .pointer("/notifications/sound")
        .and_then(Value::as_str)
        == Some("none");
    if !off {
        return;
    }
    if let Some(n) = layer
        .get_mut("notifications")
        .and_then(Value::as_object_mut)
    {
        n.entry("mention_sound").or_insert_with(|| "none".into());
    }
    if let Some(root) = layer.as_object_mut() {
        let calls = root
            .entry("calls")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(c) = calls.as_object_mut() {
            c.entry("ringtone").or_insert_with(|| "none".into());
        }
    }
}

/// Settings for one workspace: `base` layers, then the workspace layer when a
/// workspace is given.
pub fn effective_for(
    workspace_key: Option<&WorkspaceKey>,
    base: &[Layer<'_>],
    workspace: Option<Layer<'_>>,
) -> Result<Settings, SettingsError> {
    let mut layers: Vec<Layer<'_>> = base.to_vec();
    if let (Some(_), Some(ws)) = (workspace_key, workspace) {
        layers.push(ws);
    }
    parse_layers(&layers)
}

pub(crate) fn parse_value(layer: &Layer<'_>) -> Result<Value, SettingsError> {
    if layer.text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    parse_jsonc::<Value>(layer.text).map_err(|e| {
        let (line, col, message) = split_position(&e);
        SettingsError::Parse {
            path: layer.path.to_path_buf(),
            line,
            col,
            message,
        }
    })
}

/// Parse JSONC (comments and trailing commas allowed) with `serde_json_lenient`,
/// reporting the JSON path of a failure like Zed's `parse_json_with_comments`.
pub(crate) fn parse_jsonc<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, String> {
    let mut de = serde_json_lenient::Deserializer::from_str(text);
    let value = serde_path_to_error::deserialize(&mut de).map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(value)
}

/// The `plugins.<id>` entry of the settings file at `file`. `None` when the
/// file, the key or the entry does not read (a hand edit the store would
/// have reported).
pub fn plugin_entry_in_file(file: &std::path::Path, id: &str) -> Option<crate::PluginEntry> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut value = parse_jsonc::<serde_json::Value>(&text).ok()?;
    let entry = value.get_mut("plugins")?.get_mut(id)?.take();
    serde_json::from_value(entry).ok()
}

/// serde_json style errors end in ` at line L column C`; split it off.
pub(crate) fn split_position(text: &str) -> (usize, usize, String) {
    if let Some(idx) = text.rfind(" at line ") {
        let tail = &text[idx + " at line ".len()..];
        if let Some((l, c)) = tail.split_once(" column ")
            && let (Ok(line), Ok(col)) = (l.trim().parse(), c.trim().parse())
        {
            return (line, col, text[..idx].to_string());
        }
    }
    (1, 1, text.to_string())
}

fn deserialize(path: &Path, value: Value) -> Result<Settings, SettingsError> {
    let settings: Settings =
        serde_path_to_error::deserialize(value).map_err(|e| SettingsError::Type {
            path: PathBuf::from(path),
            pointer: to_pointer(e.path()),
            message: e.inner().to_string(),
        })?;
    // Like any invalid value this keeps the last good settings and shows the
    // error, so a mistyped key never silently leaves a workspace unconfigured.
    if let Some(bad) = settings
        .mcp
        .workspaces
        .keys()
        .find(|k| k.parse::<WorkspaceKey>().is_err())
    {
        return Err(SettingsError::Type {
            path: PathBuf::from(path),
            pointer: format!(
                "/mcp/workspaces/{}",
                bad.replace('~', "~0").replace('/', "~1")
            ),
            message: "not a workspace key; expected \"<provider>/<id>\"".to_string(),
        });
    }
    Ok(settings)
}

pub(crate) fn to_pointer(path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;
    let mut out = String::new();
    for seg in path.iter() {
        out.push('/');
        match seg {
            Segment::Seq { index } => out.push_str(&index.to_string()),
            Segment::Map { key } | Segment::Enum { variant: key } => {
                out.push_str(&key.replace('~', "~0").replace('/', "~1"))
            }
            Segment::Unknown => out.push('?'),
        }
    }
    out
}

fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (slot, v) => *slot = v,
    }
}

/// The value at `path` in one settings file alone (not merged with the
/// others): `None` when the file is missing, is not valid JSONC, or does not
/// set it. For writers that must keep a layer's own value, not the merged one.
pub fn layer_value(file: &Path, path: &[&str]) -> Option<Value> {
    let text = std::fs::read_to_string(file).ok()?;
    let mut v: Value = parse_jsonc(&text).ok()?;
    for key in path {
        v = v.as_object_mut()?.remove(*key)?;
    }
    Some(v)
}
