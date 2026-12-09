//! The media route over WebSocket (spec 8.6.4): `GET /v1/media/{call}`.
//! Always available when the relay is on; it needs no extra port.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;

use crate::http::ClientAddr;
use crate::http::extract::{OrgOnly, P};
use crate::state::AppState;
use parla_server_media::{Inbound, WRITE_WAIT, Wire, serve};

#[derive(serde::Deserialize, Default)]
pub struct Params {
    /// The ticket, when the client cannot send a first message (a browser
    /// library). The route never logs its query string.
    ticket: Option<String>,
}

struct WsWire(WebSocket);

impl Wire for WsWire {
    async fn recv(&mut self) -> Option<Inbound> {
        loop {
            match self.0.recv().await {
                Some(Ok(Message::Binary(b))) => return Some(Inbound::Packet(b)),
                Some(Ok(Message::Text(t))) => {
                    return Some(Inbound::Packet(Bytes::copy_from_slice(t.as_bytes())));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
            }
        }
    }

    async fn send(&mut self, packet: Bytes) -> bool {
        matches!(
            tokio::time::timeout(WRITE_WAIT, self.0.send(Message::Binary(packet))).await,
            Ok(Ok(()))
        )
    }

    async fn close(&mut self, code: u16) {
        let frame = Message::Close(Some(CloseFrame {
            code,
            reason: "".into(),
        }));
        let _ = tokio::time::timeout(WRITE_WAIT, self.0.send(frame)).await;
    }
}

/// The origin of a URL: scheme, host and port.
fn origin(url: &str) -> Option<String> {
    crate::features::origin_of(url)
}

pub async fn media(
    State(st): State<Arc<AppState>>,
    OrgOnly(org): OrgOnly,
    P(call): P<String>,
    Query(q): Query<Params>,
    ClientAddr(addr): ClientAddr,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(relay) = st.features.relay() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // A browser says where the page came from: only this server's own pages
    // may open the route. A native client sends no origin.
    if let Some(o) = headers.get(header::ORIGIN) {
        let ours = origin(&st.public_url(&org.org_id));
        if o.to_str().ok().map(str::to_owned) != ours {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let org_id = org.org_id.clone();
    let max = relay.config().max_packet_bytes;
    crate::http::small_buffers(
        upgrade
            .max_message_size(max + 1024)
            .max_frame_size(max + 1024),
    )
    .on_upgrade(move |socket| async move {
        serve(
            &relay,
            Some(&org_id),
            &call,
            WsWire(socket),
            q.ticket,
            Some(addr),
        )
        .await;
    })
}
