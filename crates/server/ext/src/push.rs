//! The `PushSender` seam: the service that carries a notification to a
//! device through the platform's push service. The server decides who is
//! notified and builds a minimal payload; the sender only delivers it.

use crate::BoxFuture;

/// One notification for one registered device.
#[derive(Clone, PartialEq)]
pub struct PushRequest {
    /// `ios`, `android`, `web` or another short name the client registered.
    pub platform: String,
    pub app_id: String,
    /// The device's opaque push token.
    pub token: String,
    pub locale: Option<String>,
    /// JSON text of `{ collapse_key, badge, title, body, conversation, ts }`.
    pub payload: String,
}

/// The token and the payload are never printed.
impl std::fmt::Debug for PushRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushRequest")
            .field("platform", &self.platform)
            .field("app_id", &self.app_id)
            .field("token", &"<redacted>")
            .field("locale", &self.locale)
            .field("payload", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_token_and_payload() {
        let r = PushRequest {
            platform: "ios".into(),
            app_id: "org.example.app".into(),
            token: "device-token-value".into(),
            locale: None,
            payload: "{\"body\":\"private words\"}".into(),
        };
        let shown = format!("{r:?}");
        assert!(!shown.contains("device-token-value") && !shown.contains("private words"));
        assert!(shown.contains("ios"));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Sent,
    /// The push service no longer accepts the token: forget the device.
    InvalidToken,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PushError {
    #[error("no push sender is configured")]
    Unavailable,
    /// A failure worth retrying; never carries the token.
    #[error("push delivery failed: {0}")]
    Failed(String),
}

pub trait PushSender: Send + Sync + 'static {
    /// True when push can run. The `push` capability follows it.
    fn enabled(&self) -> bool;

    fn send<'a>(&'a self, req: &'a PushRequest) -> BoxFuture<'a, Result<PushOutcome, PushError>>;
}

/// The built-in default: push is off.
pub struct NoPush;

impl PushSender for NoPush {
    fn enabled(&self) -> bool {
        false
    }

    fn send<'a>(&'a self, _req: &'a PushRequest) -> BoxFuture<'a, Result<PushOutcome, PushError>> {
        Box::pin(async { Err(PushError::Unavailable) })
    }
}
