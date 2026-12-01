//! The read tools in-process, for the app's own assistant (Ask): the same
//! handlers, policy layer, rate limits and size caps as the MCP server,
//! without a transport and without the write tools.
//!
//! Ask's scope is not the MCP settings: it sees every signed-in workspace,
//! direct messages included, and never writes. Its calls are not written to
//! the MCP audit log (Ask shows its own trace). Every message in a result is
//! labelled `"cite": "[n]"` so the answer can cite it.

use std::{collections::BTreeMap, sync::Arc};

use serde_json::{Map, Value, json};
use settings::{McpSettings, McpWorkspaceSettings};

use crate::{
    audit::Auditor,
    backend::Backend,
    limits::Limits,
    policy::SettingsSource,
    server::{DenyAllConfirmer, ParlaServer, tools},
};

/// The client name Ask's calls carry (rate limiter, spans).
pub const CLIENT_NAME: &str = "parla-ask";

/// A read tool as a model is offered it.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments object.
    pub input_schema: Value,
}

/// A message a result showed, in label order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageRef {
    /// Workspace key, `<provider>/<id>`.
    pub workspace: String,
    pub conversation: String,
    pub ts: String,
}

/// What a call returned, as the model reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalOutcome {
    /// False: `text` is the error for the model.
    pub ok: bool,
    pub text: String,
    /// The labelled messages, `[first_cite]` onwards.
    pub sources: Vec<MessageRef>,
}

/// The read-only tools, in the server's order.
pub fn read_tools() -> Vec<LocalToolSpec> {
    tools()
        .into_iter()
        .filter(|t| {
            t.annotations
                .as_ref()
                .is_some_and(|a| a.read_only_hint == Some(true))
        })
        .map(|t| LocalToolSpec {
            name: t.name.to_string(),
            description: t.description.as_deref().unwrap_or_default().to_owned(),
            input_schema: Value::Object((*t.input_schema).clone()),
        })
        .collect()
}

/// Every workspace the backend has, readable with DMs, never writable.
struct AskScope {
    backend: Arc<dyn Backend>,
}

impl SettingsSource for AskScope {
    fn mcp(&self) -> Arc<McpSettings> {
        let workspaces: BTreeMap<String, McpWorkspaceSettings> = self
            .backend
            .workspaces()
            .into_iter()
            .map(|w| {
                (
                    w.key.to_string(),
                    McpWorkspaceSettings {
                        enabled: true,
                        allow_writes: false,
                        include_dms: true,
                        ..McpWorkspaceSettings::default()
                    },
                )
            })
            .collect();
        Arc::new(McpSettings {
            enabled: true,
            workspaces,
            ..McpSettings::default()
        })
    }

    fn include_content(&self) -> bool {
        false
    }
}

/// The read tools over one backend. Cheap to clone; calls may run at once.
#[derive(Clone)]
pub struct LocalTools {
    server: ParlaServer,
}

impl LocalTools {
    /// `limits` is Ask's own budget (one per app), apart from MCP clients'.
    pub fn new(backend: Arc<dyn Backend>, limits: Arc<Limits>) -> Self {
        let settings: Arc<dyn SettingsSource> = Arc::new(AskScope {
            backend: backend.clone(),
        });
        let auditor = Auditor::off(settings.clone());
        Self {
            server: ParlaServer::new(
                backend,
                settings,
                limits,
                auditor,
                Arc::new(DenyAllConfirmer),
                None,
            ),
        }
    }

    /// Runs read tool `name`; the messages in its result are labelled from
    /// `first_cite`. A write tool or an unknown name is an error.
    pub async fn call(&self, name: &str, arguments: Value, first_cite: usize) -> LocalOutcome {
        let arguments = match arguments {
            Value::Object(m) => m,
            Value::Null => Map::new(),
            _ => return failure("arguments must be a JSON object"),
        };
        let Some(result) = self
            .server
            .call_read_tool(name, arguments, CLIENT_NAME)
            .await
        else {
            let shown: String = name
                .chars()
                .filter(|c| (' '..='~').contains(c))
                .take(64)
                .collect();
            return failure(&format!("unknown tool {shown:?}"));
        };
        let ok = result.is_error != Some(true);
        let mut value = match result.structured_content {
            Some(v) => v,
            None => serde_json::to_value(&result.content).unwrap_or(Value::Null),
        };
        let mut sources = Vec::new();
        if ok {
            label(&mut value, first_cite, &mut sources);
        }
        LocalOutcome {
            ok,
            text: value.to_string(),
            sources,
        }
    }
}

fn failure(message: &str) -> LocalOutcome {
    LocalOutcome {
        ok: false,
        text: json!({ "error": { "message": message } }).to_string(),
        sources: Vec::new(),
    }
}

/// Labels every message object (one with `workspace`, `conversation` and
/// `ts`) in document order.
fn label(v: &mut Value, first: usize, out: &mut Vec<MessageRef>) {
    match v {
        Value::Object(o) => {
            let field = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
            if let (Some(workspace), Some(conversation), Some(ts)) =
                (field("workspace"), field("conversation"), field("ts"))
            {
                out.push(MessageRef {
                    workspace,
                    conversation,
                    ts,
                });
                o.insert(
                    "cite".into(),
                    Value::String(format!("[{}]", first + out.len() - 1)),
                );
            }
            for child in o.values_mut() {
                label(child, first, out);
            }
        }
        Value::Array(a) => {
            for child in a {
                label(child, first, out);
            }
        }
        _ => {}
    }
}
