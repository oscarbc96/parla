//! The HTTP and socket layer of the Parla server over the storage layer: the
//! router and handlers, `AppState`, auth, services, archive, workflows and ops.
//! `parla_server` (apps/server) keeps the command line and re-exports these
//! modules at their old paths.
//!
//! `app` builds the router, `serve` runs it. Extension seams live in
//! `parla_server_ext`; this crate holds their built-in implementations.

// `ApiError` holds a protocol error body whose size depends on the `serde_json`
// features the dependency graph unifies; boxing it everywhere buys nothing.
#![allow(clippy::result_large_err)]

pub use server_base::blob;
pub(crate) mod actions;
pub mod archive;
pub mod auth;
pub mod automation;
mod call_sync;
pub mod client;
pub mod config;
pub use server_store::crypt;
pub mod e2ee;
pub mod extract;
pub mod features;
pub mod guest_page;
pub mod guests;
pub mod http;
pub mod inbound_mail;
pub mod lang;
pub mod list_import;
pub mod media;
pub mod ops;
pub mod orgs;
pub mod previews;
pub mod push;
pub mod ratelimit;
pub mod read_records;
pub use server_realtime as realtime;
pub mod seams;
pub mod services;
pub mod state;
pub use server_store as store;
pub mod web_client;
mod web_client_names;
pub mod webinars;
pub mod workflows;

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use protocol::CLOSE_GOING_AWAY;
use tokio::net::TcpListener;

pub use config::Config;
pub use seams::{Part, Parts, Server, ServerBuilder};
pub use state::AppState;

/// The full router. Routes answer under the public URL's path prefix (and
/// also at the root, for a proxy that strips the prefix).
pub fn app(state: Arc<AppState>) -> Router {
    let prefix = state.config.prefix();
    let api = http::router(state.clone()).layer(axum::middleware::from_fn_with_state(
        state.clone(),
        ops::http::request_layer,
    ));
    let router = if prefix.is_empty() {
        api
    } else {
        Router::new().nest(&prefix, api.clone()).merge(api)
    };
    router
        .fallback(http::fallback)
        .layer(axum::middleware::from_fn_with_state(
            state,
            ops::http::outer_layer,
        ))
}

/// Serves until the process stops.
pub async fn serve(listener: TcpListener, state: Arc<AppState>) -> std::io::Result<()> {
    serve_with_shutdown(listener, state, std::future::pending()).await
}

/// Serves until `shutdown` completes, then closes every socket with `4010`
/// and drains.
pub async fn serve_with_shutdown(
    listener: TcpListener,
    state: Arc<AppState>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    state.start_background();
    let st = state.clone();
    let drained = state.clone();
    let deadline = std::time::Duration::from_secs(state.ops.cfg.drain_seconds);
    let (begun_tx, begun_rx) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown.await;
        st.ops.begin_drain();
        st.ops.log.info("draining", &[]);
        st.fanout.close_all(CLOSE_GOING_AWAY);
        let _ = begun_tx.send(());
    });
    // In-flight requests get `drain_seconds` after the drain began.
    let deadline_passed = async {
        match begun_rx.await {
            Ok(()) => tokio::time::sleep(deadline).await,
            Err(_) => std::future::pending().await,
        }
    };
    let served = async {
        let r = server.await;
        // Their requests were answered; their records are still being written.
        drained.refused.idle().await;
        r
    };
    let r = tokio::select! {
        r = served => r,
        () = deadline_passed => {
            drained.refused.abandon(&drained.ops.log);
            Ok(())
        }
    };
    let reads = drained.reads.clone();
    let _ =
        tokio::task::spawn_blocking(move || reads.flush(std::time::Duration::from_secs(5))).await;
    // A reading that was still going when the server stopped was cut short by
    // the shutdown, not by its file: its marker must not count as a strike.
    for org in drained.orgs() {
        let _ = store::blocking(&org.storage, |s| store::sql(s).file_text_clear_reading()).await;
    }
    r
}
