//! Google's Gemini API at its official host: `GET /models`,
//! `POST /models/{model}:streamGenerateContent?alt=sse` and
//! `POST /models/{model}:batchEmbedContents`. The key goes only in the
//! `x-goog-api-key` header, never in the URL; without a key nothing is sent.
//! A model name is checked before it becomes part of a path.
//!
//! Function calls arrive whole. Gemini may attach a `thoughtSignature` to a
//! call that must be sent back with it on the next turn; it travels in
//! [`ToolCall::id`], the one opaque field a call carries.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{self, Http, Parse, Step};
use crate::tools::{ChatEvent, Events, ToolCall, ToolChatRequest, ToolSpec, TurnMessage};
use crate::{AiClient, AiError, ChatRequest, Model, Role, Tokens};

pub(crate) struct Google {
    pub(crate) http: Http,
}

/// Most models one list asks for (the API's page cap).
const MODELS_PAGE: &str = "/models?pageSize=1000";

/// Most tool calls one answer may carry.
const MAX_CALLS: usize = 16;

/// Most inputs one embeddings batch may carry (the API's cap).
const MAX_BATCH: usize = 100;

#[derive(Deserialize)]
struct Models {
    #[serde(default)]
    models: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    name: String,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    candidates: Vec<Candidate>,
}

#[derive(Deserialize)]
struct Candidate {
    #[serde(default)]
    content: Option<Content>,
}

#[derive(Deserialize)]
struct Content {
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thought: Option<bool>,
    #[serde(default)]
    function_call: Option<FunctionCall>,
    #[serde(default)]
    thought_signature: Option<String>,
}

#[derive(Deserialize)]
struct FunctionCall {
    name: String,
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Deserialize)]
struct Embeddings {
    #[serde(default)]
    embeddings: Vec<Embedding>,
}

#[derive(Deserialize)]
struct Embedding {
    values: Vec<f32>,
}

/// A model name safe to put in a path: letters, digits, `.`, `-` and `_`,
/// with an optional `models/` prefix dropped.
fn model_path(model: &str) -> Result<&str, AiError> {
    let name = model.strip_prefix("models/").unwrap_or(model);
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(name)
    } else {
        Err(AiError::ModelNotInstalled {
            model: model.to_owned(),
        })
    }
}

/// The events of a streamed answer: each `data:` line is a whole response
/// chunk; text parts stream, function calls come whole. Thought summaries
/// are not shown.
#[derive(Default)]
struct StreamEvents {
    calls: usize,
}

impl Parse for StreamEvents {
    type Item = ChatEvent;

    fn line(&mut self, line: &str) -> Result<Step<ChatEvent>, AiError> {
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(Step::Items(Vec::new()));
        };
        let chunk: Chunk = serde_json::from_str(data.trim()).map_err(|_| AiError::BadResponse)?;
        let mut items = Vec::new();
        let parts = chunk
            .candidates
            .into_iter()
            .take(1)
            .filter_map(|c| c.content)
            .flat_map(|c| c.parts);
        for part in parts {
            if let Some(call) = part.function_call {
                self.calls += 1;
                if self.calls > MAX_CALLS {
                    return Err(AiError::BadResponse);
                }
                items.push(ChatEvent::ToolCall(ToolCall {
                    id: part.thought_signature,
                    name: call.name,
                    arguments: call.args.unwrap_or_else(|| json!({})),
                }));
            } else if let Some(t) = part.text.filter(|t| !t.is_empty())
                && part.thought != Some(true)
            {
                items.push(ChatEvent::Token(t));
            }
        }
        Ok(Step::Items(items))
    }

    fn finish(&mut self) -> Result<Vec<ChatEvent>, AiError> {
        Ok(Vec::new())
    }
}

fn tools_json(tools: &[ToolSpec]) -> Value {
    json!([{
        "functionDeclarations": tools
            .iter()
            .map(|t| json!({
                "name": t.name,
                "description": t.description,
                "parametersJsonSchema": t.parameters,
            }))
            .collect::<Vec<_>>(),
    }])
}

/// Appends `parts` as a `role` turn, merging into the previous turn of the
/// same role (the results of one turn's calls share a turn).
fn push(contents: &mut Vec<Value>, role: &str, parts: Vec<Value>) {
    if let Some(last) = contents.last_mut()
        && last["role"] == role
        && let Some(existing) = last["parts"].as_array_mut()
    {
        existing.extend(parts);
        return;
    }
    contents.push(json!({ "role": role, "parts": parts }));
}

/// The system instruction text and the `contents` array of a conversation.
fn turns_json(turns: &[TurnMessage]) -> (String, Vec<Value>) {
    let mut system = Vec::new();
    let mut contents = Vec::new();
    for m in turns {
        match m {
            TurnMessage::System(c) => system.push(c.as_str()),
            TurnMessage::User(c) => push(&mut contents, "user", vec![json!({ "text": c })]),
            TurnMessage::Assistant { content, calls } => {
                let mut parts = Vec::new();
                if !content.is_empty() {
                    parts.push(json!({ "text": content }));
                }
                for c in calls {
                    let mut part = json!({
                        "functionCall": { "name": c.name, "args": c.arguments },
                    });
                    if let Some(sig) = &c.id {
                        part["thoughtSignature"] = sig.clone().into();
                    }
                    parts.push(part);
                }
                if !parts.is_empty() {
                    push(&mut contents, "model", parts);
                }
            }
            TurnMessage::Tool { name, content, .. } => push(
                &mut contents,
                "user",
                vec![json!({
                    "functionResponse": { "name": name, "response": { "content": content } },
                })],
            ),
        }
    }
    (system.join("\n\n"), contents)
}

fn body(turns: &[TurnMessage], tools: &[ToolSpec], no_calls: bool) -> Value {
    let (system, contents) = turns_json(turns);
    let mut body = json!({ "contents": contents });
    if !system.is_empty() {
        body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
    }
    if !tools.is_empty() {
        body["tools"] = tools_json(tools);
        if no_calls {
            body["toolConfig"] = json!({ "functionCallingConfig": { "mode": "NONE" } });
        }
    }
    body
}

impl Google {
    async fn stream(
        &self,
        model: &str,
        turns: &[TurnMessage],
        tools: &[ToolSpec],
        no_calls: bool,
    ) -> Result<Events, AiError> {
        self.http.ready()?;
        let name = model_path(model)?;
        let path = ["/models/", name, ":streamGenerateContent?alt=sse"].concat();
        let resp = http::send(
            self.http.post(&path, &body(turns, tools, no_calls), false),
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

impl AiClient for Google {
    fn list_models(&self) -> BoxFuture<'_, Result<Vec<Model>, AiError>> {
        async move {
            self.http.ready()?;
            let resp = http::send(self.http.get(MODELS_PAGE), None).await?;
            let models: Models = http::json(resp, self.http.limits.max_body_bytes).await?;
            Ok(models
                .models
                .into_iter()
                .map(|m| Model {
                    id: m.name.strip_prefix("models/").unwrap_or(&m.name).to_owned(),
                })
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
        model: &str,
        inputs: Vec<String>,
    ) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        let model = model.to_owned();
        async move {
            self.http.ready()?;
            let name = model_path(&model)?.to_owned();
            let full = ["models/", &name].concat();
            let path = ["/models/", &name, ":batchEmbedContents"].concat();
            let mut out = Vec::with_capacity(inputs.len());
            for batch in inputs.chunks(MAX_BATCH) {
                let requests: Vec<_> = batch
                    .iter()
                    .map(|t| json!({ "model": full, "content": { "parts": [{ "text": t }] } }))
                    .collect();
                let body = json!({ "requests": requests });
                let resp = http::send(self.http.post(&path, &body, true), Some(&model)).await?;
                let got: Embeddings = http::json(resp, self.http.limits.max_body_bytes).await?;
                if got.embeddings.len() != batch.len() {
                    return Err(AiError::BadResponse);
                }
                out.extend(got.embeddings.into_iter().map(|e| e.values));
            }
            Ok(out)
        }
        .boxed()
    }
}
