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
//! `run-slash` is chosen by the command name (with its `/`): `/none`;
//! `/replace` returns `replace-draft("replaced")`; `/args` returns
//! `replace-draft("<args>|<conversation>")`; `/edit` reads the composer
//! draft, replaces it with `<draft>!` and inserts `<>` at the cursor;
//! `/ephemeral` and `/invalid` return a valid and an invalid tree; `/open`
//! returns `open("panel-1")`; `/copy` calls `ui.copy`; `/fail` replaces the
//! draft and then fails; `/big` and `/bigresult` go over 40 KB;
//! `view-event` with `click(composer)` reads the composer draft.
//! `click("image:<key>:<png|svg>:<len>")` calls `ui.set-image` on the view with
//! `<len>` zero bytes; `images-9` sets 9 different keys; `image-web` sets one on
//! a web page; `image-foreign` on a view the plugin does not own.
//!
//! `message-action` copies `<id>:<workspace>:<conversation>/<message>`.

use parla_client_plugin_sdk::host::composer;
use parla_client_plugin_sdk::host::exec;
use parla_client_plugin_sdk::host::ui::{self, ImageFormat, ToastKind, WindowSpec};
use parla_client_plugin_sdk::host::web::{self, Page};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::slash::SlashResult;
use parla_client_plugin_sdk::types::{Context, Error, MessageRef, ViewId};
use parla_client_plugin_sdk::view::{
    self, ButtonBlock, ButtonLook, Event, FieldValue, Node, NodeKind, ViewTree, button, caption,
    column, heading, image, text,
};
use parla_client_plugin_sdk::{Plugin, export};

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

/// A web page at `url` with no header.
fn page(url: &str) -> Page {
    Page {
        url: url.to_owned(),
        title: "Board".to_owned(),
        header: None,
    }
}

fn web_window(url: &str) -> Result<ViewId, Error> {
    web::open_window(
        &WindowSpec {
            title: "Board".to_owned(),
            width: None,
            height: None,
        },
        &page(url),
    )
}

/// The write shape `post --body=**` with `body` as its free text.
fn post(body: &str) -> Result<(), Error> {
    exec::run("echo", &["post".to_owned(), format!("--body={body}")]).map(|_| ())
}

fn click(view: &str, node: &str) -> Result<(), Error> {
    match node {
        "post" => post("from click"),
        "composer" => composer::draft().map(|_| ()),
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
        "web-available" => ui::toast(
            if web::available() {
                "web yes"
            } else {
                "web no"
            },
            ToastKind::Info,
        ),
        "web-panel" => web::open_panel("main", &page("https://excalidraw.com/board")).map(|_| ()),
        "web-panel-sub" => web::open_panel("main", &page("https://app.example.org/x")).map(|_| ()),
        "web-panel-other" => {
            web::open_panel("main", &page("https://evil.example.test/")).map(|_| ())
        }
        "web-panel-http" => web::open_panel("main", &page("http://excalidraw.com/")).map(|_| ()),
        "web-panel-port" => {
            web::open_panel("main", &page("https://excalidraw.com:8443/")).map(|_| ())
        }
        "web-panel-ip" => web::open_panel("main", &page("https://127.0.0.1/")).map(|_| ()),
        "web-panel-userinfo" => {
            web::open_panel("main", &page("https://user@excalidraw.com/")).map(|_| ())
        }
        "web-panel-undeclared" => {
            web::open_panel("nope", &page("https://excalidraw.com/")).map(|_| ())
        }
        "web-panel-title" => web::open_panel(
            "main",
            &Page {
                title: "t".repeat(101),
                ..page("https://excalidraw.com/")
            },
        )
        .map(|_| ()),
        "web-window" => web_window("https://excalidraw.com/board").map(|_| ()),
        "web-window-twice" => {
            web_window("https://excalidraw.com/a")?;
            web_window("https://excalidraw.com/b")?;
            web_window("https://excalidraw.com/c").map(|_| ())
        }
        "web-navigate" => {
            let view = web::open_panel("main", &page("https://excalidraw.com/a"))?;
            web::navigate(&view, "https://excalidraw.com/b")
        }
        "web-navigate-other-host" => {
            let view = web::open_panel("main", &page("https://excalidraw.com/a"))?;
            web::navigate(&view, "https://evil.example.test/")
        }
        "web-navigate-foreign" => web::navigate("someone-elses-view", "https://excalidraw.com/b"),
        // A tree view the plugin owns is not a web view.
        "web-navigate-tree" => {
            let view = ui::open_panel("main", &tree("Panel"))?;
            web::navigate(&view, "https://excalidraw.com/b")
        }
        "web-update" => {
            let view = web::open_panel("main", &page("https://excalidraw.com/a"))?;
            ui::update(&view, &tree("Updated"))
        }
        "web-patch" => {
            let view = web::open_panel("main", &page("https://excalidraw.com/a"))?;
            ui::patch(&view, "go", &view::button("go", "Gone").build())
        }
        "web-close" => {
            let view = web::open_panel("main", &page("https://excalidraw.com/a"))?;
            ui::close(&view)?;
            // Closed: the view is not the plugin's any more.
            web::navigate(&view, "https://excalidraw.com/b")
        }
        "images-9" => {
            for n in 0..9 {
                ui::set_image(view, &format!("k{n}"), ImageFormat::Png, &[0; 4])?;
            }
            Ok(())
        }
        "image-web" => {
            let web = web::open_panel("main", &page("https://excalidraw.com/a"))?;
            ui::set_image(&web, "scene", ImageFormat::Svg, &[0; 4])
        }
        "image-foreign" => ui::set_image("someone-elses-view", "scene", ImageFormat::Svg, &[0; 4]),
        n if n.starts_with("image:") => {
            let mut parts = n.splitn(4, ':').skip(1);
            let key = parts.next().unwrap_or_default();
            let format = match parts.next() {
                Some("png") => ImageFormat::Png,
                _ => ImageFormat::Svg,
            };
            let len: usize = parts.next().and_then(|l| l.parse().ok()).unwrap_or(0);
            ui::set_image(view, key, format, &vec![0u8; len])
        }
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

    fn run_slash(
        _view: ViewId,
        name: String,
        args: String,
        context: Context,
    ) -> Result<SlashResult, Error> {
        match name.as_str() {
            "/replace" => Ok(SlashResult::ReplaceDraft("replaced".to_owned())),
            "/args" => Ok(SlashResult::ReplaceDraft(format!(
                "{args}|{}",
                context.conversation.as_deref().unwrap_or("-")
            ))),
            "/edit" => {
                let draft = composer::draft()?;
                composer::replace_draft(&format!("{draft}!"))?;
                composer::insert("<>")?;
                Ok(SlashResult::None)
            }
            "/ephemeral" => Ok(SlashResult::Ephemeral(tree("hello"))),
            "/invalid" => Ok(SlashResult::Ephemeral(invalid_tree())),
            "/open" => Ok(SlashResult::Open("panel-1".to_owned())),
            "/copy" => {
                ui::copy("from slash")?;
                Ok(SlashResult::None)
            }
            "/fail" => {
                composer::replace_draft("half done")?;
                Err(Error::Failed("boom".to_owned()))
            }
            "/big" => {
                composer::replace_draft(&"x".repeat(40 * 1024 + 1))?;
                Ok(SlashResult::None)
            }
            "/bigresult" => Ok(SlashResult::ReplaceDraft("x".repeat(40 * 1024 + 1))),
            _ => Ok(SlashResult::None),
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

export!(Views with [renderer, views, message_actions, slash_commands]);
