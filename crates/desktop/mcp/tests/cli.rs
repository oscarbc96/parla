//! The shell adapter drives the same MCP tools over the same transport. These
//! tests compare it with a direct MCP client against one FakeProvider world.

use std::sync::{Arc, Mutex};

use clap::error::ErrorKind;
use domain::test_support::{cid, conv};
use futures::future::{BoxFuture, ready};
use mcp::confirm::{Confirmation, Confirmer, WriteRequest};
use rmcp::ServiceExt;
use rmcp::model::{ClientCapabilities, ClientConfig, Implementation};
use serde_json::{Value, json};
use store::{AppStore, AuditQuery};

use crate::common::*;

fn command(args: &[&str]) -> mcp::cli::Invocation {
    let args = args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    mcp::cli::parse(&args).unwrap().expect("a CLI command")
}

#[test]
fn every_backend_tool_has_a_cli_command() {
    for tool in mcp::server::tools() {
        assert!(
            mcp::cli::app()
                .find_subcommand(tool.name.as_ref())
                .is_some(),
            "backend tool {} has no CLI command",
            tool.name
        );
    }
}

/// `(tool, MCP arguments, CLI arguments after the tool name)`. Write calls are
/// valid but writes are off, which makes their results deterministic. The
/// separate write test below covers a successful, confirmed CLI write.
fn examples() -> Vec<(&'static str, Value, Vec<&'static str>)> {
    vec![
        ("list_workspaces", json!({}), vec![]),
        (
            "list_channels",
            json!({"workspace": "fake/W1"}),
            vec!["--workspace", "fake/W1"],
        ),
        (
            "get_unreads",
            json!({"workspace": "fake/W1"}),
            vec!["--workspace", "fake/W1"],
        ),
        (
            "read_channel",
            json!({"workspace": "fake/W1", "conversation": "C1"}),
            vec!["C1", "--workspace", "fake/W1"],
        ),
        (
            "read_thread",
            json!({"workspace": "fake/W1", "conversation": "C1", "ts": "0.000100"}),
            vec!["C1", "0.000100", "--workspace", "fake/W1"],
        ),
        ("search_messages", json!({"query": "hello"}), vec!["hello"]),
        (
            "get_user",
            json!({"workspace": "fake/W1", "user": "U2"}),
            vec!["U2", "--workspace", "fake/W1"],
        ),
        (
            "search_users",
            json!({"workspace": "fake/W1", "query": "Alice"}),
            vec!["Alice", "--workspace", "fake/W1"],
        ),
        (
            "list_scheduled",
            json!({"workspace": "fake/W1"}),
            vec!["--workspace", "fake/W1"],
        ),
        (
            "send_message",
            json!({"workspace": "fake/W1", "conversation": "C1", "text": "hello"}),
            vec!["C1", "hello", "--workspace", "fake/W1"],
        ),
        (
            "schedule_message",
            json!({"workspace": "fake/W1", "conversation": "C1", "text": "hello", "at": "2030-01-31T09:00:00+01:00"}),
            vec![
                "C1",
                "2030-01-31T09:00:00+01:00",
                "hello",
                "--workspace",
                "fake/W1",
            ],
        ),
        (
            "add_reaction",
            json!({"workspace": "fake/W1", "conversation": "C1", "ts": "0.000100", "emoji": "tada"}),
            vec!["C1", "0.000100", "tada", "--workspace", "fake/W1"],
        ),
        (
            "set_status",
            json!({"workspace": "fake/W1", "text": "lunch"}),
            vec!["lunch", "--workspace", "fake/W1"],
        ),
    ]
}

#[tokio::test]
async fn every_tool_matches_through_mcp_and_cli() {
    let examples = examples();
    assert_eq!(examples.len(), mcp::server::tools().len());
    for (tool, mcp_args, cli_args) in examples {
        // A fresh world keeps the two write calls below the shared burst cap;
        // this test compares adapters, not rate limiting.
        let p = provider("W1");
        p.add_conversation(conv("C1", "general"));
        p.add_messages(&cid("C1"), vec![text_msg("C1", 1, "hello")]);
        let mut w = World::new(Lifecycle::Initialize, vec![p], &["W1"]).await;
        w.warm().await;
        let expected = w.client.call(tool, mcp_args).await;
        let mut full_args = vec![tool];
        full_args.extend(cli_args);
        let invocation = command(&full_args);
        assert_eq!(invocation.tool, tool);
        let actual = mcp::cli::call(w.cli_stream().await, &invocation)
            .await
            .unwrap();
        let actual = serde_json::to_value(actual).unwrap();
        assert_eq!(
            actual["isError"], expected["isError"],
            "{tool}: error status differs"
        );
        assert_eq!(
            actual["structuredContent"], expected["structuredContent"],
            "{tool}: result differs"
        );
    }
}

#[derive(Clone, Default)]
struct AllowAndRecord(Arc<Mutex<Vec<WriteRequest>>>);

impl Confirmer for AllowAndRecord {
    fn confirm(&self, req: WriteRequest) -> BoxFuture<'static, Confirmation> {
        self.0.lock().unwrap().push(req);
        Box::pin(ready(Confirmation::Approved))
    }
}

#[tokio::test]
async fn cli_write_uses_the_same_confirmation_and_audit_as_mcp() {
    let p = provider("W1");
    p.add_conversation(conv("C1", "general"));
    let confirmer = AllowAndRecord::default();
    let prompts = confirmer.0.clone();
    let mut w = World::build(
        Lifecycle::Initialize,
        vec![p],
        &["W1"],
        Arc::new(confirmer),
        None,
    )
    .await;
    w.settings
        .0
        .lock()
        .unwrap()
        .workspaces
        .get_mut(&ws("W1").to_string())
        .unwrap()
        .allow_writes = true;
    w.settings
        .0
        .lock()
        .unwrap()
        .workspaces
        .get_mut(&ws("W1").to_string())
        .unwrap()
        .confirm_writes = true;

    let args = json!({"workspace": "fake/W1", "conversation": "C1", "text": "hello"});
    let mcp_result = w.client.call("send_message", args).await;
    payload(&mcp_result);
    let invocation = command(&["send_message", "C1", "hello", "--workspace", "fake/W1"]);
    let cli_result = mcp::cli::call(w.cli_stream().await, &invocation)
        .await
        .unwrap();
    assert_ne!(cli_result.is_error, Some(true));

    let client_name = format!("parla-cli {}", env!("CARGO_PKG_VERSION"));
    {
        let prompts = prompts.lock().unwrap();
        assert_eq!(prompts.len(), 2, "both adapters asked once");
        assert_eq!(prompts[0].workspace.key, prompts[1].workspace.key);
        assert_eq!(prompts[0].action, prompts[1].action);
        assert_eq!(prompts[1].client.name.as_ref(), client_name);
    }

    w.auditor.flush().await;
    let rows = w
        .audit_store
        .audit_page(AuditQuery {
            limit: 2,
            ..AuditQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    let (cli, direct) = (&rows[0].entry, &rows[1].entry);
    assert_eq!(cli.client.as_ref(), client_name);
    assert_eq!(cli.tool, direct.tool);
    assert_eq!(cli.workspace, direct.workspace);
    assert_eq!(cli.target, direct.target);
    assert_eq!(cli.outcome, direct.outcome);
    assert_eq!(cli.decision, direct.decision);
    assert_eq!(cli.content, direct.content);
}

#[test]
fn short_commands_and_json_output_are_supported() {
    let search = command(&["search", "hello", "--json"]);
    assert_eq!(search.tool, "search_messages");
    assert!(search.json);
    let read = command(&["read", "C1", "--workspace", "fake/W1"]);
    assert_eq!(read.tool, "read_channel");
    let duplicate = mcp::cli::parse(&[
        "read_channel".into(),
        "C1".into(),
        "--conversation".into(),
        "C2".into(),
        "--workspace".into(),
        "fake/W1".into(),
    ])
    .unwrap_err();
    assert_eq!(duplicate.kind(), ErrorKind::ArgumentConflict, "{duplicate}");
    assert_eq!(
        mcp::cli::human_text(&json!({"workspaces": [{"workspace": "fake/W1"}]})),
        "workspaces:\n  - workspace: fake/W1"
    );
}

#[test]
fn help_and_tool_descriptions_are_one_text() {
    let mut app = mcp::cli::app();
    let instructions = mcp::server::INSTRUCTIONS;
    assert_eq!(app.get_about().unwrap().to_string(), instructions);
    let overall = app.render_help().to_string();
    assert!(overall.contains(instructions), "{overall}");
    for tool in mcp::server::tools() {
        let description = tool.description.as_deref().unwrap();
        assert!(overall.contains(description), "{}: {overall}", tool.name);
        let command = app.find_subcommand_mut(tool.name.as_ref()).unwrap();
        assert_eq!(command.get_about().unwrap().to_string(), description);
        let help = command.render_help().to_string();
        assert!(help.contains(description), "{}: {help}", tool.name);
        let properties = tool.input_schema.get("properties");
        for (field, property) in properties.and_then(Value::as_object).into_iter().flatten() {
            let arg = command
                .get_arguments()
                .find(|arg| arg.get_id() == field.as_str())
                .unwrap_or_else(|| panic!("{}: no argument {field}", tool.name));
            // The CLI writes the tool names as commands and says how to turn
            // off a switch that is on by default.
            let mut expected = property["description"].as_str().map(|text| {
                mcp::server::tools()
                    .iter()
                    .fold(text.to_string(), |text, tool| {
                        text.replace(tool.name.as_ref(), &kebab(&tool.name))
                    })
            });
            if let Some(expected) = &mut expected
                && field == "remote"
            {
                expected.push_str(" Turn off with --remote=false.");
            }
            assert_eq!(
                arg.get_help().map(ToString::to_string),
                expected,
                "{}: {field}",
                tool.name
            );
        }
    }
}

#[tokio::test]
async fn the_server_instructions_are_the_help_text() {
    let w = World::new(Lifecycle::Initialize, vec![provider("W1")], &["W1"]).await;
    let client = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("test", "0"),
    )
    .serve(w.cli_stream().await)
    .await
    .unwrap();
    let served = client.peer_info().unwrap().instructions.clone().unwrap();
    assert_eq!(served, mcp::cli::app().get_about().unwrap().to_string());
}

#[test]
fn help_is_answered_by_the_cli_and_app_flags_are_not() {
    for args in [
        &["--help"][..],
        &["-h"],
        &["help"],
        &["help", "read"],
        &["read", "--help"],
    ] {
        let args = args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let help = mcp::cli::parse(&args).unwrap_err();
        assert_eq!(help.kind(), ErrorKind::DisplayHelp, "{args:?}");
    }
    for args in [&[][..], &["--hidden"], &["--headless"]] {
        let args = args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(mcp::cli::parse(&args).unwrap().is_none(), "{args:?}");
    }
}

#[test]
fn booleans_and_hyphen_values_parse_as_options() {
    let search = command(&["search", "hello", "--remote=false", "--limit", "3"]);
    assert_eq!(
        Value::Object(search.arguments),
        json!({"query": "hello", "remote": false, "limit": 3})
    );
    let unread = command(&["list_channels", "--unread-only"]);
    assert_eq!(
        Value::Object(unread.arguments),
        json!({"unread_only": true})
    );
    let send = command(&["send_message", "C1", "--text", "- item"]);
    assert_eq!(
        Value::Object(send.arguments),
        json!({"conversation": "C1", "text": "- item"})
    );
}

fn kebab(name: &str) -> String {
    name.replace('_', "-")
}

#[test]
fn commands_are_kebab_case_and_snake_case_is_a_hidden_alias() {
    let help = mcp::cli::app().render_long_help().to_string();
    for tool in mcp::server::tools() {
        let name = tool.name.as_ref();
        assert!(
            name == kebab(name) || !help.contains(name),
            "{name}: {help}"
        );
        assert!(help.contains(&kebab(name)), "{name}: {help}");
        assert_eq!(
            mcp::cli::app().find_subcommand(name).unwrap().get_name(),
            kebab(name)
        );
    }
    for name in ["list-workspaces", "list_workspaces"] {
        assert_eq!(command(&[name]).tool, "list_workspaces");
        let error = mcp::cli::parse(&[name.to_string(), "--help".to_string()]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
    }
}

#[test]
fn help_names_commands_in_kebab_case() {
    let mut app = mcp::cli::app();
    app.build();
    for tool in mcp::server::tools() {
        let command = app.find_subcommand_mut(tool.name.as_ref()).unwrap();
        let help = command.render_long_help().to_string();
        for other in mcp::server::tools() {
            let name = other.name.as_ref();
            assert!(name == kebab(name) || !help.contains(name), "{help}");
        }
    }
}

#[test]
fn version_is_printed() {
    for flag in ["--version", "-V"] {
        let error = mcp::cli::parse(&[flag.to_string()]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
        assert_eq!(
            error.to_string(),
            format!("parla {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn boolean_options_are_plain_switches() {
    let mut app = mcp::cli::app();
    app.build();
    let help = app
        .find_subcommand_mut("list-channels")
        .unwrap()
        .render_long_help()
        .to_string();
    assert!(help.contains("--unread-only\n"), "{help}");
    assert!(!help.contains("UNREAD-ONLY"), "{help}");
    let on = command(&["list-channels", "--unread-only"]);
    assert_eq!(on.arguments["unread_only"], json!(true));
    // A value with `=` still works, so a switch that is on by default can be turned off.
    let off = command(&["search", "hello", "--remote=false"]);
    assert_eq!(off.arguments["remote"], json!(false));
    let text = command(&["send-message", "C1", "--", "--remote=false"]);
    assert_eq!(text.arguments["text"], json!("--remote=false"));
}

#[tokio::test]
async fn a_signed_out_workspace_does_not_make_the_inferred_one_ambiguous() {
    let p = provider("W1");
    p.add_conversation(conv("C1", "general"));
    p.add_messages(&cid("C1"), vec![text_msg("C1", 1, "hello")]);
    let w = World::new(Lifecycle::Initialize, vec![p], &["W1", "W2"]).await;
    w.warm().await;
    w.backend.set_stopped(vec![mcp::backend::StoppedWorkspace {
        key: settings::WorkspaceKey::new("fake", "W2"),
        name: "W2".into(),
        provider_display: "Fake".into(),
        state: mcp::backend::WorkspaceState::SignedOut,
    }]);
    let result = mcp::cli::call(w.cli_stream().await, &command(&["read", "C1"]))
        .await
        .unwrap();
    let result = serde_json::to_value(result).unwrap();
    assert_ne!(result["isError"], json!(true), "{result}");
    assert!(result.to_string().contains("hello"), "{result}");
}

fn help_of(name: &str) -> String {
    let mut app = mcp::cli::app();
    app.build();
    let command = app.find_subcommand_mut(name).unwrap();
    command.render_long_help().to_string()
}

#[test]
fn help_shows_required_positionals_as_required() {
    for (command, usage) in [
        ("send-message", "[OPTIONS] <CONVERSATION> <TEXT>"),
        ("schedule-message", "[OPTIONS] <CONVERSATION> <AT> <TEXT>"),
        ("add-reaction", "[OPTIONS] <CONVERSATION> <TS> <EMOJI>"),
        ("read-thread", "[OPTIONS] <CONVERSATION> <TS>"),
        ("read-channel", "[OPTIONS] <CONVERSATION>"),
        ("search-messages", "[OPTIONS] <QUERY>"),
        ("set-status", "[OPTIONS] [TEXT]"),
    ] {
        let help = help_of(command);
        let line = help.lines().find(|line| line.starts_with("Usage:"));
        assert_eq!(
            line,
            Some(format!("Usage: parla {command} {usage}").as_str()),
            "{help}"
        );
    }
}

#[test]
fn a_required_positional_may_still_be_given_as_an_option() {
    let invocation = command(&["send-message", "--conversation", "C1", "--text", "hi"]);
    assert_eq!(invocation.arguments["conversation"], "C1");
    assert_eq!(invocation.arguments["text"], "hi");
    let args = ["send-message", "C1"].map(String::from);
    let error = mcp::cli::parse(&args).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
}

#[test]
fn list_channels_kind_lists_and_checks_its_values() {
    let help = help_of("list-channels");
    assert!(
        help.contains("[possible values: channel, private, dm, group]"),
        "{help}"
    );
    let invocation = command(&["list-channels", "--kind", "dm"]);
    assert_eq!(invocation.arguments["kind"], "dm");
    let args = ["list-channels", "--kind", "bogus"].map(String::from);
    let error = mcp::cli::parse(&args).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidValue);
}

#[test]
fn set_status_with_nothing_to_do_is_rejected_before_connecting() {
    for args in [
        vec!["set-status"],
        vec!["set-status", "--workspace", "fake/W1"],
        vec!["set-status", "--expires", "2030-01-02T09:00:00Z"],
        vec!["set_status", "--clear=false"],
    ] {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let error = mcp::cli::parse(&args).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument, "{args:?}");
        let message = error.to_string();
        assert!(
            message.contains("give a status text, --emoji or --clear"),
            "{message}"
        );
    }
    for args in [
        &["set-status", "lunch"][..],
        &["set-status", "--text", "lunch"],
        &["set-status", "--emoji", "tada"],
        &["set-status", "--clear"],
        &["set-status", "--clear=true"],
    ] {
        command(args);
    }
}
