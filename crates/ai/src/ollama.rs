//! The Ollama API: `GET /api/tags`, `POST /api/chat` (newline-delimited
//! JSON) and `POST /api/embed`.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde::Deserialize;

use crate::http::{self, Http, Line, Parse, Step};
use crate::tools::{ChatEvent, Events, ToolCall, ToolChatRequest, TurnMessage, tools_json};
use crate::{AiClient, AiError, ChatRequest, Model, Tokens};

pub(crate) struct Ollama {
    pub(crate) http: Http,
}

#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
}

#[derive(Deserialize)]
struct ChatLine {
    #[serde(default)]
    message: Option<ChatDelta>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct ChatDelta {
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<WireCall>,
}

#[derive(Deserialize)]
struct WireCall {
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    #[serde(default)]
    arguments: serde_json::Value,
}

/// The lines of an answer with tools: text and whole tool calls (Ollama
/// sends each call complete, in one line).
struct ToolLines;

impl Parse for ToolLines {
    type Item = ChatEvent;

    fn line(&mut self, line: &str) -> Result<Step<ChatEvent>, AiError> {
        if line.trim().is_empty() {
            return Ok(Step::Items(Vec::new()));
        }
        let parsed: ChatLine = serde_json::from_str(line).map_err(|_| AiError::BadResponse)?;
        if parsed.error.is_some() {
            return Err(AiError::BadResponse);
        }
        let mut items = Vec::new();
        if let Some(m) = parsed.message {
            if !m.content.is_empty() {
                items.push(ChatEvent::Token(m.content));
            }
            for c in m.tool_calls {
                items.push(ChatEvent::ToolCall(ToolCall {
                    id: None,
                    name: c.function.name,
                    arguments: match c.function.arguments {
                        serde_json::Value::Null => serde_json::json!({}),
                        v => v,
                    },
                }));
            }
        }
        if parsed.done {
            // The last line may still carry text or calls.
            return Ok(if items.is_empty() {
                Step::Done
            } else {
                Step::Items(items)
            });
        }
        Ok(Step::Items(items))
    }

    fn finish(&mut self) -> Result<Vec<ChatEvent>, AiError> {
        Ok(Vec::new())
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
            "content": content,
            "tool_calls": calls
                .iter()
                .map(|c| serde_json::json!({ "function": { "name": c.name, "arguments": c.arguments } }))
                .collect::<Vec<_>>(),
        }),
        TurnMessage::Tool { name, content, .. } => {
            serde_json::json!({ "role": "tool", "content": content, "tool_name": name })
        }
    }
}

#[derive(Deserialize)]
struct Embeddings {
    embeddings: Vec<Vec<f32>>,
}

fn chat_line(line: &str) -> Result<Line, AiError> {
    if line.trim().is_empty() {
        return Ok(Line::Skip);
    }
    let parsed: ChatLine = serde_json::from_str(line).map_err(|_| AiError::BadResponse)?;
    if parsed.error.is_some() {
        return Err(AiError::BadResponse);
    }
    if parsed.done {
        return Ok(Line::Done);
    }
    Ok(Line::Token(
        parsed.message.map(|m| m.content).unwrap_or_default(),
    ))
}

impl AiClient for Ollama {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async move {
            let resp = http::send(self.http.get("/api/tags"), None).await?;
            let tags: Tags = http::json(resp, self.http.limits.max_body_bytes).await?;
            Ok(tags
                .models
                .into_iter()
                .map(|t| Model { id: t.name })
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
            let body = serde_json::json!({
                "model": request.model,
                "messages": messages,
                "stream": true,
            });
            let resp = http::send(
                self.http.post("/api/chat", &body, false),
                Some(&request.model),
            )
            .await?;
            Ok(http::lines(resp, &self.http.limits, chat_line))
        }
        .boxed()
    }

    fn chat_with_tools(&self, request: ToolChatRequest) -> BoxFuture<'_, Result<Events, AiError>> {
        async move {
            let messages: Vec<_> = request.messages.iter().map(turn_json).collect();
            let mut body = serde_json::json!({
                "model": request.model,
                "messages": messages,
                "stream": true,
            });
            // No tool_choice here: the last turn after the cap just omits the tools.
            if !request.tools.is_empty() && !request.no_calls {
                body["tools"] = tools_json(&request.tools);
            }
            let resp = http::send(
                self.http.post("/api/chat", &body, false),
                Some(&request.model),
            )
            .await?;
            Ok(http::parsed(resp, &self.http.limits, ToolLines))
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
            let body = serde_json::json!({ "model": model, "input": inputs });
            let resp = http::send(self.http.post("/api/embed", &body, true), Some(&model)).await?;
            let out: Embeddings = http::json(resp, self.http.limits.max_body_bytes).await?;
            if out.embeddings.len() != inputs.len() {
                return Err(AiError::BadResponse);
            }
            Ok(out.embeddings)
        }
        .boxed()
    }
}
