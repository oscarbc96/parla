//! The `semantic_search` tool Ask offers while the semantic index is
//! complete: its spec, its arguments, and its result as the model reads
//! it. The search itself (embed the query, nearest stored vectors) runs in
//! the app, which owns the index. Every hit carries a cite label like the
//! other tools' messages.

use serde::Serialize;
use serde_json::{Value, json};

use crate::ToolSpec;
use crate::agent::Source;

pub const TOOL: &str = "semantic_search";
pub const LIMIT_DEFAULT: usize = 10;
pub const LIMIT_MAX: usize = 30;
const QUERY_MAX_CHARS: usize = 512;
/// Longest message text a hit shows.
pub const SNIPPET_CHARS: usize = 300;

/// For the model, in English (it answers in the question's language).
const DESCRIPTION: &str = "Find stored messages whose meaning is close to the query, even when they use other words. Use it for questions about topics, decisions or discussions; use search_messages for exact words or names. Hits are best first.";
pub const NOT_READY: &str = "the semantic index is not ready; use search_messages";
pub const BAD_QUERY: &str = "query must be 1 to 512 characters";
pub const UNKNOWN_WORKSPACE: &str = "unknown workspace; use list_workspaces";
pub const FAILED: &str = "the embeddings model did not answer; use search_messages";

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL.to_owned(),
        description: DESCRIPTION.to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "What to look for, in plain words (1 to 512 characters)."
                },
                "workspace": {
                    "type": "string",
                    "description": "Workspace key as listed by list_workspaces; every indexed workspace when absent."
                },
                "limit": {
                    "type": "integer",
                    "description": "At most this many hits (default 10, max 30)."
                }
            },
            "required": ["query"]
        }),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticArgs {
    pub query: String,
    pub workspace: Option<String>,
    pub limit: usize,
}

/// The call's arguments, or the error text for the model.
pub fn parse_args(arguments: Value) -> Result<SemanticArgs, String> {
    let query = arguments
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if query.is_empty() || query.chars().count() > QUERY_MAX_CHARS {
        return Err(failure(BAD_QUERY));
    }
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(LIMIT_DEFAULT, |n| {
            usize::try_from(n).unwrap_or(LIMIT_MAX).clamp(1, LIMIT_MAX)
        });
    Ok(SemanticArgs {
        query: query.to_owned(),
        workspace: arguments
            .get("workspace")
            .and_then(Value::as_str)
            .map(str::to_owned),
        limit,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SemanticAuthor {
    pub user: String,
    pub untrusted_name: String,
}

/// One message the search found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SemanticHit {
    pub workspace: String,
    pub conversation: String,
    pub untrusted_conversation_name: String,
    pub ts: String,
    pub thread_ts: Option<String>,
    pub author: Option<SemanticAuthor>,
    pub untrusted_snippet: String,
    /// Cosine similarity to the query, -1 to 1.
    pub score: f32,
}

/// The result text and its sources, labelled `[first_cite]` onwards.
pub fn render(hits: &[SemanticHit], first_cite: usize) -> (String, Vec<Source>) {
    let mut sources = Vec::with_capacity(hits.len());
    let items: Vec<Value> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            sources.push(Source {
                workspace: h.workspace.clone(),
                conversation: h.conversation.clone(),
                ts: h.ts.clone(),
            });
            let mut v = serde_json::to_value(h).unwrap_or(Value::Null);
            if let Value::Object(o) = &mut v {
                o.insert(
                    "cite".into(),
                    Value::String(format!("[{}]", first_cite + i)),
                );
            }
            v
        })
        .collect();
    (json!({ "hits": items }).to_string(), sources)
}

/// An error result for the model.
pub fn failure(message: &str) -> String {
    json!({ "error": { "message": message } }).to_string()
}

/// The start of `text`, at most [`SNIPPET_CHARS`] characters.
pub fn snippet(text: &str) -> String {
    text.chars().take(SNIPPET_CHARS).collect()
}
