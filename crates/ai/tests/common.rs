//! Shared helpers: a client for a mock server with short limits.

use std::time::Duration;

use ai::{Backend, ClientConfig, Limits};

/// Limits short enough that a slow mock trips them quickly.
pub fn quick_limits() -> Limits {
    Limits {
        connect_timeout: Duration::from_millis(500),
        request_timeout: Duration::from_millis(400),
        stream_idle_timeout: Duration::from_millis(400),
        max_body_bytes: 64 * 1024,
        max_stream_bytes: 64 * 1024,
    }
}

pub fn config(backend: Backend, endpoint: &str) -> ClientConfig {
    ClientConfig {
        backend,
        endpoint: endpoint.to_owned(),
        api_key: None,
        limits: quick_limits(),
    }
}

/// An address nothing listens on: bind a port, then let it go.
pub fn closed_endpoint() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}
