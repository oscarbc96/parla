//! The Anthropic Messages API at its official host: `GET /v1/models` and
//! `POST /v1/messages` streamed as server-sent events. The key goes in
//! `x-api-key` with the `anthropic-version` header; without a key nothing
//! is sent. Anthropic has no embeddings API.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{self, Http, Parse, Step};
use crate::tools::{ChatEvent, Events, ToolCall, ToolChatRequest, ToolSpec, TurnMessage};
use crate::{AiClient, AiError, ChatRequest, Model, Role, Tokens};

pub(crate) struct Anthropic {
    pub(crate) http: Http,
}

/// The longest answer asked for, in tokens (the API requires a cap).
const MAX_TOKENS: u32 = 4096;

/// Most models one list asks for (the API's page cap).
const MODELS_PAGE: &str = "/models?limit=1000";

/// Most tool calls one answer may carry.
const MAX_CALLS: usize = 16;

#[derive(Deserialize)]
struct Models {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

/// One server-sent event's data; only the fields Parla reads.
#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    index: usize,
    #[serde(default)]
    content_block: Option<Block>,
    #[serde(default)]
    delta: Option<Delta>,
    #[serde(default)]
    error: Option<ErrorBody>,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct Delta {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    partial_json: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(rename = "type", default)]
    kind: String,
}

/// The kind of an `error` event.
fn stream_error(e: Option<ErrorBody>) -> AiError {
    match e.map(|e| e.kind).as_deref() {
        Some("overloaded_error" | "rate_limit_error") => AiError::RateLimited { retry_after: None },
        Some("authentication_error" | "permission_error") => AiError::Unauthorized,
        _ => AiError::BadResponse,
    }
}

#[derive(Default)]
struct PendingCall {
    index: usize,
    id: String,
    name: String,
    input: String,
}

/// The events of a streamed answer: text deltas as they arrive, tool calls
/// once their block ends (their input streams as JSON pieces).
#[derive(Default)]
struct StreamEvents {
    calls: Vec<PendingCall>,
}

impl StreamEvents {
    fn close(&mut self, index: usize) -> Result<Option<ChatEvent>, AiError> {
        let Some(pos) = self.calls.iter().position(|c| c.index == index) else {
            return Ok(None);
        };
        let c = self.calls.remove(pos);
        let arguments = if c.input.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&c.input).map_err(|_| AiError::BadResponse)?
        };
        Ok(Some(ChatEvent::ToolCall(ToolCall {
            id: Some(c.id),
            name: c.name,
            arguments,
        })))
    }
}

impl Parse for StreamEvents {
    type Item = ChatEvent;

    fn line(&mut self, line: &str) -> Result<Step<ChatEvent>, AiError> {
        // `event:` lines repeat the data's `type`; only `data:` is read.
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(Step::Items(Vec::new()));
        };
        let event: Event = serde_json::from_str(data.trim()).map_err(|_| AiError::BadResponse)?;
        let mut items = Vec::new();
        match event.kind.as_str() {
            "content_block_start" => {
                if let Some(b) = event.content_block.filter(|b| b.kind == "tool_use") {
                    if self.calls.len() >= MAX_CALLS {
                        return Err(AiError::BadResponse);
                    }
                    self.calls.push(PendingCall {
                        index: event.index,
                        id: b.id.unwrap_or_default(),
                        name: b.name.unwrap_or_default(),
                        input: String::new(),
                    });
                }
            }
            "content_block_delta" => {
                let Some(d) = event.delta else {
                    return Err(AiError::BadResponse);
                };
                match d.kind.as_str() {
                    "text_delta" => {
                        if let Some(t) = d.text.filter(|t| !t.is_empty()) {
                            items.push(ChatEvent::Token(t));
                        }
                    }
                    "input_json_delta" => {
                        let call = self
                            .calls
                            .iter_mut()
                            .find(|c| c.index == event.index)
                            .ok_or(AiError::BadResponse)?;
                        call.input.push_str(d.partial_json.as_deref().unwrap_or(""));
                    }
                    // Thinking, signatures and kinds added later: not shown.
                    _ => {}
                }
            }
            "content_block_stop" => items.extend(self.close(event.index)?),
            "message_stop" => return Ok(Step::Done),
            "error" => return Err(stream_error(event.error)),
            // message_start, message_delta, ping and later kinds.
            _ => {}
        }
        Ok(Step::Items(items))
    }

    fn finish(&mut self) -> Result<Vec<ChatEvent>, AiError> {
        let open: Vec<usize> = self.calls.iter().map(|c| c.index).collect();
        let mut items = Vec::new();
        for index in open {
            items.extend(self.close(index)?);
        }
        Ok(items)
    }
}

fn tools_json(tools: &[ToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect(),
    )
}

/// Appends `content` as a `role` message, merging it into the previous
/// message of the same role (tool results of one turn share a message).
fn push(messages: &mut Vec<Value>, role: &str, content: Value) {
    if let Some(last) = messages.last_mut()
        && last["role"] == role
    {
        let blocks = |v: Value| match v {
            Value::String(text) => vec![json!({ "type": "text", "text": text })],
            Value::Array(blocks) => blocks,
            other => vec![other],
        };
        let mut merged = blocks(last["content"].take());
        merged.extend(blocks(content));
        last["content"] = Value::Array(merged);
        return;
    }
    messages.push(json!({ "role": role, "content": content }));
}

/// The `system` text and the `messages` array of a conversation.
fn turns_json(turns: &[TurnMessage]) -> (String, Vec<Value>) {
    let mut system = Vec::new();
    let mut messages = Vec::new();
    for m in turns {
        match m {
            TurnMessage::System(c) => system.push(c.as_str()),
            TurnMessage::User(c) => push(&mut messages, "user", c.as_str().into()),
            TurnMessage::Assistant { content, calls } if calls.is_empty() => {
                push(&mut messages, "assistant", content.as_str().into())
            }
            TurnMessage::Assistant { content, calls } => {
                let mut blocks = Vec::new();
                if !content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": content }));
                }
                blocks.extend(calls.iter().map(|c| {
                    json!({
                        "type": "tool_use",
                        "id": c.id.clone().unwrap_or_else(|| c.name.clone()),
                        "name": c.name,
                        "input": c.arguments,
                    })
                }));
                push(&mut messages, "assistant", Value::Array(blocks));
            }
            TurnMessage::Tool {
                call_id,
                name,
                content,
            } => push(
                &mut messages,
                "user",
                json!([{
                    "type": "tool_result",
                    "tool_use_id": call_id.clone().unwrap_or_else(|| name.clone()),
                    "content": content,
                }]),
            ),
        }
    }
    (system.join("\n\n"), messages)
}

fn body(model: &str, turns: &[TurnMessage], tools: &[ToolSpec], no_calls: bool) -> Value {
    let (system, messages) = turns_json(turns);
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "messages": messages,
        "stream": true,
    });
    if !system.is_empty() {
        body["system"] = system.into();
    }
    if !tools.is_empty() {
        body["tools"] = tools_json(tools);
        if no_calls {
            body["tool_choice"] = json!({ "type": "none" });
        }
    }
    body
}

impl Anthropic {
    async fn stream(
        &self,
        model: &str,
        turns: &[TurnMessage],
        tools: &[ToolSpec],
        no_calls: bool,
    ) -> Result<Events, AiError> {
        self.http.ready()?;
        let resp = http::send(
            self.http
                .post("/messages", &body(model, turns, tools, no_calls), false),
            Some(model),
        )
        .await?;
        Ok(http::parsed(
            resp,
            &self.http.limits,
            StreamEvents::default(),
        ))
    }
}

impl AiClient for Anthropic {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async move {
            self.http.ready()?;
            let resp = http::send(self.http.get(MODELS_PAGE), None).await?;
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
            let turns: Vec<TurnMessage> = request
                .messages
                .into_iter()
                .map(|m| match m.role {
                    Role::System => TurnMessage::System(m.content),
                    Role::User => TurnMessage::User(m.content),
                    Role::Assistant => TurnMessage::Assistant {
                        content: m.content,
                        calls: Vec::new(),
                    },
                })
                .collect();
            let events = self.stream(&request.model, &turns, &[], false).await?;
            let tokens: Tokens = Box::pin(futures::StreamExt::filter_map(events, |e| async {
                match e {
                    Ok(ChatEvent::Token(t)) => Some(Ok(t)),
                    Ok(ChatEvent::ToolCall(_)) => None,
                    Err(e) => Some(Err(e)),
                }
            }));
            Ok(tokens)
        }
        .boxed()
    }

    fn chat_with_tools(&self, request: ToolChatRequest) -> BoxFuture<'_, Result<Events, AiError>> {
        async move {
            self.stream(
                &request.model,
                &request.messages,
                &request.tools,
                request.no_calls,
            )
            .await
        }
        .boxed()
    }

    fn embed(
        &self,
        _model: &str,
        _inputs: Vec<String>,
    ) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        Box::pin(async { Err(AiError::BadResponse) })
    }
}
