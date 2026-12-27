//! A tiny custom build of the server: the stock server plus one message hook
//! that rejects a word and one extra route. It has the whole `parla-server`
//! command line, through [`parla_server::cli::main_with_builder`].
//!
//! Run it with `cargo run -p parla_server --example custom`; it takes the
//! commands of `parla-server` (`serve` by default) and reads the same
//! configuration file and `PARLA_SERVER_*` environment. For a demo organisation:
//!
//! ```text
//! PARLA_SERVER_DEV_TOKENS=alice=tok-alice,bob=tok-bob cargo run -p parla_server --example custom
//! curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8085/v1/ext/com.example.hello/whoami
//! ```
//!
//! A real program depends on `parla_server` and `parla_server_ext`, implements
//! the traits it wants to change and leaves everything else to the built-ins.

use std::process::ExitCode;
use std::sync::Arc;

use axum::{Extension, Json, Router, routing::get};
use parla_server::{cli, extract::isolate};
use parla_server_ext::{BoxFuture, ExtRequest, HookContext, MessageHook, Rejection, RouterExt};
use protocol::PostMessage;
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

/// One route under `/v1/ext/com.example.hello`, behind the normal bearer token check.
struct Hello;

impl RouterExt for Hello {
    fn name(&self) -> &str {
        "com.example.hello"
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    // Files are read for text in a child process of this binary. It starts no
    // runtime and no threads: its address-space limit must only have to hold
    // the parser's own memory.
    if args.get(1).map(String::as_str) == Some(isolate::CHILD_CMD) {
        return isolate::child_main(&args[2..]);
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(cli::main_with_builder(args, |server| {
            server
                .message_hook(Arc::new(RejectWord("forbidden")))
                .router_ext(Arc::new(Hello))
        })),
        Err(e) => {
            eprintln!("custom parla-server: cannot start the runtime: {e}");
            ExitCode::from(1)
        }
    }
}
