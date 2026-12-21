//! The shell adapter for the MCP tools. It parses command-line arguments with
//! each tool's own JSON schema, then calls the running app as an ordinary MCP
//! client over the same authenticated IPC as `parla mcp`.

use std::ffi::OsString;

use rmcp::ServiceExt;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::ipc::IpcError;

/// The command's positional arguments, in order. All other arguments, and all
/// optional values, come from the MCP tool's input schema.
pub struct Command {
    tool: &'static str,
    aliases: &'static [&'static str],
    positional: &'static [&'static str],
}

const COMMANDS: &[Command] = &[
    Command {
        tool: "list_workspaces",
        aliases: &[],
        positional: &[],
    },
    Command {
        tool: "list_channels",
        aliases: &[],
        positional: &[],
    },
    Command {
        tool: "get_unreads",
        aliases: &[],
        positional: &[],
    },
    Command {
        tool: "read_channel",
        aliases: &["read"],
        positional: &["conversation"],
    },
    Command {
        tool: "read_thread",
        aliases: &[],
        positional: &["conversation", "ts"],
    },
    Command {
        tool: "search_messages",
        aliases: &["search"],
        positional: &["query"],
    },
    Command {
        tool: "get_user",
        aliases: &[],
        positional: &["user"],
    },
    Command {
        tool: "search_users",
        aliases: &[],
        positional: &["query"],
    },
    Command {
        tool: "list_scheduled",
        aliases: &[],
        positional: &[],
    },
    Command {
        tool: "send_message",
        aliases: &[],
        positional: &["conversation", "text"],
    },
    Command {
        tool: "schedule_message",
        aliases: &[],
        positional: &["conversation", "at", "text"],
    },
    Command {
        tool: "add_reaction",
        aliases: &[],
        positional: &["conversation", "ts", "emoji"],
    },
    Command {
        tool: "set_status",
        aliases: &[],
        positional: &["text"],
    },
];

/// The CLI command registered for an MCP tool, if one exists.
pub fn command_for_tool(tool: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.tool == tool)
}

fn command_named(name: &str) -> Option<&'static Command> {
    COMMANDS
        .iter()
        .find(|command| command.tool == name || command.aliases.contains(&name))
}

/// One parsed tool invocation.
#[derive(Clone, Debug)]
pub struct Invocation {
    pub tool: String,
    pub arguments: Map<String, Value>,
    pub json: bool,
    infer_workspace: bool,
}

fn schema(command: &Command) -> serde_json::Map<String, Value> {
    let tool = crate::server::tools()
        .into_iter()
        .find(|tool| tool.name == command.tool)
        .expect("every CLI command names a backend tool");
    (*tool.input_schema).clone()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionKind {
    String,
    Integer,
    Boolean,
}

fn option_kind(schema: &Map<String, Value>, field: &str) -> Option<OptionKind> {
    let property = schema.get("properties")?.get(field)?;
    let boolean = match property.get("type") {
        Some(Value::String(kind)) => kind == "boolean",
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "boolean"),
        _ => false,
    };
    if boolean {
        return Some(OptionKind::Boolean);
    }
    let integer = match property.get("type") {
        Some(Value::String(kind)) => kind == "integer",
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "integer"),
        _ => false,
    };
    Some(if integer {
        OptionKind::Integer
    } else {
        OptionKind::String
    })
}

fn option_value(field: &str, text: &str, kind: OptionKind) -> Result<Value, String> {
    match kind {
        OptionKind::String => Ok(Value::String(text.to_string())),
        OptionKind::Integer => text
            .parse::<u64>()
            .map(|number| Value::Number(number.into()))
            .map_err(|_| {
                format!(
                    "--{} expects a non-negative integer",
                    field.replace('_', "-")
                )
            }),
        OptionKind::Boolean => text
            .parse::<bool>()
            .map(Value::Bool)
            .map_err(|_| format!("--{} expects true or false", field.replace('_', "-"))),
    }
}

/// Parses arguments after the executable name. `Ok(None)` means the first
/// argument is not a CLI command and the desktop app should start normally.
pub fn parse(args: &[String]) -> Result<Option<Invocation>, String> {
    let mut index = 0;
    let mut json = false;
    while args.get(index).is_some_and(|arg| arg == "--json") {
        json = true;
        index += 1;
    }
    let Some(name) = args.get(index) else {
        return Ok(None);
    };
    let Some(command) = command_named(name) else {
        return Ok(None);
    };
    index += 1;
    let schema = schema(command);
    let mut arguments = Map::new();
    let mut positional = Vec::new();
    let mut only_positional = false;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        if only_positional {
            positional.push(arg.clone());
            continue;
        }
        if arg == "--" {
            only_positional = true;
            continue;
        }
        if arg == "--json" {
            json = true;
            continue;
        }
        if let Some(option) = arg.strip_prefix("--") {
            let (option, inline) = option
                .split_once('=')
                .map_or((option, None), |(name, value)| (name, Some(value)));
            let field = option.replace('-', "_");
            let kind = option_kind(&schema, &field)
                .ok_or_else(|| format!("unknown option --{option} for {}", command.tool))?;
            let text = if kind == OptionKind::Boolean && inline.is_none() {
                "true"
            } else if let Some(value) = inline {
                value
            } else {
                let Some(value) = args.get(index) else {
                    return Err(format!("--{option} needs a value"));
                };
                index += 1;
                value
            };
            if arguments.contains_key(&field) {
                return Err(format!("argument {field} was given more than once"));
            }
            arguments.insert(field.clone(), option_value(&field, text, kind)?);
        } else {
            positional.push(arg.clone());
        }
    }
    if positional.len() > command.positional.len() {
        return Err(format!(
            "too many positional arguments for {}",
            command.tool
        ));
    }
    for (field, text) in command.positional.iter().zip(positional) {
        let kind = option_kind(&schema, field)
            .ok_or_else(|| format!("CLI positional {field} is not in the tool schema"))?;
        if arguments.contains_key(*field) {
            return Err(format!("argument {field} was given more than once"));
        }
        arguments.insert((*field).to_string(), option_value(field, &text, kind)?);
    }
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut infer_workspace = false;
    for field in required.iter().filter_map(Value::as_str) {
        if arguments.contains_key(field) {
            continue;
        }
        if field == "workspace" {
            infer_workspace = true;
        } else {
            return Err(format!("missing required argument {field}"));
        }
    }
    Ok(Some(Invocation {
        tool: command.tool.to_string(),
        arguments,
        json,
        infer_workspace,
    }))
}

/// A transport or protocol failure. Tool failures are returned normally as a
/// [`CallToolResult`] with `is_error` set, just as MCP reports them.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct CliError(String);

/// Calls one tool over `stream`, inferring the workspace only when the tool
/// requires it and exactly one workspace is shared.
pub async fn call<S>(stream: S, invocation: &Invocation) -> Result<CallToolResult, CliError>
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let config = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("parla-cli", env!("CARGO_PKG_VERSION")),
    );
    let client = config
        .serve(stream)
        .await
        .map_err(|error| CliError(format!("could not initialize the Parla CLI: {error}")))?;
    let mut arguments = invocation.arguments.clone();
    if invocation.infer_workspace {
        let listed = client
            .call_tool(CallToolRequestParams::new("list_workspaces"))
            .await
            .map_err(|error| CliError(format!("could not list shared workspaces: {error}")))?;
        let value = serde_json::to_value(listed)
            .map_err(|error| CliError(format!("could not read the workspace list: {error}")))?;
        let workspaces = value["structuredContent"]["workspaces"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let [workspace] = workspaces.as_slice() else {
            return Err(CliError(
                "more than one or no workspace is shared; pass --workspace with a key from `parla list_workspaces`"
                    .to_string(),
            ));
        };
        let key = workspace["workspace"]
            .as_str()
            .ok_or_else(|| CliError("the app returned a workspace without a key".to_string()))?;
        arguments.insert("workspace".to_string(), Value::String(key.to_string()));
    }
    let result = client
        .call_tool(CallToolRequestParams::new(invocation.tool.clone()).with_arguments(arguments))
        .await
        .map_err(|error| CliError(format!("tool call failed: {error}")))?;
    let _ = client.cancel().await;
    Ok(result)
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
        Value::Null => Some("null".to_string()),
        Value::Array(items) if items.is_empty() => Some("[]".to_string()),
        Value::Object(fields) if fields.is_empty() => Some("{}".to_string()),
        _ => None,
    }
}

fn render(value: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    if let Some(text) = scalar(value) {
        out.push_str(&pad);
        out.push_str(&text);
        out.push('\n');
        return;
    }
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if let Some(text) = scalar(value) {
                    out.push_str(&format!("{pad}{key}: {text}\n"));
                } else {
                    out.push_str(&format!("{pad}{key}:\n"));
                    render(value, indent + 2, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(text) = scalar(item) {
                    out.push_str(&format!("{pad}- {text}\n"));
                } else {
                    let mut nested = String::new();
                    render(item, indent + 2, &mut nested);
                    let mut lines = nested.lines();
                    if let Some(first) = lines.next() {
                        out.push_str(&format!("{pad}- {}\n", first.trim_start()));
                        for line in lines {
                            out.push_str(line);
                            out.push('\n');
                        }
                    }
                }
            }
        }
        _ => unreachable!("scalars returned above"),
    }
}

/// The default shell representation of a structured tool result.
pub fn human_text(value: &Value) -> String {
    if let Some(error) = value.get("error")
        && let Some(message) = error.get("message").and_then(Value::as_str)
    {
        return match error.get("code").and_then(Value::as_str) {
            Some(code) => format!("{message} [{code}]"),
            None => message.to_string(),
        };
    }
    let mut out = String::new();
    render(value, 0, &mut out);
    out.trim_end().to_string()
}

fn result_value(result: &CallToolResult) -> Result<Value, CliError> {
    let value = serde_json::to_value(result)
        .map_err(|error| CliError(format!("could not format the tool result: {error}")))?;
    if !value["structuredContent"].is_null() {
        return Ok(value["structuredContent"].clone());
    }
    let text = value["content"][0]["text"].as_str().unwrap_or_default();
    Ok(serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string())))
}

fn usage(command: &Command) -> String {
    let mut out = format!("Usage: parla {}", command.tool);
    for field in command.positional {
        out.push_str(&format!(" <{field}>"));
    }
    out.push_str(" [--json] [OPTIONS]\n");
    if !command.aliases.is_empty() {
        out.push_str(&format!("Aliases: {}\n", command.aliases.join(", ")));
    }
    out.push_str("Options use the MCP tool argument names with hyphens, for example --workspace, --limit and --thread-ts.\n--json prints the structured tool result.");
    out
}

fn connection_error(error: &IpcError) -> String {
    match error {
        IpcError::McpOff => "Parla's MCP server is off. Turn it on in Settings, MCP.".to_string(),
        IpcError::NotFound | IpcError::Refused => {
            "Parla did not start or accept the local connection.".to_string()
        }
        _ => format!("could not reach Parla over its local connection: {error}"),
    }
}

fn run(invocation: Invocation) -> u8 {
    let path = settings::paths::mcp_socket_path();
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            eprintln!("could not start the Parla CLI: {error}");
            return 5;
        }
    };
    let code = rt.block_on(async {
        let stream = match crate::shim::connect_or_start(&path).await {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("{}", connection_error(&error));
                return 5;
            }
        };
        match call(stream, &invocation).await {
            Ok(result) => {
                let failed = result.is_error == Some(true);
                match result_value(&result) {
                    Ok(value) if invocation.json => {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&value).unwrap_or_default()
                        );
                    }
                    Ok(value) if failed => eprintln!("{}", human_text(&value)),
                    Ok(value) => println!("{}", human_text(&value)),
                    Err(error) => {
                        eprintln!("{error}");
                        return 5;
                    }
                }
                u8::from(failed)
            }
            Err(error) => {
                eprintln!("{error}");
                5
            }
        }
    });
    rt.shutdown_background();
    code
}

/// Dispatches a recognized tool command. `None` leaves every other invocation
/// on the normal desktop startup path.
pub fn dispatch(args: Vec<OsString>) -> Option<u8> {
    let command_index = usize::from(args.first().is_some_and(|arg| arg == "--json"));
    let command = args.get(command_index)?.to_str().and_then(command_named)?;
    let args = match args
        .into_iter()
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(args) => args,
        Err(_) => {
            eprintln!("Parla CLI arguments must be valid UTF-8");
            return Some(2);
        }
    };
    if args
        .iter()
        .skip(command_index + 1)
        .any(|arg| arg == "--help")
    {
        println!("{}", usage(command));
        return Some(0);
    }
    match parse(&args) {
        Ok(Some(invocation)) => Some(run(invocation)),
        Ok(None) => None,
        Err(error) => {
            eprintln!("{error}\n{}", usage(command));
            Some(2)
        }
    }
}
