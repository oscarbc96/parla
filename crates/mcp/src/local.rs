//! The tools in-process, for the app's own assistant (Ask): the same
//! handlers, policy layer, rate limits and size caps as the MCP server,
//! without a transport.
//!
//! Reads: Ask's scope is not the MCP settings: it sees every signed-in
//! workspace, direct messages included. Its reads are not written to the
//! MCP audit log (Ask shows its own trace). Every message in a result is
//! labelled `"cite": "[n]"` so the answer can cite it.
//!
//! Writes exist only with [`LocalWrites`] (the app's MCP settings, audit
//! log and confirmation window) and follow the MCP write policy exactly:
//! MCP on, the workspace on with writes allowed, the conversation visible
//! to MCP clients. Unlike an MCP client, every Ask write asks the user,
//! whatever the workspace's "confirm writes" says, and every write is
//! audited.

use std::{collections::BTreeMap, sync::Arc};

use serde_json::{Map, Value, json};
use settings::{McpSettings, McpWorkspaceSettings};

use crate::{
    audit::Auditor,
    backend::Backend,
    confirm::Confirmer,
    idempotency::Idempotency,
    limits::{ClientId, Limits},
    policy::{Policy, SettingsSource},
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
    /// The call was to a write tool.
    pub write: bool,
    pub text: String,
    /// The labelled messages, `[first_cite]` onwards.
    pub sources: Vec<MessageRef>,
}

/// The read-only tools, in the server's order.
pub fn read_tools() -> Vec<LocalToolSpec> {
    specs(false)
}

/// The write tools, in the server's order.
pub fn write_tools() -> Vec<LocalToolSpec> {
    specs(true)
}

/// The names of the write tools (`send_message`, ...).
pub fn write_tool_names() -> impl Iterator<Item = &'static str> {
    crate::server::tool_kinds()
        .iter()
        .filter(|(_, w)| *w)
        .map(|(n, _)| n.as_str())
}

/// Whether `name` is a write tool.
pub fn is_write_tool(name: &str) -> bool {
    write_tool_names().any(|n| n == name)
}

fn specs(write: bool) -> Vec<LocalToolSpec> {
    tools()
        .into_iter()
        .filter(|t| {
            t.annotations
                .as_ref()
                .is_some_and(|a| a.read_only_hint == Some(!write))
        })
        .map(|t| LocalToolSpec {
            name: t.name.to_string(),
            description: t.description.as_deref().unwrap_or_default().to_owned(),
            input_schema: Value::Object((*t.input_schema).clone()),
        })
        .collect()
}

/// What Ask writes through: the app's MCP settings (live), its audit log,
/// its confirmation window and its idempotency keys.
#[derive(Clone)]
pub struct LocalWrites {
    pub settings: Arc<dyn SettingsSource>,
    pub auditor: Auditor,
    pub confirmer: Arc<dyn Confirmer>,
    pub idempotency: Arc<Idempotency>,
}

/// The MCP settings as Ask's writes see them: unchanged, except that every
/// write is confirmed.
struct AskWriteScope(Arc<dyn SettingsSource>);

impl SettingsSource for AskWriteScope {
    fn mcp(&self) -> Arc<McpSettings> {
        let mut s = (*self.0.mcp()).clone();
        for w in s.workspaces.values_mut() {
            w.confirm_writes = true;
        }
        Arc::new(s)
    }

    fn include_content(&self) -> bool {
        self.0.include_content()
    }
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

/// The tools over one backend. Cheap to clone; calls may run at once.
#[derive(Clone)]
pub struct LocalTools {
    server: ParlaServer,
    writes: Option<Writes>,
    backend: Arc<dyn Backend>,
    _forget: Arc<Forget>,
}

#[derive(Clone)]
struct Writes {
    server: ParlaServer,
    settings: Arc<dyn SettingsSource>,
}

/// Drops the limiter state of these tools' clients with the last clone:
/// the app's one limiter would otherwise keep one entry per question.
struct Forget {
    limits: Arc<Limits>,
    clients: std::sync::Mutex<Vec<ClientId>>,
}

impl Drop for Forget {
    fn drop(&mut self) {
        let clients = self.clients.get_mut().unwrap_or_else(|e| e.into_inner());
        for c in clients.drain(..) {
            self.limits.forget(c);
        }
    }
}

impl LocalTools {
    /// `limits` is Ask's own budget (one per app), apart from MCP clients'.
    pub fn new(backend: Arc<dyn Backend>, limits: Arc<Limits>) -> Self {
        let settings: Arc<dyn SettingsSource> = Arc::new(AskScope {
            backend: backend.clone(),
        });
        let auditor = Auditor::off(settings.clone());
        let server = ParlaServer::new(
            backend.clone(),
            settings,
            limits.clone(),
            auditor,
            Arc::new(DenyAllConfirmer),
            None,
        );
        let forget = Forget {
            limits,
            clients: std::sync::Mutex::new(vec![server.client_id()]),
        };
        Self {
            server,
            writes: None,
            backend,
            _forget: Arc::new(forget),
        }
    }

    /// The same tools with the write tools, through `writes`. Writes draw
    /// on the same limiter as the reads.
    pub fn with_writes(mut self, writes: LocalWrites) -> Self {
        let scope: Arc<dyn SettingsSource> = Arc::new(AskWriteScope(writes.settings.clone()));
        let server = ParlaServer::new(
            self.backend.clone(),
            scope,
            self._forget.limits.clone(),
            writes.auditor,
            writes.confirmer,
            None,
        )
        .with_idempotency(writes.idempotency)
        .in_app();
        self._forget
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(server.client_id());
        self.writes = Some(Writes {
            server,
            settings: writes.settings,
        });
        self
    }

    /// Whether a write could run now: write access, and MCP writes allowed
    /// in at least one signed-in workspace.
    pub fn can_write(&self) -> bool {
        let Some(w) = &self.writes else {
            return false;
        };
        let policy = Policy::from_source(&*w.settings);
        self.backend
            .workspaces()
            .iter()
            .any(|ws| policy.write(&ws.key).is_ok())
    }

    /// The tools to offer the model now: the reads, and the writes when
    /// [`Self::can_write`].
    pub fn tools(&self) -> Vec<LocalToolSpec> {
        let mut out = read_tools();
        if self.can_write() {
            out.extend(write_tools());
        }
        out
    }

    /// Runs tool `name`; the messages in a read's result are labelled from
    /// `first_cite`. A write without write access, or an unknown name, is
    /// an error.
    pub async fn call(&self, name: &str, arguments: Value, first_cite: usize) -> LocalOutcome {
        let arguments = match arguments {
            Value::Object(m) => m,
            Value::Null => Map::new(),
            _ => return failure("arguments must be a JSON object", is_write_tool(name)),
        };
        let write = is_write_tool(name);
        let result = match (&self.writes, write) {
            (_, false) => {
                self.server
                    .call_read_tool(name, arguments, CLIENT_NAME)
                    .await
            }
            (Some(w), true) => w.server.call_write_tool(name, arguments, CLIENT_NAME).await,
            (None, true) => return failure("writes are not available here", true),
        };
        let Some(result) = result else {
            let shown: String = name
                .chars()
                .filter(|c| (' '..='~').contains(c))
                .take(64)
                .collect();
            return failure(&format!("unknown tool {shown:?}"), false);
        };
        let ok = result.is_error != Some(true);
        let mut value = match result.structured_content {
            Some(v) => v,
            None => serde_json::to_value(&result.content).unwrap_or(Value::Null),
        };
        let mut sources = Vec::new();
        if ok && !write {
            label(&mut value, first_cite, &mut sources);
        }
        LocalOutcome {
            ok,
            write,
            text: value.to_string(),
            sources,
        }
    }
}

fn failure(message: &str, write: bool) -> LocalOutcome {
    LocalOutcome {
        ok: false,
        write,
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
