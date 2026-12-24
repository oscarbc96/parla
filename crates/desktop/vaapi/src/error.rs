//! Errors of the VA-API encoder.

use std::fmt;

use crate::ffi::VAStatus;

/// Why the encoder could not be built or could not encode a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No libva, no render node or no driver that opens: VA-API is not usable on this machine.
    Unavailable(String),
    /// The driver opened but cannot do what the encoder needs (CBR, size, 4:2:0).
    Unsupported(String),
    /// The caller passed something wrong (zero fps, a plane that is too small).
    InvalidInput(String),
    /// A libva call failed. `call` is its name, `message` is `vaErrorStr`.
    Va {
        call: &'static str,
        status: VAStatus,
        message: String,
    },
    /// libva accepted the frame but the coded output is unusable.
    Output(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(m) => write!(f, "VA-API unavailable: {m}"),
            Self::Unsupported(m) => write!(f, "VA-API cannot encode this: {m}"),
            Self::InvalidInput(m) => write!(f, "invalid encoder input: {m}"),
            Self::Va {
                call,
                status,
                message,
            } => write!(f, "{call} failed: {message} (status {status})"),
            Self::Output(m) => write!(f, "bad encoder output: {m}"),
        }
    }
}

impl std::error::Error for Error {}
