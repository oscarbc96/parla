//! Renderers, view events, message actions, `exec` and `ui` through the
//! host with a real guest (`plugins/client/examples/test-guests/views`): the guest
//! runs `echo` through `exec.run` and calls `ui`, the host checks every
//! call and every tree, and the scripted backend records what got through.

use crate::common;

use std::path::PathBuf;
use std::sync::Arc;

use client_plugin_host::backend::{ExecRequest, MemoryBackend, ToastKind, UiRequest};
use client_plugin_host::caps::Grant;
use client_plugin_host::engine::{PluginEngine, PluginInstance};
use client_plugin_host::guest::GuestError;
use client_plugin_host::manifest::Manifest;
use client_plugin_host::message_actions::message_action;
use client_plugin_host::renderer::{self, MIN_CACHE_SECONDS, Rendered, render};
use client_plugin_host::view::{InvokeContext, MessageRef};
use client_plugin_host::views::{view_event, view_event_within};
use client_plugin_view::{
    ButtonBlock, ButtonLook, FieldValue, Node, NodeKind, Span, ViewEvent, ViewTree,
};

const ECHO: &str = "/opt/tools/bin/echo";
const URL: &str = "https://code.example.test/o/r";

/// What the test guest's manifest declares.
#[derive(Clone, Copy)]
struct Caps {
    panel: bool,
    clipboard: bool,
    exec: bool,
    windows: bool,
}

const ALL: Caps = Caps {
    panel: true,
    clipboard: true,
    exec: true,
    windows: true,
};

fn manifest(caps: Caps) -> Arc<Manifest> {
    let exec = if caps.exec {
        "[[capabilities.exec]]\nprogram = \"echo\"\nallow = [[\"*\"]]\nwrite = [[\"post\", \"--body=**\"]]\n"
    } else {
        ""
    };
    common::manifest(&format!(
        r#"id = "views-test"
name = "Views"
version = "0.1.0"
api = "0.2"

[capabilities]
network = ["img.example.test"]
panel = {panel}
clipboard_write = {clipboard}
windows = {windows}

{exec}
[[renderers]]
id = "echo"
patterns = ["code.example.test/*/*"]

[[message_actions]]
id = "copy"
title = "Copy"

[[panels]]
id = "main"
title = "Main"
icon = "plugin"
"#,
        panel = caps.panel,
        clipboard = caps.clipboard,
        windows = caps.windows,
    ))
}

/// The grant the consent card gives: everything declared, with `echo`
/// resolved to [`ECHO`].
fn grant(m: &Manifest) -> Grant {
    let mut grant = Grant::from_manifest(m);
    for rule in &mut grant.exec {
        rule.path = Some(PathBuf::from(ECHO));
    }
    grant
}

fn backend() -> Arc<MemoryBackend> {
    let backend = common::memory_backend();
    backend.set_program("echo", ECHO);
    backend
}

async fn instance(
    engine: &PluginEngine,
    backend: &Arc<MemoryBackend>,
    caps: Caps,
) -> PluginInstance {
    let m = manifest(caps);
    let grant = grant(&m);
    common::instantiate(
        engine,
        &common::guest("views"),
        common::context(m, grant, backend.clone()),
    )
    .await
}

fn context() -> InvokeContext {
    InvokeContext {
        workspace: Some("W1".to_owned()),
        conversation: Some("C1".to_owned()),
        thread: None,
        message: None,
    }
}

async fn render_as(
    engine: &PluginEngine,
    plugin: &mut PluginInstance,
    id: &str,
    url: &str,
) -> Result<Rendered, GuestError> {
    render(engine, plugin, "view-1", id, url, &context()).await
}

async fn click(
    engine: &PluginEngine,
    plugin: &mut PluginInstance,
    node: &str,
) -> Result<(), GuestError> {
    view_event(engine, plugin, "view-1", &ViewEvent::Click(node.to_owned())).await
}

fn node(id: Option<&str>, parent: Option<u32>, kind: NodeKind) -> Node {
    Node {
        id: id.map(str::to_owned),
        parent,
        kind,
    }
}

fn plain(text: &str) -> NodeKind {
    NodeKind::Text(vec![Span {
        text: text.to_owned(),
        bold: false,
        italic: false,
        code: false,
        link: None,
    }])
}

fn go_button(parent: Option<u32>, label: &str) -> Node {
    node(
        Some("go"),
        parent,
        NodeKind::Button(ButtonBlock {
            label: label.to_owned(),
            look: ButtonLook::Default,
            disabled: false,
        }),
    )
}

/// The guest's `tree(title)`: a column with the title and the `go` button.
fn small_tree(title: &str) -> ViewTree {
    ViewTree {
        nodes: vec![
            node(None, None, NodeKind::Column),
            node(None, Some(0), plain(title)),
            go_button(Some(0), "Go"),
        ],
        header: None,
    }
}

fn denied(result: Result<impl std::fmt::Debug, GuestError>) -> String {
    match result {
        Err(GuestError::Denied(why)) => why,
        other => panic!("wanted denied, got {other:?}"),
    }
}

#[test]
fn render_returns_the_validated_tree() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let rendered = render_as(&engine, &mut plugin, "echo", URL).await.unwrap();
        assert_eq!(
            rendered.tree,
            ViewTree {
                nodes: vec![
                    node(None, None, NodeKind::Column),
                    node(None, Some(0), NodeKind::Heading("exit 0".to_owned())),
                    node(None, Some(0), plain("code.example.test/o/r")),
                    node(None, Some(0), NodeKind::Caption("view-1 in C1".to_owned())),
                    go_button(Some(0), "Go"),
                ],
                header: None,
            }
        );
        // The guest asked for 5 s.
        assert_eq!(rendered.cache_seconds, MIN_CACHE_SECONDS);
        assert_eq!(
            backend.exec_requests(),
            [ExecRequest {
                program: "echo".to_owned(),
                path: PathBuf::from(ECHO),
                args: vec!["code.example.test/o/r".to_owned()],
            }]
        );
        assert!(plugin.owns_view("view-1"));
        assert!(!plugin.trapped());
        // The run is in the plugin log, with its exit code.
        let log = plugin.log();
        assert!(log.contains("exec echo"), "{log}");
        assert!(log.contains("exit 0"), "{log}");
    });
}

#[test]
fn a_scripted_exit_code_and_output_reach_the_guest() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        backend.script_exec(Ok(client_plugin_host::backend::ExecOutput {
            exit_code: 4,
            stdout: b"not found\n".to_vec(),
            stderr: b"ignored".to_vec(),
        }));
        let mut plugin = instance(&engine, &backend, ALL).await;
        let rendered = render_as(&engine, &mut plugin, "echo", URL).await.unwrap();
        assert_eq!(
            rendered.tree.nodes[1].kind,
            NodeKind::Heading("exit 4".to_owned())
        );
        assert_eq!(rendered.tree.nodes[2].kind, plain("not found"));
    });
}

#[test]
fn exec_is_denied_without_a_grant() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, Caps { exec: false, ..ALL }).await;
        let why = denied(render_as(&engine, &mut plugin, "echo", URL).await);
        assert_eq!(why, "exec: echo");
        assert!(backend.exec_requests().is_empty());
        // An error from the guest is not a crash.
        assert!(!plugin.trapped());
    });
}

#[test]
fn exec_is_denied_for_a_shape_that_is_not_granted() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        // `*` never matches a query, `..` or a flag.
        for url in [
            "https://code.example.test/o/r?tab=files",
            "https://code.example.test/o/../r",
            "--version",
        ] {
            let why = denied(render_as(&engine, &mut plugin, "echo", url).await);
            assert_eq!(why, "exec: echo", "{url}");
        }
        assert!(backend.exec_requests().is_empty());
    });
}

#[test]
fn exec_is_denied_for_a_moved_program() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        backend.set_program("echo", "/tmp/elsewhere/echo");
        let mut plugin = instance(&engine, &backend, ALL).await;
        let why = denied(render_as(&engine, &mut plugin, "echo", URL).await);
        assert!(why.contains("moved"), "{why}");
        assert!(!why.contains('/'), "the text names a path: {why}");

        backend.remove_program("echo");
        let why = denied(render_as(&engine, &mut plugin, "echo", URL).await);
        assert!(why.contains("moved"), "{why}");
        assert!(backend.exec_requests().is_empty());

        // Back where it was at consent.
        backend.set_program("echo", ECHO);
        render_as(&engine, &mut plugin, "echo", URL).await.unwrap();
    });
}

#[test]
fn exec_limits_are_enforced() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;

        // One argument of more than 1 KB.
        let long = format!("https://code.example.test/o/{}", "r".repeat(1100));
        let err = render_as(&engine, &mut plugin, "echo", &long)
            .await
            .unwrap_err();
        assert_eq!(err, GuestError::Limit("exec argument size".to_owned()));
        assert!(backend.exec_requests().is_empty());

        // 30 runs a minute; the refused call above did not count.
        for i in 0..client_plugin_host::context::EXEC_PER_MINUTE {
            render_as(&engine, &mut plugin, "echo", URL)
                .await
                .unwrap_or_else(|e| panic!("run {i}: {e:?}"));
        }
        let err = render_as(&engine, &mut plugin, "echo", URL)
            .await
            .unwrap_err();
        assert_eq!(err, GuestError::Limit("exec rate".to_owned()));
        assert_eq!(
            backend.exec_requests().len(),
            client_plugin_host::context::EXEC_PER_MINUTE as usize
        );
    });
}

#[test]
fn a_backend_limit_reaches_the_guest_as_limit() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        backend.script_exec(Err(client_plugin_host::backend::ApiError::Limit(
            "exec time".to_owned(),
        )));
        let mut plugin = instance(&engine, &backend, ALL).await;
        let err = render_as(&engine, &mut plugin, "echo", URL)
            .await
            .unwrap_err();
        assert_eq!(err, GuestError::Limit("exec time".to_owned()));
        let log = plugin.log();
        assert!(log.contains("limit: exec time"), "{log}");
    });
}

#[test]
fn an_invalid_tree_from_the_guest_is_invalid() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let err = render_as(&engine, &mut plugin, "invalid", URL)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, GuestError::Invalid(why) if why.starts_with("rule 4:")),
            "{err:?}"
        );
        // The instance is fine: the guest did nothing wrong at run time.
        assert!(!plugin.trapped());
        render_as(&engine, &mut plugin, "echo", URL).await.unwrap();
    });
}

#[test]
fn an_image_must_be_on_a_granted_host() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let rendered = render_as(
            &engine,
            &mut plugin,
            "image",
            "https://img.example.test/a.png",
        )
        .await
        .unwrap();
        assert!(matches!(rendered.tree.nodes[1].kind, NodeKind::Image(_)));
        render_as(&engine, &mut plugin, "image", "assets/a.png")
            .await
            .unwrap();
        for src in [
            "https://evil.example.test/a.png",
            "http://img.example.test/a.png",
            "assets/../a.png",
        ] {
            let err = render_as(&engine, &mut plugin, "image", src)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, GuestError::Invalid(why) if why.starts_with("rule 10:")),
                "{src}: {err:?}"
            );
        }
    });
}

#[test]
fn copy_is_refused_during_render_and_allowed_during_a_click() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let why = denied(render_as(&engine, &mut plugin, "copy", URL).await);
        assert_eq!(why, "only while handling a user action");
        assert!(backend.ui_requests().is_empty());

        click(&engine, &mut plugin, "copy").await.unwrap();
        assert_eq!(
            backend.ui_requests(),
            [UiRequest::Copy {
                text: "copied text".to_owned()
            }]
        );

        // The click is over: a render after it is in the background again.
        denied(render_as(&engine, &mut plugin, "copy", URL).await);
        assert_eq!(backend.ui_requests().len(), 1);
    });
}

fn post_request(body: &str) -> ExecRequest {
    ExecRequest {
        program: "echo".to_owned(),
        path: PathBuf::from(ECHO),
        args: vec!["post".to_owned(), format!("--body={body}")],
    }
}

async fn submit(
    engine: &PluginEngine,
    plugin: &mut PluginInstance,
    text: &str,
) -> Result<(), GuestError> {
    let event = ViewEvent::Submit {
        form: "form".to_owned(),
        values: vec![("body".to_owned(), FieldValue::Text(text.to_owned()))],
    };
    view_event(engine, plugin, "view-1", &event).await
}

#[test]
fn a_write_shape_is_refused_during_render_and_allowed_during_a_click_or_submit() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let why = denied(render_as(&engine, &mut plugin, "post", URL).await);
        assert_eq!(why, "only while handling a user action");
        assert!(backend.exec_requests().is_empty());

        click(&engine, &mut plugin, "post").await.unwrap();
        assert_eq!(backend.exec_requests(), [post_request("from click")]);

        // Free text: everything a `*` refuses, in one argument.
        let text = "-why? see #12 at https://code.example.test/a/../b 100%\nsecond line";
        submit(&engine, &mut plugin, text).await.unwrap();
        assert_eq!(backend.exec_requests()[1], post_request(text));

        // The action is over: a render after it is in the background again.
        denied(render_as(&engine, &mut plugin, "post", URL).await);
        assert_eq!(backend.exec_requests().len(), 2);
    });
}

/// The user reads the confirmation for longer than the whole call may
/// take: the call goes on when they answer, with the time it had left.
#[test]
fn the_time_the_user_takes_to_confirm_a_write_is_not_the_calls() {
    use std::time::Duration;
    const DEADLINE: Duration = Duration::from_millis(300);
    const READING: Duration = Duration::from_millis(1_200);
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let post = ViewEvent::Click("post".to_owned());

        backend.script_exec_confirm(READING, Ok(()));
        let started = std::time::Instant::now();
        view_event_within(&engine, &mut plugin, "view-1", &post, DEADLINE)
            .await
            .expect("a slow yes is still a yes");
        assert!(started.elapsed() >= READING);
        assert_eq!(backend.exec_requests(), [post_request("from click")]);
        let asked = backend.exec_confirms();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].program, "echo");
        assert_eq!(asked[0].args, ["post", "--body=\u{2026}"]);
        assert_eq!(asked[0].text.as_deref(), Some("from click"));

        // A slow no: the guest is told, nothing runs, the instance lives.
        backend.script_exec_confirm(
            READING,
            Err(client_plugin_host::backend::ApiError::Cancelled),
        );
        let err = view_event_within(&engine, &mut plugin, "view-1", &post, DEADLINE)
            .await
            .unwrap_err();
        assert!(matches!(err, GuestError::Cancelled), "{err:?}");
        assert_eq!(backend.exec_requests().len(), 1);
        assert!(!plugin.trapped());

        // And the next event is handled as usual.
        view_event_within(&engine, &mut plugin, "view-1", &post, DEADLINE)
            .await
            .unwrap();
        assert_eq!(backend.exec_requests().len(), 2);
    });
}

/// While the user reads the confirmation no guest code runs, so nothing
/// ticks: the call is still in flight but the ticker is parked.
#[test]
fn the_ticker_is_parked_while_the_user_confirms_a_write() {
    use std::time::{Duration, Instant};
    const DEADLINE: Duration = Duration::from_millis(300);
    const READING: Duration = Duration::from_millis(600);
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let post = ViewEvent::Click("post".to_owned());
        backend.script_exec_confirm(READING, Ok(()));

        let call = view_event_within(&engine, &mut plugin, "view-1", &post, DEADLINE);
        let watch = async {
            let limit = Instant::now() + Duration::from_secs(5);
            while backend.exec_confirms().is_empty() {
                assert!(Instant::now() < limit, "the user was never asked");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            assert_eq!(engine.calls_in_flight(), 1);
            assert!(!engine.ticker_running(), "ticking during a confirmation");
            while !engine.ticker_parked() {
                assert!(Instant::now() < limit, "the ticker never parked");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let before = engine.ticker_stats();
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(backend.exec_requests().is_empty(), "still waiting");
            assert_eq!(engine.ticker_stats(), before, "woke up while paused");
        };
        let (result, ()) = futures::join!(call, watch);
        result.expect("a slow yes is still a yes");
        assert_eq!(backend.exec_requests(), [post_request("from click")]);
        assert_eq!(engine.calls_in_flight(), 0);
        assert!(!engine.ticker_running());
    });
}

#[test]
fn a_write_shape_is_refused_during_a_refresh() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let result = view_event(&engine, &mut plugin, "post-view", &ViewEvent::Refresh).await;
        assert_eq!(denied(result), "only while handling a user action");
        assert!(backend.exec_requests().is_empty());
    });
}

#[test]
fn a_write_text_is_bounded_and_has_no_nul() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;

        let most = "x".repeat(client_plugin_host::manifest::MAX_TEXT_ARG_BYTES);
        submit(&engine, &mut plugin, &most).await.unwrap();
        assert_eq!(backend.exec_requests().len(), 1);

        let over = "x".repeat(client_plugin_host::manifest::MAX_TEXT_ARG_BYTES + 1);
        let err = submit(&engine, &mut plugin, &over).await.unwrap_err();
        assert_eq!(err, GuestError::Limit("exec argument size".to_owned()));

        for refused in ["", "a\0b"] {
            let result = submit(&engine, &mut plugin, refused).await;
            assert_eq!(denied(result), "exec: echo", "{refused:?}");
        }
        assert_eq!(backend.exec_requests().len(), 1);
    });
}

#[test]
fn six_writes_a_minute() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        for i in 0..client_plugin_host::context::EXEC_WRITES_PER_MINUTE {
            // A refused write in between uses up nothing.
            denied(render_as(&engine, &mut plugin, "post", URL).await);
            click(&engine, &mut plugin, "post")
                .await
                .unwrap_or_else(|e| panic!("write {i}: {e:?}"));
        }
        let err = click(&engine, &mut plugin, "post").await.unwrap_err();
        assert_eq!(err, GuestError::Limit("exec rate".to_owned()));
        assert_eq!(
            backend.exec_requests().len(),
            client_plugin_host::context::EXEC_WRITES_PER_MINUTE as usize
        );
        // Reads still run.
        render_as(&engine, &mut plugin, "echo", URL).await.unwrap();
    });
}

#[test]
fn copy_needs_the_clipboard_capability() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(
            &engine,
            &backend,
            Caps {
                clipboard: false,
                ..ALL
            },
        )
        .await;
        let why = denied(click(&engine, &mut plugin, "copy").await);
        assert_eq!(why, "clipboard_write");
        assert!(backend.ui_requests().is_empty());
    });
}

#[test]
fn open_url_is_https_only_and_needs_a_click() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "open").await.unwrap();
        assert_eq!(
            backend.ui_requests(),
            [UiRequest::OpenUrl {
                url: "https://example.test/opened".to_owned()
            }]
        );
        let err = click(&engine, &mut plugin, "open-http").await.unwrap_err();
        assert!(
            matches!(&err, GuestError::Invalid(why) if why.contains("https")),
            "{err:?}"
        );
        assert_eq!(backend.ui_requests().len(), 1);
    });
}

#[test]
fn a_refresh_is_not_a_user_action() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        // The guest toasts (allowed: a view is open), then tries to copy.
        let why = denied(view_event(&engine, &mut plugin, "view-1", &ViewEvent::Refresh).await);
        assert_eq!(why, "only while handling a user action");
        assert_eq!(
            backend.ui_requests(),
            [UiRequest::Toast {
                text: "refreshed".to_owned(),
                kind: ToastKind::Info
            }]
        );
    });
}

#[test]
fn open_panel_reaches_the_backend_and_the_panel_is_the_plugins_view() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "panel").await.unwrap();
        assert_eq!(
            backend.ui_requests(),
            [
                UiRequest::OpenPanel {
                    panel_id: "main".to_owned(),
                    tree: small_tree("Panel"),
                },
                // The guest then updates the view id it was given.
                UiRequest::Update {
                    view: "panel-1".to_owned(),
                    tree: small_tree("Panel panel-1"),
                },
            ]
        );
        assert!(plugin.owns_view("panel-1"));
    });
}

#[test]
fn open_panel_is_refused_without_the_capability_or_for_an_undeclared_panel() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(
            &engine,
            &backend,
            Caps {
                panel: false,
                ..ALL
            },
        )
        .await;
        let why = denied(click(&engine, &mut plugin, "panel").await);
        assert_eq!(why, "panel");

        let mut plugin = instance(&engine, &backend, ALL).await;
        let err = click(&engine, &mut plugin, "panel-undeclared")
            .await
            .unwrap_err();
        assert!(matches!(err, GuestError::Invalid(_)), "{err:?}");
        assert!(backend.ui_requests().is_empty());
    });
}

#[test]
fn update_patch_and_refresh_work_on_an_owned_view() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "update").await.unwrap();
        click(&engine, &mut plugin, "patch").await.unwrap();
        click(&engine, &mut plugin, "refresh").await.unwrap();
        assert_eq!(
            backend.ui_requests(),
            [
                UiRequest::Update {
                    view: "view-1".to_owned(),
                    tree: small_tree("Updated"),
                },
                UiRequest::Patch {
                    view: "view-1".to_owned(),
                    node: "go".to_owned(),
                    tree: ViewTree {
                        nodes: vec![go_button(None, "Gone")],
                        header: None,
                    },
                },
                // The guest asked for 1 s.
                UiRequest::RefreshAfter {
                    view: "view-1".to_owned(),
                    seconds: 5,
                },
            ]
        );
    });
}

#[test]
fn update_is_refused_for_a_view_the_plugin_does_not_own() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let why = denied(click(&engine, &mut plugin, "update-other").await);
        assert_eq!(why, "not this plugin's view");
        assert!(backend.ui_requests().is_empty());
    });
}

#[test]
fn an_invalid_tree_never_reaches_the_backend() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let err = click(&engine, &mut plugin, "update-invalid")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, GuestError::Invalid(why) if why.starts_with("rule 4:")),
            "{err:?}"
        );
        let err = click(&engine, &mut plugin, "update-image")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, GuestError::Invalid(why) if why.starts_with("rule 10:")),
            "{err:?}"
        );
        assert!(backend.ui_requests().is_empty());
    });
}

#[test]
fn a_closed_view_is_no_longer_the_plugins() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        // The second `close` in the same call is refused.
        let why = denied(click(&engine, &mut plugin, "close-twice").await);
        assert_eq!(why, "not this plugin's view");
        assert_eq!(
            backend.ui_requests(),
            [UiRequest::Close {
                view: "view-1".to_owned()
            }]
        );
        assert!(!plugin.owns_view("view-1"));

        // The `closed` event also ends the ownership.
        click(&engine, &mut plugin, "nothing").await.unwrap();
        assert!(plugin.owns_view("view-1"));
        view_event(&engine, &mut plugin, "view-1", &ViewEvent::Closed)
            .await
            .unwrap();
        assert!(!plugin.owns_view("view-1"));
    });
}

#[test]
fn toast_is_capped_and_needs_a_view_or_a_user_action() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "toast").await.unwrap();
        let err = click(&engine, &mut plugin, "toast-long").await.unwrap_err();
        assert_eq!(err, GuestError::Limit("toast text".to_owned()));
        // While rendering, the view being rendered is open.
        render_as(&engine, &mut plugin, "toast", URL).await.unwrap();
        assert_eq!(
            backend.ui_requests(),
            [
                UiRequest::Toast {
                    text: "Hello".to_owned(),
                    kind: ToastKind::Success
                },
                UiRequest::Toast {
                    text: "from render".to_owned(),
                    kind: ToastKind::Info
                },
            ]
        );
    });
}

#[test]
fn a_message_action_is_a_user_action_with_its_message_and_context() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let message = MessageRef {
            conversation: "C1".to_owned(),
            message: "M1".to_owned(),
        };
        let mut cx = context();
        cx.message = Some(message.clone());
        message_action(&engine, &mut plugin, "copy", &message, &cx)
            .await
            .unwrap();
        assert_eq!(
            backend.ui_requests(),
            [UiRequest::Copy {
                text: "copy:W1:C1/M1".to_owned()
            }]
        );
    });
}

#[test]
fn a_plugin_without_the_export_is_not_called() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let m = manifest(ALL);
        let grant = grant(&m);
        let mut plugin = common::instantiate(
            &engine,
            &common::guest("media"),
            common::context(m, grant, backend.clone()),
        )
        .await;
        let err = render_as(&engine, &mut plugin, "echo", URL)
            .await
            .unwrap_err();
        assert_eq!(err, GuestError::NotExported("renderer"));
        let err = click(&engine, &mut plugin, "copy").await.unwrap_err();
        assert_eq!(err, GuestError::NotExported("views"));
        assert!(!plugin.trapped());
    });
}

#[test]
fn the_manifest_names_the_renderer_of_a_url() {
    let m = manifest(ALL);
    let url = url::Url::parse(URL).unwrap();
    assert_eq!(
        renderer::renderer_for(&m, &url).map(|r| r.id.as_str()),
        Some("echo")
    );
    let other = url::Url::parse("https://code.example.test/o").unwrap();
    assert!(renderer::renderer_for(&m, &other).is_none());
}

#[test]
fn open_window_needs_windows_grant() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(
            &engine,
            &backend,
            Caps {
                windows: false,
                ..ALL
            },
        )
        .await;
        let why = denied(click(&engine, &mut plugin, "window").await);
        assert_eq!(why, "windows");
        assert!(backend.ui_requests().is_empty());

        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "window").await.unwrap();
        assert!(matches!(
            backend.ui_requests().as_slice(),
            [UiRequest::OpenWindow { title, width: None, height: None, .. }] if title == "Window"
        ));
        assert!(plugin.owns_view("window-1"));
    });
}

#[test]
fn third_window_is_refused() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "window").await.unwrap();
        click(&engine, &mut plugin, "window").await.unwrap();
        let err = click(&engine, &mut plugin, "window").await.unwrap_err();
        assert!(matches!(err, GuestError::Limit(_)), "{err:?}");
        assert_eq!(backend.ui_requests().len(), 2);
        // A window the user closed frees its place.
        view_event(&engine, &mut plugin, "window-1", &ViewEvent::Closed)
            .await
            .unwrap();
        click(&engine, &mut plugin, "window").await.unwrap();
        assert_eq!(backend.ui_requests().len(), 3);
    });
}

#[test]
fn close_closes_window() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        click(&engine, &mut plugin, "window").await.unwrap();
        view_event(
            &engine,
            &mut plugin,
            "window-1",
            &ViewEvent::Click("close".to_owned()),
        )
        .await
        .unwrap();
        assert_eq!(
            backend.ui_requests().last(),
            Some(&UiRequest::Close {
                view: "window-1".to_owned()
            })
        );
        assert!(!plugin.owns_view("window-1"));
        // Room for two again.
        click(&engine, &mut plugin, "window").await.unwrap();
        click(&engine, &mut plugin, "window").await.unwrap();
    });
}

/// Runs the click `node` and answers its outcome and what reached the backend.
fn set_image(node: &str) -> (Result<(), GuestError>, Vec<UiRequest>) {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        let result = click(&engine, &mut plugin, node).await;
        (result, backend.ui_requests())
    })
}

#[test]
fn set_image_reaches_the_backend_with_a_good_key() {
    let (result, requests) = set_image("image:scene-1:png:16");
    result.unwrap();
    assert_eq!(
        requests,
        [UiRequest::SetImage {
            view: "view-1".to_owned(),
            key: "scene-1".to_owned(),
            format: client_plugin_host::backend::ImageFormat::Png,
            bytes: vec![0; 16],
        }]
    );
    let (result, requests) = set_image("image:scene:svg:262144");
    result.unwrap();
    assert_eq!(requests.len(), 1, "exactly 256 KiB is allowed");
}

#[test]
fn set_image_refuses_a_bad_key_or_too_many_bytes() {
    for node in [
        "image::svg:4",
        "image:Scene:svg:4",
        "image:a_b:svg:4",
        &format!("image:{}:svg:4", "k".repeat(33)),
    ] {
        let (result, requests) = set_image(node);
        assert!(
            matches!(result, Err(GuestError::Invalid(_))),
            "{node}: {result:?}"
        );
        assert!(requests.is_empty(), "{node}");
    }
    let (result, requests) = set_image("image:scene:svg:262145");
    assert!(matches!(result, Err(GuestError::Limit(_))), "{result:?}");
    assert!(requests.is_empty());
}

#[test]
fn a_view_holds_at_most_eight_images_and_a_set_key_is_replaced() {
    let (result, requests) = set_image("images-9");
    assert!(matches!(result, Err(GuestError::Limit(_))), "{result:?}");
    assert_eq!(requests.len(), 8, "the ninth never reaches the backend");

    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend();
        let mut plugin = instance(&engine, &backend, ALL).await;
        for _ in 0..3 {
            click(&engine, &mut plugin, "image:same:svg:4")
                .await
                .unwrap();
        }
        assert_eq!(backend.ui_requests().len(), 3);
    });
}

#[test]
fn set_image_is_refused_for_a_view_the_plugin_does_not_own() {
    let (result, requests) = set_image("image-foreign");
    assert_eq!(denied(result), "not this plugin's view");
    assert!(requests.is_empty());
}
