//! Storage errors, mapped onto protocol error codes (P§6.4).

use protocol::{ErrorBody, ErrorCode};

pub type Result<T> = std::result::Result<T, StoreError>;

/// Error of a storage operation. Messages never carry message content,
/// tokens or emails; they name ids and fields only.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0} not found")]
    NotFound(String),
    #[error("not a member of this {0}")]
    NotMember(String),
    #[error("{0}")]
    Forbidden(String),
    /// A policy forbids it; `detail.policy` names the policy.
    #[error("{message}")]
    PolicyForbidden {
        policy: &'static str,
        message: String,
    },
    #[error("{0}")]
    Conflict(String),
    #[error("this idempotency key was already used with a different request")]
    IdempotencyMismatch,
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    TooLarge(String),
    /// Over a quota the operator set: `413`, `detail.policy` names it.
    #[error("{message}")]
    QuotaExceeded {
        policy: &'static str,
        message: String,
    },
    #[error("{0} was deleted")]
    Gone(String),
    /// Action records after the cursor were trimmed.
    #[error("records before {oldest} were trimmed")]
    CursorTrimmed { oldest: u64 },
    /// A cursor from another log (restore, import) or past its end.
    #[error("the cursor is not from this record log")]
    CursorUnknown,
    /// A per-object cap is reached: `409`, `detail.limit` names it.
    #[error("{message}")]
    LimitReached {
        limit: &'static str,
        message: String,
    },
    /// The database needs a newer binary (`schema_meta.min_binary`).
    #[error("database requires binary level {required}, this binary is level {binary}")]
    SchemaTooNew { required: u32, binary: u32 },
    /// The database is behind and the caller asked not to migrate.
    #[error("database schema is at version {current}, latest is {latest}; run the migration")]
    NeedsMigration { current: u32, latest: u32 },
    /// A refusal with its own code and `detail` (webinar rules, P 9.5.5).
    #[error("{message}")]
    Rejected {
        code: ErrorCode,
        message: String,
        detail: serde_json::Value,
    },
    #[error("internal storage error: {0}")]
    Internal(String),
}

impl StoreError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::NotMember(_) => ErrorCode::NotMember,
            Self::Forbidden(_) | Self::PolicyForbidden { .. } => ErrorCode::Forbidden,
            Self::Conflict(_) | Self::LimitReached { .. } => ErrorCode::Conflict,
            Self::IdempotencyMismatch => ErrorCode::IdempotencyMismatch,
            Self::InvalidRequest(_) => ErrorCode::InvalidRequest,
            Self::TooLarge(_) | Self::QuotaExceeded { .. } => ErrorCode::TooLarge,
            Self::Gone(_) | Self::CursorTrimmed { .. } | Self::CursorUnknown => ErrorCode::Gone,
            Self::SchemaTooNew { .. } | Self::NeedsMigration { .. } => ErrorCode::Unavailable,
            Self::Internal(_) => ErrorCode::ServerError,
            Self::Rejected { code, .. } => code.clone(),
        }
    }

    /// The protocol error body. Internal errors do not leak their detail.
    pub fn body(&self) -> ErrorBody {
        let msg = match self {
            Self::Internal(_) => "Internal server error.".to_owned(),
            other => other.to_string(),
        };
        let body = ErrorBody::new(self.code(), msg);
        match self {
            Self::PolicyForbidden { policy, .. } | Self::QuotaExceeded { policy, .. } => {
                body.with_detail(serde_json::json!({ "policy": policy }))
            }
            Self::LimitReached { limit, .. } => {
                body.with_detail(serde_json::json!({ "limit": limit }))
            }
            Self::Rejected { detail, .. } => body.with_detail(detail.clone()),
            _ => body,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        if matches!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            server_base::ops::metrics::DB_BUSY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Self::Internal(format!("database: {e}"))
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::Internal(format!("json: {e}"))
    }
}

/// True for a UNIQUE or PRIMARY KEY violation.
pub(crate) fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation
    )
}
