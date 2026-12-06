//! The two seams that keep the provider off one async runtime and one socket
//! library (design `docs/specs/2026-12-05-web-client-design.md`, 4.2).
//!
//! * [`Runtime`]: where background work runs and how a task waits. Desktop:
//!   tokio (`impl Runtime for tokio::runtime::Handle`). Web: `spawn_local` and
//!   `setTimeout` (the `native_web` crate).
//! * [`EventSocket`]: how the event socket (protocol section 10) is opened.
//!   Desktop: tokio-tungstenite with an `Authorization` header. Web: the
//!   browser `WebSocket`, which cannot set headers and sends the token as its
//!   first frame (`native_web`).
//!
//! Everything else (mapping, reconnect backoff, the resume cursor, auth) is
//! shared and sees only these traits.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;

/// Where the provider's background work runs.
pub trait Runtime: Send + Sync + 'static {
    /// Runs `fut` to completion in the background. It is not awaited and not
    /// cancelled by dropping anything; it ends by itself.
    fn spawn(&self, fut: BoxFuture<'static, ()>);
    /// Resolves after `after`. The only timers the provider has are the
    /// keepalive deadline, the reconnect backoff and a rate-limit wait.
    fn sleep(&self, after: Duration) -> BoxFuture<'static, ()>;
}

/// Runs `f` on `rt` and waits for its result. Fails when the task ended
/// without one.
pub(crate) fn run_on<T: Send + 'static>(
    rt: &Arc<dyn Runtime>,
    f: impl std::future::Future<Output = T> + crate::send::MaybeSend + 'static,
) -> BoxFuture<'static, Option<T>> {
    let (tx, rx) = futures::channel::oneshot::channel();
    rt.spawn(Box::pin(crate::send::sendable(async move {
        let _ = tx.send(f.await);
    })));
    Box::pin(async move { rx.await.ok() })
}

/// What an open event socket delivers.
#[derive(Debug, PartialEq, Eq)]
pub enum SocketMessage {
    /// A text frame (a `ServerFrame` in JSON).
    Text(String),
    /// The server closed the socket with this code, when it named one.
    Close(Option<u16>),
    /// Anything the provider does not read (pongs, binary).
    Other,
}

/// Why a socket could not be opened or used.
#[derive(Debug, PartialEq, Eq)]
pub enum SocketError {
    /// The server turned the token down (HTTP 401, or the auth frame).
    Unauthorized,
    Other(String),
}

impl std::fmt::Display for SocketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SocketError::Unauthorized => f.write_str("unauthorized"),
            SocketError::Other(e) => f.write_str(e),
        }
    }
}

/// One open event socket.
pub trait SocketStream: Send {
    /// The next message; `None` when the socket is gone.
    fn next(&mut self) -> BoxFuture<'_, Option<Result<SocketMessage, SocketError>>>;
    /// Sends one text frame (a `ClientFrame` in JSON).
    fn send_text(&mut self, text: String) -> BoxFuture<'_, Result<(), SocketError>>;
    /// Sends a keepalive probe. A transport with no ping frame sends nothing
    /// and relies on the server's own traffic.
    fn send_ping(&mut self) -> BoxFuture<'_, Result<(), SocketError>>;
}

/// Opens event sockets.
pub trait EventSocket: Send + Sync + 'static {
    /// Opens `url` (a `ws://` or `wss://` address from discovery) as the holder
    /// of `token`. The token must not appear in the URL.
    fn connect(
        &self,
        url: &str,
        token: &str,
    ) -> BoxFuture<'static, Result<Box<dyn SocketStream>, SocketError>>;
}

/// The runtime and the socket a provider runs on.
#[derive(Clone)]
pub struct Transport {
    pub rt: Arc<dyn Runtime>,
    pub socket: Arc<dyn EventSocket>,
}

impl Transport {
    pub fn new(rt: Arc<dyn Runtime>, socket: Arc<dyn EventSocket>) -> Transport {
        Transport { rt, socket }
    }
}
