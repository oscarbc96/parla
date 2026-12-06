//! A tiny custom build of the server: the stock server plus one message hook
//! that rejects a word and one extra route.
//!
//! Run it with `cargo run -p parla_server --example custom`; it reads the same
//! `PARLA_SERVER_*` environment as `parla-server`. For a demo organisation:
//!
//! ```text
//! PARLA_SERVER_DEV_TOKENS=alice=tok-alice,bob=tok-bob cargo run -p parla_server --example custom
//! curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8085/v1/ext/hello/whoami
//! ```
//!
//! A real program depends on `parla_server` and `parla_server_ext`, implements
//! the traits it wants to change and leaves everything else to the built-ins.

use std::sync::Arc;

use axum::{Extension, Json, Router, routing::get};
use parla_protocol::PostMessage;
use parla_server::{Config, Server};
use parla_server_ext::{BoxFuture, ExtRequest, HookContext, MessageHook, Rejection, RouterExt};
use serde_json::json;

/// Refuses messages that contain a word, with a message for the author.
struct RejectWord(&'static str);

impl MessageHook for RejectWord {
    fn before_post<'a>(
        &'a self,
        _ctx: &'a HookContext,
        post: PostMessage,
    ) -> BoxFuture<'a, Result<PostMessage, Rejection>> {
        Box::pin(async move {
            let text = post.text.as_deref().unwrap_or_default().to_lowercase();
            if text.contains(self.0) {
                return Err(Rejection::new(format!(
                    "Messages here cannot contain \"{}\".",
                    self.0
                )));
            }
            Ok(post)
        })
    }
}

/// One route under `/v1/ext/hello`, behind the normal bearer token check.
struct Hello;

impl RouterExt for Hello {
    fn name(&self) -> &str {
        "hello"
    }

    fn router(&self) -> Router {
        Router::new().route(
            "/whoami",
            get(|Extension(req): Extension<ExtRequest>| async move {
                Json(json!({
                    "hello": req.principal.map(|p| p.user_id),
                    "organisation": req.org_id,
                }))
            }),
        )
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (addr, config): (_, Config) = Config::from_env()?;
    let server = Server::builder(config)
        .message_hook(Arc::new(RejectWord("forbidden")))
        .router_ext(Arc::new(Hello))
        .build()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("custom parla-server on http://{addr}");
    server.serve(listener).await?;
    Ok(())
}
