//! The part of the archive module the storage layer needs: what to export
//! and the name of the export job.

use serde::{Deserialize, Serialize};

/// What to export.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExportOptions {
    pub workspace: Option<String>,
    /// Only messages with `ts >= since` (microseconds).
    pub since: Option<u64>,
    pub no_files: bool,
    /// A member's own data only (profile and own messages).
    pub user: Option<String>,
    /// Public data only: public channels with their messages and files, no
    /// private channel, no direct message, no organisation settings (the
    /// export a workspace owner or admin may take).
    #[serde(default)]
    pub public_only: bool,
}

pub mod job {
    /// The job kind of an export.
    pub const KIND: &str = "export";
}
