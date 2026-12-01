//! The OpenAI-compatible API under the endpoint's version path:
//! `GET /models`, `POST /chat/completions` (server-sent events) and
//! `POST /embeddings`. LM Studio speaks it.

use futures::FutureExt as _;
use futures::future::BoxFuture;
use serde::Deserialize;

use crate::http::{self, Http, Line};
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

    fn embed(
        &self,
        model: &str,
        inputs: Vec<String>,
    ) -> BoxFuture<'_, Result<Vec<Vec<f32>>, AiError>> {
        let model = model.to_owned();
        async move {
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
