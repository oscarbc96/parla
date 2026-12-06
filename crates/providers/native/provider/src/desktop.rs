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
        // The timer registers with the runtime it is created in: enter this
        // one, so a caller on another thread (the UI's) can ask for a wait.
        let _guard = self.enter();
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::AsyncWriteExt as _;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

    use super::*;

    #[test]
    fn a_wait_can_be_asked_for_from_a_thread_outside_the_runtime() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let handle = rt.handle().clone();
        // This thread is not in the runtime: without entering it the timer
        // has nowhere to register and creating it panics.
        let wait = Runtime::sleep(&handle, Duration::from_millis(1));
        rt.block_on(wait);
    }

    async fn listener() -> (TcpListener, String) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/v1/events", l.local_addr().unwrap());
        (l, url)
    }

    #[tokio::test]
    async fn the_token_goes_in_the_authorization_header() {
        let (l, url) = listener().await;
        let seen = Arc::new(Mutex::new(None::<(String, String)>));
        let s2 = seen.clone();
        let server = tokio::spawn(async move {
            let (tcp, _) = l.accept().await.unwrap();
            #[allow(clippy::result_large_err)] // the callback type is tungstenite's
            let cb = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                *s2.lock().unwrap() = Some((auth, req.uri().to_string()));
                Ok(resp)
            };
            let mut ws = tokio_tungstenite::accept_hdr_async(tcp, cb).await.unwrap();
            ws.send(Ws::Text("hello".into())).await.unwrap();
        });
        let mut sock = TungsteniteSocket
            .connect(&url, "tok-123")
            .await
            .unwrap_or_else(|e| panic!("connects: {e:?}"));
        assert_eq!(
            sock.next().await.unwrap().unwrap(),
            SocketMessage::Text("hello".into())
        );
        server.await.unwrap();
        let (auth, uri) = seen.lock().unwrap().clone().unwrap();
        assert_eq!(auth, "Bearer tok-123");
        assert!(!uri.contains("tok-123"), "never in the URL: {uri}");
    }

    #[tokio::test]
    async fn a_401_on_the_upgrade_is_an_unauthorized_socket() {
        let (l, url) = listener().await;
        let server = tokio::spawn(async move {
            let (mut tcp, _) = l.accept().await.unwrap();
            // Read the request head, then refuse it.
            let mut buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut tcp, &mut buf).await;
            tcp.write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        });
        let r = TungsteniteSocket.connect(&url, "bad").await;
        assert_eq!(r.err(), Some(SocketError::Unauthorized));
        server.await.unwrap();
    }
}
