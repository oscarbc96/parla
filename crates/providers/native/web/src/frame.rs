//! The event socket's frames and handshake, decided without a browser.

use native::{SocketError, SocketMessage};
use serde::Serialize;
use std::time::Duration;

/// The server closes with this when the access token ran out (protocol
/// section 10): the provider renews and reconnects.
pub const CLOSE_TOKEN_EXPIRED: u16 = 4001;
/// The server closes with this when the token is not valid at all.
pub const CLOSE_BAD_TOKEN: u16 = 4003;

#[derive(Serialize)]
struct Auth<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    token: &'a str,
}

/// The first frame on the socket (capability `events_auth_frame`). The token
/// is the only secret in it and the frame goes nowhere else.
pub fn auth_frame(token: &str) -> String {
    serde_json::to_string(&Auth {
        kind: "auth",
        token,
    })
    .unwrap_or_default()
}

/// What the browser told about a socket that is opening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// `onopen`.
    Open,
    /// `onclose`, with the code (1006 when the upgrade failed).
    Close(u16),
    /// `onerror` (the page is told nothing more).
    Error,
}

/// Whether the socket opened. A close with a token code is a refused token
/// (the upgrade itself is anonymous, the server judges the auth frame), any
/// other end is a connection problem to retry.
pub fn handshake(first: &Opening) -> Result<(), SocketError> {
    match first {
        Opening::Open => Ok(()),
        Opening::Close(CLOSE_TOKEN_EXPIRED | CLOSE_BAD_TOKEN) => Err(SocketError::Unauthorized),
        Opening::Close(code) => Err(SocketError::Other(format!("closed ({code})"))),
        Opening::Error => Err(SocketError::Other("the socket could not open".into())),
    }
}

/// How long a socket may stay silent after the auth frame before the attempt
/// counts as failed (the server sends `hello` at once when the token is good).
pub const FIRST_FRAME_WAIT: Duration = Duration::from_secs(15);

/// The keepalive: the protocol's `ping` as a text frame. A page has no
/// control-frame ping, and the server answers this one with a text `pong`.
pub fn ping_frame() -> String {
    r#"{"type":"ping"}"#.to_owned()
}

/// What the first thing the server says after the auth frame means: a refused
/// token arrives as a close (`4001` expired, `4003` bad), anything else is the
/// session starting.
pub fn first_frame(first: &SocketMessage) -> Result<(), SocketError> {
    match first {
        SocketMessage::Close(Some(CLOSE_TOKEN_EXPIRED | CLOSE_BAD_TOKEN)) => {
            Err(SocketError::Unauthorized)
        }
        SocketMessage::Close(code) => Err(SocketError::Other(format!(
            "closed ({})",
            code.map_or_else(|| "no code".to_owned(), |c| c.to_string())
        ))),
        SocketMessage::Text(_) | SocketMessage::Other => Ok(()),
    }
}
