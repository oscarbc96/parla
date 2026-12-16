//! `web` through the host with the views test guest: the host checks the
//! grant and the URL, forwards to the backend, and only the instance's own
//! web views can be navigated.

use crate::common;

use std::sync::Arc;

use client_plugin_host::backend::{
    MemoryBackend, ToastKind, UiRequest, WebPage, WebRequest, WebWindow,
};
use client_plugin_host::caps::Grant;
use client_plugin_host::engine::{PluginEngine, PluginInstance};
use client_plugin_host::guest::GuestError;
use client_plugin_host::manifest::Manifest;
use client_plugin_host::views::view_event;
use client_plugin_view::ViewEvent;

#[derive(Clone, Copy)]
struct Caps {
    web: bool,
    panel: bool,
    windows: bool,
}

const ALL: Caps = Caps {
    web: true,
    panel: true,
    windows: true,
};

fn manifest(caps: Caps) -> Arc<Manifest> {
    let web = if caps.web {
        "web = [\"excalidraw.com\", \"*.example.org\"]\n"
    } else {
        ""
    };
    common::manifest(&format!(
        r#"id = "web-test"
name = "Web"
version = "0.1.0"
api = "0.2"

[capabilities]
panel = {panel}
windows = {windows}
{web}
[[panels]]
id = "main"
title = "Main"
icon = "plugin"
"#,
        panel = caps.panel,
        windows = caps.windows,
    ))
}

fn backend(available: bool) -> Arc<MemoryBackend> {
    let backend = common::memory_backend();
    backend.set_web_available(available);
    backend
}

async fn instance(
    engine: &PluginEngine,
    backend: &Arc<MemoryBackend>,
    caps: Caps,
) -> PluginInstance {
    let m = manifest(caps);
    let grant = Grant::from_manifest(&m);
    common::instantiate(
        engine,
        &common::guest("views"),
        common::context(m, grant, backend.clone()),
    )
    .await
}

async fn click(
    engine: &PluginEngine,
    plugin: &mut PluginInstance,
    node: &str,
) -> Result<(), GuestError> {
    view_event(engine, plugin, "view-1", &ViewEvent::Click(node.to_owned())).await
}

fn page(url: &str) -> WebPage {
    WebPage {
        url: url.to_owned(),
        title: "Board".to_owned(),
        header: None,
    }
}

/// Runs `node` with `caps` and an available backend; returns the outcome and
/// what reached the backend.
fn run(caps: Caps, node: &str) -> (Result<(), GuestError>, Vec<WebRequest>) {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend(true);
        let mut plugin = instance(&engine, &backend, caps).await;
        let result = click(&engine, &mut plugin, node).await;
        (result, backend.web_requests())
    })
}

fn denied(result: Result<(), GuestError>) -> String {
    match result {
        Err(GuestError::Denied(why)) => why,
        other => panic!("wanted denied, got {other:?}"),
    }
}

#[test]
fn open_panel_reaches_the_backend_for_a_granted_host() {
    let (result, requests) = run(ALL, "web-panel");
    result.unwrap();
    assert_eq!(
        requests,
        [WebRequest::OpenPanel {
            panel_id: "main".to_owned(),
            page: page("https://excalidraw.com/board"),
        }]
    );
}

#[test]
fn a_wildcard_grant_covers_subdomains() {
    let (result, requests) = run(ALL, "web-panel-sub");
    result.unwrap();
    assert_eq!(requests.len(), 1);
}

#[test]
fn open_window_reaches_the_backend_and_counts_toward_two_windows() {
    let (result, requests) = run(ALL, "web-window");
    result.unwrap();
    assert_eq!(
        requests,
        [WebRequest::OpenWindow {
            window: WebWindow {
                title: "Board".to_owned(),
                width: None,
                height: None,
            },
            page: page("https://excalidraw.com/board"),
        }]
    );

    let (result, requests) = run(ALL, "web-window-twice");
    assert!(
        matches!(result, Err(GuestError::Limit(_))),
        "the third window is refused: {result:?}"
    );
    assert_eq!(requests.len(), 2);
}

#[test]
fn open_panel_is_refused_without_the_web_capability() {
    let (result, requests) = run(Caps { web: false, ..ALL }, "web-panel");
    denied(result);
    assert!(requests.is_empty());
}

#[test]
fn open_panel_is_refused_without_the_panel_capability() {
    let (result, requests) = run(
        Caps {
            panel: false,
            ..ALL
        },
        "web-panel",
    );
    assert_eq!(denied(result), "panel");
    assert!(requests.is_empty());
}

#[test]
fn open_window_is_refused_without_the_windows_capability() {
    let (result, requests) = run(
        Caps {
            windows: false,
            ..ALL
        },
        "web-window",
    );
    assert_eq!(denied(result), "windows");
    assert!(requests.is_empty());
}

#[test]
fn a_panel_the_manifest_does_not_declare_is_invalid() {
    let (result, requests) = run(ALL, "web-panel-undeclared");
    assert!(matches!(result, Err(GuestError::Invalid(_))), "{result:?}");
    assert!(requests.is_empty());
}

#[test]
fn a_host_outside_the_grant_is_refused() {
    let (result, requests) = run(ALL, "web-panel-other");
    denied(result);
    assert!(requests.is_empty());
}

#[test]
fn http_a_port_an_ip_and_user_info_are_refused() {
    for node in [
        "web-panel-http",
        "web-panel-port",
        "web-panel-ip",
        "web-panel-userinfo",
    ] {
        let (result, requests) = run(ALL, node);
        assert!(result.is_err(), "{node} must be refused");
        assert!(requests.is_empty(), "{node} reached the backend");
    }
}

#[test]
fn a_title_over_100_bytes_is_refused() {
    let (result, requests) = run(ALL, "web-panel-title");
    assert!(matches!(result, Err(GuestError::Limit(_))), "{result:?}");
    assert!(requests.is_empty());
}

#[test]
fn navigate_works_on_the_plugins_own_web_view_within_the_grant() {
    let (result, requests) = run(ALL, "web-navigate");
    result.unwrap();
    assert_eq!(
        requests.last(),
        Some(&WebRequest::Navigate {
            view: "panel-1".to_owned(),
            url: "https://excalidraw.com/b".to_owned(),
        })
    );

    let (result, requests) = run(ALL, "web-navigate-other-host");
    denied(result);
    assert_eq!(requests.len(), 1, "only the open reached the backend");
}

#[test]
fn navigate_is_refused_for_a_view_the_plugin_does_not_own() {
    let (result, requests) = run(ALL, "web-navigate-foreign");
    denied(result);
    assert!(requests.is_empty());
}

#[test]
fn navigate_is_refused_for_a_tree_view() {
    let (result, requests) = run(ALL, "web-navigate-tree");
    denied(result);
    assert!(requests.is_empty());
}

#[test]
fn update_and_patch_on_a_web_view_are_unsupported() {
    for node in ["web-update", "web-patch"] {
        let (result, requests) = run(ALL, node);
        assert!(
            matches!(result, Err(GuestError::Unsupported)),
            "{node}: {result:?}"
        );
        assert_eq!(
            requests.len(),
            1,
            "{node}: only the open reached the backend"
        );
    }
}

#[test]
fn close_ends_the_web_view() {
    let (result, requests) = run(ALL, "web-close");
    denied(result);
    assert_eq!(requests.len(), 1);
}

#[test]
fn available_is_false_by_default_and_follows_the_backend() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        for (available, want) in [(false, "web no"), (true, "web yes")] {
            let backend = backend(available);
            let mut plugin = instance(&engine, &backend, ALL).await;
            click(&engine, &mut plugin, "web-available").await.unwrap();
            assert_eq!(
                backend.ui_requests(),
                [UiRequest::Toast {
                    text: want.to_owned(),
                    kind: ToastKind::Info
                }]
            );
        }
    });
    use client_plugin_host::backend::HostBackend;
    assert!(!common::memory_backend().web_available());
}

#[test]
fn an_unavailable_backend_answers_unsupported() {
    common::runtime().block_on(async {
        let engine = PluginEngine::new();
        let backend = backend(false);
        let mut plugin = instance(&engine, &backend, ALL).await;
        let err = click(&engine, &mut plugin, "web-panel").await.unwrap_err();
        assert!(matches!(err, GuestError::Unsupported), "{err:?}");
        assert!(backend.web_requests().is_empty());
    });
}

#[test]
fn set_image_on_a_web_view_is_unsupported() {
    let (result, _) = run(ALL, "image-web");
    assert!(matches!(result, Err(GuestError::Unsupported)), "{result:?}");
}
