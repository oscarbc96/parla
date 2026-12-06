//! The desktop side of the seams: tokio and tokio-tungstenite.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{SinkExt as _, StreamExt as _};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message as Ws};

use crate::runtime::{EventSocket, Runtime, SocketError, SocketMessage, SocketStream, Transport};

impl Runtime for tokio::runtime::Handle {
    fn spawn(&self, fut: BoxFuture<'static, ()>) {
        // Detached: the task ends by itself.
        drop(tokio::runtime::Handle::spawn(self, fut));
    }

    fn sleep(&self, after: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(after))
    }
}

/// The runtime of whoever polls: for tests and callers that build no handle.
pub(crate) struct CurrentRuntime;

impl Runtime for CurrentRuntime {
    fn spawn(&self, fut: BoxFuture<'static, ()>) {
        drop(tokio::spawn(fut));
    }

    fn sleep(&self, after: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(after))
    }
}

/// The desktop event socket: tokio-tungstenite, the token in `Authorization`.
pub struct TungsteniteSocket;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn err(e: tungstenite::Error) -> SocketError {
    match e {
        tungstenite::Error::Http(r) if r.status() == 401 => SocketError::Unauthorized,
        e => SocketError::Other(e.to_string()),
    }
}

impl EventSocket for TungsteniteSocket {
    fn connect(
        &self,
        url: &str,
        token: &str,
    ) -> BoxFuture<'static, Result<Box<dyn SocketStream>, SocketError>> {
        let (url, token) = (url.to_owned(), token.to_owned());
        Box::pin(async move {
            let mut req = url.as_str().into_client_request().map_err(err)?;
            let value = format!("Bearer {token}")
                .parse()
                .map_err(|_| SocketError::Other("bad token".into()))?;
            req.headers_mut().insert("authorization", value);
            let (sock, _) = tokio_tungstenite::connect_async(req).await.map_err(err)?;
            Ok(Box::new(Tungstenite(sock)) as Box<dyn SocketStream>)
        })
    }
}

struct Tungstenite(Socket);

impl SocketStream for Tungstenite {
    fn next(&mut self) -> BoxFuture<'_, Option<Result<SocketMessage, SocketError>>> {
        Box::pin(async move {
            Some(match self.0.next().await? {
                Ok(Ws::Text(t)) => Ok(SocketMessage::Text(t.as_str().to_owned())),
                Ok(Ws::Close(frame)) => Ok(SocketMessage::Close(frame.map(|f| u16::from(f.code)))),
                Ok(_) => Ok(SocketMessage::Other),
                Err(e) => Err(err(e)),
            })
        })
    }

    fn send_text(&mut self, text: String) -> BoxFuture<'_, Result<(), SocketError>> {
        Box::pin(async move { self.0.send(Ws::Text(text.into())).await.map_err(err) })
    }

    fn send_ping(&mut self) -> BoxFuture<'_, Result<(), SocketError>> {
        Box::pin(async move { self.0.send(Ws::Ping(Vec::new().into())).await.map_err(err) })
    }
}

impl Transport {
    /// The desktop transport on `rt`.
    pub fn desktop(rt: tokio::runtime::Handle) -> Transport {
        Transport::new(Arc::new(rt), Arc::new(TungsteniteSocket))
    }
}
