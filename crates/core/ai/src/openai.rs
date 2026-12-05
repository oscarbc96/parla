//! The OpenAI-compatible API under the endpoint's version path:
//! `GET /models`, `POST /chat/completions` (server-sent events) and
//! `POST /embeddings`. LM Studio speaks it, and so does OpenAI's own API
//! (where a key is required).

use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde::Deserialize;

use crate::http::{self, Http, Line, Parse, Step};
use crate::tools::{ChatEvent, Events, ToolCall, ToolChatRequest, TurnMessage, tools_json};
use crate::{AiClient, AiError, ChatRequest, Model, Tokens};

pub(crate) struct OpenAi {
    pub(crate) http: Http,
}

#[derive(Deserialize)]
struct Models {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Option<Delta>,
}

#[derive(Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<CallDelta>,
}

/// A piece of a streamed tool call: the first piece of index `i` names it,
/// the rest add to its arguments string.
#[derive(Deserialize)]
struct CallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<FunctionDelta>,
}

#[derive(Deserialize)]
struct FunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// Most tool calls one answer may carry.
const MAX_CALLS: usize = 16;

#[derive(Default)]
struct PendingCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

/// The events of an answer with tools: text as it arrives, tool calls once
/// the answer ends (their arguments stream in pieces).
#[derive(Default)]
struct ToolEvents {
    calls: Vec<PendingCall>,
}

impl Parse for ToolEvents {
    type Item = ChatEvent;

    fn line(&mut self, line: &str) -> Result<Step<ChatEvent>, AiError> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(Step::Items(Vec::new()));
        };
        let data = data.trim();
        if data == "[DONE]" {
            return Ok(Step::Done);
        }
        let chunk: Chunk = serde_json::from_str(data).map_err(|_| AiError::BadResponse)?;
        let mut items = Vec::new();
        for delta in chunk.choices.into_iter().filter_map(|c| c.delta) {
            if let Some(t) = delta.content.filter(|t| !t.is_empty()) {
                items.push(ChatEvent::Token(t));
            }
            for piece in delta.tool_calls {
                if piece.index >= MAX_CALLS {
                    return Err(AiError::BadResponse);
                }
                if self.calls.len() <= piece.index {
                    self.calls
                        .resize_with(piece.index + 1, PendingCall::default);
                }
                let call = &mut self.calls[piece.index];
                if piece.id.is_some() {
                    call.id = piece.id;
                }
                if let Some(f) = piece.function {
                    if let Some(n) = f.name {
                        call.name.push_str(&n);
                    }
                    if let Some(a) = f.arguments {
                        call.arguments.push_str(&a);
                    }
                }
            }
        }
        Ok(Step::Items(items))
    }

    fn finish(&mut self) -> Result<Vec<ChatEvent>, AiError> {
        std::mem::take(&mut self.calls)
            .into_iter()
            .filter(|c| !c.name.is_empty())
            .map(|c| {
                let arguments = if c.arguments.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&c.arguments).map_err(|_| AiError::BadResponse)?
                };
                Ok(ChatEvent::ToolCall(ToolCall {
                    id: c.id,
                    name: c.name,
                    arguments,
                }))
            })
            .collect()
    }
}

fn turn_json(m: &TurnMessage) -> serde_json::Value {
    match m {
        TurnMessage::System(c) => serde_json::json!({ "role": "system", "content": c }),
        TurnMessage::User(c) => serde_json::json!({ "role": "user", "content": c }),
        TurnMessage::Assistant { content, calls } if calls.is_empty() => {
            serde_json::json!({ "role": "assistant", "content": content })
        }
        TurnMessage::Assistant { content, calls } => serde_json::json!({
            "role": "assistant",
            "content": if content.is_empty() { serde_json::Value::Null } else { content.clone().into() },
            "tool_calls": calls
                .iter()
                .map(|c| serde_json::json!({
                    "id": c.id,
                    "type": "function",
                    "function": { "name": c.name, "arguments": c.arguments.to_string() },
                }))
                .collect::<Vec<_>>(),
        }),
        TurnMessage::Tool {
            call_id, content, ..
        } => serde_json::json!({ "role": "tool", "tool_call_id": call_id, "content": content }),
    }
}

#[derive(Deserialize)]
struct Embeddings {
    data: Vec<Embedding>,
}

#[derive(Deserialize)]
struct Embedding {
    index: usize,
    embedding: Vec<f32>,
}

/// One server-sent-events line: `data: <json>` carries a delta, `data:
/// [DONE]` ends the answer, comments and other fields are skipped.
fn event_line(line: &str) -> Result<Line, AiError> {
    let Some(data) = line.strip_prefix("data:") else {
        return Ok(Line::Skip);
    };
    let data = data.trim();
    if data == "[DONE]" {
        return Ok(Line::Done);
    }
    let chunk: Chunk = serde_json::from_str(data).map_err(|_| AiError::BadResponse)?;
    Ok(Line::Token(
        chunk
            .choices
            .into_iter()
            .filter_map(|c| c.delta.and_then(|d| d.content))
            .collect(),
    ))
}

impl AiClient for OpenAi {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async move {
            self.http.ready()?;
            let resp = http::send(self.http.get("/models"), None).await?;
            let models: Models = http::json(resp, self.http.limits.max_body_bytes).await?;
            Ok(models
                .data
                .into_iter()
                .map(|m| Model { id: m.id })
                .collect())
        }
        .boxed()
    }

    fn chat(&self, request: ChatRequest) -> BoxFuture<'_, Result<Tokens, AiError>> {
        async move {
            let messages: Vec<_> = request
                .messages
                .iter()
                .map(|m| serde_json::json!({ "role": m.role.wire(), "content": m.content }))
                .collect();
            self.http.ready()?;
            let body = serde_json::json!({
                "model": request.model,
                "messages": messages,
                "stream": true,
            });
            let resp = http::send(
                self.http.post("/chat/completions", &body, false),
                Some(&request.model),
            )
            .await?;
            Ok(http::lines(resp, &self.http.limits, event_line))
        }
        .boxed()
    }

    fn chat_with_tools(&self, request: ToolChatRequest) -> BoxFuture<'_, Result<Events, AiError>> {
        async move {
            self.http.ready()?;
            let messages: Vec<_> = request.messages.iter().map(turn_json).collect();
            let mut body = serde_json::json!({
                "model": request.model,
                "messages": messages,
                "stream": true,
            });
            if !request.tools.is_empty() {
                body["tools"] = tools_json(&request.tools);
                if request.no_calls {
                    body["tool_choice"] = "none".into();
                }
            }
            let resp = http::send(
                self.http.post("/chat/completions", &body, false),
                Some(&request.model),
            )
            .await?;
            Ok(http::parsed(resp, &self.http.limits, ToolEvents::default()))
        }
        .boxed()
    }

    fn embed(
        &self,
        model: &str,
        inputs: Vec<String>,
    ) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        let model = model.to_owned();
        async move {
            self.http.ready()?;
            let body = serde_json::json!({ "model": model, "input": inputs });
            let resp = http::send(self.http.post("/embeddings", &body, true), Some(&model)).await?;
            let out: Embeddings = http::json(resp, self.http.limits.max_body_bytes).await?;
            if out.data.len() != inputs.len() {
                return Err(AiError::BadResponse);
            }
            let mut slots: Vec<Option<Vec<f32>>> = vec![None; inputs.len()];
            for e in out.data {
                let slot = slots.get_mut(e.index).ok_or(AiError::BadResponse)?;
                if slot.replace(e.embedding).is_some() {
                    return Err(AiError::BadResponse);
                }
            }
            slots
                .into_iter()
                .map(|s| s.ok_or(AiError::BadResponse))
                .collect()
        }
        .boxed()
    }
}
