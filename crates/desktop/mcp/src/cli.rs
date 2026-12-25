//! The shell adapter for the MCP tools. clap subcommands are built from the
//! tool registry and each tool's JSON schema, then the running app is called as
//! an ordinary MCP client over the same authenticated IPC as `parla mcp`.

use std::collections::HashMap;
use std::ffi::OsString;

use clap::builder::PossibleValuesParser;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, value_parser};
use rmcp::ServiceExt;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation, Tool,
};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::ipc::IpcError;
use crate::registry::{self, ToolSpec};

/// One parsed tool invocation.
#[derive(Clone, Debug)]
pub struct Invocation {
    pub tool: String,
    pub arguments: Map<String, Value>,
    pub json: bool,
    infer_workspace: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    String,
    Integer,
    Boolean,
}

fn kind(property: &Value) -> Kind {
    let is = |name: &str| match property.get("type") {
        Some(Value::String(kind)) => kind == name,
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == name),
        _ => false,
    };
    if is("boolean") {
        Kind::Boolean
    } else if is("integer") {
        Kind::Integer
    } else {
        Kind::String
    }
}

fn typed(arg: Arg, kind: Kind) -> Arg {
    match kind {
        Kind::String => arg,
        Kind::Integer => arg.value_parser(value_parser!(u64)),
        Kind::Boolean => arg.action(ArgAction::SetTrue),
    }
}

/// A tool's command name: its MCP name with hyphens.
pub(crate) fn command_name(tool: &str) -> String {
    tool.replace('_', "-")
}

/// `text` with the tool names written as commands.
fn as_commands(text: &str) -> String {
    registry::TOOLS.iter().fold(text.to_string(), |text, spec| {
        text.replace(spec.name, &command_name(spec.name))
    })
}

/// The id of the positional form of `field`; its `--` form has the field's
/// own name.
fn position_id(field: &str) -> String {
    format!("@{field}")
}

fn properties(tool: &Tool) -> impl Iterator<Item = (&String, &Value)> {
    tool.input_schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
}

fn is_required(tool: &Tool, field: &str) -> bool {
    tool.input_schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|required| required.iter().any(|name| name == field))
}

/// The values a string field is limited to, from its schema or the definition
/// it refers to.
fn choices(tool: &Tool, property: &Value) -> Vec<String> {
    let any_of = property.get("anyOf").and_then(Value::as_array);
    std::iter::once(property)
        .chain(any_of.into_iter().flatten())
        .filter_map(|schema| match schema.get("$ref").and_then(Value::as_str) {
            Some(path) => tool
                .input_schema
                .get("$defs")?
                .get(path.rsplit('/').next()?),
            None => Some(schema),
        })
        .filter_map(|schema| schema.get("enum")?.as_array())
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}

fn subcommand(spec: &ToolSpec, tool: &Tool) -> clap::Command {
    let mut command = clap::Command::new(command_name(spec.name))
        // The MCP name stays accepted, for scripts written before.
        .alias(spec.name)
        .about(spec.description)
        .visible_aliases(spec.aliases.iter().copied())
        .after_help(format!("Examples:\n  {}", spec.examples.join("\n  ")));
    for (field, property) in properties(tool) {
        let kind = kind(property);
        let choices = choices(tool, property);
        let limit = |arg: Arg| match choices.is_empty() {
            true => arg,
            false => arg.value_parser(PossibleValuesParser::new(choices.clone())),
        };
        let mut help = as_commands(property["description"].as_str().unwrap_or_default());
        let name = field.replace('_', "-");
        if matches!(kind, Kind::Boolean) && help.contains("(default true)") {
            help.push_str(&format!(" Turn off with --{name}=false."));
        }
        let position = spec.positional.iter().position(|p| p == field);
        let mut option = limit(typed(Arg::new(field.clone()).long(name.clone()), kind))
            .value_name(name.to_uppercase())
            .help(help.clone());
        option = match kind {
            // A plain switch: clap names no value for it.
            Kind::Boolean => option.value_name(None::<&str>),
            Kind::String => option.allow_hyphen_values(true),
            Kind::Integer => option,
        };
        // `workspace` may be left out: `call` infers it. Positional fields are
        // listed once in the help, in their positional form.
        if let Some(index) = position {
            option = option.hide(true);
            // Required unless its option form, which it conflicts with, is
            // given: clap waives a requirement that a present argument
            // conflicts with, and shows the value as required in the usage.
            let argument = limit(typed(Arg::new(position_id(field)).index(index + 1), kind))
                .value_name(name.to_uppercase())
                .help(help)
                .conflicts_with(field.clone())
                .required(is_required(tool, field));
            command = command.arg(argument);
        } else if is_required(tool, field) && field != "workspace" {
            option = option.required(true);
        }
        command = command.arg(option);
    }
    command
}

/// The `parla` command line: one subcommand per tool.
pub fn app() -> clap::Command {
    let mut app = clap::Command::new("parla")
        .bin_name("parla")
        .no_binary_name(true)
        .about(registry::INSTRUCTIONS)
        .version(env!("CARGO_PKG_VERSION"))
        .subcommand_required(true)
        .arg(
            Arg::new("json")
                .long("json")
                .global(true)
                .action(ArgAction::SetTrue)
                .help("Print the structured tool result"),
        );
    for (spec, tool) in registry::TOOLS.iter().zip(crate::server::tools()) {
        app = app.subcommand(subcommand(spec, &tool));
    }
    app
}

/// Whether the arguments are for the command line rather than the desktop app:
/// a tool command or a request for help, optionally after `--json`.
fn is_cli<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> bool {
    args.iter()
        .map(AsRef::as_ref)
        .find(|arg| *arg != "--json")
        .and_then(|arg| arg.to_str())
        .is_some_and(|first| {
            matches!(first, "-h" | "--help" | "help" | "-V" | "--version")
                || registry::TOOLS.iter().any(|spec| {
                    spec.name == first
                        || command_name(spec.name) == first
                        || spec.aliases.contains(&first)
                })
        })
}

/// Takes `--switch=true|false` out of `args`: clap's switches take no value,
/// and these keep turning a switch off.
fn take_switch_values(args: &[String]) -> (Vec<String>, HashMap<String, bool>) {
    let names: Vec<String> = crate::server::tools()
        .iter()
        .flat_map(|tool| {
            properties(tool)
                .filter(|(_, property)| matches!(kind(property), Kind::Boolean))
                .map(|(field, _)| field.clone())
                .collect::<Vec<_>>()
        })
        .collect();
    let mut values = HashMap::new();
    let mut literal = false;
    let mut kept = Vec::with_capacity(args.len());
    for arg in args {
        literal |= arg == "--";
        let switch = arg
            .strip_prefix("--")
            .filter(|_| !literal)
            .and_then(|arg| arg.split_once('='))
            .and_then(|(flag, value)| {
                let field = flag.replace('-', "_");
                Some((field, value.parse::<bool>().ok()?))
            })
            .filter(|(field, _)| names.contains(field));
        match switch {
            Some((field, value)) => {
                values.insert(field, value);
            }
            None => kept.push(arg.clone()),
        }
    }
    (kept, values)
}

fn value(matches: &ArgMatches, id: &str, kind: Kind) -> Option<Value> {
    match kind {
        Kind::String => matches.get_one::<String>(id).cloned().map(Value::String),
        Kind::Integer => matches.get_one::<u64>(id).map(|n| Value::from(*n)),
        Kind::Boolean => matches.get_one::<bool>(id).map(|b| Value::Bool(*b)),
    }
}

/// Parses arguments after the executable name. `Ok(None)` means they are not
/// for the command line and the desktop app should start normally. A help
/// request is an error of kind [`ErrorKind::DisplayHelp`], as clap reports it.
pub fn parse(args: &[String]) -> Result<Option<Invocation>, clap::Error> {
    if !is_cli(args) {
        return Ok(None);
    }
    let mut app = app();
    let (args, switches) = take_switch_values(args);
    let matches = app.try_get_matches_from_mut(args)?;
    let Some((name, matches)) = matches.subcommand() else {
        return Err(app.error(ErrorKind::MissingSubcommand, "a command is required"));
    };
    let spec = registry::TOOLS
        .iter()
        .find(|spec| command_name(spec.name) == name)
        .expect("every subcommand is a tool");
    let tool = crate::server::tools()
        .into_iter()
        .find(|tool| tool.name == spec.name)
        .expect("every subcommand is a tool");
    let mut arguments = Map::new();
    for (field, property) in properties(&tool) {
        let kind = kind(property);
        let given = value(matches, field, kind).or_else(|| {
            spec.positional
                .contains(&field.as_str())
                .then(|| value(matches, &position_id(field), kind))
                .flatten()
        });
        // An unset switch reads as false; leave the tool's default alone.
        let given = match kind {
            Kind::Boolean => switches
                .get(field)
                .copied()
                .map(Value::Bool)
                .or_else(|| given.filter(|value| value == &Value::Bool(true))),
            _ => given,
        };
        if let Some(given) = given {
            arguments.insert(field.clone(), given);
        }
    }
    // Which of these a status needs is not in the schema, so say it here,
    // before anything else can fail.
    if spec.name == "set_status"
        && !arguments.contains_key("text")
        && !arguments.contains_key("emoji")
        && arguments.get("clear") != Some(&Value::Bool(true))
    {
        return Err(app
            .find_subcommand_mut(name)
            .expect("the subcommand that matched")
            .error(
                ErrorKind::MissingRequiredArgument,
                "give a status text, --emoji or --clear",
            ));
    }
    let infer_workspace = is_required(&tool, "workspace") && !arguments.contains_key("workspace");
    Ok(Some(Invocation {
        tool: spec.name.to_string(),
        arguments,
        json: matches.get_flag("json"),
        infer_workspace,
    }))
}

/// A transport or protocol failure. Tool failures are returned normally as a
/// [`CallToolResult`] with `is_error` set, just as MCP reports them.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct CliError(String);

/// Calls one tool over `stream`, inferring the workspace only when the tool
/// requires it and exactly one shared workspace is ready.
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
        // One that is signed out or not running does not make the choice
        // ambiguous.
        let ready: Vec<Value> = workspaces
            .iter()
            .filter(|w| w["state"] == "ready")
            .cloned()
            .collect();
        let candidates = if ready.is_empty() { workspaces } else { ready };
        let [workspace] = candidates.as_slice() else {
            return Err(CliError(
                "more than one or no workspace is shared; pass --workspace with a key from `parla list-workspaces`"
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

fn connection_error(error: &IpcError) -> String {
    match error {
        IpcError::McpOff => {
            "Parla's local server is off. Turn it on in Settings, External AI integrations."
                .to_string()
        }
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

/// Dispatches a tool command or a help request. `None` leaves every other
/// invocation on the normal desktop startup path.
pub fn dispatch(args: Vec<OsString>) -> Option<u8> {
    if !is_cli(&args) {
        return None;
    }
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
    match parse(&args) {
        Ok(Some(invocation)) => Some(run(invocation)),
        Ok(None) => None,
        Err(error) => {
            // Help goes to stdout, usage errors to stderr.
            let _ = error.print();
            Some(u8::try_from(error.exit_code()).unwrap_or(2))
        }
    }
}
