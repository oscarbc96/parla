//! API errors: the protocol error body and status codes of P section 6.4.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use protocol::{ErrorBody, ErrorCode};
use serde_json::json;

use crate::store::StoreError;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub body: ErrorBody,
    www_authenticate: bool,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let status = code
            .http_status()
            .and_then(|s| StatusCode::from_u16(s).ok())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        Self {
            status,
            body: ErrorBody::new(code, message),
            www_authenticate: false,
        }
    }

    pub fn status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message)
    }

    /// `400` naming the offending field in `detail.field`.
    pub fn field(field: &str, message: impl Into<String>) -> Self {
        let mut e = Self::invalid(message);
        e.body = e.body.with_detail(json!({ "field": field }));
        e
    }

    pub fn unauthenticated(message: &str) -> Self {
        let mut e = Self::new(ErrorCode::Unauthenticated, message);
        e.www_authenticate = true;
        e
    }

    pub fn with_code(mut self, code: ErrorCode) -> Self {
        self.body.error.code = code;
        self.www_authenticate = matches!(
            self.body.error.code,
            ErrorCode::Unauthenticated | ErrorCode::TokenExpired | ErrorCode::TokenRevoked
        );
        self
    }

    /// Names the policy that forbade the call in `detail.policy`.
    pub fn with_policy(mut self, policy: &str) -> Self {
        self.body = self.body.with_detail(json!({ "policy": policy }));
        self
    }

    /// Adds `detail` to the error body.
    pub fn with_detail(mut self, detail: serde_json::Value) -> Self {
        self.body = self.body.with_detail(detail);
        self
    }

    /// `403` for an administration call whose token lacks the `admin` scope.
    pub fn needs_admin_scope() -> Self {
        Self::new(
            ErrorCode::Forbidden,
            "This call needs a token with the admin scope.",
        )
        .with_detail(serde_json::json!({ "scope": "admin" }))
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(ErrorCode::NotFound, format!("{what} not found"))
    }

    pub fn unsupported() -> Self {
        Self::new(
            ErrorCode::Unsupported,
            "This server does not support that call.",
        )
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        // A workspace the caller is not in does not exist for them.
        if let StoreError::NotMember(what) = &e
            && what == "workspace"
        {
            return Self::not_found("workspace");
        }
        let body = e.body();
        let status = body
            .error
            .code
            .http_status()
            .and_then(|s| StatusCode::from_u16(s).ok())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        Self {
            status,
            body,
            www_authenticate: false,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut r = (self.status, Json(self.body)).into_response();
        if self.www_authenticate {
            r.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        r
    }
}
