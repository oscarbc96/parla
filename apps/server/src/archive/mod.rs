//! The portable archive: a versioned, self-describing export of one
//! organisation as a directory or a plain `.tar`, and its import.
//!
//! The format is documented in `server/docs/archive-format.md`. Export reads
//! one snapshot per organisation database and streams it; import validates
//! every record and never writes outside the data directory.

pub mod export;
pub mod import;
pub mod job;
pub mod tar;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FORMAT: &str = "parla-archive";
pub const VERSION: u32 = 1;

/// The entity files of an archive, in the order import needs them.
pub const ENTITIES: &[&str] = &[
    "workspaces",
    "users",
    "memberships",
    "conversations",
    "conversation_members",
    "files",
    "messages",
    "reactions",
    "pins",
    "emoji",
    "user_groups",
    "bookmarks",
    "documents",
    "document_revisions",
    "lists",
    "list_rows",
    "list_row_comments",
    "link_domains",
    "settings",
];

/// One JSON line may not exceed this many bytes.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// Largest single entry of a tar archive (a blob or an entity file).
pub const MAX_ENTRY_BYTES: u64 = 64 << 30;
/// Largest total of a tar archive.
pub const MAX_TOTAL_BYTES: u64 = 512 << 30;
/// Most entries of a tar archive.
pub const MAX_ENTRIES: u64 = 20_000_000;
/// Largest record count the manifest may declare for one entity.
pub const MAX_COUNT: u64 = 1_000_000_000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub server_version: String,
    /// Id of the organisation the archive came from (the import mapping key).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub scope: Value,
    #[serde(default)]
    pub counts: BTreeMap<String, u64>,
    /// SHA-256 (hex) of each entity file.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub blobs: u64,
    #[serde(default)]
    pub blob_bytes: u64,
}

/// A reason an archive was refused or an export failed.
pub type ArchiveError = String;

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

/// Parses `--since`: microseconds, or an RFC 3339 timestamp.
pub fn parse_since(s: &str) -> Result<u64, String> {
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let ts: jiff::Timestamp = s
        .parse()
        .map_err(|_| format!("--since: `{s}` is neither microseconds nor an RFC 3339 time"))?;
    u64::try_from(ts.as_microsecond()).map_err(|_| "--since is before 1970".to_owned())
}
