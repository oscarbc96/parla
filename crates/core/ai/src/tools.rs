//! Native tool calling: the model is offered tools (name, description, JSON
//! Schema of the arguments) and may answer with calls instead of text; the
//! caller runs them and sends the results back in the next request. Both
//! wire formats carry it: Ollama's `tools` and the OpenAI-compatible
//! `tools`/`tool_calls`.

use futures::stream::BoxStream;
use serde_json::{Value, json};

use crate::AiError;

/// One tool the model may call.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments object.
    pub parameters: Value,
}

/// A call the model asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    /// The OpenAI-compatible call id, echoed with the result; Ollama has none.
    pub id: Option<String>,
    pub name: String,
    /// The arguments object (`{}` when the model sent none).
    pub arguments: Value,
}

/// One message of a conversation that may hold tool calls and results.
#[derive(Clone, Debug, PartialEq)]
pub enum TurnMessage {
    System(String),
    User(String),
    /// The model's turn: its text and the calls it asked for.
    Assistant {
        content: String,
        calls: Vec<ToolCall>,
    },
    /// The result of the call `call_id` (OpenAI-compatible) to `name`.
    Tool {
        call_id: Option<String>,
        name: String,
        content: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolChatRequest {
    pub model: String,
    pub messages: Vec<TurnMessage>,
    /// The tools the conversation uses. Providers that reject tool blocks in
    /// a request without tool definitions need these even when `no_calls`.
    pub tools: Vec<ToolSpec>,
    /// The model may not call a tool this turn (the answer turn after the
    /// tool-call cap). `tools` still describes the earlier tool messages.
    pub no_calls: bool,
}

/// What a streamed answer with tools carries.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatEvent {
    /// A piece of the answer text.
    Token(String),
    /// A complete tool call.
    ToolCall(ToolCall),
}

/// The events of an answer as they arrive. A failure mid-answer is the last item.
pub type Events = BoxStream<'static, Result<ChatEvent, AiError>>;

/// The `tools` array both wire formats take.
pub(crate) fn tools_json(tools: &[ToolSpec]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect(),
    )
}
