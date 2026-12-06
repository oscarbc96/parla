//! Error body and codes (§6.4).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

string_enum!(
    /// Core error codes plus `Other` for extension codes (`name/code`) and
    /// codes added later.
    ErrorCode {
    InvalidRequest = "invalid_request",
    TokenExpired = "token_expired",
    TokenRevoked = "token_revoked",
    Unauthenticated = "unauthenticated",
    Forbidden = "forbidden",
    NotMember = "not_member",
    NotFound = "not_found",
    Conflict = "conflict",
    IdempotencyMismatch = "idempotency_mismatch",
    Gone = "gone",
    TooLarge = "too_large",
    Unsupported = "unsupported",
    RateLimited = "rate_limited",
    ServerError = "server_error",
    Unavailable = "unavailable",
});

impl ErrorCode {
    /// The HTTP status of a core code; `None` for `Other`.
    pub fn http_status(&self) -> Option<u16> {
        Some(match self {
            Self::InvalidRequest => 400,
            Self::TokenExpired | Self::TokenRevoked | Self::Unauthenticated => 401,
            Self::Forbidden | Self::NotMember => 403,
            Self::NotFound => 404,
            Self::Conflict | Self::IdempotencyMismatch => 409,
            Self::Gone => 410,
            Self::TooLarge => 413,
            Self::Unsupported => 422,
            Self::RateLimited => 429,
            Self::ServerError => 500,
            Self::Unavailable => 503,
            Self::Other(_) => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorInfo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub code: ErrorCode,
    #[serde(default)]
    pub message: String,
    #[serde(default = "empty_object")]
    pub detail: Value,
}

fn empty_object() -> Value {
    json!({})
}

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            error: ErrorInfo {
                code,
                message: message.into(),
                detail: empty_object(),
            },
        }
    }

    pub fn with_detail(mut self, detail: Value) -> Self {
        self.error.detail = detail;
        self
    }
}
