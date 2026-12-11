//! Renderer, views and message-actions test guest.
//!
//! `render` is chosen by the renderer id:
//! - `echo`: runs `exec.run("echo", [<url without "https://">])` (an argv
//!   shape cannot hold `://`) and returns a column with the output as text
//!   and a `go` button, cached for 5 s (the host raises it to 30);
//! - `invalid`: a tree with a button that has no id (rule 4);
//! - `image`: a tree with an image whose `src` is the URL;
//! - `copy`: calls `ui.copy` while rendering and returns its error;
//! - `toast`: calls `ui.toast` while rendering;
//! - `post`: runs the write `echo post --body=from render` while rendering.
//!
//! `view-event` with `click(<node>)` calls the `ui` function the node id
//! names (see `click`; `post` runs the write); `submit` runs the write
//! `echo post --body=<the form's first text value>`; `refresh` toasts and
//! then tries `ui.copy`, or runs the write when the view is `post-view`;
//! every other event succeeds.
//!
//! `message-action` copies `<id>:<workspace>:<conversation>/<message>`.

use parla_client_plugin_sdk::host::exec;
use parla_client_plugin_sdk::host::ui::{self, ToastKind, WindowSpec};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, Error, MessageRef, ViewId};
use parla_client_plugin_sdk::view::{
    self, button, caption, column, heading, image, text, ButtonBlock, ButtonLook, Event,
    FieldValue, Node, NodeKind, ViewTree,
};
use parla_client_plugin_sdk::{export, Plugin};

struct Views;

/// A small valid tree: a column with `title` and a `go` button.
fn tree(title: &str) -> ViewTree {
    column()
        .child(text(title))
        .child(button("go", "Go"))
        .build()
}

/// A button without an id breaks rule 4.
fn invalid_tree() -> ViewTree {
    ViewTree {
        nodes: vec![Node {
            id: None,
            parent: None,
            kind: NodeKind::Button(ButtonBlock {
                label: "No id".to_owned(),
                look: ButtonLook::Default,
                disabled: false,
            }),
        }],
        header: None,
    }
}

/// The write shape `post --body=**` with `body` as its free text.
fn post(body: &str) -> Result<(), Error> {
    exec::run("echo", &["post".to_owned(), format!("--body={body}")]).map(|_| ())
}

fn click(view: &str, node: &str) -> Result<(), Error> {
    match node {
        "post" => post("from click"),
        "copy" => ui::copy("copied text"),
        "open" => ui::open_url("https://example.test/opened"),
        "open-http" => ui::open_url("http://example.test/opened"),
        "panel" => {
            let panel = ui::open_panel("main", &tree("Panel"))?;
            // The panel is the plugin's own view now.
            ui::update(&panel, &tree(&format!("Panel {panel}")))
        }
        "panel-undeclared" => ui::open_panel("nope", &tree("Panel")).map(|_| ()),
        "update" => ui::update(view, &tree("Updated")),
        "update-other" => ui::update("someone-elses-view", &tree("Updated")),
        "update-invalid" => ui::update(view, &invalid_tree()),
        "update-image" => ui::update(
            view,
            &column()
                .child(image("https://evil.example.test/a.png", "A"))
                .build(),
        ),
        "patch" => ui::patch(view, "go", &view::button("go", "Gone").build()),
        "refresh" => ui::refresh_after(view, 1),
        "close" => ui::close(view),
        "close-twice" => {
            ui::close(view)?;
            ui::close(view)
        }
        "toast" => ui::toast("Hello", ToastKind::Success),
        "toast-long" => ui::toast(&"x".repeat(201), ToastKind::Info),
        "window" => ui::open_window(
            &WindowSpec {
                title: "Window".to_owned(),
                width: None,
                height: None,
            },
            &tree("Window"),
        )
        .map(|_| ()),
        _ => Ok(()),
    }
}

impl Plugin for Views {
    fn render(view: ViewId, id: String, url: String, context: Context) -> Result<Rendered, Error> {
        let tree = match id.as_str() {
            "invalid" => invalid_tree(),
            "image" => column().child(image(url, "An image")).build(),
            "copy" => {
                ui::copy("from render")?;
                tree("copied")
            }
            "toast" => {
                ui::toast("from render", ToastKind::Info)?;
                tree("toasted")
            }
            "post" => {
                post("from render")?;
                tree("posted")
            }
            _ => {
                let arg = url.strip_prefix("https://").unwrap_or(&url).to_owned();
                let out = exec::run("echo", &[arg])?;
                column()
                    .child(heading(format!("exit {}", out.exit_code)))
                    .child(text(String::from_utf8_lossy(&out.stdout).trim_end()))
                    .child(caption(format!(
                        "{view} in {}",
                        context.conversation.as_deref().unwrap_or("nowhere")
                    )))
                    .child(button("go", "Go"))
                    .build()
            }
        };
        Ok(Rendered {
            tree,
            cache_seconds: 5,
        })
    }

    fn view_event(view: ViewId, event: Event) -> Result<(), Error> {
        match event {
            Event::Click(node) => click(&view, &node),
            Event::Submit(submit) => {
                let body = submit.values.iter().find_map(|(_, value)| match value {
                    FieldValue::Text(text) => Some(text.as_str()),
                    _ => None,
                });
                post(body.unwrap_or_default())
            }
            Event::Refresh if view == "post-view" => post("from refresh"),
            Event::Refresh => {
                ui::toast("refreshed", ToastKind::Info)?;
                ui::copy("from refresh")
            }
            _ => Ok(()),
        }
    }

    fn message_action(id: String, message: MessageRef, context: Context) -> Result<(), Error> {
        if id == "trap" {
            panic!("asked to trap");
        }
        ui::copy(&format!(
            "{id}:{}:{}/{}",
            context.workspace.as_deref().unwrap_or("-"),
            message.conversation,
            message.message
        ))
    }
}

export!(Views with [renderer, views, message_actions]);
