use native::SocketError;
use native_web::frame::Opening;
use native_web::{CLOSE_BAD_TOKEN, CLOSE_TOKEN_EXPIRED, auth_frame, handshake};

#[test]
fn the_first_frame_is_the_auth_frame() {
    assert_eq!(auth_frame("tok"), r#"{"type":"auth","token":"tok"}"#);
}

#[test]
fn a_token_is_escaped_not_spliced() {
    let f = auth_frame("a\"b\\c");
    let v: serde_json::Value = serde_json::from_str(&f).unwrap();
    assert_eq!(v["token"], "a\"b\\c");
    assert_eq!(v["type"], "auth");
}

#[test]
fn the_handshake_tells_a_refused_token_from_a_failed_connection() {
    assert_eq!(handshake(&Opening::Open), Ok(()));
    assert_eq!(
        handshake(&Opening::Close(CLOSE_TOKEN_EXPIRED)),
        Err(SocketError::Unauthorized)
    );
    assert_eq!(
        handshake(&Opening::Close(CLOSE_BAD_TOKEN)),
        Err(SocketError::Unauthorized)
    );
    assert!(matches!(
        handshake(&Opening::Close(1006)),
        Err(SocketError::Other(_))
    ));
    assert!(matches!(
        handshake(&Opening::Error),
        Err(SocketError::Other(_))
    ));
}

#[test]
fn the_keepalive_is_the_protocols_ping_as_a_text_frame() {
    // The browser has no ping frame: the server answers this one with a text
    // `pong`, which is what keeps a quiet channel from being dropped.
    let f = native_web::ping_frame();
    let parsed: parla_protocol::ClientFrame = serde_json::from_str(&f).unwrap();
    assert_eq!(parsed, parla_protocol::ClientFrame::Ping {});
}

#[test]
fn the_first_server_frame_or_close_decides_the_connection() {
    use native::SocketMessage as M;
    use native_web::first_frame;
    assert_eq!(first_frame(&M::Text("{}".into())), Ok(()));
    assert_eq!(first_frame(&M::Other), Ok(()));
    assert_eq!(
        first_frame(&M::Close(Some(CLOSE_TOKEN_EXPIRED))),
        Err(SocketError::Unauthorized)
    );
    assert_eq!(
        first_frame(&M::Close(Some(CLOSE_BAD_TOKEN))),
        Err(SocketError::Unauthorized)
    );
    assert!(matches!(
        first_frame(&M::Close(Some(1011))),
        Err(SocketError::Other(_))
    ));
    assert!(matches!(
        first_frame(&M::Close(None)),
        Err(SocketError::Other(_))
    ));
}
