//! `megaphone.notifications.list`: server-pushed notices. Parla reads only the two
//! "session expiring" names. The `data` of a notice has not been seen, so it is ignored and the
//! reading is tolerant: anything unexpected means no warning.

use serde_json::Value;

use crate::{ApiError, Priority, WebClient, method};

const BANNER_120: &str = "session_expiry_warning_banner_120";
const BANNER_15: &str = "session_expiry_warning_banner_15";

/// How soon the server says the session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionWarning {
    None,
    /// Within two hours.
    Within120,
    /// Within fifteen minutes.
    Within15,
}

impl SessionWarning {
    /// The most minutes left the warning stands for.
    pub fn minutes(self) -> Option<u32> {
        match self {
            SessionWarning::None => None,
            SessionWarning::Within120 => Some(120),
            SessionWarning::Within15 => Some(15),
        }
    }
}

fn warning_of(v: &Value) -> SessionWarning {
    let Some(slots) = v.get("notifications").and_then(Value::as_object) else {
        return SessionWarning::None;
    };
    let mut out = SessionWarning::None;
    for n in slots.values() {
        match n.get("name").and_then(Value::as_str) {
            Some(BANNER_15) => return SessionWarning::Within15,
            Some(BANNER_120) => out = SessionWarning::Within120,
            _ => {}
        }
    }
    out
}

impl WebClient {
    /// One attempt per connect (no retry, never on a timer). Only a transport or auth failure is
    /// an error; an unreadable `notifications` is [`SessionWarning::None`].
    pub async fn session_warning(&self) -> Result<SessionWarning, ApiError> {
        let v: Value = self
            .call_once(
                method::MEGAPHONE_NOTIFICATIONS_LIST,
                &[],
                Priority::Background,
            )
            .await?;
        Ok(warning_of(&v))
    }
}
